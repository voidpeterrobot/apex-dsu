//! A single reader owns the vendor collection. Command replies and streamed
//! packets can arrive interleaved on the same input queue.
use crate::{Command, Family, Identity, Input, Report, Routing5, reply5, takeover_active};
use std::{
    io, thread,
    time::{Duration, Instant},
};

pub trait Transport {
    fn family(&self) -> Family;
    fn write(&mut self, report: &Report) -> io::Result<()>;
    /// None means the timeout elapsed. A zero duration polls the current queue.
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>>;
}

const POLL: Duration = Duration::from_millis(50);
const ATTEMPTS: usize = 3;
const MAX_READS: usize = 4096;

pub struct Session<'a, T: Transport> {
    device: &'a mut T,
    pub identity: Identity,
    cleanup: Option<Command>,
    first: Option<Report>,
}

fn running(stop: &impl Fn() -> bool) -> io::Result<()> {
    if stop() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "shutdown requested",
        ))
    } else {
        Ok(())
    }
}

fn drain(device: &mut impl Transport, stop: &impl Fn() -> bool) -> io::Result<()> {
    for _ in 0..256 {
        running(stop)?;
        if device.read(Duration::ZERO)?.is_none() {
            break;
        }
    }
    Ok(())
}

/// Limit the wall clock, number of pending reports and cancellation latency.
/// A timeout consumes its entire requested slice, also for scripted transports.
fn wait_for<R>(
    device: &mut impl Transport,
    millis: u64,
    stop: &impl Fn() -> bool,
    decode: impl Fn(&Report) -> Option<R>,
) -> io::Result<Option<R>> {
    let mut remaining = Duration::from_millis(millis);
    let deadline = Instant::now() + remaining;
    for _ in 0..MAX_READS {
        running(stop)?;
        remaining = remaining.min(deadline.saturating_duration_since(Instant::now()));
        if remaining.is_zero() {
            break;
        }
        let slice = POLL.min(remaining);
        match device.read(slice)? {
            Some(report) => {
                if let Some(value) = decode(&report) {
                    return Ok(Some(value));
                }
            }
            None => remaining -= slice,
        }
    }
    Ok(None)
}

fn timeout(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, msg)
}

/// Only read identity. No routing changes are made by this query.
pub fn identify(device: &mut impl Transport, stop: &impl Fn() -> bool) -> io::Result<Identity> {
    let family = device.family();
    let (attempts, window) = match family {
        Family::Apex4 => (3, 100),
        Family::Apex5 => (3, 600),
        Family::Apex6Pro => (1, 600),
    };
    drain(device, stop)?;
    for _ in 0..attempts {
        running(stop)?;
        device.write(&Command::Info(family).encode())?;
        let sent = Instant::now();
        if let Some(id) = wait_for(device, window, stop, |r| Identity::decode(family, r))? {
            id.check()?;
            return Ok(id);
        }
        if family == Family::Apex4 {
            // A V1 receiver may ignore closely spaced identity requests.
            // Include the final miss so the next rescan also respects the gap.
            while sent.elapsed() < Duration::from_millis(1500) {
                running(stop)?;
                thread::sleep(POLL);
            }
        }
    }
    Err(timeout(
        "no valid GetInfo reply (wake the controller and close Space Station)",
    ))
}

fn status5(
    device: &mut impl Transport,
    stop: &impl Fn() -> bool,
    window: u64,
) -> io::Result<Routing5> {
    drain(device, stop)?;
    running(stop)?;
    device.write(&Command::Status5.encode())?;
    let state = wait_for(device, window, stop, |r| Routing5::decode(r))?
        .ok_or_else(|| timeout("no valid Apex 5 transport status"))?;
    // REV_0800 receivers return 0x16 instead of a boolean in byte 10
    // (ApexSenseBridge #47). Preserve it via the 0xff "unchanged" flag.
    if !matches!(state.owner, 0 | 0x16) {
        return Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!(
                "Apex 5 transport is in use or ownership is unknown ({:#04x})",
                state.owner
            ),
        ));
    }
    Ok(state)
}

fn route5(
    device: &mut impl Transport,
    controller: bool,
    raw: bool,
    stop: &impl Fn() -> bool,
    window: u64,
) -> io::Result<()> {
    running(stop)?;
    device.write(&Command::Route5 { controller, raw }.encode())?;
    wait_for(device, window, stop, |r| reply5(r, 0x11).then_some(()))?
        .ok_or_else(|| timeout("Apex 5 routing acknowledgement missing"))?;
    let effective = status5(device, stop, window)?;
    if effective.controller != controller || effective.raw != raw {
        return Err(io::Error::other(format!(
            "Apex 5 requested gamepad={controller}, raw={raw} but read back gamepad={}, raw={}",
            effective.controller, effective.raw
        )));
    }
    Ok(())
}

impl<'a, T: Transport> Session<'a, T> {
    pub fn open(device: &'a mut T, passive: bool, stop: &impl Fn() -> bool) -> io::Result<Self> {
        let identity = identify(device, stop)?;
        let mut session = Self {
            device,
            identity,
            cleanup: None,
            first: None,
        };
        for attempt in 1..=ATTEMPTS {
            let result = match identity.family {
                Family::Apex4 => session
                    .operator(1500, stop)?
                    .ok_or_else(|| timeout("no Apex 4 state reports (use DInput mode)")),
                Family::Apex5 => session.start5(passive, stop),
                Family::Apex6Pro => session.start6(passive, stop),
            };
            match result {
                Ok(first) => {
                    session.first = Some(first);
                    return Ok(session);
                }
                Err(e)
                    if identity.family == Family::Apex6Pro
                        && e.kind() == io::ErrorKind::TimedOut
                        && attempt < ATTEMPTS
                        && !passive =>
                {
                    running(stop)?;
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    fn operator(&mut self, millis: u64, stop: &impl Fn() -> bool) -> io::Result<Option<Report>> {
        let family = self.identity.family;
        wait_for(self.device, millis, stop, |r| {
            Input::decode(family, r).map(|_| *r)
        })
    }

    fn start5(&mut self, passive: bool, stop: &impl Fn() -> bool) -> io::Result<Report> {
        let initial = status5(self.device, stop, 750)?;
        if !initial.raw && !passive {
            if let Some(report) = self.operator(150, stop)? {
                return Ok(report);
            }
            running(stop)?;
            // Remember both flags before writing. A lost reply doesn't mean
            // the receiver ignored the command.
            self.cleanup = Some(Command::Route5 {
                controller: initial.controller,
                raw: initial.raw,
            });
            route5(self.device, initial.controller, true, stop, 750)?;
        }
        self.operator(1500, stop)?
            .ok_or_else(|| timeout("no Apex 5 operator reports"))
    }

    fn start6(&mut self, passive: bool, stop: &impl Fn() -> bool) -> io::Result<Report> {
        running(stop)?;
        drain(self.device, stop)?;
        self.device.write(&Command::Status6.encode())?;
        let taken = wait_for(self.device, 750, stop, |b| takeover_active(b))?
            .ok_or_else(|| timeout("no valid transport status (0x10)"))?;
        if taken {
            // An external owner may have acquired routing between attempts.
            self.cleanup = None;
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "another application owns the input transport",
            ));
        }
        if let Some(first) = self.operator(if passive { 1500 } else { 150 }, stop)? {
            return Ok(first);
        }
        if passive {
            return Err(timeout("no existing operator stream in passive mode"));
        }
        running(stop)?;
        // The device can accept a write even if completion is lost.
        self.cleanup = Some(Command::Route6(false));
        self.device.write(&Command::Route6(true).encode())?;
        self.operator(1500, stop)?
            .ok_or_else(|| timeout("no motion report after enabling raw routing"))
    }

    pub fn enabled_routing(&self) -> bool {
        self.cleanup.is_some()
    }

    pub fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        match self.first.take() {
            Some(first) => Ok(Some(first)),
            None => self.device.read(timeout),
        }
    }

    /// Best effort after a write failure. Never reopen a different device
    /// for cleanup. Subsequent calls are idempotent.
    pub fn restore(&mut self) -> io::Result<()> {
        let Some(restore) = self.cleanup.take() else {
            return Ok(());
        };
        let mut result = Ok(());
        for _ in 0..ATTEMPTS {
            result = if let Command::Route5 { controller, raw } = restore {
                // Do not overwrite another application's changes. Also
                // handles completion loss when an earlier restore succeeded.
                status5(self.device, &|| false, 250).and_then(|current| {
                    if current.controller != controller {
                        return Err(io::Error::new(
                            io::ErrorKind::ResourceBusy,
                            "Apex 5 gamepad routing changed externally",
                        ));
                    }
                    if current.raw == raw {
                        return Ok(());
                    }
                    route5(self.device, controller, raw, &|| false, 250)
                })
            } else {
                self.device.write(&restore.encode())
            };
            match &result {
                Err(e)
                    if !matches!(
                        e.kind(),
                        io::ErrorKind::NotConnected
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ResourceBusy
                    ) =>
                {
                    continue;
                }
                _ => break,
            }
        }
        result
    }
}

impl<T: Transport> Drop for Session<'_, T> {
    fn drop(&mut self) {
        if let Err(e) = self.restore() {
            eprintln!("could not restore Apex routing on session exit: {e}");
        }
    }
}
