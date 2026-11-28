//! The wire protocol between a sender and its receivers.
//!
//! Every message is one datagram: a 12-byte header (magic, protocol
//! version, kind, body length), then a body whose layout is fixed by its
//! kind. All integers are little-endian. The magic and version come first
//! in every version of the protocol, so two ends that disagree on the
//! version can still tell each other so.
//!
//! Everything decoded here comes from another process and is checked
//! before it is believed: lengths, counts and formats are bounded, and no
//! field read from the wire is used as an index without a check.

use thiserror::Error;

pub const MAGIC: [u8; 4] = *b"CLFS";
pub const VERSION: u16 = 1;

/// The most buffers a pool may hold.
pub const MAX_BUFFERS: usize = 4;
/// The most memory planes one buffer may have.
pub const MAX_PLANES: usize = 4;
/// The most modifiers a receiver may list.
pub const MAX_MODIFIERS: usize = 64;
/// The largest frame side, in pixels.
pub const MAX_SIDE: u32 = 16384;

/// R, G, B, A bytes in memory order: DRM's little-endian `ABGR8888`.
pub const FOURCC_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
pub const MODIFIER_LINEAR: u64 = 0;

const HEADER: usize = 12;
const HELLO_BODY: usize = 8 + MAX_MODIFIERS * 8;
const LATCHED_BODY: usize = 8;
const POOL_BODY: usize = 32 + MAX_BUFFERS * MAX_PLANES * 8;
const PRESENT_BODY: usize = 16;
const REFUSED_BODY: usize = 4;

/// A buffer large enough for any message of this version.
pub const MAX_MESSAGE: usize = HEADER + HELLO_BODY;

const KIND_HELLO: u16 = 1;
const KIND_LATCHED: u16 = 2;
const KIND_POOL: u16 = 3;
const KIND_PRESENT: u16 = 4;
const KIND_REFUSED: u16 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// A receiver's first message: the modifiers it can import, best
    /// first. Empty means it did not say.
    Hello {
        modifiers: Vec<u64>,
    },
    /// The receiver will not read any buffer whose present is older than
    /// `sequence`.
    Latched {
        sequence: u64,
    },
    /// A new pool, replacing any earlier one. Its file descriptors travel
    /// with the message, buffer by buffer, plane by plane.
    Pool(PoolLayout),
    /// `buffer` of pool `generation` holds a finished frame.
    Present {
        generation: u32,
        buffer: u32,
        sequence: u64,
    },
    Refused(Refusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolLayout {
    pub generation: u32,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub buffers: u32,
    pub planes: u32,
    /// `buffers * planes` entries, buffer-major.
    pub layout: Vec<PlaneLayout>,
}

impl PoolLayout {
    /// How many file descriptors travel with this pool.
    #[must_use]
    pub const fn handle_count(&self) -> usize {
        self.buffers as usize * self.planes as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneLayout {
    pub offset: u32,
    pub stride: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The sender already serves as many receivers as it will.
    Busy,
    /// The peer sent something this end could not accept.
    Malformed,
    /// The peer speaks a different protocol version; the refusing end's
    /// own version is in the header.
    Version,
    /// The sender cannot share frames: its GPU cannot make a buffer the
    /// receiver can import.
    Unsupported,
}

impl Refusal {
    const fn code(self) -> u32 {
        match self {
            Self::Busy => 1,
            Self::Malformed => 2,
            Self::Version => 3,
            Self::Unsupported => 4,
        }
    }

    const fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::Busy),
            2 => Some(Self::Malformed),
            3 => Some(Self::Version),
            4 => Some(Self::Unsupported),
            _ => None,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "it is already sending to as many sources as it can",
            Self::Malformed => "it could not understand this end",
            Self::Version => "it speaks a different version of the protocol",
            Self::Unsupported => "its GPU cannot make a buffer this end can import",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("a message of {0} bytes is too short to have a header")]
    Short(usize),
    #[error("the peer is not speaking Catchlight's frame-share protocol")]
    Magic,
    #[error(
        "the peer speaks frame-share protocol version {peer} and this end speaks version {VERSION}; update the older of Catchlight Stage and the Catchlight OBS plugin"
    )]
    Version { peer: u16 },
    #[error("unknown message kind {0}")]
    Kind(u16),
    #[error("message kind {kind} carries {length} bytes where {expected} were expected")]
    Length {
        kind: u16,
        length: usize,
        expected: usize,
    },
    #[error("{0}")]
    Invalid(&'static str),
}

impl Message {
    /// The message as one datagram.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAX_MESSAGE);
        let (kind, body) = match self {
            Self::Hello { .. } => (KIND_HELLO, HELLO_BODY),
            Self::Latched { .. } => (KIND_LATCHED, LATCHED_BODY),
            Self::Pool(_) => (KIND_POOL, POOL_BODY),
            Self::Present { .. } => (KIND_PRESENT, PRESENT_BODY),
            Self::Refused(_) => (KIND_REFUSED, REFUSED_BODY),
        };
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(body as u32).to_le_bytes());
        match self {
            Self::Hello { modifiers } => {
                let listed = &modifiers[..modifiers.len().min(MAX_MODIFIERS)];
                out.extend_from_slice(&(listed.len() as u32).to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                for slot in 0..MAX_MODIFIERS {
                    let modifier = listed.get(slot).copied().unwrap_or_default();
                    out.extend_from_slice(&modifier.to_le_bytes());
                }
            }
            Self::Latched { sequence } => out.extend_from_slice(&sequence.to_le_bytes()),
            Self::Pool(pool) => {
                for field in [
                    pool.generation,
                    pool.width,
                    pool.height,
                    pool.fourcc,
                    pool.buffers,
                    pool.planes,
                ] {
                    out.extend_from_slice(&field.to_le_bytes());
                }
                out.extend_from_slice(&pool.modifier.to_le_bytes());
                for slot in 0..MAX_BUFFERS * MAX_PLANES {
                    let plane = pool.layout.get(slot).copied().unwrap_or(PlaneLayout {
                        offset: 0,
                        stride: 0,
                    });
                    out.extend_from_slice(&plane.offset.to_le_bytes());
                    out.extend_from_slice(&plane.stride.to_le_bytes());
                }
            }
            Self::Present {
                generation,
                buffer,
                sequence,
            } => {
                out.extend_from_slice(&generation.to_le_bytes());
                out.extend_from_slice(&buffer.to_le_bytes());
                out.extend_from_slice(&sequence.to_le_bytes());
            }
            Self::Refused(refusal) => out.extend_from_slice(&refusal.code().to_le_bytes()),
        }
        out
    }

    /// Reads one datagram from an untrusted peer.
    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        let mut header = Reader(bytes);
        let (Some(magic), Some(version), Some(kind), Some(length)) = (
            header.bytes::<4>(),
            header.u16(),
            header.u16(),
            header.u32(),
        ) else {
            return Err(ProtocolError::Short(bytes.len()));
        };
        if magic != MAGIC {
            return Err(ProtocolError::Magic);
        }
        if version != VERSION {
            return Err(ProtocolError::Version { peer: version });
        }
        let expected = match kind {
            KIND_HELLO => HELLO_BODY,
            KIND_LATCHED => LATCHED_BODY,
            KIND_POOL => POOL_BODY,
            KIND_PRESENT => PRESENT_BODY,
            KIND_REFUSED => REFUSED_BODY,
            other => return Err(ProtocolError::Kind(other)),
        };
        let body = header.0;
        if length as usize != expected || body.len() != expected {
            return Err(ProtocolError::Length {
                kind,
                length: body.len(),
                expected,
            });
        }
        let mut body = Reader(body);
        let short = ProtocolError::Invalid("message ended early");
        match kind {
            KIND_HELLO => {
                let count = body.u32().ok_or_else(|| short.clone())? as usize;
                body.u32().ok_or_else(|| short.clone())?;
                if count > MAX_MODIFIERS {
                    return Err(ProtocolError::Invalid("too many modifiers"));
                }
                let mut modifiers = Vec::with_capacity(count);
                for _ in 0..count {
                    modifiers.push(body.u64().ok_or_else(|| short.clone())?);
                }
                Ok(Self::Hello { modifiers })
            }
            KIND_LATCHED => Ok(Self::Latched {
                sequence: body.u64().ok_or(short)?,
            }),
            KIND_POOL => decode_pool(&mut body).map(Self::Pool),
            KIND_PRESENT => {
                let (Some(generation), Some(buffer), Some(sequence)) =
                    (body.u32(), body.u32(), body.u64())
                else {
                    return Err(short);
                };
                if buffer as usize >= MAX_BUFFERS {
                    return Err(ProtocolError::Invalid(
                        "present names a buffer out of range",
                    ));
                }
                if sequence == 0 {
                    return Err(ProtocolError::Invalid("present carries sequence zero"));
                }
                Ok(Self::Present {
                    generation,
                    buffer,
                    sequence,
                })
            }
            KIND_REFUSED => {
                let code = body.u32().ok_or(short)?;
                Refusal::from_code(code)
                    .map(Self::Refused)
                    .ok_or(ProtocolError::Invalid("unknown refusal"))
            }
            other => Err(ProtocolError::Kind(other)),
        }
    }
}

fn decode_pool(body: &mut Reader<'_>) -> Result<PoolLayout, ProtocolError> {
    let short = ProtocolError::Invalid("pool ended early");
    let mut fields = [0u32; 6];
    for field in &mut fields {
        *field = body.u32().ok_or_else(|| short.clone())?;
    }
    let [generation, width, height, fourcc, buffers, planes] = fields;
    let modifier = body.u64().ok_or_else(|| short.clone())?;
    if !(1..=MAX_BUFFERS as u32).contains(&buffers) {
        return Err(ProtocolError::Invalid("pool buffer count out of range"));
    }
    if !(1..=MAX_PLANES as u32).contains(&planes) {
        return Err(ProtocolError::Invalid("pool plane count out of range"));
    }
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(ProtocolError::Invalid("pool size out of range"));
    }
    if fourcc != FOURCC_ABGR8888 {
        return Err(ProtocolError::Invalid("pool format is not ABGR8888"));
    }
    let used = buffers as usize * planes as usize;
    let mut layout = Vec::with_capacity(used);
    for slot in 0..MAX_BUFFERS * MAX_PLANES {
        let (Some(offset), Some(stride)) = (body.u32(), body.u32()) else {
            return Err(short);
        };
        if slot < used {
            if stride == 0 {
                return Err(ProtocolError::Invalid("pool plane has no stride"));
            }
            layout.push(PlaneLayout { offset, stride });
        }
    }
    Ok(PoolLayout {
        generation,
        width,
        height,
        fourcc,
        modifier,
        buffers,
        planes,
        layout,
    })
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.bytes().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes().map(u64::from_le_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> PoolLayout {
        PoolLayout {
            generation: 3,
            width: 1920,
            height: 1080,
            fourcc: FOURCC_ABGR8888,
            modifier: 0x0300_0000_0060_6014,
            buffers: 4,
            planes: 1,
            layout: (0..4)
                .map(|i| PlaneLayout {
                    offset: i * 16,
                    stride: 7680,
                })
                .collect(),
        }
    }

    #[test]
    fn every_message_survives_the_wire() {
        for message in [
            Message::Hello {
                modifiers: vec![MODIFIER_LINEAR, 0x0300_0000_0060_6014],
            },
            Message::Hello { modifiers: vec![] },
            Message::Latched { sequence: 41 },
            Message::Pool(pool()),
            Message::Present {
                generation: 3,
                buffer: 2,
                sequence: 42,
            },
            Message::Refused(Refusal::Busy),
            Message::Refused(Refusal::Version),
        ] {
            let bytes = message.encode();
            assert!(bytes.len() <= MAX_MESSAGE);
            assert_eq!(Message::decode(&bytes), Ok(message));
        }
    }

    #[test]
    fn another_version_is_named_rather_than_misread() {
        let mut bytes = Message::Latched { sequence: 7 }.encode();
        bytes[4..6].copy_from_slice(&(VERSION + 1).to_le_bytes());
        let error = Message::decode(&bytes).unwrap_err();
        assert_eq!(error, ProtocolError::Version { peer: VERSION + 1 });
        assert!(error.to_string().contains(&(VERSION + 1).to_string()));
    }

    #[test]
    fn every_truncation_is_refused() {
        for message in [
            Message::Pool(pool()),
            Message::Hello {
                modifiers: vec![1, 2, 3],
            },
            Message::Present {
                generation: 1,
                buffer: 0,
                sequence: 1,
            },
        ] {
            let bytes = message.encode();
            for len in 0..bytes.len() {
                assert!(Message::decode(&bytes[..len]).is_err(), "{len} bytes");
            }
            let mut longer = bytes.clone();
            longer.push(0);
            assert!(Message::decode(&longer).is_err());
        }
    }

    #[test]
    fn foreign_bytes_are_refused() {
        assert_eq!(
            Message::decode(b"GET / HTTP/1.1\r\n"),
            Err(ProtocolError::Magic)
        );
        let mut unknown = Message::Latched { sequence: 1 }.encode();
        unknown[6..8].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(Message::decode(&unknown), Err(ProtocolError::Kind(99)));
    }

    #[test]
    fn out_of_range_fields_are_refused() {
        let patch = |offset: usize, value: u32| {
            let mut bytes = Message::Pool(pool()).encode();
            bytes[HEADER + offset..HEADER + offset + 4].copy_from_slice(&value.to_le_bytes());
            Message::decode(&bytes)
        };
        // Width, height, fourcc, buffer count, plane count.
        assert!(patch(4, 0).is_err());
        assert!(patch(8, MAX_SIDE + 1).is_err());
        assert!(patch(12, u32::from_le_bytes(*b"XR24")).is_err());
        assert!(patch(16, 0).is_err());
        assert!(patch(16, MAX_BUFFERS as u32 + 1).is_err());
        assert!(patch(20, MAX_PLANES as u32 + 1).is_err());
        // The first plane's stride.
        assert!(patch(36, 0).is_err());

        let mut present = Message::Present {
            generation: 1,
            buffer: 0,
            sequence: 1,
        }
        .encode();
        present[HEADER + 4..HEADER + 8].copy_from_slice(&(MAX_BUFFERS as u32).to_le_bytes());
        assert!(Message::decode(&present).is_err());

        let mut hello = Message::Hello { modifiers: vec![] }.encode();
        hello[HEADER..HEADER + 4].copy_from_slice(&(MAX_MODIFIERS as u32 + 1).to_le_bytes());
        assert!(Message::decode(&hello).is_err());
    }
}
