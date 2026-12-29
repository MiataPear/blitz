//! How Bolt's ASCII butterfly moves in each state.

use std::time::Duration;

use crate::wings::GLYPHS;

/// Redraw interval while it moves: about 12 frames a second suits character art.
pub const FRAME: Duration = Duration::from_millis(83);

/// The waveform's characters from lightest to heaviest.
const RAMP: [char; 9] = ['.', ':', '-', '=', '+', '*', '#', '%', '@'];

/// What the butterfly expresses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mood {
    /// No model connected: breathes slowly.
    Resting,
    /// Ready for a task: flaps gently with a faint shimmer.
    Ready,
    /// Agents are busy: beats, and its characters ripple.
    Working,
    /// Waiting for the person: white, wings held open.
    Asking,
    /// Paused: wings folded.
    Folded,
    /// Listening: beats with the voice, whose loudness is `0.0..=1.0`.
    Listening(f32),
}

impl Mood {
    /// Whether it needs new frames.
    #[must_use]
    pub const fn moves(self) -> bool {
        !matches!(self, Self::Asking | Self::Folded)
    }

    /// Wing width at `time` seconds, from 1 (open) downwards (folded).
    #[must_use]
    pub fn wings(self, time: f32) -> f32 {
        // The same fold as the start page: 1 when open, narrowing by twice `depth`.
        let flap = |depth: f32, speed: f32| 1.0 - depth * (1.0 - (time * speed).cos());
        match self {
            Self::Resting => flap(0.05, 1.1),
            Self::Ready => flap(0.12, 2.2),
            Self::Working => flap(0.18, 6.0),
            Self::Asking => 1.0,
            Self::Folded => 0.45,
            Self::Listening(level) => 1.0 - 0.45 * level.clamp(0.0, 1.0),
        }
    }

    /// Wings when motion is reduced.
    #[must_use]
    pub const fn still_wings(self) -> f32 {
        if matches!(self, Self::Folded) {
            0.45
        } else {
            1.0
        }
    }

    /// The character to draw at a cell, and how bright it is in `0.0..=1.0`.
    #[must_use]
    pub fn cell(self, original: char, distance: f32, time: f32) -> (char, f32) {
        let wave = |speed: f32| (distance * 0.55 - time * speed).sin();
        match self {
            Self::Working => {
                let wave = wave(5.0);
                (shift(original, (wave * 2.2).round() as i32), wave.max(0.0))
            }
            Self::Listening(level) => {
                let wave = wave(6.0) * level;
                (shift(original, (wave * 3.0).round() as i32), wave.max(0.0))
            }
            Self::Ready => (original, wave(1.6).max(0.0) * 0.45),
            Self::Asking => (original, 1.0),
            Self::Resting | Self::Folded => (original, 0.0),
        }
    }
}

/// Make a wing character lighter or heavier. Others stay as they are.
fn shift(original: char, by: i32) -> char {
    let ramp = &GLYPHS[..RAMP.len()];
    let Some(at) = ramp.iter().position(|c| char::from(*c) == original) else {
        return original;
    };
    let last = RAMP.len() - 1;
    let moved = at.saturating_add_signed(by as isize).min(last);
    char::from(ramp[moved])
}

/// Characters for one waveform column, top to bottom, for a loudness in `0.0..=1.0`.
///
/// Heavy in the middle and light at the edges, like the butterfly's wings.
#[must_use]
pub fn wave_column(level: f32, rows: usize) -> Vec<char> {
    let middle = (rows as f32 - 1.0) / 2.0;
    let reach = level.clamp(0.0, 1.0) * (middle + 0.75);
    (0..rows)
        .map(|row| {
            let from_middle = (row as f32 - middle).abs();
            if from_middle < 0.5 && reach < 0.5 {
                return '.';
            }
            let inside = reach - from_middle;
            if inside <= 0.0 {
                return ' ';
            }
            let weight = (inside / (middle + 0.75) * RAMP.len() as f32) as usize;
            RAMP[weight.min(RAMP.len() - 1)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_and_paused_butterflies_hold_still() {
        for mood in [Mood::Asking, Mood::Folded] {
            assert!(!mood.moves());
            for time in [0.0, 0.7, 3.0] {
                assert!((mood.wings(time) - mood.still_wings()).abs() < 1e-6);
                assert_eq!(mood.cell('#', 4.0, time), mood.cell('#', 4.0, 0.0));
            }
        }
        assert!(Mood::Folded.still_wings() < Mood::Asking.still_wings());
    }

    #[test]
    fn only_a_busy_butterfly_changes_characters() {
        let changes = |mood: Mood| {
            (0..40_u8).any(|step| mood.cell('=', 5.0, f32::from(step) / 12.0).0 != '=')
        };
        assert!(changes(Mood::Working));
        assert!(changes(Mood::Listening(1.0)));
        assert!(!changes(Mood::Listening(0.0)));
        assert!(!changes(Mood::Ready));
        assert_eq!(Mood::Working.cell('|', 1.0, 0.3).0, '|', "body stays put");
    }

    #[test]
    fn waveform_grows_with_loudness() {
        let ink = |level| {
            wave_column(level, 5)
                .iter()
                .filter(|c| !c.is_whitespace())
                .count()
        };
        assert_eq!(wave_column(0.0, 5), [' ', ' ', '.', ' ', ' ']);
        assert_eq!(ink(1.0), 5);
        assert!(ink(0.5) > ink(0.0) && ink(0.5) < ink(1.0));
    }
}
