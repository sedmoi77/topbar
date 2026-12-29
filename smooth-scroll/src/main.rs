#![windows_subsystem = "windows"]

use std::{
    ffi::c_void,
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        Mutex,
    },
    thread,
    time::Duration,
};

type Hwnd = *mut c_void;
type Hhook = *mut c_void;
type Hinstance = *mut c_void;
type Lresult = isize;
type Wparam = usize;
type Lparam = isize;

const WH_MOUSE_LL: i32 = 14;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const WM_HOTKEY: u32 = 0x0312;
const WM_QUIT: u32 = 0x0012;
const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_NOREPEAT: u32 = 0x4000;
const VK_END: u32 = 0x23;
const LLMHF_INJECTED: u32 = 0x00000001;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_HWHEEL: u32 = 0x1000;

#[repr(C)]
#[derive(Clone, Copy)]
struct Point { x: i32, y: i32 }

#[repr(C)]
struct MouseLlHookStruct {
    pt: Point,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    w_param: Wparam,
    l_param: Lparam,
    time: u32,
    pt: Point,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
}

#[repr(C)]
union InputUnion { mi: MouseInput, padding: [u64; 4] }

#[repr(C)]
struct Input { kind: u32, data: InputUnion }

type HookProc = Option<unsafe extern "system" fn(i32, Wparam, Lparam) -> Lresult>;

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(id: i32, proc: HookProc, instance: Hinstance, thread_id: u32) -> Hhook;
    fn UnhookWindowsHookEx(hook: Hhook) -> i32;
    fn CallNextHookEx(hook: Hhook, code: i32, w: Wparam, l: Lparam) -> Lresult;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> Lresult;
    fn RegisterHotKey(hwnd: Hwnd, id: i32, modifiers: u32, key: u32) -> i32;
    fn UnregisterHotKey(hwnd: Hwnd, id: i32) -> i32;
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Hinstance;
}

static HOOK: AtomicIsize = AtomicIsize::new(0);
static WORKER: AtomicBool = AtomicBool::new(false);
static PENDING: Mutex<(i32, i32)> = Mutex::new((0, 0));

fn queue(delta: i32, horizontal: bool) {
    if delta == 0 { return; }
    if let Ok(mut pending) = PENDING.lock() {
        if horizontal { pending.1 = pending.1.saturating_add(delta); }
        else { pending.0 = pending.0.saturating_add(delta); }
    }
    if !WORKER.swap(true, Ordering::AcqRel) {
        let _ = thread::Builder::new().name("smooth-wheel".into()).spawn(worker);
    }
}

fn send_wheel(delta: i32, horizontal: bool) {
    if delta == 0 { return; }
    let input = Input {
        kind: 0,
        data: InputUnion {
            mi: MouseInput {
                dx: 0, dy: 0, mouse_data: delta as u32,
                flags: if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL },
                time: 0, extra_info: 0,
            },
        },
    };
    unsafe { SendInput(1, &input, size_of::<Input>() as i32); }
}

// Eight small wheel events create a soft ease-in/ease-out motion.
// The pieces always add up to the original wheel delta.
fn animate(delta: i32, horizontal: bool) {
    const WEIGHTS: [i32; 8] = [5, 10, 15, 20, 20, 15, 10, 5];
    let mut remaining = delta;
    let mut weight_left = 100;
    for weight in WEIGHTS {
        let part = if weight_left == weight { remaining }
            else { remaining * weight / weight_left };
        remaining -= part;
        weight_left -= weight;
        send_wheel(part, horizontal);
        thread::sleep(Duration::from_millis(7));
    }
}

fn worker() {
    loop {
        let (vertical, horizontal) = match PENDING.lock() {
            Ok(mut p) => { let v = *p; *p = (0, 0); v }
            Err(_) => { WORKER.store(false, Ordering::Release); return; }
        };
        if vertical == 0 && horizontal == 0 {
            WORKER.store(false, Ordering::Release);
            let has_more = PENDING.lock().map(|p| p.0 != 0 || p.1 != 0).unwrap_or(false);
            if has_more && !WORKER.swap(true, Ordering::AcqRel) { continue; }
            return;
        }
        if vertical != 0 { animate(vertical, false); }
        if horizontal != 0 { animate(horizontal, true); }
    }
}

unsafe extern "system" fn mouse_hook(code: i32, w: Wparam, l: Lparam) -> Lresult {
    if code >= 0 && (w as u32 == WM_MOUSEWHEEL || w as u32 == WM_MOUSEHWHEEL) {
        let event = &*(l as *const MouseLlHookStruct);
        // Ignore our own SendInput events so they reach the target application.
        if event.flags & LLMHF_INJECTED == 0 {
            let delta = ((event.mouse_data >> 16) as u16 as i16) as i32;
            if delta != 0 {
                queue(delta, w as u32 == WM_MOUSEHWHEEL);
                return 1; // replace the original abrupt event with eased steps
            }
        }
    }
    CallNextHookEx(HOOK.load(Ordering::Relaxed) as Hhook, code, w, l)
}

fn main() {
    unsafe {
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), GetModuleHandleW(null_mut()), 0);
        if hook.is_null() { return; }
        HOOK.store(hook as isize, Ordering::Release);

        // Ctrl + Alt + End exits the background utility.
        let hotkey_ok = RegisterHotKey(null_mut(), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_END) != 0;
        let mut msg: Msg = zeroed();
        loop {
            let result = GetMessageW(&mut msg, null_mut(), 0, 0);
            if result <= 0 || msg.message == WM_QUIT { break; }
            if msg.message == WM_HOTKEY && msg.w_param == 1 { break; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if hotkey_ok { UnregisterHotKey(null_mut(), 1); }
        UnhookWindowsHookEx(hook);
        HOOK.store(0, Ordering::Release);
    }
}
