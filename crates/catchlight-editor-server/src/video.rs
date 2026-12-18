//! A reference video read for a clip: its frames decoded by an external
//! ffmpeg (`CATCHLIGHT_FFMPEG`, else `ffmpeg` on PATH) and the face in each
//! tracked, and its sound taken out as a WAV file. No codec is linked.

use std::io::{BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};

use catchlight_tracking::{FaceTracker, Frame};

use crate::EditorError;
use crate::clip_library::{Seen, Span};

/// Frames a second tracked, as a webcam gives Stage.
const RATE: f32 = 30.0;
/// The longest side, in pixels, a frame is tracked at.
const MAX_SIDE: u32 = 1280;
/// The longest stretch of a video one clip follows, in seconds.
pub const MAX_SECONDS: f32 = 60.0;
/// The largest video taken.
pub const MAX_VIDEO_BYTES: usize = 256 * 1024 * 1024;
/// The sound's rate: lip sync reads any, and speech needs no more.
const SOUND_RATE: u32 = 48_000;

fn bad(why: impl Into<String>) -> EditorError {
    EditorError::BadRequest(why.into())
}

fn program() -> std::ffi::OsString {
    std::env::var_os("CATCHLIGHT_FFMPEG").unwrap_or_else(|| "ffmpeg".into())
}

const fn io(error: std::io::Error) -> EditorError {
    EditorError::Io(error)
}

/// The tracker, or ffmpeg's pipe, failing on its own side.
fn failed(why: impl std::fmt::Display) -> EditorError {
    EditorError::Io(std::io::Error::other(why.to_string()))
}

/// What a clip takes from a video: each tracked frame from the span's start,
/// its length and place in the video, and its sound when asked for.
#[derive(Debug)]
pub struct Followed {
    pub seen: Vec<Seen>,
    pub seconds: f32,
    pub span: Span,
    pub sound: Option<Vec<u8>>,
}

/// An ffmpeg started on `args`, its stdout piped, or why it cannot start.
fn ffmpeg(args: &[&std::ffi::OsStr]) -> Result<std::process::Child, EditorError> {
    Command::new(program())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            bad(format!(
                "following a video needs ffmpeg on PATH, or CATCHLIGHT_FFMPEG naming it: {e}"
            ))
        })
}

/// What ffmpeg said on failing, or `fallback`.
fn said(stderr: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.lines().last().unwrap_or(fallback).to_owned()
    }
}

/// One whitespace-separated number of a PPM header.
fn header_number(reader: &mut impl Read) -> std::io::Result<Option<u32>> {
    let mut digits = String::new();
    let mut byte = [0u8];
    loop {
        if reader.read(&mut byte)? == 0 {
            return Ok(None);
        }
        match byte[0] {
            b'0'..=b'9' => digits.push(char::from(byte[0])),
            _ if digits.is_empty() => {}
            _ => return Ok(digits.parse().ok()),
        }
    }
}

/// The next binary PPM frame ffmpeg wrote: its width, height and RGB, or
/// `None` at the end.
fn next_frame(
    reader: &mut impl Read,
    rgb: &mut Vec<u8>,
) -> Result<Option<(u32, u32)>, EditorError> {
    let mut magic = [0u8; 2];
    match reader.read_exact(&mut magic) {
        Ok(()) if magic == *b"P6" => {}
        Ok(()) => return Err(bad("ffmpeg wrote a frame that is not a PPM")),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(io(e)),
    }
    let mut number = || {
        header_number(reader)
            .map_err(io)?
            .ok_or_else(|| bad("ffmpeg's frame ends in its header"))
    };
    let (width, height, max) = (number()?, number()?, number()?);
    if max != 255 || width == 0 || height == 0 || width > 8192 || height > 8192 {
        return Err(bad(format!(
            "ffmpeg wrote a {width}x{height} frame of depth {max}"
        )));
    }
    rgb.resize(width as usize * height as usize * 3, 0);
    reader.read_exact(rgb).map_err(io)?;
    Ok(Some((width, height)))
}

/// Tracks the face in each frame of `path` from `from` for `seconds`.
fn track(path: &Path, from: f32, seconds: f32) -> Result<Vec<Seen>, EditorError> {
    let scale = format!(
        "fps={RATE},scale=w='min(iw,{MAX_SIDE})':h='min(ih,{MAX_SIDE})':force_original_aspect_ratio=decrease"
    );
    let (from, seconds) = (from.to_string(), seconds.to_string());
    let mut child = ffmpeg(&[
        "-ss".as_ref(),
        from.as_ref(),
        "-t".as_ref(),
        seconds.as_ref(),
        "-i".as_ref(),
        path.as_os_str(),
        "-map".as_ref(),
        "0:v:0".as_ref(),
        "-vf".as_ref(),
        scale.as_ref(),
        "-f".as_ref(),
        "image2pipe".as_ref(),
        "-c:v".as_ref(),
        "ppm".as_ref(),
        "pipe:1".as_ref(),
    ])?;
    let stderr = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            text
        })
    });
    let tracked = (|| -> Result<Vec<Seen>, EditorError> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| failed("ffmpeg gave no output"))?;
        let mut reader = BufReader::with_capacity(1 << 20, stdout);
        let mut tracker = FaceTracker::new().map_err(failed)?;
        let mut rgb = Vec::new();
        let mut seen = Vec::new();
        while let Some((width, height)) = next_frame(&mut reader, &mut rgb)? {
            let seconds = seen.len() as f32 / RATE;
            let frame = Frame::new(width, height, &rgb).map_err(failed)?;
            let face = tracker.track(&frame, f64::from(seconds)).map_err(failed)?;
            seen.push(Seen {
                seconds,
                face: face.map(|face| face.tracked()),
            });
        }
        Ok(seen)
    })();
    if tracked.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(io)?;
    let stderr = stderr
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    let seen = tracked?;
    if !status.success() {
        return Err(bad(format!(
            "ffmpeg could not read the video: {}",
            said(&stderr, "it failed")
        )));
    }
    Ok(seen)
}

/// The sound of `path` from `from` for `seconds`, as a mono WAV file.
fn sound(path: &Path, from: f32, seconds: f32) -> Result<Vec<u8>, EditorError> {
    let out = tempfile::Builder::new()
        .suffix(".wav")
        .tempfile()
        .map_err(io)?
        .into_temp_path();
    let (from, seconds, rate) = (
        from.to_string(),
        seconds.to_string(),
        SOUND_RATE.to_string(),
    );
    let child = ffmpeg(&[
        "-ss".as_ref(),
        from.as_ref(),
        "-t".as_ref(),
        seconds.as_ref(),
        "-i".as_ref(),
        path.as_os_str(),
        "-map".as_ref(),
        "0:a:0".as_ref(),
        "-ac".as_ref(),
        "1".as_ref(),
        "-ar".as_ref(),
        rate.as_ref(),
        "-c:a".as_ref(),
        "pcm_s16le".as_ref(),
        "-y".as_ref(),
        out.as_os_str(),
    ])?;
    let done = child.wait_with_output().map_err(io)?;
    if !done.status.success() {
        let why = said(&done.stderr, "it failed");
        return Err(if why.contains("matches no streams") {
            bad("the video has no sound; leave out sound")
        } else {
            bad(format!("ffmpeg could not take the video's sound: {why}"))
        });
    }
    std::fs::read(&out).map_err(io)
}

/// Follows the face in `video` from `from` to `to` seconds, or its start
/// and end, at most [`MAX_SECONDS`]; with `with_sound`, its sound too.
pub fn follow(
    video: &[u8],
    from: Option<f32>,
    to: Option<f32>,
    with_sound: bool,
) -> Result<Followed, EditorError> {
    if video.len() > MAX_VIDEO_BYTES {
        return Err(EditorError::Limit {
            resource: "a reference video",
            limit: MAX_VIDEO_BYTES as u64,
            requested: video.len() as u64,
        });
    }
    let from = from.unwrap_or(0.0);
    if !(from.is_finite() && from >= 0.0) {
        return Err(bad("from is a time at or after the video's start"));
    }
    let to = match to {
        Some(to) if !(to.is_finite() && to > from) => {
            return Err(bad("to is a time after from"));
        }
        Some(to) if to - from > MAX_SECONDS => {
            return Err(bad(format!(
                "a clip follows at most {MAX_SECONDS} s of a video; choose a shorter span"
            )));
        }
        Some(to) => to,
        None => from + MAX_SECONDS,
    };
    // An MP4 often keeps its index at the end, which ffmpeg cannot reach in
    // a pipe, so it reads a file.
    let mut file = tempfile::NamedTempFile::new().map_err(io)?;
    std::io::Write::write_all(&mut file, video).map_err(io)?;
    let path = file.into_temp_path();
    let seen = track(&path, from, to - from)?;
    if seen.is_empty() {
        return Err(bad(format!("the video has no frames from {from} s")));
    }
    let seconds = seen.len() as f32 / RATE;
    let sound = with_sound
        .then(|| sound(&path, from, seconds))
        .transpose()?;
    Ok(Followed {
        seen,
        seconds,
        span: Span {
            from,
            to: from + seconds,
        },
        sound,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_frames_are_read_one_after_another_to_the_end() {
        let mut bytes = b"P6\n2 1\n255\n".to_vec();
        bytes.extend([1, 2, 3, 4, 5, 6]);
        bytes.extend(b"P6 1 1 255\n");
        bytes.extend([7, 8, 9]);
        let mut reader = bytes.as_slice();
        let mut rgb = Vec::new();
        assert_eq!(next_frame(&mut reader, &mut rgb).unwrap(), Some((2, 1)));
        assert_eq!(rgb, [1, 2, 3, 4, 5, 6]);
        assert_eq!(next_frame(&mut reader, &mut rgb).unwrap(), Some((1, 1)));
        assert_eq!(rgb, [7, 8, 9]);
        assert_eq!(next_frame(&mut reader, &mut rgb).unwrap(), None);
    }

    #[test]
    fn a_span_that_ends_before_it_starts_is_refused() {
        let refused = follow(b"not read", Some(3.0), Some(2.0), false);
        assert!(matches!(refused, Err(EditorError::BadRequest(_))));
        let long = follow(b"not read", Some(0.0), Some(MAX_SECONDS + 1.0), false);
        assert!(matches!(long, Err(EditorError::BadRequest(_))));
    }
}
