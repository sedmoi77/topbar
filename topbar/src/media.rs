use std::{
    sync::{atomic::{AtomicBool, Ordering}, Mutex, OnceLock},
    thread,
    time::Duration,
};

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};

#[derive(Clone, Default)]
pub struct MediaSnapshot {
    pub title: String,
    pub artist: String,
    pub source: String,
    pub playing: bool,
}

static SNAPSHOT: OnceLock<Mutex<MediaSnapshot>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);

fn shared() -> &'static Mutex<MediaSnapshot> {
    SNAPSHOT.get_or_init(|| Mutex::new(MediaSnapshot::default()))
}

pub fn snapshot() -> MediaSnapshot {
    shared().lock().map(|s| s.clone()).unwrap_or_default()
}

pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }

    thread::Builder::new()
        .name("topbar-media-session".into())
        .spawn(|| {
            unsafe {
                // WinRT media sessions are consumed from a dedicated MTA thread.
                let _ = windows_sys::Win32::System::Com::CoInitializeEx(
                    std::ptr::null_mut(),
                    windows_sys::Win32::System::Com::COINIT_MULTITHREADED as u32,
                );
            }

            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(_) => return,
            };

            loop {
                let current = runtime.block_on(async {
                    let manager = Manager::RequestAsync().ok()?.await.ok()?;
                    let session = manager.GetCurrentSession().ok()?;
                    let properties = session.TryGetMediaPropertiesAsync().ok()?.await.ok()?;
                    let playback = session.GetPlaybackInfo().ok()?;
                    let status = playback.PlaybackStatus().ok()?;
                    let source = session.SourceAppUserModelId().ok()?;

                    Some(MediaSnapshot {
                        title: properties.Title().map(|s| s.to_string_lossy()).unwrap_or_default(),
                        artist: properties.Artist().map(|s| s.to_string_lossy()).unwrap_or_default(),
                        source: source.to_string_lossy(),
                        playing: status == PlaybackStatus::Playing,
                    })
                });

                if let Ok(mut state) = shared().lock() {
                    *state = current.unwrap_or_default();
                }

                thread::sleep(Duration::from_millis(900));
            }
        })
        .ok();
}
