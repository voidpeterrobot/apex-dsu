use dsu::*;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

const MAC: Mac = [2, 0, 0, 0, 0, 1];

fn hex(text: &str) -> Vec<u8> {
    let text = text.split_whitespace().collect::<String>();
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn fix_crc(b: &mut [u8]) {
    b[8..12].fill(0);
    let crc = crc32fast::hash(b);
    b[8..12].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn independent_zlib_vectors() {
    let version = hex("44535543 e9030400 a66baac1 01000000 00001000");
    assert_eq!(request(&version), Some((1, Request::Version)));
    assert_eq!(
        version_reply(2).as_slice(),
        hex("44535553 e9030800 bc12ff3c 02000000 00001000 e9030000")
    );

    let ports = hex("44535543 e9030c00 6fb00f02 01000000 01001000 01000000 00000000");
    assert_eq!(query_port(1).as_slice(), ports);
    assert_eq!(request(&ports), Some((1, Request::Ports(&[0]))));
    let reply = hex("44535553 e9031000 f5c7e781 02000000 01001000 00020201 02000000 00010000");
    assert_eq!(port_reply(2, 0, Some(MAC)).as_slice(), reply);
    assert_eq!(response(&reply), Some((2, Response::Port(Some(MAC)))));
    assert_eq!(
        response(&port_reply(2, 0, None)),
        Some((2, Response::Port(None)))
    );
    assert_eq!(
        &port_reply(2, 3, None)[20..],
        &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );

    let sub = hex("44535543 e9030c00 9f629175 01000000 02001000 01000000 00000000");
    assert_eq!(subscribe(1).as_slice(), sub);
    assert_eq!(
        request(&sub),
        Some((
            1,
            Request::Register(Filter {
                slot: Some(0),
                mac: None
            })
        ))
    );
    let data = hex(
        "44535553 e9035400 2aaa660a 02000000 02001000 00020201 02000000 00010001
        01000000 00000000 80808080 00000000 00000000 00000000 00000000 00000000 00000000
        40420f00 00000000 00000000 000080bf 00000000 0000b442 00000000 00000000",
    );
    let motion = Motion {
        timestamp_us: 1_000_000,
        accel_g: [0., -1., 0.],
        gyro_dps: [90., 0., 0.],
    };
    assert_eq!(
        data_reply(2, MAC, 1, Controls::default(), motion).as_slice(),
        data
    );
    assert_eq!(
        response(&data),
        Some((2, Response::Sample { counter: 1, motion }))
    );
}

#[test]
fn malformed_packets_and_padding() {
    let mut b = query_port(7).to_vec();
    for n in 0..b.len() {
        assert_eq!(request(&b[..n]), None);
    }
    for i in 0..b.len() {
        b[i] ^= 1;
        assert_eq!(request(&b), None);
        b[i] ^= 1;
    }
    for (offset, val) in [
        (0, 0),
        (4, 0),
        (6, 0),
        (6, 3),
        (6, 13),
        (16, 5),
        (20, 0),
        (20, 5),
        (23, 255),
        (24, 4),
    ] {
        let mut bad = b.clone();
        bad[offset] = val;
        fix_crc(&mut bad);
        assert_eq!(request(&bad), None, "offset {offset}");
    }
    b.truncate(25);
    b[6] = 9;
    b[24] = 3;
    fix_crc(&mut b);
    b.extend([255; 100]);
    assert_eq!(request(&b), Some((7, Request::Ports(&[3]))));
    for (flags, slot) in [(4, 0), (1, 4), (3, 255)] {
        let mut b = subscribe(1);
        b[20] = flags;
        b[21] = slot;
        fix_crc(&mut b);
        assert_eq!(request(&b), None);
    }
}

#[test]
fn filters_respect_enabled_fields_only() {
    for (flags, slot, mac, expected) in [
        (0, 255, [0; 6], true),
        (1, 1, MAC, false),
        (2, 255, MAC, true),
        (2, 0, [0; 6], false),
        (3, 0, [0; 6], true),
        (3, 3, MAC, true),
        (3, 1, [0; 6], false),
    ] {
        let mut b = subscribe(77);
        b[20] = flags;
        b[21] = slot;
        b[22..].copy_from_slice(&mac);
        fix_crc(&mut b);
        let Some((77, Request::Register(filter))) = request(&b) else {
            panic!()
        };
        assert_eq!(filter.matches(0, MAC), expected);
    }
}

fn addr(port: u16) -> SocketAddr {
    ([127, 0, 0, 1], port).into()
}

#[test]
fn leases_do_not_duplicate_or_refresh_unrelated_filters() {
    let mut leases = Leases::default();
    let mut out = vec![];
    let t = Instant::now();
    let t2 = t + Duration::from_secs(1);
    let other = Filter {
        slot: Some(1),
        mac: None,
    };
    for port in 1..=3 {
        leases.register(t, addr(port), 1, Filter::ALL, MAC);
    }
    leases.register(t2, addr(1), 1, other, MAC);
    leases.register(
        t2,
        addr(2),
        1,
        Filter {
            slot: None,
            mac: Some(MAC),
        },
        MAC,
    );
    leases.register(t2, addr(3), 2, other, MAC);
    leases.destinations(t2, &mut out);
    assert_eq!(out, [addr(1), addr(2)]);
    leases.destinations(t + TTL, &mut out);
    assert_eq!(out, [addr(2)]);
    leases.destinations(t2 + TTL, &mut out);
    assert!(out.is_empty());
    for i in 1..=MAX_CLIENTS + 2 {
        leases.register(t2 + TTL, addr(i as u16), 1, Filter::ALL, MAC);
    }
    leases.destinations(t2 + TTL, &mut out);
    assert_eq!(out.len(), MAX_CLIENTS);
}

#[test]
fn controls_use_dsu_pressure_order_and_leave_touch_inactive() {
    let pad = Controls {
        buttons: 0xa481,
        home: true,
        sticks: [0, 255, 1, 254],
        lt: 5,
        rt: 220,
    };
    let b = data_reply(
        42,
        MAC,
        u32::MAX,
        pad,
        Motion {
            timestamp_us: 123,
            gyro_dps: [0.; 3],
            accel_g: [0.; 3],
        },
    );
    assert_eq!(&b[36..44], &[0x81, 0xa4, 1, 0, 0, 255, 1, 254]);
    assert_eq!(&b[44..56], &[255, 0, 0, 0, 255, 0, 255, 0, 0, 255, 220, 5]);
    assert_eq!(&b[56..68], &[0; 12]);
}
