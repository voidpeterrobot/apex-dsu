//! DSU monitor and local Windows process control. Never opens a controller.
#![forbid(unsafe_code)]
use dsu::{Motion, Response};
use std::{
    env, io,
    net::{Ipv4Addr, UdpSocket},
    process::{self, ExitCode},
    time::{Duration, Instant},
};

const HELP: &str = "apex-dsuctl [status|watch|bias] [--port PORT] [--seconds N]

  status   Check slot 0 and report the server and controller IDs (default)
  watch    Monitor live acceleration, angular rates and sample frequency
  bias     Estimate stationary offset over 5 seconds with the pad at rest
  start    Start the Windows service in the background [--simulate] [--full-pad]
  stop     Ask the Windows service to restore routing and exit

Use bias on an uncorrected stream with no --gyro-bias.
Closing the monitor leaves the service running.";

#[derive(Default)]
struct Bias {
    n: u64,
    mean: [f64; 3],
    m2: [f64; 3],
    moved: bool,
}

impl Bias {
    fn update(&mut self, m: Motion) {
        let gravity = m.accel_g.iter().map(|x| x * x).sum::<f32>().sqrt();
        self.moved |= !(0.75..=1.25).contains(&gravity);
        self.n += 1;
        for (i, value) in m.gyro_dps.iter().enumerate() {
            let x = f64::from(*value);
            self.moved |= !x.is_finite() || x.abs() > 8.;
            let delta = x - self.mean[i];
            self.mean[i] += delta / self.n as f64;
            self.m2[i] += delta * (x - self.mean[i]);
        }
    }

    fn estimate(self) -> io::Result<[f64; 3]> {
        if self.n < 50 || self.moved || self.m2.iter().any(|v| v / self.n as f64 > 1.0) {
            return Err(io::Error::other(
                "too few stable samples. Leave the pad flat and still, then try again",
            ));
        }
        Ok(self.mean)
    }
}

fn monitor(command: &str, port: u16, duration: Option<Duration>) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    let client = process::id();
    let begin = Instant::now();
    let mut renewal = begin;
    let mut display = begin;
    let mut first = None;
    let mut last = None;
    let mut samples = 0u64;
    let mut stats = Bias::default();
    let mut buf = [0; 512];
    let mut alive = false;
    while duration.is_none_or(|d| begin.elapsed() < d) {
        let now = Instant::now();
        if now >= renewal {
            socket.send(&dsu::query_port(client))?;
            if command != "status" {
                socket.send(&dsu::subscribe(client))?;
            }
            renewal = now + Duration::from_secs(1);
        }
        let n = match socket.recv(&mut buf) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        let Some((server, reply)) = dsu::response(&buf[..n]) else {
            continue;
        };
        match reply {
            Response::Port(mac) => {
                if command == "status" {
                    let state = match mac {
                        Some(mac) => format!(
                            "connected ({:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x})",
                            mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
                        ),
                        None => "disconnected".to_owned(),
                    };
                    println!("DSU {server:08x} at 127.0.0.1:{port} | slot 0 {state}");
                    return Ok(());
                }
                if mac.is_none() {
                    if command == "bias" {
                        return Err(io::Error::other("slot 0 disconnected"));
                    }
                    eprintln!("Waiting for slot 0...");
                    first = None;
                    last = None;
                    samples = 0;
                }
            }
            Response::Sample { motion: m, counter } => {
                let t = m.timestamp_us;
                if last.is_some_and(|x| x >= t) {
                    continue;
                }
                last = Some(t);
                let origin = *first.get_or_insert(t);
                samples += 1;
                if command == "bias" {
                    stats.update(m);
                }
                if command == "watch" && now >= display {
                    let hz = (samples - 1) as f64 * 1e6 / (t - origin).max(1) as f64;
                    println!(
                        "#{counter} {hz:.1} Hz | g {:.3?} | deg/s {:.2?}",
                        m.accel_g, m.gyro_dps
                    );
                    display = now + Duration::from_millis(250);
                }
            }
        }
        alive = true;
    }
    if !alive {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "no DSU reply"));
    }
    if command == "bias" {
        let [p, y, r] = stats.estimate()?;
        println!("Suggested daemon option: --gyro-bias {p:.4},{y:.4},{r:.4}");
    }
    Ok(())
}

#[cfg(windows)]
fn control(start: bool, port: u16, simulate: bool, full_pad: bool) -> io::Result<()> {
    use apex_control::{Mode, Source, mode};
    let mut child = if start {
        let source = if simulate {
            Source::Simulation
        } else {
            Source::Live
        };
        Some(apex_dsuctl::launch(port, Mode { source, full_pad })?)
    } else {
        apex_control::stop(port)?;
        None
    };
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(6) {
        if let Some(p) = child.as_mut() {
            if let Some(exit) = p.try_wait()? {
                return Err(io::Error::other(format!(
                    "service exited ({exit}). Check {}",
                    apex_dsuctl::log_path(port)?.display()
                )));
            }
        }
        if mode(port)?.is_some() == start {
            println!(
                "Apex DSU on port {port} {}",
                if start { "started" } else { "stopped" }
            );
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "service did not change state",
    ))
}

fn run() -> Result<(), String> {
    let mut command = None;
    let mut port = dsu::DEFAULT_PORT;
    let mut seconds = None;
    let mut simulate = false;
    let mut full_pad = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            "--port" => {
                port = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or("invalid port")?
            }
            "--seconds" => {
                seconds = Some(
                    args.next()
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|n| *n > 0)
                        .ok_or("invalid duration")?,
                )
            }
            "--simulate" => simulate = true,
            "--full-pad" => full_pad = true,
            "status" | "watch" | "bias" | "start" | "stop" if command.is_none() => {
                command = Some(arg)
            }
            _ => return Err(format!("unexpected argument {arg}. See --help")),
        }
    }
    let command = command.as_deref().unwrap_or("status");
    if command != "start" && (simulate || full_pad) {
        return Err("--simulate and --full-pad require start".into());
    }
    if matches!(command, "start" | "stop") {
        if seconds.is_some() {
            return Err("--seconds is for monitoring only".into());
        }
        #[cfg(windows)]
        return control(command == "start", port, simulate, full_pad).map_err(|e| e.to_string());
        #[cfg(not(windows))]
        return Err("start and stop require Windows".into());
    }
    let seconds = seconds.or(match command {
        "status" => Some(2),
        "bias" => Some(5),
        _ => None,
    });
    monitor(
        command,
        port,
        seconds.map(|s| Duration::from_secs(s.into())),
    )
    .map_err(|e| format!("127.0.0.1:{port}: {e}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("apex-dsuctl: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_stable_stationary_samples() {
        for rate in [1., 4., f32::NAN] {
            let mut b = Bias::default();
            for i in 0..100 {
                b.update(Motion {
                    timestamp_us: i,
                    accel_g: [0., -1., 0.],
                    gyro_dps: [if i % 2 == 0 { 1. } else { rate }, 0., 0.],
                });
            }
            if rate == 1. {
                assert_eq!(b.estimate().unwrap(), [1., 0., 0.]);
            } else {
                assert!(b.estimate().is_err());
            }
        }
    }
}
