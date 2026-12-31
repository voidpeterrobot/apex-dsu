//! Windows session-local shutdown signal shared by the service and clients.
//! Discovery and motion use DSU. No control commands enter the UDP protocol.
#![cfg(windows)]
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null,
};
use windows_sys::Win32::{Foundation::*, System::Threading::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Live,
    Simulation,
    Replay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub source: Source,
    pub full_pad: bool,
}

impl Mode {
    fn name(self, port: u16) -> Vec<u16> {
        let source = match self.source {
            Source::Live => "live",
            Source::Simulation => "sim",
            Source::Replay => "replay",
        };
        let controls = if self.full_pad { "full" } else { "motion" };
        format!("Local\\ApexDSU.v1.{port}.{source}.{controls}.stop\0")
            .encode_utf16()
            .collect()
    }
}

/// Only the daemon keeps a handle open. Clients drop theirs after every
/// request, so exit (including a crash) removes the object automatically.
pub struct StopEvent(OwnedHandle);

impl StopEvent {
    pub fn new(port: u16, mode: Mode) -> io::Result<Self> {
        let name = mode.name(port);
        // SAFETY: the name is NUL-terminated. Use the process token's
        // default DACL, a session-local name and a non-inheritable handle.
        unsafe {
            let raw = CreateEventW(null(), 1, 0, name.as_ptr());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let event = OwnedHandle::from_raw_handle(raw);
            if exists {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "control event already exists",
                ));
            }
            Ok(Self(event))
        }
    }
    pub fn requested(&self) -> bool {
        // SAFETY: the event remains valid throughout the zero-time wait.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }
}

fn find(port: u16) -> io::Result<Option<(Mode, OwnedHandle)>> {
    for source in [Source::Live, Source::Simulation, Source::Replay] {
        for full_pad in [false, true] {
            let mode = Mode { source, full_pad };
            let name = mode.name(port);
            // SAFETY: OpenEventW returns a new owned handle on success.
            unsafe {
                let raw = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
                if !raw.is_null() {
                    return Ok(Some((mode, OwnedHandle::from_raw_handle(raw))));
                }
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(err);
                }
            }
        }
    }
    Ok(None)
}

pub fn mode(port: u16) -> io::Result<Option<Mode>> {
    Ok(find(port)?.map(|(mode, _)| mode))
}

pub fn stop(port: u16) -> io::Result<()> {
    let (_, event) = find(port)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no Apex DSU process on this port in this Windows session",
        )
    })?;
    // SAFETY: the event was opened with EVENT_MODIFY_STATE.
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clients_can_close_without_invalidating_daemon_event() {
        let port = std::process::id() as u16;
        let config = Mode {
            source: Source::Simulation,
            full_pad: true,
        };
        let signal = StopEvent::new(port, config).unwrap();
        assert_eq!(mode(port).unwrap(), Some(config));
        assert!(!signal.requested());
        stop(port).unwrap();
        assert!(signal.requested());
        drop(signal);
        assert_eq!(mode(port).unwrap(), None);
    }
}
