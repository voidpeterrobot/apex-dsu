use apex::*;

fn device(model: u8, firmware: u16) -> Identity {
    Identity {
        family: Family::Apex6Pro,
        model,
        firmware,
        features: 1,
        connection: 1,
    }
}

#[test]
fn command_bytes() {
    for (command, prefix, sum) in [
        (
            Command::Info(Family::Apex6Pro),
            [0, 0x5a, 0xa5, 1, 2, 0, 0, 0, 0, 0],
            3,
        ),
        (
            Command::Status6,
            [0, 0x5a, 0xa5, 0x10, 2, 0, 0, 0, 0, 0],
            0x12,
        ),
        (
            Command::Route6(true),
            [0, 0x5a, 0xa5, 0x11, 29, 255, 1, 255, 255, 255],
            0x2b,
        ),
        (
            Command::Route6(false),
            [0, 0x5a, 0xa5, 0x11, 29, 255, 0, 255, 255, 255],
            0x2a,
        ),
    ] {
        let b = command.encode();
        assert_eq!(b[..10], prefix);
        assert_eq!(b[10..32], [0; 22]);
        assert_eq!(b[32], sum);
    }
}

fn seal(frame: &mut [u8; 32]) {
    frame[31] = frame[2..31].iter().map(|&x| u16::from(x)).sum::<u16>() as u8;
}

#[test]
fn info_is_big_endian_but_sensors_are_little_endian() {
    let mut f = [0u8; 32];
    f[..7].copy_from_slice(&[0x5a, 0xa5, 1, 1, 0, 0x98, 1]);
    f[15..17].copy_from_slice(&[0x90, 0x75]);
    f[29] = 1;
    seal(&mut f);
    assert_eq!(
        Identity::decode(Family::Apex6Pro, &f),
        Some(device(0x98, 0x9075))
    );
    assert!(Input::decode(Family::Apex6Pro, &f).is_none());

    f[2] = 0xef;
    for (i, v) in [
        -32000i16, 1000, 0, 4321, 0x0234, 0x0833, 0x0402, -32768, -123, 32767, 25, -20, 4757,
    ]
    .into_iter()
    .enumerate()
    {
        f[3 + 2 * i..5 + 2 * i].copy_from_slice(&v.to_le_bytes());
    }
    seal(&mut f);
    let input = Input::decode(Family::Apex6Pro, &f).unwrap();
    assert_eq!(input.gyro, [-32768, -123, 32767]);
    assert_eq!(input.accel, [25, -20, 4757]);
    assert_eq!(input.sticks, [-32000, 1000, 0, 4321]);
    assert_eq!(input.triggers, [2, 4]);
    assert_eq!([input.primary, input.secondary, input.system], [0x34, 2, 8]);
    assert!(input.has_motion_data());
    assert!(!Input::default().has_motion_data());
    let mut padded = vec![0];
    padded.extend_from_slice(&f);
    padded.extend([77; 8]);
    assert_eq!(Input::decode(Family::Apex6Pro, &padded), Some(input));
    for i in 0..33 {
        assert!(Input::decode(Family::Apex6Pro, &padded[..i]).is_none());
        padded[i] ^= 1;
        assert!(Input::decode(Family::Apex6Pro, &padded).is_none());
        padded[i] ^= 1;
    }
}

#[test]
fn maps_old_and_new_firmware_into_dsu_directions() {
    for (model, fw, expected) in [
        (0x96, 0x9075, [2., 1., 3.]),
        (0x98, 0x9068, [2., 1., 3.]),
        (0x99, 0x9068, [1., 3., 2.]),
        (0x96, 0x9076, [1., -3., 2.]),
        (0x96, 0x9086, [1., -3., 2.]),
        (0x99, 0x9086, [1., -3., 2.]),
        (0x99, 0, [1., -3., 2.]),
    ] {
        let mut calibration = Calibration::for_device(device(model, fw));
        calibration.counts_per_dps = [1.; 3];
        let input = Input {
            gyro: [1, 2, 3],
            accel: [0, 0, 4757],
            ..Input::default()
        };
        assert_eq!(calibration.convert(&input), ([0., -1., 0.], expected));
        let axes = calibration.gyro_map;
        assert_eq!(axes.to_string().parse::<AxisMap>(), Ok(axes));
    }
    let mut calibration = Calibration::for_device(device(0x96, 0x9086));
    let input = Input {
        gyro: [1640, 820, 1640],
        accel: [-4757, 0, 0],
        ..Input::default()
    };
    calibration.bias = [1., -2., 3.];
    assert_eq!(
        calibration.convert(&input),
        ([1., 0., 0.], [99., -98., 47.])
    );
    for bad in ["", "x,y", "x,y,z,x", "x,-x,z", "x,y,3"] {
        assert!(bad.parse::<AxisMap>().is_err());
    }
    let input = Input {
        gyro: [0, 0, i16::MIN],
        accel: [i16::MIN, 0, 0],
        ..Input::default()
    };
    let (a, g) = calibration.convert(&input);
    assert!(a[0] > 0. && g[1] > 0.);
}
