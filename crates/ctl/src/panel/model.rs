//! UI state. All queries run on the window thread with a nonblocking socket.
use apex_control::{Mode, Source};
use dsu::{Motion, Response};
use std::{
    io,
    net::{Ipv4Addr, UdpSocket},
    process::{self, Child},
    time::{Duration, Instant},
};

pub const LIVE: u32 = 100;
pub const SIM: u32 = 101;
pub const MOTION: u32 = 102;
pub const PAD: u32 = 103;
pub const POWER: u32 = 104;
pub const PORT: u16 = dsu::DEFAULT_PORT;

pub struct Panel {
    socket: UdpSocket,
    next_check: Instant,
    last_sample: Option<Instant>,
    last_id: Option<u32>,
    rate_base: Option<(u64, u32)>,
    transition: Option<Instant>,
    child: Option<Child>,
    pub running: bool,
    pub mode: Mode,
    pub motion: Option<Motion>,
    pub hz: Option<f64>,
    pub error: Option<String>,
}

impl Panel {
    pub fn new() -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.connect((Ipv4Addr::LOCALHOST, PORT))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            next_check: Instant::now(),
            last_sample: None,
            last_id: None,
            rate_base: None,
            transition: None,
            child: None,
            running: false,
            mode: Mode {
                source: Source::Live,
                full_pad: false,
            },
            motion: None,
            hz: None,
            error: None,
        })
    }

    pub fn busy(&self) -> bool {
        self.transition.is_some()
    }

    pub fn label(&self) -> &'static str {
        match (self.running, self.busy()) {
            (true, true) => "Stopping...",
            (false, true) => "Starting...",
            (true, false) => "Stop service",
            (false, false) => "Start service",
        }
    }

    pub fn action(&mut self, id: u32) -> io::Result<()> {
        if self.busy() || (self.running && id != POWER) {
            return Ok(());
        }
        self.error = None;
        match id {
            LIVE => self.mode.source = Source::Live,
            SIM => self.mode.source = Source::Simulation,
            MOTION => self.mode.full_pad = false,
            PAD => self.mode.full_pad = true,
            POWER => {
                if self.running {
                    apex_control::stop(PORT)?;
                } else {
                    self.child = Some(apex_dsuctl::launch(PORT, self.mode)?);
                }
                self.transition = Some(Instant::now());
                self.next_check = Instant::now();
            }
            _ => (),
        }
        Ok(())
    }

    fn clear(&mut self) {
        self.motion = None;
        self.last_sample = None;
        self.hz = None;
        self.rate_base = None;
    }

    pub fn tick(&mut self) -> io::Result<()> {
        let now = Instant::now();
        if self.busy() || self.next_check <= now {
            self.next_check = now + Duration::from_millis(500);
            if let Some(child) = self.child.as_mut() {
                if let Some(exit) = child.try_wait()? {
                    self.child = None;
                    self.transition = None;
                    if !exit.success() {
                        self.error = Some("Startup or service error. See the service log.".into());
                    }
                }
            }
            let active = apex_control::mode(PORT)?;
            if self.running != active.is_some() {
                self.running = active.is_some();
                self.transition = None;
                self.clear();
                if self.running {
                    self.error = None;
                }
            }
            if self
                .transition
                .is_some_and(|t| t.elapsed() > Duration::from_secs(6))
            {
                self.transition = None;
                self.error = Some("Service timed out. Check the service log.".into());
            }
            if let Some(mode) = active {
                self.mode = mode;
                // The local control event appears before the first live sample.
                let _ = self.socket.send(&dsu::subscribe(process::id()));
            } else if self.mode.source == Source::Replay {
                self.mode.source = Source::Live;
            }
        }
        if !self.running {
            return Ok(());
        }
        let mut packet = [0; 256];
        // Bound the work per timer tick, including on malformed traffic.
        for _ in 0..256 {
            let n = match self.socket.recv(&mut packet) {
                Ok(n) => n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    break;
                }
                Err(e) => return Err(e),
            };
            if let Some((id, Response::Sample { counter, motion })) = dsu::response(&packet[..n]) {
                if self.last_id != Some(id) {
                    self.clear();
                    self.last_id = Some(id);
                }
                let t = motion.timestamp_us;
                if self.motion.is_some_and(|m| t <= m.timestamp_us) {
                    continue;
                }
                self.motion = Some(motion);
                self.last_sample = Some(now);
                let (stamp, number) = *self.rate_base.get_or_insert((t, counter));
                if t - stamp >= 500_000 {
                    self.hz =
                        Some(f64::from(counter.wrapping_sub(number)) * 1e6 / (t - stamp) as f64);
                    self.rate_base = Some((t, counter));
                }
            }
        }
        if self
            .last_sample
            .is_some_and(|t| t.elapsed() > Duration::from_millis(600))
        {
            self.clear();
        }
        Ok(())
    }
}
