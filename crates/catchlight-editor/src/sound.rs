//! A review clip's sound through the platform's audio output, started
//! afresh at each [`SoundCue`] so it stays in step with the timeline. With
//! no output device, as in a headless run, clips play silent.

use std::sync::Arc;

use catchlight_editor_workbench::room::clips::SoundCue;
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

/// Where a voice is, read at the output's own rate.
struct Reader {
    samples: Arc<[f32]>,
    /// Voice samples per output frame.
    step: f64,
    /// In voice samples.
    at: f64,
    looping: Option<(f64, f64)>,
}

impl Reader {
    fn new(cue: &SoundCue, output_rate: u32) -> Self {
        let rate = f64::from(cue.voice.sample_rate);
        Self {
            samples: Arc::clone(&cue.voice.samples),
            step: rate / f64::from(output_rate.max(1)),
            at: f64::from(cue.from) * rate,
            looping: cue
                .looping
                .map(|(a, b)| (f64::from(a) * rate, f64::from(b) * rate))
                .filter(|(a, b)| b > a),
        }
    }

    /// The next sample, linearly between the voice's own.
    fn next(&mut self) -> f32 {
        if let Some((a, b)) = self.looping
            && self.at >= b
        {
            self.at = a + (self.at - b) % (b - a);
        }
        let i = self.at.floor();
        let t = (self.at - i) as f32;
        let i = i as usize;
        let here = self.samples.get(i).copied().unwrap_or(0.0);
        let next = self.samples.get(i + 1).copied().unwrap_or(0.0);
        self.at += self.step;
        here + (next - here) * t
    }
}

/// What the output last heard, so a cue already playing is left alone.
type Playing = (u64, u64);

#[derive(Default)]
pub struct Sound {
    /// `None` until a cue first needs it.
    output: Option<Option<(cpal::Device, StreamConfig, SampleFormat)>>,
    stream: Option<(Playing, Stream)>,
}

impl std::fmt::Debug for Sound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sound")
            .field("playing", &self.stream.as_ref().map(|(playing, _)| playing))
            .finish_non_exhaustive()
    }
}

impl Sound {
    /// Plays `cue`, or stops when there is none.
    pub fn follow(&mut self, cue: Option<SoundCue>) {
        let Some(cue) = cue else {
            self.stream = None;
            return;
        };
        let playing = (cue.held, cue.epoch);
        if self.stream.as_ref().is_some_and(|(now, _)| *now == playing) {
            return;
        }
        self.stream = None;
        let Some((device, config, format)) = self.output.get_or_insert_with(open).as_ref() else {
            return;
        };
        let reader = Reader::new(&cue, config.sample_rate);
        let channels = usize::from(config.channels);
        let stream = match *format {
            SampleFormat::F32 => start::<f32>(device, config, reader, channels),
            SampleFormat::I16 => start::<i16>(device, config, reader, channels),
            SampleFormat::U16 => start::<u16>(device, config, reader, channels),
            SampleFormat::I32 => start::<i32>(device, config, reader, channels),
            other => {
                tracing::info!("the sound output takes {other:?} samples; clips play silent");
                None
            }
        };
        self.stream = stream.map(|stream| (playing, stream));
    }
}

fn open() -> Option<(cpal::Device, StreamConfig, SampleFormat)> {
    let Some(device) = cpal::default_host().default_output_device() else {
        tracing::info!("no sound output; clips play silent");
        return None;
    };
    match device.default_output_config() {
        Ok(supported) => Some((device, supported.config(), supported.sample_format())),
        Err(error) => {
            tracing::info!(
                "the sound output will not say how it plays ({error}); clips play silent"
            );
            None
        }
    }
}

fn start<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut reader: Reader,
    channels: usize,
) -> Option<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let stream = device
        .build_output_stream::<T, _, _>(
            *config,
            move |out: &mut [T], _| {
                for frame in out.chunks_mut(channels.max(1)) {
                    let sample = T::from_sample(reader.next());
                    frame.fill(sample);
                }
            },
            |error| tracing::debug!("sound output: {error}"),
            None,
        )
        .inspect_err(|error| tracing::info!("no sound stream ({error}); clips play silent"))
        .ok()?;
    stream
        .play()
        .inspect_err(|error| tracing::info!("the sound stream will not play ({error})"))
        .ok()?;
    Some(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_editor_workbench::room::clips::Voice;

    fn cue(samples: Vec<f32>, rate: u32, from: f32, looping: Option<(f32, f32)>) -> SoundCue {
        SoundCue {
            held: 1,
            epoch: 1,
            voice: Voice {
                sample_rate: rate,
                channels: 1,
                samples: samples.into(),
            },
            from,
            looping,
        }
    }

    #[test]
    fn a_voice_is_read_from_its_start_at_the_outputs_rate() {
        let mut reader = Reader::new(&cue(vec![0.0, 1.0, 2.0, 3.0], 4, 0.25, None), 8);
        let read: Vec<f32> = (0..5).map(|_| reader.next()).collect();
        assert_eq!(read, [1.0, 1.5, 2.0, 2.5, 3.0]);
        assert_eq!(reader.next(), 1.5, "towards silence past its end");
        assert_eq!(reader.next(), 0.0);
    }

    #[test]
    fn a_loop_goes_back_to_its_start() {
        let mut reader = Reader::new(&cue(vec![0.0, 1.0, 2.0, 3.0], 1, 1.0, Some((1.0, 3.0))), 1);
        let read: Vec<f32> = (0..5).map(|_| reader.next()).collect();
        assert_eq!(read, [1.0, 2.0, 1.0, 2.0, 1.0]);
    }
}
