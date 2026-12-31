//! Offsets include the 16-byte DSU header and four-byte message type.
//! See https://v1993.github.io/cemuhook-protocol/ and Cemu's DSUMessages.h.

pub const VERSION: u16 = 1001;
pub const DEFAULT_PORT: u16 = 26760;
const VERSION_QUERY: u32 = 0x100000;
const PORTS: u32 = 0x100001;
const PAD_DATA: u32 = 0x100002;
pub type Mac = [u8; 6];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request<'a> {
    Version,
    Ports(&'a [u8]),
    Register(Filter),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    pub slot: Option<u8>,
    pub mac: Option<Mac>,
}

impl Filter {
    pub const ALL: Self = Self {
        slot: None,
        mac: None,
    };

    pub fn matches(self, slot: u8, mac: Mac) -> bool {
        self == Self::ALL || self.slot == Some(slot) || self.mac == Some(mac)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub timestamp_us: u64,
    pub accel_g: [f32; 3],
    /// Pitch, yaw and roll, in degrees per second.
    pub gyro_dps: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    /// Two DSU button bytes, least significant byte first.
    pub buttons: u16,
    pub home: bool,
    /// LX, LY, RX, RY. Positive Y is up.
    pub sticks: [u8; 4],
    pub lt: u8,
    pub rt: u8,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            buttons: 0,
            home: false,
            sticks: [128; 4],
            lt: 0,
            rt: 0,
        }
    }
}

impl Controls {
    fn write(self, out: &mut [u8]) {
        out[36..38].copy_from_slice(&self.buttons.to_le_bytes());
        out[38] = self.home.into();
        out[40..44].copy_from_slice(&self.sticks);
        // Analog pressures for D-pad L/D/R/U, Y/B/A/X and R1/L1.
        for (i, bit) in [7, 6, 5, 4, 15, 14, 13, 12, 11, 10].into_iter().enumerate() {
            out[44 + i] = if self.buttons & (1 << bit) != 0 {
                255
            } else {
                0
            };
        }
        out[54] = self.rt;
        out[55] = self.lt;
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = crc32fast::Hasher::new();
    crc.update(&bytes[..8]);
    crc.update(&[0; 4]);
    crc.update(&bytes[12..]);
    crc.finalize()
}

fn packet<const N: usize>(magic: &[u8; 4], id: u32, kind: u32) -> [u8; N] {
    let mut out = [0; N];
    out[..4].copy_from_slice(magic);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    out[6..8].copy_from_slice(&((N - 16) as u16).to_le_bytes());
    out[12..16].copy_from_slice(&id.to_le_bytes());
    out[16..20].copy_from_slice(&kind.to_le_bytes());
    out
}

fn seal<const N: usize>(mut out: [u8; N]) -> [u8; N] {
    let crc = checksum(&out);
    out[8..12].copy_from_slice(&crc.to_le_bytes());
    out
}

fn validate<'a>(input: &'a [u8], magic: &[u8; 4], max: usize) -> Option<&'a [u8]> {
    if input.len() < 20 || &input[..4] != magic || input[4..6] != VERSION.to_le_bytes() {
        return None;
    }
    let size = 16 + usize::from(u16::from_le_bytes([input[6], input[7]]));
    if !(20..=max).contains(&size) {
        return None;
    }
    let bytes = input.get(..size)?;
    (word(bytes, 8) == checksum(bytes)).then_some(bytes)
}

/// Return the client ID and a request borrowing only the declared packet.
pub fn request(input: &[u8]) -> Option<(u32, Request<'_>)> {
    let b = validate(input, b"DSUC", 28)?;
    let message = match (word(b, 16), b.len()) {
        (VERSION_QUERY, 20) => Request::Version,
        (PORTS, 25..=28) => {
            let count = word(b, 20) as usize;
            // Cemu sends a fixed four-entry array, including unused bytes.
            if !(1..=4).contains(&count) || (b.len() != 28 && b.len() != 24 + count) {
                return None;
            }
            let slots = &b[24..24 + count];
            if slots.iter().any(|&i| i > 3) {
                return None;
            }
            Request::Ports(slots)
        }
        (PAD_DATA, 28) if b[20] <= 3 => {
            let slot = (b[20] & 1 != 0).then_some(b[21]);
            if slot.is_some_and(|i| i > 3) {
                return None;
            }
            Request::Register(Filter {
                slot,
                mac: (b[20] & 2 != 0).then(|| b[22..28].try_into().unwrap()),
            })
        }
        _ => return None,
    };
    Some((word(b, 12), message))
}

pub fn version_reply(server: u32) -> [u8; 24] {
    // Both Cemu and Dolphin count two trailing zero bytes in the CRC.
    let mut out = packet(b"DSUS", server, VERSION_QUERY);
    out[20..22].copy_from_slice(&VERSION.to_le_bytes());
    seal(out)
}

fn metadata(out: &mut [u8], mac: Mac) {
    out[21..24].copy_from_slice(&[2, 2, 1]); // connected, full IMU, USB interface
    out[24..30].copy_from_slice(&mac);
    // Battery unknown. The receiver's charge encoding is device-specific.
}

pub fn port_reply(server: u32, slot: u8, connected: Option<Mac>) -> [u8; 32] {
    let mut out = packet(b"DSUS", server, PORTS);
    out[20] = slot;
    if let Some(mac) = connected {
        metadata(&mut out, mac);
    }
    seal(out)
}

/// The single supported pad always occupies slot zero.
pub fn data_reply(
    server: u32,
    mac: Mac,
    counter: u32,
    controls: Controls,
    motion: Motion,
) -> [u8; 100] {
    let mut out = packet(b"DSUS", server, PAD_DATA);
    metadata(&mut out, mac);
    out[31] = 1;
    out[32..36].copy_from_slice(&counter.to_le_bytes());
    controls.write(&mut out);
    out[68..76].copy_from_slice(&motion.timestamp_us.to_le_bytes());
    for (dst, value) in out[76..]
        .chunks_exact_mut(4)
        .zip(motion.accel_g.into_iter().chain(motion.gyro_dps))
    {
        dst.copy_from_slice(&value.to_le_bytes());
    }
    seal(out)
}

// Minimal client side for the independent, on-demand monitor.
pub fn query_port(client: u32) -> [u8; 28] {
    let mut out = packet(b"DSUC", client, PORTS);
    out[20] = 1;
    seal(out)
}

pub fn subscribe(client: u32) -> [u8; 28] {
    let mut out = packet(b"DSUC", client, PAD_DATA);
    out[20] = 1;
    seal(out)
}

#[derive(Debug, PartialEq)]
pub enum Response {
    Port(Option<Mac>),
    Sample { counter: u32, motion: Motion },
}

pub fn response(input: &[u8]) -> Option<(u32, Response)> {
    let b = validate(input, b"DSUS", 100)?;
    let message = match (word(b, 16), b.len()) {
        (PORTS, 32) if b[20] == 0 => {
            Response::Port((b[21] == 2).then(|| b[24..30].try_into().unwrap()))
        }
        (PAD_DATA, 100) if b[20] == 0 && b[21] == 2 && b[31] == 1 => {
            let axes = |at: usize| std::array::from_fn(|i| f32::from_bits(word(b, at + i * 4)));
            Response::Sample {
                counter: word(b, 32),
                motion: Motion {
                    timestamp_us: u64::from_le_bytes(b[68..76].try_into().unwrap()),
                    accel_g: axes(76),
                    gyro_dps: axes(88),
                },
            }
        }
        _ => return None,
    };
    Some((word(b, 12), message))
}
