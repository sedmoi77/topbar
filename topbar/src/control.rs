use std::{ffi::c_void, mem::{transmute_copy, zeroed}, ptr::{null, null_mut}};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Devices::Display::*, Foundation::*, Graphics::{Dwm::*, Gdi::*},
    System::{Com::*, LibraryLoader::GetModuleHandleW},
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use crate::{draw_svg_icon, font, media, open, px, send, text, wide};

static mut WINDOW: HWND = null_mut();
static mut VOLUME: f32 = 0.0;
static mut BRIGHT: f32 = -1.0; // -1: монитор не поддерживает
static mut DRAG: u8 = 0;
static mut ACRYLIC: bool = false;

const PANEL_WIDTH: i32 = 456;
const PANEL_HEIGHT: i32 = 632;

#[repr(C)]
struct DwmMargins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: *const c_void, size: u32) -> i32;
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const DwmMargins) -> i32;
}

// Native Windows 11 system backdrop: transient-window acrylic.
// DWM renders the blurred desktop behind this non-layered popup.
unsafe fn enable_acrylic(hwnd: HWND) -> bool {
    let dark: i32 = 1;
    let backdrop: i32 = 3; // DWMSBT_TRANSIENTWINDOW (Acrylic)
    let corner: i32 = 2;   // DWMWCP_ROUND

    let dark_ok = DwmSetWindowAttribute(
        hwnd, 20, &dark as *const _ as *const _, std::mem::size_of::<i32>() as u32
    ) == 0;
    let backdrop_ok = DwmSetWindowAttribute(
        hwnd, 38, &backdrop as *const _ as *const _, std::mem::size_of::<i32>() as u32
    ) == 0;
    let _ = DwmSetWindowAttribute(
        hwnd, 33, &corner as *const _ as *const _, std::mem::size_of::<i32>() as u32
    );

    let margins = DwmMargins { left: -1, right: -1, top: -1, bottom: -1 };
    let frame_ok = DwmExtendFrameIntoClientArea(hwnd, &margins) == 0;
    dark_ok && backdrop_ok && frame_ok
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
    // Per-pixel premultiplied-alpha surface: the DWM acrylic backdrop remains
    // visible through the card instead of being covered by an opaque GDI brush.
    let width = r.right - r.left;
    let height = r.bottom - r.top;
    if width <= 0 || height <= 0 { return; }

    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut std::ffi::c_void = null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bitmap.is_null() || bits.is_null() {
        if !bitmap.is_null() { DeleteObject(bitmap); }
        return;
    }

    let source = CreateCompatibleDC(dc);
    if source.is_null() {
        DeleteObject(bitmap);
        return;
    }
    let old = SelectObject(source, bitmap);
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
    let corner = px(radius).min(width.min(height) / 2) as f32;

    for y in 0..height {
        for x in 0..width {
            let cx = if (x as f32) < corner { corner } else if (x as f32) > width as f32 - corner { width as f32 - corner } else { x as f32 };
            let cy = if (y as f32) < corner { corner } else if (y as f32) > height as f32 - corner { height as f32 - corner } else { y as f32 };
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let distance = (dx * dx + dy * dy).sqrt();
            let coverage = (corner + 0.65 - distance).clamp(0.0, 1.0);

            let edge = y < px(1) || x < px(1) || x >= width - px(1) || y >= height - px(1);
            let shine = if y < px(2) { 34.0 } else { 0.0 };
            let alpha = ((if edge { 118.0 } else { 62.0 + shine }) * coverage).round() as u8;
            let shade = if y < height / 2 { 236u16 } else { 190u16 };
            let i = ((y * width + x) * 4) as usize;
            // Cool graphite glass, premultiplied BGRA for AlphaBlend.
            pixels[i] = (shade * alpha as u16 / 255) as u8;
            pixels[i + 1] = ((shade + 4).min(255) * alpha as u16 / 255) as u8;
            pixels[i + 2] = ((shade + 10).min(255) * alpha as u16 / 255) as u8;
            pixels[i + 3] = alpha;
        }
    }

    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    AlphaBlend(dc, r.left, r.top, width, height, source, 0, 0, width, height, blend);
    SelectObject(source, old);
    DeleteObject(bitmap);
    DeleteDC(source);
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
    icon: &'static str,
    name: &str,
    sub: &str,
    bold: HFONT,
    small: HFONT,
) {
    glass_card(dc, rect(x, y, 194, 70), 14);
    round(dc, rect(x + 13, y + 15, 40, 40), 12, 0x004B5662);
    outline(dc, rect(x + 13, y + 15, 40, 40), 12, 0x008A9AAA);
    draw_svg_icon(dc, icon, px(x + 13), px(y + 15), px(40));
    label(dc, name, bold, rect(x + 64, y + 12, 118, 24), 0x00FFFFFF, DT_LEFT);
    label(dc, sub, small, rect(x + 64, y + 37, 120, 20), 0x00D0CCC5, DT_LEFT);
}

unsafe fn draw_slider(
    dc: HDC,
    y: i32,
    icon: &'static str,
    name: &str,
    value: f32,
    bold: HFONT,
    small: HFONT,
) {
    glass_card(dc, rect(16, y, 400, 82), 15);
    draw_svg_icon(dc, icon, px(29), px(y + 8), px(26));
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
        round(dc, all, 0, 0x00252B33);
    } else {
        glass_card(dc, all, 28);
        outline(dc, all, 28, 0x007F8D9C);
    }

    SetBkMode(dc, TRANSPARENT as i32);
    let title = font("Segoe UI Variable Display", 22, 600);
    let bold = font("Segoe UI Variable", 15, 600);
    let small = font("Segoe UI Variable", 13, 400);

    label(dc, "Пункт управления", title, rect(20, 12, 270, 30), 0x00FFFFFF, DT_LEFT);
    label(dc, "Быстрые настройки", small, rect(21, 39, 260, 20), 0x00D0CCC5, DT_LEFT);

    // Сетка быстрых действий: две колонки, три ряда.
    draw_tile(dc, 16, 64,  "wifi", "Wi-Fi", "Доступные сети", bold, small);
    draw_tile(dc, 222, 64, "bluetooth", "Bluetooth", "Устройства", bold, small);
    draw_tile(dc, 16, 146, "share", "Обмен", "С устройствами", bold, small);
    draw_tile(dc, 222, 146, "moon-stars", "Не беспокоить", "Уведомления", bold, small);
    draw_tile(dc, 16, 228, "grid", "Обзор окон", "Рабочие столы", bold, small);
    draw_tile(dc, 222, 228, "display", "Проекция", "Подключить экран", bold, small);

    draw_slider(dc, 310, "brightness", "Яркость", BRIGHT, bold, small);
    draw_slider(dc, 404, "volume", "Звук", VOLUME, bold, small);

    let media_state = media::snapshot();
    glass_card(dc, rect(16, 498, 424, 118), 18);
    label(dc, "Сейчас играет", bold, rect(30, 508, 180, 23), 0x00FFFFFF, DT_LEFT);

    let track = if media_state.title.is_empty() {
        "Нет активного воспроизведения".to_string()
    } else {
        media_state.title.chars().take(34).collect()
    };
    let artist = if media_state.artist.is_empty() {
        if media_state.source.is_empty() { "Запусти музыку в приложении".to_string() }
        else { media_state.source.chars().take(38).collect() }
    } else {
        media_state.artist.chars().take(38).collect()
    };
    label(dc, &track, bold, rect(30, 536, 240, 25), 0x00FFFFFF, DT_LEFT | DT_END_ELLIPSIS);
    label(dc, &artist, small, rect(30, 562, 240, 22), 0x00C8D0D8, DT_LEFT | DT_END_ELLIPSIS);

    for (x, icon) in [(282, "previous"), (336, if media_state.playing { "pause" } else { "play" }), (390, "next")] {
        round(dc, rect(x, 544, 42, 42), 14, 0x004B5662);
        outline(dc, rect(x, 544, 42, 42), 14, 0x008A9AAA);
        draw_svg_icon(dc, icon, px(x + 9), px(553), px(24));
    }

    for f in [title, bold, small] {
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
    } else if (498..616).contains(&y) {
        if (282..324).contains(&x) { send(&[VK_MEDIA_PREV_TRACK]); }
        else if (336..378).contains(&x) { send(&[VK_MEDIA_PLAY_PAUSE]); }
        else if (390..432).contains(&x) { send(&[VK_MEDIA_NEXT_TRACK]); }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => paint(hwnd),
        WM_TIMER => { InvalidateRect(hwnd, null(), 0); }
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

    let (w, h) = (px(PANEL_WIDTH), px(PANEL_HEIGHT));
    let title = wide("Пункт управления");
    WINDOW = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class.as_ptr(), title.as_ptr(), WS_POPUP,
        GetSystemMetrics(SM_CXSCREEN) - w - px(8), px(crate::HEIGHT + 6), w, h,
        null_mut(), null_mut(), instance, null(),
    );

    ACRYLIC = enable_acrylic(WINDOW);
    media::start();

    VOLUME = volume(None);
    BRIGHT = brightness(None);
    SetTimer(WINDOW, 1, 1000, None);
    ShowWindow(WINDOW, SW_SHOW);
    SetForegroundWindow(WINDOW);
    InvalidateRect(WINDOW, null(), 1);
}