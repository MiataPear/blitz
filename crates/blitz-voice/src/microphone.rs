//! The default microphone, as mono audio in memory.

use std::sync::{Arc, Mutex, PoisonError};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use crate::VoiceError;

/// How often loudness is reported.
const LEVELS_PER_SECOND: u32 = 20;

/// What the audio thread reports while recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Heard {
    /// Loudness in `0.0..=1.0`.
    Level(f32),
    /// The recording reached its longest length.
    Full,
    Failed(VoiceError),
}

/// An open microphone. Dropping it closes the microphone and forgets the audio.
pub struct Microphone {
    // Dropped first, so the audio thread is gone before the audio is taken.
    stream: cpal::Stream,
    audio: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

impl Microphone {
    /// Start recording, up to `max_seconds`.
    pub fn open(
        max_seconds: u32,
        report: impl Fn(Heard) + Clone + Send + 'static,
    ) -> Result<Self, VoiceError> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(VoiceError::NoMicrophone)?;
        let supported = device.default_input_config().map_err(|e| explain(&e))?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let audio = Arc::new(Mutex::new(Vec::new()));
        let recording = Recording {
            audio: Arc::clone(&audio),
            channels: usize::from(config.channels).max(1),
            limit: config.sample_rate as usize * max_seconds as usize,
            level_every: (config.sample_rate / LEVELS_PER_SECOND).max(1) as usize,
            sum: 0.0,
            counted: 0,
            full: false,
        };
        let rate = config.sample_rate;
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, recording, report),
            SampleFormat::I16 => build::<i16>(&device, config, recording, report),
            SampleFormat::U16 => build::<u16>(&device, config, recording, report),
            SampleFormat::I32 => build::<i32>(&device, config, recording, report),
            SampleFormat::I8 => build::<i8>(&device, config, recording, report),
            SampleFormat::U8 => build::<u8>(&device, config, recording, report),
            _ => return Err(VoiceError::Failed),
        }?;
        stream.play().map_err(|e| explain(&e))?;
        Ok(Self {
            stream,
            audio,
            rate,
        })
    }

    /// Close the microphone and take the audio with its sample rate.
    #[must_use]
    pub fn finish(self) -> (Vec<f32>, u32) {
        drop(self.stream);
        let mut audio = self.audio.lock().unwrap_or_else(PoisonError::into_inner);
        (std::mem::take(&mut *audio), self.rate)
    }
}

struct Recording {
    audio: Arc<Mutex<Vec<f32>>>,
    channels: usize,
    limit: usize,
    level_every: usize,
    sum: f32,
    counted: usize,
    full: bool,
}

impl Recording {
    /// Mix one buffer down to mono and keep it.
    fn add<T>(&mut self, data: &[T], report: &impl Fn(Heard))
    where
        T: Sample,
        f32: FromSample<T>,
    {
        if self.full {
            return;
        }
        let mut audio = self.audio.lock().unwrap_or_else(PoisonError::into_inner);
        for frame in data.chunks_exact(self.channels) {
            let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
            let sample = sum / self.channels as f32;
            audio.push(sample);
            self.sum += sample * sample;
            self.counted += 1;
            if self.counted == self.level_every {
                report(Heard::Level(loudness(self.sum / self.counted as f32)));
                (self.sum, self.counted) = (0.0, 0);
            }
        }
        if audio.len() >= self.limit {
            self.full = true;
            report(Heard::Full);
        }
    }
}

/// Mean square to a `0.0..=1.0` reading in which normal speech fills most of the range.
fn loudness(mean_square: f32) -> f32 {
    let decibels = 10.0 * mean_square.max(1e-10).log10();
    ((decibels + 50.0) / 38.0).clamp(0.0, 1.0)
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut recording: Recording,
    report: impl Fn(Heard) + Clone + Send + 'static,
) -> Result<cpal::Stream, VoiceError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let failed = report.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| recording.add(data, &report),
            move |error: cpal::Error| {
                // These leave the recording running.
                let harmless = matches!(
                    error.kind(),
                    ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun
                );
                if !harmless {
                    failed(Heard::Failed(VoiceError::Interrupted));
                }
            },
            None,
        )
        .map_err(|e| explain(&e))
}

fn explain(error: &cpal::Error) -> VoiceError {
    match error.kind() {
        ErrorKind::PermissionDenied => VoiceError::NoPermission,
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => VoiceError::NoMicrophone,
        ErrorKind::DeviceBusy => VoiceError::Busy,
        _ => VoiceError::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn mixes_to_mono_reports_loudness_and_stops_at_the_limit() {
        let audio = Arc::new(Mutex::new(Vec::new()));
        let mut recording = Recording {
            audio: Arc::clone(&audio),
            channels: 2,
            limit: 4,
            level_every: 2,
            sum: 0.0,
            counted: 0,
            full: false,
        };
        let heard = RefCell::new(Vec::new());
        let report = |event| heard.borrow_mut().push(event);
        recording.add(&[1.0_f32, 0.0, 0.5, 0.5], &report);
        assert_eq!(*audio.lock().unwrap(), [0.5, 0.5]);
        assert!(matches!(heard.borrow().as_slice(), [Heard::Level(l)] if *l > 0.9));
        recording.add(&[0.0_f32; 4], &report);
        recording.add(&[0.0_f32; 4], &report);
        assert_eq!(audio.lock().unwrap().len(), 4, "nothing after the limit");
        assert_eq!(
            heard.borrow()[1..],
            [Heard::Level(0.0), Heard::Full],
            "said once"
        );
    }
}
