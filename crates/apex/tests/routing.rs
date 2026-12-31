use apex::*;
use std::{collections::VecDeque, io, time::Duration};

struct Mock {
    queue: VecDeque<Report>,
    writes: Vec<(u8, u8)>,
    model: u8,
    features: u8,
    owned: bool,
    streaming: bool,
    lost: usize,
    ignored: usize,
    write_error: bool,
    disable_errors: usize,
    corrupt: bool,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            writes: vec![],
            model: 0x96,
            features: 1,
            owned: false,
            streaming: false,
            lost: 0,
            ignored: 0,
            write_error: false,
            disable_errors: 0,
            corrupt: false,
        }
    }
}

fn fake(command: u8, fields: &[(usize, u8)]) -> Report {
    let mut r = [0; 33];
    r[1..5].copy_from_slice(&[0x5a, 0xa5, command, 1]);
    for &(i, value) in fields {
        r[i + 1] = value;
    }
    r[32] = r[3..32].iter().map(|&x| u32::from(x)).sum::<u32>() as u8;
    Report::received(Family::Apex6Pro, &r)
}

impl Transport for Mock {
    fn family(&self) -> Family {
        Family::Apex6Pro
    }
    fn write(&mut self, r: &Report) -> io::Result<()> {
        self.writes.push((r[3], r[6]));
        match r[3] {
            1 => {
                // Unrelated traffic must not be mistaken for the requested reply.
                self.queue.push_back(fake(0xef, &[]));
                self.queue
                    .push_back(fake(1, &[(5, self.model), (29, self.features)]));
            }
            0x10 => {
                if self.lost > 0 {
                    self.lost -= 1;
                } else {
                    self.queue.push_back(fake(
                        0x10,
                        &[(3, (!self.corrupt).into()), (5, self.owned.into())],
                    ));
                }
            }
            0x11 if r[6] == 1 => {
                self.queue.push_back(fake(0x11, &[]));
                if self.ignored > 0 {
                    self.ignored -= 1;
                } else {
                    self.streaming = true;
                }
                if self.write_error {
                    return Err(io::Error::other("lost completion"));
                }
            }
            0x11 => {
                if self.disable_errors > 0 {
                    self.disable_errors -= 1;
                    return Err(io::Error::other("failed to disable"));
                }
                self.streaming = false;
            }
            _ => panic!("unexpected command"),
        }
        Ok(())
    }
    fn read(&mut self, _timeout: Duration) -> io::Result<Option<Report>> {
        Ok(self
            .queue
            .pop_front()
            .or_else(|| self.streaming.then(|| fake(0xef, &[(27, 1)]))))
    }
}

impl Mock {
    fn count(&self, command: u8, raw: u8) -> usize {
        self.writes.iter().filter(|&&x| x == (command, raw)).count()
    }
    fn open(&mut self) -> io::Result<Session<'_, Self>> {
        Session::open(self, false, &|| false)
    }
}

#[test]
fn owns_new_stream_and_preserves_first_sample() {
    let mut device = Mock::default();
    device.queue.extend([fake(1, &[(5, 0x95)]); 200]);
    let mut session = device.open().unwrap();
    assert!(session.enabled_routing());
    assert_eq!(
        Input::decode(
            Family::Apex6Pro,
            &session.read(Duration::ZERO).unwrap().unwrap()
        )
        .unwrap()
        .accel,
        [0, 0, 1]
    );
    session.restore().unwrap();
    session.restore().unwrap();
    drop(session);
    assert_eq!(device.writes, [(1, 0), (16, 0), (17, 1), (17, 0)]);
    assert!(!device.streaming);
}

#[test]
fn existing_stream_or_passive_mode_never_mutates_routing() {
    for passive in [true, false] {
        let mut device = Mock {
            streaming: true,
            ..Mock::default()
        };
        assert!(
            !Session::open(&mut device, passive, &|| false)
                .unwrap()
                .enabled_routing()
        );
        assert_eq!(device.writes, [(1, 0), (16, 0)]);
        assert!(device.streaming);
    }
    let mut device = Mock::default();
    assert!(Session::open(&mut device, true, &|| false).is_err());
    assert_eq!(device.writes, [(1, 0), (16, 0)]);
}

#[test]
fn refuses_unsupported_identity_ownership_or_missing_status() {
    for mut device in [
        Mock {
            model: 0x95,
            ..Mock::default()
        },
        Mock {
            features: 0,
            ..Mock::default()
        },
        Mock {
            owned: true,
            ..Mock::default()
        },
        Mock {
            corrupt: true,
            ..Mock::default()
        },
        Mock {
            lost: 5,
            ..Mock::default()
        },
    ] {
        assert!(device.open().is_err());
        assert!(!device.writes.iter().any(|w| w.0 == 17));
        assert!(device.count(16, 0) <= 3);
    }
}

#[test]
fn retries_lost_replies_and_ignored_writes() {
    for lost in [0, 2] {
        let mut device = Mock {
            lost,
            ignored: 2 - lost,
            ..Mock::default()
        };
        drop(device.open().unwrap());
        assert_eq!(device.count(16, 0), 3);
        assert_eq!(device.count(17, 1), 3 - lost);
        assert_eq!(device.count(17, 0), 1);
    }
}

#[test]
fn failure_and_cancellation_restore_mutations() {
    let mut device = Mock {
        ignored: 10,
        ..Mock::default()
    };
    assert!(device.open().is_err());
    assert_eq!(device.count(17, 1), 3);
    assert_eq!(device.count(17, 0), 1);

    let mut device = Mock {
        write_error: true,
        disable_errors: 2,
        ..Mock::default()
    };
    assert!(device.open().is_err());
    assert!(!device.streaming);
    assert_eq!(device.count(17, 0), 3);

    let mut device = Mock::default();
    assert!(Session::open(&mut device, false, &|| true).is_err());
    assert!(device.writes.is_empty());
}
