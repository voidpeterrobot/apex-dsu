use crate::{draw, model::*};
use std::{
    cell::RefCell,
    io,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::DRAWITEMSTRUCT, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub const WIDTH: i32 = 664;
pub const HEIGHT: i32 = 484;
pub const BUTTONS: [(u32, &str, i32, i32, i32); 5] = [
    (LIVE, "Apex controller", 24, 125, 141),
    (SIM, "Simulation", 171, 125, 141),
    (MOTION, "Motion only", 352, 125, 141),
    (PAD, "Full pad", 499, 125, 141),
    (POWER, "Start service", 460, 414, 180),
];

// There is one top-level window. Keep Rust references off the Windows message
// queue. Release mutable borrows before calling any reentrant window functions.
thread_local! {static PANEL: RefCell<Option<Panel>>=const{RefCell::new(None)};}

fn controls(hwnd: HWND) {
    let (locked, busy, label) = PANEL.with_borrow(|p| {
        let p = p.as_ref().unwrap();
        (p.running || p.busy(), p.busy(), p.label())
    });
    // SAFETY: GetDlgItem uses IDs created below. Windows copies the label.
    unsafe {
        for (id, ..) in BUTTONS {
            let btn = GetDlgItem(hwnd, id as i32);
            if id == POWER {
                let text: Vec<_> = label.encode_utf16().chain([0]).collect();
                SetWindowTextW(btn, text.as_ptr());
            }
            EnableWindow(btn, i32::from(if id == POWER { !busy } else { !locked }));
            InvalidateRect(btn, null(), 0);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER | WM_COMMAND => {
            let action = msg == WM_COMMAND;
            let id = (w & 0xffff) as u32;
            if action && id == IDCANCEL as u32 {
                // SAFETY: post to the current window, never kill the child.
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                return 0;
            }
            if action && (!(LIVE..=POWER).contains(&id) || w >> 16 != 0) {
                return 0;
            }
            let (changed, repaint) = PANEL.with_borrow_mut(|state| {
                let Some(p) = state.as_mut() else {
                    return (false, false);
                };
                let old = (p.running, p.busy(), p.mode, p.error.is_some());
                let result = if action { p.action(id) } else { p.tick() };
                if let Err(e) = result {
                    p.error = Some(e.to_string());
                }
                (
                    action || old != (p.running, p.busy(), p.mode, p.error.is_some()),
                    p.running,
                )
            });
            if changed {
                controls(hwnd);
            } else if repaint {
                // SAFETY: invalidate only the content area on this thread.
                unsafe {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_PAINT => {
            PANEL.with_borrow(|p| {
                if let Some(p) = p {
                    draw::paint(hwnd, p)
                }
            });
            0
        }
        WM_DRAWITEM if (LIVE..=POWER).contains(&(w as u32)) && l != 0 => {
            // SAFETY: WM_DRAWITEM for a child button supplies a DRAWITEMSTRUCT
            // valid for the duration of the call. We never retain its DC.
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            PANEL.with_borrow(|p| {
                if let Some(p) = p {
                    draw::button(item, p)
                }
            });
            1
        }
        WM_DESTROY => {
            // SAFETY: stop this GUI's message loop only.
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        // SAFETY: pass unhandled messages directly to the system.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

pub fn run() -> io::Result<()> {
    let mut panel = Panel::new()?;
    panel.tick()?;
    PANEL.with_borrow_mut(|slot| *slot = Some(panel));
    // SAFETY: all window operations and the callback run on this thread.
    // The class name, instance and callback remain valid for the loop.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = w!("ApexDSUWindow");
        let wc = WNDCLASSW {
            hInstance: instance,
            lpfnWndProc: Some(dispatch),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: WIDTH,
            bottom: HEIGHT,
        };
        AdjustWindowRect(&mut rect, style, 0);
        let hwnd = CreateWindowExW(
            0,
            class,
            w!("Apex DSU"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        for (id, label, x, y, width) in BUTTONS {
            let text: Vec<_> = label.encode_utf16().chain([0]).collect();
            let child = CreateWindowExW(
                0,
                w!("BUTTON"),
                text.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
                x,
                y,
                width,
                if id == POWER { 46 } else { 40 },
                hwnd,
                id as usize as HMENU,
                instance,
                null(),
            );
            if child.is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        controls(hwnd);
        if SetTimer(hwnd, 1, 100, None) == 0 {
            return Err(io::Error::last_os_error());
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                0 => break,
                -1 => return Err(io::Error::last_os_error()),
                _ => {
                    if IsDialogMessageW(hwnd, &msg) == 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
    }
    Ok(())
}
