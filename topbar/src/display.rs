//! Шторка «Дисплей» в стиле macOS и управление яркостью.
use std::{cell::Cell, mem::zeroed, os::windows::process::CommandExt, process::Command, ptr::null_mut};
use windows_sys::Win32::{
    Devices::Display::*, Foundation::*, Graphics::Gdi::*,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use crate::{draw_svg_icon, flyout, font, px, text};

const HEIGHT: i32 = 100;
const TRACK_X: i32 = 56;
const TRACK_W: i32 = 308;
const NO_WINDOW: u32 = 0x0800_0000;

thread_local! {
    static WINDOW: Cell<HWND> = Cell::new(null_mut());
    static VALUE: Cell<f32> = Cell::new(-1.0); // -1: яркость недоступна
    static DRAG: Cell<bool> = Cell::new(false);
    static LAST_SET: Cell<u64> = Cell::new(0);
}

pub fn is_open() -> bool {
    !WINDOW.with(Cell::get).is_null()
}

// Внешний монитор: DDC/CI.
unsafe fn ddc(hwnd: HWND, set: Option<f32>) -> Option<f32> {
    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
    let mut m: PHYSICAL_MONITOR = zeroed();
    if GetPhysicalMonitorsFromHMONITOR(monitor, 1, &mut m) == 0 { return None; }
    let handle = m.hPhysicalMonitor;
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    let mut result = None;
    if GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) != 0 && max > min {
        result = Some(cur.saturating_sub(min) as f32 / (max - min) as f32);
        if let Some(v) = set {
            SetMonitorBrightness(handle, min + ((max - min) as f32 * v) as u32);
            result = Some(v);
        }
    }
    DestroyPhysicalMonitor(handle);
    result
}

// Экран ноутбука: DDC/CI у него нет, яркость доступна через WMI.
fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(NO_WINDOW);
    command
}

pub unsafe fn brightness(hwnd: HWND) -> f32 {
    if let Some(v) = ddc(hwnd, None) { return v; }
    powershell("(Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness).CurrentBrightness")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next()?.parse::<f32>().ok())
        .map_or(-1.0, |v| v / 100.0)
}

pub unsafe fn set_brightness(hwnd: HWND, value: f32) {
    if ddc(hwnd, Some(value)).is_some() { return; }
    let script = format!(
        "Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=1;Brightness={}}}",
        (value * 100.0).round() as u32
    );
    let _ = powershell(&script).spawn();
}

unsafe fn paint(hwnd: HWND) {
    let value = VALUE.with(Cell::get);
    let drag = DRAG.with(Cell::get);
    flyout::render(hwnd, format!("{value}{drag}"), |dc, bits, w, h| unsafe {
        let title = font(18, 700);
        let small = font(13, 500);
        let old_font = SelectObject(dc, title);
        text(dc, "Дисплей", RECT { left: px(24), top: px(12), right: px(260), bottom: px(42) }, DT_LEFT);
        draw_svg_icon(dc, "sun", px(24), px(59), px(18));
        draw_svg_icon(dc, "sun", px(374), px(55), px(26));
        if value < 0.0 {
            SelectObject(dc, small);
            text(dc, "Включи DDC/CI в меню монитора", RECT { left: px(TRACK_X), top: px(52), right: px(TRACK_X + TRACK_W), bottom: px(84) }, DT_CENTER);
        } else {
            let filled = (TRACK_W as f32 * value) as i32;
            flyout::bar(bits, w, h, (TRACK_X, 65, TRACK_W, 6), 0xFFFFFF, 0.18);
            flyout::bar(bits, w, h, (TRACK_X, 65, filled.max(6), 6), 0xFFFFFF, 0.95);
            // Прозрачный бегунок-капсула: сквозь него видно полосу.
            let (kw, kh) = if drag { (52, 34) } else { (44, 28) };
            flyout::bar(bits, w, h, (TRACK_X + filled - kw / 2, 68 - kh / 2, kw, kh), 0xFFFFFF, 0.14);
        }
        SelectObject(dc, old_font);
        DeleteObject(title);
        DeleteObject(small);
    });
}

unsafe fn slide(hwnd: HWND, x: i32, finish: bool) {
    let v = ((x - px(TRACK_X)) as f32 / px(TRACK_W) as f32).clamp(0.0, 1.0);
    VALUE.with(|c| c.set(v));
    paint(hwnd);
    // DDC/CI медленный, поэтому во время перетаскивания шлём не чаще раза в 120 мс.
    let now = windows_sys::Win32::System::SystemInformation::GetTickCount64();
    if finish || now - LAST_SET.with(Cell::get) > 120 {
        LAST_SET.with(|c| c.set(now));
        set_brightness(hwnd, v);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_TIMER => paint(hwnd), // фон за стеклом мог измениться
        WM_LBUTTONDOWN => if VALUE.with(Cell::get) >= 0.0 && y > px(46) {
            DRAG.with(|d| d.set(true));
            SetCapture(hwnd);
            slide(hwnd, x, false);
        },
        WM_MOUSEMOVE => if DRAG.with(Cell::get) { slide(hwnd, x, false) },
        WM_LBUTTONUP => if DRAG.with(Cell::get) {
            DRAG.with(|d| d.set(false));
            ReleaseCapture();
            slide(hwnd, x, true);
        },
        WM_ACTIVATE if w & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_KEYDOWN if w == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
        WM_DESTROY => {
            WINDOW.with(|c| c.set(null_mut()));
            DRAG.with(|d| d.set(false));
            flyout::closed(hwnd);
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

pub unsafe fn toggle() {
    let open = WINDOW.with(Cell::get);
    if !open.is_null() {
        DestroyWindow(open);
        return;
    }
    let hwnd = flyout::create("RustDisplayPanel", proc, HEIGHT);
    WINDOW.with(|c| c.set(hwnd));
    VALUE.with(|c| c.set(brightness(hwnd)));
    paint(hwnd);
    flyout::show(hwnd);
}
