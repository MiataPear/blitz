//! Speech to text, on this PC.

use std::io::Read;

use flate2::read::GzDecoder;

const SPEECH_MODEL: &[u8] = include_bytes!("../models/en-ru-uk.tzf.gz");
const VOICE_DETECTOR: &[u8] = include_bytes!("../models/silero_vad.onnx.gz");
const LANGUAGE: &str = "en";

/// Audio rate [`Speech::text`] expects.
pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// Loaded speech models, about 55 MB. Drop it to give the memory back.
pub struct Speech {
    models: tinyasr::Models,
}

impl std::fmt::Debug for Speech {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Speech").finish_non_exhaustive()
    }
}

impl Speech {
    pub fn load() -> Result<Self, String> {
        let asr = unpack(SPEECH_MODEL)?;
        let vad = unpack(VOICE_DETECTOR)?;
        let models = tinyasr::Models::load(tinyasr::Files {
            asr: &asr,
            vad: &vad,
        })?;
        Ok(Self { models })
    }

    /// What was said in a finished 16 kHz mono recording. Empty when nothing was.
    #[must_use]
    pub fn text(&self, audio: &[f32]) -> String {
        let pieces =
            tinyasr::Transcription::new(&self.models, audio, &[LANGUAGE], tinyasr::DEFAULT_BEAM);
        let mut text = String::new();
        for word in pieces.flatten() {
            if !word.join && !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&word.text);
        }
        text
    }
}

fn unpack(packed: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    GzDecoder::new(packed)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("damaged speech model: {error}"))?;
    Ok(bytes)
}
