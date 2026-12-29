use std::{ffi::c_void, mem::{transmute_copy, zeroed}, ptr::{null, null_mut}};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Devices::Display::*, Foundation::*, Graphics::Gdi::*,
    System::Com::*, System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use crate::{font, open, px, send, text, wide};

static mut WINDOW: HWND = null_mut();
static mut VOLUME: f32 = 0.0;
static mut BRIGHT: f32 = -1.0; // -1: монитор не поддерживает
static mut DRAG: u8 = 0;
static mut ACRYLIC: bool = false;

const PANEL_WIDTH: i32 = 432;
const PANEL_HEIGHT: i32 = 614;

// SetWindowCompositionAttribute — необязательный системный API Windows.
// Если он недоступен, панель использует спокойный тёмный фон без размытия.
#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: i32,
    data: *mut c_void,
    size: usize,
}

unsafe fn enable_acrylic(hwnd: HWND) -> bool {
    let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
    if user32.is_null() {
        return false;
    }

    let entry = GetProcAddress(user32, b"SetWindowCompositionAttribute\0".as_ptr());
    let Some(entry) = entry else {
        return false;
    };

    let set_attribute: unsafe extern "system" fn(
        HWND,
        *mut WindowCompositionAttributeData,
    ) -> BOOL = transmute_copy(&entry);

    let mut policy = AccentPolicy {
        state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
        flags: 0,
        // Полупрозрачный графитовый оттенок без синего цветового акцента.
        gradient_color: 0xD91D1D1D,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttributeData {
        attribute: 19, // WCA_ACCENT_POLICY
        data: &mut policy as *mut _ as *mut c_void,
        size: std::mem::size_of::<AccentPolicy>(),
    };

    set_attribute(hwnd, &mut data) != 0
}

// Метод COM-объекта по номеру в таблице
unsafe fn method(obj: *mut c_void, n: usize) -> *const c_void {
    *(*(obj as *const *const *const c_void)).add(n)
}
unsafe fn release(obj: *mut c_void) {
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

// Яркость монитора по DDC/CI
unsafe fn brightness(set: Option<f32>) -> f32 {
    let monitor = MonitorFromWindow(WINDOW, MONITOR_DEFAULTTOPRIMARY);
    let mut m: PHYSICAL_MONITOR = zeroed();
    if GetPhysicalMonitorsFromHMONITOR(monitor, 1, &mut m) == 0 { return -1.0; }
    let handle = m.hPhysicalMonitor;
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    let mut result = -1.0;
    if GetMonitorBrightness(handle, &mut min, &mut cur, &mut max) != 0 && max > min {
        result = cur.saturating_sub(min) as f32 / (max - min) as f32;
        if let Some(v) = set {
            SetMonitorBrightness(handle, min + ((max - min) as f32 * v) as u32);
            result = v;
        }
    }
    DestroyPhysicalMonitor(handle);
    result
}

unsafe fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: px(x), top: px(y), right: px(x + w), bottom: px(y + h) }
}

unsafe fn round(dc: HDC, r: RECT, radius: i32, color: u32) {
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    RoundRect(dc, r.left, r.top, r.right, r.bottom, px(radius * 2), px(radius * 2));
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

unsafe fn outline(dc: HDC, r: RECT, radius: i32, color: u32) {
    let pen = CreatePen(PS_SOLID, px(1).max(1), color);
    let old_pen = SelectObject(dc, pen);
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    RoundRect(dc, r.left, r.top, r.right, r.bottom, px(radius * 2), px(radius * 2));
    SelectObject(dc, old_brush);
    SelectObject(dc, old_pen);
    DeleteObject(pen);
}

unsafe fn glass_card(dc: HDC, r: RECT, radius: i32) {
    // Матовые графитовые карточки с тонким светлым краем.
    round(dc, r, radius, 0x00413F3C);
    outline(dc, r, radius, 0x00716D67);
}

unsafe fn label(dc: HDC, s: &str, f: HFONT, r: RECT, color: u32, flags: u32) {
    SelectObject(dc, f);
    SetTextColor(dc, color);
    text(dc, s, r, flags);
}

unsafe fn draw_tile(
    dc: HDC,
    x: i32,
    y: i32,
    icon: &str,
    name: &str,
    sub: &str,
    bold: HFONT,
    small: HFONT,
    icons: HFONT,
) {
    glass_card(dc, rect(x, y, 194, 70), 14);
    round(dc, rect(x + 13, y + 15, 40, 40), 12, 0x005A5650);
    outline(dc, rect(x + 13, y + 15, 40, 40), 12, 0x00817B72);
    label(dc, icon, icons, rect(x + 13, y + 15, 40, 40), 0x00FFFFFF, DT_CENTER);
    label(dc, name, bold, rect(x + 64, y + 12, 118, 24), 0x00FFFFFF, DT_LEFT);
    label(dc, sub, small, rect(x + 64, y + 37, 120, 20), 0x00D0CCC5, DT_LEFT);
}

unsafe fn draw_slider(
    dc: HDC,
    y: i32,
    icon: &str,
    name: &str,
    value: f32,
    bold: HFONT,
    small: HFONT,
    icons: HFONT,
) {
    glass_card(dc, rect(16, y, 400, 82), 15);
    label(dc, icon, icons, rect(28, y + 8, 32, 30), 0x00F2F0EC, DT_CENTER);
    label(dc, name, bold, rect(66, y + 7, 220, 26), 0x00FFFFFF, DT_LEFT);

    let value_text = if value < 0.0 {
        "Недоступно".to_string()
    } else {
        format!("{:.0}%", value * 100.0)
    };
    label(dc, &value_text, small, rect(340, y + 8, 62, 24), 0x00D0CCC5, DT_RIGHT);

    round(dc, rect(28, y + 48, 374, 13), 7, 0x00615D57);
    if value >= 0.0 {
        let filled = (374.0 * value.clamp(0.0, 1.0)) as i32;
        if filled > 0 {
            round(dc, rect(28, y + 48, filled, 13), 7, 0x00E5E1DA);
        }
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    let mut all: RECT = zeroed();
    GetClientRect(hwnd, &mut all);

    if !ACRYLIC {
        round(dc, all, 0, 0x00272522);
    }

    SetBkMode(dc, TRANSPARENT as i32);
    let title = font("Inter", 20, 700);
    let bold = font("Inter", 17, 600);
    let small = font("Inter", 14, 500);
    let icons = font("Segoe Fluent Icons", 25, 400);

    label(dc, "Пункт управления", title, rect(20, 12, 270, 30), 0x00FFFFFF, DT_LEFT);
    label(dc, "Быстрые настройки", small, rect(21, 39, 260, 20), 0x00D0CCC5, DT_LEFT);

    // Сетка быстрых действий: две колонки, три ряда.
    draw_tile(dc, 16, 64,  "\u{E701}", "Wi-Fi", "Доступные сети", bold, small, icons);
    draw_tile(dc, 222, 64, "\u{E702}", "Bluetooth", "Устройства", bold, small, icons);
    draw_tile(dc, 16, 146, "\u{E72D}", "Обмен", "С устройствами", bold, small, icons);
    draw_tile(dc, 222, 146, "\u{E708}", "Не беспокоить", "Уведомления", bold, small, icons);
    draw_tile(dc, 16, 228, "\u{E7C4}", "Обзор окон", "Рабочие столы", bold, small, icons);
    draw_tile(dc, 222, 228, "\u{E7F4}", "Проекция", "Подключить экран", bold, small, icons);

    draw_slider(dc, 310, "\u{E706}", "Яркость", BRIGHT, bold, small, icons);
    draw_slider(dc, 404, "\u{E767}", "Звук", VOLUME, bold, small, icons);

    glass_card(dc, rect(16, 498, 400, 100), 15);
    label(dc, "Медиа", bold, rect(30, 515, 150, 24), 0x00FFFFFF, DT_LEFT);
    label(dc, "Управление воспроизведением", small, rect(30, 541, 170, 34), 0x00D0CCC5, DT_LEFT);

    for (x, icon) in [(208, "\u{E892}"), (268, "\u{E768}"), (328, "\u{E893}")] {
        round(dc, rect(x, 526, 44, 44), 14, 0x005A5650);
        outline(dc, rect(x, 526, 44, 44), 14, 0x00817B72);
        label(dc, icon, icons, rect(x, 526, 44, 44), 0x00FFFFFF, DT_CENTER);
    }

    for f in [title, bold, small, icons] {
        DeleteObject(f);
    }
    EndPaint(hwnd, &ps);
}

unsafe fn slide(x: i32) {
    let v = ((x - px(28)) as f32 / px(374) as f32).clamp(0.0, 1.0);
    if DRAG == 1 && BRIGHT >= 0.0 { BRIGHT = v; }
    if DRAG == 2 { VOLUME = v; volume(Some(v)); }
    InvalidateRect(WINDOW, null(), 0);
}

unsafe fn click(hwnd: HWND, x: i32, y: i32) {
    // Переводим координаты окна из физических пикселей в логические единицы.
    let (x, y) = (x * 96 / px(96), y * 96 / px(96));

    if (358..386).contains(&y) && x >= 28 && x <= 402 {
        if BRIGHT >= 0.0 {
            DRAG = 1;
            SetCapture(hwnd);
            slide(px(x));
        }
        return;
    } else if (452..480).contains(&y) && x >= 28 && x <= 402 {
        DRAG = 2;
        SetCapture(hwnd);
        slide(px(x));
        return;
    }

    if (64..134).contains(&y) {
        if x < 216 { open("ms-availablenetworks:"); }
        else { open("ms-settings:bluetooth"); }
    } else if (146..216).contains(&y) {
        if x < 216 { open("ms-settings:crossdevice"); }
        else { open("ms-settings:quiethours"); }
    } else if (228..298).contains(&y) {
        if x < 216 { send(&[VK_LWIN, VK_TAB]); }
        else { send(&[VK_LWIN, b'K' as u16]); }
    } else if (498..598).contains(&y) {
        if (208..252).contains(&x) { send(&[VK_MEDIA_PREV_TRACK]); }
        else if (268..312).contains(&x) { send(&[VK_MEDIA_PLAY_PAUSE]); }
        else if (328..372).contains(&x) { send(&[VK_MEDIA_NEXT_TRACK]); }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => { return 1; },
        WM_LBUTTONDOWN => click(hwnd, x, y),
        WM_MOUSEMOVE => if DRAG != 0 { slide(x) },
        WM_LBUTTONUP => {
            if DRAG == 1 && BRIGHT >= 0.0 { brightness(Some(BRIGHT)); }
            DRAG = 0;
            ReleaseCapture();
        }
        WM_ACTIVATE if w & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_KEYDOWN if w == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
        WM_DESTROY => {
            WINDOW = null_mut();
            ACRYLIC = false;
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

pub unsafe fn toggle() {
    if !WINDOW.is_null() { DestroyWindow(WINDOW); return; }
    CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
    let class = wide("RustControlCenter");
    let instance = GetModuleHandleW(null());
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);

    let (w, h) = (px(PANEL_WIDTH), px(PANEL_HEIGHT));
    let title = wide("Пункт управления");
    WINDOW = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class.as_ptr(), title.as_ptr(), WS_POPUP,
        GetSystemMetrics(SM_CXSCREEN) - w - px(8), px(crate::HEIGHT + 6), w, h,
        null_mut(), null_mut(), instance, null(),
    );

    ACRYLIC = enable_acrylic(WINDOW);
    SetWindowRgn(WINDOW, CreateRoundRectRgn(0, 0, w + 1, h + 1, px(36), px(36)), 0);

    VOLUME = volume(None);
    BRIGHT = brightness(None);
    ShowWindow(WINDOW, SW_SHOW);
    SetForegroundWindow(WINDOW);
    InvalidateRect(WINDOW, null(), 1);
}