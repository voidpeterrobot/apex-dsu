//! Script host writes and input bursts separately to catch commands to the
//! wrong model, accidental takeovers and incomplete rollback.
use apex::{Command, Family, Input, Report, Session, Transport};
use std::{collections::VecDeque, io, time::Duration};

struct Device {
    family: Family,
    exchanges: VecDeque<(Command, Vec<Vec<u8>>)>,
    pending: VecDeque<Report>,
}

impl Device {
    fn new(family: Family) -> Self {
        Self {
            family,
            exchanges: VecDeque::new(),
            pending: VecDeque::new(),
        }
    }

    fn expect(&mut self, cmd: Command, reports: Vec<Vec<u8>>) {
        self.exchanges.push_back((cmd, reports));
    }

    fn apex5() -> Self {
        let mut dev = Self::new(Family::Apex5);
        let mut id = vec![0; 32];
        id[..8].copy_from_slice(&[4, 0x5a, 0xa5, 1, 1, 0, 0x81, 2]);
        dev.expect(Command::Info(Family::Apex5), vec![id]);
        dev
    }

    fn done(&self) {
        assert!(
            self.exchanges.is_empty(),
            "missing exchanges: {:?}",
            self.exchanges
        );
    }
}

impl Transport for Device {
    fn family(&self) -> Family {
        self.family
    }
    fn write(&mut self, report: &Report) -> io::Result<()> {
        let (command, replies) = self.exchanges.pop_front().expect("unexpected HID write");
        assert_eq!(report, &command.encode());
        self.pending
            .extend(replies.iter().map(|r| Report::received(self.family, r)));
        Ok(())
    }

    fn read(&mut self, _: Duration) -> io::Result<Option<Report>> {
        Ok(self.pending.pop_front())
    }
}

fn status(controller: bool, raw: bool, owner: u8) -> Vec<u8> {
    vec![
        4,
        0x5a,
        0xa5,
        0x10,
        1,
        0,
        controller.into(),
        raw.into(),
        0,
        1,
        owner,
    ]
}

fn ack() -> Vec<u8> {
    vec![4, 0x5a, 0xa5, 0x11]
}

fn sample() -> Vec<u8> {
    let mut r = vec![0; 32];
    r[..4].copy_from_slice(&[4, 0x5a, 0xa5, 0xef]);
    r[29] = 0x10;
    r
}

fn set(controller: bool, raw: bool) -> Command {
    Command::Route5 { controller, raw }
}

#[test]
fn apex4_only_queries_identity_and_preserves_first_state() {
    let mut dev = Device::new(Family::Apex4);
    let mut identity = vec![0; 32];
    identity[3] = 0x67;
    identity[15] = 0xec;
    let mut state = vec![0; 32];
    state[..2].copy_from_slice(&[4, 0xfe]);
    state[15..17].copy_from_slice(&800i16.to_le_bytes());
    dev.expect(
        Command::Info(Family::Apex4),
        vec![state.clone(), identity, state],
    );
    let mut session = Session::open(&mut dev, false, &|| false).unwrap();
    assert!(!session.enabled_routing());
    let r = session.read(Duration::ZERO).unwrap().unwrap();
    assert_eq!(
        Input::decode(session.identity.family, &r).unwrap().accel,
        [0, 0, 800]
    );
    drop(session);
    dev.done();
}

#[test]
fn apex5_verifies_enable_and_restore_with_both_gamepad_settings() {
    for controller in [false, true] {
        let mut dev = Device::apex5();
        dev.expect(Command::Status5, vec![status(controller, false, 0)]);
        dev.expect(set(controller, true), vec![sample(), ack()]);
        dev.expect(
            Command::Status5,
            vec![status(controller, true, 0), sample()],
        );
        dev.expect(Command::Status5, vec![status(controller, true, 0)]);
        dev.expect(set(controller, false), vec![ack()]);
        dev.expect(Command::Status5, vec![status(controller, false, 0)]);
        let mut session = Session::open(&mut dev, false, &|| false).unwrap();
        assert!(session.enabled_routing());
        assert_eq!(
            &session.read(Duration::ZERO).unwrap().unwrap()[..],
            sample()
        );
        session.restore().unwrap();
        session.restore().unwrap();
        drop(session);
        dev.done();
    }
}

#[test]
fn apex5_existing_stream_passive_mode_and_takeover_do_not_mutate() {
    for (passive, raw, owner, stream) in [
        (false, true, 0, true),
        (false, true, 0, false),
        (false, false, 0, true),
        (true, false, 0, false),
        (true, false, 0, true),
        (false, false, 1, false),
        (false, false, 0xff, false),
    ] {
        let mut dev = Device::apex5();
        let mut burst = vec![status(true, raw, owner)];
        if stream {
            burst.push(sample());
        }
        dev.expect(Command::Status5, burst);
        let result = Session::open(&mut dev, passive, &|| false);
        assert_eq!(result.is_ok(), stream);
        if let Ok(session) = &result {
            assert!(!session.enabled_routing());
        }
        drop(result);
        dev.done();
    }
}

#[test]
fn apex5_receiver_rev_0800_uses_non_boolean_ownership_byte() {
    let mut dev = Device::apex5();
    dev.expect(Command::Status5, vec![status(true, false, 0x16)]);
    dev.expect(set(true, true), vec![ack()]);
    dev.expect(Command::Status5, vec![status(true, true, 0x16), sample()]);
    dev.expect(Command::Status5, vec![status(true, true, 0x16)]);
    dev.expect(set(true, false), vec![ack()]);
    dev.expect(Command::Status5, vec![status(true, false, 0x16)]);
    drop(Session::open(&mut dev, false, &|| false).unwrap());
    dev.done();
}

#[test]
fn apex5_lost_ack_can_still_require_rollback() {
    let mut dev = Device::apex5();
    dev.expect(Command::Status5, vec![status(true, false, 0)]);
    dev.expect(set(true, true), vec![]);
    dev.expect(Command::Status5, vec![status(true, true, 0)]);
    dev.expect(set(true, false), vec![]);
    // Lost restore ACK too. Verify before attempting a second write.
    dev.expect(Command::Status5, vec![status(true, false, 0)]);
    assert!(Session::open(&mut dev, false, &|| false).is_err());
    dev.done();
}

#[test]
fn apex5_ack_without_readback_or_samples_is_not_success() {
    for raw in [false, true] {
        let mut dev = Device::apex5();
        dev.expect(Command::Status5, vec![status(true, false, 0)]);
        dev.expect(set(true, true), vec![ack()]);
        dev.expect(Command::Status5, vec![status(true, raw, 0)]);
        dev.expect(Command::Status5, vec![status(true, raw, 0)]);
        if raw {
            dev.expect(set(true, false), vec![ack()]);
            dev.expect(Command::Status5, vec![status(true, false, 0)]);
        }
        assert!(Session::open(&mut dev, false, &|| false).is_err());
        dev.done();
    }
}

#[test]
fn apex5_cleanup_respects_new_transport_owners() {
    let mut dev = Device::apex5();
    dev.expect(Command::Status5, vec![status(true, false, 0)]);
    dev.expect(set(true, true), vec![ack()]);
    dev.expect(Command::Status5, vec![status(true, true, 0), sample()]);
    dev.expect(Command::Status5, vec![status(true, true, 1)]);
    let mut session = Session::open(&mut dev, false, &|| false).unwrap();
    assert_eq!(
        session.restore().unwrap_err().kind(),
        io::ErrorKind::ResourceBusy
    );
    drop(session);
    dev.done();
}
