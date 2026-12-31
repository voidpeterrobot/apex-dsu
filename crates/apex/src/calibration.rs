use crate::{Family, Identity, Input};
use std::{fmt, str::FromStr};

/// Signed one-based sensor channels, in output order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisMap([i8; 3]);

impl AxisMap {
    fn apply(self, raw: [i16; 3], scale: [f32; 3]) -> [f32; 3] {
        self.0.map(|n| {
            // Convert first so that negating -32768 is well-defined.
            let index = n.unsigned_abs() as usize - 1;
            f32::from(raw[index]) * f32::from(n.signum()) / scale[index]
        })
    }

    pub fn gyro(identity: Identity) -> Self {
        // Reference maps into Sony axes first. To send DSU we additionally
        // invert yaw and roll (right turn and right grip down are positive).
        match (identity.family, identity.firmware, identity.model) {
            (Family::Apex4, ..) => Self([1, -2, 3]),
            (Family::Apex6Pro, 1..=0x9075, 0x99) => Self([1, 3, 2]),
            (Family::Apex6Pro, 1..=0x9075, _) => Self([2, 1, 3]),
            _ => Self([1, -3, 2]),
        }
    }
}

impl FromStr for AxisMap {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut seen = [false; 3];
        let mut map = [0; 3];
        let mut fields = s.split(',');
        for dst in &mut map {
            let name = fields.next().ok_or("expected three axes")?;
            let (sign, axis) = name.strip_prefix('-').map_or((1, name), |a| (-1, a));
            let index = match axis {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => return Err("expected x, y or z with optional minus sign"),
            };
            if seen[index] {
                return Err("each axis must appear exactly once");
            }
            seen[index] = true;
            *dst = sign * (index as i8 + 1);
        }
        if fields.next().is_some() {
            return Err("expected three axes");
        }
        Ok(Self(map))
    }
}

impl fmt::Display for AxisMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, n) in self.0.iter().enumerate() {
            if i != 0 {
                write!(f, ",")?;
            }
            if *n < 0 {
                write!(f, "-")?;
            }
            write!(f, "{}", ["x", "y", "z"][n.unsigned_abs() as usize - 1])?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Calibration {
    pub gyro_map: AxisMap,
    pub accel_map: AxisMap,
    /// Per raw channel, before the axis permutation.
    pub counts_per_dps: [f32; 3],
    pub counts_per_g: f32,
    /// Stationary angular velocity in output coordinates (degrees/second).
    pub bias: [f32; 3],
}

impl Calibration {
    pub fn for_device(identity: Identity) -> Self {
        let (counts_per_dps, counts_per_g) = match identity.family {
            // Empirical V1 gains from ApexSenseBridge's tilt measurements.
            Family::Apex4 => ([1. / 0.45, 1. / 0.25, 1. / 0.12], 800.),
            // SDL's V2 driver uses a signed 16-bit range of +/- 2000 deg/s.
            Family::Apex5 => ([32768. / 2000.; 3], 4096.),
            // ApexSenseBridge's full-turn test measured 16.4–16.7 counts/dps.
            Family::Apex6Pro => ([16.4; 3], 4757.),
        };
        Self {
            gyro_map: AxisMap::gyro(identity),
            accel_map: if identity.family == Family::Apex4 {
                AxisMap([1, -3, -2])
            } else {
                AxisMap([-1, -3, 2])
            },
            counts_per_dps,
            counts_per_g,
            bias: [0.; 3],
        }
    }

    pub fn convert(&self, input: &Input) -> ([f32; 3], [f32; 3]) {
        let acc = self.accel_map.apply(input.accel, [self.counts_per_g; 3]);
        let gyro = self.gyro_map.apply(input.gyro, self.counts_per_dps);
        let dps = std::array::from_fn(|i| gyro[i] - self.bias[i]);
        (acc, dps)
    }
}
