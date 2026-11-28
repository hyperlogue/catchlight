//! The receiving end: learns a sender's pool and follows its newest frame.

use std::io;
use std::path::Path;

use crate::platform::{Connection, Handle, Received as Datagram};
use crate::protocol::{MAX_MESSAGE, Message, ProtocolError, Refusal};

/// One memory plane of a shared buffer.
#[derive(Debug)]
pub struct Plane {
    /// On Linux, a DMA-BUF descriptor. Importing it does not take it; it
    /// stays open until the pool is replaced or the receiver dropped.
    pub handle: Handle,
    pub offset: u32,
    pub stride: u32,
}

#[derive(Debug)]
pub struct SharedBuffer {
    pub planes: Vec<Plane>,
}

/// A sender's pool: every buffer it presents frames in, until the next
/// pool replaces it.
#[derive(Debug)]
pub struct Pool {
    pub generation: u32,
    pub width: u32,
    pub height: u32,
    /// DRM fourcc; always [`crate::FOURCC_ABGR8888`] in this version.
    pub fourcc: u32,
    /// DRM format modifier shared by every buffer.
    pub modifier: u64,
    pub buffers: Vec<SharedBuffer>,
}

/// The newest finished frame: which buffer of which pool holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub generation: u32,
    pub buffer: usize,
    pub sequence: u64,
}

/// What [`Receiver::receive`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Received {
    /// A new pool arrived; buffers imported from the old one are stale.
    pub new_pool: bool,
    /// The newest frame of the current pool, if one has been presented.
    pub newest: Option<Frame>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiveError {
    #[error("could not reach Catchlight Stage: {0}")]
    Connect(io::Error),
    #[error("lost Catchlight Stage: {0}")]
    Io(io::Error),
    #[error("Catchlight Stage closed the connection")]
    Closed,
    #[error("Catchlight Stage refused this source: {0}")]
    Refused(Refusal),
    #[error("Catchlight Stage sent something this source cannot use: {0}")]
    Protocol(#[from] ProtocolError),
}

#[derive(Debug)]
pub struct Receiver {
    connection: Connection,
    pool: Option<Pool>,
    newest: Option<Frame>,
    latched: u64,
    buffer: Box<[u8; MAX_MESSAGE]>,
}

impl Receiver {
    /// Connects to a sender at [`crate::default_address`], saying which
    /// modifiers this end can import (best first; empty for no preference).
    /// Never waits.
    pub fn connect(modifiers: &[u64]) -> Result<Self, ReceiveError> {
        let address = crate::default_address()
            .map_err(|why| ReceiveError::Connect(io::Error::other(why.to_string())))?;
        Self::connect_at(&address, modifiers)
    }

    /// Connects to a sender at `address`. Never waits.
    pub fn connect_at(address: &Path, modifiers: &[u64]) -> Result<Self, ReceiveError> {
        let connection = Connection::connect(address).map_err(ReceiveError::Connect)?;
        let hello = Message::Hello {
            modifiers: modifiers.to_vec(),
        };
        connection
            .send(&hello.encode(), &[])
            .map_err(ReceiveError::Connect)?;
        Ok(Self {
            connection,
            pool: None,
            newest: None,
            latched: 0,
            buffer: Box::new([0; MAX_MESSAGE]),
        })
    }

    #[must_use]
    pub const fn pool(&self) -> Option<&Pool> {
        self.pool.as_ref()
    }

    /// Reads everything the sender has sent since the last call, keeping
    /// only the newest frame. Never waits. Any error ends the connection:
    /// drop the receiver and its imports, and connect again later.
    pub fn receive(&mut self) -> Result<Received, ReceiveError> {
        let mut new_pool = false;
        loop {
            let (length, handles) = match self.connection.receive(&mut self.buffer) {
                Ok(Datagram::Message(length, handles)) => (length, handles),
                Ok(Datagram::Nothing) => break,
                Ok(Datagram::Closed) => return Err(ReceiveError::Closed),
                Err(error) => return Err(ReceiveError::Io(error)),
            };
            let bytes = self.buffer.get(..length).unwrap_or_default();
            let message = match Message::decode(bytes) {
                Ok(message) => message,
                Err(error) => {
                    let refusal = match error {
                        ProtocolError::Version { .. } => Refusal::Version,
                        _ => Refusal::Malformed,
                    };
                    self.refuse(refusal);
                    return Err(error.into());
                }
            };
            match message {
                Message::Pool(layout) => {
                    let newer = self
                        .pool
                        .as_ref()
                        .is_none_or(|pool| layout.generation != pool.generation);
                    if !newer || handles.len() != layout.handle_count() {
                        self.refuse(Refusal::Malformed);
                        return Err(ProtocolError::Invalid(
                            "a pool arrived without one descriptor per plane",
                        )
                        .into());
                    }
                    let planes = layout.planes as usize;
                    let mut handles = handles.into_iter();
                    let mut planes_of = layout.layout.chunks_exact(planes);
                    let mut buffers = Vec::with_capacity(layout.buffers as usize);
                    for _ in 0..layout.buffers {
                        let Some(layouts) = planes_of.next() else {
                            return Err(ProtocolError::Invalid("a pool is missing planes").into());
                        };
                        let mut planes = Vec::with_capacity(layouts.len());
                        for plane in layouts {
                            let Some(handle) = handles.next() else {
                                return Err(ProtocolError::Invalid(
                                    "a pool is missing descriptors",
                                )
                                .into());
                            };
                            planes.push(Plane {
                                handle,
                                offset: plane.offset,
                                stride: plane.stride,
                            });
                        }
                        buffers.push(SharedBuffer { planes });
                    }
                    self.pool = Some(Pool {
                        generation: layout.generation,
                        width: layout.width,
                        height: layout.height,
                        fourcc: layout.fourcc,
                        modifier: layout.modifier,
                        buffers,
                    });
                    self.newest = None;
                    new_pool = true;
                }
                Message::Present {
                    generation,
                    buffer,
                    sequence,
                } => {
                    if !handles.is_empty() {
                        self.refuse(Refusal::Malformed);
                        return Err(ProtocolError::Invalid("a present carried descriptors").into());
                    }
                    let Some(pool) = &self.pool else {
                        self.refuse(Refusal::Malformed);
                        return Err(ProtocolError::Invalid("a present came before any pool").into());
                    };
                    // Presents from a replaced pool can still be queued.
                    if generation != pool.generation {
                        continue;
                    }
                    let buffer = buffer as usize;
                    if buffer >= pool.buffers.len() {
                        self.refuse(Refusal::Malformed);
                        return Err(ProtocolError::Invalid("a present names no buffer").into());
                    }
                    if self
                        .newest
                        .is_some_and(|newest| sequence <= newest.sequence)
                        || sequence < self.latched
                    {
                        self.refuse(Refusal::Malformed);
                        return Err(ProtocolError::Invalid("presents went backwards").into());
                    }
                    self.newest = Some(Frame {
                        generation,
                        buffer,
                        sequence,
                    });
                }
                Message::Refused(refusal) => return Err(ReceiveError::Refused(refusal)),
                Message::Hello { .. } | Message::Latched { .. } => {
                    self.refuse(Refusal::Malformed);
                    return Err(ProtocolError::Invalid("the sender spoke as a receiver").into());
                }
            }
        }
        Ok(Received {
            new_pool,
            newest: self.newest,
        })
    }

    /// Tells the sender this end will not read any buffer whose frame is
    /// older than `sequence`, so it may write those again. Latching the
    /// same sequence again sends nothing.
    pub fn latch(&mut self, sequence: u64) -> Result<(), ReceiveError> {
        if sequence <= self.latched {
            return Ok(());
        }
        self.connection
            .send(&Message::Latched { sequence }.encode(), &[])
            .map_err(ReceiveError::Io)?;
        self.latched = sequence;
        Ok(())
    }

    fn refuse(&self, refusal: Refusal) {
        self.connection
            .send(&Message::Refused(refusal).encode(), &[])
            .ok();
    }
}

#[cfg(all(test, target_os = "linux"))]
#[expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test on any error"
)]
mod tests {
    use std::os::fd::OwnedFd;

    use super::*;
    use crate::platform::Listener;
    use crate::protocol::{FOURCC_ABGR8888, PlaneLayout, PoolLayout, VERSION};

    struct FakeSender {
        _dir: tempfile::TempDir,
        _listener: Listener,
        peer: Connection,
    }

    impl FakeSender {
        fn with_receiver() -> (Self, Receiver) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("stage.sock");
            let listener = Listener::bind(&path).unwrap();
            let receiver = Receiver::connect_at(&path, &[7]).unwrap();
            let peer = listener.accept().unwrap().unwrap();
            let fake = Self {
                _dir: dir,
                _listener: listener,
                peer,
            };
            assert_eq!(fake.hear(), Some(Message::Hello { modifiers: vec![7] }));
            (fake, receiver)
        }

        fn say(&self, message: &Message, handles: &[&OwnedFd]) {
            self.peer.send(&message.encode(), handles).unwrap();
        }

        fn say_bytes(&self, bytes: &[u8]) {
            self.peer.send(bytes, &[]).unwrap();
        }

        fn hear(&self) -> Option<Message> {
            let mut buffer = [0; MAX_MESSAGE];
            match self.peer.receive(&mut buffer).unwrap() {
                Datagram::Message(length, _) => Some(Message::decode(&buffer[..length]).unwrap()),
                _ => None,
            }
        }
    }

    fn pool(generation: u32, buffers: u32) -> Message {
        Message::Pool(PoolLayout {
            generation,
            width: 4,
            height: 2,
            fourcc: FOURCC_ABGR8888,
            modifier: 0,
            buffers,
            planes: 1,
            layout: vec![
                PlaneLayout {
                    offset: 0,
                    stride: 16
                };
                buffers as usize
            ],
        })
    }

    fn handle() -> OwnedFd {
        std::fs::File::open("/dev/null").unwrap().into()
    }

    #[test]
    fn the_newest_present_wins_and_stale_pools_are_ignored() {
        let (fake, mut receiver) = FakeSender::with_receiver();
        assert_eq!(receiver.receive().unwrap().newest, None);
        let (a, b) = (handle(), handle());
        fake.say(&pool(1, 2), &[&a, &b]);
        for (buffer, sequence) in [(0, 1), (1, 2)] {
            fake.say(
                &Message::Present {
                    generation: 1,
                    buffer,
                    sequence,
                },
                &[],
            );
        }
        let received = receiver.receive().unwrap();
        assert!(received.new_pool);
        assert_eq!(
            received.newest.map(|f| (f.buffer, f.sequence)),
            Some((1, 2))
        );
        assert_eq!(receiver.pool().unwrap().buffers.len(), 2);

        fake.say(&pool(2, 1), &[&a]);
        // Still queued from the old pool.
        fake.say(
            &Message::Present {
                generation: 1,
                buffer: 1,
                sequence: 3,
            },
            &[],
        );
        fake.say(
            &Message::Present {
                generation: 2,
                buffer: 0,
                sequence: 4,
            },
            &[],
        );
        let received = receiver.receive().unwrap();
        assert!(received.new_pool);
        assert_eq!(
            received.newest.map(|f| (f.generation, f.sequence)),
            Some((2, 4))
        );
    }

    #[test]
    fn latching_tells_the_sender_once() {
        let (fake, mut receiver) = FakeSender::with_receiver();
        receiver.latch(5).unwrap();
        receiver.latch(5).unwrap();
        receiver.latch(3).unwrap();
        assert_eq!(fake.hear(), Some(Message::Latched { sequence: 5 }));
        assert_eq!(fake.hear(), None);
    }

    #[test]
    fn a_sender_of_another_version_is_named_and_told() {
        let (fake, mut receiver) = FakeSender::with_receiver();
        let mut bytes = Message::Present {
            generation: 1,
            buffer: 0,
            sequence: 1,
        }
        .encode();
        bytes[4..6].copy_from_slice(&(VERSION + 1).to_le_bytes());
        fake.say_bytes(&bytes);
        let error = receiver.receive().unwrap_err();
        let text = error.to_string();
        assert!(text.contains(&format!("version {}", VERSION + 1)), "{text}");
        assert!(text.contains(&format!("version {VERSION}")), "{text}");
        assert_eq!(fake.hear(), Some(Message::Refused(Refusal::Version)));
    }

    #[test]
    fn every_bad_message_ends_the_connection_without_panicking() {
        let a = handle();
        let full_pool = pool(1, 1).encode();
        let cases: Vec<(Vec<u8>, Vec<&OwnedFd>, &str)> = vec![
            (
                Message::Present {
                    generation: 1,
                    buffer: 0,
                    sequence: 1,
                }
                .encode(),
                vec![],
                "present before pool",
            ),
            (pool(1, 2).encode(), vec![&a], "pool missing a descriptor"),
            (
                pool(1, 1).encode(),
                vec![&a, &a],
                "pool with a spare descriptor",
            ),
            (
                full_pool[..full_pool.len() - 3].to_vec(),
                vec![&a],
                "truncated pool",
            ),
            (b"garbage".to_vec(), vec![], "garbage"),
            (
                Message::Latched { sequence: 1 }.encode(),
                vec![],
                "a receiver's message",
            ),
        ];
        for (bytes, handles, case) in cases {
            let (fake, mut receiver) = FakeSender::with_receiver();
            fake.peer.send(&bytes, &handles).unwrap();
            assert!(receiver.receive().is_err(), "{case} was accepted");
            assert_eq!(
                fake.hear(),
                Some(Message::Refused(Refusal::Malformed)),
                "{case}"
            );
        }

        for (present, case) in [
            (
                Message::Present {
                    generation: 1,
                    buffer: 1,
                    sequence: 1,
                },
                "a buffer past the pool",
            ),
            (
                Message::Present {
                    generation: 1,
                    buffer: 0,
                    sequence: 1,
                },
                "a repeated sequence",
            ),
        ] {
            let (fake, mut receiver) = FakeSender::with_receiver();
            fake.say(&pool(1, 1), &[&a]);
            fake.say(
                &Message::Present {
                    generation: 1,
                    buffer: 0,
                    sequence: 1,
                },
                &[],
            );
            receiver.receive().unwrap();
            fake.say(&present, &[]);
            assert!(receiver.receive().is_err(), "{case} was accepted");
        }
    }

    #[test]
    fn a_refusal_and_a_departure_are_errors() {
        let (fake, mut receiver) = FakeSender::with_receiver();
        fake.say(&Message::Refused(Refusal::Busy), &[]);
        assert!(matches!(
            receiver.receive(),
            Err(ReceiveError::Refused(Refusal::Busy))
        ));

        let (fake, mut receiver) = FakeSender::with_receiver();
        drop(fake);
        assert!(matches!(receiver.receive(), Err(ReceiveError::Closed)));
    }
}
