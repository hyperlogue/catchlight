//! The sending end: a pool of shared textures and the receivers reading it.

use std::path::Path;
use std::time::Duration;

use crate::holds::{Hold, Holds};
use crate::platform::{Connection, ExportedBuffer, Listener, Received};
use crate::protocol::{
    FOURCC_ABGR8888, MAX_MESSAGE, Message, PlaneLayout, PoolLayout, ProtocolError, Refusal,
};
use crate::{Sharing, Unavailable};

/// Buffers in a pool: one being written, one newest, and room for slow
/// receivers to hold older ones.
const POOL: usize = 4;
/// The most receivers served at once.
const MAX_RECEIVERS: usize = 16;
/// How long a finished frame may take on the GPU before it is given up.
const GPU_TIMEOUT: Duration = Duration::from_secs(2);

/// What [`Sender::send`] did with a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// Nobody is receiving, so nothing was done.
    NoReceiver,
    /// Every buffer may still be in use by a receiver, so the frame was
    /// dropped.
    Dropped,
    /// The frame was copied and announced with this sequence number.
    Presented { sequence: u64 },
    /// The frame could not be shared.
    Failed(Unavailable),
}

#[derive(Debug)]
pub struct Sender {
    sharing: Sharing,
    listener: Listener,
    peers: Vec<Peer>,
    pool: Option<SendPool>,
    holds: Holds,
    generation: u32,
    /// The last pool that could not be made, so it is not retried every
    /// frame.
    failed: Option<(PoolKey, Unavailable)>,
    problem: Option<String>,
    buffer: Box<[u8; MAX_MESSAGE]>,
}

#[derive(Debug)]
struct Peer {
    connection: Connection,
    state: PeerState,
}

#[derive(Debug)]
enum PeerState {
    /// Connected, not yet introduced.
    Greeting,
    Ready {
        /// What it can import; empty when it did not say.
        modifiers: Vec<u64>,
        hold: Hold,
        /// The pool generation it was last sent.
        generation: Option<u32>,
    },
}

#[derive(Debug)]
struct SendPool {
    generation: u32,
    width: u32,
    height: u32,
    modifier: u64,
    buffers: Vec<ExportedBuffer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PoolKey {
    width: u32,
    height: u32,
    candidates: Vec<u64>,
}

impl Sender {
    /// Listens for receivers at [`crate::default_address`].
    pub fn listen(sharing: &Sharing) -> Result<Self, Unavailable> {
        Self::listen_at(sharing, &crate::default_address()?)
    }

    /// Listens for receivers at `address`.
    pub fn listen_at(sharing: &Sharing, address: &Path) -> Result<Self, Unavailable> {
        Ok(Self {
            sharing: sharing.clone(),
            listener: Listener::bind(address)?,
            peers: Vec::new(),
            pool: None,
            holds: Holds::new(POOL),
            generation: 0,
            failed: None,
            problem: None,
            buffer: Box::new([0; MAX_MESSAGE]),
        })
    }

    #[must_use]
    pub fn address(&self) -> &Path {
        self.listener.path()
    }

    /// How many receivers are connected and introduced.
    #[must_use]
    pub fn receivers(&self) -> usize {
        self.peers
            .iter()
            .filter(|peer| matches!(peer.state, PeerState::Ready { .. }))
            .count()
    }

    /// The last thing that went wrong with a receiver, for the person
    /// running the sender.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Takes in new receivers and their replies, without sending a frame.
    pub fn listen_once(&mut self) {
        self.accept();
        self.read_peers();
    }

    /// Shares `frame`, an `Rgba8Unorm` or `Rgba8UnormSrgb` texture of the
    /// sender's device that allows copying from, if anybody is receiving.
    /// Never waits on a receiver; waits for the GPU to finish the copy, so
    /// a receiver never reads a buffer still being written.
    pub fn send(&mut self, queue: &wgpu::Queue, frame: &wgpu::Texture) -> Sent {
        self.listen_once();
        if self.receivers() == 0 {
            return Sent::NoReceiver;
        }
        if frame.format().remove_srgb_suffix() != wgpu::TextureFormat::Rgba8Unorm {
            return Sent::Failed(Unavailable::new("only RGBA8 frames can be shared"));
        }
        if let Err(why) = self.ensure_pool(frame.width(), frame.height()) {
            return Sent::Failed(why);
        }
        self.offer_pool();
        let Some(pool) = &self.pool else {
            return Sent::Failed(Unavailable::new("no pool to share through"));
        };
        let holds = self.peers.iter().filter_map(|peer| match &peer.state {
            PeerState::Ready { hold, .. } => Some(hold),
            PeerState::Greeting => None,
        });
        let Some(index) = self.holds.free(holds) else {
            return Sent::Dropped;
        };
        let Some(buffer) = pool.buffers.get(index) else {
            return Sent::Failed(Unavailable::new("the pool lost a buffer"));
        };

        let exporter = &self.sharing.0;
        let device = exporter.device();
        let take_back = exporter.take_back(&buffer.texture);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame share copy"),
        });
        encoder.copy_texture_to_texture(
            frame.as_image_copy(),
            buffer.texture.as_image_copy(),
            frame.size(),
        );
        let hand_over = exporter.hand_over(&buffer.texture);
        let submitted = queue.submit([take_back, encoder.finish(), hand_over]);
        if let Err(error) = device.poll(wgpu::PollType::Wait {
            submission_index: Some(submitted),
            timeout: Some(GPU_TIMEOUT),
        }) {
            return Sent::Failed(Unavailable::new(format!(
                "the GPU did not finish a shared frame: {error}"
            )));
        }

        let Some(sequence) = self.holds.present(index) else {
            return Sent::Failed(Unavailable::new("the pool lost a buffer"));
        };
        let present = Message::Present {
            generation: pool.generation,
            buffer: index as u32,
            sequence,
        }
        .encode();
        let mut gone = Vec::new();
        for (slot, peer) in self.peers.iter().enumerate() {
            if matches!(peer.state, PeerState::Ready { .. })
                && let Err(error) = peer.connection.send(&present, &[])
            {
                gone.push((slot, format!("an OBS source stopped reading: {error}")));
            }
        }
        self.drop_peers(gone);
        Sent::Presented { sequence }
    }

    fn accept(&mut self) {
        loop {
            match self.listener.accept() {
                Ok(Some(connection)) => {
                    if self.peers.len() >= MAX_RECEIVERS {
                        connection
                            .send(&Message::Refused(Refusal::Busy).encode(), &[])
                            .ok();
                        self.problem = Some(format!(
                            "turned away an OBS source: already sending to {MAX_RECEIVERS}"
                        ));
                    } else {
                        self.peers.push(Peer {
                            connection,
                            state: PeerState::Greeting,
                        });
                    }
                }
                Ok(None) => return,
                Err(error) => {
                    self.problem = Some(format!("could not take an OBS source: {error}"));
                    return;
                }
            }
        }
    }

    fn read_peers(&mut self) {
        let mut gone = Vec::new();
        for (slot, peer) in self.peers.iter_mut().enumerate() {
            if let Err(why) = read_peer(peer, &self.holds, &mut self.buffer) {
                gone.push((slot, why));
            }
        }
        self.drop_peers(gone);
    }

    /// Forgets the peers in `gone`, with what to tell the person about the
    /// last of them. A forgotten peer holds no buffers.
    fn drop_peers(&mut self, gone: Vec<(usize, String)>) {
        for (slot, why) in gone.into_iter().rev() {
            if slot < self.peers.len() {
                self.peers.swap_remove(slot);
            }
            if !why.is_empty() {
                self.problem = Some(why);
            }
        }
    }

    /// Makes sure the pool fits a `width` x `height` frame and every
    /// receiver can import it.
    fn ensure_pool(&mut self, width: u32, height: u32) -> Result<(), Unavailable> {
        let wanted: Vec<&[u64]> = self
            .peers
            .iter()
            .filter_map(|peer| match &peer.state {
                PeerState::Ready { modifiers, .. } if !modifiers.is_empty() => {
                    Some(modifiers.as_slice())
                }
                _ => None,
            })
            .collect();
        let acceptable = |modifier: u64| wanted.iter().all(|list| list.contains(&modifier));
        if let Some(pool) = &self.pool
            && (pool.width, pool.height) == (width, height)
            && acceptable(pool.modifier)
        {
            return Ok(());
        }
        let exporter = &self.sharing.0;
        let own = exporter.modifiers(width, height);
        if own.is_empty() {
            return Err(Unavailable::new(format!(
                "this GPU cannot share a {width}x{height} frame"
            )));
        }
        let candidates: Vec<u64> = own
            .into_iter()
            .filter(|&modifier| acceptable(modifier))
            .collect();
        let key = PoolKey {
            width,
            height,
            candidates: candidates.clone(),
        };
        if let Some((failed, why)) = &self.failed
            && *failed == key
        {
            return Err(why.clone());
        }
        let made = make_pool(exporter, width, height, &candidates);
        match made {
            Ok((buffers, modifier)) => {
                self.generation = self.generation.wrapping_add(1);
                self.holds.replace_pool(buffers.len());
                self.pool = Some(SendPool {
                    generation: self.generation,
                    width,
                    height,
                    modifier,
                    buffers,
                });
                self.failed = None;
                Ok(())
            }
            Err(why) => {
                self.problem = Some(why.to_string());
                self.failed = Some((key, why.clone()));
                Err(why)
            }
        }
    }

    /// Sends the current pool to every receiver that has not had it.
    fn offer_pool(&mut self) {
        let Some(pool) = &self.pool else {
            return;
        };
        let layout = PoolLayout {
            generation: pool.generation,
            width: pool.width,
            height: pool.height,
            fourcc: FOURCC_ABGR8888,
            modifier: pool.modifier,
            buffers: pool.buffers.len() as u32,
            planes: 1,
            layout: pool
                .buffers
                .iter()
                .map(|buffer| PlaneLayout {
                    offset: buffer.offset,
                    stride: buffer.stride,
                })
                .collect(),
        };
        let message = Message::Pool(layout).encode();
        let handles: Vec<_> = pool.buffers.iter().map(|buffer| &buffer.handle).collect();
        let mut gone = Vec::new();
        for (slot, peer) in self.peers.iter_mut().enumerate() {
            if let PeerState::Ready { generation, .. } = &mut peer.state
                && *generation != Some(pool.generation)
            {
                match peer.connection.send(&message, &handles) {
                    Ok(()) => *generation = Some(pool.generation),
                    Err(error) => {
                        gone.push((slot, format!("could not reach an OBS source: {error}")));
                    }
                }
            }
        }
        self.drop_peers(gone);
    }
}

fn make_pool(
    exporter: &crate::platform::Exporter,
    width: u32,
    height: u32,
    candidates: &[u64],
) -> Result<(Vec<ExportedBuffer>, u64), Unavailable> {
    if candidates.is_empty() {
        return Err(Unavailable::new(
            "OBS cannot import any buffer layout this GPU can make",
        ));
    }
    let first = exporter.export(width, height, candidates)?;
    let modifier = first.modifier;
    let mut buffers = vec![first];
    // The rest are pinned to the first one's layout, so one modifier
    // describes the whole pool.
    for _ in 1..POOL {
        let buffer = exporter.export(width, height, &[modifier])?;
        if buffer.modifier != modifier {
            return Err(Unavailable::new(
                "the GPU laid out a pool's buffers differently",
            ));
        }
        buffers.push(buffer);
    }
    Ok((buffers, modifier))
}

/// Reads everything `peer` has sent. An error is why it must go.
fn read_peer(peer: &mut Peer, holds: &Holds, buffer: &mut [u8; MAX_MESSAGE]) -> Result<(), String> {
    loop {
        let (length, handles) = match peer.connection.receive(buffer) {
            Ok(Received::Message(length, handles)) => (length, handles),
            Ok(Received::Nothing) => return Ok(()),
            // Leaving is not a problem worth reporting.
            Ok(Received::Closed) => return Err(String::new()),
            Err(error) => return Err(format!("lost an OBS source: {error}")),
        };
        let refuse = |peer: &Peer, refusal: Refusal| {
            peer.connection
                .send(&Message::Refused(refusal).encode(), &[])
                .ok();
        };
        if !handles.is_empty() {
            refuse(peer, Refusal::Malformed);
            return Err("an OBS source sent file descriptors, which it never should".into());
        }
        let message = match Message::decode(buffer.get(..length).unwrap_or_default()) {
            Ok(message) => message,
            Err(error @ ProtocolError::Version { .. }) => {
                refuse(peer, Refusal::Version);
                return Err(format!("turned away an OBS source: {error}"));
            }
            Err(error) => {
                refuse(peer, Refusal::Malformed);
                return Err(format!("turned away an OBS source: {error}"));
            }
        };
        match (&mut peer.state, message) {
            (PeerState::Greeting, Message::Hello { modifiers }) => {
                peer.state = PeerState::Ready {
                    modifiers,
                    hold: holds.join(),
                    generation: None,
                };
            }
            (PeerState::Ready { hold, .. }, Message::Latched { sequence }) => {
                if let Err(error) = holds.latch(hold, sequence) {
                    refuse(peer, Refusal::Malformed);
                    return Err(format!("turned away an OBS source: {error}"));
                }
            }
            (_, message) => {
                refuse(peer, Refusal::Malformed);
                return Err(format!(
                    "turned away an OBS source that sent {message:?} out of turn"
                ));
            }
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test on any error"
)]
mod tests {
    use super::*;
    use crate::platform::testing::{address, handle};
    use crate::protocol::VERSION;

    /// A peer as the sender sees it, and the receiving end of its socket.
    fn peer() -> (tempfile::TempDir, Listener, Peer, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = address(dir.path());
        let listener = Listener::bind(&path).unwrap();
        let client = Connection::connect(&path).unwrap();
        let connection = listener.accept().unwrap().unwrap();
        let peer = Peer {
            connection,
            state: PeerState::Greeting,
        };
        (dir, listener, peer, client)
    }

    fn reply(client: &Connection) -> Option<Message> {
        let mut buffer = [0; MAX_MESSAGE];
        match client.receive(&mut buffer).unwrap() {
            Received::Message(length, _) => Message::decode(&buffer[..length]).ok(),
            _ => None,
        }
    }

    fn read(peer: &mut Peer, holds: &Holds) -> Result<(), String> {
        read_peer(peer, holds, &mut [0; MAX_MESSAGE])
    }

    #[test]
    fn a_hello_introduces_a_receiver_holding_nothing() {
        let (_dir, _listener, mut peer, client) = peer();
        let holds = Holds::new(POOL);
        client
            .send(
                &Message::Hello {
                    modifiers: vec![1, 2],
                }
                .encode(),
                &[],
            )
            .unwrap();
        read(&mut peer, &holds).unwrap();
        let PeerState::Ready {
            modifiers,
            hold,
            generation,
        } = &peer.state
        else {
            panic!("still greeting");
        };
        assert_eq!(modifiers, &[1, 2]);
        assert_eq!(*generation, None);
        assert!(holds.free([hold]).is_some());
    }

    #[test]
    fn another_version_is_refused_and_named() {
        let (_dir, _listener, mut peer, client) = peer();
        let mut hello = Message::Hello { modifiers: vec![] }.encode();
        hello[4..6].copy_from_slice(&(VERSION + 1).to_le_bytes());
        client.send(&hello, &[]).unwrap();
        let why = read(&mut peer, &Holds::new(POOL)).unwrap_err();
        assert!(why.contains(&format!("version {}", VERSION + 1)), "{why}");
        assert_eq!(reply(&client), Some(Message::Refused(Refusal::Version)));
    }

    #[test]
    fn anything_out_of_turn_or_malformed_is_refused() {
        let hello = Message::Hello { modifiers: vec![] }.encode();
        let file = handle();
        let cases: Vec<(Vec<Vec<u8>>, bool, &str)> = vec![
            (
                vec![hello[..hello.len() - 1].to_vec()],
                false,
                "a truncated hello",
            ),
            (vec![hello[..3].to_vec()], false, "a stub of a header"),
            (vec![b"0123456789abcdef".to_vec()], false, "garbage"),
            (
                vec![Message::Latched { sequence: 1 }.encode()],
                false,
                "a latch before hello",
            ),
            (vec![hello.clone(), hello.clone()], false, "a second hello"),
            (
                vec![hello.clone(), Message::Latched { sequence: 1 }.encode()],
                false,
                "a latch of a frame never sent",
            ),
            (
                vec![
                    Message::Present {
                        generation: 1,
                        buffer: 0,
                        sequence: 1,
                    }
                    .encode(),
                ],
                false,
                "a sender's message",
            ),
            (vec![hello.clone()], true, "descriptors from a receiver"),
        ];
        for (messages, with_handle, case) in cases {
            let (_dir, _listener, mut peer, client) = peer();
            for message in &messages {
                let handles = if with_handle { vec![&file] } else { vec![] };
                client.send(message, &handles).unwrap();
            }
            assert!(
                read(&mut peer, &Holds::new(POOL)).is_err(),
                "{case} was accepted"
            );
            assert_eq!(
                reply(&client),
                Some(Message::Refused(Refusal::Malformed)),
                "{case}"
            );
        }
    }

    #[test]
    fn a_receiver_that_leaves_is_dropped_quietly() {
        let (_dir, _listener, mut peer, client) = peer();
        drop(client);
        assert_eq!(read(&mut peer, &Holds::new(POOL)), Err(String::new()));
    }
}
