mod hid;

use crate::{
    input,
    options::Options,
    replay::capture::Capture,
    server::{STOP, Server},
};
use apex::{Family, Input, Session, identify};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

static FINISHED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn shutdown(signal: u32) -> i32 {
    STOP.store(true, Ordering::Relaxed);
    if !matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        // On console close Windows may terminate the process when the handler
        // returns. Give the source thread time to restore owned routing.
        for _ in 0..200 {
            if FINISHED.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    1
}

pub fn install_shutdown() -> io::Result<()> {
    // SAFETY: the handler is static, uses atomics and holds no borrowed data.
    if unsafe { SetConsoleCtrlHandler(Some(shutdown), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn finished() {
    FINISHED.store(true, Ordering::Relaxed);
}

pub fn list() -> io::Result<()> {
    let devices = hid::candidates()?;
    if devices.is_empty() {
        println!("No Apex 4, 5 or 6 Pro vendor HID collection found.");
    }
    for (i, path) in devices.iter().enumerate() {
        let id = path
            .open()
            .and_then(|mut device| identify(&mut device, &|| STOP.load(Ordering::Relaxed)));
        match id {
            Ok(id) => {
                let capabilities = if id.family == Family::Apex6Pro {
                    format!(", features {:#04x}", id.features)
                } else {
                    String::new()
                };
                println!(
                    "[{i}] {} type {:#04x} firmware {:#06x}, connection {:#04x}{capabilities}",
                    id.family, id.model, id.firmware, id.connection
                );
            }
            Err(e) => println!("[{i}] unverified HID candidate: {e}"),
        }
    }
    Ok(())
}

fn select(selected: &mut Option<hid::Path>, index: Option<usize>) -> io::Result<hid::Hid> {
    if let Some(path) = selected.as_ref() {
        // Keep explicit choices attached to a path instead of silently
        // switching when another controller occupies the vacated index.
        return path.open();
    }
    let paths = hid::candidates()?;
    if index.is_none() && paths.len() > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "multiple candidates. Use --list and choose --device N",
        ));
    }
    let path = paths.get(index.unwrap_or(0)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no matching Apex 4, 5 or 6 Pro vendor interface",
        )
    })?;
    let device = path.open()?;
    if index.is_some() {
        *selected = Some(path.clone());
    }
    Ok(device)
}

fn stream(
    server: &mut Server,
    options: &Options,
    session: &mut Session<'_, hid::Hid>,
    capture: &mut Option<Capture>,
) -> io::Result<()> {
    let id = session.identity;
    let calibration = options.calibration(id);
    eprintln!(
        "{} type {:#04x}, firmware {:#06x}, gyro {} / {:?}, accel {} / {}, {}",
        id.family,
        id.model,
        id.firmware,
        calibration.gyro_map,
        calibration.counts_per_dps,
        calibration.accel_map,
        calibration.counts_per_g,
        if session.enabled_routing() {
            "enabled temporary raw routing"
        } else {
            "using existing stream"
        }
    );
    if id.family == Family::Apex6Pro && id.firmware == 0 {
        eprintln!("Unknown firmware, assuming current axes. Check --gyro-map.");
    }
    if let Some(file) = capture {
        file.begin(id)?;
    }
    let mut last = Instant::now();
    let mut zero = false;
    while !server.stopping() {
        let report = session.read(Duration::from_millis(50))?;
        let now = Instant::now();
        if let Some(r) = report {
            if let Some(sample) = Input::decode(id.family, &r) {
                if input::publish(server, now, &sample, &calibration, options.full_pad) {
                    last = now;
                    zero = false;
                } else {
                    if id.family == Family::Apex4 {
                        // A disabled profile can still produce button reports.
                        // Stay attached without sending repeated identity queries.
                        if !zero {
                            eprintln!(
                                "Apex 4 IMU is silent. Enable gyro in the active Space Station profile."
                            );
                        }
                        server.disconnect();
                        last = now;
                    }
                    zero = true;
                }
                if let Some(file) = capture {
                    file.report(now, &r)?;
                }
            }
        }
        if last.elapsed() > Duration::from_millis(1500) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                if zero {
                    "IMU is returning zeros"
                } else {
                    "operator reports stopped"
                },
            ));
        }
    }
    Ok(())
}

pub fn run(server: &mut Server, options: &Options) -> io::Result<()> {
    let mut selected = None;
    let mut capture = options.capture.as_deref().map(Capture::new).transpose()?;
    let mut previous = String::new();
    let mut delay = Duration::from_millis(250);
    while !server.stopping() {
        let result = (|| {
            let mut device = select(&mut selected, options.device)?;
            let mut session = Session::open(&mut device, options.passive, &|| server.stopping())?;
            previous.clear();
            delay = Duration::from_millis(250);
            let result = stream(server, options, &mut session, &mut capture);
            server.disconnect();
            let restore = session.restore();
            if let Some(file) = &mut capture {
                file.end()?;
            }
            if let Err(e) = restore {
                eprintln!("Unable to restore temporary routing: {e}");
                if e.kind() == io::ErrorKind::BrokenPipe || server.stopping() {
                    return Err(e);
                }
            }
            result
        })();
        match result {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted && server.stopping() => break,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::InvalidInput
                        | io::ErrorKind::StorageFull
                        | io::ErrorKind::WriteZero
                ) || server.stopping() =>
            {
                return Err(e);
            }
            Err(e) => {
                let message = e.to_string();
                if message != previous {
                    eprintln!("Waiting for Apex controller: {message}");
                    previous = message;
                }
                server.wait_until(Instant::now() + delay);
                delay = (delay * 2).min(Duration::from_secs(3));
            }
        }
    }
    Ok(())
}
