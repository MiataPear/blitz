//! Popovers, menus, suggestions dropdown, Ad blocker panel, and Downloads rows.

use crate::geometry::{Corner, Rect};
use crate::icons::Icon;
use crate::model::DownloadState;
use crate::motion;
use crate::paint::Painter;
use crate::scene::{
    ADDRESS_TEXT, BODY_TEXT, CAPTION_TEXT, LABEL, PANEL_TITLE, PopoverEntry, PopoverView,
    READING_TEXT, SECTION_TEXT, STATUS_TEXT, ShortcutFormView, SuggestionsView, Target,
};
use crate::state::PopoverKind;
use crate::theme;

impl Painter<'_> {
    pub(crate) fn suggestions(&mut self, view: &SuggestionsView) {
        self.drop_shadow(view.rect, theme::RADIUS_POPOVER, 30.0, 0.38);
        self.card(
            view.rect,
            theme::RADIUS_POPOVER,
            theme::SURFACE_PANEL,
            theme::STROKE_PANEL,
            1.0,
        );
        for (index, item) in view.rows.iter().enumerate() {
            let target = Target::SuggestionRow(index);
            if item.selected || self.hovered(target) {
                self.shape(
                    item.rect,
                    theme::RADIUS_ROW,
                    Corner::Round,
                    theme::SURFACE_CONTROL,
                );
            }
            let x = item.rect.x + 14.0;
            let icon_tint = (item.icon == Icon::SearchSmall).then_some(theme::TEXT_SECONDARY);
            self.icon(
                item.icon,
                Rect::new(x, item.rect.y + 14.0, 16.0, 16.0),
                icon_tint,
            );
            let title_w = self.text(
                &item.title,
                BODY_TEXT,
                theme::TEXT_PRIMARY,
                x + 24.0,
                item.rect.y + 13.5,
            );
            let source_w = if item.source.is_empty() {
                0.0
            } else {
                let sw = self.ui.text.width(item.source, LABEL);
                self.text(
                    item.source,
                    LABEL,
                    theme::TEXT_SECONDARY,
                    item.rect.right() - 14.0 - sw,
                    item.rect.y + 14.0,
                );
                sw + 12.0
            };
            if !item.address.is_empty() {
                let addr_x = x + 24.0 + title_w + 8.0;
                let addr_room = (item.rect.right() - 14.0 - source_w - addr_x).max(0.0);
                if addr_room > 20.0 {
                    let fitted = self.ui.text.fit(&item.address, ADDRESS_TEXT, addr_room);
                    self.text(
                        &fitted,
                        ADDRESS_TEXT,
                        theme::TEXT_SECONDARY,
                        addr_x,
                        item.rect.y + 13.5,
                    );
                }
            }
        }
    }

    pub(crate) fn popover(&mut self, view: &PopoverView) {
        let progress = self.ui.popover_motion.value(self.now);
        let scale = if self.ui.state.reduced_motion {
            1.0
        } else {
            motion::ENTER_SCALE + (1.0 - motion::ENTER_SCALE) * progress
        };
        self.list.save();
        self.list.set_alpha(progress);
        self.scaled(view.origin, scale, |p| {
            p.drop_shadow(view.rect, theme::RADIUS_POPOVER, 30.0, 0.38);
            p.card(
                view.rect,
                theme::RADIUS_POPOVER,
                theme::SURFACE_PANEL,
                theme::STROKE_PANEL,
                1.0,
            );
            let rect = view.rect;
            if view.has_header {
                let title = p.ui.text.fit(&view.title, PANEL_TITLE, rect.w - 90.0);
                p.text(
                    &title,
                    PANEL_TITLE,
                    theme::TEXT_PRIMARY,
                    rect.x + 22.0,
                    rect.y + 19.0,
                );
                if let Some(close) = view.close {
                    p.close_icon_button(Target::ClosePopover, close);
                }
                if !view.subtitle.is_empty() {
                    p.text(
                        view.subtitle,
                        READING_TEXT,
                        theme::TEXT_SECONDARY,
                        rect.x + 22.0,
                        rect.y + 54.0,
                    );
                }
            }
            match view.kind {
                PopoverKind::Shield => p.shield_panel(rect),
                PopoverKind::Downloads => p.downloads_panel(view),
                PopoverKind::Shortcut(_) => {
                    if let Some(form) = &view.form {
                        p.shortcut_form(form);
                    }
                }
                _ => p.entries_list(view),
            }
        });
        self.list.restore();
    }

    fn shortcut_form(&mut self, form: &ShortcutFormView) {
        for field in &form.fields {
            self.form_field(field, true);
        }
        self.primary_button(Target::SaveShortcut, form.save, form.save_label);
        if let Some(problem) = form.problem {
            let (x, top) = (form.save.right() + 12.0, form.save.y + 14.0);
            self.text(problem, CAPTION_TEXT, theme::TEXT_PRIMARY, x, top);
        }
        if let Some(remove) = form.remove {
            self.quiet_button(Target::RemoveShortcut, remove, "Remove");
        }
    }

    fn shield_panel(&mut self, rect: Rect) {
        let paused = self.ui.state.blocking_paused;
        let on = self.ui.switch_motion.value(self.now);
        let card = rect.child(16.0, 61.0, 332.0, 67.0);
        let fill = theme::mix(theme::SURFACE_PAUSED, theme::SURFACE_SAFE, on);
        self.shape(card, theme::RADIUS_CARD, Corner::Round, fill);
        let label = if paused {
            "Blocking paused"
        } else {
            "Blocking active"
        };
        let label_color = if paused {
            theme::TEXT_PRIMARY
        } else {
            theme::STATUS_PROTECTED
        };
        self.text(
            label,
            STATUS_TEXT,
            label_color,
            card.x + 15.0,
            card.y + 12.0,
        );
        // Never claim protection the engine is not providing.
        let detail = if !self.model.protection.connected {
            "Waiting for the web engine"
        } else if !self.model.protection.filters_ready {
            "Getting the filter lists"
        } else {
            "All websites"
        };
        self.text(
            detail,
            CAPTION_TEXT,
            theme::TEXT_ADDRESS,
            card.x + 15.0,
            card.y + 35.0,
        );
        self.switch(card.child(271.0, 21.0, 44.0, 25.0), on);

        self.text(
            "THIS SESSION",
            SECTION_TEXT,
            theme::TEXT_SECONDARY,
            rect.x + 23.0,
            rect.y + 151.0,
        );
        let ads = self.ui.ads_counter.digits(self.now);
        let ads_owned = (ads.0.to_string(), ads.1.to_string(), ads.2);
        let trk = self.ui.trackers_counter.digits(self.now);
        let trk_owned = (trk.0.to_string(), trk.1.to_string(), trk.2);
        for (label, (prev, curr, progress), top) in [
            ("Ads blocked", ads_owned, 177.0),
            ("Trackers blocked", trk_owned, 205.0),
        ] {
            self.text(
                label,
                READING_TEXT,
                theme::TEXT_PRIMARY,
                rect.x + 23.0,
                rect.y + top,
            );
            self.rolling_number(&prev, &curr, progress, rect.x + 339.0, rect.y + top);
        }
    }

    fn rolling_number(&mut self, prev: &str, curr: &str, t: f32, right_x: f32, top: f32) {
        let style = BODY_TEXT;
        if t >= 1.0 || prev == curr {
            let w = self.ui.text.width(curr, style);
            self.text(curr, style, theme::TEXT_PRIMARY, right_x - w, top);
            return;
        }
        let h = 20.0;
        let max_len = prev.len().max(curr.len());
        let p_chars: Vec<char> = prev.chars().collect();
        let c_chars: Vec<char> = curr.chars().collect();
        let mut x = right_x;
        for i in 0..max_len {
            let c_ch = c_chars
                .len()
                .checked_sub(i + 1)
                .and_then(|idx| c_chars.get(idx).copied());
            let p_ch = p_chars
                .len()
                .checked_sub(i + 1)
                .and_then(|idx| p_chars.get(idx).copied());
            let Some(ch) = c_ch else { continue };
            let s = ch.to_string();
            let cw = self.ui.text.width(&s, style).max(8.0);
            x -= cw;
            if p_ch == c_ch {
                self.text(&s, style, theme::TEXT_PRIMARY, x, top);
            } else {
                self.list.save();
                self.list.clip(Rect::new(x - 1.0, top - 2.0, cw + 2.0, h));
                if let Some(old) = p_ch {
                    let os = old.to_string();
                    self.list.set_alpha(1.0 - t);
                    self.text(&os, style, theme::TEXT_PRIMARY, x, top - h * t);
                }
                self.list.set_alpha(t);
                self.text(&s, style, theme::TEXT_PRIMARY, x, top + h * (1.0 - t));
                self.list.restore();
            }
        }
    }

    fn downloads_panel(&mut self, view: &PopoverView) {
        if view.downloads.is_empty() {
            self.text(
                view.empty,
                READING_TEXT,
                theme::TEXT_SECONDARY,
                view.rect.x + 22.0,
                view.rect.y + 54.0,
            );
            return;
        }
        for (index, item) in view.downloads.iter().enumerate() {
            let rect = item.rect;
            let action_target = Target::DownloadAction(index);
            let hovered = self.hovered(action_target);
            if hovered {
                self.shape(
                    rect,
                    theme::RADIUS_ROW,
                    Corner::Round,
                    theme::SURFACE_TOOLBAR,
                );
            }
            self.icon(
                Icon::Document,
                Rect::new(rect.x + 14.0, rect.y + 24.0, 16.0, 16.0),
                Some(theme::ICON_NEUTRAL),
            );
            let text_x = rect.x + 38.0;
            let text_w = (item.action_rect.x - text_x - 8.0).max(60.0);
            let name = self.ui.text.fit(&item.filename, BODY_TEXT, text_w);
            let detail = self.ui.text.fit(&item.detail, CAPTION_TEXT, text_w);

            match item.state {
                DownloadState::Downloading { progress } => {
                    self.text(&name, BODY_TEXT, theme::TEXT_PRIMARY, text_x, rect.y + 11.0);
                    let bar = Rect::new(text_x, rect.y + 33.0, text_w, 3.0);
                    self.shape(bar, 1.5, Corner::Round, theme::SURFACE_CONTROL);
                    let filled = Rect::new(
                        bar.x,
                        bar.y,
                        (bar.w * progress.clamp(0.0, 1.0)).max(3.0),
                        bar.h,
                    );
                    self.shape(filled, 1.5, Corner::Round, theme::ACCENT_MAIN);
                    self.text(
                        &detail,
                        CAPTION_TEXT,
                        theme::TEXT_SECONDARY,
                        text_x,
                        rect.y + 41.0,
                    );
                    let (cx, cy) = item.action_rect.center();
                    self.icon(
                        Icon::Close,
                        Rect::centered(cx, cy, 16.0, 16.0),
                        Some(if hovered {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::ICON_NEUTRAL
                        }),
                    );
                }
                DownloadState::Done | DownloadState::Failed => {
                    self.text(&name, BODY_TEXT, theme::TEXT_PRIMARY, text_x, rect.y + 14.0);
                    self.text(
                        &detail,
                        CAPTION_TEXT,
                        theme::TEXT_SECONDARY,
                        text_x,
                        rect.y + 35.0,
                    );
                    self.text_centered(
                        item.action_label,
                        LABEL,
                        theme::TEXT_PRIMARY,
                        item.action_rect.center().0,
                        item.action_rect.y + 14.0,
                    );
                }
            }
        }
    }

    fn entries_list(&mut self, view: &PopoverView) {
        if view.rows.is_empty() {
            let y = view.rect.y
                + 8.0
                + if view.has_header { 44.0 } else { 0.0 }
                + if view.subtitle.is_empty() { 0.0 } else { 31.0 }
                + 10.0;
            self.text(
                view.empty,
                READING_TEXT,
                theme::TEXT_SECONDARY,
                view.rect.x + 22.0,
                y,
            );
            return;
        }
        let header_h = if view.has_header { 44.0 } else { 0.0 };
        let subtitle_h = if view.subtitle.is_empty() { 0.0 } else { 31.0 };
        let mut y = view.rect.y + 8.0 + header_h + subtitle_h;
        let mut row_idx = 0usize;

        for entry in &view.entries {
            match entry {
                PopoverEntry::Section(title) => {
                    self.text(
                        title,
                        SECTION_TEXT,
                        theme::TEXT_SECONDARY,
                        view.rect.x + 22.0,
                        y + 12.0,
                    );
                    y += 32.0;
                }
                PopoverEntry::Separator => {
                    self.rect(
                        Rect::new(view.rect.x + 22.0, y + 6.0, view.rect.w - 44.0, 1.0),
                        theme::SURFACE_CONTROL,
                    );
                    y += 13.0;
                }
                PopoverEntry::Row(row) => {
                    let rect = row.rect;
                    let target = Target::Row(row_idx);
                    let hovered = self.hovered(target);
                    let focused = self.ui.focus == Some(target) && self.ui.focus_visible;
                    if self.pressed(target) && hovered {
                        self.shape(
                            rect,
                            theme::RADIUS_ROW,
                            Corner::Round,
                            theme::STROKE_ADDRESS,
                        );
                    } else if hovered || focused {
                        self.shape(
                            rect,
                            theme::RADIUS_ROW,
                            Corner::Round,
                            theme::SURFACE_CONTROL,
                        );
                    }

                    let mut x = rect.x + 14.0;
                    if let Some(checked) = row.checkbox {
                        self.checkbox(Rect::new(x, rect.y + 13.0, 18.0, 18.0), checked);
                        x += 26.0;
                    }
                    if let Some(icon) = row.icon {
                        self.site_icon(icon, x, rect.y + 14.0);
                        x += 24.0;
                    }
                    let color = if row.enabled {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_MUTED
                    };
                    self.text(&row.label, LABEL, color, x, rect.y + 14.0);
                    if let Some(on) = row.switch {
                        let switch = Rect::new(rect.right() - 46.0, rect.y + 13.0, 32.0, 18.0);
                        self.switch(switch, if on { 1.0 } else { 0.0 });
                    } else if !row.detail.is_empty() {
                        let width = self.ui.text.width(&row.detail, LABEL);
                        let dx = rect.right() - 14.0 - width;
                        self.text(&row.detail, LABEL, theme::TEXT_SECONDARY, dx, rect.y + 14.0);
                    }
                    row_idx += 1;
                    y += rect.h;
                }
            }
        }
    }
}
