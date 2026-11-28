//! The performer's camera: its frames as RGB, whatever format it sends.

use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
    Resolution,
};

/// What the tracker is fed: large enough to read a face at arm's length,
/// small enough that every camera delivers it at speed.
const WANTED: (u32, u32, u32) = (1280, 720, 30);

/// One frame as tightly packed RGB rows, the top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Where a show's tracking gets its frames. `next` waits for a frame; `None`
/// is the end of the source.
pub trait Frames {
    fn next(&mut self, frame: &mut RgbFrame) -> Result<Option<()>, String>;
}

/// A camera the machine has, as a performer would pick it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraChoice {
    pub name: String,
    index: CameraIndex,
}

/// The cameras attached now. Empty when the platform refuses to list them.
#[must_use]
pub fn cameras() -> Vec<CameraChoice> {
    nokhwa::query(ApiBackend::Auto)
        .unwrap_or_default()
        .into_iter()
        .map(|info| CameraChoice {
            name: info.human_name(),
            index: info.index().clone(),
        })
        .collect()
}

pub struct Camera {
    camera: nokhwa::Camera,
}

impl std::fmt::Debug for Camera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Camera")
            .field("format", &self.camera.camera_format())
            .finish_non_exhaustive()
    }
}

impl Camera {
    /// Opens `choice` and starts it streaming.
    pub fn open(choice: &CameraChoice) -> Result<Self, String> {
        let (width, height, rate) = WANTED;
        let wanted = CameraFormat::new(Resolution::new(width, height), FrameFormat::MJPEG, rate);
        let format = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Closest(wanted));
        let mut camera =
            nokhwa::Camera::new(choice.index.clone(), format).map_err(|e| e.to_string())?;
        camera.open_stream().map_err(|e| e.to_string())?;
        Ok(Self { camera })
    }
}

impl Frames for Camera {
    fn next(&mut self, frame: &mut RgbFrame) -> Result<Option<()>, String> {
        let buffer = self.camera.frame().map_err(|e| e.to_string())?;
        let size = buffer.resolution();
        frame.width = size.width();
        frame.height = size.height();
        to_rgb(
            buffer.source_frame_format(),
            frame.width,
            frame.height,
            buffer.buffer(),
            &mut frame.pixels,
        )?;
        Ok(Some(()))
    }
}

/// BT.601 limited-range YCbCr, as cameras send it.
fn rgb_of(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let y = 1.164 * (f32::from(y) - 16.0);
    let (cb, cr) = (f32::from(cb) - 128.0, f32::from(cr) - 128.0);
    [y + 1.596 * cr, y - 0.392 * cb - 0.813 * cr, y + 2.017 * cb]
        .map(|v| v.round().clamp(0.0, 255.0) as u8)
}

/// Decodes one `width` x `height` camera frame into RGB, replacing `out`.
pub fn to_rgb(
    format: FrameFormat,
    width: u32,
    height: u32,
    data: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let (w, h) = (width as usize, height as usize);
    let short = || {
        format!(
            "a {width}x{height} {format} frame came {} bytes long",
            data.len()
        )
    };
    out.clear();
    match format {
        FrameFormat::MJPEG => {
            let image = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                .map_err(|e| e.to_string())?;
            if (image.width(), image.height()) != (width, height) {
                return Err(short());
            }
            out.extend_from_slice(&image.into_rgb8());
        }
        FrameFormat::RAWRGB => out.extend_from_slice(data.get(..w * h * 3).ok_or_else(short)?),
        FrameFormat::RAWBGR => {
            let pixels = data.get(..w * h * 3).ok_or_else(short)?;
            out.extend(
                pixels
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .flat_map(|&[b, g, r]| [r, g, b]),
            );
        }
        FrameFormat::GRAY => {
            let pixels = data.get(..w * h).ok_or_else(short)?;
            out.extend(pixels.iter().flat_map(|&v| [v; 3]));
        }
        FrameFormat::YUYV => {
            // Two pixels share one chroma pair.
            let pairs = data.get(..w * h * 2).ok_or_else(short)?;
            out.extend(
                pairs
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[y0, cb, y1, cr]| [rgb_of(y0, cb, cr), rgb_of(y1, cb, cr)])
                    .flatten(),
            );
        }
        FrameFormat::NV12 => {
            // A full plane of luma, then one interleaved chroma pair per
            // two-by-two block.
            let chroma_rows = h.div_ceil(2);
            let chroma_stride = w.div_ceil(2) * 2;
            let (luma, chroma) = data
                .get(..w * h + chroma_stride * chroma_rows)
                .ok_or_else(short)?
                .split_at(w * h);
            for row in 0..h {
                for col in 0..w {
                    let pair = (row / 2) * chroma_stride + (col / 2) * 2;
                    out.extend(rgb_of(luma[row * w + col], chroma[pair], chroma[pair + 1]));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_raw_format_decodes_to_the_same_rgb() {
        // Two by two: white, black on top; mid grey twice below.
        let rgb = [255, 255, 255, 0, 0, 0, 128, 128, 128, 128, 128, 128];
        let mut out = Vec::new();
        let mut decoded = |format, data: &[u8]| {
            to_rgb(format, 2, 2, data, &mut out).unwrap();
            out.clone()
        };
        assert_eq!(decoded(FrameFormat::RAWRGB, &rgb), rgb);
        assert_eq!(decoded(FrameFormat::RAWBGR, &rgb), rgb);
        assert_eq!(decoded(FrameFormat::GRAY, &[255, 0, 128, 128]), rgb);
        let near = |got: Vec<u8>| got.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(near(decoded(
            FrameFormat::YUYV,
            &[235, 128, 16, 128, 126, 128, 126, 128]
        )));
        assert!(near(decoded(
            FrameFormat::NV12,
            &[235, 16, 126, 126, 128, 128]
        )));
    }

    #[test]
    fn a_truncated_frame_is_refused() {
        let mut out = Vec::new();
        assert!(to_rgb(FrameFormat::YUYV, 4, 4, &[0; 8], &mut out).is_err());
        assert!(to_rgb(FrameFormat::MJPEG, 4, 4, &[0; 8], &mut out).is_err());
    }
}
