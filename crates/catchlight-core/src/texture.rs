//! A model's textures, from stored bytes to renderer-ready images.
//!
//! Crops use the *opaque* bbox rather than the UV bbox: on imported models the UV
//! bbox is mostly transparent texels.

use std::sync::{Arc, LazyLock};

use crate::formats::clm::TextureAlpha;
use crate::load_budget::{LoadBudget, LoadLimitError};
use crate::srgb;

/// Premultiplied LINEAR colour stored as `Rgba8UnormSrgb` bytes. Premultiplied
/// storage makes filtering correct at an alpha edge without a bleed pass.
#[derive(Clone)]
pub struct DecodedTexture {
    pub width: u32,
    pub height: u32,
    /// Tightly packed (`4 * width` bytes per row).
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for DecodedTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedTexture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl DecodedTexture {
    /// Half-resolution copy through the box filter renderers generate mips
    /// with, so it is texel-identical to mip 1. An empty image comes back
    /// unchanged.
    #[must_use]
    pub fn halved(&self) -> Self {
        let (width, height) = (self.width as usize, self.height as usize);
        if width == 0 || height == 0 {
            return self.clone();
        }
        let (decode, encoder) = (srgb::decode_table(), srgb::encoder());
        let pixels = self.rgba.as_chunks::<4>().0;
        let average = |four: [[u8; 4]; 4]| {
            if four == [four[0]; 4] {
                return four[0];
            }
            // Averaging gamma-encoded bytes would bias minified texels dark.
            // Alpha is stored linear.
            let sum = |channel: usize| {
                four.map(|px| decode[usize::from(px[channel])])
                    .iter()
                    .sum::<f32>()
            };
            let alpha: u16 = four.iter().map(|px| u16::from(px[3])).sum();
            [
                encoder.encode(sum(0) / 4.0),
                encoder.encode(sum(1) / 4.0),
                encoder.encode(sum(2) / 4.0),
                ((alpha + 2) / 4) as u8,
            ]
        };
        let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
        let mut rgba = Vec::with_capacity(half_width * half_height * 4);
        for y in 0..half_height {
            let top = &pixels[2 * y * width..][..width];
            let bottom = &pixels[(2 * y + 1).min(height - 1) * width..][..width];
            for x in 0..half_width {
                let (left, right) = (2 * x, (2 * x + 1).min(width - 1));
                rgba.extend(average([
                    top[left],
                    top[right],
                    bottom[left],
                    bottom[right],
                ]));
            }
        }
        Self {
            width: half_width as u32,
            height: half_height as u32,
            rgba,
        }
    }
}

#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum TextureError {
    #[error("texture decode failed: {0}")]
    Decode(#[source] Arc<image::ImageError>),
    #[error(transparent)]
    Limit(#[from] LoadLimitError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    Png,
    Tga,
    Webp,
}

impl TextureFormat {
    #[must_use]
    pub const fn to_image_format(self) -> image::ImageFormat {
        match self {
            Self::Png => image::ImageFormat::Png,
            Self::Tga => image::ImageFormat::Tga,
            Self::Webp => image::ImageFormat::WebP,
        }
    }
}

#[derive(Clone)]
pub struct EncodedTexture {
    pub format: TextureFormat,
    pub data: Arc<[u8]>,
    /// `true` for premultiplied-in-sRGB on-disk bytes (every `.inx` texture);
    /// `false` for editor-authored straight alpha.
    pub premultiplied: bool,
}

impl std::fmt::Debug for EncodedTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncodedTexture")
            .field("format", &self.format)
            .field("bytes", &self.data.len())
            .field("premultiplied", &self.premultiplied)
            .finish_non_exhaustive()
    }
}

impl EncodedTexture {
    /// From the image header alone, without a pixel decode.
    pub fn dimensions(&self) -> Result<(u32, u32), image::ImageError> {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&self.data[..]));
        reader.set_format(self.format.to_image_format());
        reader.into_dimensions()
    }

    /// Output encodes premultiplied *linear* color, for upload as `Rgba8UnormSrgb`.
    /// Premultiplied storage makes alpha-edge bilinear filtering correct without an
    /// alpha-bleed pass.
    pub fn decode(&self) -> Result<DecodedTexture, image::ImageError> {
        let mut decoded = self.decode_as_stored()?;
        apply_premultiply_lut(&mut decoded.rgba, self.premultiply_lut());
        Ok(decoded)
    }

    /// Before [`Self::premultiply_lut`] is applied.
    fn decode_as_stored(&self) -> Result<DecodedTexture, image::ImageError> {
        let img = image::load_from_memory_with_format(&self.data, self.format.to_image_format())?;
        Ok(DecodedTexture {
            width: img.width(),
            height: img.height(),
            rgba: img.into_rgba8().into_raw(),
        })
    }

    fn premultiply_lut(&self) -> &'static PremultiplyLut {
        if self.premultiplied {
            &FROM_PREMULTIPLIED
        } else {
            &FROM_STRAIGHT
        }
    }

    /// The size and the alpha channel alone, a byte per texel, top row first;
    /// `None` for an image that stores no alpha, which is opaque throughout.
    pub fn decode_alpha(&self) -> Result<(u32, u32, Option<Vec<u8>>), image::ImageError> {
        let img = image::load_from_memory_with_format(&self.data, self.format.to_image_format())?;
        let (width, height) = (img.width(), img.height());
        if !img.color().has_alpha() {
            return Ok((width, height, None));
        }
        let alpha = img.into_rgba8().pixels().map(|pixel| pixel.0[3]).collect();
        Ok((width, height, Some(alpha)))
    }
}

/// Each output byte depends only on the pixel's alpha and that channel's byte.
type PremultiplyLut = [[u8; 256]; 256];

static FROM_STRAIGHT: LazyLock<Box<PremultiplyLut>> =
    LazyLock::new(|| premultiply_lut(TextureAlpha::Straight));
static FROM_PREMULTIPLIED: LazyLock<Box<PremultiplyLut>> =
    LazyLock::new(|| premultiply_lut(TextureAlpha::PremultipliedSrgb));

fn premultiply_lut(source: TextureAlpha) -> Box<PremultiplyLut> {
    let (decode, encoder) = (srgb::decode_table(), srgb::encoder());
    let mut table = Box::new([[0; 256]; 256]);
    for a in 1..=255u8 {
        let inv = 255.0 / f32::from(a);
        let af = f32::from(a) / 255.0;
        let row = &mut table[usize::from(a)];
        for c in 0..=255u8 {
            let straight = match source {
                TextureAlpha::Straight => c,
                TextureAlpha::PremultipliedSrgb => (f32::from(c) * inv).round().min(255.0) as u8,
            };
            row[usize::from(c)] = encoder.encode(decode[usize::from(straight)] * af);
        }
    }
    table
}

fn apply_premultiply_lut(rgba: &mut [u8], lut: &PremultiplyLut) {
    debug_assert_eq!(rgba.len() % 4, 0, "rgba buffer must be a multiple of 4");
    const ALPHA: u128 =
        u128::from_le_bytes([0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
    let each = |pixels: &mut [u8]| {
        for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
            let row = &lut[usize::from(*a)];
            for c in [r, g, b] {
                *c = row[usize::from(*c)];
            }
        }
    };
    // Most texels of a part are either opaque or not there at all.
    let (fours, rest) = rgba.as_chunks_mut::<16>();
    for four in fours {
        match u128::from_le_bytes(*four) & ALPHA {
            ALPHA => {}
            0 => *four = [0; 16],
            _ => each(four),
        }
    }
    each(rest);
}

/// Same bytes as [`unpremultiply_srgb_inplace`] then [`premultiply_linear_into_srgb_inplace`].
pub fn premultiplied_srgb_to_premultiplied_linear_inplace(rgba: &mut [u8]) {
    apply_premultiply_lut(rgba, &FROM_PREMULTIPLIED);
}

/// Straight-alpha sRGB to bytes encoding premultiplied linear color. Alpha is unchanged.
pub fn premultiply_linear_into_srgb_inplace(rgba: &mut [u8]) {
    apply_premultiply_lut(rgba, &FROM_STRAIGHT);
}

/// `straight = round((rgb * 255) / α)`, in f32 so partial alpha keeps precision.
/// α=0 pixels stay `(0, 0, 0, 0)`.
pub fn unpremultiply_srgb_inplace(rgba: &mut [u8]) {
    debug_assert_eq!(rgba.len() % 4, 0, "rgba buffer must be a multiple of 4");
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            continue;
        }
        if a == 255 {
            continue;
        }
        let inv = 255.0 / f32::from(a);
        for c in &mut px[..3] {
            *c = (f32::from(*c) * inv).round().min(255.0) as u8;
        }
    }
}

/// Inverse of [`premultiply_linear_into_srgb_inplace`], clamped at white.
///
/// This is the inverse a framebuffer readback needs, not
/// [`unpremultiply_srgb_inplace`]: an `Rgba8UnormSrgb` target stores
/// `srgb_encode(linear × α)`, so the divide must happen in linear. The byte-space
/// one saturates partly transparent readback pixels toward white.
pub fn unpremultiply_linear_from_srgb_inplace(rgba: &mut [u8]) {
    debug_assert_eq!(rgba.len() % 4, 0, "rgba buffer must be a multiple of 4");
    let (decode, encoder) = (srgb::decode_table(), srgb::encoder());
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            continue;
        }
        if a == 255 {
            continue;
        }
        let inv = 255.0 / f32::from(a);
        for c in &mut px[..3] {
            *c = encoder.encode(decode[*c as usize] * inv);
        }
    }
}

/// Transparent skirt around the opaque bbox, in texels: 16 = 2^4 feeds mip
/// levels 0..=4. Baked rather than left to the sampler because the web backends
/// have no border sampler and the shader's stand-in is exact only at mip 0.
const MARGIN: i64 = 16;

/// Multiples of 2^4, so mip 0..=4 box-filter footprints tile inside the crop
/// instead of straddling its edge.
const ALIGN: i64 = 16;

/// The part of a texture that is kept, in its texels. The origin may be
/// negative and the far edge past the texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Crop {
    x: i64,
    y: i64,
    w: u32,
    h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UvCrop {
    src_w: u32,
    src_h: u32,
    crop: Crop,
}

impl UvCrop {
    /// In f64: f32 loses a texel of precision at the far edge of a 4k texture.
    #[must_use]
    pub fn map(&self, uv: crate::Vec2) -> crate::Vec2 {
        let (tw, th) = (f64::from(self.src_w), f64::from(self.src_h));
        let Crop { x, y, w, h } = self.crop;
        crate::Vec2::new(
            ((f64::from(uv.x) * tw - x as f64) / f64::from(w)) as f32,
            ((f64::from(uv.y) * th - y as f64) / f64::from(h)) as f32,
        )
    }
}

#[derive(Debug, Clone)]
pub struct PreppedTexture {
    pub texture: DecodedTexture,
    pub uv_crop: Option<UvCrop>,
    /// Header size before halving or crop; what the budget was charged for it.
    pub source_size: [u32; 2],
}

/// The returned table is 1:1 with `textures`, so albedo ids index it unchanged.
///
/// Every header is charged to `budget` as full-size RGBA8 before any pixel is
/// decoded, since a few kilobytes of PNG can state any size.
///
/// `max_dimension` is the device's 2D texture limit. On an axis where the skirt
/// would exceed it, the crop ends at the source instead; an image larger than
/// `max_dimension` on its own is the caller's to refuse.
pub fn prepare_textures(
    textures: &[EncodedTexture],
    texture_halvings: u32,
    max_dimension: u32,
    budget: &mut LoadBudget,
) -> Result<Vec<PreppedTexture>, TextureError> {
    let mut sizes = Vec::with_capacity(textures.len());
    for tex in textures {
        let (width, height) = tex
            .dimensions()
            .map_err(|e| TextureError::Decode(Arc::new(e)))?;
        budget.check_texture_dimensions(width, height)?;
        sizes.push([width, height]);
    }

    let prepare = |(texture, &source_size): (&EncodedTexture, &[u32; 2])| {
        let (texture, uv_crop) = prepare(texture, texture_halvings, max_dimension)?;
        Ok(PreppedTexture {
            texture,
            uv_crop,
            source_size,
        })
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        textures.par_iter().zip(&sizes).map(prepare).collect()
    }
    // The wgpu web backend is not thread-safe.
    #[cfg(target_arch = "wasm32")]
    {
        textures.iter().zip(&sizes).map(prepare).collect()
    }
}

fn prepare(
    encoded: &EncodedTexture,
    texture_halvings: u32,
    max_dimension: u32,
) -> Result<(DecodedTexture, Option<UvCrop>), TextureError> {
    // What a crop cuts away need not be premultiplied, but averaging needs all
    // of it to be.
    let crop_first = texture_halvings == 0;
    let decoded = if crop_first {
        encoded.decode_as_stored()
    } else {
        encoded.decode()
    };
    let mut decoded = decoded.map_err(|e| TextureError::Decode(Arc::new(e)))?;
    for _ in 0..texture_halvings {
        decoded = decoded.halved();
    }

    let (src_w, src_h) = (decoded.width, decoded.height);
    let Some(crop) = alpha_crop(&decoded, max_dimension) else {
        let transparent = DecodedTexture {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        return Ok((transparent, None));
    };
    let whole = Crop {
        x: 0,
        y: 0,
        w: src_w,
        h: src_h,
    };
    let mut kept = if crop == whole {
        decoded
    } else {
        cut(&decoded, crop)
    };
    if crop_first {
        apply_premultiply_lut(&mut kept.rgba, encoded.premultiply_lut());
    }
    let uv_crop = (crop != whole).then_some(UvCrop { src_w, src_h, crop });
    Ok((kept, uv_crop))
}

/// None when every texel is fully transparent.
fn alpha_crop(tex: &DecodedTexture, max_dimension: u32) -> Option<Crop> {
    let shows = |px: &[u8; 4]| px[3] > 0;
    let pixels = tex.rgba.as_chunks::<4>().0;
    let row = |y: usize| &pixels[y * tex.width as usize..][..tex.width as usize];
    let rows = 0..tex.height as usize;
    let top = rows.clone().find(|&y| row(y).iter().any(shows))?;
    let bottom = rows.rev().find(|&y| row(y).iter().any(shows))?;
    // Each row only has to be looked at outside of what the others span.
    let (mut left, mut end) = (tex.width as usize, 0);
    for row in (top..=bottom).map(row) {
        left = row[..left].iter().position(shows).unwrap_or(left);
        end += row[end..].iter().rposition(shows).map_or(0, |x| x + 1);
    }

    // Where the skirted span exceeds the caller's limit, stop at the source:
    // the near edge at 0 and the far edge rounded *up* to [`ALIGN`], since an
    // odd-sized crop has no exact box-filtered mip chain.
    let span = |start: usize, end: usize, size: u32| {
        let lo = align_down(start as i64 - MARGIN);
        let hi = align_up(end as i64 + MARGIN);
        if hi - lo <= i64::from(max_dimension) {
            (lo, (hi - lo) as u32)
        } else {
            let lo = lo.max(0);
            (lo, (hi.min(align_up(size.into())) - lo) as u32)
        }
    };
    let (x, w) = span(left, end, tex.width);
    let (y, h) = span(top, bottom + 1, tex.height);
    Some(Crop { x, y, w, h })
}

/// Texels past the source are transparent, as `ClampToBorder` samples them.
fn cut(tex: &DecodedTexture, crop: Crop) -> DecodedTexture {
    let Crop { x, y, w, h } = crop;
    let mut rgba = vec![0; w as usize * h as usize * 4];
    let (left, right) = (x.max(0), (x + i64::from(w)).min(tex.width.into()));
    let (top, bottom) = (y.max(0), (y + i64::from(h)).min(tex.height.into()));
    let at = |x: i64, y: i64, width: u32| ((y * i64::from(width) + x) * 4) as usize;
    let row = (right - left).max(0) as usize * 4;
    for sy in top..bottom {
        rgba[at(left - x, sy - y, w)..][..row]
            .copy_from_slice(&tex.rgba[at(left, sy, tex.width)..][..row]);
    }
    DecodedTexture {
        width: w,
        height: h,
        rgba,
    }
}

const fn align_down(v: i64) -> i64 {
    v.div_euclid(ALIGN) * ALIGN
}

const fn align_up(v: i64) -> i64 {
    (v + ALIGN - 1).div_euclid(ALIGN) * ALIGN
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOMY: u32 = u32::MAX;

    fn encoded_png(rgba: [u8; 4], premultiplied: bool) -> EncodedTexture {
        let image = image::RgbaImage::from_raw(1, 1, rgba.to_vec()).unwrap();
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        EncodedTexture {
            format: TextureFormat::Png,
            data: data.into_inner().into(),
            premultiplied,
        }
    }

    fn tex(w: u32, h: u32, opaque: &[(u32, u32)]) -> DecodedTexture {
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for &(x, y) in opaque {
            let i = ((y * w + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&[200, 100, 50, 255]);
        }
        DecodedTexture {
            width: w,
            height: h,
            rgba,
        }
    }

    const fn rect(x: i64, y: i64, w: u32, h: u32) -> Crop {
        Crop { x, y, w, h }
    }

    #[test]
    fn a_cut_keeps_the_source_where_it_lies_and_is_transparent_past_it() {
        let source = DecodedTexture {
            width: 4,
            height: 4,
            rgba: (0..64).map(|i| i + 1).collect(),
        };
        for crop in [
            rect(-16, -16, 48, 48),
            rect(1, 2, 2, 1),
            rect(2, -1, 8, 3),
            rect(9, 9, 2, 2),
        ] {
            let cut = cut(&source, crop);
            assert_eq!((cut.width, cut.height), (crop.w, crop.h));
            for (i, px) in cut.rgba.as_chunks::<4>().0.iter().enumerate() {
                let x = crop.x + i as i64 % i64::from(crop.w);
                let y = crop.y + i as i64 / i64::from(crop.w);
                let inside = (0..4).contains(&x) && (0..4).contains(&y);
                let expected = if inside {
                    let first = (y * 4 + x) as u8 * 4 + 1;
                    [first, first + 1, first + 2, first + 3]
                } else {
                    [0; 4]
                };
                assert_eq!(*px, expected, "{crop:?} at {x}, {y}");
            }
        }
    }

    #[test]
    fn fully_transparent_has_no_crop() {
        assert_eq!(alpha_crop(&tex(64, 64, &[]), ROOMY), None);
    }

    #[test]
    fn the_decoders_view_of_a_model_texture_shares_its_bytes() {
        let model_texture = crate::ModelTexture {
            encoding: crate::formats::clm::TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4].into(),
        };
        let encoded = EncodedTexture::from(&model_texture);
        assert!(
            Arc::ptr_eq(&model_texture.data, &encoded.data),
            "the decoder's view copied the payload instead of sharing it",
        );
    }

    #[test]
    fn alpha_convention_and_format_decide_the_decode() {
        let budget = &mut LoadBudget::default();
        let straight = encoded_png([64, 0, 0, 128], false);
        let straight_result =
            prepare_textures(std::slice::from_ref(&straight), 0, ROOMY, budget).unwrap();

        let mut premultiplied = straight.clone();
        premultiplied.premultiplied = true;
        let premultiplied_result = prepare_textures(&[premultiplied], 0, ROOMY, budget).unwrap();
        assert_ne!(
            straight_result[0].texture.rgba,
            premultiplied_result[0].texture.rgba
        );

        let mut wrong_format = straight;
        wrong_format.format = TextureFormat::Tga;
        assert!(matches!(
            prepare_textures(&[wrong_format], 0, ROOMY, budget),
            Err(TextureError::Decode(_))
        ));
    }

    /// A soft ramp each way, faded in from the left where `faded`.
    fn ramp(width: u32, height: u32, faded: bool) -> image::RgbaImage {
        image::RgbaImage::from_fn(width, height, |x, y| {
            let across = (x * 255 / (width - 1)) as u8;
            let down = (y * 255 / (height - 1)) as u8;
            image::Rgba([
                across / 2 + 60,
                down / 2 + 60,
                90,
                if faded { across } else { 255 },
            ])
        })
    }

    #[test]
    fn webp_decodes_lossy_and_lossless_with_and_without_alpha() {
        let (width, height) = (48, 32);
        for (lossless, faded) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("lossless {lossless}, faded {faded}");
            let picture = ramp(width, height, faded);
            let webp = webp::Encoder::from_rgba(&picture, width, height)
                .encode_simple(lossless, 90.0)
                .unwrap();
            let webp = EncodedTexture {
                format: TextureFormat::Webp,
                data: webp.to_vec().into(),
                premultiplied: false,
            };
            let mut wanted = picture.clone().into_raw();
            premultiply_linear_into_srgb_inplace(&mut wanted);

            assert_eq!(webp.dimensions().unwrap(), (width, height), "{what}");
            let decoded = webp.decode().unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height), "{what}");
            let off = if lossless { 0 } else { 12 };
            for (got, wanted) in decoded.rgba.chunks(4).zip(wanted.chunks(4)) {
                assert_eq!(got[3], wanted[3], "{what}: alpha is stored exactly");
                assert!(
                    got.iter().zip(wanted).all(|(a, b)| a.abs_diff(*b) <= off),
                    "{what}: {got:?} for {wanted:?}"
                );
            }
            let alpha = faded.then(|| picture.pixels().map(|p| p.0[3]).collect());
            assert_eq!(
                webp.decode_alpha().unwrap(),
                (width, height, alpha),
                "{what}"
            );
        }
    }

    /// Header states `width` x `height`; the image data is not a deflate stream,
    /// so a decode fails while `dimensions` succeeds.
    fn png_stating(width: u32, height: u32) -> EncodedTexture {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            let mut crc = u32::MAX;
            for &byte in &out[start..] {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
                }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
        }
        let mut data = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut data, b"IHDR", &header);
        chunk(&mut data, b"IDAT", &[0xFF; 16]);
        chunk(&mut data, b"IEND", &[]);
        EncodedTexture {
            format: TextureFormat::Png,
            data: data.into(),
            premultiplied: false,
        }
    }

    fn budget_of(decoded_texture_bytes: u64) -> LoadBudget {
        LoadBudget::new(crate::load_budget::LoadLimits {
            decoded_texture_bytes,
            ..Default::default()
        })
    }

    #[test]
    fn a_texture_over_the_dimension_cap_is_refused_from_its_header() {
        use crate::load_budget::MAX_TEXTURE_DIMENSION;

        for (width, height) in [
            (MAX_TEXTURE_DIMENSION + 1, 1),
            (1, MAX_TEXTURE_DIMENSION + 1),
        ] {
            let err = prepare_textures(
                &[png_stating(width, height)],
                0,
                ROOMY,
                &mut budget_of(u64::MAX),
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    TextureError::Limit(LoadLimitError {
                        resource: crate::LoadResource::TextureDimension,
                        ..
                    })
                ),
                "{width}x{height}: {err:?}"
            );
        }
    }

    #[test]
    fn the_decoded_budget_is_aggregate_and_charged_before_any_decode() {
        let textures = [png_stating(64, 64), png_stating(64, 64)];
        let both = 2 * 64 * 64 * 4;

        let err = prepare_textures(&textures, 0, ROOMY, &mut budget_of(both - 1)).unwrap_err();
        assert!(
            matches!(
                err,
                TextureError::Limit(LoadLimitError {
                    resource: crate::LoadResource::DecodedTextureBytes,
                    limit,
                    got,
                }) if limit == both - 1 && got == both
            ),
            "{err:?}"
        );
        let err = prepare_textures(&textures, 3, ROOMY, &mut budget_of(both - 1)).unwrap_err();
        assert!(matches!(err, TextureError::Limit(_)), "{err:?}");

        let err = prepare_textures(&textures, 0, ROOMY, &mut budget_of(both)).unwrap_err();
        assert!(matches!(err, TextureError::Decode(_)), "{err:?}");
    }

    #[test]
    fn a_budget_carries_across_calls() {
        let one = encoded_png([255, 0, 0, 255], false);
        let mut budget = budget_of(4);
        let prepped = prepare_textures(std::slice::from_ref(&one), 0, ROOMY, &mut budget).unwrap();
        assert_eq!(prepped[0].source_size, [1, 1]);
        assert!(matches!(
            prepare_textures(&[one], 0, ROOMY, &mut budget),
            Err(TextureError::Limit(_))
        ));
    }

    #[test]
    fn crop_rect_brackets_opaque_with_aligned_margin() {
        let one = tex(256, 256, &[(40, 50)]);
        assert_eq!(alpha_crop(&one, ROOMY), Some(rect(16, 32, 48, 48)));
        let scattered = tex(256, 256, &[(200, 50), (40, 90), (120, 130)]);
        assert_eq!(alpha_crop(&scattered, ROOMY), Some(rect(16, 32, 208, 128)));
    }

    #[test]
    fn the_skirt_runs_past_the_source() {
        let corners = tex(96, 64, &[(0, 0), (95, 63)]);
        assert_eq!(alpha_crop(&corners, ROOMY), Some(rect(-16, -16, 128, 96)));

        let left = tex(256, 256, &[(3, 120)]);
        assert_eq!(alpha_crop(&left, ROOMY), Some(rect(-16, 96, 48, 48)));
    }

    #[test]
    fn the_skirt_gives_way_where_the_crop_would_not_fit() {
        let wide = tex(96, 1, &[(0, 0), (95, 0)]);
        assert_eq!(alpha_crop(&wide, 96), Some(rect(0, -16, 96, 48)));
        assert_eq!(alpha_crop(&wide, 127), Some(rect(0, -16, 96, 48)));
        assert_eq!(alpha_crop(&wide, 128), Some(rect(-16, -16, 128, 48)));

        let odd = tex(250, 100, &[(0, 0), (249, 99)]);
        let crop = alpha_crop(&odd, 256).unwrap();
        assert_eq!(crop, rect(0, -16, 256, 144));
        let cropped = cut(&odd, crop);
        let at = |cx: u32, cy: u32| {
            let i = ((cy * crop.w + cx) * 4) as usize;
            [
                cropped.rgba[i],
                cropped.rgba[i + 1],
                cropped.rgba[i + 2],
                cropped.rgba[i + 3],
            ]
        };
        assert_eq!(at(249, 115), [200, 100, 50, 255], "the opaque texel");
        assert_eq!(at(250, 115), [0; 4], "past the source's right edge");
    }

    fn opaque_png(width: u32, height: u32) -> EncodedTexture {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([9, 8, 7, 255]));
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        EncodedTexture {
            format: TextureFormat::Png,
            data: data.into_inner().into(),
            premultiplied: false,
        }
    }

    #[test]
    fn an_opaque_texture_at_the_limit_is_prepared_at_its_own_size() {
        let source = opaque_png(48, 32);

        let budget = &mut LoadBudget::default();
        let prepped = prepare_textures(std::slice::from_ref(&source), 0, 48, budget).unwrap();
        assert_eq!(
            (prepped[0].texture.width, prepped[0].texture.height),
            (48, 32)
        );
        assert_eq!(prepped[0].uv_crop, None);
        assert!(
            prepped[0]
                .texture
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [9, 8, 7, 255])
        );

        let prepped = prepare_textures(&[source], 0, ROOMY, budget).unwrap();
        assert_eq!(
            (prepped[0].texture.width, prepped[0].texture.height),
            (80, 64)
        );
        assert!(prepped[0].uv_crop.is_some());
        assert_eq!(&prepped[0].texture.rgba[0..4], &[0; 4], "the skirt");
    }

    /// Whether or not halving had to premultiply first, what is kept is what
    /// decoding gives.
    #[test]
    fn preparing_keeps_the_decoded_texels() {
        let mut image = image::RgbaImage::new(64, 48);
        for (x, y, px) in image.enumerate_pixels_mut() {
            if x > 20 && y > 10 && x < 50 {
                *px = image::Rgba([x as u8 * 5, 200, y as u8 * 5, (x * 5) as u8]);
            }
        }
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let encoded = EncodedTexture {
            format: TextureFormat::Png,
            data: data.into_inner().into(),
            premultiplied: false,
        };
        let mut decoded = encoded.decode().unwrap();
        for halvings in 0..3 {
            let prepped = prepare_textures(
                std::slice::from_ref(&encoded),
                halvings,
                ROOMY,
                &mut LoadBudget::default(),
            )
            .unwrap();
            let crop = alpha_crop(&decoded, ROOMY).unwrap();
            assert_eq!(prepped[0].texture.rgba, cut(&decoded, crop).rgba);
            decoded = decoded.halved();
        }
    }

    #[test]
    fn halving_averages_light() {
        let halved = |width, height, rgba: &[u8]| {
            let texture = DecodedTexture {
                width,
                height,
                rgba: rgba.to_vec(),
            };
            let half = texture.halved();
            (half.width, half.height, half.rgba)
        };
        // One lit texel of four is a quarter of the light, which is byte 137.
        let (black, red) = ([0, 0, 0, 255], [255, 0, 0, 255]);
        assert_eq!(
            halved(2, 2, &[red, black, black, black].concat()),
            (1, 1, vec![137, 0, 0, 255])
        );
        // Alpha is linear already.
        assert_eq!(
            halved(2, 2, &[red, [0; 4], [0; 4], [0; 4]].concat()),
            (1, 1, vec![137, 0, 0, 64])
        );
        // An odd edge is dropped; the only row or column there is counts twice.
        let wide = [red, red, black, black, red].concat();
        assert_eq!(halved(5, 1, &wide), (2, 1, [red, black].concat()));
        assert_eq!(halved(1, 1, &[7, 8, 9, 10]), (1, 1, vec![7, 8, 9, 10]));
        for (width, height) in [(0, 4), (4, 0), (0, 0)] {
            assert_eq!(halved(width, height, &[]), (width, height, Vec::new()));
        }
    }

    #[test]
    fn the_uv_remap_lands_on_the_same_texel_of_the_crop() {
        use crate::Vec2;

        let mut image = image::RgbaImage::new(64, 64);
        image.put_pixel(40, 33, image::Rgba([10, 20, 30, 255]));
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let source = EncodedTexture {
            format: TextureFormat::Png,
            data: data.into_inner().into(),
            premultiplied: false,
        };

        let prepped = prepare_textures(
            std::slice::from_ref(&source),
            0,
            ROOMY,
            &mut LoadBudget::default(),
        )
        .unwrap();
        assert_eq!(prepped.len(), 1);
        assert_eq!(prepped[0].source_size, [64, 64]);
        let crop = prepped[0].uv_crop.expect("an opaque texel means a crop");
        let Crop {
            x: cx,
            y: cy,
            w: cw,
            h: ch,
        } = alpha_crop(&source.decode().unwrap(), ROOMY).expect("the same crop the prep found");
        assert_eq!(
            (prepped[0].texture.width, prepped[0].texture.height),
            (cw, ch)
        );

        let by_hand = |uv: Vec2| {
            Vec2::new(
                ((f64::from(uv.x) * 64.0 - cx as f64) / f64::from(cw)) as f32,
                ((f64::from(uv.y) * 64.0 - cy as f64) / f64::from(ch)) as f32,
            )
        };
        for uv in [
            Vec2::new(0.0, 0.0),
            Vec2::new(40.5 / 64.0, 33.5 / 64.0),
            Vec2::new(1.0, 1.0),
        ] {
            assert_eq!(crop.map(uv), by_hand(uv), "uv {uv:?}");
        }

        let inside = crop.map(Vec2::new(40.5 / 64.0, 33.5 / 64.0));
        assert!((0.0..=1.0).contains(&inside.x) && (0.0..=1.0).contains(&inside.y));
        let corner = crop.map(Vec2::ZERO);
        assert!(corner.x < 0.0 && corner.y < 0.0);
    }

    #[test]
    fn straight_alpha_lut_matches_linear_premultiplication() {
        let (decode, encoder) = (srgb::decode_table(), srgb::encoder());
        for a in 0..=255u8 {
            let alpha = f32::from(a) / 255.0;
            for c in 0..=255u8 {
                let mut pixel = [c, !c, c.wrapping_add(a), a];
                let mut expected = pixel;
                for channel in &mut expected[..3] {
                    *channel = encoder.encode(decode[usize::from(*channel)] * alpha);
                }
                premultiply_linear_into_srgb_inplace(&mut pixel);
                assert_eq!(pixel, expected, "channel {c} alpha {a}");
            }
        }
    }

    #[test]
    fn fused_premultiply_matches_the_two_pass_composition() {
        // Exhaustive: each output depends only on its own byte and the pixel's alpha.
        let mut fused: Vec<u8> = Vec::with_capacity(256 * 256 * 4);
        for a in 0..256usize {
            for c in 0..256usize {
                fused.extend_from_slice(&[c as u8, c as u8, c as u8, a as u8]);
            }
        }
        let mut two_pass = fused.clone();
        unpremultiply_srgb_inplace(&mut two_pass);
        premultiply_linear_into_srgb_inplace(&mut two_pass);
        premultiplied_srgb_to_premultiplied_linear_inplace(&mut fused);

        for (i, (f, t)) in fused
            .as_chunks::<4>()
            .0
            .iter()
            .zip(two_pass.as_chunks::<4>().0)
            .enumerate()
        {
            assert_eq!(f, t, "channel {} alpha {}", i % 256, i / 256);
        }
    }

    /// Not at every alpha: at alpha 1 dividing back multiplies quantisation
    /// error by 255, so the bound is what the encoding can promise.
    #[test]
    fn unpremultiply_linear_recovers_what_premultiply_linear_encoded() {
        for alpha in [40u8, 64, 128, 200, 254, 255] {
            let mut px = vec![210, 90, 70, alpha, 0, 255, 128, alpha];
            let straight = px.clone();
            premultiply_linear_into_srgb_inplace(&mut px);
            unpremultiply_linear_from_srgb_inplace(&mut px);
            for (i, (got, want)) in px.iter().zip(&straight).enumerate() {
                assert!(
                    got.abs_diff(*want) <= 2,
                    "alpha {alpha}, byte {i}: {got} is not {want}"
                );
            }
        }
    }

    #[test]
    fn the_two_unpremultiplies_disagree_and_only_one_fits_a_readback() {
        let mut target = vec![210, 90, 70, 255];
        target[3] = 64;
        premultiply_linear_into_srgb_inplace(&mut target);

        let mut linear = target.clone();
        unpremultiply_linear_from_srgb_inplace(&mut linear);
        assert!(
            linear[0].abs_diff(210) <= 1 && linear[1].abs_diff(90) <= 1,
            "the linear inverse recovers the texture colour: {linear:?}"
        );

        let mut bytes = target.clone();
        unpremultiply_srgb_inplace(&mut bytes);
        assert_eq!(bytes[0], 255, "the byte-space inverse saturates instead");
    }

    #[test]
    fn unpremultiply_srgb_recovers_straight_alpha() {
        let mut px = [
            200, 100, 50, 255, // fully opaque: untouched
            123, 234, 89, 0, // α=0: rgb zeroed
            64, 64, 64, 128, // α≈0.5: premul 0.5 byte → straight ≈ 0.5 sRGB = 128
            10, 5, 2, 20, // α≈8%: premul 10/20 → straight ≈ 0.5 sRGB = 128
        ];
        unpremultiply_srgb_inplace(&mut px);
        assert_eq!(&px[0..4], &[200, 100, 50, 255]);
        assert_eq!(&px[4..8], &[0, 0, 0, 0]);
        assert!((i32::from(px[4 + 4]) - 127).abs() <= 1);
        assert!((i32::from(px[5 + 4]) - 127).abs() <= 1);
        assert!((i32::from(px[6 + 4]) - 127).abs() <= 1);
        assert_eq!(px[7 + 4], 128);
        assert!((i32::from(px[12]) - 128).abs() <= 1);
        assert!((i32::from(px[13]) - 64).abs() <= 1);
        assert!((i32::from(px[14]) - 26).abs() <= 1);
        assert_eq!(px[15], 20);
    }

    #[test]
    fn unpremultiply_srgb_clamps_noise() {
        let mut px = [200u8, 100, 50, 10];
        unpremultiply_srgb_inplace(&mut px);
        assert_eq!(px, [255, 255, 255, 10]);
    }

    #[test]
    fn premultiply_linear_zeros_transparent_keeps_opaque_unchanged() {
        let mut px = [
            200, 100, 50, 255, // opaque: untouched (premultiply by 1)
            200, 100, 50, 0, // α=0: rgb zeroed
        ];
        premultiply_linear_into_srgb_inplace(&mut px);
        assert_eq!(&px[0..4], &[200, 100, 50, 255]);
        assert_eq!(&px[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn premultiply_linear_half_alpha_matches_linear_premul_then_encode() {
        // Linear premul gives ≈138; byte-space premul would give 94.
        let mut px = [188u8, 188, 188, 128];
        premultiply_linear_into_srgb_inplace(&mut px);
        for (c, &v) in px[..3].iter().enumerate() {
            assert!(
                (i32::from(v) - 138).abs() <= 1,
                "channel {c} = {v}, expected ~138",
            );
        }
        assert_eq!(px[3], 128, "alpha unchanged");
    }
}
