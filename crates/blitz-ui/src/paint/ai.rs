//! Bolt's side panel: start view, conversation, notices, docked angled tabs, and arc flight.

use femtovg::{Color, LineCap, Paint, Path, Renderer};

use crate::geometry::{
    Corner, Rect, angled_tab_path, angled_tab_top_stroke, dashed_angled_tab_outline,
};
use crate::icons::Icon;
use crate::motion;
use crate::paint::Painter;
use crate::scene::{
    AiPanel, BODY_TEXT, CAPTION_TEXT, LABEL, MESSAGE_TEXT, PANEL_HEADING, PANEL_TITLE,
    READING_LINE, READING_TEXT, Target, TextBlock,
};
use crate::state::AiStatus;
use crate::text::TextStyle;
use crate::theme;

impl<R: Renderer> Painter<'_, R> {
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
        self.canvas.save();
        self.canvas
            .intersect_scissor(rect.x, rect.y, rect.w, rect.h);
        self.canvas.set_global_alpha(progress);
        self.canvas.translate(shift, 0.0);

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
            self.canvas.restore();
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
        self.canvas.restore();
    }

    /// Draw wrapped lines `line_height` apart.
    pub(crate) fn text_block(
        &mut self,
        block: &TextBlock,
        style: TextStyle,
        color: Color,
        line_height: f32,
    ) {
        for (row, line) in block.lines.iter().enumerate() {
            let top = block.top + row as f32 * line_height;
            self.text(line, style, color, block.x, top);
        }
    }

    fn ai_start(&mut self, panel: &AiPanel) {
        if let Some(q_top) = panel.question_top {
            self.text(
                if self.model.agents_ready {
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

        if let Some(hint) = panel.hint_rect {
            if panel.chips.is_empty() {
                self.text(
                    panel.hint_text,
                    CAPTION_TEXT,
                    theme::TEXT_SECONDARY,
                    panel.rect.x + 20.0,
                    hint.y + 20.0,
                );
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
                    self.canvas.save();
                    self.canvas.set_global_alpha(stagger);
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
                    self.canvas.restore();
                }
            }
        }
    }

    fn ai_conversation(&mut self, panel: &AiPanel) {
        let area = panel.conversation;
        self.canvas.save();
        self.canvas
            .intersect_scissor(area.x, area.y, area.w, area.h);

        let messages = self.ui.state.conversation.clone();
        self.tasks(panel);
        let mut y = area.y;

        for (index, message) in messages.iter().enumerate() {
            let layout = panel.message_layouts.get(index);
            y = layout.map_or(y, |l| l.top);
            if message.from_user {
                let lines = self.ui.text.wrap(&message.text, MESSAGE_TEXT, 256.0);
                let mut widest = 0.0_f32;
                for line in &lines {
                    widest = widest.max(
                        self.ui
                            .text
                            .width(message.text[line.clone()].trim_end(), MESSAGE_TEXT),
                    );
                }
                let bubble_w = widest + 28.0;
                let bubble_h = lines.len() as f32 * READING_LINE + 20.0;
                let bubble = Rect::new(area.right() - bubble_w, y, bubble_w, bubble_h);
                self.shape(
                    bubble,
                    theme::RADIUS_BUBBLE,
                    Corner::Round,
                    theme::SURFACE_CONTROL,
                );
                for (row, line) in lines.iter().enumerate() {
                    self.text(
                        message.text[line.clone()].trim_end(),
                        MESSAGE_TEXT,
                        theme::TEXT_PRIMARY,
                        bubble.x + 14.0,
                        bubble.y + 10.0 + row as f32 * READING_LINE,
                    );
                }
                if !message.attachments.is_empty() {
                    let names = format!("With {}", message.attachments.join(", "));
                    let names = self.ui.text.fit(&names, CAPTION_TEXT, area.w - 24.0);
                    let left = area.right() - self.ui.text.width(&names, CAPTION_TEXT);
                    let top = bubble.bottom() + 6.0;
                    self.text(&names, CAPTION_TEXT, theme::TEXT_SECONDARY, left, top);
                }
                y += bubble_h + 16.0;
            } else {
                let lines = self.ui.text.wrap(&message.text, MESSAGE_TEXT, area.w);
                for (row, line) in lines.iter().enumerate() {
                    self.text(
                        message.text[line.clone()].trim_end(),
                        MESSAGE_TEXT,
                        theme::TEXT_PRIMARY,
                        area.x,
                        y + row as f32 * READING_LINE,
                    );
                }
                y += lines.len() as f32 * READING_LINE + 16.0;

                if let Some(quote_view) = layout.and_then(|l| l.quote.as_ref()) {
                    let qlines = self
                        .ui
                        .text
                        .wrap(&quote_view.quote, READING_TEXT, area.w - 32.0);
                    let card = quote_view.rect;
                    let hovered =
                        quote_view.tab_id.is_some() && self.hovered(Target::AiQuote(index));
                    let fill = if hovered {
                        theme::SURFACE_TOOLBAR
                    } else {
                        theme::SURFACE_PANEL
                    };
                    self.card(card, theme::RADIUS_CARD, fill, theme::STROKE_ADDRESS, 1.0);
                    for (row, line) in qlines.iter().enumerate() {
                        self.text(
                            quote_view.quote[line.clone()].trim_end(),
                            READING_TEXT,
                            theme::TEXT_PRIMARY,
                            card.x + 16.0,
                            card.y + 14.0 + row as f32 * READING_LINE,
                        );
                    }
                    let src_y = card.y + 14.0 + qlines.len() as f32 * READING_LINE + 10.0;
                    self.site_icon(quote_view.icon, card.x + 16.0, src_y);
                    self.text(
                        &quote_view.tab_title,
                        LABEL,
                        theme::TEXT_SECONDARY,
                        card.x + 40.0,
                        src_y,
                    );
                    y = card.bottom() + 16.0;
                }

                if let Some(follow) = &message.follow_up {
                    let flines = self.ui.text.wrap(follow, MESSAGE_TEXT, area.w);
                    for (row, line) in flines.iter().enumerate() {
                        self.text(
                            follow[line.clone()].trim_end(),
                            MESSAGE_TEXT,
                            theme::TEXT_PRIMARY,
                            area.x,
                            y + row as f32 * READING_LINE,
                        );
                    }
                    y += flines.len() as f32 * READING_LINE + 16.0;
                }

                if message.show_actions {
                    self.text(
                        if message.quote.is_some() {
                            "AI can get things wrong. Check the page."
                        } else {
                            "AI can get things wrong."
                        },
                        CAPTION_TEXT,
                        theme::TEXT_MUTED,
                        area.x,
                        y,
                    );
                    let copy_rect = layout
                        .and_then(|l| l.copy_rect)
                        .unwrap_or_else(|| Rect::new(area.x - 12.0, y + 18.0, 84.0, 44.0));
                    let copied = self
                        .ui
                        .copied_until
                        .is_some_and(|(i, until)| i == index && self.now < until);
                    let copy_label = if copied { "Copied" } else { "Copy" };
                    let copy_icon = if copied { Icon::CheckSmall } else { Icon::Copy };
                    if self.hovered(Target::AiCopy(index)) {
                        self.shape(
                            copy_rect,
                            theme::RADIUS_ROW,
                            Corner::Round,
                            theme::SURFACE_TOOLBAR,
                        );
                    }
                    self.icon(
                        copy_icon,
                        Rect::new(copy_rect.x + 12.0, copy_rect.y + 14.0, 16.0, 16.0),
                        Some(theme::TEXT_SECONDARY),
                    );
                    self.text(
                        copy_label,
                        LABEL,
                        theme::TEXT_SECONDARY,
                        copy_rect.x + 36.0,
                        copy_rect.y + 14.0,
                    );

                    y = copy_rect.y + 52.0;
                    let Some(retry_rect) = layout.and_then(|l| l.retry_rect) else {
                        continue;
                    };
                    if self.hovered(Target::AiRetry(index)) {
                        self.shape(
                            retry_rect,
                            theme::RADIUS_ROW,
                            Corner::Round,
                            theme::SURFACE_TOOLBAR,
                        );
                    }
                    self.icon(
                        Icon::Retry,
                        Rect::new(retry_rect.x + 12.0, retry_rect.y + 14.0, 16.0, 16.0),
                        Some(theme::TEXT_SECONDARY),
                    );
                    self.text(
                        "Try again",
                        LABEL,
                        theme::TEXT_SECONDARY,
                        retry_rect.x + 36.0,
                        retry_rect.y + 14.0,
                    );
                }
            }
        }

        // Status line (`Reading`, `Writing`, `Stopped`).
        let status_y = panel.status_y.unwrap_or(y);
        match panel.status {
            AiStatus::Idle => {}
            AiStatus::Reading => {
                let angle = self.spinner_angle();
                self.icon_rotated(
                    Icon::Loading,
                    Rect::new(area.x, status_y + 4.0, 16.0, 16.0),
                    angle,
                    Some(theme::TEXT_SECONDARY),
                );
                let label = match self.ui.state.shared_tabs.len() {
                    1 => self.model.tab(self.ui.state.shared_tabs[0]).map_or_else(
                        || "Reading 1 tab".to_string(),
                        |t| format!("Reading {}", crate::model::tab_title(t)),
                    ),
                    n => format!("Reading {n} tabs"),
                };
                self.text(
                    &label,
                    READING_TEXT,
                    theme::TEXT_SECONDARY,
                    area.x + 26.0,
                    status_y + 2.0,
                );
            }
            AiStatus::Waiting | AiStatus::Writing => {
                self.butterfly(panel, true);
                let beside = panel
                    .butterfly
                    .map_or(area.x, |b| 2.0 * b.cx - area.x + 12.0);
                self.text(
                    if panel.status == AiStatus::Waiting {
                        "Thinking"
                    } else {
                        "Writing an answer"
                    },
                    READING_TEXT,
                    theme::TEXT_SECONDARY,
                    beside,
                    status_y + 2.0,
                );
            }
            AiStatus::Stopped => {
                self.text(
                    "You stopped this answer",
                    READING_TEXT,
                    theme::TEXT_SECONDARY,
                    area.x,
                    status_y + 2.0,
                );
            }
        }

        // Notice cards (`Tab closed`, `Signed out`, `Connection lost`).
        for (notice_idx, notice) in panel.notice_views.iter().enumerate() {
            let body_lines = self.ui.text.wrap(&notice.body, READING_TEXT, area.w - 32.0);
            let card = notice.rect;
            self.card(
                card,
                theme::RADIUS_CARD,
                theme::SURFACE_PANEL,
                theme::STROKE_ADDRESS,
                1.0,
            );
            self.text(
                &notice.title,
                BODY_TEXT,
                theme::TEXT_PRIMARY,
                card.x + 16.0,
                card.y + 14.0,
            );
            for (row, line) in body_lines.iter().enumerate() {
                self.text(
                    notice.body[line.clone()].trim_end(),
                    READING_TEXT,
                    theme::TEXT_SECONDARY,
                    card.x + 16.0,
                    card.y + 38.0 + row as f32 * READING_LINE,
                );
            }
            for (action_idx, (action_rect, action_label)) in notice.actions.iter().enumerate() {
                let hovered = self.hovered(Target::AiNoticeAction(notice_idx, action_idx));
                let ax = action_rect.x + 6.0;
                let ay = action_rect.y + 12.0;
                let color = if hovered {
                    theme::TEXT_PRIMARY
                } else {
                    theme::ACCENT_MAIN
                };
                let aw = self.text(action_label, LABEL, color, ax, ay);
                self.line([(ax, ay + 16.0), (ax + aw, ay + 16.0)], 1.0, color);
            }
        }

        self.canvas.restore();
    }

    fn ai_docked_tabs(&mut self, panel: &AiPanel) {
        let focused = self.ui.editing() == Some(Target::Prompt);
        for (index, docked) in panel.docked_tabs.iter().enumerate() {
            let tab_rect = Rect::new(docked.rect.x, docked.rect.y + 3.0, docked.rect.w, 41.0);
            if docked.tab_id.is_none() && !docked.overflow {
                // Empty "No tabs picked" dashed angled slot.
                let dashed = dashed_angled_tab_outline(tab_rect, 4.0, 4.0);
                self.canvas.stroke_path(
                    &dashed,
                    &Paint::color(theme::STROKE_PANEL)
                        .with_line_width(1.0)
                        .with_line_cap(LineCap::Round),
                );
                self.text_centered(
                    &docked.label,
                    LABEL,
                    theme::TEXT_MUTED,
                    tab_rect.center().0,
                    tab_rect.y + 13.0,
                );
                continue;
            }

            let path = angled_tab_path(tab_rect);
            self.canvas
                .fill_path(&path, &Paint::color(theme::SURFACE_TOOLBAR));
            if focused && index == 0 {
                let stroke = angled_tab_top_stroke(tab_rect);
                self.canvas.stroke_path(
                    &stroke,
                    &Paint::color(theme::ACCENT_MAIN).with_line_width(1.5),
                );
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
            let mut shadow = Path::new();
            shadow.rect(chip.x - 24.0, chip.y - 24.0, chip.w + 48.0, chip.h + 54.0);
            p.canvas.fill_path(
                &shadow,
                &Paint::box_gradient(
                    chip.x,
                    chip.y + 8.0,
                    chip.w,
                    chip.h,
                    12.0,
                    22.0,
                    Color::rgbaf(0.0, 0.0, 0.0, shadow_alpha),
                    Color::rgbaf(0.0, 0.0, 0.0, 0.0),
                ),
            );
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
