$ErrorActionPreference = 'Stop'
$dir = 'D:\topbar'
$p = "$dir\src\main.rs"
$c = [IO.File]::ReadAllText($p)
if ($c -notmatch 'fn click_right') { Write-Host 'Сначала выполни прошлую команду про значки'; exit }

$control = @'
use std::{ffi::c_void, mem::{transmute_copy, zeroed}, ptr::{null, null_mut}};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Devices::Display::*, Foundation::*, Graphics::Gdi::*, System::Com::*,
    System::LibraryLoader::GetModuleHandleW, UI::Input::KeyboardAndMouse::*,
    UI::WindowsAndMessaging::*,
};
use crate::{font, open, px, send, text, wide};

static mut WINDOW: HWND = null_mut();
static mut VOLUME: f32 = 0.0;
static mut BRIGHT: f32 = -1.0; // -1: монитор не поддерживает
static mut DRAG: u8 = 0;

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
    let old = SelectObject(dc, brush);
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    RoundRect(dc, r.left, r.top, r.right, r.bottom, px(radius * 2), px(radius * 2));
    SelectObject(dc, old);
    SelectObject(dc, pen);
    DeleteObject(brush);
}

unsafe fn label(dc: HDC, s: &str, f: HFONT, r: RECT, color: u32, flags: u32) {
    SelectObject(dc, f);
    SetTextColor(dc, color);
    text(dc, s, r, flags);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let screen = BeginPaint(hwnd, &mut ps);
    let mut all: RECT = zeroed();
    GetClientRect(hwnd, &mut all);
    let dc = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, all.right, all.bottom);
    let old = SelectObject(dc, bmp);
    let (back, tile, blue, white, gray) = (0x004A2C18, 0x00653F26, 0x00F08A1E, 0x00FFFFFF, 0x00C8B4A8);
    round(dc, all, 0, back);
    SetBkMode(dc, TRANSPARENT as i32);
    let bold = font("Inter", 14, 700);
    let small = font("Inter", 12, 500);
    let icons = font("Segoe Fluent Icons", 16, 400);
    let old_font = SelectObject(dc, bold);
    let center = DT_CENTER;

    round(dc, rect(12, 12, 166, 162), 16, tile);
    for (i, (icon, name, sub)) in [("\u{E701}", "Wi-Fi", "Сети"), ("\u{E702}", "Bluetooth", "Устройства"), ("\u{E72D}", "Обмен", "С устройствами")].iter().enumerate() {
        let y = 22 + i as i32 * 50;
        round(dc, rect(22, y + 4, 34, 34), 17, blue);
        label(dc, icon, icons, rect(22, y + 4, 34, 34), white, center);
        label(dc, name, bold, rect(64, y + 3, 110, 18), white, DT_LEFT);
        label(dc, sub, small, rect(64, y + 22, 110, 16), gray, DT_LEFT);
    }
    round(dc, rect(188, 12, 140, 76), 16, tile);
    round(dc, rect(198, 33, 34, 34), 17, white);
    label(dc, "\u{E708}", icons, rect(198, 33, 34, 34), blue, center);
    label(dc, "Не беспокоить", small, rect(236, 40, 92, 20), white, DT_LEFT);
    for (x, icon, name) in [(188, "\u{E7C4}", "Окна"), (262, "\u{E7F4}", "Экран")] {
        round(dc, rect(x, 98, 66, 76), 16, tile);
        label(dc, icon, icons, rect(x, 108, 66, 32), white, center);
        label(dc, name, small, rect(x, 144, 66, 20), white, center);
    }

    for (y, name, value) in [(184, "Дисплей", BRIGHT), (262, "Звук", VOLUME)] {
        round(dc, rect(12, y, 316, 68), 16, tile);
        label(dc, name, bold, rect(24, y + 8, 200, 20), white, DT_LEFT);
        round(dc, rect(24, y + 34, 292, 24), 12, 0x007E5A42);
        if value >= 0.0 {
            let w = 24 + (268.0 * value) as i32;
            round(dc, rect(24, y + 34, w, 24), 12, white);
        } else {
            label(dc, "монитор не поддерживает", small, rect(24, y + 34, 292, 24), gray, center);
        }
    }

    round(dc, rect(12, 340, 316, 68), 16, tile);
    label(dc, "Музыка", bold, rect(24, 364, 120, 20), white, DT_LEFT);
    for (x, icon) in [(176, "\u{E892}"), (224, "\u{E768}"), (272, "\u{E893}")] {
        label(dc, icon, icons, rect(x, 354, 44, 40), white, center);
    }

    BitBlt(screen, 0, 0, all.right, all.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old_font);
    SelectObject(dc, old);
    for f in [bold, small, icons] { DeleteObject(f); }
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
}

unsafe fn slide(x: i32) {
    let v = ((x - px(36)) as f32 / px(268) as f32).clamp(0.0, 1.0);
    if DRAG == 1 && BRIGHT >= 0.0 { BRIGHT = v; }
    if DRAG == 2 { VOLUME = v; volume(Some(v)); }
    InvalidateRect(WINDOW, null(), 0);
}

unsafe fn click(hwnd: HWND, x: i32, y: i32) {
    let (x, y) = (x * 96 / px(96), y * 96 / px(96));
    if (218..242).contains(&y) { DRAG = 1; }
    else if (296..320).contains(&y) { DRAG = 2; }
    if DRAG != 0 { SetCapture(hwnd); slide(px(x)); return; }
    if x < 178 && (22..72).contains(&y) { open("ms-availablenetworks:"); }
    else if x < 178 && (72..122).contains(&y) { open("ms-settings:bluetooth"); }
    else if x < 178 && (122..174).contains(&y) { open("ms-settings:crossdevice"); }
    else if x > 188 && y < 88 { open("ms-settings:quiethours"); }
    else if (188..254).contains(&x) && (98..174).contains(&y) { send(&[VK_LWIN, VK_TAB]); }
    else if x > 262 && (98..174).contains(&y) { send(&[VK_LWIN, b'K' as u16]); }
    else if y > 340 && x > 272 { send(&[VK_MEDIA_NEXT_TRACK]); }
    else if y > 340 && x > 224 { send(&[VK_MEDIA_PLAY_PAUSE]); }
    else if y > 340 && x > 176 { send(&[VK_MEDIA_PREV_TRACK]); }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => paint(hwnd),
        WM_LBUTTONDOWN => click(hwnd, x, y),
        WM_MOUSEMOVE => if DRAG != 0 { slide(x) },
        WM_LBUTTONUP => {
            if DRAG == 1 && BRIGHT >= 0.0 { brightness(Some(BRIGHT)); }
            DRAG = 0;
            ReleaseCapture();
        }
        WM_ACTIVATE if w & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_KEYDOWN if w == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
        WM_DESTROY => WINDOW = null_mut(),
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
    let (w, h) = (px(340), px(420));
    let title = wide("Пункт управления");
    WINDOW = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        class.as_ptr(), title.as_ptr(), WS_POPUP,
        GetSystemMetrics(SM_CXSCREEN) - w - px(8), px(crate::HEIGHT + 6), w, h,
        null_mut(), null_mut(), instance, null(),
    );
    SetLayeredWindowAttributes(WINDOW, 0, 242, LWA_ALPHA);
    SetWindowRgn(WINDOW, CreateRoundRectRgn(0, 0, w + 1, h + 1, px(48), px(48)), 0);
    VOLUME = volume(None);
    BRIGHT = brightness(None);
    ShowWindow(WINDOW, SW_SHOW);
    SetForegroundWindow(WINDOW);
}
'@

[IO.File]::WriteAllText("$dir\src\control.rs", $control)
if ($c -notmatch 'mod control;') {
    $c = $c.Replace('use std::{mem', "mod control;`nuse std::{mem")
}
$c = $c.Replace('1 => send(&[VK_LWIN, b''A'' as u16]),
            2 => open', '1 => control::toggle(),
            2 => open')
$c = $c -replace "1 => send\(&\[VK_LWIN, b'A' as u16\]\),(\s+2 => open)", '1 => control::toggle(),$1'
[IO.File]::WriteAllText($p, $c)

$t = [IO.File]::ReadAllText("$dir\Cargo.toml")
if ($t -notmatch 'Win32_System_Com') {
    $t = $t.Replace('"Win32_Foundation",', '"Win32_Foundation", "Win32_Devices_Display", "Win32_System_Com",')
    [IO.File]::WriteAllText("$dir\Cargo.toml", $t)
}

Stop-Process -Name topbar -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1
Set-Location $dir
$ErrorActionPreference = 'Continue'
cargo build --release
if ($LASTEXITCODE -eq 0) { Start-Process "$dir\target\release\topbar.exe" }
