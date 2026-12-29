//! Single-field text editing model shared by the address bar, search box, and AI prompt.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// Stands in for each character of a hidden field.
const DOT: &str = "•";

/// Caret movements supported by [`TextField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

/// Editable text with a caret, a selection, and in-progress IME composition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    text: String,
    caret: usize,
    anchor: usize,
    preedit: String,
}

impl TextField {
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub const fn caret(&self) -> usize {
        self.caret
    }

    #[must_use]
    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    /// The same field with every character shown as a dot, for keys and passwords.
    #[must_use]
    pub fn masked(&self) -> Self {
        let dots = |text: &str| DOT.repeat(text.graphemes(true).count());
        let at = |byte: usize| self.text[..byte].graphemes(true).count() * DOT.len();
        Self {
            text: dots(&self.text),
            caret: at(self.caret),
            anchor: at(self.anchor),
            preedit: dots(&self.preedit),
        }
    }

    /// The byte that a byte in [`Self::masked`] stands for.
    #[must_use]
    pub fn unmasked(&self, byte: usize) -> usize {
        let mut starts = self.text.grapheme_indices(true).map(|(at, _)| at);
        starts.nth(byte / DOT.len()).unwrap_or(self.text.len())
    }

    /// Text as displayed, with any IME composition inserted at the caret.
    #[must_use]
    pub fn display(&self) -> String {
        let mut shown = self.text.clone();
        shown.insert_str(self.caret, &self.preedit);
        shown
    }

    /// Replace the content and put the caret at the end.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.preedit.clear();
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    #[must_use]
    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn set_preedit(&mut self, preedit: impl Into<String>) {
        self.preedit = preedit.into();
    }

    /// Insert typed or pasted text, replacing the selection. Line breaks become spaces.
    pub fn insert(&mut self, text: &str) {
        let clean: String = text
            .replace("\r\n", " ")
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .filter(|c| !c.is_control())
            .collect();
        let range = self.selection();
        self.text.replace_range(range.clone(), &clean);
        self.caret = range.start + clean.len();
        self.anchor = self.caret;
        self.preedit.clear();
    }

    /// Delete the selection, or whatever `motion` would travel over.
    pub fn delete(&mut self, motion: Motion) {
        if self.selection().is_empty() {
            self.caret = self.target(motion);
        }
        let range = self.selection();
        self.text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = self.caret;
    }

    /// Move the caret, extending the selection when `extend` is set.
    pub fn go(&mut self, motion: Motion, extend: bool) {
        let selection = self.selection();
        self.caret = match motion {
            Motion::Left if !extend && !selection.is_empty() => selection.start,
            Motion::Right if !extend && !selection.is_empty() => selection.end,
            _ => self.target(motion),
        };
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Place the caret at a byte offset, rounding down to a character boundary.
    pub fn place(&mut self, byte: usize, extend: bool) {
        let mut byte = byte.min(self.text.len());
        while !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        self.caret = byte;
        if !extend {
            self.anchor = byte;
        }
    }

    fn target(&self, motion: Motion) -> usize {
        let before = &self.text[..self.caret];
        let after = &self.text[self.caret..];
        match motion {
            Motion::Left => before
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i),
            Motion::Right => self.caret + after.graphemes(true).next().map_or(0, str::len),
            Motion::WordLeft => before
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(i, _)| i),
            Motion::WordRight => after
                .unicode_word_indices()
                .next()
                .map_or(self.text.len(), |(i, word)| self.caret + i + word.len()),
            Motion::Start => 0,
            Motion::End => self.text.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_the_selection() {
        let mut field = TextField::default();
        field.set("servo.org");
        field.select_all();
        field.insert("rust-lang.org");
        assert_eq!(field.text(), "rust-lang.org");
        assert_eq!(field.caret(), 13);
    }

    #[test]
    fn deletes_whole_graphemes_and_words() {
        let mut field = TextField::default();
        field.set("hi 👩‍👩‍👧");
        field.delete(Motion::Left);
        assert_eq!(field.text(), "hi ");
        field.set("fast rust browser");
        field.delete(Motion::WordLeft);
        assert_eq!(field.text(), "fast rust ");
    }

    #[test]
    fn arrows_collapse_a_selection_to_its_edge() {
        let mut field = TextField::default();
        field.set("blitz");
        field.select_all();
        field.go(Motion::Left, false);
        assert_eq!(field.caret(), 0);
        field.go(Motion::Right, true);
        assert_eq!(field.selected_text(), "b");
    }

    #[test]
    fn pasted_line_breaks_become_spaces() {
        let mut field = TextField::default();
        field.insert("two\r\nlines\u{7}");
        assert_eq!(field.text(), "two lines");
    }

    #[test]
    fn composition_is_shown_but_not_committed() {
        let mut field = TextField::default();
        field.set("vit");
        field.go(Motion::Left, false);
        field.set_preedit("ệ");
        assert_eq!(field.display(), "việt");
        assert_eq!(field.text(), "vit");
    }
}
