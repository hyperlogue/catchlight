//! A sender on this machine's GPU and receivers on a second device of
//! their own, talking over a real socket.
#![cfg(any(target_os = "linux", target_os = "macos"))]
#![expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test on any error"
)]

mod common;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use catchlight_frame_share::{Opened, Receiver, Sender, Sent, Sharing};
use common::{Importer, address, frame, pattern, write};

struct Devices {
    opened: Opened,
    sharing: Sharing,
    importer: Importer,
}

/// One pair of devices for the whole run, used by one test at a time: the
/// importer's raw queue needs external synchronisation, and NVIDIA's driver
/// (595) can deadlock when test threads destroy devices concurrently.
fn devices() -> Result<(MutexGuard<'static, ()>, &'static Devices), String> {
    static DEVICES: OnceLock<Result<Devices, String>> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let devices = DEVICES.get_or_init(|| {
        let opened = common::open()?;
        let sharing = match &opened.sharing {
            Ok(sharing) => sharing.clone(),
            Err(why) => return Err(format!("this GPU cannot share: {why}")),
        };
        let importer = Importer::new()?;
        Ok(Devices {
            opened,
            sharing,
            importer,
        })
    });
    Ok((turn, devices.as_ref().map_err(Clone::clone)?))
}

struct Rig {
    opened: &'static Opened,
    sharing: &'static Sharing,
    importer: &'static Importer,
    _dir: tempfile::TempDir,
    address: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

fn rig() -> Result<Rig, String> {
    let (turn, devices) = devices()?;
    let dir = tempfile::tempdir().unwrap();
    let address = address(dir.path());
    Ok(Rig {
        opened: &devices.opened,
        sharing: &devices.sharing,
        importer: &devices.importer,
        _dir: dir,
        address,
        _turn: turn,
    })
}

/// Sends `texture` once; a frame that cannot be shared on this machine
/// skips the test.
fn send(sender: &mut Sender, rig: &Rig, texture: &wgpu::Texture) -> Result<Sent, String> {
    match sender.send(&rig.opened.queue, texture) {
        Sent::Failed(why) => Err(format!("cannot make a shared buffer here: {why}")),
        sent => Ok(sent),
    }
}

macro_rules! rig_or_skip {
    () => {
        match rig() {
            Ok(rig) => rig,
            Err(why) => crate::skip!("{why}"),
        }
    };
}

macro_rules! or_skip {
    ($e:expr) => {
        match $e {
            Ok(value) => value,
            Err(why) => crate::skip!("{why}"),
        }
    };
}

#[test]
fn a_frame_arrives_on_another_device_with_every_pixel_intact() {
    let rig = rig_or_skip!();
    // Odd sizes catch a stride or tiling mistake that a power of two hides.
    let (width, height) = (61, 47);
    let first = pattern(width, height, 0);
    let texture = frame(rig.opened, width, height, &first);
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    let mut receiver = Receiver::connect_at(&rig.address, &rig.importer.modifiers).unwrap();

    let sent = or_skip!(send(&mut sender, &rig, &texture));
    let Sent::Presented { sequence } = sent else {
        panic!("expected a present, got {sent:?}");
    };
    let received = receiver.receive().unwrap();
    assert!(received.new_pool);
    let newest = received.newest.unwrap();
    assert_eq!(newest.sequence, sequence);
    let pool = receiver.pool().unwrap();
    assert_eq!((pool.width, pool.height), (width, height));
    assert_eq!(pool.fourcc, catchlight_frame_share::FOURCC_ABGR8888);
    eprintln!(
        "modifier {:#018x}, stride {}",
        pool.modifier, pool.buffers[0].planes[0].stride
    );
    assert_eq!(rig.importer.read(pool, newest.buffer), first);

    let second = pattern(width, height, 101);
    write(rig.opened, &texture, &second);
    receiver.latch(sequence).unwrap();
    assert!(matches!(
        send(&mut sender, &rig, &texture).unwrap(),
        Sent::Presented { .. }
    ));
    let newest = receiver.receive().unwrap().newest.unwrap();
    assert_eq!(
        rig.importer.read(receiver.pool().unwrap(), newest.buffer),
        second
    );
}

#[test]
fn a_receiver_that_stops_latching_makes_the_sender_drop_frames_not_overwrite_them() {
    let rig = rig_or_skip!();
    let (width, height) = (32, 16);
    let texture = frame(rig.opened, width, height, &pattern(width, height, 0));
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    let mut receiver = Receiver::connect_at(&rig.address, &rig.importer.modifiers).unwrap();

    let mut shown = Vec::new();
    for salt in 0u8.. {
        write(rig.opened, &texture, &pattern(width, height, salt));
        match or_skip!(send(&mut sender, &rig, &texture)) {
            Sent::Presented { .. } => {
                let newest = receiver.receive().unwrap().newest.unwrap();
                shown.push((newest.buffer, salt));
            }
            Sent::Dropped => break,
            other => panic!("unexpected {other:?}"),
        }
        assert!(salt < 16, "the sender never ran out of buffers");
    }
    assert_eq!(
        shown.len(),
        4,
        "every buffer is shown once before frames drop"
    );
    for _ in 0..3 {
        write(rig.opened, &texture, &pattern(width, height, 250));
        assert_eq!(send(&mut sender, &rig, &texture).unwrap(), Sent::Dropped);
    }
    let pool = receiver.pool().unwrap();
    for &(buffer, salt) in &shown {
        assert_eq!(
            rig.importer.read(pool, buffer),
            pattern(width, height, salt),
            "buffer {buffer} was rewritten while held"
        );
    }

    // Latching the newest releases the older three, and only those.
    let newest = receiver.receive().unwrap().newest.unwrap();
    receiver.latch(newest.sequence).unwrap();
    for _ in 0..3 {
        assert!(matches!(
            send(&mut sender, &rig, &texture).unwrap(),
            Sent::Presented { .. }
        ));
        let latest = receiver.receive().unwrap().newest.unwrap();
        assert_ne!(latest.buffer, newest.buffer);
    }
    assert_eq!(send(&mut sender, &rig, &texture).unwrap(), Sent::Dropped);
    let last_salt = shown.last().unwrap().1;
    assert_eq!(
        rig.importer.read(receiver.pool().unwrap(), newest.buffer),
        pattern(width, height, last_salt)
    );
}

#[test]
fn a_receiver_that_goes_away_releases_what_it_held() {
    let rig = rig_or_skip!();
    let (width, height) = (16, 16);
    let texture = frame(rig.opened, width, height, &pattern(width, height, 0));
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    let stuck = Receiver::connect_at(&rig.address, &rig.importer.modifiers).unwrap();
    let mut keen = Receiver::connect_at(&rig.address, &rig.importer.modifiers).unwrap();

    let mut dropped = false;
    for _ in 0..8 {
        match or_skip!(send(&mut sender, &rig, &texture)) {
            Sent::Presented { .. } => {
                let newest = keen.receive().unwrap().newest.unwrap();
                keen.latch(newest.sequence).unwrap();
            }
            Sent::Dropped => {
                dropped = true;
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(dropped, "the stuck receiver held nothing");
    assert_eq!(sender.receivers(), 2);

    drop(stuck);
    assert!(matches!(
        send(&mut sender, &rig, &texture).unwrap(),
        Sent::Presented { .. }
    ));
    assert_eq!(sender.receivers(), 1);
}

#[test]
fn with_nobody_receiving_nothing_is_done() {
    let rig = rig_or_skip!();
    let texture = frame(rig.opened, 8, 8, &pattern(8, 8, 0));
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    assert_eq!(sender.send(&rig.opened.queue, &texture), Sent::NoReceiver);
    let receiver = Receiver::connect_at(&rig.address, &[]).unwrap();
    assert!(matches!(
        or_skip!(send(&mut sender, &rig, &texture)),
        Sent::Presented { .. }
    ));
    drop(receiver);
    assert_eq!(sender.send(&rig.opened.queue, &texture), Sent::NoReceiver);
}

#[test]
fn a_new_size_arrives_as_a_new_pool() {
    let rig = rig_or_skip!();
    let small = frame(rig.opened, 20, 10, &pattern(20, 10, 3));
    let large = frame(rig.opened, 40, 30, &pattern(40, 30, 4));
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    let mut receiver = Receiver::connect_at(&rig.address, &rig.importer.modifiers).unwrap();

    or_skip!(send(&mut sender, &rig, &small));
    let first = receiver.receive().unwrap().newest.unwrap();
    receiver.latch(first.sequence).unwrap();
    or_skip!(send(&mut sender, &rig, &large));
    let received = receiver.receive().unwrap();
    assert!(received.new_pool);
    let newest = received.newest.unwrap();
    assert_ne!(newest.generation, first.generation);
    let pool = receiver.pool().unwrap();
    assert_eq!((pool.width, pool.height), (40, 30));
    assert_eq!(rig.importer.read(pool, newest.buffer), pattern(40, 30, 4));
}

#[test]
fn a_receiver_that_takes_no_layout_the_gpu_makes_is_told_why() {
    let rig = rig_or_skip!();
    let texture = frame(rig.opened, 8, 8, &pattern(8, 8, 0));
    let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    // A modifier no driver uses.
    let _picky = Receiver::connect_at(&rig.address, &[0x00ff_ffff_ffff_fff0]).unwrap();
    let Sent::Failed(why) = sender.send(&rig.opened.queue, &texture) else {
        panic!("an impossible layout was accepted");
    };
    assert!(why.to_string().contains("layout"), "{why}");
}

#[test]
fn a_second_sender_cannot_take_the_first_ones_address() {
    let rig = rig_or_skip!();
    let first = Sender::listen_at(rig.sharing, &rig.address).unwrap();
    let second = Sender::listen_at(rig.sharing, &rig.address).unwrap_err();
    assert!(second.to_string().contains("already running"), "{second}");
    drop(first);
    #[cfg(target_os = "linux")]
    assert!(!rig.address.exists(), "the socket file outlived its sender");
    Sender::listen_at(rig.sharing, &rig.address).unwrap();
}

/// Peers speaking raw datagrams, to say what a real receiver never would.
/// On macOS the same checks run in the sender's and receiver's unit tests.
#[cfg(target_os = "linux")]
mod raw {
    use catchlight_frame_share::protocol::{self, Message, Refusal};

    use super::*;

    /// A peer speaking raw datagrams, to say what a real receiver never would.
    struct RawPeer(std::os::fd::OwnedFd);

    impl RawPeer {
        fn connect(address: &std::path::Path) -> Self {
            use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
            let fd = rustix::net::socket_with(
                AddressFamily::UNIX,
                SocketType::SEQPACKET,
                SocketFlags::CLOEXEC,
                None,
            )
            .unwrap();
            rustix::net::connect(&fd, &SocketAddrUnix::new(address).unwrap()).unwrap();
            Self(fd)
        }

        fn say(&self, bytes: &[u8]) {
            rustix::net::send(&self.0, bytes, rustix::net::SendFlags::NOSIGNAL).unwrap();
        }

        /// The next reply, waiting for it.
        fn hear(&self) -> Vec<u8> {
            let mut buffer = vec![0; protocol::MAX_MESSAGE];
            let (length, _) =
                rustix::net::recv(&self.0, &mut buffer, rustix::net::RecvFlags::empty()).unwrap();
            buffer.truncate(length);
            buffer
        }
    }

    #[test]
    fn a_receiver_of_another_version_is_refused_with_a_reason_on_both_ends() {
        let rig = rig_or_skip!();
        let texture = frame(rig.opened, 8, 8, &pattern(8, 8, 0));
        let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
        let peer = RawPeer::connect(&rig.address);
        let mut hello = Message::Hello { modifiers: vec![] }.encode();
        hello[4..6].copy_from_slice(&(protocol::VERSION + 1).to_le_bytes());
        peer.say(&hello);

        assert_eq!(sender.send(&rig.opened.queue, &texture), Sent::NoReceiver);
        let problem = sender.problem().unwrap();
        assert!(
            problem.contains(&format!("version {}", protocol::VERSION + 1)),
            "{problem}"
        );
        // The reply is in the sender's own version, so a newer receiver can
        // still read the refusal and its version.
        let reply = peer.hear();
        assert_eq!(
            Message::decode(&reply).unwrap(),
            Message::Refused(Refusal::Version)
        );
    }

    #[test]
    fn malformed_and_truncated_messages_are_refused_and_others_carry_on() {
        let rig = rig_or_skip!();
        let texture = frame(rig.opened, 8, 8, &pattern(8, 8, 0));
        let mut sender = Sender::listen_at(rig.sharing, &rig.address).unwrap();
        let mut good = Receiver::connect_at(&rig.address, &[]).unwrap();
        let hello = Message::Hello { modifiers: vec![] }.encode();
        let hostile: Vec<Vec<u8>> = vec![
            hello[..hello.len() - 1].to_vec(),
            hello[..5].to_vec(),
            b"not a message at all".to_vec(),
            // A latch before any hello.
            Message::Latched { sequence: 1 }.encode(),
            // A sender's message from a receiver.
            Message::Present {
                generation: 1,
                buffer: 0,
                sequence: 1,
            }
            .encode(),
        ];
        let peers: Vec<RawPeer> = hostile
            .iter()
            .map(|bytes| {
                let peer = RawPeer::connect(&rig.address);
                peer.say(bytes);
                peer
            })
            .collect();
        // A latch from the future, after a proper hello.
        let liar = RawPeer::connect(&rig.address);
        liar.say(&hello);

        let first = or_skip!(send(&mut sender, &rig, &texture));
        assert!(matches!(first, Sent::Presented { .. }), "{first:?}");
        liar.say(&Message::Latched { sequence: 1_000 }.encode());
        let newest = good.receive().unwrap().newest.unwrap();
        good.latch(newest.sequence).unwrap();
        assert!(matches!(
            send(&mut sender, &rig, &texture).unwrap(),
            Sent::Presented { .. }
        ));
        assert_eq!(sender.receivers(), 1, "only the good receiver remains");
        for peer in peers.iter().chain([&liar]) {
            let mut replies = Vec::new();
            loop {
                let reply = peer.hear();
                if reply.is_empty() {
                    break;
                }
                replies.push(Message::decode(&reply));
            }
            assert!(
                replies.contains(&Ok(Message::Refused(Refusal::Malformed))),
                "{replies:?}"
            );
        }
    }
}
