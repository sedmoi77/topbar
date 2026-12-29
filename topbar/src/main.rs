#![windows_subsystem = "windows"]

mod backdrop;
mod control;
mod display;
mod flyout;
mod sound;
mod stage;
mod glass;
mod mac;
mod media;
mod scroll;
use std::{cell::RefCell, collections::HashMap, mem::{size_of, zeroed}, ptr::{null, null_mut}};

thread_local! {
    static SVG_CACHE: RefCell<HashMap<&'static str, Option<resvg::usvg::Tree>>> =
        RefCell::new(HashMap::new());
    // Последний снимок фона и признак, что живой захват доступен.
    static BACKDROP: RefCell<Vec<u32>> = RefCell::new(Vec::new());
    static LIVE: std::cell::Cell<bool> = std::cell::Cell::new(false);
}
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    System::SystemInformation::*,
    UI::HiDpi::*, UI::Input::KeyboardAndMouse::*, UI::Shell::*,
    UI::WindowsAndMessaging::*,
};

const HEIGHT: i32 = 40; // высота панели при масштабе 100%
const APPBAR_MSG: u32 = WM_APP + 1;

// Расположения окна: колонка, строка, ширина, высота в половинах экрана.
const TILES: [(i32, i32, i32, i32); 6] = [(0, 0, 1, 2), (1, 0, 1, 2), (0, 0, 1, 1), (1, 0, 1, 1), (0, 1, 1, 1), (1, 1, 1, 1)];

// Ctrl + Alt + клавиша. Первые шесть соответствуют TILES.
unsafe fn register_hotkeys(hwnd: HWND) {
    let keys = [VK_LEFT, VK_RIGHT, b'U' as u16, b'I' as u16, b'J' as u16, b'K' as u16, b'S' as u16, b'M' as u16, VK_UP, VK_DOWN, b'R' as u16];
    for (id, key) in keys.iter().enumerate() {
        RegisterHotKey(hwnd, id as i32, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, *key as u32);
    }
}

unsafe fn hotkey(id: usize) {
    let front = GetForegroundWindow();
    match id {
        0..=5 => stage::tile(front, TILES[id]),
        6 => stage::toggle(),
        7 => send(&[VK_LWIN, VK_TAB]),
        8 => if stage::is_app_window(front) { ShowWindow(front, SW_MAXIMIZE); },
        10 => mac::toggle(),
        _ => if stage::is_app_window(front) { ShowWindow(front, SW_RESTORE); },
    }
}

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
    let mut owner = 0;
    GetWindowThreadProcessId(active, &mut owner);
    // Свои окна (шторки, меню) не считаются активным приложением.
    if owner != windows_sys::Win32::System::Threading::GetCurrentProcessId() && !active.is_null() {
        s.target = active;
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(active, buf.as_mut_ptr(), 256);
        s.title = String::from_utf16_lossy(&buf[..n as usize]);
    }
    paint(hwnd);
}

// Текст как в macOS: рисуем в 4 раза крупнее и усредняем. Получается мягкое
// сглаживание без хинтинга и цветной бахромы ClearType.
unsafe fn text(dc: HDC, s: &str, r: RECT, flags: u32) {
    const K: i32 = 4;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 { return; }
    let mut lf: LOGFONTW = zeroed();
    GetObjectW(GetCurrentObject(dc, OBJ_FONT as _), size_of::<LOGFONTW>() as i32, &mut lf as *mut _ as *mut _);
    lf.lfHeight *= K;
    lf.lfWidth = 0;

    let big_dc = CreateCompatibleDC(dc);
    let out_dc = CreateCompatibleDC(dc);
    let big = backdrop::dib(dc, w * K, h * K);
    let out = backdrop::dib(dc, w, h);
    if let (Some((big_bmp, big_bits)), Some((out_bmp, out_bits))) = (big, out) {
        let big_font = CreateFontIndirectW(&lf);
        let old_bmp = SelectObject(big_dc, big_bmp);
        let old_font = SelectObject(big_dc, big_font);
        SetBkMode(big_dc, TRANSPARENT as i32);
        SetTextColor(big_dc, 0x00FFFFFF);
        let wide_text = wide(s);
        let mut area = RECT { left: 0, top: 0, right: w * K, bottom: h * K };
        DrawTextW(big_dc, wide_text.as_ptr(), -1, &mut area, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        GdiFlush();

        let color = GetTextColor(dc); // 0x00BBGGRR
        let (red, green, blue) = (color & 255, (color >> 8) & 255, (color >> 16) & 255);
        let source = std::slice::from_raw_parts(big_bits, (w * K * h * K) as usize);
        let target = std::slice::from_raw_parts_mut(out_bits, (w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0u32;
                for dy in 0..K {
                    for dx in 0..K {
                        sum += source[((y * K + dy) * w * K + x * K + dx) as usize] & 255;
                    }
                }
                // Чуть плотнее линии, как в macOS.
                let a = ((sum as f32 / (K * K) as f32 / 255.0).powf(0.85) * 255.0) as u32;
                target[(y * w + x) as usize] =
                    (a << 24) | ((red * a / 255) << 16) | ((green * a / 255) << 8) | (blue * a / 255);
            }
        }
        let old_out = SelectObject(out_dc, out_bmp);
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        AlphaBlend(dc, r.left, r.top, w, h, out_dc, 0, 0, w, h, blend);
        SelectObject(out_dc, old_out);
        SelectObject(big_dc, old_font);
        SelectObject(big_dc, old_bmp);
        DeleteObject(big_font);
    }
    if let Some((bmp, _)) = big { DeleteObject(bmp); }
    if let Some((bmp, _)) = out { DeleteObject(bmp); }
    DeleteDC(big_dc);
    DeleteDC(out_dc);
}

// Все значки интерфейса — векторные SVG из одного набора Tabler Outline.
// Они растеризуются в нужном DPI и композируются через AlphaBlend, сохраняя сглаживание.
fn svg_source(name: &'static str) -> Option<&'static [u8]> {
    Some(match name {
        "apple" => include_bytes!("../assets/apple.svg"),
        "control-center" => include_bytes!("../assets/mac/control.svg"),
        "bluetooth" => include_bytes!("../assets/mac/bluetooth.svg"),
        "search" => include_bytes!("../assets/mac/search.svg"),
        "wifi" => include_bytes!("../assets/mac/wifi.svg"),
        "volume" => include_bytes!("../assets/mac/volume.svg"),
        "focus" | "moon-stars" => include_bytes!("../assets/mac/moon.svg"),
        "share" => include_bytes!("../assets/icons/share-network.svg"),
        "grid" => include_bytes!("../assets/icons/squares-four.svg"),
        "display" => include_bytes!("../assets/icons/monitor.svg"),
        "brightness" => include_bytes!("../assets/icons/sun.svg"),
        "previous" => include_bytes!("../assets/icons/player-track-prev.svg"),
        "play" => include_bytes!("../assets/icons/player-play.svg"),
        "pause" => include_bytes!("../assets/icons/player-pause.svg"),
        "next" => include_bytes!("../assets/icons/player-track-next.svg"),
        "monitor" => include_bytes!("../assets/mac/monitor.svg"),
        "monitor-dark" => include_bytes!("../assets/mac/monitor-dark.svg"),
        "speaker" => include_bytes!("../assets/mac/speaker.svg"),
        "volume-dark" => include_bytes!("../assets/mac/volume-dark.svg"),
        "wifi-blue" => include_bytes!("../assets/mac/wifi-blue.svg"),
        "bluetooth-blue" => include_bytes!("../assets/mac/bluetooth-blue.svg"),
        "share-blue" => include_bytes!("../assets/mac/share-blue.svg"),
        "moon-purple" => include_bytes!("../assets/mac/moon-purple.svg"),
        "control-dark" => include_bytes!("../assets/mac/control-dark.svg"),
        "overview" => include_bytes!("../assets/mac/overview.svg"),
        "windows" => include_bytes!("../assets/mac/windows.svg"),
        "theme" => include_bytes!("../assets/mac/theme.svg"),
        "calculator" => include_bytes!("../assets/mac/calculator.svg"),
        "timer" => include_bytes!("../assets/mac/timer.svg"),
        "camera" => include_bytes!("../assets/mac/camera.svg"),
        "chevron" => include_bytes!("../assets/mac/chevron.svg"),
        "mac-play" => include_bytes!("../assets/mac/play.svg"),
        "mac-pause" => include_bytes!("../assets/mac/pause.svg"),
        "mac-next" => include_bytes!("../assets/mac/next.svg"),
        "mac-prev" => include_bytes!("../assets/mac/prev.svg"),
        "sun" => include_bytes!("../assets/mac/sun.svg"),
        _ => return None,
    })
}

unsafe fn draw_svg_icon(dc: HDC, name: &'static str, x: i32, y: i32, side: i32) {
    if side <= 0 { return; }

    let Some(pixmap) = SVG_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let tree = cache.entry(name).or_insert_with(|| {
            let bytes = svg_source(name)?;
            resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()
        });
        let tree = tree.as_ref()?;

        let size = side as u32;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
        let svg_size = tree.size();
        let transform = resvg::tiny_skia::Transform::from_scale(
            size as f32 / svg_size.width(),
            size as f32 / svg_size.height(),
        );
        resvg::render(tree, transform, &mut pixmap.as_mut());
        Some(pixmap)
    }) else { return; };

    let width = pixmap.width() as i32;
    let height = pixmap.height() as i32;
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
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

    let source_dc = CreateCompatibleDC(dc);
    if source_dc.is_null() {
        DeleteObject(bitmap);
        return;
    }
    let old_bitmap = SelectObject(source_dc, bitmap);

    // tiny-skia хранит premultiplied RGBA; DIB Windows ожидает premultiplied BGRA.
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
    for (src_pixel, dst_pixel) in pixmap.data().chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        dst_pixel[0] = src_pixel[2];
        dst_pixel[1] = src_pixel[1];
        dst_pixel[2] = src_pixel[0];
        dst_pixel[3] = src_pixel[3];
    }

    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    AlphaBlend(dc, x, y, width, height, source_dc, 0, 0, width, height, blend);

    SelectObject(source_dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(source_dc);
}

unsafe fn installed(name: &str) -> bool {
    let face = wide(name);
    let dc = GetDC(null_mut());
    let probe = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr());
    let old = SelectObject(dc, probe);
    let mut actual = [0u16; 64];
    let n = GetTextFaceW(dc, 64, actual.as_mut_ptr());
    SelectObject(dc, old);
    DeleteObject(probe);
    ReleaseDC(null_mut(), dc);
    String::from_utf16_lossy(&actual[..n.max(0) as usize]).trim_end_matches('\0').eq_ignore_ascii_case(name)
}

// Ближайший к Apple шрифт из установленных: SF Pro, затем Inter, затем системный.
// Inter, скачанный run.ps1, подключается только для топбара, без установки в Windows.
unsafe fn load_fonts() {
    let Ok(exe) = std::env::current_exe() else { return; };
    for dir in exe.ancestors().skip(1).take(4) {
        let Ok(files) = std::fs::read_dir(dir.join("fonts")) else { continue; };
        for file in files.flatten() {
            let path = wide(&file.path().to_string_lossy());
            AddFontResourceExW(path.as_ptr(), FR_PRIVATE, null());
        }
    }
}

fn family() -> &'static str {
    static FAMILY: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    FAMILY.get_or_init(|| {
        ["SF Pro Text", "SF Pro Display", "Inter", "Segoe UI Variable Text"]
            .into_iter()
            .find(|name| unsafe { installed(name) })
            .unwrap_or("Segoe UI")
    })
}

unsafe fn font(size: i32, weight: i32) -> HFONT {
    let face = wide(family());
    CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr())
}

unsafe fn measure(dc: HDC, s: &str) -> i32 {
    let w = wide(s);
    let mut size: SIZE = zeroed();
    GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32 - 1, &mut size);
    size.cx
}

unsafe fn paint(hwnd: HWND) {
    let Some((bg, w, h)) = backdrop::capture(hwnd, LIVE.with(|l| l.get())) else { return; };
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);

    // Плавающая стеклянная капсула с отступами от краёв экрана.
    let (mx, my) = (px(6).max(0) as usize, px(2).max(0) as usize);
    let style = glass::Style {
        radius: h as f32,
        bezel: px(12) as f32,
        refraction: px(14) as f32,
        tint: 0x10141C,
        tint_alpha: 0.28,
    };
    let mut pixels = vec![0u32; w * h];
    let mut mask = vec![0u8; w * h];
    let soft = glass::blur(&bg, w, h, px(5).max(1) as usize);
    glass::surface(&soft, w, h, (mx, my, w.saturating_sub(2 * mx), h.saturating_sub(2 * my)), style, &mut pixels, &mut mask);
    BACKDROP.with(|c| *c.borrow_mut() = bg);

    let screen = GetDC(hwnd);
    let dc = CreateCompatibleDC(screen);
    let Some((bmp, bits)) = backdrop::dib(screen, w as i32, h as i32) else {
        DeleteDC(dc);
        ReleaseDC(hwnd, screen);
        return;
    };
    let old_bmp = SelectObject(dc, bmp);
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits, w * h);

    let normal = font(15, 500);
    let bold = font(15, 700);
    let small = font(13, 600);
    let old_font = SelectObject(dc, normal);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, 0x00FFFFFF);
    let s = state();

    let app = s.title.rsplit(|c| c == '-' || c == '–' || c == '—').next().unwrap_or("").trim();
    let app: String = if app.is_empty() { "Проводник".into() } else { app.chars().take(24).collect() };
    // Apple — первая кнопка меню; логотип загружается из готового SVG-файла.
    let labels = ["Файл", "Правка", "Вид", "Окно", "Справка"];
    let mut x = px(14);
    SelectObject(dc, bold);
    let brand_width = measure(dc, "Apple");
    let apple_width = px(40) + brand_width + px(8);
    s.zones[0] = (x, x + apple_width);
    draw_svg_icon(dc, "apple", x + px(8), (r.bottom - px(23)) / 2, px(23));
    text(dc, "Apple", RECT { left: x + px(36), right: x + px(42) + brand_width, ..r }, DT_LEFT);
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
    let mut x = r.right - px(20) - measure(dc, &date);
    text(dc, &date, RECT { left: x, right: r.right, ..r }, DT_LEFT); RIGHT[0] = x;

    // Значок «Дисплей» рядом с часами; при открытой шторке подсвечен капсулой.
    x -= px(52);
    let open = display::is_open();
    if open {
        GdiFlush();
        let buf = std::slice::from_raw_parts_mut(bits, w * h);
        glass::plate(buf, w, h, (x, cy - px(15), px(44), px(30)), px(15) as f32, 0xD8F4F6, 0.82);
    }
    draw_svg_icon(dc, if open { "monitor-dark" } else { "monitor" }, x + px(10), cy - px(12), px(24));
    RIGHT[8] = x;

    for (i, icon_name) in ["control-center", "bluetooth", "search", "wifi", "volume", "focus"].iter().enumerate() {
        x -= px(42);
        let mut name = *icon_name;
        if name == "volume" && sound::is_open() {
            GdiFlush();
            let buf = std::slice::from_raw_parts_mut(bits, w * h);
            glass::plate(buf, w, h, (x + px(1), cy - px(15), px(40), px(30)), px(15) as f32, 0xD8F4F6, 0.82);
            name = "volume-dark";
        }
        if name == "control-center" && control::is_open() {
            GdiFlush();
            let buf = std::slice::from_raw_parts_mut(bits, w * h);
            glass::plate(buf, w, h, (x + px(1), cy - px(15), px(40), px(30)), px(15) as f32, 0xD8F4F6, 0.82);
            name = "control-dark";
        }
        draw_svg_icon(dc, name, x + px(9), cy - px(12), px(24));
        RIGHT[i + 1] = x;
    }

    x -= px(46);
    let pen = CreatePen(PS_SOLID, px(1).max(1), 0x00FFFFFF);
    let old_pen = SelectObject(dc, pen);
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    RoundRect(dc, x, cy - px(12), x + px(34), cy + px(12), px(9), px(9));
    SelectObject(dc, small);
    text(dc, layout(s.target), RECT { left: x, right: x + px(34), ..r }, DT_CENTER); RIGHT[7] = x;

    present(hwnd, dc, bits, &mask, w, h);

    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_font);
    SelectObject(dc, old_bmp);
    for f in [normal, bold, small] { DeleteObject(f); }
    DeleteObject(pen);
    DeleteObject(bmp);
    DeleteDC(dc);
    ReleaseDC(hwnd, screen);
}

// Форма капсулы задаёт прозрачность окна (GDI сам альфа-канал не пишет).
unsafe fn present(hwnd: HWND, dc: HDC, bits: *mut u32, mask: &[u8], w: usize, h: usize) {
    GdiFlush();
    for (p, &m) in std::slice::from_raw_parts_mut(bits, w * h).iter_mut().zip(mask) {
        let a = (m as u32).max(1); // 1: клики по прозрачным краям остаются у панели
        let m = m as u32;
        let channel = |shift: u32| (((*p >> shift) & 0xFF) * m / 255) << shift;
        *p = (a << 24) | channel(16) | channel(8) | channel(0);
    }
    let size = SIZE { cx: w as i32, cy: h as i32 };
    let zero = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    UpdateLayeredWindow(hwnd, null_mut(), null(), &size, dc, &zero, 0, &blend, ULW_ALPHA);
}

// Перерисовывает панель, только если фон за ней изменился.
unsafe fn refresh_backdrop(hwnd: HWND) {
    if IsWindowVisible(hwnd) == 0 { return; }
    let Some((bg, _, _)) = backdrop::capture(hwnd, LIVE.with(|l| l.get())) else { return; };
    if BACKDROP.with(|c| *c.borrow() != bg) { paint(hwnd); }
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
        0 => &["Пуск", "Параметры", "Диспетчер задач", "Закрыть панель", "Плавная прокрутка: вкл/выкл"],
        1 => &["Новый", "Открыть", "Сохранить", "Закрыть окно"],
        2 => &["Отменить", "Вырезать", "Копировать", "Вставить", "Выделить всё"],
        3 => &["Увеличить", "Уменьшить", "Полный экран"],
        4 => &["Свернуть", "Развернуть", "Восстановить",
            "Левая половина\tCtrl+Alt+←", "Правая половина\tCtrl+Alt+→",
            "Верхняя левая четверть\tCtrl+Alt+U", "Верхняя правая четверть\tCtrl+Alt+I",
            "Нижняя левая четверть\tCtrl+Alt+J", "Нижняя правая четверть\tCtrl+Alt+K",
            "Менеджер сцен\tCtrl+Alt+S", "Mission Control\tCtrl+Alt+M", "Стиль Mac: вкл/выкл\tCtrl+Alt+R"],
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
            3 => { DestroyWindow(hwnd); }
            _ => { scroll::ENABLED.fetch_xor(true, std::sync::atomic::Ordering::Relaxed); }
        },
        1 => send([&[c, b'N' as u16], &[c, b'O' as u16], &[c, b'S' as u16], &[VK_MENU, VK_F4]][n]),
        2 => send(&[c, b"ZXCVA"[n] as u16]),
        3 => send([&[c, VK_OEM_PLUS][..], &[c, VK_OEM_MINUS][..], &[VK_F11][..]][n]),
        4 => match n {
            0..=2 => { ShowWindow(target, [SW_MINIMIZE, SW_MAXIMIZE, SW_RESTORE][n]); }
            3..=8 => stage::tile(target, TILES[n - 3]),
            9 => stage::toggle(),
            10 => send(&[VK_LWIN, VK_TAB]),
            _ => mac::toggle(),
        },
        _ => send(&[VK_F1]),
    }
}

static mut RIGHT: [i32; 9] = [0; 9];

unsafe fn open(what: &str) {
    let (op, file) = (wide("open"), wide(what));
    ShellExecuteW(null_mut(), op.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL);
}

unsafe fn click_right(x: i32) {
    let zones = RIGHT;
    if x >= zones[0] { send(&[VK_LWIN, b'N' as u16]); return; }
    if x >= zones[8] && x < zones[8] + px(46) {
        display::toggle();
        PostMessageW(FindWindowW(wide("RustTopBar").as_ptr(), null()), WM_TIMER, 1, 0);
        return;
    }
    for i in 1..8 {
        if x < zones[i] || x >= zones[i] + px(42) { continue; }
        match i {
            1 => {
                control::toggle();
                PostMessageW(FindWindowW(wide("RustTopBar").as_ptr(), null()), WM_TIMER, 1, 0);
            }
            2 => open("ms-settings:bluetooth"),
            3 => send(&[VK_LWIN, b'S' as u16]),
            4 => open("ms-availablenetworks:"),
            5 => {
                sound::toggle();
                PostMessageW(FindWindowW(wide("RustTopBar").as_ptr(), null()), WM_TIMER, 1, 0);
            }
            6 => open("ms-settings:quiethours"),
            _ => send(&[VK_LWIN, VK_SPACE]),
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => hotkey(w as usize),
        WM_TIMER if w == 2 => refresh_backdrop(hwnd),
        WM_TIMER => update(hwnd),
        WM_MOUSEWHEEL => {
            // Плавная прокрутка шлёт мелкие шаги: копим до одного щелчка.
            static WHEEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
            use std::sync::atomic::Ordering::Relaxed;
            let delta = ((w >> 16) as u16 as i16) as i32;
            let total = WHEEL.load(Relaxed) + delta;
            for _ in 0..(total / 120).abs() {
                send(&[if total > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN }]);
            }
            WHEEL.store(total % 120, Relaxed);
        }
        WM_LBUTTONUP => {
            let x = (l & 0xFFFF) as i32;
            let hit = state().zones.iter().position(|z| x >= z.0 && x < z.1);
            if let Some(i) = hit { open_menu(hwnd, i); }
            else { click_right(x); }
        }
        // Прячемся, когда игра или видео на весь экран
        APPBAR_MSG if w as u32 == ABN_FULLSCREENAPP => {
            scroll::FULLSCREEN.store(l != 0, std::sync::atomic::Ordering::Relaxed);
            stage::set_hidden(l != 0);
            ShowWindow(hwnd, if l != 0 { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        APPBAR_MSG if w as u32 == ABN_POSCHANGED => dock(hwnd),
        WM_DISPLAYCHANGE => dock(hwnd),
        WM_DESTROY => {
            stage::disable();
            mac::disable();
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
        load_fonts();
        scroll::start();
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
        LIVE.with(|l| l.set(backdrop::exclude(hwnd)));
        SHAppBarMessage(ABM_NEW, &mut appbar(hwnd));
        dock(hwnd);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        update(hwnd);
        SetTimer(hwnd, 1, 1000, None);
        SetTimer(hwnd, 2, 100, None);
        register_hotkeys(hwnd);
        mac::toggle();
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
