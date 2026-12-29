//! Convert microphone audio to the rate speech recognition expects.

use std::f32::consts::PI;

/// Zero crossings of the filter on each side; enough to keep speech clean.
const REACH: f32 = 12.0;

/// Resample mono audio with a windowed-sinc filter, removing what the new rate cannot hold.
#[must_use]
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    // Cut off just below the lower of the two rates' limits.
    let cutoff = (f64::from(to) / f64::from(from)).min(1.0) as f32 * 0.94;
    let half = REACH / cutoff;
    let length = (input.len() as f64 / step) as usize;
    (0..length)
        .map(|index| {
            let center = index as f64 * step;
            let first = (center - f64::from(half)).ceil().max(0.0) as usize;
            let last = ((center + f64::from(half)) as usize).min(input.len() - 1);
            let (mut sum, mut weights) = (0.0, 0.0);
            for (at, sample) in input.iter().enumerate().take(last + 1).skip(first) {
                let x = (at as f64 - center) as f32;
                let phase = PI * x * cutoff;
                let sinc = if phase.abs() < 1e-4 {
                    1.0
                } else {
                    phase.sin() / phase
                };
                let window = 0.5 + 0.5 * (PI * x / half).cos();
                sum += sample * sinc * window;
                weights += sinc * window;
            }
            if weights.abs() < 1e-6 {
                0.0
            } else {
                sum / weights
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f32, rate: u32) -> Vec<f32> {
        (0..rate)
            .map(|n| (2.0 * PI * hertz * n as f32 / rate as f32).sin())
            .collect()
    }

    fn loudness(audio: &[f32]) -> f32 {
        let middle = &audio[audio.len() / 4..audio.len() * 3 / 4];
        (middle.iter().map(|s| s * s).sum::<f32>() / middle.len() as f32).sqrt()
    }

    #[test]
    fn keeps_speech_and_removes_what_would_alias() {
        for rate in [44_100, 48_000] {
            let speech = resample(&tone(1000.0, rate), rate, 16_000);
            assert!(speech.len().abs_diff(16_000) <= 1);
            assert!((loudness(&speech) - 0.707).abs() < 0.02);
            let hiss = resample(&tone(10_000.0, rate), rate, 16_000);
            assert!(loudness(&hiss) < 0.01, "{}", loudness(&hiss));
        }
    }

    #[test]
    fn headset_audio_is_stretched_and_odd_input_is_safe() {
        assert_eq!(resample(&tone(500.0, 8000), 8000, 16_000).len(), 16_000);
        assert!(resample(&[], 48_000, 16_000).is_empty());
        assert_eq!(resample(&[0.5], 16_000, 16_000), [0.5]);
        assert!(resample(&[0.5], 48_000, 16_000).is_empty());
    }
}
