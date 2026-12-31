//! Flydigi V1, V2 and V3 vendor packets. Only identity, routing and input
//! commands are supported. V3 frame offsets exclude the optional HID ID.
use crate::{Family, Report};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Info(Family),
    Status5,
    Route5 { controller: bool, raw: bool },
    Status6,
    Route6(bool),
}

impl Command {
    pub fn encode(self) -> Report {
        if self == Self::Info(Family::Apex4) {
            let mut query = [0; 12];
            query[..2].copy_from_slice(&[0x05, 0xec]);
            return Report::command(&query);
        }
        let v2 = matches!(
            self,
            Self::Info(Family::Apex5) | Self::Status5 | Self::Route5 { .. }
        );
        let mut report = [0; 33];
        report[..3].copy_from_slice(&[if v2 { 3 } else { 0 }, 0x5a, 0xa5]);
        report[3] = match self {
            Self::Info(_) => 0x01,
            Self::Status5 | Self::Status6 => 0x10,
            Self::Route5 { .. } | Self::Route6(_) => 0x11,
        };
        report[4] = 2;
        match self {
            Self::Route5 { controller, raw } => {
                report[4] = 7;
                report[5..10].copy_from_slice(&[controller.into(), raw.into(), 0xff, 0xff, 0xff]);
            }
            Self::Route6(raw) => {
                report[4] = 29;
                report[5..10].copy_from_slice(&[0xff, raw.into(), 0xff, 0xff, 0xff]);
            }
            _ => {}
        }
        // V2 puts its checksum immediately after the command payload. V3
        // always puts it at the end of the frame, even for an empty query.
        let end = if v2 { 3 + usize::from(report[4]) } else { 32 };
        report[end] = checksum(&report[3..end]);
        Report::command(&report[..if v2 { 32 } else { 33 }])
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().copied().fold(0, u8::wrapping_add)
}

/// Accept Windows report ID 0, stripped reports and descriptor padding.
pub fn frame(report: &[u8]) -> Option<&[u8; 32]> {
    let data = report.strip_prefix(&[0]).unwrap_or(report);
    let data: &[u8; 32] = data.get(..32)?.try_into().ok()?;
    (data.starts_with(&[0x5a, 0xa5]) && checksum(&data[2..31]) == data[31]).then_some(data)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub family: Family,
    pub model: u8,
    pub firmware: u16,
    pub features: u8,
    pub connection: u8,
}

impl Identity {
    pub fn decode(family: Family, report: &[u8]) -> Option<Self> {
        match family {
            Family::Apex4 => {
                // The echo byte overlaps accelerometer data in state frames.
                if report.len() != 32 || report[15] != 0xec || report.starts_with(&[4, 0xfe]) {
                    return None;
                }
                Some(Self {
                    family,
                    model: report[3],
                    firmware: u16::from_le_bytes([report[9], report[10]]),
                    features: 0,
                    connection: report[13],
                })
            }
            Family::Apex5 => (report.len() >= 14 && reply5(report, 1)).then(|| Self {
                family,
                model: report[6],
                connection: report[7],
                firmware: 0,
                features: 0,
            }),
            Family::Apex6Pro => {
                let f = frame(report)?;
                (f[2] == 1 && f[3] != 0).then(|| Self {
                    family,
                    model: f[5],
                    firmware: u16::from_be_bytes([f[15], f[16]]),
                    features: f[29],
                    connection: f[6],
                })
            }
        }
    }

    pub fn check(self) -> io::Result<()> {
        if Family::from_model(self.model)? != self.family {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "device type {:#04x} does not match {} protocol",
                    self.model, self.family
                ),
            ));
        }
        if self.family == Family::Apex6Pro && self.features & 1 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "controller does not advertise an IMU",
            ));
        }
        Ok(())
    }
}

pub(crate) fn reply5(report: &[u8], command: u8) -> bool {
    report.starts_with(&[4, 0x5a, 0xa5, command])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Routing5 {
    pub controller: bool,
    pub raw: bool,
    pub owner: u8,
}

impl Routing5 {
    pub fn decode(report: &[u8]) -> Option<Self> {
        if report.len() < 11 || !reply5(report, 0x10) || report[6] > 1 || report[7] > 1 {
            return None;
        }
        Some(Self {
            controller: report[6] != 0,
            raw: report[7] != 0,
            owner: report[10],
        })
    }
}

pub fn takeover_active(report: &[u8]) -> Option<bool> {
    let f = frame(report)?;
    (f[2] == 0x10 && f[3] != 0).then_some(f[5] != 0)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub gyro: [i16; 3],
    pub accel: [i16; 3],
    pub sticks: [i16; 4],
    pub primary: u8,
    pub secondary: u8,
    pub system: u8,
    pub triggers: [u8; 2],
}

impl Input {
    pub fn decode(family: Family, report: &[u8]) -> Option<Self> {
        let f: &[u8] = match family {
            Family::Apex4 => return Self::decode4(report),
            Family::Apex5 if report.len() >= 30 && reply5(report, 0xef) => &report[1..],
            Family::Apex5 => return None,
            Family::Apex6Pro => frame(report)?,
        };
        if f[2] != 0xef {
            return None;
        }
        let word = |i| i16::from_le_bytes([f[i], f[i + 1]]);
        Some(Self {
            gyro: std::array::from_fn(|i| word(17 + i * 2)),
            accel: std::array::from_fn(|i| word(23 + i * 2)),
            sticks: std::array::from_fn(|i| word(3 + i * 2)),
            primary: f[11],
            secondary: f[12],
            system: f[14],
            triggers: [f[15], f[16]],
        })
    }

    fn decode4(report: &[u8]) -> Option<Self> {
        if report.len() < 32 || !report.starts_with(&[0x04, 0xfe]) {
            return None;
        }
        let word = |i| i16::from_le_bytes([report[i], report[i + 1]]);
        // V1 sticks rest at 127 and increase downwards on Y. Convert to
        // the same signed, Y-up coordinates used by the later models.
        let stick = |value: u8, vertical| {
            let v = match value {
                127 | 128 => 128,
                _ if vertical => 255 - value,
                _ => value,
            };
            (i16::from(v) - 128) * 256
        };
        Some(Self {
            // Yaw straddles the left stick's Y byte.
            gyro: [
                word(26),
                i16::from_le_bytes([report[18], report[20]]),
                word(29),
            ],
            accel: [word(11), word(13), word(15)],
            sticks: [
                stick(report[17], false),
                stick(report[19], true),
                stick(report[21], false),
                stick(report[22], true),
            ],
            primary: report[9],
            secondary: report[10],
            system: report[8],
            triggers: [report[23], report[24]],
        })
    }

    pub fn has_motion_data(&self) -> bool {
        self.accel != [0; 3] || self.gyro != [0; 3]
    }
}
