#![windows_subsystem = "windows"]

mod control;
use std::{mem::{size_of, zeroed}, ptr::{null, null_mut}};

thread_local! {
    static APPLE_SVG_TREE: std::cell::OnceCell<Option<resvg::usvg::Tree>> = const { std::cell::OnceCell::new() };
}
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    System::SystemInformation::*,
    UI::HiDpi::*, UI::Input::KeyboardAndMouse::*, UI::Shell::*,
    UI::WindowsAndMessaging::*,
};

const HEIGHT: i32 = 34; // высота панели при масштабе 100%
const APPBAR_MSG: u32 = WM_APP + 1;

struct State {
    title: String,
    scale: i32, // DPI
    target: HWND,
    zones: [(i32, i32); 6],
}

static mut STATE: State = State { title: String::new(), scale: 96, target: null_mut(), zones: [(0, 0); 6] };

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
unsafe fn state() -> &'static mut State { &mut *std::ptr::addr_of_mut!(STATE) }
unsafe fn px(v: i32) -> i32 { v * state().scale / 96 }

unsafe fn update(hwnd: HWND) {
    let s = state();
    // Название активного окна
    let active = GetForegroundWindow();
    if active != hwnd && !active.is_null() {
        s.target = active;
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(active, buf.as_mut_ptr(), 256);
        s.title = String::from_utf16_lossy(&buf[..n as usize]);
    }
    paint(hwnd);
}

unsafe fn text(dc: HDC, s: &str, mut r: RECT, flags: u32) {
    let w = wide(s);
    DrawTextW(dc, w.as_ptr(), -1, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
}

// Рендерим готовый SVG-логотип Apple в текущем DPI, без растягивания маленькой картинки.
unsafe fn draw_apple(dc: HDC, x: i32, y: i32, side: i32) {
    APPLE_SVG_TREE.with(|cache| {
        let tree = cache.get_or_init(|| {
            let options = resvg::usvg::Options::default();
            resvg::usvg::Tree::from_data(include_bytes!("../assets/apple.svg"), &options).ok()
        });
        let Some(tree) = tree.as_ref() else { return; };

        let size = side.max(1) as u32;
        let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(size, size) else { return; };
        let svg_size = tree.size();
        let transform = resvg::tiny_skia::Transform::from_scale(
            size as f32 / svg_size.width(),
            size as f32 / svg_size.height(),
        );
        resvg::render(tree, transform, &mut pixmap.as_mut());

        // Пиксели SVG белые с прозрачностью; сохраняем сглаживание краёв.
        for (index, pixel) in pixmap.data().chunks_exact(4).enumerate() {
            let alpha = pixel[3] as u32;
            if alpha == 0 { continue; }
            let color = alpha | (alpha << 8) | (alpha << 16);
            let dx = (index as u32 % size) as i32;
            let dy = (index as u32 / size) as i32;
            unsafe { SetPixelV(dc, x + dx, y + dy, color); }
        }
    });
}

unsafe fn font(name: &str, size: i32, weight: i32) -> HFONT {
    let face = wide(name);
    CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr())
}

unsafe fn measure(dc: HDC, s: &str) -> i32 {
    let w = wide(s);
    let mut size: SIZE = zeroed();
    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut size);
    size.cx
}

unsafe fn paint(hwnd: HWND) {
    let screen = GetDC(hwnd);
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    let dc = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, r.right, r.bottom);
    let old_bmp = SelectObject(dc, bmp);
    FillRect(dc, &r, GetStockObject(BLACK_BRUSH));

    let normal = font("Inter", 16, 500);
    let bold = font("Inter", 16, 700);
    let small = font("Inter", 13, 700);
    let icons = font("Segoe Fluent Icons", 18, 400);
    let old_font = SelectObject(dc, normal);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, 0x00FFFFFF);
    let s = state();

    let app = s.title.rsplit(|c| c == '-' || c == '–' || c == '—').next().unwrap_or("").trim();
    let app: String = if app.is_empty() { "Проводник".into() } else { app.chars().take(24).collect() };
    // Apple — первая кнопка меню; логотип загружается из готового SVG-файла.
    let labels = ["Файл", "Правка", "Вид", "Окно", "Справка"];
    let mut x = px(10);
    let apple_width = px(36);
    s.zones[0] = (x, x + apple_width);
    draw_apple(dc, x + px(8), (r.bottom - px(20)) / 2, px(20));
    x += apple_width;

    SelectObject(dc, bold);
    let app_width = measure(dc, &app) + px(24);
    text(dc, &app, RECT { left: x, right: x + app_width, ..r }, DT_CENTER);
    x += app_width;
    SelectObject(dc, normal);

    for (i, label) in labels.iter().enumerate() {
        let width = measure(dc, label) + px(24);
        s.zones[i + 1] = (x, x + width);
        text(dc, label, RECT { left: x, right: x + width, ..r }, DT_CENTER);
        x += width;
    }

    let mut t: SYSTEMTIME = zeroed();
    GetLocalTime(&mut t);
    let days = ["Вс", "Пн", "Вт", "Ср", "Чт", "Пт", "Сб"];
    let months = ["янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек."];
    let date = format!("{}, {} {}  {:02}:{:02}", days[t.wDayOfWeek as usize], t.wDay, months[t.wMonth as usize - 1], t.wHour, t.wMinute);
    let cy = r.bottom / 2;
    let mut x = r.right - px(16) - measure(dc, &date);
    text(dc, &date, RECT { left: x, right: r.right, ..r }, DT_LEFT); RIGHT[0] = x;

    SelectObject(dc, icons);
    for glyph in ["\u{E9E9}", "\u{E702}", "\u{E721}", "\u{E701}", "\u{E767}", "\u{E708}"] {
        x -= px(38);
        text(dc, glyph, RECT { left: x, right: x + px(28), ..r }, DT_CENTER); RIGHT[1 + ["\u{E9E9}", "\u{E702}", "\u{E721}", "\u{E701}", "\u{E767}", "\u{E708}"].iter().position(|g| *g == glyph).unwrap()] = x;
    }

    x -= px(42);
    let pen = CreatePen(PS_SOLID, px(1).max(1), 0x00FFFFFF);
    let old_pen = SelectObject(dc, pen);
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    RoundRect(dc, x, cy - px(10), x + px(30), cy + px(10), px(8), px(8));
    SelectObject(dc, small);
    text(dc, layout(s.target), RECT { left: x, right: x + px(30), ..r }, DT_CENTER); RIGHT[7] = x;

    present(hwnd, dc, r.right, r.bottom);

    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_font);
    SelectObject(dc, old_bmp);
    for f in [normal, bold, small, icons] { DeleteObject(f); }
    DeleteObject(pen);
    DeleteObject(bmp);
    DeleteDC(dc);
    ReleaseDC(hwnd, screen);
}

// Чёрный фон становится прозрачным
unsafe fn present(hwnd: HWND, src: HDC, w: i32, h: i32) {
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let dc = CreateCompatibleDC(src);
    let bmp = CreateDIBSection(src, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() { DeleteDC(dc); return; }
    let old = SelectObject(dc, bmp);
    BitBlt(dc, 0, 0, w, h, src, 0, 0, SRCCOPY);
    GdiFlush();
    for p in std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize) {
        let a = (*p & 0xFF).max((*p >> 8) & 0xFF).max((*p >> 16) & 0xFF).max(1);
        *p = (*p & 0x00FFFFFF) | (a << 24);
    }
    let size = SIZE { cx: w, cy: h };
    let zero = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    UpdateLayeredWindow(hwnd, null_mut(), null(), &size, dc, &zero, 0, &blend, ULW_ALPHA);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
}

unsafe fn appbar(hwnd: HWND) -> APPBARDATA {
    let mut d: APPBARDATA = zeroed();
    d.cbSize = size_of::<APPBARDATA>() as u32;
    d.hWnd = hwnd;
    d.uCallbackMessage = APPBAR_MSG;
    d
}

// Резервирует место сверху, чтобы окна не залезали под панель
unsafe fn dock(hwnd: HWND) {
    let mut d = appbar(hwnd);
    d.uEdge = ABE_TOP;
    d.rc = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: px(HEIGHT) };
    SHAppBarMessage(ABM_QUERYPOS, &mut d);
    d.rc.bottom = d.rc.top + px(HEIGHT);
    SHAppBarMessage(ABM_SETPOS, &mut d);
    MoveWindow(hwnd, d.rc.left, d.rc.top, d.rc.right - d.rc.left, d.rc.bottom - d.rc.top, 1);
}

unsafe fn layout(target: HWND) -> &'static str {
    let thread = GetWindowThreadProcessId(target, null_mut());
    match GetKeyboardLayout(thread) as usize & 0xFFFF {
        0x419 => "РУ",
        0x422 => "УК",
        _ => "EN",
    }
}

unsafe fn send(keys: &[u16]) {
    let mut input = Vec::new();
    let down = keys.iter().map(|k| (*k, 0));
    let up = keys.iter().rev().map(|k| (*k, KEYEVENTF_KEYUP));
    for (key, flags) in down.chain(up) {
        let mut i: INPUT = zeroed();
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki.wVk = key;
        i.Anonymous.ki.dwFlags = flags;
        input.push(i);
    }
    SendInput(input.len() as u32, input.as_ptr(), size_of::<INPUT>() as i32);
}

unsafe fn open_menu(hwnd: HWND, index: usize) {
    let items: &[&str] = match index {
        0 => &["Пуск", "Параметры", "Диспетчер задач", "Закрыть панель"],
        1 => &["Новый", "Открыть", "Сохранить", "Закрыть окно"],
        2 => &["Отменить", "Вырезать", "Копировать", "Вставить", "Выделить всё"],
        3 => &["Увеличить", "Уменьшить", "Полный экран"],
        4 => &["Свернуть", "Развернуть", "Восстановить"],
        _ => &["Справка"],
    };
    let target = state().target;
    let menu = CreatePopupMenu();
    for (i, item) in items.iter().enumerate() {
        let w = wide(item);
        AppendMenuW(menu, MF_STRING, i + 1, w.as_ptr());
    }
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD, state().zones[index].0, px(HEIGHT), 0, hwnd, null());
    DestroyMenu(menu);
    if cmd == 0 { return; }
    SetForegroundWindow(target);
    let (c, n) = (VK_CONTROL, cmd as usize - 1);
    match index {
        0 => match n {
            0 => send(&[VK_LWIN]),
            1 => send(&[VK_LWIN, b'I' as u16]),
            2 => send(&[c, VK_SHIFT, VK_ESCAPE]),
            _ => { DestroyWindow(hwnd); }
        },
        1 => send([&[c, b'N' as u16], &[c, b'O' as u16], &[c, b'S' as u16], &[VK_MENU, VK_F4]][n]),
        2 => send(&[c, b"ZXCVA"[n] as u16]),
        3 => send([&[c, VK_OEM_PLUS][..], &[c, VK_OEM_MINUS][..], &[VK_F11][..]][n]),
        4 => { ShowWindow(target, [SW_MINIMIZE, SW_MAXIMIZE, SW_RESTORE][n]); }
        _ => send(&[VK_F1]),
    }
}

static mut RIGHT: [i32; 8] = [0; 8];

unsafe fn open(what: &str) {
    let (op, file) = (wide("open"), wide(what));
    ShellExecuteW(null_mut(), op.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL);
}

unsafe fn click_right(x: i32) {
    let zones = RIGHT;
    if x >= zones[0] { send(&[VK_LWIN, b'N' as u16]); return; }
    for i in 1..8 {
        if x < zones[i] || x >= zones[i] + px(38) { continue; }
        match i {
            1 => control::toggle(),
            2 => open("ms-settings:bluetooth"),
            3 => send(&[VK_LWIN, b'S' as u16]),
            4 => open("ms-availablenetworks:"),
            5 => open("sndvol.exe"),
            6 => open("ms-settings:quiethours"),
            _ => send(&[VK_LWIN, VK_SPACE]),
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => update(hwnd), WM_MOUSEWHEEL => send(&[if ((w >> 16) as u16 as i16) > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN }]),
        WM_LBUTTONUP => {
            let x = (l & 0xFFFF) as i32;
            let hit = state().zones.iter().position(|z| x >= z.0 && x < z.1);
            if let Some(i) = hit { open_menu(hwnd, i); }
            else { click_right(x); }
        }
        // Прячемся, когда игра или видео на весь экран
        APPBAR_MSG if w as u32 == ABN_FULLSCREENAPP => {
            ShowWindow(hwnd, if l != 0 { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        APPBAR_MSG if w as u32 == ABN_POSCHANGED => dock(hwnd),
        WM_DISPLAYCHANGE => dock(hwnd),
        WM_DESTROY => {
            SHAppBarMessage(ABM_REMOVE, &mut appbar(hwnd));
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        state().scale = GetDpiForSystem() as i32;
        let class = wide("RustTopBar");
        let instance = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class.as_ptr(), class.as_ptr(), WS_POPUP,
            0, 0, 0, 0, null_mut(), null_mut(), instance, null(),
        );
        SHAppBarMessage(ABM_NEW, &mut appbar(hwnd));
        dock(hwnd);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        update(hwnd);
        SetTimer(hwnd, 1, 1000, None);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
