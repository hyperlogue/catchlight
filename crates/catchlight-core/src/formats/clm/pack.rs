//! The structure section of a complete `.clm`: its CBOR with the floats moved
//! out, then deflated.
//!
//! A structure is mostly arrays of `x, y` floats, whose raw bytes give deflate
//! little to match. The differences between neighbours, grouped by byte
//! significance, deflate to a little over half of that.
//!
//! All fields are little-endian:
//!
//! ```text
//! u32 cbor_len | u32 skeleton_len | zlib stream of cbor_len bytes:
//!     skeleton | f16 lane 0 | f16 lane 1 | f32 lane 0 | f32 lane 1
//! ```
//!
//! - The skeleton is the CBOR without the payload of any f16 or f32. Their
//!   head bytes stay, so it says where each payload goes back.
//! - A float's lane is the parity of its position in its run of consecutive
//!   f16 and f32 items, which separates x from y.
//! - A lane holds the difference of each float from the one before it of the
//!   same width and lane, across runs. It stores the first byte of every
//!   difference, then the second of every one, most significant first.

use fdeflate::BoundedDecompressionError;

use super::{CBOR_BYTES, CBOR_TEXT, ClmError, SECTION_PACKED_STRUCTURE, cbor_head, cbor_string};
use crate::formats::container;
use crate::load_budget::{LoadBudget, LoadResource};

const F16: u8 = 0xf9;
const F32: u8 = 0xfa;

const NOT_CBOR: ClmError = ClmError::PackedStructure("the structure is not well-formed CBOR");
const WRONG_LENGTH: ClmError =
    ClmError::PackedStructure("it does not inflate to the length it states");

pub(super) fn pack(cbor: &[u8]) -> Result<Vec<u8>, ClmError> {
    let cbor_len = container::check_section_len(SECTION_PACKED_STRUCTURE, cbor.len() as u64)?;

    let mut plain = Vec::with_capacity(cbor.len());
    let mut halves = [const { DeltaLane::<2>::new() }; 2];
    let mut singles = [const { DeltaLane::<4>::new() }; 2];
    let mut items = Items::new(cbor);
    while let Some(item) = items.advance()? {
        match item {
            Item::F16(lane) => {
                plain.push(F16);
                halves[lane].push(items.payload()?);
            }
            Item::F32(lane) => {
                plain.push(F32);
                singles[lane].push(items.payload()?);
            }
            Item::Other(bytes) => plain.extend_from_slice(bytes),
        }
    }
    // Fits: no longer than the CBOR.
    let skeleton_len = plain.len() as u32;
    for lane in &halves {
        lane.write_planes(&mut plain);
    }
    for lane in &singles {
        lane.write_planes(&mut plain);
    }

    let stream = miniz_oxide::deflate::compress_to_vec_zlib(&plain, 6);
    let mut section = Vec::with_capacity(8 + stream.len());
    section.extend_from_slice(&cbor_len.to_le_bytes());
    section.extend_from_slice(&skeleton_len.to_le_bytes());
    section.extend_from_slice(&stream);
    Ok(section)
}

/// Charges the CBOR's length before inflating anything.
pub(super) fn unpack(section: &[u8], budget: &mut LoadBudget) -> Result<Vec<u8>, ClmError> {
    let header = section.split_first_chunk::<4>().and_then(|(cbor, rest)| {
        let (skeleton, stream) = rest.split_first_chunk::<4>()?;
        Some((
            u32::from_le_bytes(*cbor),
            u32::from_le_bytes(*skeleton) as usize,
            stream,
        ))
    });
    let (cbor_len, skeleton_len, stream) =
        header.ok_or(ClmError::PackedStructure("the section is cut short"))?;
    budget.charge(LoadResource::StructureBytes, u64::from(cbor_len))?;
    let cbor_len = cbor_len as usize;

    // One byte over, because the inflater stops at a full buffer without
    // reading the end of the stream.
    let plain = fdeflate::decompress_to_vec_bounded(stream, cbor_len.saturating_add(1)).map_err(
        |error| match error {
            BoundedDecompressionError::OutputTooLarge { .. } => WRONG_LENGTH,
            BoundedDecompressionError::DecompressionError { .. } => {
                ClmError::PackedStructure("the compressed data is damaged")
            }
        },
    )?;
    if plain.len() != cbor_len {
        return Err(WRONG_LENGTH);
    }
    let (skeleton, planes) =
        plain
            .split_at_checked(skeleton_len)
            .ok_or(ClmError::PackedStructure(
                "its skeleton is longer than the whole",
            ))?;

    let (mut half_counts, mut single_counts) = ([0; 2], [0; 2]);
    let mut items = Items::new(skeleton);
    while let Some(item) = items.advance()? {
        match item {
            Item::F16(lane) => half_counts[lane] += 1,
            Item::F32(lane) => single_counts[lane] += 1,
            Item::Other(_) => {}
        }
    }
    let floats_len = 2 * half_counts.iter().sum::<u64>() + 4 * single_counts.iter().sum::<u64>();
    if floats_len != planes.len() as u64 {
        return Err(ClmError::PackedStructure(
            "it does not hold the floats it names",
        ));
    }

    let mut rest = planes;
    let mut halves = half_counts.map(|count| PlaneLane::<2>::take(&mut rest, count as usize));
    let mut singles = single_counts.map(|count| PlaneLane::<4>::take(&mut rest, count as usize));
    let mut cbor = Vec::with_capacity(cbor_len);
    let mut items = Items::new(skeleton);
    while let Some(item) = items.advance()? {
        match item {
            Item::F16(lane) => {
                cbor.push(F16);
                halves[lane].write_next(&mut cbor);
            }
            Item::F32(lane) => {
                cbor.push(F32);
                singles[lane].write_next(&mut cbor);
            }
            Item::Other(bytes) => cbor.extend_from_slice(bytes),
        }
    }
    Ok(cbor)
}

enum Item<'a> {
    /// Its lane.
    F16(usize),
    F32(usize),
    /// Head, argument and any string payload.
    Other(&'a [u8]),
}

/// Reads CBOR as a flat run of items, ignoring how they nest. A float yields
/// its head alone: in CBOR its [`Items::payload`] must be read next, and in a
/// skeleton there is none.
struct Items<'a> {
    rest: &'a [u8],
    run: usize,
}

impl<'a> Items<'a> {
    const fn new(cbor: &'a [u8]) -> Self {
        Self { rest: cbor, run: 0 }
    }

    fn advance(&mut self) -> Result<Option<Item<'a>>, ClmError> {
        let Some((&head, after)) = self.rest.split_first() else {
            return Ok(None);
        };
        let lane = self.run % 2;
        let item = match head {
            F16 => Item::F16(lane),
            F32 => Item::F32(lane),
            _ => {
                let (item, after) = split_item(self.rest).ok_or(NOT_CBOR)?;
                self.rest = after;
                self.run = 0;
                return Ok(Some(Item::Other(item)));
            }
        };
        self.rest = after;
        self.run += 1;
        Ok(Some(item))
    }

    fn payload<const WIDTH: usize>(&mut self) -> Result<[u8; WIDTH], ClmError> {
        let (payload, after) = self.rest.split_first_chunk().ok_or(NOT_CBOR)?;
        self.rest = after;
        Ok(*payload)
    }
}

fn split_item(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&head, after_head) = data.split_first()?;
    let after = match head >> 5 {
        // An indefinite length or a break.
        _ if head & 0x1f == 31 => after_head,
        major @ (CBOR_BYTES | CBOR_TEXT) => cbor_string(data, major)?.1,
        major => cbor_head(data, major)?.1,
    };
    Some(data.split_at(data.len() - after.len()))
}

/// Turns the bits of floats `WIDTH` bytes wide into differences and back. Both
/// ways are one-to-one on bit patterns, so NaNs and -0.0 survive.
struct Delta<const WIDTH: usize> {
    previous: u32,
}

impl<const WIDTH: usize> Delta<WIDTH> {
    const SIGN: u32 = 1 << (8 * WIDTH - 1);
    const MASK: u32 = u32::MAX >> (32 - 8 * WIDTH);

    /// The first float is taken against 0.0.
    const fn new() -> Self {
        Self {
            previous: Self::SIGN,
        }
    }

    const fn encode(&mut self, bits: u32) -> u32 {
        // Integers in the order of the floats, so that near floats differ
        // little even across zero.
        let ordered = if bits & Self::SIGN == 0 {
            bits | Self::SIGN
        } else {
            !bits & Self::MASK
        };
        let difference = ordered.wrapping_sub(self.previous) & Self::MASK;
        self.previous = ordered;
        // Zigzag, so that a small negative difference has zero high bytes too.
        let sign = if difference & Self::SIGN == 0 {
            0
        } else {
            Self::MASK
        };
        ((difference << 1) & Self::MASK) ^ sign
    }

    const fn decode(&mut self, coded: u32) -> u32 {
        let sign = if coded & 1 == 0 { 0 } else { Self::MASK };
        let difference = (coded >> 1) ^ sign;
        let ordered = self.previous.wrapping_add(difference) & Self::MASK;
        self.previous = ordered;
        if ordered & Self::SIGN == 0 {
            !ordered & Self::MASK
        } else {
            ordered ^ Self::SIGN
        }
    }
}

struct DeltaLane<const WIDTH: usize> {
    delta: Delta<WIDTH>,
    differences: Vec<u32>,
}

impl<const WIDTH: usize> DeltaLane<WIDTH> {
    const fn new() -> Self {
        Self {
            delta: Delta::new(),
            differences: Vec::new(),
        }
    }

    fn push(&mut self, float: [u8; WIDTH]) {
        let mut bits = [0; 4];
        bits[4 - WIDTH..].copy_from_slice(&float);
        self.differences
            .push(self.delta.encode(u32::from_be_bytes(bits)));
    }

    fn write_planes(&self, out: &mut Vec<u8>) {
        for byte in (0..WIDTH).rev() {
            out.extend(self.differences.iter().map(|d| (d >> (8 * byte)) as u8));
        }
    }
}

struct PlaneLane<'a, const WIDTH: usize> {
    delta: Delta<WIDTH>,
    planes: &'a [u8],
    count: usize,
    next: usize,
}

impl<'a, const WIDTH: usize> PlaneLane<'a, WIDTH> {
    /// Takes the lane's `count` floats off the front of `rest`, which must
    /// hold them.
    const fn take(rest: &mut &'a [u8], count: usize) -> Self {
        let (planes, after) = rest.split_at(count * WIDTH);
        *rest = after;
        Self {
            delta: Delta::new(),
            planes,
            count,
            next: 0,
        }
    }

    /// Must be called at most `count` times.
    fn write_next(&mut self, out: &mut Vec<u8>) {
        let mut coded = 0;
        let mut at = self.next;
        for _ in 0..WIDTH {
            coded = (coded << 8) | u32::from(self.planes[at]);
            at += self.count;
        }
        self.next += 1;
        let bits = self.delta.decode(coded).to_be_bytes();
        out.extend_from_slice(&bits[4 - WIDTH..]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::{MAGIC, SECTION_STRUCTURE, cbor_into, decode};
    use super::*;

    /// `[1.0, 2.0, 1.5, 0.1f32, "x", -2.0]`
    const CBOR: [u8; 20] = [
        0x86, 0xf9, 0x3c, 0x00, 0xf9, 0x40, 0x00, 0xf9, 0x3e, 0x00, 0xfa, 0x3d, 0xcc, 0xcc, 0xcd,
        0x61, b'x', 0xf9, 0xc0, 0x00,
    ];
    const SKELETON_LEN: u32 = 8;
    #[rustfmt::skip]
    const PLAIN: [u8; 20] = [
        0x86, 0xf9, 0xf9, 0xf9, 0xfa, 0x61, b'x', 0xf9,
        // f16 lane 0: 1.0, 1.5, then -2.0, which starts a new run.
        0x78, 0x04, 0xfc, 0x00, 0x00, 0x01,
        // f16 lane 1: 2.0.
        0x80, 0x00,
        // f32 lane 1: 0.1.
        0x7b, 0x99, 0x99, 0x9a,
    ];

    fn section(cbor_len: u32, skeleton_len: u32, plain: &[u8]) -> Vec<u8> {
        let mut section = [cbor_len.to_le_bytes(), skeleton_len.to_le_bytes()].concat();
        section.extend(miniz_oxide::deflate::compress_to_vec_zlib(plain, 6));
        section
    }

    fn read(section: &[u8]) -> Result<Vec<u8>, ClmError> {
        unpack(section, &mut LoadBudget::default())
    }

    #[test]
    fn the_layout_is_fixed() {
        assert_eq!(pack(&CBOR).unwrap(), section(20, SKELETON_LEN, &PLAIN));
        assert_eq!(read(&section(20, SKELETON_LEN, &PLAIN)).unwrap(), CBOR);
    }

    #[test]
    fn cbor_of_every_shape_survives() {
        let mut long_strings = vec![0x84, 0x78, 24];
        long_strings.extend([b'a'; 24]);
        long_strings.extend([0x59, 0x01, 0x00]);
        long_strings.extend([F16; 256]);
        long_strings.extend([0x5a, 0, 0, 0, 1, F32]);
        long_strings.extend([0x5b, 0, 0, 0, 0, 0, 0, 0, 2, F32, F16]);
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("nothing", vec![]),
            (
                "runs of odd length",
                vec![
                    0x83, 0xf9, 0x3c, 0x00, 0xf9, 0x00, 0x01, 0xf9, 0xbc, 0x01, 0x81, 0xfa, 0x3d,
                    0xcc, 0xcc, 0xcd, 0x82, 0xf9, 0x7b, 0xff, 0xfa, 0xbd, 0xcc, 0xcc, 0xcd,
                ],
            ),
            (
                "NaNs, infinities, zeros and f64",
                vec![
                    0x89, 0xf9, 0x7e, 0x00, 0xf9, 0xfe, 0x01, 0xf9, 0x80, 0x00, 0xf9, 0x00, 0x00,
                    0xf9, 0xfc, 0x00, 0xfa, 0x7f, 0xc0, 0x00, 0x01, 0xfa, 0x80, 0x00, 0x00, 0x00,
                    0xfa, 0xff, 0xff, 0xff, 0xff, 0xfb, 0x3f, 0xb9, 0x99, 0x99, 0x99, 0x99, 0x99,
                    0x9a,
                ],
            ),
            (
                "integers of every width",
                vec![
                    0x8a, 0x17, 0x18, 0xf9, 0x19, 0xf9, 0xfa, 0x1a, 0xf9, 0xfa, 0xfb, 0xff, 0x1b,
                    0xff, 0xfe, 0xfd, 0xfc, 0xfb, 0xfa, 0xf9, 0xf8, 0x20, 0x38, 0xfa, 0x39, 0xfa,
                    0xf9, 0x3a, 0, 0, 0, 0xf9, 0x3b, 0, 0, 0, 0, 0, 0, 0, 0xfa,
                ],
            ),
            (
                "indefinite arrays, maps and strings, nested",
                vec![
                    0x9f, 0x82, 0xf9, 0x3c, 0x00, 0xbf, 0x61, b'a', 0xf9, 0x40, 0x00, 0xff, 0x5f,
                    0x42, F16, F32, 0x41, 0xfb, 0xff, 0x7f, 0x61, b'b', 0xff, 0xf9, 0x42, 0x00,
                    0xa1, 0x01, 0x80, 0xff,
                ],
            ),
            (
                "tags and simple values",
                vec![
                    0x86, 0xc1, 0xf9, 0x3c, 0x00, 0xd8, 0x2a, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xff,
                ],
            ),
            ("long strings that look like floats", long_strings),
        ];
        for (name, cbor) in cases {
            assert_eq!(read(&pack(&cbor).unwrap()).unwrap(), cbor, "{name}");
        }
    }

    /// Gives the lengths of a model's structure as CBOR and packed.
    fn round_trip(path: &Path) -> (usize, usize) {
        let name = path.display();
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let file = container::read(&bytes, &MAGIC).unwrap_or_else(|e| panic!("{name}: {e}"));
        let cbor = file.section(SECTION_STRUCTURE).map_or_else(
            || {
                let mut cbor = Vec::new();
                cbor_into(&decode(&bytes).unwrap().doc, &mut cbor).unwrap();
                cbor
            },
            <[u8]>::to_vec,
        );
        let packed = pack(&cbor).unwrap();
        assert!(read(&packed).unwrap() == cbor, "{name}");
        (cbor.len(), packed.len())
    }

    #[test]
    fn every_committed_structure_survives_and_shrinks() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut paths: Vec<PathBuf> = ["tests/models", "tests/models/legacy", "assets/scenes"]
            .iter()
            .flat_map(|dir| std::fs::read_dir(root.join(dir)).unwrap())
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "clm"))
            .collect();
        paths.push(root.join("assets/characters/lan-hero.clm"));
        for path in paths {
            round_trip(&path);
        }

        let (cbor, packed) = round_trip(&root.join("assets/characters/lan.clm"));
        assert!(packed * 6 < cbor, "{packed} of {cbor} bytes");
    }

    #[test]
    fn malformed_sections_are_refused() {
        let mut bad_checksum = section(20, SKELETON_LEN, &PLAIN);
        *bad_checksum.last_mut().unwrap() ^= 1;
        let cases = [
            ("empty", vec![]),
            ("no stream", vec![0; 8]),
            ("not zlib", [[0xff; 8], [0xff; 8]].concat()),
            ("a bad checksum", bad_checksum),
            ("a longer stream", section(19, SKELETON_LEN, &PLAIN)),
            ("a shorter stream", section(21, SKELETON_LEN, &PLAIN)),
            ("a skeleton over the CBOR", section(20, 21, &PLAIN)),
            ("more floats than named", section(20, 7, &PLAIN)),
            ("fewer floats than named", section(19, 8, &PLAIN[..19])),
            ("a reserved head", section(1, 1, &[0x1c])),
            ("a string past the end", section(2, 2, &[0x42, 0])),
            ("a cut argument", section(2, 2, &[0x19, 0])),
        ];
        for (name, section) in cases {
            // The first bytes of "not zlib" also claim a huge length.
            let mut budget = LoadBudget::new(crate::LoadLimits {
                structure_bytes: u64::MAX,
                ..crate::LoadLimits::default()
            });
            let got = unpack(&section, &mut budget);
            assert!(
                matches!(got, Err(ClmError::PackedStructure(_))),
                "{name}: {got:?}"
            );
        }
        for cbor in [&[0x82, F16, 0x3c][..], &[F32], &[0x1d], &[0x62, b'a']] {
            let got = pack(cbor);
            assert!(matches!(got, Err(ClmError::PackedStructure(_))), "{got:?}");
        }
    }

    #[test]
    fn damage_never_panics() {
        let whole = section(20, SKELETON_LEN, &PLAIN);
        for len in 0..whole.len() {
            assert!(read(&whole[..len]).is_err(), "cut to {len} bytes");
        }
        for at in 0..whole.len() {
            for flip in 1..=u8::MAX {
                let mut damaged = whole.clone();
                damaged[at] ^= flip;
                let _ = read(&damaged);
            }
        }
        // The checksum catches nearly all of those, so also damage what the
        // stream holds.
        for skeleton_len in 0..=21 {
            for at in 0..PLAIN.len() {
                for flip in [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0xff] {
                    let mut damaged = PLAIN;
                    damaged[at] ^= flip;
                    if let Ok(cbor) = read(&section(20, skeleton_len, &damaged)) {
                        assert_eq!(cbor.len(), 20);
                    }
                }
            }
        }
    }
}
