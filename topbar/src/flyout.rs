//! Общая основа стеклянных шторок («Дисплей», «Звук»).
use std::{cell::RefCell, collections::HashMap, mem::zeroed, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};
use crate::{backdrop, glass, present, px, wide};

pub const WIDTH: i32 = 420;

thread_local! {
    // Для каждой шторки: видит ли она живой фон и что нарисовано в прошлый раз.
    static STATE: RefCell<HashMap<isize, (bool, Vec<u32>, String)>> = RefCell::new(HashMap::new());
}

pub type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

pub unsafe fn create(class: &str, proc: Proc, height: i32) -> HWND {
    let class = wide(class);
    let instance = GetModuleHandleW(null());
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        class.as_ptr(), class.as_ptr(), WS_POPUP,
        GetSystemMetrics(SM_CXSCREEN) - px(WIDTH + 12), px(crate::HEIGHT + 8), px(WIDTH), px(height),
        null_mut(), null_mut(), instance, null(),
    );
    let live = backdrop::exclude(hwnd);
    STATE.with(|s| s.borrow_mut().insert(hwnd as isize, (live, Vec::new(), String::new())));
    hwnd
}

pub unsafe fn show(hwnd: HWND) {
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetTimer(hwnd, 1, 100, None);
}

/// Вызывать из WM_DESTROY: забывает шторку и убирает подсветку значка на панели.
pub unsafe fn closed(hwnd: HWND) {
    STATE.with(|s| s.borrow_mut().remove(&(hwnd as isize)));
    let bar = FindWindowW(wide("RustTopBar").as_ptr(), null());
    PostMessageW(bar, WM_TIMER, 1, 0);
}

/// Рисует стекло и содержимое поверх него. `key` описывает содержимое:
/// пока не изменились ни он, ни фон, окно не перерисовывается.
pub unsafe fn render(hwnd: HWND, key: String, draw: impl FnOnce(HDC, *mut u32, usize, usize)) {
    let live = STATE.with(|s| s.borrow().get(&(hwnd as isize)).map(|v| v.0));
    let Some(live) = live else { return; };
    let Some((bg, w, h)) = backdrop::capture(hwnd, live) else { return; };
    let same = STATE.with(|s| s.borrow().get(&(hwnd as isize)).is_some_and(|v| v.1 == bg && v.2 == key));
    if same { return; }

    let style = glass::Style {
        radius: px(30) as f32,
        bezel: px(24) as f32,
        refraction: px(30) as f32,
        tint: 0x0E1A22,
        tint_alpha: 0.24,
    };
    let mut pixels = vec![0u32; w * h];
    let mut mask = vec![0u8; w * h];
    let soft = glass::blur(&bg, w, h, px(10).max(1) as usize);
    glass::surface(&soft, w, h, (0, 0, w, h), style, &mut pixels, &mut mask);
    STATE.with(|s| {
        if let Some(v) = s.borrow_mut().get_mut(&(hwnd as isize)) {
            v.1 = bg;
            v.2 = key;
        }
    });

    let screen = GetDC(hwnd);
    let dc = CreateCompatibleDC(screen);
    if let Some((bmp, bits)) = backdrop::dib(screen, w as i32, h as i32) {
        let old = SelectObject(dc, bmp);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, w * h);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FFFFFF);
        draw(dc, bits, w, h);
        present(hwnd, dc, bits, &mask, w, h);
        SelectObject(dc, old);
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    ReleaseDC(hwnd, screen);
}

/// Плашка в логических координатах (для полос и бегунков).
pub unsafe fn bar(bits: *mut u32, w: usize, h: usize, (x, y, bw, bh): (i32, i32, i32, i32), color: u32, alpha: f32) {
    GdiFlush();
    let buf = std::slice::from_raw_parts_mut(bits, w * h);
    glass::plate(buf, w, h, (px(x), px(y), px(bw), px(bh)), px(bh.min(bw)) as f32 / 2.0, color, alpha);
}
