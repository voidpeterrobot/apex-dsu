//! A single reader owns the vendor collection. Command replies and streamed
//! packets can arrive interleaved on the same input queue.
use crate::{Command, Identity, Input, Report, takeover_active};
use std::{
    io, thread,
    time::{Duration, Instant},
};

pub trait Transport {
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
    owned: bool,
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
    drain(device, stop)?;
    running(stop)?;
    device.write(&Command::Info.encode())?;
    let id = wait_for(device, 600, stop, |r| Identity::decode(r))?
        .ok_or_else(|| timeout("no valid GetInfo reply (is the controller awake?)"))?;
    id.check()?;
    Ok(id)
}

impl<'a, T: Transport> Session<'a, T> {
    pub fn open(device: &'a mut T, passive: bool, stop: &impl Fn() -> bool) -> io::Result<Self> {
        let identity = identify(device, stop)?;
        let mut session = Self {
            device,
            identity,
            owned: false,
            first: None,
        };
        for attempt in 1..=ATTEMPTS {
            match session.start(passive, stop) {
                Ok(first) => {
                    session.first = Some(first);
                    return Ok(session);
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut && attempt < ATTEMPTS && !passive => {
                    running(stop)?;
                    thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    fn start(&mut self, passive: bool, stop: &impl Fn() -> bool) -> io::Result<Report> {
        running(stop)?;
        drain(self.device, stop)?;
        self.device.write(&Command::Status.encode())?;
        let taken = wait_for(self.device, 750, stop, |b| takeover_active(b))?
            .ok_or_else(|| timeout("no valid transport status (0x10)"))?;
        if taken {
            // An external owner may have acquired routing between attempts.
            self.owned = false;
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "another application owns the input transport",
            ));
        }
        let operator = |r: &Report| Input::decode(r).map(|_| *r);
        if let Some(first) = wait_for(
            self.device,
            if passive { 1500 } else { 150 },
            stop,
            operator,
        )? {
            return Ok(first);
        }
        if passive {
            return Err(timeout("no existing operator stream in passive mode"));
        }
        running(stop)?;
        // The device can accept a write even if completion is lost.
        self.owned = true;
        self.device.write(&Command::Route(true).encode())?;
        wait_for(self.device, 1500, stop, operator)?
            .ok_or_else(|| timeout("no motion report after enabling raw routing"))
    }

    pub fn enabled_routing(&self) -> bool {
        self.owned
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
        if !std::mem::take(&mut self.owned) {
            return Ok(());
        }
        let mut result = Ok(());
        for _ in 0..ATTEMPTS {
            result = self.device.write(&Command::Route(false).encode());
            match &result {
                Err(e)
                    if !matches!(
                        e.kind(),
                        io::ErrorKind::NotConnected | io::ErrorKind::BrokenPipe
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
