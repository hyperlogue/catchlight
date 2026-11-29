//! The performer's camera: its frames as RGB, whatever format it sends.

use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};

/// What the tracker is fed: large enough to read a face at arm's length,
/// small enough that every camera delivers it at speed.
const WANTED: (u32, u32, u32) = (1280, 720, 30);

/// Every format `to_rgb` decodes.
const DECODABLE: [FrameFormat; 6] = [
    FrameFormat::MJPEG,
    FrameFormat::YUYV,
    FrameFormat::NV12,
    FrameFormat::RAWRGB,
    FrameFormat::RAWBGR,
    FrameFormat::GRAY,
];

/// The format to ask of a camera offering `formats`: the highest frame rate
/// up to the wanted one, then the size nearest the wanted one by ratio, then
/// the frame rate least above the wanted one. `None`
/// when the camera offers nothing `to_rgb` decodes.
#[must_use]
pub fn choose_format(formats: &[CameraFormat]) -> Option<CameraFormat> {
    let (width, height, rate) = WANTED;
    let wanted_area = f64::from(width) * f64::from(height);
    let size_off = |format: &CameraFormat| {
        let area = f64::from(format.width()) * f64::from(format.height());
        (area / wanted_area).ln().abs()
    };
    formats
        .iter()
        .filter(|format| DECODABLE.contains(&format.format()) && format.frame_rate() > 0)
        .min_by(|a, b| {
            let short = |f: &CameraFormat| rate.saturating_sub(f.frame_rate());
            let over = |f: &CameraFormat| f.frame_rate().saturating_sub(rate);
            short(a)
                .cmp(&short(b))
                .then(size_off(a).total_cmp(&size_off(b)))
                .then(over(a).cmp(&over(b)))
        })
        .copied()
}

fn exactly(format: CameraFormat) -> RequestedFormat<'static> {
    RequestedFormat::with_formats(RequestedFormatType::Exact(format), &DECODABLE)
}

/// The formats nokhwa's `AVFoundation` backend can set without aborting.
///
/// `AVFoundation` can list a size more than once (nokhwa reports its 4:2:0
/// and 4:2:2 pixel formats alike as YUYV), and nokhwa sets a format by taking
/// the last listing of its size with the frame-rate range of any listing.
/// When that last listing lacks the rate, `AVFoundation` raises an
/// Objective-C exception and the process aborts. So only the last listing
/// of each size is offered.
#[cfg(target_os = "macos")]
fn settable_formats(index: &CameraIndex) -> Result<Vec<CameraFormat>, String> {
    use nokhwa::utils::Resolution;
    let listings = nokhwa_bindings_macos::AVCaptureDevice::new(index)
        .and_then(|device| device.supported_formats_raw())
        .map_err(|e| e.to_string())?;
    let size = |listing: &nokhwa_bindings_macos::AVCaptureDeviceFormat| {
        (listing.resolution.width, listing.resolution.height)
    };
    Ok(listings
        .iter()
        .enumerate()
        .filter(|&(at, listing)| listings[at + 1..].iter().all(|l| size(l) != size(listing)))
        .flat_map(|(_, listing)| {
            let (width, height) = size(listing);
            let resolution = Resolution::new(width.unsigned_abs(), height.unsigned_abs());
            listing
                .fps_list
                .iter()
                .map(move |&fps| CameraFormat::new(resolution, listing.fourcc, fps as u32))
        })
        .collect())
}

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
    /// Opens `choice` in the format `choose_format` picks and starts it
    /// streaming.
    pub fn open(choice: &CameraChoice) -> Result<Self, String> {
        let undecodable = || format!("{} offers no format Stage decodes", choice.name);
        #[cfg(target_os = "macos")]
        let mut camera = {
            let format =
                choose_format(&settable_formats(&choice.index)?).ok_or_else(undecodable)?;
            nokhwa::Camera::new(choice.index.clone(), exactly(format)).map_err(|e| e.to_string())?
        };
        #[cfg(not(target_os = "macos"))]
        let mut camera = {
            let any = RequestedFormat::with_formats(RequestedFormatType::None, &DECODABLE);
            let mut camera =
                nokhwa::Camera::new(choice.index.clone(), any).map_err(|e| e.to_string())?;
            // A platform that will not list formats keeps the one it opened in.
            if let Ok(formats) = camera.compatible_camera_formats() {
                let format = choose_format(&formats).ok_or_else(undecodable)?;
                if format != camera.camera_format() {
                    camera
                        .set_camera_requset(exactly(format))
                        .map_err(|e| e.to_string())?;
                }
            }
            camera
        };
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

/// The `rows` rows of a packed frame, each `row` bytes long.
///
/// `CoreVideo` pads each row to a multiple of 64 bytes and may add bytes after
/// the last row, and nokhwa passes on neither the row stride nor the padding.
/// The stride is taken as the whole frame's bytes per row rounded down to 16,
/// which survives trailing bytes short of 16 per row; anything 64 or more
/// past the row is not padding.
fn packed_rows(data: &[u8], row: usize, rows: usize) -> Option<impl Iterator<Item = &[u8]>> {
    let padded = data.len() / rows.max(1) / 16 * 16;
    let stride = if padded > row && padded - row < 64 {
        padded
    } else {
        row
    };
    let data = data.get(..(stride * rows.saturating_sub(1) + row).min(stride * rows))?;
    Some(data.chunks(stride.max(1)).map(move |line| &line[..row]))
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
        FrameFormat::RAWRGB => {
            out.extend(packed_rows(data, w * 3, h).ok_or_else(short)?.flatten());
        }
        FrameFormat::RAWBGR => out.extend(
            packed_rows(data, w * 3, h)
                .ok_or_else(short)?
                .flat_map(|row| row.as_chunks::<3>().0)
                .flat_map(|&[b, g, r]| [r, g, b]),
        ),
        FrameFormat::GRAY => out.extend(
            packed_rows(data, w, h)
                .ok_or_else(short)?
                .flatten()
                .flat_map(|&v| [v; 3]),
        ),
        FrameFormat::YUYV => {
            // Two pixels share one chroma pair.
            out.extend(
                packed_rows(data, w * 2, h)
                    .ok_or_else(short)?
                    .flat_map(|row| row.as_chunks::<4>().0)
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

    fn formats(list: &[(FrameFormat, u32, u32, u32)]) -> Vec<CameraFormat> {
        list.iter()
            .map(|&(format, width, height, rate)| {
                CameraFormat::new_from(width, height, format, rate)
            })
            .collect()
    }

    fn chosen(list: &[(FrameFormat, u32, u32, u32)]) -> Option<(FrameFormat, u32, u32, u32)> {
        choose_format(&formats(list)).map(|f| (f.format(), f.width(), f.height(), f.frame_rate()))
    }

    #[test]
    fn the_wanted_format_is_chosen_whatever_the_camera_speaks() {
        use FrameFormat::{MJPEG, NV12, YUYV};
        assert_eq!(
            chosen(&[
                (MJPEG, 640, 480, 30),
                (MJPEG, 1280, 720, 30),
                (MJPEG, 1920, 1080, 30)
            ]),
            Some((MJPEG, 1280, 720, 30))
        );
        // As AVFoundation lists cameras: no MJPEG at all.
        assert_eq!(
            chosen(&[
                (YUYV, 640, 480, 30),
                (NV12, 1280, 720, 30),
                (YUYV, 1920, 1080, 5)
            ]),
            Some((NV12, 1280, 720, 30))
        );
    }

    #[test]
    fn frame_rate_outweighs_size() {
        use FrameFormat::{MJPEG, YUYV};
        // A typical UVC camera: raw frames are slow at large sizes.
        let mixed = [
            (YUYV, 640, 480, 30),
            (YUYV, 1280, 720, 10),
            (MJPEG, 1280, 720, 30),
            (MJPEG, 1280, 720, 60),
        ];
        assert_eq!(chosen(&mixed), Some((MJPEG, 1280, 720, 30)));
        assert_eq!(chosen(&mixed[..2]), Some((YUYV, 640, 480, 30)));
        // Short of the wanted rate everywhere: the fastest, then the nearest size.
        assert_eq!(
            chosen(&[
                (YUYV, 1920, 1080, 5),
                (YUYV, 320, 240, 15),
                (YUYV, 1280, 720, 15)
            ]),
            Some((YUYV, 1280, 720, 15))
        );
    }

    #[test]
    fn size_is_judged_by_ratio() {
        // Twice the wanted area is nearer than a sixth of it.
        assert_eq!(
            chosen(&[
                (FrameFormat::YUYV, 320, 240, 30),
                (FrameFormat::YUYV, 1920, 1080, 30)
            ]),
            Some((FrameFormat::YUYV, 1920, 1080, 30))
        );
    }

    #[test]
    fn a_camera_with_nothing_decodable_has_no_choice() {
        assert_eq!(chosen(&[]), None);
        assert_eq!(chosen(&[(FrameFormat::MJPEG, 1280, 720, 0)]), None);
    }

    #[test]
    fn padded_rows_are_skipped() {
        // A 2x2 YUYV frame whose 4-byte rows are padded to 16, plus a
        // trailing partial row, as CoreVideo hands them over.
        let mut data = vec![0; 16 * 2 + 5];
        data[..4].copy_from_slice(&[235, 128, 16, 128]);
        data[16..20].copy_from_slice(&[126, 128, 126, 128]);
        let mut out = Vec::new();
        to_rgb(FrameFormat::YUYV, 2, 2, &data, &mut out).unwrap();
        let rgb = [255, 255, 255, 0, 0, 0, 128, 128, 128, 128, 128, 128];
        assert!(
            out.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2),
            "{out:?}"
        );
        // Tight rows with trailing bytes keep their stride.
        let mut tight = data[..4].to_vec();
        tight.extend_from_slice(&data[16..20]);
        tight.extend_from_slice(&[0; 3]);
        to_rgb(FrameFormat::YUYV, 2, 2, &tight, &mut out).unwrap();
        assert!(
            out.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2),
            "{out:?}"
        );
    }

    #[test]
    fn a_truncated_frame_is_refused() {
        let mut out = Vec::new();
        assert!(to_rgb(FrameFormat::YUYV, 4, 4, &[0; 8], &mut out).is_err());
        assert!(to_rgb(FrameFormat::MJPEG, 4, 4, &[0; 8], &mut out).is_err());
    }
}
