# Smooth Scroll for Windows

A small Windows background utility that replaces abrupt mouse-wheel events with eased, short wheel steps. It supports vertical and horizontal wheel input and works system-wide in applications that use the standard Windows wheel messages.

## Build
```powershell
cargo build --release --manifest-path smooth-scroll/Cargo.toml
```

The executable is created at `smooth-scroll/target/release/smooth-scroll.exe`.

## Run and exit
Run `smooth-scroll.exe`. It stays in the background. Press **Ctrl + Alt + End** to exit.

## Notes
- No administrator rights are normally required.
- The utility does not read keystrokes, window contents, or network traffic.
- Some elevated or protected applications may reject injected input because of Windows integrity-level restrictions.
- Some applications and games use raw input or custom scrolling and may not respond to standard wheel messages.
