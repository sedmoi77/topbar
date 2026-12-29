//! Плавная прокрутка колеса мыши во всей системе: низкоуровневый хук плюс
//! мелкие шаги с затуханием. Работает, пока запущен топбар.
use std::{
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::{atomic::{AtomicBool, Ordering}, Mutex},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*, System::LibraryLoader::GetModuleHandleW,
    UI::Input::KeyboardAndMouse::*, UI::WindowsAndMessaging::*,
};

pub static ENABLED: AtomicBool = AtomicBool::new(true);
pub static FULLSCREEN: AtomicBool = AtomicBool::new(false); // игры не трогаем
static PENDING: Mutex<[f32; 2]> = Mutex::new([0.0; 2]); // вертикаль, горизонталь

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
}

unsafe fn send_wheel(delta: i32, horizontal: bool) {
    let mut input: INPUT = zeroed();
    input.r#type = INPUT_MOUSE;
    input.Anonymous.mi.mouseData = delta as _;
    input.Anonymous.mi.dwFlags = if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
    SendInput(1, &input, size_of::<INPUT>() as i32);
}

// Каждые 8 мс отдаёт часть остатка: быстрый старт и мягкое торможение.
fn animate() {
    loop {
        thread::sleep(Duration::from_millis(8));
        let mut step = [0i32; 2];
        if let Ok(mut pending) = PENDING.lock() {
            for (rest, out) in pending.iter_mut().zip(step.iter_mut()) {
                if rest.abs() < 1.0 {
                    *rest = 0.0;
                    continue;
                }
                let part = (rest.abs() * 0.14).max(3.0).min(rest.abs()).copysign(*rest);
                *out = part.round() as i32;
                *rest -= *out as f32;
            }
        }
        for (axis, delta) in step.into_iter().enumerate() {
            if delta != 0 {
                unsafe { send_wheel(delta, axis == 1) };
            }
        }
    }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let message = w as u32;
    if code >= 0 && (message == WM_MOUSEWHEEL || message == WM_MOUSEHWHEEL) {
        let event = &*(l as *const MSLLHOOKSTRUCT);
        let delta = ((event.mouseData >> 16) as u16 as i16) as i32;
        let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0; // Ctrl + колесо: масштаб
        // Тачпады шлют дельты меньше 120 и прокручивают плавно сами.
        if event.flags & LLMHF_INJECTED == 0
            && delta.abs() >= 120
            && !ctrl
            && ENABLED.load(Ordering::Relaxed)
            && !FULLSCREEN.load(Ordering::Relaxed)
        {
            if let Ok(mut pending) = PENDING.lock() {
                let rest = &mut pending[usize::from(message == WM_MOUSEHWHEEL)];
                if *rest * (delta as f32) < 0.0 {
                    *rest = 0.0; // смена направления останавливает инерцию
                }
                *rest += delta as f32;
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

pub fn start() {
    thread::spawn(animate);
    // Отдельный поток с очередью сообщений, чтобы отрисовка стекла не тормозила мышь.
    thread::spawn(|| unsafe {
        timeBeginPeriod(1);
        if SetWindowsHookExW(WH_MOUSE_LL, Some(hook), GetModuleHandleW(null_mut()), 0).is_null() {
            return;
        }
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
    });
}
