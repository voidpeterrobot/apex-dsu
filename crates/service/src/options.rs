use apex::{AxisMap, Calibration, Identity};
use std::{path::PathBuf, time::Duration};

pub const HELP: &str = "apex-dsud  |  Apex 4, 5 and 6 Pro motion over Cemuhook UDP

Usage: apex-dsud [--live | --list | --simulate [MODE] | --replay FILE] [options]

Sources
  --live             Use Windows HID (default, waits for a controller)
  --list             List Windows HID candidates and query identity, then exit
  --simulate [MODE]  demo (default), stationary, pitch, yaw, roll or reconnect
  --replay FILE      Play a timed raw capture
  --loop             Repeat replay until stopped

Options
  --port PORT        IPv4 loopback only (default 26760, 0 chooses a free port)
  --seconds N        Stop after N seconds
  --full-pad         Also send standard buttons, sticks and triggers
  --verbose          Log validated DSU requests for troubleshooting
  --device N         Select the zero-based candidate from --list
  --passive          Query identity and status without changing routing
  --capture FILE     Save raw operator reports from live HID to a new file
  --gyro-scale N     Counts per degree/second, one value or three in raw X,Y,Z order
  --accel-scale N    Raw counts per g (default depends on model)
  --gyro-map MAP     Override raw axes in DSU pitch,yaw,roll order, e.g. x,-z,y
  --accel-map MAP    Override raw axes in DSU X,Y,Z order
  --gyro-bias A,B,C  Subtract stationary DSU pitch,yaw,roll in degrees/second
  --help             Print this help

Apex 4 needs gyro enabled in the active Flydigi Space Station profile.
Simulation generates physical units directly. Calibration applies to HID and replay.
Stop with Ctrl+C. Closing the separate monitor has no effect on the server.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pattern {
    Demo,
    Stationary,
    Pitch,
    Yaw,
    Roll,
    Reconnect,
}

#[derive(Debug, PartialEq)]
pub enum Source {
    Live,
    List,
    Simulate(Pattern),
    Replay(PathBuf),
}

#[derive(Debug)]
pub struct Options {
    pub source: Source,
    pub port: u16,
    pub duration: Option<Duration>,
    pub full_pad: bool,
    pub verbose: bool,
    pub device: Option<usize>,
    pub passive: bool,
    pub capture: Option<PathBuf>,
    pub repeat: bool,
    gyro_map: Option<AxisMap>,
    accel_map: Option<AxisMap>,
    gyro_scale: Option<[f32; 3]>,
    accel_scale: Option<f32>,
    gyro_bias: Option<[f32; 3]>,
}

fn scale(text: &str) -> Result<f32, String> {
    text.parse()
        .ok()
        .filter(|v| (0.01..=1_000_000.).contains(v))
        .ok_or_else(|| format!("expected positive scale (0.01..1000000), got {text}"))
}

fn gyro_scale(text: &str) -> Result<[f32; 3], String> {
    let mut fields = text.split(',');
    let x = scale(fields.next().unwrap())?;
    match (fields.next(), fields.next(), fields.next()) {
        (None, None, None) => Ok([x; 3]),
        (Some(y), Some(z), None) => Ok([x, scale(y)?, scale(z)?]),
        _ => Err("expected one gyro scale or three comma-separated scales".into()),
    }
}

fn bias(text: &str) -> Result<[f32; 3], String> {
    let mut fields = text.split(',');
    let mut result = [0.; 3];
    for dst in &mut result {
        *dst = fields
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|v| (-2000.0..=2000.0).contains(v))
            .ok_or("expected three finite bias values in -2000..2000")?;
    }
    if fields.next().is_some() {
        return Err("expected three bias values".into());
    }
    Ok(result)
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut src = None;
        let mut options = Self {
            source: Source::Live,
            port: dsu::DEFAULT_PORT,
            duration: None,
            full_pad: false,
            verbose: false,
            device: None,
            passive: false,
            capture: None,
            repeat: false,
            gyro_map: None,
            accel_map: None,
            gyro_scale: None,
            accel_scale: None,
            gyro_bias: None,
        };
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("missing value after {arg}"))
            };
            match arg.as_str() {
                "--live" | "--list" | "--replay" | "--simulate" => {
                    if src.is_some() {
                        return Err("choose exactly one source".into());
                    }
                    src = Some(match arg.as_str() {
                        "--live" => Source::Live,
                        "--list" => Source::List,
                        "--replay" => Source::Replay(value()?.into()),
                        _ => Source::Simulate(
                            match args.next_if(|s| !s.starts_with('-')).as_deref() {
                                None | Some("demo") => Pattern::Demo,
                                Some("stationary") => Pattern::Stationary,
                                Some("pitch") => Pattern::Pitch,
                                Some("yaw") => Pattern::Yaw,
                                Some("roll") => Pattern::Roll,
                                Some("reconnect") => Pattern::Reconnect,
                                Some(other) => return Err(format!("unknown simulation {other}")),
                            },
                        ),
                    });
                }
                "--device" => {
                    options.device = Some(value()?.parse().map_err(|_| "invalid device index")?)
                }
                "--full-pad" => options.full_pad = true,
                "--verbose" => options.verbose = true,
                "--passive" => options.passive = true,
                "--capture" => options.capture = Some(value()?.into()),
                "--loop" => options.repeat = true,
                "--seconds" => {
                    let secs = value()?
                        .parse::<u32>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("expected positive integer seconds")?;
                    options.duration = Some(Duration::from_secs(secs.into()));
                }
                "--port" => options.port = value()?.parse().map_err(|_| "invalid port")?,
                "--gyro-scale" => options.gyro_scale = Some(gyro_scale(&value()?)?),
                "--accel-scale" => options.accel_scale = Some(scale(&value()?)?),
                "--gyro-map" => options.gyro_map = Some(value()?.parse()?),
                "--accel-map" => options.accel_map = Some(value()?.parse()?),
                "--gyro-bias" => options.gyro_bias = Some(bias(&value()?)?),
                _ => return Err(format!("unrecognized option {arg}")),
            }
        }
        options.source = src.unwrap_or(Source::Live);
        if options.repeat && !matches!(options.source, Source::Replay(_)) {
            return Err("--loop requires --replay".into());
        }
        if (options.device.is_some() || options.passive || options.capture.is_some())
            && options.source != Source::Live
        {
            return Err("--device, --passive and --capture require live HID".into());
        }
        Ok(options)
    }

    pub fn calibration(&self, id: Identity) -> Calibration {
        let mut c = Calibration::for_device(id);
        c.gyro_map = self.gyro_map.unwrap_or(c.gyro_map);
        c.accel_map = self.accel_map.unwrap_or(c.accel_map);
        c.counts_per_dps = self.gyro_scale.unwrap_or(c.counts_per_dps);
        c.counts_per_g = self.accel_scale.unwrap_or(c.counts_per_g);
        c.bias = self.gyro_bias.unwrap_or(c.bias);
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gyro_scales_follow_raw_channels_before_remapping() {
        let id = Identity {
            family: apex::Family::Apex4,
            model: 0x54,
            firmware: 0,
            features: 0,
            connection: 1,
        };
        let sample = apex::Input {
            gyro: [4, 9, 20],
            ..Default::default()
        };
        for (scale, expected) in [("2,3,5", [4., -2., 3.]), ("2", [10., -2., 4.5])] {
            let opts = Options::parse(
                ["--gyro-scale", scale, "--gyro-map", "z,-x,y"]
                    .into_iter()
                    .map(str::to_owned),
            )
            .unwrap();
            assert_eq!(opts.calibration(id).convert(&sample).1, expected);
        }
    }

    #[test]
    fn rejects_ambiguous_or_invalid_arguments() {
        for args in [
            "--simulate --live",
            "--capture a --list",
            "--replay a --passive",
            "--loop",
            "--gyro-map x,x,y",
            "--gyro-scale 0",
            "--gyro-scale NaN",
            "--gyro-scale 1,2",
            "--gyro-scale 1,2,-1",
            "--gyro-scale 1,2,3,4",
            "--gyro-bias 0,inf,1",
            "--port 65536",
            "--seconds 0",
            "--simulate invalid",
            "--device",
        ] {
            assert!(
                Options::parse(args.split_whitespace().map(str::to_owned)).is_err(),
                "{args}"
            );
        }
    }
}
