//! Line-oriented captures contain only elapsed microseconds, model/firmware
//! and validated operator frames. No HID path, serial or profile information.
use crate::{input, options::Options, server::Server};
use apex6::{Identity, Input, Report};
use std::{
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug)]
enum Event {
    Info(Identity),
    Sample(Report),
    Disconnect,
}

fn number(text: Option<&str>) -> Result<u16, &'static str> {
    u16::from_str_radix(text.ok_or("missing model or firmware")?, 16)
        .map_err(|_| "invalid hexadecimal model or firmware")
}

fn parse(line: &str) -> Result<Option<(Duration, Event)>, &'static str> {
    let mut fields = line.split('#').next().unwrap().split_whitespace();
    let Some(time) = fields.next() else {
        return Ok(None);
    };
    let t = Duration::from_micros(time.parse().map_err(|_| "invalid timestamp")?);
    let event = match fields.next().ok_or("missing event")? {
        "info" => {
            let id = Identity {
                model: number(fields.next())?
                    .try_into()
                    .map_err(|_| "invalid model")?,
                firmware: number(fields.next())?,
                features: 1,
                connection: 0,
            };
            id.check().map_err(|_| "unsupported model")?;
            Event::Info(id)
        }
        "disconnect" => Event::Disconnect,
        hex => {
            if !hex.is_ascii() || !matches!(hex.len(), 64 | 66) {
                return Err("expected 32 or 33 report bytes");
            }
            let mut report = [0; 33];
            let offset = 33 - hex.len() / 2;
            for (i, dst) in report[offset..].iter_mut().enumerate() {
                *dst = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "invalid hex")?;
            }
            if Input::decode(&report).is_none() {
                return Err("invalid operator report or checksum");
            }
            Event::Sample(report)
        }
    };
    if fields.next().is_some() {
        return Err("unexpected trailing fields");
    }
    Ok(Some((t, event)))
}

pub fn run(server: &mut Server, options: &Options, path: &Path) -> io::Result<()> {
    let mut last_id = None;
    loop {
        let file = BufReader::new(File::open(path)?);
        let start = Instant::now();
        let mut prev = Duration::ZERO;
        let mut calibration = None;
        let mut received = false;
        for (i, raw) in file.lines().enumerate() {
            let invalid = |msg: &str| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}:{}: {msg}", path.display(), i + 1),
                )
            };
            let Some((elapsed, event)) = parse(&raw?).map_err(invalid)? else {
                continue;
            };
            if elapsed < prev {
                return Err(invalid("time went backwards"));
            }
            prev = elapsed;
            let at = start
                .checked_add(elapsed)
                .ok_or_else(|| invalid("timestamp overflow"))?;
            if !server.wait_until(at) {
                return Ok(());
            }
            match event {
                Event::Info(id) => {
                    let c = options.calibration(id);
                    if last_id != Some(id) {
                        eprintln!(
                            "Replay type {:#04x}, firmware {:#06x}, gyro {}, accel {}",
                            id.model, id.firmware, c.gyro_map, c.accel_map
                        );
                        last_id = Some(id);
                    }
                    calibration = Some(c);
                }
                Event::Disconnect => {
                    server.disconnect();
                    calibration = None;
                }
                Event::Sample(report) => {
                    let c = calibration
                        .as_ref()
                        .ok_or_else(|| invalid("expected info before report"))?;
                    let sample = Input::decode(&report).unwrap();
                    received |= input::publish(server, at, &sample, c, options.full_pad);
                }
            }
        }
        if !received {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "capture contains no usable IMU samples",
            ));
        }
        if !options.repeat || !server.wait_until(Instant::now() + Duration::from_millis(6)) {
            return Ok(());
        }
    }
}

#[cfg(any(test, all(windows, feature = "hid")))]
pub mod capture {
    use super::*;
    use std::io::{BufWriter, Write};

    pub struct Capture {
        out: BufWriter<File>,
        start: Option<Instant>,
        flushed: Instant,
    }

    impl Capture {
        pub fn new(path: &Path) -> io::Result<Self> {
            Ok(Self {
                out: BufWriter::new(File::create_new(path)?),
                start: None,
                flushed: Instant::now(),
            })
        }

        fn us(&mut self, now: Instant) -> u128 {
            now.duration_since(*self.start.get_or_insert(now))
                .as_micros()
        }

        pub fn begin(&mut self, id: Identity) -> io::Result<()> {
            let t = self.us(Instant::now());
            writeln!(self.out, "{t} info {:02x} {:04x}", id.model, id.firmware)
        }

        pub fn report(&mut self, now: Instant, report: &Report) -> io::Result<()> {
            let t = self.us(now);
            write!(self.out, "{t} ")?;
            for byte in report {
                write!(self.out, "{byte:02x}")?;
            }
            writeln!(self.out)?;
            if self.flushed.elapsed() >= Duration::from_secs(1) {
                self.out.flush()?;
                self.flushed = now;
            }
            Ok(())
        }

        pub fn end(&mut self) -> io::Result<()> {
            let t = self.us(Instant::now());
            writeln!(self.out, "{t} disconnect")?;
            self.out.flush()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captures_round_trip_and_never_overwrite() {
        let path = std::env::temp_dir().join(format!(
            "apex-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let id = Identity {
            model: 0x99,
            firmware: 0x9068,
            features: 1,
            connection: 0,
        };
        let mut report = [0; 33];
        report[..4].copy_from_slice(&[0, 0x5a, 0xa5, 0xef]);
        report[32] = 0xef;
        let mut capture = capture::Capture::new(&path).unwrap();
        assert!(capture::Capture::new(&path).is_err());
        capture.begin(id).unwrap();
        capture.report(Instant::now(), &report).unwrap();
        capture.end().unwrap();
        drop(capture);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut events = text.lines().map(|s| parse(s).unwrap().unwrap().1);
        assert!(matches!(events.next(),Some(Event::Info(v)) if v==id));
        assert!(matches!(events.next(),Some(Event::Sample(v)) if v==report));
        assert!(matches!(events.next(), Some(Event::Disconnect)));
        for bad in [
            "0 info 96",
            "0 info 95 9999",
            "NaN disconnect",
            "1 00",
            "10 abcd",
            "3 disconnect 42",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
