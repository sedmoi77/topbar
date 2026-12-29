//! «Стиль Mac»: крупные скругления у окон и три кнопки-светофора
//! в стеклянной капсуле у активного окна.
use std::{cell::RefCell, collections::HashMap, ffi::c_void, mem::{size_of, zeroed}, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};
use crate::{backdrop, font, glass, present, px, stage, text, wide};

const RADIUS: i32 = 18;
const PILL_W: i32 = 72;
const PILL_H: i32 = 26;
const MARK: &str = "TopBarRounded"; // пометка на окнах, которые скруглили мы

#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(hwnd: HWND, attribute: u32, value: *mut c_void, size: u32) -> i32;
    fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: *const c_void, size: u32) -> i32;
}

#[derive(Default)]
struct Mac {
    pill: isize,
    live: bool,
    target: isize,
    rounded: HashMap<isize, (i32, i32, i32, i32)>, // окно и применённая область
    drawn: (Vec<u32>, i32),
}

thread_local! {
    static MAC: RefCell<Mac> = RefCell::new(Mac::default());
}

// Видимые границы окна (без невидимой рамки Windows).
unsafe fn frame(hwnd: HWND) -> (RECT, RECT) {
    let (mut outer, mut visible): (RECT, RECT) = (zeroed(), zeroed());
    GetWindowRect(hwnd, &mut outer);
    if DwmGetWindowAttribute(hwnd, 9, &mut visible as *mut _ as *mut c_void, size_of::<RECT>() as u32) != 0 {
        visible = outer;
    }
    (outer, visible)
}

unsafe fn fullscreen(r: &RECT) -> bool {
    r.right - r.left >= GetSystemMetrics(SM_CXSCREEN) && r.bottom - r.top >= GetSystemMetrics(SM_CYSCREEN)
}

unsafe fn backdrop_type(hwnd: HWND, kind: i32) {
    // 3: акрил в заголовках стандартных окон, 0: как решит Windows.
    DwmSetWindowAttribute(hwnd, 38, &kind as *const _ as *const c_void, 4);
}

unsafe fn unround(hwnd: HWND) {
    SetWindowRgn(hwnd, null_mut(), 1);
    RemovePropW(hwnd, wide(MARK).as_ptr());
}

unsafe extern "system" fn round(hwnd: HWND, data: LPARAM) -> BOOL {
    let mac = &mut *(data as *mut Mac);
    if !stage::is_app_window(hwnd) || IsIconic(hwnd) != 0 { return 1; }
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    if style & (WS_CAPTION | WS_THICKFRAME) == 0 { return 1; }
    let key = hwnd as isize;
    let ours = !GetPropW(hwnd, wide(MARK).as_ptr()).is_null();
    let (outer, visible) = frame(hwnd);
    if IsZoomed(hwnd) != 0 || fullscreen(&visible) {
        if ours {
            unround(hwnd);
            mac.rounded.remove(&key);
        }
        return 1;
    }
    let area = (visible.left - outer.left, visible.top - outer.top, visible.right - outer.left, visible.bottom - outer.top);
    if mac.rounded.get(&key) == Some(&area) { return 1; }
    // Окна с собственной формой не трогаем.
    let mut own: RECT = zeroed();
    if !ours && GetWindowRgnBox(hwnd, &mut own) != 0 { return 1; }
    let region = CreateRoundRectRgn(area.0, area.1, area.2 + 1, area.3 + 1, px(RADIUS * 2), px(RADIUS * 2));
    if SetWindowRgn(hwnd, region, 1) != 0 {
        SetPropW(hwnd, wide(MARK).as_ptr(), 1 as HANDLE);
        backdrop_type(hwnd, 3);
        mac.rounded.insert(key, area);
    } else {
        DeleteObject(region);
    }
    1
}

unsafe fn hovered(pill: HWND) -> i32 {
    let mut p: POINT = zeroed();
    let mut r: RECT = zeroed();
    GetCursorPos(&mut p);
    GetWindowRect(pill, &mut r);
    let inside = p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
    i32::from(inside)
}

unsafe fn paint(pill: HWND, mac: &mut Mac) {
    let Some((bg, w, h)) = backdrop::capture(pill, mac.live) else { return; };
    let hover = hovered(pill);
    if mac.drawn.0 == bg && mac.drawn.1 == hover { return; }
    let soft = glass::blur(&bg, w, h, px(6).max(1) as usize);
    let mut pixels = vec![0u32; w * h];
    let mut mask = vec![0u8; w * h];
    let style = glass::Style { radius: h as f32 / 2.0, bezel: px(9) as f32, refraction: px(10) as f32, tint: 0x20242C, tint_alpha: 0.18 };
    glass::surface(&soft, w, h, (0, 0, w, h), style, &mut pixels, &mut mask);
    mac.drawn = (bg, hover);

    let screen = GetDC(pill);
    let dc = CreateCompatibleDC(screen);
    if let Some((bmp, bits)) = backdrop::dib(screen, w as i32, h as i32) {
        let old = SelectObject(dc, bmp);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, w * h);
        let buf = std::slice::from_raw_parts_mut(bits, w * h);
        for (i, color) in [0xFF5F57, 0xFEBC2E, 0x28C840].into_iter().enumerate() {
            let x = px(8 + 21 * i as i32);
            glass::plate(buf, w, h, (x, px(6), px(14), px(14)), px(7) as f32, color, 1.0);
        }
        if hover != 0 {
            let small = font(13, 700);
            let old_font = SelectObject(dc, small);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00202020);
            for (i, sign) in ["×", "−", "+"].into_iter().enumerate() {
                let x = 8 + 21 * i as i32;
                text(dc, sign, RECT { left: px(x), top: px(4), right: px(x + 14), bottom: px(20) }, DT_CENTER);
            }
            SelectObject(dc, old_font);
            DeleteObject(small);
        }
        present(pill, dc, bits, &mask, w, h);
        SelectObject(dc, old);
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    ReleaseDC(pill, screen);
}

unsafe fn tick(pill: HWND, mac: &mut Mac) {
    mac.rounded.retain(|&h, _| IsWindow(h as HWND) != 0);
    let data = mac as *mut Mac as LPARAM;
    EnumWindows(Some(round), data);

    let front = GetForegroundWindow();
    let usable = stage::is_app_window(front) && IsIconic(front) == 0;
    let (_, visible) = if usable { frame(front) } else { (zeroed(), zeroed()) };
    if !usable || fullscreen(&visible) {
        mac.target = 0;
        ShowWindow(pill, SW_HIDE);
        return;
    }
    mac.target = front as isize;
    SetWindowPos(pill, HWND_TOPMOST, visible.left + px(10), visible.top + px(7), px(PILL_W), px(PILL_H), SWP_NOACTIVATE | SWP_SHOWWINDOW);
    paint(pill, mac);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => MAC.with(|m| {
            if let Ok(mut m) = m.try_borrow_mut() { tick(hwnd, &mut m); }
        }),
        WM_LBUTTONUP => {
            let x = (l & 0xFFFF) as i16 as i32;
            let target = MAC.with(|m| m.borrow().target) as HWND;
            if !target.is_null() {
                if x < px(26) { PostMessageW(target, WM_CLOSE, 0, 0); }
                else if x < px(47) { ShowWindow(target, SW_MINIMIZE); }
                else { ShowWindow(target, if IsZoomed(target) != 0 { SW_RESTORE } else { SW_MAXIMIZE }); }
            }
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

/// Выключает стиль и возвращает окнам обычную форму.
pub unsafe fn disable() {
    let old = MAC.with(|m| std::mem::take(&mut *m.borrow_mut()));
    if old.pill == 0 { return; }
    for &hwnd in old.rounded.keys() {
        unround(hwnd as HWND);
        backdrop_type(hwnd as HWND, 0);
    }
    DestroyWindow(old.pill as HWND);
}

pub unsafe fn toggle() {
    if MAC.with(|m| m.borrow().pill != 0) {
        disable();
        return;
    }
    let class = wide("RustTraffic");
    let instance = GetModuleHandleW(null());
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);
    let pill = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        class.as_ptr(), class.as_ptr(), WS_POPUP,
        0, 0, px(PILL_W), px(PILL_H), null_mut(), null_mut(), instance, null(),
    );
    let live = backdrop::exclude(pill);
    MAC.with(|m| {
        let mut m = m.borrow_mut();
        m.pill = pill as isize;
        m.live = live;
    });
    SetTimer(pill, 1, 100, None);
}
