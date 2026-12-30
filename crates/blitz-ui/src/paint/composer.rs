//! The chat bar: attachments, message, and the mic that stretches into a voice pill.

use femtovg::Color;

use crate::butterfly::wave_column;
use crate::geometry::{Corner, Rect, tabbed_box_path};
use crate::icons::Icon;
use crate::paint::Painter;
use crate::paint::list::Ink;
use crate::scene::{AiPanel, LABEL, PROMPT_TEXT, Target};
use crate::state::{PROMPT_LINE, first_visible_line, line_of};
use crate::text::{Face, TextStyle};
use crate::theme::{self, mix, with_alpha};
use crate::voice::{VoiceInput, VoicePhase};

const WAVE_ROWS: usize = 5;
const WAVE_TEXT: TextStyle = TextStyle::new(Face::Mono, 9.0);
/// Column width and row height of the waveform's characters.
const WAVE_CELL: (f32, f32) = (5.4, 6.0);
const TIMER_TEXT: TextStyle = TextStyle::new(Face::Mono, 12.0);

/// The rectangle a share `t` of the way from `from` to `to`.
fn between(from: Rect, to: Rect, t: f32) -> Rect {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Rect::new(
        lerp(from.x, to.x),
        lerp(from.y, to.y),
        lerp(from.w, to.w),
        lerp(from.h, to.h),
    )
}

impl Painter<'_> {
    pub(crate) fn ai_message_box(&mut self, panel: &AiPanel) {
        let rect = panel.composer;
        let focused = self.ui.editing() == Some(Target::Prompt);
        let radius = theme::RADIUS_COMPOSER;
        if let Some(tab) = panel.joined_tab() {
            // Already filled, under the tab's icon and title.
            if focused {
                // Drawn inside the edge, like other borders.
                let tab = Rect::new(tab.x + 1.0, tab.y + 1.0, tab.w - 2.0, tab.h);
                let path = tabbed_box_path(rect.inset(1.0), tab, radius - 1.0);
                self.list.path(path, Ink::line(theme::ACCENT_MAIN, 2.0));
            }
        } else {
            self.shape(rect, radius, Corner::Round, theme::SURFACE_TOOLBAR);
            if focused {
                self.border(rect, radius, Corner::Round, theme::ACCENT_MAIN, 2.0);
            }
        }
        self.attachment_chips(panel);

        // Typed text and buttons fade out as the pill covers them.
        let stretched = self.ui.voice_motion.value(self.now);
        if stretched < 1.0 {
            self.list.save();
            self.list.set_alpha(1.0 - stretched);
            self.ai_prompt(panel.prompt, focused, panel.placeholder);
            self.bar_button(Target::AiAttach, panel.attach, Icon::Attach);
            self.bar_button(Target::AiMic, panel.mic, Icon::Mic);
            self.list.restore();
        }
        if stretched > 0.0 {
            self.voice_pill(panel, stretched);
        }
        self.send_button(panel);
    }

    fn bar_button(&mut self, target: Target, rect: Rect, icon: Icon) {
        let (cx, cy) = rect.center();
        let enabled = self.enabled(target);
        let hovered = self.hovered(target);
        let scale = self.press_scale(target);
        self.scaled((cx, cy), scale, |p| {
            if hovered {
                p.circle(cx, cy, 18.0, theme::SURFACE_CONTROL);
            }
            let tint = if enabled {
                theme::ICON_NEUTRAL
            } else {
                theme::STROKE_WINDOW
            };
            p.icon(icon, Rect::centered(cx, cy, 18.0, 18.0), Some(tint));
        });
    }

    fn send_button(&mut self, panel: &AiPanel) {
        let (cx, cy) = panel.send.center();
        let voice = self.ui.state.voice.as_ref().map(|voice| voice.phase);
        let is_answering = panel.status.is_answering();
        let hovered = self.hovered(Target::Send);
        let pressed = self.pressed(Target::Send);
        let scale = self.press_scale(Target::Send);
        let (icon, active) = match voice {
            Some(phase) => (Icon::CheckSmall, phase == VoicePhase::Listening),
            None => (Icon::ArrowUp, panel.send_ready),
        };
        self.scaled((cx, cy), scale, |p| {
            let place = Rect::centered(cx, cy, 16.0, 16.0);
            if voice.is_none() && is_answering {
                p.circle(cx, cy, 18.0, theme::SURFACE_CONTROL);
                p.icon(Icon::Stop, place, Some(theme::TEXT_PRIMARY));
            } else if active {
                p.circle(cx, cy, 18.0, theme::ACCENT_MAIN);
                if pressed {
                    p.circle(cx, cy, 18.0, Color::rgbaf(0.0, 0.0, 0.0, 0.18));
                } else if hovered {
                    p.circle(cx, cy, 18.0, Color::rgbaf(0.0, 0.0, 0.0, 0.08));
                }
                p.icon(icon, place, Some(theme::ICON_ON_ACCENT));
            } else {
                p.circle(cx, cy, 18.0, theme::SURFACE_CONTROL);
                p.icon(icon, place, Some(theme::TEXT_MUTED));
            }
        });
    }

    fn attachment_chips(&mut self, panel: &AiPanel) {
        for (index, chip) in panel.attachments.iter().enumerate() {
            if chip.rect.w <= 0.0 {
                continue;
            }
            let rect = chip.rect;
            self.shape(rect, 10.0, Corner::Round, theme::SURFACE_CONTROL);
            self.icon(Icon::Document, rect.child(9.0, 7.0, 16.0, 16.0), None);
            self.text(
                &chip.label,
                LABEL,
                theme::TEXT_PRIMARY,
                rect.x + 30.0,
                rect.y + 7.0,
            );
            let (cx, cy) = (rect.right() - 16.0, rect.center().1);
            if self.hovered(Target::AiRemoveAttachment(index)) {
                self.circle(cx, cy, 10.0, theme::STROKE_WINDOW);
            }
            self.icon(
                Icon::Close,
                Rect::centered(cx, cy, 14.0, 14.0),
                Some(theme::ICON_NEUTRAL),
            );
        }
        // A thin thumb shows that more rows are out of view.
        let shown = 2.0_f32;
        let rows = panel.attachment_rows as f32;
        if rows > shown {
            let track = Rect::new(
                panel.composer.right() - 7.0,
                panel.composer.y + 12.0,
                3.0,
                58.0,
            );
            let first = self.ui.state.attachment_row as f32;
            let thumb = track.child(0.0, track.h * first / rows, 3.0, track.h * shown / rows);
            self.rounded(thumb, 1.5, theme::STROKE_WINDOW);
        }
    }

    /// The mic button stretched `t` of the way across the chat bar.
    fn voice_pill(&mut self, panel: &AiPanel, t: f32) {
        let (cx, cy) = panel.mic.center();
        let button = Rect::centered(cx, cy, 36.0, 36.0);
        let pill = between(button, panel.voice_pill, t);
        self.rounded(
            pill,
            pill.h / 2.0,
            with_alpha(theme::ACCENT_MAIN, (t * 4.0).min(1.0)),
        );
        let Some(voice) = self.ui.state.voice.clone() else {
            return;
        };

        self.list.save();
        self.list.clip(pill);
        self.list.set_alpha(t);
        let ink = theme::ICON_ON_ACCENT;
        let (cx, cy) = panel.voice_cancel.center();
        if self.hovered(Target::AiVoiceCancel) {
            self.circle(cx, cy, 14.0, Color::rgbaf(0.0, 0.0, 0.0, 0.1));
        }
        self.icon(Icon::Close, Rect::centered(cx, cy, 16.0, 16.0), Some(ink));

        let timer = voice.timer(self.now);
        let timer_w = self.ui.text.width(&timer, TIMER_TEXT);
        let full = panel.voice_pill;
        let wave = Rect::new(
            full.x + 40.0,
            full.y,
            full.w - 40.0 - timer_w - 24.0,
            full.h,
        );
        if voice.phase == VoicePhase::Transcribing {
            let label = "Turning speech into text";
            self.text(label, LABEL, ink, wave.x, full.y + 10.0);
        } else {
            self.text(
                &timer,
                TIMER_TEXT,
                ink,
                full.right() - 14.0 - timer_w,
                full.y + 11.0,
            );
            if self.ui.state.reduced_motion {
                self.level_meter(wave, voice.level(0));
            } else {
                self.waveform(wave, &voice);
            }
        }
        self.list.restore();
    }

    /// Loudness over time in the butterfly's characters, newest on the right.
    fn waveform(&mut self, area: Rect, voice: &VoiceInput) {
        let columns = (area.w / WAVE_CELL.0) as usize;
        let top = area.center().1 - WAVE_ROWS as f32 * WAVE_CELL.1 / 2.0 - 2.5;
        let mut letter = [0_u8; 4];
        for column in 0..columns {
            let level = voice.level(columns - 1 - column);
            let x = area.x + column as f32 * WAVE_CELL.0;
            for (row, shown) in wave_column(level, WAVE_ROWS).into_iter().enumerate() {
                if shown != ' ' {
                    let shown = shown.encode_utf8(&mut letter);
                    let y = top + row as f32 * WAVE_CELL.1;
                    self.text(shown, WAVE_TEXT, theme::ICON_ON_ACCENT, x, y);
                }
            }
        }
    }

    /// A plain bar for people who prefer less motion.
    fn level_meter(&mut self, area: Rect, level: f32) {
        let track = Rect::new(area.x, area.center().1 - 3.0, area.w, 6.0);
        let empty = mix(theme::ACCENT_MAIN, Color::black(), 0.15);
        self.rounded(track, 3.0, empty);
        let filled = Rect::new(track.x, track.y, (track.w * level).max(6.0), track.h);
        self.rounded(filled, 3.0, theme::ICON_ON_ACCENT);
    }

    fn ai_prompt(&mut self, area: Rect, focused: bool, placeholder: &str) {
        let field = self.ui.state.prompt.clone();
        let shown = field.display();
        if shown.is_empty() {
            self.text(
                placeholder,
                PROMPT_TEXT,
                theme::TEXT_SECONDARY,
                area.x,
                area.y,
            );
        }
        let lines = self.ui.text.wrap(&shown, PROMPT_TEXT, area.w);
        let caret = field.caret() + field.preedit().len();
        let caret_line = line_of(&lines.ranges, caret);
        let first = first_visible_line(caret_line);
        let selection = field.selection();
        for (row, range) in lines.ranges.iter().skip(first).take(5).enumerate() {
            let index = first + row;
            let top = area.y + row as f32 * PROMPT_LINE;
            let text = &shown[range.clone()];
            let line = self.ui.text.line(text, PROMPT_TEXT);
            let from = selection.start.clamp(range.start, range.end) - range.start;
            let to = selection.end.clamp(range.start, range.end) - range.start;
            if focused && from < to && field.preedit().is_empty() {
                let (from, to) = (line.caret_x(from), line.caret_x(to));
                let highlight = Rect::new(area.x + from, top - 1.0, to - from, PROMPT_LINE);
                self.rect(highlight, with_alpha(theme::ACCENT_MAIN, 0.25));
            }
            self.text(text, PROMPT_TEXT, theme::TEXT_PRIMARY, area.x, top);
            if focused && index == caret_line && self.ui.caret_visible(self.now) {
                let x = area.x + line.caret_x(caret - range.start);
                self.rect(Rect::new(x, top, 1.5, 18.0), theme::ACCENT_MAIN);
            }
        }
    }
}
