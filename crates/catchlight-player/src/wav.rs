//! Reading a voice from a WAV file: 16-bit or float PCM, mono or stereo,
//! at any rate.

use std::sync::Arc;

/// Why a WAV file was refused, worded for the person who sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavError(String);

impl std::fmt::Display for WavError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WavError {}

fn refuse(why: impl Into<String>) -> WavError {
    WavError(why.into())
}

/// A decoded voice: its samples mixed down to mono, in -1..1.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub sample_rate: u32,
    /// As the file had them, before the mix down.
    pub channels: u16,
    /// Shared, so a voice is cloned without copying its samples.
    pub samples: Arc<[f32]>,
}

impl Voice {
    #[must_use]
    pub fn duration(&self) -> f32 {
        self.samples.len() as f32 / self.sample_rate as f32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Pcm16,
    Float32,
    Float64,
}

impl Encoding {
    const fn bytes(self) -> usize {
        match self {
            Self::Pcm16 => 2,
            Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }

    fn sample(self, bytes: &[u8]) -> f32 {
        match self {
            Self::Pcm16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
            Self::Float32 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            Self::Float64 => {
                let mut eight = [0; 8];
                eight.copy_from_slice(&bytes[..8]);
                f64::from_le_bytes(eight) as f32
            }
        }
    }
}

const PCM: u16 = 1;
const FLOAT: u16 = 3;
/// The format is named by the first two bytes of the subformat GUID.
const EXTENSIBLE: u16 = 0xfffe;

struct Format {
    encoding: Encoding,
    channels: u16,
    sample_rate: u32,
}

const fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

const fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn format(chunk: &[u8]) -> Result<Format, WavError> {
    if chunk.len() < 16 {
        return Err(refuse("the WAV format chunk is cut short"));
    }
    let mut tag = u16_at(chunk, 0);
    let channels = u16_at(chunk, 2);
    let sample_rate = u32_at(chunk, 4);
    let bits = u16_at(chunk, 14);
    if tag == EXTENSIBLE {
        if chunk.len() < 26 {
            return Err(refuse("the WAV extensible format chunk is cut short"));
        }
        tag = u16_at(chunk, 24);
    }
    let encoding = match (tag, bits) {
        (PCM, 16) => Encoding::Pcm16,
        (FLOAT, 32) => Encoding::Float32,
        (FLOAT, 64) => Encoding::Float64,
        (PCM, bits) => {
            return Err(refuse(format!(
                "the WAV holds {bits}-bit PCM; send 16-bit PCM or float samples"
            )));
        }
        (FLOAT, bits) => return Err(refuse(format!("the WAV holds {bits}-bit float samples"))),
        (tag, _) => {
            return Err(refuse(format!(
                "the WAV is compressed (format {tag:#06x}); send 16-bit PCM or float samples"
            )));
        }
    };
    if !matches!(channels, 1 | 2) {
        return Err(refuse(format!(
            "the WAV has {channels} channels; send mono or stereo"
        )));
    }
    if sample_rate == 0 {
        return Err(refuse("the WAV's sample rate is 0"));
    }
    Ok(Format {
        encoding,
        channels,
        sample_rate,
    })
}

/// Decodes a RIFF WAVE file. Anything but 16-bit PCM or 32- or 64-bit float,
/// in one or two channels, is refused, as is a file with no samples.
pub fn read_wav(bytes: &[u8]) -> Result<Voice, WavError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(refuse("not a WAV file: it has no RIFF WAVE header"));
    }
    let mut at = 12;
    let mut found = None;
    let mut data = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(bytes, at + 4) as usize;
        let body = at + 8;
        // A streamed file may leave the size unset; the data runs to the end.
        let end = body.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " => found = Some(format(&bytes[body..end])?),
            b"data" => {
                data = Some(&bytes[body..end]);
                break;
            }
            _ => {}
        }
        at = end + (size & 1);
    }
    let format = found.ok_or_else(|| refuse("the WAV has no format chunk before its data"))?;
    let data = data.ok_or_else(|| refuse("the WAV has no data chunk"))?;
    let width = format.encoding.bytes() * usize::from(format.channels);
    let frames = data.len() / width;
    if frames == 0 {
        return Err(refuse("the WAV holds no samples"));
    }
    let samples: Arc<[f32]> = data
        .chunks_exact(width)
        .map(|frame| {
            let one = format.encoding.bytes();
            let sum: f32 = frame
                .chunks_exact(one)
                .map(|s| format.encoding.sample(s))
                .sum();
            let mixed = sum / f32::from(format.channels);
            if mixed.is_finite() { mixed } else { 0.0 }
        })
        .collect();
    Ok(Voice {
        sample_rate: format.sample_rate,
        channels: format.channels,
        samples,
    })
}

/// A WAV file of `samples` in -1..1 as 16-bit PCM in `channels` identical
/// channels, for tests and tools that write a voice.
#[must_use]
pub fn write_wav(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<u8> {
    let data_len = samples.len() * 2 * usize::from(channels);
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&PCM.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2 * u32::from(channels)).to_le_bytes());
    out.extend_from_slice(&(2 * channels).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        for _ in 0..channels {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float_wav(samples: &[f32], channels: u16, extensible: bool) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&(if extensible { EXTENSIBLE } else { FLOAT }).to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&22_050u32.to_le_bytes());
        fmt.extend_from_slice(&(22_050 * 4 * u32::from(channels)).to_le_bytes());
        fmt.extend_from_slice(&(4 * channels).to_le_bytes());
        fmt.extend_from_slice(&32u16.to_le_bytes());
        if extensible {
            fmt.extend_from_slice(&22u16.to_le_bytes());
            fmt.extend_from_slice(&32u16.to_le_bytes());
            fmt.extend_from_slice(&0u32.to_le_bytes());
            fmt.extend_from_slice(&FLOAT.to_le_bytes());
            fmt.extend_from_slice(&[0; 14]);
        }
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        // An odd-sized chunk before the format is skipped with its pad byte.
        out.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        out.extend_from_slice(&fmt);
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn pcm_and_float_in_one_or_two_channels_read_as_mono() {
        let pcm = read_wav(&write_wav(&[0.5, -0.25, 0.0], 16_000, 2)).unwrap();
        assert_eq!((pcm.sample_rate, pcm.channels), (16_000, 2));
        assert_eq!(pcm.samples.len(), 3);
        assert!((pcm.samples[0] - 0.5).abs() < 1e-4, "{:?}", pcm.samples);
        assert!((pcm.duration() - 3.0 / 16_000.0).abs() < 1e-9);

        let stereo = read_wav(&float_wav(&[1.0, 0.0, -0.5, -0.5], 2, false)).unwrap();
        assert_eq!(&*stereo.samples, &[0.5, -0.5]);
        let mono = read_wav(&float_wav(&[0.25, 0.75], 1, true)).unwrap();
        assert_eq!((mono.sample_rate, mono.channels), (22_050, 1));
        assert_eq!(&*mono.samples, &[0.25, 0.75]);
    }

    #[test]
    fn what_is_not_plain_pcm_or_float_is_refused_with_its_reason() {
        let mut eight_bit = write_wav(&[0.0; 4], 8000, 1);
        eight_bit[34] = 8;
        assert!(read_wav(&eight_bit).unwrap_err().0.contains("8-bit PCM"));
        let mut surround = write_wav(&[0.0; 4], 8000, 1);
        surround[22] = 6;
        assert!(read_wav(&surround).unwrap_err().0.contains("6 channels"));
        let mut compressed = write_wav(&[0.0; 4], 8000, 1);
        compressed[20] = 0x55;
        assert!(read_wav(&compressed).unwrap_err().0.contains("compressed"));
        assert!(read_wav(b"ID3 not a wav").is_err());
        assert!(
            read_wav(&write_wav(&[], 8000, 1))
                .unwrap_err()
                .0
                .contains("no samples")
        );
    }
}
