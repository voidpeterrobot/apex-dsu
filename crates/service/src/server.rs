use crate::options::Options;
use dsu::{Controls, Leases, MAX_CLIENTS, Motion, Request};
use std::{
    hash::{BuildHasher, RandomState},
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// One virtual slot for the lifetime of this installation, independent of
// transport. Never forward a physical serial number over the socket.
const MAC: dsu::Mac = [0x02, 0x37, 0xd7, 0x25, 0x02, 0x01];
const STALE: Duration = Duration::from_millis(500);
pub static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct State {
    last: Option<Instant>,
    leases: Leases,
}

impl State {
    fn connected(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|t| now.saturating_duration_since(t) < STALE)
    }
}

fn listen(socket: UdpSocket, id: u32, state: Arc<Mutex<State>>, verbose: bool) -> io::Result<()> {
    let mut buf = [0; 1024];
    let mut log_window = Instant::now();
    let mut logged = 0;
    while !STOP.load(Ordering::Relaxed) {
        let (n, addr) = match socket.recv_from(&mut buf) {
            Ok(pair) => pair,
            // Windows may report a closed subscriber as WSAECONNRESET and
            // an oversized datagram as WSAEMSGSIZE. Neither kills discovery.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionRefused
                ) || e.raw_os_error() == Some(10040) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        if !addr.ip().is_loopback() {
            continue;
        }
        let Some((client, req)) = dsu::request(&buf[..n]) else {
            continue;
        };
        let now = Instant::now();
        if verbose {
            // Some clients renew after every sample.
            if now.duration_since(log_window) >= Duration::from_secs(5) {
                if logged > 8 {
                    eprintln!(
                        "DSU: {} additional requests in the last interval",
                        logged - 8
                    );
                }
                log_window = now;
                logged = 0;
            }
            if logged < 8 {
                eprintln!("DSU {addr} client {client:08x}: {req:?}");
            }
            logged += 1;
        }
        match req {
            Request::Version => {
                let _ = socket.send_to(&dsu::version_reply(id), addr);
            }
            Request::Ports(slots) => {
                let connected = state.lock().unwrap().connected(now);
                for &slot in slots {
                    let pad = (connected && slot == 0).then_some(MAC);
                    let _ = socket.send_to(&dsu::port_reply(id, slot, pad), addr);
                }
            }
            Request::Register(filter) => {
                // The slot and MAC survive a temporary disconnect. Honor a
                // subscription during that gap, but only publish fresh samples.
                state
                    .lock()
                    .unwrap()
                    .leases
                    .register(now, addr, client, filter, MAC);
            }
        }
    }
    Ok(())
}

pub struct Server {
    #[cfg(windows)]
    stop: apex_control::StopEvent,
    socket: UdpSocket,
    receiver: JoinHandle<io::Result<()>>,
    state: Arc<Mutex<State>>,
    destinations: Vec<SocketAddr>,
    id: u32,
    pub epoch: Instant,
    duration: Option<Duration>,
    last_us: u64,
    samples: u64,
    sent: u64,
    dropped: u64,
    // Fixed 10 us bins, with a final overflow bin. No per-sample allocation.
    latency: Option<Box<[u64; 1001]>>,
}

fn percentile(bins: &[u64], percent: u64) -> usize {
    let mut target = (bins.iter().sum::<u64>() * percent).div_ceil(100);
    for (i, &count) in bins.iter().enumerate() {
        if target <= count {
            return i;
        }
        target -= count;
    }
    bins.len()
}

impl Server {
    pub fn bind(options: &Options) -> io::Result<Self> {
        let port = options.port;
        let verbose = options.verbose;
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| {
            let hint = if e.kind() == io::ErrorKind::AddrInUse {
                ". Stop the other DSU server or select --port"
            } else {
                ""
            };
            io::Error::new(
                e.kind(),
                format!("cannot bind 127.0.0.1:{port} ({e}){hint}"),
            )
        })?;
        socket.set_read_timeout(Some(Duration::from_millis(250)))?;
        socket.set_write_timeout(Some(Duration::from_millis(5)))?;
        let id = RandomState::new().hash_one(std::process::id()) as u32;
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let rx = socket.try_clone()?;
        let addr = socket.local_addr()?;
        #[cfg(windows)]
        let stop = {
            use crate::options::Source;
            let source = match options.source {
                Source::Live => apex_control::Source::Live,
                Source::Simulate(_) => apex_control::Source::Simulation,
                Source::Replay(_) => apex_control::Source::Replay,
                Source::List => unreachable!(),
            };
            apex_control::StopEvent::new(
                addr.port(),
                apex_control::Mode {
                    source,
                    full_pad: options.full_pad,
                },
            )?
        };
        let receiver = thread::Builder::new()
            .name("dsu-receive".into())
            .spawn(move || listen(rx, id, shared, verbose))?;
        eprintln!("DSU v{} listening on {addr}", dsu::VERSION);
        Ok(Self {
            #[cfg(windows)]
            stop,
            socket,
            receiver,
            state,
            id,
            epoch: Instant::now(),
            duration: options.duration,
            destinations: Vec::with_capacity(MAX_CLIENTS),
            last_us: 0,
            samples: 0,
            sent: 0,
            dropped: 0,
            latency: verbose.then(|| Box::new([0; 1001])),
        })
    }

    pub fn stopping(&self) -> bool {
        #[cfg(windows)]
        if self.stop.requested() {
            return true;
        }
        STOP.load(Ordering::Relaxed)
            || self.receiver.is_finished()
            || self.duration.is_some_and(|d| self.epoch.elapsed() >= d)
    }

    pub fn wait_until(&self, target: Instant) -> bool {
        while !self.stopping() {
            let wait = target.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return true;
            }
            thread::sleep(wait.min(Duration::from_millis(50)));
        }
        false
    }

    pub fn disconnect(&self) {
        self.state.lock().unwrap().last = None;
    }

    pub fn publish(
        &mut self,
        at: Instant,
        accel_g: [f32; 3],
        gyro_dps: [f32; 3],
        controls: Controls,
    ) {
        // Preserve monotonic timestamps across reattachment and replay loops.
        self.last_us = (at.duration_since(self.epoch).as_micros() as u64).max(self.last_us + 1);
        self.samples += 1;
        {
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            state.last = Some(now);
            state.leases.destinations(now, &mut self.destinations);
        }
        if self.destinations.is_empty() {
            return;
        }
        let motion = Motion {
            timestamp_us: self.last_us,
            accel_g,
            gyro_dps,
        };
        let data = dsu::data_reply(self.id, MAC, self.samples as u32, controls, motion);
        for addr in &self.destinations {
            if self.socket.send_to(&data, *addr).is_ok() {
                self.sent += 1;
            } else {
                self.dropped += 1;
            }
        }
        if let Some(bins) = &mut self.latency {
            let bucket = (at.elapsed().as_micros() / 10).min(1000) as usize;
            bins[bucket] += 1;
        }
    }

    pub fn finish(self) -> io::Result<()> {
        STOP.store(true, Ordering::Relaxed);
        // Wake the receiver promptly even if there are no clients.
        let _ = self.socket.send_to(&[], self.socket.local_addr()?);
        let result = self
            .receiver
            .join()
            .map_err(|_| io::Error::other("DSU receiver panicked"))?;
        eprintln!(
            "Stopped: {} samples, {} datagrams sent, {} send failures",
            self.samples, self.sent, self.dropped
        );
        if let Some(bins) = self.latency {
            if self.sent > 0 {
                for p in [50, 95, 99] {
                    let index = percentile(bins.as_slice(), p);
                    if index == 1000 {
                        eprintln!("Sample to UDP send p{p} >= 10000 us");
                    } else {
                        eprintln!("Sample to UDP send p{p} < {} us", (index + 1) * 10);
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nearest_rank() {
        assert_eq!(super::percentile(&[0, 95, 4, 1], 95), 1);
        assert_eq!(super::percentile(&[0, 95, 4, 1], 99), 2);
        assert_eq!(super::percentile(&[0, 95, 4, 1], 100), 3);
    }
}
