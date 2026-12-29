//! Захват того, что находится за окном, чтобы стеклу было что преломлять.
use std::{mem::{size_of, zeroed}, ptr::null_mut};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;

/// Исключает окно из захвата экрана, иначе стекло будет снимать само себя.
/// Работает с Windows 10 2004; на более старых вернёт false.
pub unsafe fn exclude(hwnd: HWND) -> bool {
    SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
}

/// 32-битный DIB сверху вниз вместе с указателем на его пиксели.
pub unsafe fn dib(dc: HDC, w: i32, h: i32) -> Option<(HBITMAP, *mut u32)> {
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut std::ffi::c_void = null_mut();
    let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    Some((bmp, bits as *mut u32))
}

/// Снимок экрана под окном. `live == false` даёт ровный тёмный фон.
pub unsafe fn capture(hwnd: HWND, live: bool) -> Option<(Vec<u32>, usize, usize)> {
    let mut r: RECT = zeroed();
    GetWindowRect(hwnd, &mut r);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let fallback = || Some((vec![0x00303640u32; (w * h) as usize], w as usize, h as usize));
    if !live {
        return fallback();
    }
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let result = match dib(screen, w, h) {
        Some((bmp, bits)) => {
            let old = SelectObject(dc, bmp);
            let ok = BitBlt(dc, 0, 0, w, h, screen, r.left, r.top, SRCCOPY) != 0;
            GdiFlush();
            let pixels = std::slice::from_raw_parts(bits, (w * h) as usize)
                .iter()
                .map(|p| p & 0x00FFFFFF)
                .collect();
            SelectObject(dc, old);
            DeleteObject(bmp);
            if ok { Some((pixels, w as usize, h as usize)) } else { fallback() }
        }
        None => fallback(),
    };
    DeleteDC(dc);
    ReleaseDC(null_mut(), screen);
    result
}
