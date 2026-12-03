//! The images a comment or reply being written carries.
//!
//! Rules from `packages/editor-web/src/lib/review.tsx`; the limit is the
//! host's.

use std::sync::Arc;

use catchlight_editor_view::TextureImage;

pub use catchlight_editor_server::MAX_COMMENT_IMAGES;
/// What the host stores; the file dialog offers these extensions.
pub const IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
pub const NOT_AN_IMAGE: &str = "Attach PNG, JPEG or WebP images.";

#[must_use]
pub fn too_many() -> String {
    format!("A comment holds up to {MAX_COMMENT_IMAGES} images.")
}

/// A comment's image as straight-alpha RGBA, for the app to draw. `None`
/// for what will not decode, WebP among it: this build decodes PNG and
/// JPEG only.
#[must_use]
pub fn picture(bytes: &[u8]) -> Option<TextureImage> {
    let decoded = image::load_from_memory(bytes).ok()?.into_rgba8();
    Some(TextureImage {
        width: decoded.width(),
        height: decoded.height(),
        rgba: decoded.into_raw(),
    })
}

/// An image attached to a comment not yet written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub bytes: Arc<[u8]>,
    /// `image/png`, `image/jpeg` or `image/webp`.
    pub media_type: &'static str,
    /// In pixels, as the file's header says.
    pub size: [u32; 2],
}

impl Attachment {
    /// `None` unless `bytes` are a PNG, JPEG or WebP whose size can be read.
    #[must_use]
    pub fn read(bytes: Vec<u8>) -> Option<Self> {
        let (media_type, size) = sniff(&bytes)?;
        Some(Self {
            bytes: bytes.into(),
            media_type,
            size,
        })
    }
}

/// The attachments of one comment or reply being written. Its text is the
/// field's, not the workbench's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub(crate) attachments: Vec<Attachment>,
}

impl Draft {
    #[must_use]
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    #[must_use]
    pub const fn full(&self) -> bool {
        self.attachments.len() >= MAX_COMMENT_IMAGES
    }

    /// Takes what fits of `images`, in order, and says what was refused.
    pub(crate) fn add(&mut self, images: Vec<Option<Attachment>>) -> Vec<String> {
        let mut problems = Vec::new();
        let count = images.len();
        let usable: Vec<Attachment> = images.into_iter().flatten().collect();
        if usable.len() < count {
            problems.push(NOT_AN_IMAGE.to_owned());
        }
        let room = MAX_COMMENT_IMAGES.saturating_sub(self.attachments.len());
        if usable.len() > room {
            problems.push(too_many());
        }
        self.attachments.extend(usable.into_iter().take(room));
        problems
    }
}

/// The media type and pixel size from an image's header; nothing is
/// decoded.
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<(&'static str, [u32; 2])> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let size = [be32(bytes, 16)?, be32(bytes, 20)?];
        return Some(("image/png", size));
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(("image/jpeg", jpeg_size(bytes)?));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", webp_size(bytes)?));
    }
    None
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 2)?;
    Some(u32::from(u16::from_be_bytes([b[0], b[1]])))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn le(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    let b = bytes.get(at..at + len)?;
    Some(b.iter().rev().fold(0, |n, &byte| n << 8 | u32::from(byte)))
}

/// From the first start-of-frame segment.
fn jpeg_size(bytes: &[u8]) -> Option<[u32; 2]> {
    let mut at = 2;
    loop {
        while *bytes.get(at)? != 0xff {
            at += 1;
        }
        while *bytes.get(at)? == 0xff {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        // Markers with no segment after them.
        if marker == 0x01 || (0xd0..=0xd9).contains(&marker) {
            continue;
        }
        let length = be16(bytes, at)? as usize;
        let frame = (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if frame {
            return Some([be16(bytes, at + 5)?, be16(bytes, at + 3)?]);
        }
        at += length;
    }
}

/// From the first chunk: lossy, lossless or extended.
fn webp_size(bytes: &[u8]) -> Option<[u32; 2]> {
    match bytes.get(12..16)? {
        b"VP8 " => Some([le(bytes, 26, 2)? & 0x3fff, le(bytes, 28, 2)? & 0x3fff]),
        b"VP8L" => {
            let bits = le(bytes, 21, 4)?;
            Some([(bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1])
        }
        b"VP8X" => Some([le(bytes, 24, 3)? + 1, le(bytes, 27, 3)? + 1]),
        _ => None,
    }
}
