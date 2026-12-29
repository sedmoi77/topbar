//! Менеджер сцен: на рабочем столе окна одного приложения, остальные
//! приложения свёрнуты и показаны миниатюрами в стеклянной полосе слева.
//! Здесь же расстановка окон по половинам и четвертям экрана.
use std::{cell::RefCell, ffi::c_void, mem::{size_of, zeroed}, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentProcessId},
    UI::Shell::*, UI::WindowsAndMessaging::*,
};
use crate::{appbar, backdrop, font, glass, present, px, text, wide};

const STRIP: i32 = 190;
const CARD_W: i32 = 160;
const CARD_H: i32 = 112;
const GAP: i32 = 14;
const THUMB_W: i32 = 144;
const THUMB_H: i32 = 76;
const MAX_CARDS: usize = 6;

#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> i32;
}
#[link(name = "dwmapi")]
extern "system" {
    fn DwmGetWindowAttribute(hwnd: HWND, attribute: u32, value: *mut c_void, size: u32) -> i32;
}

struct Snapshot {
    hwnd: HWND,
    w: i32,
    h: i32,
    pixels: Vec<u32>,
}

#[derive(Default)]
struct Stage {
    strip: isize,
    live: bool,
    active: u32,                 // процесс на сцене
    recent: Vec<u32>,            // порядок приложений, свежие первыми
    hidden: Vec<HWND>,           // свёрнутые нами окна
    snapshots: Vec<Snapshot>,
    cards: Vec<(u32, i32, i32)>, // процесс, верх и низ карточки
    drawn: (Vec<u32>, String),
}

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::new(Stage::default());
}

pub fn is_on() -> bool {
    STAGE.with(|s| s.borrow().strip != 0)
}

unsafe fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    pid
}

// Обычное окно приложения на текущем рабочем столе.
pub unsafe fn is_app_window(hwnd: HWND) -> bool {
    if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || GetWindowTextLengthW(hwnd) == 0 { return false; }
    if !GetWindow(hwnd, GW_OWNER).is_null() { return false; }
    if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 { return false; }
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(hwnd, 14, &mut cloaked as *mut _ as *mut c_void, 4);
    cloaked == 0 && pid_of(hwnd) != GetCurrentProcessId()
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
    if is_app_window(hwnd) {
        (*(data as *mut Vec<(HWND, u32)>)).push((hwnd, pid_of(hwnd)));
    }
    1
}

unsafe fn windows() -> Vec<(HWND, u32)> {
    let mut list: Vec<(HWND, u32)> = Vec::new();
    EnumWindows(Some(collect), &mut list as *mut _ as LPARAM);
    list
}

// Уменьшенная копия окна, снятая до того, как оно свернётся.
unsafe fn snapshot(hwnd: HWND) -> Option<Snapshot> {
    let mut r: RECT = zeroed();
    GetWindowRect(hwnd, &mut r);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 { return None; }
    let scale = (px(THUMB_W) as f32 / w as f32).min(px(THUMB_H) as f32 / h as f32);
    let (tw, th) = (((w as f32 * scale) as i32).max(1), ((h as f32 * scale) as i32).max(1));

    let screen = GetDC(null_mut());
    let (full_dc, small_dc) = (CreateCompatibleDC(screen), CreateCompatibleDC(screen));
    let full = backdrop::dib(screen, w, h);
    let small = backdrop::dib(screen, tw, th);
    let mut result = None;
    if let (Some((full_bmp, _)), Some((small_bmp, bits))) = (full, small) {
        let old_full = SelectObject(full_dc, full_bmp);
        let old_small = SelectObject(small_dc, small_bmp);
        if PrintWindow(hwnd, full_dc, 2) != 0 {
            SetStretchBltMode(small_dc, HALFTONE);
            StretchBlt(small_dc, 0, 0, tw, th, full_dc, 0, 0, w, h, SRCCOPY);
            GdiFlush();
            let pixels = std::slice::from_raw_parts(bits, (tw * th) as usize).to_vec();
            result = Some(Snapshot { hwnd, w: tw, h: th, pixels });
        }
        SelectObject(full_dc, old_full);
        SelectObject(small_dc, old_small);
    }
    if let Some((bmp, _)) = full { DeleteObject(bmp); }
    if let Some((bmp, _)) = small { DeleteObject(bmp); }
    DeleteDC(full_dc);
    DeleteDC(small_dc);
    ReleaseDC(null_mut(), screen);
    result
}

// Следит за активным приложением и сворачивает остальные.
unsafe fn arrange(s: &mut Stage) {
    let list = windows();
    s.hidden.retain(|&h| IsWindow(h) != 0 && IsIconic(h) != 0);
    s.snapshots.retain(|x| IsWindow(x.hwnd) != 0);
    s.recent.retain(|p| list.iter().any(|w| w.1 == *p));
    for &(_, pid) in &list {
        if !s.recent.contains(&pid) { s.recent.push(pid); }
    }

    let front = GetForegroundWindow();
    let Some(&(_, pid)) = list.iter().find(|w| w.0 == front && IsIconic(w.0) == 0) else { return; };
    if pid == s.active { return; }
    s.active = pid;
    s.recent.retain(|&p| p != pid);
    s.recent.insert(0, pid);
    for &(hwnd, other) in &list {
        if other != pid && IsIconic(hwnd) == 0 {
            if let Some(shot) = snapshot(hwnd) {
                s.snapshots.retain(|x| x.hwnd != hwnd);
                s.snapshots.push(shot);
            }
            ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            s.hidden.push(hwnd);
        }
    }
}

unsafe fn icon_of(hwnd: HWND) -> HICON {
    let mut icon = 0usize;
    SendMessageTimeoutW(hwnd, WM_GETICON, ICON_BIG as usize, 0, SMTO_ABORTIFHUNG, 50, &mut icon);
    if icon == 0 { icon = GetClassLongPtrW(hwnd, GCLP_HICON); }
    icon as HICON
}

unsafe fn paint(strip: HWND, s: &mut Stage) {
    let Some((bg, w, h)) = backdrop::capture(strip, s.live) else { return; };
    let list = windows();
    let groups: Vec<(u32, HWND)> = s.recent.iter()
        .filter(|&&p| p != s.active)
        .filter_map(|&p| list.iter().find(|x| x.1 == p).map(|x| (p, x.0)))
        .take(MAX_CARDS)
        .collect();
    let mut key = String::new();
    for &(pid, hwnd) in &groups {
        let shot = s.snapshots.iter().any(|x| x.hwnd == hwnd);
        key += &format!("{pid}:{}:{shot};", hwnd as usize);
    }
    if s.drawn.0 == bg && s.drawn.1 == key { return; }

    let total = groups.len() as i32 * (px(CARD_H) + px(GAP)) - px(GAP);
    let mut y = ((h as i32 - total) / 2).max(0);
    let soft = glass::blur(&bg, w, h, px(10).max(1) as usize);
    let mut pixels = vec![0u32; w * h];
    let mut mask = vec![0u8; w * h];
    s.cards.clear();
    for &(pid, _) in &groups {
        if y + px(CARD_H) > h as i32 { break; }
        let style = glass::Style { radius: px(18) as f32, bezel: px(16) as f32, refraction: px(20) as f32, tint: 0x0E1622, tint_alpha: 0.24 };
        glass::surface(&soft, w, h, (px(10) as usize, y as usize, px(CARD_W) as usize, px(CARD_H) as usize), style, &mut pixels, &mut mask);
        s.cards.push((pid, y, y + px(CARD_H)));
        y += px(CARD_H) + px(GAP);
    }
    s.drawn = (bg, key);

    let screen = GetDC(strip);
    let dc = CreateCompatibleDC(screen);
    if let Some((bmp, bits)) = backdrop::dib(screen, w as i32, h as i32) {
        let old = SelectObject(dc, bmp);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, w * h);
        let small = font(12, 600);
        let old_font = SelectObject(dc, small);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FFFFFF);
        for (card, &(_, hwnd)) in s.cards.iter().zip(&groups) {
            let top = card.1;
            if let Some(shot) = s.snapshots.iter().find(|x| x.hwnd == hwnd) {
                let left = px(10) + (px(CARD_W) - shot.w) / 2;
                let shot_top = top + px(8) + (px(THUMB_H) - shot.h) / 2;
                GdiFlush();
                let buf = std::slice::from_raw_parts_mut(bits, w * h);
                for row in 0..shot.h {
                    for column in 0..shot.w {
                        let (x, y) = (left + column, shot_top + row);
                        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                            buf[y as usize * w + x as usize] = shot.pixels[(row * shot.w + column) as usize];
                        }
                    }
                }
                DrawIconEx(dc, px(16), top + px(64), icon_of(hwnd), px(24), px(24), 0, null_mut(), DI_NORMAL);
            } else {
                DrawIconEx(dc, px(66), top + px(22), icon_of(hwnd), px(48), px(48), 0, null_mut(), DI_NORMAL);
            }
            let mut title = [0u16; 128];
            let n = GetWindowTextW(hwnd, title.as_mut_ptr(), 128);
            let title = String::from_utf16_lossy(&title[..n as usize]);
            text(dc, &title, RECT { left: px(20), top: top + px(88), right: px(160), bottom: top + px(108) }, DT_CENTER | DT_END_ELLIPSIS);
        }
        present(strip, dc, bits, &mask, w, h);
        SelectObject(dc, old_font);
        SelectObject(dc, old);
        DeleteObject(small);
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    ReleaseDC(strip, screen);
}

unsafe fn show_group(pid: u32) {
    let group: Vec<HWND> = windows().into_iter().filter(|w| w.1 == pid).map(|w| w.0).collect();
    for &hwnd in group.iter().rev() {
        if IsIconic(hwnd) != 0 { ShowWindow(hwnd, SW_RESTORE); }
    }
    if let Some(&first) = group.first() { SetForegroundWindow(first); }
}

// Прижимает полосу к левому краю и резервирует под неё место.
unsafe fn dock(strip: HWND) {
    let mut d = appbar(strip);
    d.uEdge = ABE_LEFT;
    d.rc = RECT { left: 0, top: px(crate::HEIGHT), right: px(STRIP), bottom: GetSystemMetrics(SM_CYSCREEN) };
    SHAppBarMessage(ABM_QUERYPOS, &mut d);
    d.rc.right = d.rc.left + px(STRIP);
    SHAppBarMessage(ABM_SETPOS, &mut d);
    MoveWindow(strip, d.rc.left, d.rc.top, d.rc.right - d.rc.left, d.rc.bottom - d.rc.top, 1);
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => STAGE.with(|s| {
            // try_borrow: пока окна сворачиваются, сообщения могут прийти повторно.
            if let Ok(mut s) = s.try_borrow_mut() {
                arrange(&mut s);
                paint(hwnd, &mut s);
            }
        }),
        WM_LBUTTONUP => {
            let y = (l >> 16) as u16 as i16 as i32;
            let hit = STAGE.with(|s| s.borrow().cards.iter().find(|c| y >= c.1 && y < c.2).map(|c| c.0));
            if let Some(pid) = hit { show_group(pid); }
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

/// Полноэкранные игры и видео: полосу прячем.
pub unsafe fn set_hidden(hide: bool) {
    let strip = STAGE.with(|s| s.borrow().strip) as HWND;
    if !strip.is_null() { ShowWindow(strip, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE }); }
}

/// Выключает режим и возвращает все свёрнутые окна.
pub unsafe fn disable() {
    let old = STAGE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    if old.strip == 0 { return; }
    for hwnd in old.hidden {
        if IsIconic(hwnd) != 0 { ShowWindow(hwnd, SW_RESTORE); }
    }
    let strip = old.strip as HWND;
    SHAppBarMessage(ABM_REMOVE, &mut appbar(strip));
    DestroyWindow(strip);
}

pub unsafe fn toggle() {
    if is_on() {
        disable();
        return;
    }
    let class = wide("RustStageStrip");
    let instance = GetModuleHandleW(null());
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(proc);
    wc.hInstance = instance;
    wc.lpszClassName = class.as_ptr();
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    RegisterClassW(&wc);
    let strip = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
        class.as_ptr(), class.as_ptr(), WS_POPUP,
        0, 0, 0, 0, null_mut(), null_mut(), instance, null(),
    );
    let live = backdrop::exclude(strip);
    STAGE.with(|s| {
        let mut s = s.borrow_mut();
        s.strip = strip as isize;
        s.live = live;
    });
    SHAppBarMessage(ABM_NEW, &mut appbar(strip));
    dock(strip);
    ShowWindow(strip, SW_SHOWNOACTIVATE);
    SetTimer(strip, 1, 300, None);
}

/// Ставит окно в часть рабочей области: (колонка, строка, ширина, высота) в половинах.
pub unsafe fn tile(hwnd: HWND, (column, row, width, height): (i32, i32, i32, i32)) {
    if !is_app_window(hwnd) { return; }
    ShowWindow(hwnd, SW_RESTORE);
    let mut area: RECT = zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as *mut c_void, 0);
    let (half_w, half_h) = ((area.right - area.left) / 2, (area.bottom - area.top) / 2);
    // У окон Windows есть невидимая рамка, учитываем её, чтобы не было щелей.
    let (mut outer, mut visible): (RECT, RECT) = (zeroed(), zeroed());
    GetWindowRect(hwnd, &mut outer);
    if DwmGetWindowAttribute(hwnd, 9, &mut visible as *mut _ as *mut c_void, size_of::<RECT>() as u32) != 0 {
        visible = outer;
    }
    let x = area.left + column * half_w - (visible.left - outer.left);
    let y = area.top + row * half_h - (visible.top - outer.top);
    let w = width * half_w + (visible.left - outer.left) + (outer.right - visible.right);
    let h = height * half_h + (visible.top - outer.top) + (outer.bottom - visible.bottom);
    SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER);
}
