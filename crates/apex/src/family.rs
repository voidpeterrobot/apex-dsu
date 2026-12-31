use std::{fmt, io, ops::Deref};

pub const USAGE_PAGE: u16 = 0xffa0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Apex4,
    Apex5,
    Apex6Pro,
}

impl fmt::Display for Family {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Apex4 => "Apex 4",
            Self::Apex5 => "Apex 5",
            Self::Apex6Pro => "Apex 6 Pro",
        })
    }
}

impl Family {
    /// Select an identity query only. The V2 USB range includes other Flydigi
    /// products, so routing always requires a separate device type check.
    pub fn candidate(vid: u16, pid: u16, usage: u16, interface: Option<u8>) -> Option<Self> {
        if usage != USAGE_PAGE {
            return None;
        }
        match (vid, pid) {
            (0x04b4, 0x2412) if interface.is_none_or(|n| n == 2) => Some(Self::Apex4),
            (0x37d7, 0x2502) => Some(Self::Apex6Pro),
            (0x37d7, 0x2000..=0x2fff) => Some(Self::Apex5),
            _ => None,
        }
    }

    pub fn from_model(model: u8) -> io::Result<Self> {
        match model {
            0x54 | 0x56 | 0x57 | 0x5c | 0x5d | 0x66..=0x68 => Ok(Self::Apex4),
            0x80 | 0x81 | 0x85..=0x88 => Ok(Self::Apex5),
            0x96 | 0x98 | 0x99 => Ok(Self::Apex6Pro),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("unsupported device type {model:#04x}"),
            )),
        }
    }

    pub fn supports_lengths(self, input: usize, output: usize) -> bool {
        let (min_input, min_output) = match self {
            Self::Apex4 => (32, 12),
            Self::Apex5 => (30, 32),
            Self::Apex6Pro => (32, 33),
        };
        input >= min_input && output >= min_output
    }
}

/// A stack-allocated packet retaining the actual number of received bytes.
/// Discard only descriptor padding. Never synthesize a missing checksum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    bytes: [u8; 33],
    len: usize,
}

impl Report {
    pub fn received(family: Family, input: &[u8]) -> Self {
        let mut bytes = [0; 33];
        let offset = usize::from(family == Family::Apex6Pro && input.starts_with(&[0x5a, 0xa5]));
        let capacity = if family == Family::Apex6Pro { 33 } else { 32 };
        let len = (input.len() + offset).min(capacity);
        bytes[offset..len].copy_from_slice(&input[..len - offset]);
        Self { bytes, len }
    }

    pub(crate) fn command(input: &[u8]) -> Self {
        let mut bytes = [0; 33];
        bytes[..input.len()].copy_from_slice(input);
        Self {
            bytes,
            len: input.len(),
        }
    }
}

impl Deref for Report {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        &self.bytes[..self.len]
    }
}
