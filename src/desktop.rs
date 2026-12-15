#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    if let Err(e) = stqueue::run(cfg!(windows)) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::{
                core::w,
                Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR},
            };
            let text: Vec<_> = e.encode_utf16().chain([0]).collect();
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                w!("STQueue"),
                MB_ICONERROR,
            );
        }
        #[cfg(not(windows))]
        eprintln!("STQueue: {e}");
        std::process::exit(1)
    }
}
