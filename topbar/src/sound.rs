//! Шторка «Звук»: общая громкость и микшер приложений (WASAPI).
use std::{cell::{Cell, RefCell}, ffi::c_void, mem::transmute_copy, ptr::{null, null_mut}};
use windows_sys::core::GUID;
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::Com::*, System::Threading::*,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};
use crate::control::{method, release};
use crate::{draw_svg_icon, flyout, font, px, text};

const HEADER: i32 = 100; // общая громкость
const ROW: i32 = 52; // строка приложения
const MAX_APPS: usize = 9;
const TRACK_X: i32 = 56;
const TRACK_W: i32 = 308;

struct App {
    name: String,
    volume: f32,
    muted: bool,
    controls: Vec<*mut c_void>, // ISimpleAudioVolume всех сеансов приложения
}

#[derive(Default)]
struct Mixer {
    device: String,
    master: f32,
    muted: bool,
    endpoint: Option<*mut c_void>, // IAudioEndpointVolume
    apps: Vec<App>,
}

impl Drop for Mixer {
    fn drop(&mut self) {
        unsafe {
            if let Some(p) = self.endpoint { release(p); }
            for app in &self.apps {
                for &p in &app.controls { release(p); }
            }
        }
    }
}

thread_local! {
    static WINDOW: Cell<HWND> = Cell::new(null_mut());
    static MIXER: RefCell<Mixer> = RefCell::new(Mixer::default());
    static DRAG: Cell<Option<usize>> = Cell::new(None); // 0: общая, 1..: приложение
    static TICK: Cell<u32> = Cell::new(0);
}

pub fn is_open() -> bool {
    !WINDOW.with(Cell::get).is_null()
}

unsafe fn query(object: *mut c_void, iid: u128) -> Option<*mut c_void> {
    let iid = GUID::from_u128(iid);
    let mut out: *mut c_void = null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = transmute_copy(&method(object, 0));
    (f(object, &iid, &mut out) >= 0 && !out.is_null()).then_some(out)
}

unsafe fn activate(device: *mut c_void, iid: u128) -> Option<*mut c_void> {
    let iid = GUID::from_u128(iid);
    let mut out: *mut c_void = null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = transmute_copy(&method(device, 3));
    (f(device, &iid, CLSCTX_ALL, null(), &mut out) >= 0 && !out.is_null()).then_some(out)
}

unsafe fn default_device() -> Option<*mut c_void> {
    let class = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
    let iid = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
    let (mut enumerator, mut device): (*mut c_void, *mut c_void) = (null_mut(), null_mut());
    if CoCreateInstance(&class, null_mut(), CLSCTX_ALL, &iid, &mut enumerator) < 0 { return None; }
    let f: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = transmute_copy(&method(enumerator, 4));
    let ok = f(enumerator, 0, 1, &mut device) >= 0;
    release(enumerator);
    (ok && !device.is_null()).then_some(device)
}

// Название устройства вывода, например «Динамики (Realtek Audio)».
unsafe fn device_name(device: *mut c_void) -> Option<String> {
    #[repr(C)]
    struct Key { id: GUID, pid: u32 }
    let key = Key { id: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0), pid: 14 };
    let mut store: *mut c_void = null_mut();
    let open: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = transmute_copy(&method(device, 4));
    if open(device, 0, &mut store) < 0 { return None; }
    let mut value = [0u64; 3]; // PROPVARIANT: тип в первом слове, строка во втором
    let get: unsafe extern "system" fn(*mut c_void, *const Key, *mut u64) -> i32 = transmute_copy(&method(store, 5));
    let ok = get(store, &key, value.as_mut_ptr()) >= 0 && value[0] as u16 == 31; // VT_LPWSTR
    release(store);
    if !ok { return None; }
    let ptr = value[1] as usize as *const u16;
    let len = (0..256).take_while(|&i| *ptr.add(i) != 0).count();
    let name = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
    CoTaskMemFree(ptr as *const c_void);
    Some(name)
}

unsafe fn process_name(pid: u32) -> Option<String> {
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() { return None; }
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0;
    CloseHandle(process);
    if !ok { return None; }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let file = path.rsplit('\\').next()?;
    let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
    let mut chars = stem.chars();
    Some(chars.next()?.to_uppercase().chain(chars).collect())
}

unsafe fn read_level(object: *mut c_void, get: usize, get_mute: usize) -> (f32, bool) {
    let (mut level, mut mute) = (0.0f32, 0i32);
    let f: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = transmute_copy(&method(object, get));
    f(object, &mut level);
    let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = transmute_copy(&method(object, get_mute));
    f(object, &mut mute);
    (level, mute != 0)
}

unsafe fn write_level(object: *mut c_void, set: usize, value: f32) {
    let f: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32 = transmute_copy(&method(object, set));
    f(object, value, null());
}

unsafe fn write_mute(object: *mut c_void, set: usize, mute: bool) {
    let f: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> i32 = transmute_copy(&method(object, set));
    f(object, mute as i32, null());
}

unsafe fn sessions(device: *mut c_void, apps: &mut Vec<App>) {
    // IAudioSessionManager2
    let Some(manager) = activate(device, 0x77AA99A0_1BD6_484F_8BC7_2C654C9A9B6F) else { return; };
    let mut list: *mut c_void = null_mut();
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = transmute_copy(&method(manager, 5));
    if f(manager, &mut list) >= 0 {
        let mut count = 0i32;
        let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = transmute_copy(&method(list, 3));
        f(list, &mut count);
        let item: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32 = transmute_copy(&method(list, 4));
        for i in 0..count {
            let mut control: *mut c_void = null_mut();
            if item(list, i, &mut control) < 0 { continue; }
            // IAudioSessionControl2
            if let Some(info) = query(control, 0xBFB7FF88_7239_4FC9_8FA2_07C950BE9C6D) {
                let mut state = 0i32;
                let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = transmute_copy(&method(info, 3));
                f(info, &mut state);
                let system: unsafe extern "system" fn(*mut c_void) -> i32 = transmute_copy(&method(info, 15));
                let name = if system(info) == 0 {
                    Some("Системные звуки".to_string())
                } else {
                    let mut pid = 0u32;
                    let f: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = transmute_copy(&method(info, 14));
                    f(info, &mut pid);
                    process_name(pid)
                };
                // 2: сеанс уже закрыт
                if let (true, Some(name)) = (state != 2, name) {
                    // ISimpleAudioVolume
                    if let Some(volume) = query(control, 0x87CE5498_68D6_44E5_9215_6DA47EF883D8) {
                        if let Some(app) = apps.iter_mut().find(|a| a.name == name) {
                            app.controls.push(volume);
                        } else {
                            let (level, muted) = read_level(volume, 4, 6);
                            apps.push(App { name, volume: level, muted, controls: vec![volume] });
                        }
                    }
                }
                release(info);
            }
            release(control);
        }
        release(list);
    }
    release(manager);
    apps.sort_by_key(|a| a.name.to_lowercase());
}

unsafe fn load() -> Mixer {
    let mut mixer = Mixer { device: "Звук".into(), ..Mixer::default() };
    let Some(device) = default_device() else { return mixer; };
    if let Some(name) = device_name(device) { mixer.device = name; }
    // IAudioEndpointVolume
    mixer.endpoint = activate(device, 0x5CDF2C82_841E_4546_9722_0CF74078229A);
    if let Some(endpoint) = mixer.endpoint {
        (mixer.master, mixer.muted) = read_level(endpoint, 9, 15);
    }
    sessions(device, &mut mixer.apps);
    release(device);
    mixer
}

fn height(apps: usize) -> i32 {
    HEADER + ROW * apps.min(MAX_APPS) as i32 + if apps > 0 { 14 } else { 0 }
}

unsafe fn slider(bits: *mut u32, w: usize, h: usize, y: i32, value: f32, muted: bool, big: bool) {
    let filled = (TRACK_W as f32 * value) as i32;
    let alpha = if muted { 0.4 } else { 0.95 };
    flyout::bar(bits, w, h, (TRACK_X, y - 3, TRACK_W, 6), 0xFFFFFF, 0.18);
    flyout::bar(bits, w, h, (TRACK_X, y - 3, filled.max(6), 6), 0xFFFFFF, alpha);
    // Точки-деления после бегунка, как в macOS.
    for i in 1..16 {
        let x = TRACK_X + TRACK_W * i / 16;
        if x > TRACK_X + filled + 12 { flyout::bar(bits, w, h, (x, y + 6, 2, 2), 0xFFFFFF, 0.35); }
    }
    let (kw, kh) = if big { (16, 26) } else { (12, 20) };
    flyout::bar(bits, w, h, (TRACK_X + filled - kw / 2, y - kh / 2, kw, kh), 0xFFFFFF, alpha.max(0.7));
}

unsafe fn paint(hwnd: HWND) {
    MIXER.with(|m| {
        let m = m.borrow();
        let mut key = format!("{}{}{}{:?}", m.device, m.master, m.muted, DRAG.with(Cell::get));
        for a in &m.apps { key += &format!("|{}{}{}", a.name, a.volume, a.muted); }
        flyout::render(hwnd, key, |dc, bits, w, h| unsafe {
            let title = font(18, 700);
            let small = font(14, 600);
            let old_font = SelectObject(dc, title);
            let line = |left: i32, top: i32, right: i32| RECT { left: px(left), top: px(top), right: px(right), bottom: px(top + 26) };
            text(dc, &m.device, line(24, 14, 396), DT_LEFT | DT_END_ELLIPSIS);
            draw_svg_icon(dc, "speaker", px(22), px(59), px(18));
            draw_svg_icon(dc, "volume", px(372), px(54), px(28));
            slider(bits, w, h, 68, m.master, m.muted, true);
            SelectObject(dc, small);
            for (i, app) in m.apps.iter().take(MAX_APPS).enumerate() {
                let y = HEADER + ROW * i as i32;
                text(dc, &app.name, line(TRACK_X, y - 4, 300), DT_LEFT | DT_END_ELLIPSIS);
                let percent = if app.muted { "Без звука".to_string() } else { format!("{:.0}%", app.volume * 100.0) };
                text(dc, &percent, line(280, y - 4, TRACK_X + TRACK_W), DT_RIGHT);
                draw_svg_icon(dc, "speaker", px(22), px(y + 24), px(16));
                slider(bits, w, h, y + 32, app.volume, app.muted, false);
            }
            SelectObject(dc, old_font);
            DeleteObject(title);
            DeleteObject(small);
        });
    });
}

unsafe fn slide(hwnd: HWND, row: usize, x: i32) {
    let v = ((x - px(TRACK_X)) as f32 / px(TRACK_W) as f32).clamp(0.0, 1.0);
    MIXER.with(|m| {
        let mut m = m.borrow_mut();
        if row == 0 {
            m.master = v;
            m.muted = false;
            if let Some(e) = m.endpoint {
                write_mute(e, 14, false);
                write_level(e, 7, v);
            }
        } else if let Some(app) = m.apps.get_mut(row - 1) {
            app.volume = v;
            app.muted = false;
            for &c in &app.controls {
                write_mute(c, 5, false);
                write_level(c, 3, v);
            }
        }
    });
    paint(hwnd);
}

unsafe fn toggle_mute(hwnd: HWND, row: usize) {
    MIXER.with(|m| {
        let mut m = m.borrow_mut();
        if row == 0 {
            m.muted = !m.muted;
            if let Some(e) = m.endpoint { write_mute(e, 14, m.muted); }
        } else if let Some(app) = m.apps.get_mut(row - 1) {
            app.muted = !app.muted;
            for &c in &app.controls { write_mute(c, 5, app.muted); }
        }
    });
    paint(hwnd);
}

// Строка под курсором: 0 — общая громкость, дальше приложения.
unsafe fn row_at(y: i32) -> Option<usize> {
    if y >= px(48) && y < px(HEADER - 8) { return Some(0); }
    if y < px(HEADER) { return None; }
    let row = ((y - px(HEADER)) / px(ROW).max(1)) as usize;
    let apps = MIXER.with(|m| m.borrow().apps.len().min(MAX_APPS));
    (row < apps && y - px(HEADER + ROW * row as i32) > px(18)).then_some(row + 1)
}

// Перечитывает громкости и список приложений, при необходимости меняя высоту.
unsafe fn reload(hwnd: HWND) {
    let fresh = load();
    let h = px(height(fresh.apps.len()));
    MIXER.with(|m| *m.borrow_mut() = fresh);
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut r);
    if r.bottom != h {
        SetWindowPos(hwnd, null_mut(), 0, 0, px(flyout::WIDTH), h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = ((l & 0xFFFF) as i16 as i32, ((l >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_TIMER => {
            let tick = TICK.with(|t| { t.set(t.get() + 1); t.get() });
            if tick % 10 == 0 && DRAG.with(Cell::get).is_none() { reload(hwnd); }
            paint(hwnd);
        }
        WM_LBUTTONDOWN => if let Some(row) = row_at(y) {
            if x < px(TRACK_X - 10) {
                toggle_mute(hwnd, row); // значок динамика слева выключает звук
            } else if x <= px(TRACK_X + TRACK_W + 8) {
                DRAG.with(|d| d.set(Some(row)));
                SetCapture(hwnd);
                slide(hwnd, row, x);
            }
        },
        WM_MOUSEMOVE => if let Some(row) = DRAG.with(Cell::get) { slide(hwnd, row, x) },
        WM_LBUTTONUP => if DRAG.with(Cell::get).is_some() {
            DRAG.with(|d| d.set(None));
            ReleaseCapture();
            paint(hwnd);
        },
        WM_ACTIVATE if w & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_KEYDOWN if w == VK_ESCAPE as usize => { DestroyWindow(hwnd); }
        WM_DESTROY => {
            WINDOW.with(|c| c.set(null_mut()));
            DRAG.with(|d| d.set(None));
            MIXER.with(|m| *m.borrow_mut() = Mixer::default());
            flyout::closed(hwnd);
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

pub unsafe fn toggle() {
    let open = WINDOW.with(Cell::get);
    if !open.is_null() {
        DestroyWindow(open);
        return;
    }
    CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _);
    let mixer = load();
    let h = height(mixer.apps.len());
    MIXER.with(|m| *m.borrow_mut() = mixer);
    let hwnd = flyout::create("RustSoundPanel", proc, h);
    WINDOW.with(|c| c.set(hwnd));
    paint(hwnd);
    flyout::show(hwnd);
}
