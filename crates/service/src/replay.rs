//! Line-oriented captures contain only elapsed microseconds, model/firmware
//! and validated operator frames. No HID path, serial or profile information.
use crate::{input, options::Options, server::Server};
use apex::{Family, Identity, Input};
use std::{
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug)]
enum Event {
    Info(Identity),
    Sample(Input),
    Disconnect,
}

fn number(text: Option<&str>) -> Result<u16, &'static str> {
    u16::from_str_radix(text.ok_or("missing model or firmware")?, 16)
        .map_err(|_| "invalid hexadecimal model or firmware")
}

fn parse(line: &str, family: Option<Family>) -> Result<Option<(Duration, Event)>, &'static str> {
    let mut fields = line.split('#').next().unwrap().split_whitespace();
    let Some(time) = fields.next() else {
        return Ok(None);
    };
    let t = Duration::from_micros(time.parse().map_err(|_| "invalid timestamp")?);
    let event = match fields.next().ok_or("missing event")? {
        "info" => {
            let model = number(fields.next())?
                .try_into()
                .map_err(|_| "invalid model")?;
            let family = Family::from_model(model).map_err(|_| "unsupported model")?;
            let id = Identity {
                family,
                model,
                firmware: number(fields.next())?,
                features: u8::from(family == Family::Apex6Pro),
                connection: 0,
            };
            Event::Info(id)
        }
        "disconnect" => Event::Disconnect,
        hex => {
            let family = family.ok_or("expected info before report")?;
            let valid_length = match family {
                Family::Apex4 => hex.len() == 64,
                Family::Apex5 => matches!(hex.len(), 60 | 62 | 64),
                Family::Apex6Pro => hex.len() == 64 || (hex.len() == 66 && hex.starts_with("00")),
            };
            if !hex.is_ascii() || !valid_length {
                return Err("wrong report size for this controller");
            }
            let mut report = [0; 33];
            let report = &mut report[..hex.len() / 2];
            for (i, dst) in report.iter_mut().enumerate() {
                *dst = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "invalid hex")?;
            }
            Event::Sample(Input::decode(family, report).ok_or("invalid input report or checksum")?)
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
        let mut family = None;
        let mut received = false;
        for (i, raw) in file.lines().enumerate() {
            let invalid = |msg: &str| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}:{}: {msg}", path.display(), i + 1),
                )
            };
            let Some((elapsed, event)) = parse(&raw?, family).map_err(invalid)? else {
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
                            "Replay {} type {:#04x}, firmware {:#06x}, gyro {}, accel {}",
                            id.family, id.model, id.firmware, c.gyro_map, c.accel_map
                        );
                        last_id = Some(id);
                    }
                    calibration = Some(c);
                    family = Some(id.family);
                }
                Event::Disconnect => {
                    server.disconnect();
                    calibration = None;
                    family = None;
                }
                Event::Sample(sample) => {
                    let c = calibration
                        .as_ref()
                        .ok_or_else(|| invalid("expected info before report"))?;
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
    use apex::Report;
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
            for byte in report.iter() {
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
    fn replay_uses_the_segment_model_and_exact_report_length() {
        for (model, header, length) in [(0x54, "04fe", 32), (0x80, "045aa5ef", 30)] {
            let Some((_, Event::Info(id))) =
                parse(&format!("0 info {model:x} 0000"), None).unwrap()
            else {
                panic!("expected model")
            };
            let line = format!("1 {header}{}", "00".repeat(length - header.len() / 2));
            assert!(matches!(
                parse(&line, Some(id.family)),
                Ok(Some((_, Event::Sample(_))))
            ));
            assert!(parse(&line[..line.len() - 2], Some(id.family)).is_err());
            assert!(parse(&line, None).is_err());
            assert!(parse(&line, Some(Family::Apex6Pro)).is_err());
        }
    }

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
            family: Family::Apex6Pro,
            model: 0x99,
            firmware: 0x9068,
            features: 1,
            connection: 0,
        };
        let mut report = [0; 33];
        report[..4].copy_from_slice(&[0, 0x5a, 0xa5, 0xef]);
        report[32] = 0xef;
        let report = apex::Report::received(id.family, &report);
        let mut capture = capture::Capture::new(&path).unwrap();
        assert!(capture::Capture::new(&path).is_err());
        capture.begin(id).unwrap();
        capture.report(Instant::now(), &report).unwrap();
        capture.end().unwrap();
        drop(capture);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let mut events = text
            .lines()
            .map(|s| parse(s, Some(id.family)).unwrap().unwrap().1);
        assert!(matches!(events.next(),Some(Event::Info(v)) if v==id));
        assert!(
            matches!(events.next(),Some(Event::Sample(v)) if Some(v)==Input::decode(id.family,&report))
        );
        assert!(matches!(events.next(), Some(Event::Disconnect)));
        for bad in [
            "0 info 96",
            "0 info 95 9999",
            "NaN disconnect",
            "1 00",
            "10 abcd",
            "3 disconnect 42",
        ] {
            assert!(parse(bad, Some(id.family)).is_err(), "{bad}");
        }
    }
}
