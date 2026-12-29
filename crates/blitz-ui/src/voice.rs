//! Voice input and attachments in the chat bar.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

/// Loudness readings kept for the waveform; more than the widest pill shows.
const MAX_LEVELS: usize = 96;

/// What the app should do with the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceCommand {
    Start,
    /// Close the microphone and turn what was said into text.
    Finish,
    /// Close the microphone and forget what was said.
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoicePhase {
    Listening,
    Transcribing,
}

/// An open voice pill.
#[derive(Debug, Clone)]
pub struct VoiceInput {
    pub phase: VoicePhase,
    pub started: Instant,
    /// Oldest first, each in `0.0..=1.0`.
    levels: VecDeque<f32>,
}

impl VoiceInput {
    #[must_use]
    pub const fn new(started: Instant) -> Self {
        Self {
            phase: VoicePhase::Listening,
            started,
            levels: VecDeque::new(),
        }
    }

    pub fn push_level(&mut self, level: f32) {
        if self.levels.len() == MAX_LEVELS {
            self.levels.pop_front();
        }
        self.levels.push_back(level.clamp(0.0, 1.0));
    }

    /// Loudness `age` readings ago; 0 is the newest. Silent before recording began.
    #[must_use]
    pub fn level(&self, age: usize) -> f32 {
        self.levels
            .len()
            .checked_sub(age + 1)
            .and_then(|at| self.levels.get(at))
            .copied()
            .unwrap_or(0.0)
    }

    /// Time since the microphone opened, as `m:ss`.
    #[must_use]
    pub fn timer(&self, now: Instant) -> String {
        let secs = now.saturating_duration_since(self.started).as_secs();
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// A file picked to go with the next message. Only its name and place are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub path: PathBuf,
    pub name: String,
}

impl Attachment {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        Self { path, name }
    }
}
