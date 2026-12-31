//! All device access stays on the source thread. Overlapped operations have
//! finite deadlines, including the write that requests temporary routing.
use apex6::{PRODUCT, REPORT_LEN, Report, Transport, USAGE_PAGE, VENDOR};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*},
        Foundation::*,
        Storage::FileSystem::*,
        System::{IO::*, Threading::*},
    },
    core::GUID,
};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Path(Vec<u16>);

struct DeviceSet(HDEVINFO);

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: only a successful SetupDiGetClassDevsW creates a set.
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

pub fn candidates() -> io::Result<Vec<Path>> {
    let mut guid = GUID::default();
    let mut paths = Vec::new();
    // SAFETY: the interface data is initialized with its native struct
    // size and lives as long as each detail query. Details are variable
    // length. Allocate the requested byte count aligned to a DWORD.
    unsafe {
        HidD_GetHidGuid(&mut guid);
        let raw = SetupDiGetClassDevsW(
            &guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if raw == -1 {
            return Err(io::Error::last_os_error());
        }
        let set = DeviceSet(raw);
        for index in 0.. {
            let mut entry = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(set.0, null(), &guid, index, &mut entry) == 0 {
                let code = GetLastError();
                if code == ERROR_NO_MORE_ITEMS {
                    break;
                }
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            let mut bytes = 0;
            SetupDiGetDeviceInterfaceDetailW(set.0, &entry, null_mut(), 0, &mut bytes, null_mut());
            type Detail = SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            if (bytes as usize) < size_of::<Detail>() {
                continue;
            }
            let mut storage = vec![0u32; (bytes as usize).div_ceil(4)];
            let detail = storage.as_mut_ptr().cast::<Detail>();
            (*detail).cbSize = size_of::<Detail>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(
                set.0,
                &entry,
                detail,
                bytes,
                null_mut(),
                null_mut(),
            ) == 0
            {
                continue; // Removed between enumeration and the detail query.
            }
            let offset = std::mem::offset_of!(Detail, DevicePath);
            let name = std::slice::from_raw_parts(
                storage.as_ptr().byte_add(offset).cast::<u16>(),
                (bytes as usize - offset) / 2,
            );
            let Some(end) = name.iter().position(|&c| c == 0) else {
                continue;
            };
            let path = Path(name[..=end].to_vec());
            if path.handle(0).and_then(|h| lengths(&h)).is_ok() {
                paths.push(path);
            }
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

impl Path {
    fn handle(&self, access: u32) -> io::Result<OwnedHandle> {
        // SAFETY: private Path contains one NUL-terminated device path.
        unsafe {
            let handle = CreateFileW(
                self.0.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(OwnedHandle::from_raw_handle(handle))
        }
    }

    pub fn open(&self) -> io::Result<Hid> {
        let file = self.handle(GENERIC_READ | GENERIC_WRITE)?;
        // Re-check on the actual handle in case the device changed after enumeration.
        let (input, output) = lengths(&file)?;
        if input < 32 || output < REPORT_LEN {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unexpected report lengths ({input} input, {output} output)"),
            ));
        }
        let operation = Operation::new(input.max(output))?;
        Ok(Hid {
            file,
            input,
            output,
            operation: Some(operation),
        })
    }
}

fn lengths(file: &OwnedHandle) -> io::Result<(usize, usize)> {
    let handle = file.as_raw_handle();
    let mut attr = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let mut data = 0;
    let mut caps = HIDP_CAPS::default();
    // SAFETY: keep the file alive and release preparsed data immediately
    // after querying caps, including on a failed query.
    unsafe {
        if !HidD_GetAttributes(handle, &mut attr) {
            return Err(io::Error::last_os_error());
        }
        if (attr.VendorID, attr.ProductID) != (VENDOR, PRODUCT) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if !HidD_GetPreparsedData(handle, &mut data) {
            return Err(io::Error::last_os_error());
        }
        let status = HidP_GetCaps(data, &mut caps);
        HidD_FreePreparsedData(data);
        if status != HIDP_STATUS_SUCCESS || caps.UsagePage != USAGE_PAGE {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    Ok((
        caps.InputReportByteLength.into(),
        caps.OutputReportByteLength.into(),
    ))
}

struct Operation {
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buffer: Vec<u8>,
}

impl Operation {
    fn new(size: usize) -> io::Result<Self> {
        // SAFETY: an unnamed, manual-reset event with exactly one owner.
        let event = unsafe {
            let raw = CreateEventW(null(), 1, 0, null());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(raw)
        };
        Ok(Self {
            event,
            overlapped: Box::default(),
            buffer: vec![0; size],
        })
    }
}

pub struct Hid {
    file: OwnedHandle,
    input: usize,
    output: usize,
    operation: Option<Operation>,
}

impl Hid {
    fn transfer(&mut self, write: Option<&Report>, timeout: Duration) -> io::Result<usize> {
        let op = self.operation.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let handle = self.file.as_raw_handle();
        let event = op.event.as_raw_handle();
        let millis = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        *op.overlapped = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let ptr = &raw mut *op.overlapped;
        // SAFETY: only one transfer can borrow this device. The allocation
        // sizes come from its descriptor. Neither buffer nor OVERLAPPED is
        // accessed by Rust again until completion or cancellation is confirmed.
        unsafe {
            if ResetEvent(event) == 0 {
                return Err(io::Error::last_os_error());
            }
            let ok = if let Some(report) = write {
                op.buffer[..self.output].fill(0);
                op.buffer[..REPORT_LEN].copy_from_slice(report);
                WriteFile(
                    handle,
                    op.buffer.as_ptr(),
                    self.output as u32,
                    null_mut(),
                    ptr,
                )
            } else {
                ReadFile(
                    handle,
                    op.buffer.as_mut_ptr(),
                    self.input as u32,
                    null_mut(),
                    ptr,
                )
            };
            if ok == 0 {
                let err = GetLastError();
                if err != ERROR_IO_PENDING {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
                let wait = WaitForSingleObject(event, millis);
                if wait != WAIT_OBJECT_0 {
                    let wait_error = GetLastError();
                    CancelIoEx(handle, ptr);
                    // CancelIoEx merely requests cancellation. If a broken driver
                    // never completes it, keep kernel-owned memory valid until
                    // process exit. The source treats this as terminal.
                    if WaitForSingleObject(event, 500) != WAIT_OBJECT_0 {
                        std::mem::forget(self.operation.take());
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "HID cancellation stalled, refusing further I/O",
                        ));
                    }
                    if wait != WAIT_TIMEOUT {
                        return Err(io::Error::from_raw_os_error(wait_error as i32));
                    }
                }
            }
            let mut bytes = 0;
            if GetOverlappedResult(handle, ptr, &mut bytes, 0) == 0 {
                let err = GetLastError();
                if err == ERROR_IO_INCOMPLETE {
                    // Never reuse memory still owned by a misbehaving driver.
                    std::mem::forget(self.operation.take());
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "HID signaled before completion, refusing further I/O",
                    ));
                }
                if err == ERROR_OPERATION_ABORTED {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "HID request cancelled",
                    ));
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            Ok(bytes as usize)
        }
    }
}

impl Transport for Hid {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        let n = self.transfer(Some(report), Duration::from_secs(1))?;
        if n != self.output {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "incomplete HID output report",
            ));
        }
        Ok(())
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let n = match self.transfer(None, timeout) {
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Ok(None),
            other => other?,
        };
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "HID read returned no data",
            ));
        }
        let mut out = [0; REPORT_LEN];
        let bytes = &self.operation.as_ref().unwrap().buffer[..n];
        // Validate the actual byte count before padding. A short Windows
        // report must never acquire a synthetic zero checksum.
        if let Some(frame) = apex6::frame(bytes) {
            out[1..].copy_from_slice(frame);
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apex6::Command;
    use std::{
        fs::File,
        io::{Read, Write},
    };
    use windows_sys::Win32::System::Pipes::*;

    // A local message pipe exercises the real overlapped handle, buffers and
    // cancellation path without enumerating or writing to an attached pad.
    #[test]
    fn overlapped_timeout_then_reuse_framing_and_disconnect() -> io::Result<()> {
        let name = format!(r"\\.\pipe\ApexDSU-test-{}", std::process::id());
        let path = Path(name.encode_utf16().chain([0]).collect());
        // SAFETY: the name is NUL-terminated. File owns the synchronous end.
        let mut peer = unsafe {
            let handle = CreateNamedPipeW(
                path.0.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                1000,
                null(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            File::from_raw_handle(handle)
        };
        let mut device = Hid {
            file: path.handle(GENERIC_READ | GENERIC_WRITE)?,
            input: 64,
            output: 64,
            operation: Some(Operation::new(64)?),
        };
        // SAFETY: the server end is synchronous. The client is already open.
        if unsafe { ConnectNamedPipe(peer.as_raw_handle(), null_mut()) } == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
                return Err(err);
            }
        }
        assert_eq!(device.read(Duration::ZERO)?, None);
        assert_eq!(device.read(Duration::from_millis(5))?, None);

        let timeout = Duration::from_secs(1);
        let report = Command::Status.encode();
        // Dirty the input buffer so a following padded write must clear it.
        let mut padded = [0xaa; 64];
        padded[..REPORT_LEN].copy_from_slice(&report);
        peer.write_all(&padded)?;
        assert_eq!(device.read(timeout)?, Some(report));
        device.write(&report)?;
        peer.read_exact(&mut padded)?;
        assert_eq!(padded[..REPORT_LEN], report);
        assert!(padded[REPORT_LEN..].iter().all(|&b| b == 0));

        peer.write_all(&report[1..])?;
        assert_eq!(device.read(timeout)?, Some(report));
        // This truncated frame would pass if padded to a zero checksum.
        let mut short = [0; REPORT_LEN - 1];
        short[1..3].copy_from_slice(&[0x5a, 0xa5]);
        peer.write_all(&short)?;
        assert!(apex6::frame(&device.read(timeout)?.unwrap()).is_none());
        drop(peer);
        assert!(device.read(timeout).is_err());
        Ok(())
    }
}
