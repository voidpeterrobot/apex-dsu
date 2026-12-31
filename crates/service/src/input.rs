use crate::server::Server;
use apex6::{Calibration, Input};
use dsu::Controls;
use std::time::Instant;

fn controls(sample: &Input) -> Controls {
    // Vendor V2 sticks are signed, Y positive upward. Standard button
    // positions are shared with the Flydigi V2 layout in SDL.
    let [lt, rt] = sample.triggers;
    let p = sample.primary;
    let s = sample.secondary;
    let lo = (p & 0x0f) << 4 | (s & 0x02) << 2 | (s & 0xc0) >> 5 | (p & 0x40) >> 6;
    let hi = (s & 1) << 7
        | (p & 0x30) << 1
        | (p & 0x80) >> 3
        | (s & 0x0c)
        | (u8::from(rt > 30) << 1)
        | u8::from(lt > 30);
    Controls {
        buttons: u16::from_le_bytes([lo, hi]),
        home: sample.system & 8 != 0,
        sticks: sample.sticks.map(|v| ((v as i32 + 32768) >> 8) as u8),
        lt,
        rt,
    }
}

/// Don't turn disabled IMU frames into a plausible connected motion source.
pub fn publish(
    server: &mut Server,
    at: Instant,
    input: &Input,
    calibration: &Calibration,
    full: bool,
) -> bool {
    if !input.has_motion_data() {
        return false;
    }
    let (acc, gyro) = calibration.convert(input);
    let pad = if full {
        controls(input)
    } else {
        Controls::default()
    };
    server.publish(at, acc, gyro, pad);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_buttons_individually() {
        for (i, bit) in [4, 5, 6, 7, 13, 14, 0, 12, 15, 3, 10, 11, -1, -1, 1, 2]
            .into_iter()
            .enumerate()
        {
            let [primary, secondary] = (1u16 << i).to_le_bytes();
            let input = Input {
                primary,
                secondary,
                ..Input::default()
            };
            assert_eq!(controls(&input).buttons, if bit < 0 { 0 } else { 1 << bit });
        }
        let input = Input {
            triggers: [31, 30],
            sticks: [i16::MIN, 0, 1, i16::MAX],
            system: 8,
            ..Input::default()
        };
        assert_eq!(
            controls(&input),
            Controls {
                buttons: 256,
                lt: 31,
                rt: 30,
                sticks: [0, 128, 128, 255],
                home: true
            }
        );
    }
}
