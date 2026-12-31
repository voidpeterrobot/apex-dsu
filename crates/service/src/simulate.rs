use crate::{options::Pattern, server::Server};
use std::{
    f32::consts::FRAC_PI_2,
    time::{Duration, Instant},
};

fn sample(mode: Pattern, t: Duration) -> Option<([f32; 3], [f32; 3])> {
    if mode == Pattern::Reconnect && t.as_secs() % 4 == 3 {
        return None;
    }
    let axis = match mode {
        Pattern::Stationary => return Some(([0., -1., 0.], [0.; 3])),
        Pattern::Pitch => 0,
        Pattern::Yaw => 1,
        Pattern::Roll => 2,
        Pattern::Demo | Pattern::Reconnect => (t.as_secs() / 4 % 3) as usize,
    };
    // +90, neutral, -90, neutral in four seconds. The derivative is
    // zero at axis transitions. Rotate gravity along with the controller.
    let phase = (t.as_secs_f64() % 4.) as f32 * FRAC_PI_2;
    let (s, c) = phase.sin_cos();
    let (sin, cos) = (FRAC_PI_2 * s.powi(3)).sin_cos();
    let mut rate = [0.; 3];
    rate[axis] = 90. * 3. * s * s * c * FRAC_PI_2;
    let accel = match axis {
        0 => [0., -cos, sin],
        2 => [sin, -cos, 0.],
        _ => [0., -1., 0.],
    };
    Some((accel, rate))
}

fn example_controls(t: Duration) -> dsu::Controls {
    let (s, c) = ((t.as_secs_f64() % 4.) as f32 * FRAC_PI_2).sin_cos();
    let axis = |x: f32| (127.5 * (x + 1.)).round() as u8;
    let rt = axis(s);
    dsu::Controls {
        buttons: (u16::from(rt > 30) << 9) | (u16::from(c > 0.95) << 13),
        sticks: [axis(c), axis(s), 128, 128],
        rt,
        ..Default::default()
    }
}

pub fn run(server: &mut Server, mode: Pattern, full_pad: bool) {
    let start = Instant::now();
    const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 170);
    let mut next = start;
    while server.wait_until(next) {
        let now = Instant::now();
        let elapsed = now.duration_since(start);
        if let Some((acc, gyro)) = sample(mode, elapsed) {
            let controls = if full_pad && mode != Pattern::Stationary {
                example_controls(elapsed)
            } else {
                dsu::Controls::default()
            };
            server.publish(now, acc, gyro, controls);
        } else {
            server.disconnect();
        }
        next += PERIOD;
        if next <= now {
            next = now + PERIOD;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotations_preserve_gravity_and_integrate_to_right_angle() {
        for (i, mode) in [Pattern::Pitch, Pattern::Yaw, Pattern::Roll]
            .into_iter()
            .enumerate()
        {
            let mut angle = 0.;
            for ms in 0..1000 {
                let (g, omega) = sample(mode, Duration::from_millis(ms)).unwrap();
                assert!((g.iter().map(|x| x * x).sum::<f32>() - 1.).abs() < 1e-5);
                angle += omega[i] * 0.001;
            }
            assert!((angle - 90.).abs() < 0.01);
        }
        assert!(sample(Pattern::Reconnect, Duration::from_secs(3)).is_none());
    }
}
