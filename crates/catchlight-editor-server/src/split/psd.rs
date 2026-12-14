use std::io::Read as _;

use catchlight_auto_rig::grid::Rgba8;
use catchlight_auto_rig::{Result, RigError};

use catchlight_auto_rig::layers::{MAX_PIXELS, MAX_SIDE};

#[derive(Debug)]
pub struct Psd {
    pub width: usize,
    pub height: usize,
    pub layers: Vec<PsdLayer>,
}

#[derive(Debug)]
pub struct PsdLayer {
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub pixels: Rgba8,
}

struct Record {
    name: String,
    top: i32,
    left: i32,
    height: usize,
    width: usize,
    channels: Vec<(i16, usize)>,
    visible: bool,
    pixel: bool,
}

const OTHER_KINDS: [&[u8; 4]; 6] = [b"lsct", b"lsdk", b"TySh", b"SoLd", b"PlLd", b"SoLE"];

pub fn read(bytes: &[u8]) -> Result<Psd> {
    parse(bytes).unwrap_or_else(|| Err(source("the PSD is truncated")))
}

fn source(message: impl Into<String>) -> RigError {
    RigError::Source(message.into())
}

fn parse(bytes: &[u8]) -> Option<Result<Psd>> {
    let mut file = Reader(bytes);
    if file.take(4)? != b"8BPS" || file.u16()? != 1 {
        return Some(Err(source("expected a PSD")));
    }
    file.take(6)?;
    file.u16()?;
    let (height, width) = (file.size()?, file.size()?);
    let (depth, mode) = (file.u16()?, file.u16()?);
    if depth != 8 || mode != 3 {
        return Some(Err(source(
            "expected the 8-bit colour PSD (the depth PSD has no part textures)",
        )));
    }
    if !(1..=MAX_SIDE).contains(&height) || !(1..=MAX_SIDE).contains(&width) {
        return Some(Err(source("the PSD canvas is too large")));
    }
    for _ in 0..2 {
        let length = file.size()?;
        file.take(length)?;
    }
    let length = file.size()?;
    let mut section = Reader(file.take(length)?);
    let length = section.size()?;
    let mut info = Reader(section.take(length)?);
    let count = if length == 0 {
        0
    } else {
        info.i16()?.unsigned_abs()
    };
    let mut records = Vec::new();
    for _ in 0..count {
        records.push(record(&mut info)?);
    }
    let mut layers = Vec::new();
    let mut pixels = 0;
    for record in records {
        let mut channels = Vec::new();
        for &(id, length) in &record.channels {
            channels.push((id, info.take(length)?));
        }
        if !record.visible {
            continue;
        }
        if !record.pixel {
            return Some(Err(source(format!(
                "{}: expected a See-through pixel layer",
                record.name
            ))));
        }
        if record.height == 0 || record.width == 0 {
            continue;
        }
        pixels += record.height.saturating_mul(record.width);
        if pixels > MAX_PIXELS || record.height > MAX_SIDE || record.width > MAX_SIDE {
            return Some(Err(source("the PSD layers are too large")));
        }
        let mut out = Rgba8::new(record.height, record.width, [0, 0, 0, 255]);
        for (id, data) in channels {
            let slot = match id {
                0..=2 => id as usize,
                -1 => 3,
                _ => continue,
            };
            let plane = plane(data, record.height, record.width)?;
            for (pixel, value) in out.data_mut().iter_mut().zip(plane) {
                pixel[slot] = value;
            }
        }
        layers.push(PsdLayer {
            name: record.name,
            left: record.left,
            top: record.top,
            pixels: out,
        });
    }
    Some(Ok(Psd {
        width,
        height,
        layers,
    }))
}

fn record(file: &mut Reader<'_>) -> Option<Record> {
    let [top, left, bottom, right] = [file.i32()?, file.i32()?, file.i32()?, file.i32()?];
    let count = file.u16()?;
    let mut channels = Vec::new();
    for _ in 0..count {
        channels.push((file.i16()?, file.size()?));
    }
    file.take(10)?;
    let flags = file.u8()?;
    file.take(1)?;
    let length = file.size()?;
    let mut extra = Reader(file.take(length)?);
    for _ in 0..2 {
        let length = extra.size()?;
        extra.take(length)?;
    }
    let length = usize::from(extra.u8()?);
    let mut name: String = extra.take(length)?.iter().map(|&b| char::from(b)).collect();
    extra.take((4 - (length + 1) % 4) % 4)?;
    let mut pixel = true;
    while extra.0.len() >= 12 {
        extra.take(4)?;
        let key = extra.take(4)?;
        let length = extra.size()?;
        let mut block = Reader(extra.take(length)?);
        extra.take((length % 2).min(extra.0.len()))?;
        if key == b"luni" {
            let units = block.size()?;
            let text = block.take(units.checked_mul(2)?)?;
            let units: Vec<u16> = text
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .clone_into(&mut name);
        } else if OTHER_KINDS.iter().any(|kind| key == *kind) {
            pixel = false;
        }
    }
    Some(Record {
        name,
        top,
        left,
        height: usize::try_from(bottom.checked_sub(top)?).ok()?,
        width: usize::try_from(right.checked_sub(left)?).ok()?,
        channels,
        visible: flags & 2 == 0,
        pixel,
    })
}

fn plane(data: &[u8], height: usize, width: usize) -> Option<Vec<u8>> {
    let size = height * width;
    let mut file = Reader(data);
    let mut out = match file.u16()? {
        0 => file.take(size)?.to_vec(),
        1 => {
            let mut out = Vec::with_capacity(size);
            let mut lengths = Reader(file.take(height.checked_mul(2)?)?);
            for y in 0..height {
                let length = usize::from(lengths.u16()?);
                unpack(file.take(length)?, (y + 1) * width, &mut out)?;
            }
            out
        }
        coding @ 2..=3 => {
            let mut out = Vec::with_capacity(size);
            flate2::read::ZlibDecoder::new(file.0)
                .take(size as u64)
                .read_to_end(&mut out)
                .ok()?;
            if coding == 3 {
                for row in out.chunks_exact_mut(width) {
                    for x in 1..width {
                        row[x] = row[x].wrapping_add(row[x - 1]);
                    }
                }
            }
            out
        }
        _ => return None,
    };
    out.truncate(size);
    (out.len() == size).then_some(out)
}

fn unpack(data: &[u8], end: usize, out: &mut Vec<u8>) -> Option<()> {
    let mut file = Reader(data);
    while out.len() < end {
        let header = i16::from(file.u8()? as i8);
        match header {
            0..=127 => out.extend_from_slice(file.take(header as usize + 1)?),
            -127..=-1 => {
                let value = file.u8()?;
                out.resize(out.len() + (1 - header) as usize, value);
            }
            _ => {}
        }
    }
    (out.len() == end).then_some(())
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(length)?;
        self.0 = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn i16(&mut self) -> Option<i16> {
        self.array().map(i16::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_be_bytes)
    }

    fn size(&mut self) -> Option<usize> {
        self.array()
            .map(u32::from_be_bytes)
            .and_then(|value| usize::try_from(value).ok())
    }
}
