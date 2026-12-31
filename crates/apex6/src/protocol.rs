//! Flydigi GPA6 vendor packets. Payload offsets exclude the optional HID ID.
//! This module supports just identity, routing and controller input.
use std::io;

pub const VENDOR: u16 = 0x37d7;
pub const PRODUCT: u16 = 0x2502;
pub const USAGE_PAGE: u16 = 0xffa0;
pub const REPORT_LEN: usize = 33;
pub type Report = [u8; REPORT_LEN];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Info,
    Status,
    Route(bool),
}

impl Command {
    pub fn encode(self) -> Report {
        let mut report = [0; REPORT_LEN];
        let frame = &mut report[1..];
        frame[..2].copy_from_slice(&[0x5a, 0xa5]);
        frame[2] = match self {
            Self::Info => 0x01,
            Self::Status => 0x10,
            Self::Route(_) => 0x11,
        };
        frame[3] = 2;
        if let Self::Route(raw) = self {
            frame[3] += 27;
            // Keep the ordinary gamepad, keyboard, mouse and ownership settings.
            frame[4..9].copy_from_slice(&[0xff, raw.into(), 0xff, 0xff, 0xff]);
        }
        frame[31] = checksum(frame);
        report
    }
}

fn checksum(frame: &[u8]) -> u8 {
    frame[2..31].iter().copied().fold(0, u8::wrapping_add)
}

/// Accept Windows report ID 0, stripped reports and descriptor padding.
pub fn frame(report: &[u8]) -> Option<&[u8; 32]> {
    let data = report.strip_prefix(&[0]).unwrap_or(report);
    let data: &[u8; 32] = data.get(..32)?.try_into().ok()?;
    (data.starts_with(&[0x5a, 0xa5]) && checksum(data) == data[31]).then_some(data)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub model: u8,
    pub firmware: u16,
    pub features: u8,
    pub connection: u8,
}

impl Identity {
    pub fn decode(report: &[u8]) -> Option<Self> {
        let f = frame(report)?;
        (f[2] == 1 && f[3] != 0).then(|| Self {
            model: f[5],
            firmware: u16::from_be_bytes([f[15], f[16]]),
            features: f[29],
            connection: f[6],
        })
    }

    pub fn check(self) -> io::Result<()> {
        if !matches!(self.model, 0x96 | 0x98 | 0x99) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported device type {:#04x}", self.model),
            ));
        }
        if self.features & 1 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "controller does not advertise an IMU",
            ));
        }
        Ok(())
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
    pub fn decode(report: &[u8]) -> Option<Self> {
        let f = frame(report)?;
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

    pub fn has_motion_data(&self) -> bool {
        self.accel != [0; 3] || self.gyro != [0; 3]
    }
}
