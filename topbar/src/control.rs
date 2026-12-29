//! Пункт управления в стиле macOS Tahoe: отдельные стеклянные блоки.
use std::{cell::{Cell, RefCell}, ffi::c_void, mem::{transmute_copy, zeroed}, os::windows::process::CommandExt, process::Command, ptr::{null, null_mut}};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::{Com::*, LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64},
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use crate::{backdrop, display, draw_svg_icon, font, glass, media, open, present, px, send, sound, text, wide};

const WIDTH: i32 = 359;
const HEIGHT: i32 = 545;
const CELL: i32 = 80;
const STEP: i32 = 93; // ячейка плюс зазор
const TRACK_X: i32 = 36;
const DISPLAY_Y: i32 = STEP * 3;
const SOUND_Y: i32 = STEP * 4;
const DISPLAY_W: i32 = 287; // длина слайдеров
const SOUND_W: i32 = 232;

static mut WINDOW: HWND = null_mut();
static mut VOLUME: f32 = 0.0;
static mut BRIGHT: f32 = -1.0; // -1: яркость недоступна
static mut DRAG: u8 = 0;

thread_local! {
    static CACHE: RefCell<(Vec<u32>, String)> = RefCell::new((Vec::new(), String::new()));
    static LIVE: Cell<bool> = Cell::new(false);
    static NETWORK: RefCell<String> = RefCell::new(String::new());
    static LAST_SET: Cell<u64> = Cell::new(0);
}

pub fn is_open() -> bool {
    unsafe { !WINDOW.is_null() }
}

// Метод COM-объекта по номеру в таблице
pub(crate) unsafe fn method(obj: *mut c_void, n: usize) -> *const c_void {
    *(*(obj as *const *const *const c_void)).add(n)
}
pub(crate) unsafe fn release(obj: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = transmute_copy(&method(obj, 2));
    f(obj);
}

// Системная громкость: читает, а если задано значение, то меняет
unsafe fn volume(set: Option<f32>) -> f32 {
    let class = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
    let iid_enum = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
    let iid_vol = GUID::from_u128(0x5CDF2C82_841E_4546_9722_0CF74078229A);
    let (mut en, mut dev, mut vol): (*mut c_void, *mut c_void, *mut c_void) = (null_mut(), null_mut(), null_mut());
    let mut level = 0.0f32;
    if CoCreateInstance(&class, null_mut(), CLSCTX_ALL, &iid_enum, &mut en) < 0 { return level; }
    let endpoint: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = transmute_copy(&method(en, 4));
    if endpoint(en, 0, 1, &mut dev) >= 0 {
        let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = transmute_copy(&method(dev, 3));
        if activate(dev, &iid_vol, CLSCTX_ALL, null(), &mut vol) >= 0 {
            if let Some(v) = set {
                let f: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32 = transmute_copy(&method(vol, 7));
                f(vol, v, null());
            }
            let get: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = transmute_copy(&method(vol, 9));
            get(vol, &mut level);
            release(vol);
        }
        release(dev);
    }
    release(en);
    level
}

fn hidden(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args).creation_flags(0x0800_0000); // без окна консоли
    command
}

// Имя текущей сети Wi-Fi; если Windows его не отдаёт, будет подпись «Сети».
fn network_name() -> String {
    hidden("netsh", &["wlan", "show", "interfaces"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout).lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim() == "SSID").then(|| value.trim().to_string())
            })
        })
        .unwrap_or_else(|| "Сети".into())
}

fn toggle_theme() {
    let script = "$p='HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize'; $v=1-(Get-ItemProperty $p).AppsUseLightTheme; Set-ItemProperty $p AppsUseLightTheme $v; Set-ItemProperty $p SystemUsesLightTheme $v";
    let _ = hidden("powershell", &["-NoProfile", "-Command", script]).spawn();
}

// Все стеклянные блоки: прямоугольник и скругление.
fn blocks() -> [(i32, i32, i32, i32, i32); 13] {
    let pill = CELL * 2 + 13;
    let circle = |column: i32, row_y: i32| (STEP * column, row_y, CELL, CELL, CELL / 2);
    [
        (0, 0, pill, CELL, 40),
        (STEP * 2, 0, pill, pill, 34),
        circle(0, STEP),
        circle(1, STEP),
        (0, STEP * 2, pill, CELL, 40),
        circle(2, STEP * 2),
        circle(3, STEP * 2),
        (0, DISPLAY_Y, WIDTH, CELL, 28),
        (0, SOUND_Y, WIDTH, CELL, 28),
        circle(0, STEP * 5),
        circle(1, STEP * 5),
        circle(2, STEP * 5),
        circle(3, STEP * 5),
    ]
}

unsafe fn line(x: i32, y: i32, w: i32) -> RECT {
    RECT { left: px(x), top: px(y), right: px(x + w), bottom: px(y + 22) }
}

unsafe fn plate(bits: *mut u32, w: usize, h: usize, (x, y, bw, bh): (i32, i32, i32, i32), radius: i32, color: u32, alpha: f32) {
    GdiFlush();
    let buf = std::slice::from_raw_parts_mut(bits, w * h);
    glass::plate(buf, w, h, (px(x), px(y), px(bw), px(bh)), px(radius) as f32, color, alpha);
}

unsafe fn icon(dc: HDC, name: &'static str, cx: i32, cy: i32, side: i32) {
    draw_svg_icon(dc, name, px(cx) - px(side) / 2, px(cy) - px(side) / 2, px(side));
}

unsafe fn slider(bits: *mut u32, w: usize, h: usize, y: i32, length: i32, value: f32) {
    plate(bits, w, h, (TRACK_X, y - 4, length, 8), 4, 0xFFFFFF, 0.22);
    if value < 0.0 { return; }
    let filled = (length as f32 * value.clamp(0.0, 1.0)) as i32;
    plate(bits, w, h, (TRACK_X, y - 4, filled.max(8), 8), 4, 0xFFFFFF, 0.96);
    let knob = (TRACK_X + filled - 19).clamp(TRACK_X - 6, TRACK_X + length - 32);
    plate(bits, w, h, (knob, y - 12, 38, 24), 12, 0xFFFFFF, 0.98);
}

unsafe fn paint(hwnd: HWND) {
    let Some((bg, w, h)) = backdrop::capture(hwnd, LIVE.with(Cell::get)) else { return; };
    let media = media::snapshot();
    let network = NETWORK.with(|n| n.borrow().clone());
    let key = format!("{VOLUME}{BRIGHT}{network}{}{}{}", media.title, media.artist, media.playing);
    if CACHE.with(|c| { let c = c.borrow(); c.0 == bg && c.1 == key }) { return; }

    let soft = glass::blur(&bg, w, h, px(10).max(1) as usize);
    let mut pixels = vec![0u32; w * h];
    let mut mask = vec![0u8; w * h];
    for (x, y, bw, bh, radius) in blocks() {
        let style = glass::Style {
            radius: px(radius) as f32,
            bezel: px(20) as f32,
            refraction: px(24) as f32,
            tint: 0x0C1A2A,
            tint_alpha: 0.20,
        };
        let area = (px(x) as usize, px(y) as usize, px(bw) as usize, px(bh) as usize);
        glass::surface(&soft, w, h, area, style, &mut pixels, &mut mask);
    }
    CACHE.with(|c| *c.borrow_mut() = (bg, key));

    let screen = GetDC(hwnd);
    let dc = CreateCompatibleDC(screen);
    let Some((bmp, bits)) = backdrop::dib(screen, w as i32, h as i32) else {
        DeleteDC(dc);
        ReleaseDC(hwnd, screen);
        return;
    };
    let old_bmp = SelectObject(dc, bmp);
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, w * h);
    let bold = font(15, 700);
    let small = font(13, 500);
    let old_font = SelectObject(dc, bold);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, 0x00FFFFFF);
    let dots = DT_LEFT | DT_END_ELLIPSIS;

    // Белые кружки с цветными значками.
    for (x, y, size) in [(13, 16, 48), (0, STEP, CELL), (STEP, STEP, CELL), (13, STEP * 2 + 16, 48)] {
        plate(bits, w, h, (x, y, size, size), size / 2, 0xFFFFFF, 0.94);
    }
    icon(dc, "wifi-blue", 37, 40, 28);
    icon(dc, "bluetooth-blue", 40, STEP + 40, 34);
    icon(dc, "share-blue", STEP + 40, STEP + 40, 38);
    icon(dc, "moon-purple", 37, STEP * 2 + 40, 28);
    text(dc, "Wi-Fi", line(69, 19, 96), dots);
    text(dc, "Не", line(69, STEP * 2 + 9, 96), dots);
    text(dc, "беспокоить", line(69, STEP * 2 + 29, 100), dots);
    SelectObject(dc, small);
    text(dc, &network, line(69, 40, 96), dots);
    text(dc, "Настроить", line(69, STEP * 2 + 50, 96), dots);

    // Плеер.
    let media_x = STEP * 2;
    plate(bits, w, h, (media_x + 17, 17, 58, 58), 14, 0xFFFFFF, 0.14);
    SelectObject(dc, bold);
    let title = if media.title.is_empty() { "Не исполняется" } else { media.title.as_str() };
    text(dc, title, line(media_x + 18, 90, 142), dots);
    SelectObject(dc, small);
    text(dc, &media.artist, line(media_x + 18, 111, 142), dots);
    icon(dc, "mac-prev", media_x + 42, 150, 26);
    icon(dc, if media.playing { "mac-pause" } else { "mac-play" }, media_x + 86, 150, 26);
    icon(dc, "mac-next", media_x + 130, 150, 26);

    icon(dc, "overview", STEP * 2 + 40, STEP * 2 + 40, 34);
    icon(dc, "windows", STEP * 3 + 40, STEP * 2 + 40, 34);

    SelectObject(dc, bold);
    text(dc, "Дисплей", line(18, DISPLAY_Y + 12, 200), dots);
    text(dc, "Звук", line(18, SOUND_Y + 12, 200), dots);
    icon(dc, "chevron", WIDTH - 24, DISPLAY_Y + 23, 16);
    icon(dc, "sun", 20, DISPLAY_Y + 54, 14);
    icon(dc, "sun", WIDTH - 20, DISPLAY_Y + 54, 20);
    slider(bits, w, h, DISPLAY_Y + 54, DISPLAY_W, BRIGHT);
    icon(dc, "speaker", 18, SOUND_Y + 54, 15);
    icon(dc, "volume", 291, SOUND_Y + 54, 24);
    plate(bits, w, h, (312, SOUND_Y + 36, 36, 36), 18, 0xFFFFFF, 0.20);
    icon(dc, "control-center", 330, SOUND_Y + 54, 20); // открывает микшер
    slider(bits, w, h, SOUND_Y + 54, SOUND_W, VOLUME);

    for (i, name) in ["theme", "calculator", "timer", "camera"].into_iter().enumerate() {
        icon(dc, name, STEP * i as i32 + 40, STEP * 5 + 40, 34);
    }

    present(hwnd, dc, bits, &mask, w, h);
    SelectObject(dc, old_font);
    SelectObject(dc, old_bmp);
    DeleteObject(bold);
    DeleteObject(small);
    DeleteObject(bmp);
    DeleteDC(dc);
    ReleaseDC(hwnd, screen);
}

unsafe fn slide(x: i32, finish: bool) {
    let length = if DRAG == 1 { DISPLAY_W } else { SOUND_W };
    let v = ((x - px(TRACK_X)) as f32 / px(length) as f32).clamp(0.0, 1.0);
    if DRAG == 1 {
        BRIGHT = v;
        // DDC/CI медленный: не чаще раза в 120 мс.
        let now = GetTickCount64();
        if finish || now - LAST_SET.with(Cell::get) > 120 {
            LAST_SET.with(|c| c.set(now));
            display::set_brightness(WINDOW, v);
        }
    } else {
        VOLUME = v;
        volume(Some(v));
    }
    paint(WINDOW);
}

// Закрывает Пункт управления и открывает подробную шторку.
unsafe fn switch_to(panel: unsafe fn()) {
    DestroyWindow(WINDOW);
    panel();
    PostMessageW(FindWindowW(wide("RustTopBar").as_ptr(), null()), WM_TIMER, 1, 0);
}

unsafe fn click(hwnd: HWND, x: i32, y: i32) {
    // Физические пиксели в логические единицы.
    let (lx, ly) = (x * 96 / px(96), y * 96 / px(96));
    let inside = |b: &(i32, i32, i32, i32, i32)| lx >= b.0 && lx < b.0 + b.2 && ly >= b.1 && ly < b.1 + b.3;
    let Some(block) = blocks().iter().position(inside) else {
        DestroyWindow(hwnd); // щелчок между блоками
        return;
    };
    match block {
        0 => open("ms-availablenetworks:"),
        1 => {
            if !(128..176).contains(&ly) { return; }
            let button = (lx - STEP * 2 - 20) / 44;
            send(&[match button { 0 => VK_MEDIA_PREV_TRACK, 1 => VK_MEDIA_PLAY_PAUSE, _ => VK_MEDIA_NEXT_TRACK }]);
        }
        2 => open("ms-settings:bluetooth"),
        3 => open("ms-settings:crossdevice"),
        4 => open("ms-settings:quiethours"),
        5 => send(&[VK_LWIN, VK_TAB]),
        6 => send(&[VK_LWIN, b'K' as u16]),
        7 => if ly < DISPLAY_Y + 36 {
            if lx > WIDTH - 60 { switch_to(display::toggle); }
        } else if BRIGHT >= 0.0 {
            DRAG = 1;
            SetCapture(hwnd);
            slide(x, false);
        },
        8 => if lx >= 275 {
            switch_to(sound::toggle);
        } else if ly >= SOUND_Y + 36 {
            DRAG = 2;
            SetCapture(hwnd);
            slide(x, false);
        },
        9 => toggle_theme(),
        10 => open("calc.exe"),
        11 => open("ms-clock:"),
        _ => { DestroyWindow(hwnd); open("ms-screenclip:"); }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_TIMER => paint(hwnd),
        WM_LBUTTONDOWN => click(hwnd, x, y),
        WM_MOUSEMOVE => if DRAG != 0 { slide(x, false) },
        WM_LBUTTONUP => if DRAG != 0 {
            slide(x, true);
            DRAG = 0;
            ReleaseCapture();
        },
        WM_ACTIVATE if w & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_KEYDOWN if w == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
        WM_DESTROY => {
            WINDOW = null_mut();
            DRAG = 0;
            CACHE.with(|c| *c.borrow_mut() = (Vec::new(), String::new()));
            PostMessageW(FindWindowW(wide("RustTopBar").as_ptr(), null()), WM_TIMER, 1, 0);
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

pub unsafe fn toggle() {
    if !WINDOW.is_null() { DestroyWindow(WINDOW); return; }
    media::start();
    CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
    let class = wide("RustControlCenter");
    let instance = GetModuleHandleW(null());
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);

    let title = wide("Пункт управления");
    WINDOW = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        class.as_ptr(), title.as_ptr(), WS_POPUP,
        GetSystemMetrics(SM_CXSCREEN) - px(WIDTH) - px(12), px(crate::HEIGHT + 8), px(WIDTH), px(HEIGHT),
        null_mut(), null_mut(), instance, null(),
    );
    LIVE.with(|l| l.set(backdrop::exclude(WINDOW)));
    VOLUME = volume(None);
    BRIGHT = display::brightness(WINDOW);
    NETWORK.with(|n| *n.borrow_mut() = network_name());
    paint(WINDOW);
    ShowWindow(WINDOW, SW_SHOW);
    SetForegroundWindow(WINDOW);
    SetTimer(WINDOW, 1, 100, None);
}
