//! Speech recognition against the shipped models.

use blitz_voice::{SAMPLE_RATE, Speech, resample};

#[test]
fn silence_is_no_words() {
    let speech = Speech::load().expect("shipped models load");
    assert_eq!(speech.text(&vec![0.0; SAMPLE_RATE as usize]), "");
    assert_eq!(speech.text(&[]), "");
}

/// Set `BLITZ_VOICE_CLIP` to a 16-bit mono WAV file and `BLITZ_VOICE_SAYS` to some words in it.
#[test]
#[ignore = "needs a recording"]
fn a_recording_becomes_text() {
    let clip = std::env::var("BLITZ_VOICE_CLIP").expect("BLITZ_VOICE_CLIP");
    let says = std::env::var("BLITZ_VOICE_SAYS").expect("BLITZ_VOICE_SAYS");
    let wav = std::fs::read(clip).expect("readable clip");
    let rate = u32::from_le_bytes(wav[24..28].try_into().expect("a WAV header"));
    let data = wav.windows(4).position(|w| w == b"data").expect("samples") + 8;
    let audio: Vec<f32> = wav[data..]
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    let speech = Speech::load().expect("shipped models load");
    // Take the long way through 48 kHz, as a real microphone would.
    let recorded = resample(&audio, rate, 48_000);
    let text = speech.text(&resample(&recorded, 48_000, SAMPLE_RATE));
    println!("{text}");
    assert!(text.contains(&says), "{text}");
}
