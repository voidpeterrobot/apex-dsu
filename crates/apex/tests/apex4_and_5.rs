use apex::{Calibration, Command, Family, Identity, Input, Report, Routing5};

#[test]
fn usb_candidates_and_known_model_ids() {
    let candidate = Family::candidate;
    assert_eq!(
        candidate(0x04b4, 0x2412, 0xffa0, Some(2)),
        Some(Family::Apex4)
    );
    assert_eq!(candidate(0x04b4, 0x2412, 0xffa0, None), Some(Family::Apex4));
    assert_eq!(candidate(0x04b4, 0x2412, 0xffa0, Some(1)), None);
    assert_eq!(candidate(0x37d7, 0x2410, 0xffa0, None), Some(Family::Apex5));
    assert_eq!(
        candidate(0x37d7, 0x2502, 0xffa0, None),
        Some(Family::Apex6Pro)
    );
    assert_eq!(candidate(0x37d7, 0x2502, 1, None), None);
    assert_eq!(candidate(0x37d7, 0x3100, 0xffa0, None), None);
    assert_eq!(candidate(0x1234, 0x2412, 0xffa0, Some(2)), None);
    for kind in [84, 86, 87, 92, 93, 102, 103, 104] {
        assert_eq!(Family::from_model(kind).unwrap(), Family::Apex4);
    }
    for kind in [128, 129, 133, 134, 135, 136] {
        assert_eq!(Family::from_model(kind).unwrap(), Family::Apex5);
    }
    for kind in [0, 85, 130, 132, 149, 151, 255] {
        assert!(Family::from_model(kind).is_err());
    }
    for (family, n, m) in [
        (Family::Apex4, 32, 12),
        (Family::Apex5, 30, 32),
        (Family::Apex6Pro, 32, 33),
    ] {
        assert!(family.supports_lengths(n, m));
        assert!(!family.supports_lengths(n - 1, m));
        assert!(!family.supports_lengths(n, m - 1));
    }
}

#[test]
fn requests_have_model_specific_ids_lengths_and_checksums() {
    let info4 = Command::Info(Family::Apex4).encode();
    assert_eq!(&info4[..], &[5, 0xec, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for (cmd, expected) in [
        (Command::Info(Family::Apex5), &[3, 0x5a, 0xa5, 1, 2, 3][..]),
        (Command::Status5, &[3, 0x5a, 0xa5, 0x10, 2, 0x12]),
        (
            Command::Route5 {
                controller: true,
                raw: true,
            },
            &[3, 0x5a, 0xa5, 0x11, 7, 1, 1, 255, 255, 255, 0x17],
        ),
        (
            Command::Route5 {
                controller: false,
                raw: false,
            },
            &[3, 0x5a, 0xa5, 0x11, 7, 0, 0, 255, 255, 255, 0x15],
        ),
    ] {
        let frame = cmd.encode();
        assert_eq!(frame.len(), 32);
        assert!(frame.starts_with(expected));
        assert!(frame[expected.len()..].iter().all(|&b| b == 0));
    }
}

#[test]
fn apex4_split_yaw_stick_center_and_empirical_gains() {
    let mut reply = [0; 32];
    reply[3] = 0x54;
    reply[9..11].copy_from_slice(&[0x34, 0x12]);
    reply[13] = 1;
    reply[15] = 0xec;
    let id = Identity::decode(Family::Apex4, &reply).unwrap();
    id.check().unwrap();
    assert_eq!((id.firmware, id.connection), (0x1234, 1));
    assert_eq!(Input::decode(id.family, &reply), None);
    let mut r = [0; 32];
    r[..2].copy_from_slice(&[4, 0xfe]);
    r[8..11].copy_from_slice(&[8, 0x12, 0xc1]);
    r[11..13].copy_from_slice(&400i16.to_le_bytes());
    r[13..15].copy_from_slice(&(-200i16).to_le_bytes());
    r[15..17].copy_from_slice(&800i16.to_le_bytes());
    r[17..25].copy_from_slice(&[127, 0xc0, 0, 0xfe, 255, 127, 32, 219]);
    r[26..28].copy_from_slice(&200i16.to_le_bytes());
    r[29..31].copy_from_slice(&(-250i16).to_le_bytes());
    let input = Input::decode(id.family, &r).unwrap();
    assert_eq!(input.gyro, [200, -320, -250]);
    assert_eq!(input.sticks, [0, 32512, 32512, 0]);
    assert_eq!(input.triggers, [32, 219]);
    assert_eq!(
        [input.system, input.primary, input.secondary],
        [8, 0x12, 0xc1]
    );
    let calibration = Calibration::for_device(id);
    let (acc, gyro) = calibration.convert(&input);
    assert_eq!(acc, [0.5, -1., 0.25]);
    for (x, expected) in gyro.into_iter().zip([90., 80., -30.]) {
        assert!((x - expected).abs() < 1e-4);
    }
    for value in 0..=255 {
        r[17] = 255 - value;
        r[19] = value;
        assert_eq!(Input::decode(id.family, &r).unwrap().gyro, input.gyro);
    }
    r[15] = 0xec;
    r[3] = 0x54;
    assert!(Identity::decode(id.family, &r).is_none());
    for n in 0..32 {
        assert!(Input::decode(id.family, &r[..n]).is_none());
        assert!(Identity::decode(id.family, &reply[..n]).is_none());
    }
    assert!(Input::decode(Family::Apex5, &r).is_none());
}

#[test]
fn apex5_reports_have_no_v3_trailing_checksum() {
    let mut info = [0; 32];
    info[..8].copy_from_slice(&[4, 0x5a, 0xa5, 1, 1, 0, 0x86, 2]);
    let id = Identity::decode(Family::Apex5, &info).unwrap();
    id.check().unwrap();
    assert_eq!(id.connection, 2);
    assert_eq!(id.features, 0);
    assert!(Identity::decode(id.family, &info[..13]).is_none());
    let mut r = [0; 32];
    r[..4].copy_from_slice(&[4, 0x5a, 0xa5, 0xef]);
    r[12..18].copy_from_slice(&[0x23, 7, 0, 8, 22, 255]);
    for (out, v) in r[18..30]
        .chunks_exact_mut(2)
        .zip([8192i16, -4096, 16384, -1024, 2048, 4096])
    {
        out.copy_from_slice(&v.to_le_bytes());
    }
    let input = Input::decode(id.family, &r[..30]).unwrap();
    assert_eq!(input.triggers, [22, 255]);
    let (a, g) = Calibration::for_device(id).convert(&input);
    assert_eq!(a, [0.25, -1., 0.5]);
    for (x, expected) in g.into_iter().zip([500., -1000., -250.]) {
        assert!((x - expected).abs() < 1e-3);
    }
    for n in 0..30 {
        let short = Report::received(id.family, &r[..n]);
        assert!(Input::decode(id.family, &short).is_none());
    }
    assert!(Input::decode(Family::Apex6Pro, &r).is_none());
    r[0] = 0;
    assert!(Input::decode(id.family, &r).is_none());
}

#[test]
fn malformed_status_or_foreign_identity_cannot_authorize_routing() {
    let r = [4, 0x5a, 0xa5, 0x10, 1, 0, 1, 0, 0xff, 0xff, 0];
    assert_eq!(
        Routing5::decode(&r),
        Some(Routing5 {
            controller: true,
            raw: false,
            owner: 0
        })
    );
    assert!(Routing5::decode(&r[..10]).is_none());
    for i in [0, 1, 2, 3, 6, 7] {
        let mut bad = r;
        bad[i] = 0xff;
        assert!(Routing5::decode(&bad).is_none());
    }
    for model in [0x54, 0x82, 0x95, 0x96] {
        let mut info = [0; 14];
        info[..4].copy_from_slice(&[4, 0x5a, 0xa5, 1]);
        info[6] = model;
        assert!(
            Identity::decode(Family::Apex5, &info)
                .unwrap()
                .check()
                .is_err()
        );
    }
}
