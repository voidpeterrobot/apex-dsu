use crate::{Identity, Input};
use std::{fmt, str::FromStr};

/// Signed one-based sensor channels, in output order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisMap([i8; 3]);

impl AxisMap {
    fn apply(self, raw: [i16; 3]) -> [f32; 3] {
        self.0.map(|n| {
            // Convert first so that negating -32768 is well-defined.
            f32::from(raw[n.unsigned_abs() as usize - 1]) * f32::from(n.signum())
        })
    }

    pub fn gyro(identity: Identity) -> Self {
        // Reference maps into Sony axes first. To send DSU we additionally
        // invert yaw and roll (right turn and right grip down are positive).
        match (identity.firmware, identity.model) {
            (1..=0x9075, 0x99) => Self([1, 3, 2]),
            (1..=0x9075, _) => Self([2, 1, 3]),
            _ => Self([1, -3, 2]),
        }
    }

    pub const ACCEL: Self = Self([-1, -3, 2]);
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
    pub counts_per_dps: f32,
    pub counts_per_g: f32,
    /// Stationary angular velocity in output coordinates (degrees/second).
    pub bias: [f32; 3],
}

impl Calibration {
    pub fn for_device(identity: Identity) -> Self {
        Self {
            gyro_map: AxisMap::gyro(identity),
            accel_map: AxisMap::ACCEL,
            // ApexSenseBridge's full-turn test measured 16.4–16.7 counts/dps.
            counts_per_dps: 16.4,
            counts_per_g: 4757.,
            bias: [0.; 3],
        }
    }

    pub fn convert(&self, input: &Input) -> ([f32; 3], [f32; 3]) {
        let acc = self
            .accel_map
            .apply(input.accel)
            .map(|v| v / self.counts_per_g);
        let gyro = self.gyro_map.apply(input.gyro);
        let dps = std::array::from_fn(|i| gyro[i] / self.counts_per_dps - self.bias[i]);
        (acc, dps)
    }
}
