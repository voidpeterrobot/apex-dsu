#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod model;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    if let Err(e) = window::run() {
        let message: Vec<u16> = format!("{e}\0").encode_utf16().collect();
        // SAFETY: both arguments are NUL-terminated for the duration of the call.
        unsafe {
            use windows_sys::{Win32::UI::WindowsAndMessaging::*, core::w};
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                w!("Apex DSU"),
                MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The desktop panel is for Windows. Use apex-dsuctl on Linux.");
}
