//! Bolt's side panel: start view, conversation, notices, docked angled tabs, and arc flight.

use femtovg::Color;

use crate::geometry::{Corner, Rect, angled_tab_path, dashed_angled_tab_outline, tabbed_box_path};
use crate::icons::Icon;
use crate::motion;
use crate::paint::Painter;
use crate::paint::list::{Ink, Shadow};
use crate::rich::{CHIP, Mark};
use crate::scene::{
    AiMessageLayout, AiNoticeView, AiPanel, BODY_TEXT, CAPTION_TEXT, LABEL, MESSAGE_TEXT,
    PANEL_HEADING, PANEL_TITLE, READING_LINE, READING_TEXT, RichBlock, Target, TextBlock,
};
use crate::state::AiStatus;
use crate::text::{Face, TextStyle};
use crate::theme;

impl Painter<'_> {
    pub(crate) fn ai_panel(&mut self, panel: &AiPanel) {
        let rect = panel.rect;
        if panel.overlay {
            self.drop_shadow(rect, 0.0, 30.0, 0.45);
        }
        self.rect(rect, theme::SURFACE_TABS);
        self.rect(rect.child(0.0, 0.0, 1.0, rect.h), theme::STROKE_ADDRESS);

        let progress = self.ui.ai_motion.value(self.now);
        let shift = if self.ui.state.reduced_motion {
            0.0
        } else {
            (1.0 - progress) * 16.0
        };
        self.list.save();
        self.list.clip(rect);
        self.list.set_alpha(progress);
        self.list.translate(shift, 0.0);

        // Header (60 px). Bolt's name makes room for the chat's.
        let lift = if panel.chat_title.is_some() { 9.0 } else { 0.0 };
        self.text(
            "Bolt",
            PANEL_TITLE,
            theme::TEXT_PRIMARY,
            rect.x + 20.0,
            rect.y + 19.0 - lift,
        );
        if let Some(title) = &panel.chat_title {
            let color = theme::TEXT_MUTED;
            self.text(title, CAPTION_TEXT, color, rect.x + 20.0, rect.y + 34.0);
        }
        if let Some(menu) = panel.menu {
            let color = if self.hovered(Target::AiMenu) {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            let (x, y) = (menu.right() - 26.0, menu.center().1 - 1.0 - lift);
            self.line([(x, y), (x + 4.0, y + 4.0)], 1.5, color);
            self.line([(x + 4.0, y + 4.0), (x + 8.0, y)], 1.5, color);
        }
        for button in &panel.header_buttons {
            let color = if self.hovered(button.target) {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            let (cx, top) = (button.rect.center().0, button.rect.y + 14.0);
            self.text_centered(button.label, LABEL, color, cx, top);
        }
        self.close_icon_button(Target::CloseAi, panel.close);

        if let Some(heading) = &panel.heading {
            self.text_block(heading, PANEL_HEADING, theme::TEXT_PRIMARY, 28.0);
        }
        if let Some(intro) = &panel.intro {
            self.text_block(intro, READING_TEXT, theme::TEXT_SECONDARY, READING_LINE);
        }
        if let Some(form) = &panel.connect {
            self.connect_form(form);
            self.butterfly(panel, false);
            self.list.restore();
            return;
        }
        if let Some(list) = &panel.chats {
            self.chat_list(list, panel.conversation);
        } else if self.ui.state.has_conversation() {
            self.ai_conversation(panel);
        } else {
            self.ai_start(panel);
        }
        self.ai_docked_tabs(panel);
        if let Some(note) = &panel.note {
            self.text_block(note, CAPTION_TEXT, theme::TEXT_PRIMARY, 18.0);
        }
        self.approval_card(panel);
        self.ai_message_box(panel);
        self.butterfly(panel, false);
        self.list.restore();
    }

    /// Draw wrapped lines `line_height` apart. Those that can't be seen are not even shaped.
    pub(crate) fn text_block(
        &mut self,
        block: &TextBlock,
        style: TextStyle,
        color: Color,
        line_height: f32,
    ) {
        for (row, line) in block.text.lines().enumerate() {
            let top = block.top + row as f32 * line_height;
            if self.sees_rows(top - line_height, top + 2.0 * line_height) {
                self.text(line, style, color, block.x, top);
            }
        }
    }

    /// Draw something that Bolt wrote. Lines that can't be seen are not even shaped.
    pub(crate) fn rich_block(&mut self, block: &RichBlock) {
        for mark in &block.text.marks {
            self.rich_mark(*mark, block.x, block.top);
        }
        for row in &block.text.rows {
            let top = block.top + row.top;
            if !self.sees_rows(top - row.height, top + 2.0 * row.height) {
                continue;
            }
            let base = TextStyle::new(Face::Regular, 14.0).baseline();
            for span in &row.spans {
                let x = block.x + span.x;
                let mut top = top;
                if span.look.code {
                    let chip = Rect::new(x - CHIP, top + 0.5, span.width + 2.0 * CHIP, 18.0);
                    self.shape(chip, 4.0, Corner::Round, theme::SURFACE_CONTROL);
                    top += base - span.style.baseline();
                }
                let color = if span.look.muted {
                    theme::TEXT_SECONDARY
                } else {
                    theme::TEXT_PRIMARY
                };
                self.text(&span.text, span.style, color, x, top);
                let baseline = top + span.style.baseline();
                if span.look.link {
                    let line = Rect::new(x, baseline + 2.0, span.width, 1.0);
                    self.rect(line, theme::TEXT_MUTED);
                }
                if span.look.struck {
                    let line = Rect::new(x, baseline - 0.32 * span.style.size, span.width, 1.0);
                    self.rect(line, color);
                }
            }
        }
    }

    fn rich_mark(&mut self, mark: Mark, x: f32, top: f32) {
        let moved = |rect: Rect| Rect::new(rect.x + x, rect.y + top, rect.w, rect.h);
        match mark {
            Mark::Dot(cx, cy) => self.circle(cx + x, cy + top, 2.0, theme::TEXT_SECONDARY),
            Mark::Bar(bar) => self.shape(moved(bar), 1.0, Corner::Round, theme::STROKE_WINDOW),
            Mark::Rule(line) => self.rect(moved(line), theme::STROKE_ADDRESS),
            Mark::Code(card) => self.card(
                moved(card),
                theme::RADIUS_ROW,
                theme::SURFACE_PAGE,
                theme::STROKE_ADDRESS,
                1.0,
            ),
        }
    }

    /// Whether the window shows anything between the heights `top` and `bottom`.
    fn sees_rows(&self, top: f32, bottom: f32) -> bool {
        self.list
            .shows(Rect::new(0.0, top, self.scene.size.0, bottom - top))
    }

    fn ai_start(&mut self, panel: &AiPanel) {
        if let Some(q_top) = panel.question_top {
            self.text(
                if self.model.agents_ready || self.model.pages_ready {
                    "Which tabs can Bolt use?"
                } else {
                    "Which tabs should Bolt know about?"
                },
                BODY_TEXT,
                theme::TEXT_SECONDARY,
                panel.rect.x + 20.0,
                q_top,
            );
        }
        for row in &panel.check_rows {
            let target = Target::AiTabCheck(row.tab_id);
            let hovered = self.hovered(target);
            if self.pressed(target) && hovered {
                self.shape(
                    row.rect,
                    theme::RADIUS_ROW,
                    Corner::Round,
                    theme::STROKE_ADDRESS,
                );
            } else if hovered {
                self.shape(
                    row.rect,
                    theme::RADIUS_ROW,
                    Corner::Round,
                    theme::SURFACE_CONTROL,
                );
            }
            let x = row.rect.x + 14.0;
            self.checkbox(Rect::new(x, row.rect.y + 13.0, 18.0, 18.0), row.checked);
            self.site_icon(row.icon, x + 26.0, row.rect.y + 14.0);
            self.text(
                &row.title,
                LABEL,
                theme::TEXT_PRIMARY,
                x + 50.0,
                row.rect.y + 14.0,
            );
            let host_w = self.ui.text.width(&row.host, LABEL);
            self.text(
                &row.host,
                LABEL,
                theme::TEXT_SECONDARY,
                row.rect.right() - 14.0 - host_w,
                row.rect.y + 14.0,
            );
        }

        if panel.hint_rect.is_some() {
            if let Some(hint) = &panel.hint {
                self.text_block(hint, CAPTION_TEXT, theme::TEXT_SECONDARY, 18.0);
            } else {
                for (index, chip) in panel.chips.iter().enumerate() {
                    let target = Target::AiSuggestion(index);
                    let stagger = self.ui.ai_suggestion_stagger.map_or(1.0, |start| {
                        let delay = motion::STAGGER_STEP * u32::try_from(index).unwrap_or(0);
                        let elapsed = self.now.saturating_duration_since(start);
                        if elapsed < delay {
                            0.0
                        } else {
                            (elapsed.saturating_sub(delay).as_secs_f32()
                                / motion::ENTER.as_secs_f32())
                            .clamp(0.0, 1.0)
                        }
                    });
                    let visual = Rect::centered(
                        chip.rect.center().0,
                        chip.rect.center().1,
                        chip.rect.w,
                        36.0,
                    );
                    let hovered = self.hovered(target);
                    let pressed = self.pressed(target);
                    let fill = if pressed && hovered {
                        theme::SURFACE_CONTROL
                    } else if hovered {
                        theme::SURFACE_TOOLBAR
                    } else {
                        theme::SURFACE_PANEL
                    };
                    let scale = self.press_scale(target);
                    self.list.save();
                    self.list.set_alpha(stagger);
                    self.scaled(visual.center(), scale, |p| {
                        p.card(visual, theme::RADIUS_ROW, fill, theme::STROKE_PANEL, 1.0);
                        p.text_centered(
                            &chip.label,
                            LABEL,
                            theme::TEXT_PRIMARY,
                            visual.center().0,
                            visual.y + 10.0,
                        );
                    });
                    self.list.restore();
                }
            }
        }
    }

    fn ai_conversation(&mut self, panel: &AiPanel) {
        let area = panel.conversation;
        self.list.save();
        self.list.clip(area);
        self.tasks(panel);
        for (index, message) in panel.message_layouts.iter().enumerate() {
            if !self.sees_rows(message.top - READING_LINE, message.bottom + READING_LINE) {
                continue;
            }
            if message.from_user {
                self.ai_bubble(message, area);
            } else {
                self.ai_answer(index, message, area);
            }
        }
        if let Some(top) = panel.status_y {
            self.ai_status(panel, top);
        }
        for (index, notice) in panel.notice_views.iter().enumerate() {
            self.ai_notice(index, notice);
        }
        self.list.restore();
    }

    /// Something the person wrote, in a bubble as wide as its longest line.
    fn ai_bubble(&mut self, message: &AiMessageLayout, area: Rect) {
        let text = &message.text;
        let widest = text.text.lines().fold(0.0_f32, |widest, line| {
            widest.max(self.ui.text.width(line, MESSAGE_TEXT))
        });
        let w = widest + 28.0;
        let h = text.text.ranges.len() as f32 * READING_LINE + 20.0;
        let bubble = Rect::new(area.right() - w, message.top, w, h);
        self.shape(
            bubble,
            theme::RADIUS_BUBBLE,
            Corner::Round,
            theme::SURFACE_CONTROL,
        );
        let text = TextBlock {
            x: bubble.x + 14.0,
            ..text.clone()
        };
        self.text_block(&text, MESSAGE_TEXT, theme::TEXT_PRIMARY, READING_LINE);
        if let Some(names) = &message.files {
            let left = area.right() - self.ui.text.width(names, CAPTION_TEXT);
            let top = bubble.bottom() + 6.0;
            self.text(names, CAPTION_TEXT, theme::TEXT_SECONDARY, left, top);
        }
    }

    fn ai_answer(&mut self, index: usize, message: &AiMessageLayout, area: Rect) {
        let color = theme::TEXT_PRIMARY;
        self.rich_block(&message.answer);
        if let Some(quote) = &message.quote {
            let card = quote.rect;
            let hovered = quote.tab_id.is_some() && self.hovered(Target::AiQuote(index));
            let fill = if hovered {
                theme::SURFACE_TOOLBAR
            } else {
                theme::SURFACE_PANEL
            };
            self.card(card, theme::RADIUS_CARD, fill, theme::STROKE_ADDRESS, 1.0);
            self.text_block(&quote.quote, READING_TEXT, color, READING_LINE);
            let rows = quote.quote.text.ranges.len() as f32;
            let top = card.y + 14.0 + rows * READING_LINE + 10.0;
            self.site_icon(quote.icon, card.x + 16.0, top);
            let left = card.x + 40.0;
            self.text(&quote.tab_title, LABEL, theme::TEXT_SECONDARY, left, top);
        }
        if let Some(follow) = &message.follow_up {
            self.text_block(follow, MESSAGE_TEXT, color, READING_LINE);
        }
        if let Some((reminder, top)) = message.reminder {
            self.text(reminder, CAPTION_TEXT, theme::TEXT_MUTED, area.x, top);
        }
        if let Some(rect) = message.copy_rect {
            let copied = self
                .ui
                .copied_until
                .is_some_and(|(i, until)| i == index && self.now < until);
            let (icon, label) = if copied {
                (Icon::CheckSmall, "Copied")
            } else {
                (Icon::Copy, "Copy")
            };
            self.answer_button(Target::AiCopy(index), rect, icon, label);
        }
        if let Some(rect) = message.retry_rect {
            self.answer_button(Target::AiRetry(index), rect, Icon::Retry, "Try again");
        }
    }

    /// A button under an answer.
    fn answer_button(&mut self, target: Target, rect: Rect, icon: Icon, label: &str) {
        if self.hovered(target) {
            self.shape(
                rect,
                theme::RADIUS_ROW,
                Corner::Round,
                theme::SURFACE_TOOLBAR,
            );
        }
        let color = theme::TEXT_SECONDARY;
        self.icon(icon, rect.child(12.0, 14.0, 16.0, 16.0), Some(color));
        self.text(label, LABEL, color, rect.x + 36.0, rect.y + 14.0);
    }

    /// Status line (`Reading`, `Writing`, `Stopped`).
    fn ai_status(&mut self, panel: &AiPanel, top: f32) {
        let area = panel.conversation;
        let mut left = area.x;
        let label = match panel.status {
            AiStatus::Idle => return,
            AiStatus::Reading => {
                let angle = self.spinner_angle();
                self.icon_rotated(
                    Icon::Loading,
                    Rect::new(area.x, top + 4.0, 16.0, 16.0),
                    angle,
                    Some(theme::TEXT_SECONDARY),
                );
                left += 26.0;
                match self.ui.state.shared_tabs.as_slice() {
                    [tab] => self.model.tab(*tab).map_or_else(
                        || "Reading 1 tab".to_string(),
                        |tab| format!("Reading {}", crate::model::tab_title(tab)),
                    ),
                    tabs => format!("Reading {} tabs", tabs.len()),
                }
            }
            AiStatus::Waiting | AiStatus::Writing => {
                self.butterfly(panel, true);
                if let Some(butterfly) = panel.butterfly {
                    left = 2.0 * butterfly.cx - area.x + 12.0;
                }
                if panel.status == AiStatus::Waiting {
                    "Thinking".to_string()
                } else {
                    "Writing an answer".to_string()
                }
            }
            AiStatus::Stopped => "You stopped this answer".to_string(),
        };
        self.text(&label, READING_TEXT, theme::TEXT_SECONDARY, left, top + 2.0);
    }

    /// Notice card (`Tab closed`, `Signed out`, `Connection lost`).
    fn ai_notice(&mut self, index: usize, notice: &AiNoticeView) {
        let card = notice.rect;
        self.card(
            card,
            theme::RADIUS_CARD,
            theme::SURFACE_PANEL,
            theme::STROKE_ADDRESS,
            1.0,
        );
        let (left, top) = (card.x + 16.0, card.y + 14.0);
        self.text(&notice.title, BODY_TEXT, theme::TEXT_PRIMARY, left, top);
        let color = theme::TEXT_SECONDARY;
        self.text_block(&notice.body, READING_TEXT, color, READING_LINE);
        for (action, (rect, label)) in notice.actions.iter().enumerate() {
            let color = if self.hovered(Target::AiNoticeAction(index, action)) {
                theme::TEXT_PRIMARY
            } else {
                theme::ACCENT_MAIN
            };
            let (left, top) = (rect.x + 6.0, rect.y + 12.0);
            let w = self.text(label, LABEL, color, left, top);
            self.line([(left, top + 16.0), (left + w, top + 16.0)], 1.0, color);
        }
    }

    fn ai_docked_tabs(&mut self, panel: &AiPanel) {
        if let Some(tab) = panel.joined_tab() {
            let path = tabbed_box_path(panel.composer, tab, theme::RADIUS_COMPOSER);
            self.list.path(path, Ink::Fill(theme::SURFACE_TOOLBAR));
        }
        for (index, docked) in panel.docked_tabs.iter().enumerate() {
            let tab_rect = docked.shape();
            if docked.tab_id.is_none() && !docked.overflow {
                // Empty "No tabs picked" dashed angled slot.
                let dashed = dashed_angled_tab_outline(tab_rect, 4.0, 4.0);
                self.list
                    .path(dashed, Ink::line(theme::STROKE_PANEL, 1.0).round_ends());
                self.text_centered(
                    &docked.label,
                    LABEL,
                    theme::TEXT_MUTED,
                    tab_rect.center().0,
                    tab_rect.y + 13.0,
                );
                continue;
            }

            if index > 0 {
                let path = angled_tab_path(tab_rect);
                self.list.path(path, Ink::Fill(theme::SURFACE_TOOLBAR));
            }

            if docked.overflow {
                self.text_centered(
                    &docked.label,
                    LABEL,
                    theme::TEXT_PRIMARY,
                    tab_rect.center().0,
                    tab_rect.y + 13.0,
                );
                continue;
            }

            let icon_x = if docked.icon_only {
                16.0
            } else if panel.docked_tabs.len() == 2 {
                11.0
            } else {
                12.0
            };
            let icon_rect = Rect::new(tab_rect.x + icon_x, tab_rect.y + 12.0, 16.0, 16.0);
            if docked.reading {
                let angle = self.spinner_angle();
                self.icon_rotated(Icon::Loading, icon_rect, angle, Some(theme::TEXT_PRIMARY));
            } else if let Some(icon) = docked.icon {
                self.icon(icon, icon_rect, None);
            }

            if !docked.icon_only {
                let label_x = if panel.docked_tabs.len() == 2 {
                    33.0
                } else {
                    36.0
                };
                self.text(
                    &docked.label,
                    LABEL,
                    theme::TEXT_PRIMARY,
                    tab_rect.x + label_x,
                    tab_rect.y + 12.0,
                );
            }
            if let (Some(tab_id), Some(remove)) = (docked.tab_id, docked.remove) {
                let bg = Rect::new(remove.x + 11.0, remove.y + 11.0, 24.0, 24.0);
                if self.hovered(Target::AiRemoveTab(tab_id)) {
                    self.shape(bg, 8.0, Corner::Round, theme::SURFACE_CONTROL);
                }
                self.icon(
                    Icon::Close,
                    Rect::centered(bg.center().0, bg.center().1, 14.0, 14.0),
                    Some(theme::ICON_NEUTRAL),
                );
            }
        }

        if let Some(add) = panel.add_tab {
            let visual = Rect::new(add.x + 11.0, add.y + 7.0, 30.0, 30.0);
            let fill = if self.hovered(Target::AddTab) {
                theme::SURFACE_CONTROL
            } else {
                theme::SURFACE_NEW_TAB
            };
            let scale = self.press_scale(Target::AddTab);
            self.scaled(visual.center(), scale, |p| {
                p.rounded(visual, theme::RADIUS_NEW_TAB, fill);
                p.icon(
                    Icon::Plus,
                    Rect::centered(visual.center().0, visual.center().1, 16.0, 16.0),
                    Some(theme::TEXT_PRIMARY),
                );
            });
        }
    }

    pub(crate) fn ai_tab_flight(&mut self) {
        let Some(flight) = self.ui.tab_flight.clone() else {
            return;
        };
        if !flight.is_active(self.now) {
            return;
        }
        let (cx, cy, scale, shadow_alpha) = flight.sample(self.now);
        let w = 148.0;
        let h = 36.0;
        let chip = Rect::centered(cx, cy, w, h);
        self.scaled((cx, cy), scale, |p| {
            p.list.shadow(Shadow {
                from: chip.child(0.0, 8.0, chip.w, chip.h),
                area: chip.child(-24.0, -24.0, chip.w + 48.0, chip.h + 54.0),
                radius: 12.0,
                feather: 22.0,
                color: Color::rgbaf(0.0, 0.0, 0.0, shadow_alpha),
            });
            p.card(
                chip,
                theme::RADIUS_ROW,
                theme::SURFACE_TOOLBAR,
                theme::STROKE_PANEL,
                1.0,
            );
            p.site_icon(flight.icon, chip.x + 12.0, chip.y + 10.0);
            let title = p.ui.text.fit(&flight.title, LABEL, chip.w - 44.0);
            p.text(
                &title,
                LABEL,
                theme::TEXT_PRIMARY,
                chip.x + 34.0,
                chip.y + 10.0,
            );
        });
    }
}
