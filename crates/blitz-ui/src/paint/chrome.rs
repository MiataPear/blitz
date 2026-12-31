//! Tab strip, toolbar, address bar, and bookmarks bar painting.

use std::f32::consts::{FRAC_PI_2, TAU};

use femtovg::{Color, Path, Solidity};

use crate::geometry::{Corner, Rect, angled_tab_path};
use crate::icons::Icon;
use crate::model::{NEW_TAB_URL, WindowControlsStyle, display_url};
use crate::paint::Painter;
use crate::paint::list::Ink;
use crate::scene::{BAR_ADDRESS, BAR_LABEL, TabItem, Target};
use crate::theme::{self, bar, with_alpha};

/// Center tab contents between the top of the sloped shoulders and the toolbar.
const TAB_CONTENT_Y: f32 = bar(26.0);

impl Painter<'_> {
    /// Center the hover highlight on the tab contents. The selected tab extends into the toolbar.
    pub(super) fn tab_highlight(&self, tab: Rect) -> Rect {
        // On a whole device pixel, so its straight edges are sharp.
        let scale = self.ui.state.scale;
        let sharp = |length: f32| (length * scale).round() / scale;
        let top = sharp(bar(10.0));
        tab.child(0.0, top, tab.w, sharp(bar(42.0)) - top)
    }

    // --- Title bar & tabs ----------------------------------------------------------------------

    pub(crate) fn tab_strip(&mut self) {
        let scene = self.scene;
        self.rect(scene.title_bar, theme::SURFACE_TABS);

        self.list.save();
        let clip = scene.tab_clip;
        self.list.clip(clip);
        let shown = self.ui.shown_tabs(scene);
        let mut highlight_before = 0.0_f32;
        for view in &shown.tabs {
            let tab = &view.item;
            let highlight = self.ui.hover_amount(Target::Tab(tab.id), self.now);
            self.list.save();
            self.list.set_alpha(view.opacity);
            if let Some(left) = view.clip_left {
                let width = (clip.right() - left).max(0.0);
                self.list.clip(Rect::new(left, clip.y, width, clip.h));
            }
            if tab.selected {
                let top = self.tab_highlight(tab.rect).y - bar(2.0);
                let path = angled_tab_path(Rect {
                    y: top,
                    h: tab.rect.bottom() - top,
                    ..tab.rect
                });
                self.list.path(path, Ink::Fill(theme::SURFACE_TOOLBAR));
            } else if highlight > 0.0 {
                self.shape(
                    self.tab_highlight(tab.rect),
                    theme::RADIUS_TAB_HOVER,
                    Corner::Round,
                    with_alpha(theme::SURFACE_SEARCH, highlight),
                );
            }
            // The highlight of a hovered tab stands in for the lines on both sides of it.
            let line = 1.0 - highlight.max(highlight_before);
            highlight_before = highlight;
            if tab.separator && line > 0.0 {
                let rect = tab.rect.child(bar(-3.0), bar(14.5), 1.0, bar(19.0));
                self.rect(rect, with_alpha(theme::SURFACE_CONTROL, line));
            }
            self.tab_icon(tab, view.opacity);

            if !tab.narrow {
                let color = if tab.sleeping {
                    theme::TEXT_MUTED
                } else if tab.selected || highlight > 0.5 {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                };
                let x = tab.rect.x + bar(36.0);
                let y = tab.rect.y + TAB_CONTENT_Y - bar(8.0);
                let right = tab.rect.right() - tab.title_end();
                let width = right - x;
                if width > 0.0 {
                    let line =
                        self.ui
                            .text
                            .place(&tab.title, BAR_LABEL, (x, y), self.list.transform());
                    if line.width() > width {
                        let fade = bar(24.0).min(width * 0.55);
                        self.list.save();
                        self.list.clip(Rect::new(x, tab.rect.y, width, tab.rect.h));
                        self.list.faded_text(line, color, right - fade, right);
                        self.list.restore();
                    } else {
                        self.list.text(line, color);
                    }
                }
            }
            self.tab_close(tab, view.opacity);
            self.list.restore();
        }
        self.list.restore();

        let button = shown.new_tab;
        let color = if self.hovered(Target::NewTab) {
            theme::SURFACE_CONTROL
        } else {
            theme::SURFACE_NEW_TAB
        };
        let scale = self.press_scale(Target::NewTab);
        self.scaled(button.center(), scale, |p| {
            p.rounded(button, theme::RADIUS_NEW_TAB, color);
            p.icon(
                Icon::Plus,
                button.inset(bar(7.0)),
                Some(theme::ICON_NEUTRAL),
            );
        });
        self.window_buttons();
    }

    /// The close button. On a sleeping tab a moon stands here until the button shows.
    fn tab_close(&mut self, tab: &TabItem, opacity: f32) {
        let (cx, cy) = (tab.close.center().0, tab.rect.y + TAB_CONTENT_Y);
        let pointed = self.ui.hover_amount(Target::CloseTab(tab.id), self.now);
        if pointed > 0.0 {
            let size = tab.close.w.min(bar(22.0));
            let circle = Rect::centered(cx, cy, size, size);
            let color = with_alpha(theme::STROKE_ADDRESS, pointed);
            self.rounded(circle, size * 0.41, color);
        }
        let cross = self.ui.close_amount(tab, self.now);
        let (moon_size, cross_size) = (self.swap_size(1.0 - cross), self.swap_size(cross));
        if cross < 1.0 && tab.sleeping && !tab.narrow {
            self.scaled((cx, cy), moon_size, |p| {
                p.list.set_alpha(opacity * (1.0 - cross));
                p.icon(
                    Icon::Moon,
                    Rect::centered(cx, cy, bar(16.0), bar(16.0)),
                    None,
                );
            });
        }
        if cross > 0.0 {
            self.scaled((cx, cy), cross_size, |p| {
                p.cross(cx, cy, bar(3.9), 0.9, with_alpha(theme::ICON_WINDOW, cross));
            });
        }
    }

    /// Of two things in the same place, the one arriving grows to full size while the other shrinks.
    fn swap_size(&self, shown: f32) -> f32 {
        if self.ui.state.reduced_motion {
            1.0
        } else {
            0.3f32.mul_add(shown, 0.7)
        }
    }

    /// The site icon, which makes way for the close button in narrow tabs.
    fn tab_icon(&mut self, tab: &TabItem, opacity: f32) {
        let covered = if tab.narrow {
            self.ui.close_amount(tab, self.now)
        } else {
            0.0
        };
        if covered >= 1.0 {
            return;
        }
        let icon_rect = tab
            .rect
            .child(tab.icon_x, TAB_CONTENT_Y - bar(8.0), bar(16.0), bar(16.0));
        let size = self.swap_size(1.0 - covered);
        self.scaled(icon_rect.center(), size, |p| {
            p.site_and_badges(tab, icon_rect, opacity * (1.0 - covered));
        });
    }

    /// The site icon with its badges, or a spinner while the page loads.
    fn site_and_badges(&mut self, tab: &TabItem, icon_rect: Rect, opacity: f32) {
        self.list.set_alpha(opacity);
        if tab.loading {
            let angle = self.spinner_angle();
            self.icon_rotated(Icon::Loading, icon_rect, angle, Some(theme::ICON_NEUTRAL));
        } else {
            self.list.save();
            if tab.sleeping {
                self.list.set_alpha(opacity * 0.5);
            }
            self.icon(tab.icon, icon_rect, None);
            self.list.restore();
        }

        // Shared with Bolt's white sparkle badge.
        let badge = icon_rect.child(bar(8.0), bar(7.0), bar(14.0), bar(14.0));
        if tab.shared_with_ai {
            let icon = if tab.selected {
                Icon::SharedBadgeSelected
            } else {
                Icon::SharedBadge
            };
            self.icon(icon, badge, None);
        }

        // With no room for a moon at the end of the tab, it goes on the icon.
        if tab.narrow && tab.sleeping {
            let (cx, cy) = badge.center();
            self.circle(cx, cy, bar(7.0), theme::SURFACE_TABS);
            self.icon(Icon::Moon, badge.inset(bar(1.5)), None);
        }
    }

    fn window_buttons(&mut self) {
        if self.model.window_controls == WindowControlsStyle::MacOs {
            self.mac_window_buttons();
            return;
        }
        for target in [Target::Minimize, Target::Maximize, Target::CloseWindow] {
            let Some(region) = self.scene.region(target) else {
                continue;
            };
            let rect = region.rect;
            if self.hovered(target) {
                let color = if target == Target::CloseWindow {
                    theme::WINDOW_CLOSE_HOVER
                } else {
                    theme::SURFACE_CONTROL
                };
                self.rect(rect, color);
            }
            let color = theme::ICON_WINDOW;
            let (cx, cy) = rect.center();
            let half = bar(5.0);
            match target {
                Target::Minimize => {
                    self.rect(Rect::new(cx - half, cy, 2.0 * half, 1.0), color);
                }
                Target::Maximize if self.model.maximized => {
                    let (left, bottom, size) = (cx - half, cy + half, bar(8.0));
                    let front = Rect::new(left, bottom - size, size, size);
                    self.outline(front, 1.5, color, 1.0);
                    let (right, top) = (left + bar(10.5), bottom - bar(9.5));
                    self.line([(left + bar(2.0), top), (right, top)], 1.0, color);
                    self.line([(right, top - 0.5), (right, bottom - bar(2.0))], 1.0, color);
                }
                Target::Maximize => {
                    let square = Rect::centered(cx, cy, 2.0 * half, 2.0 * half);
                    self.outline(square, 1.5, color, 1.0);
                }
                _ => self.cross(cx, cy, bar(4.95), 1.0, color),
            }
        }
    }

    fn mac_window_buttons(&mut self) {
        let group_hovered = self.hovered(Target::CloseWindow)
            || self.hovered(Target::Minimize)
            || self.hovered(Target::Maximize);
        let unfocused = femtovg::Color::rgba(0x3D, 0x3F, 0x47, 0xFF);
        let glyph_color = femtovg::Color::rgba(0x1E, 0x1E, 0x22, 0xD8);

        for (target, active_color) in [
            (
                Target::CloseWindow,
                femtovg::Color::rgba(0xFF, 0x5F, 0x57, 0xFF),
            ),
            (
                Target::Minimize,
                femtovg::Color::rgba(0xFE, 0xBC, 0x2E, 0xFF),
            ),
            (
                Target::Maximize,
                femtovg::Color::rgba(0x28, 0xC8, 0x40, 0xFF),
            ),
        ] {
            let Some(region) = self.scene.region(target) else {
                continue;
            };
            let (cx, cy) = region.rect.center();
            let fill = if self.ui.window_focused || group_hovered {
                active_color
            } else {
                unfocused
            };
            self.circle(cx, cy, 6.0, fill);
            if group_hovered {
                match target {
                    Target::CloseWindow => self.cross(cx, cy, 2.6, 1.25, glyph_color),
                    Target::Minimize => {
                        self.line([(cx - 3.2, cy), (cx + 3.2, cy)], 1.25, glyph_color);
                    }
                    Target::Maximize => {
                        self.line([(cx - 3.0, cy), (cx + 3.0, cy)], 1.25, glyph_color);
                        self.line([(cx, cy - 3.0), (cx, cy + 3.0)], 1.25, glyph_color);
                    }
                    _ => {}
                }
            }
        }
    }

    // --- Toolbar -------------------------------------------------------------------------------

    pub(crate) fn toolbar(&mut self) {
        self.rect(self.scene.toolbar, theme::SURFACE_TOOLBAR);
        self.back_and_forward();
        self.reload();
        self.address();

        let paused = self.ui.state.blocking_paused;
        self.toolbar_button(Target::Shield, None, |p, r| {
            let (icon, w, h) = if paused {
                (Icon::ShieldPaused, 19.9, 20.9)
            } else {
                (Icon::Shield, 17.9, 20.9)
            };
            let (cx, cy) = r.center();
            p.icon(icon, Rect::centered(cx, cy, bar(w), bar(h)), None);
        });
        self.toolbar_button(Target::Ai, None, |p, r| p.sparkle(r.inset(bar(8.0)), None));
        self.toolbar_button(Target::Downloads, None, Self::downloads_icon);
        self.toolbar_button(Target::Menu, None, |p, r| {
            let (cx, cy) = r.center();
            for offset in [bar(-7.0), 0.0, bar(7.0)] {
                p.circle(cx + offset, cy, bar(1.5), theme::ICON_NEUTRAL);
            }
        });
    }

    /// Two buttons that share a shape.
    fn back_and_forward(&mut self) {
        let pair = self.scene.nav_pill;
        self.rounded(pair, theme::RADIUS_CONTROL, theme::SURFACE_CONTROL);
        let width = pair.w / 2.0;
        for (target, icon, x) in [
            (Target::Back, Icon::Back, 0.0),
            (Target::Forward, Icon::Forward, width),
        ] {
            let half = pair.child(x, 0.0, width, pair.h);
            if self.enabled(target) && self.hovered(target) {
                let light = if self.pressed(target) {
                    theme::STROKE_SEARCH
                } else {
                    theme::STROKE_ADDRESS
                };
                self.list.save();
                self.list.clip(half);
                self.rounded(pair, theme::RADIUS_CONTROL, light);
                self.list.restore();
            }
            let (cx, cy) = half.center();
            let rect = Rect::centered(cx, cy, bar(20.0), bar(20.0));
            let tint = self.button_tint(target);
            let scale = self.press_scale(target);
            self.scaled((cx, cy), scale, |p| p.icon(icon, rect, tint));
        }
        let line = pair.child(width - 0.5, bar(10.0), 1.0, pair.h - bar(20.0));
        self.rect(line, theme::STROKE_NAV_SEPARATOR);
    }

    /// Buttons with nothing to do are faint.
    fn button_tint(&self, target: Target) -> Option<Color> {
        (!self.enabled(target)).then(|| with_alpha(theme::TEXT_SECONDARY, 0.4))
    }

    /// A button that lights up under the pointer. `fill` is there the rest of the time.
    fn toolbar_button(
        &mut self,
        target: Target,
        fill: Option<Color>,
        draw: impl FnOnce(&mut Self, Rect),
    ) {
        let Some(region) = self.scene.region(target) else {
            return;
        };
        let (cx, cy) = region.rect.center();
        let side = self.scene.refresh_rect.h;
        let rect = Rect::centered(cx, cy, side, side);
        let fill = if !self.hovered(target) {
            fill
        } else if self.pressed(target) {
            Some(theme::STROKE_ADDRESS)
        } else {
            Some(theme::SURFACE_CONTROL)
        };
        let scale = self.press_scale(target);
        self.scaled((cx, cy), scale, |p| {
            if let Some(fill) = fill {
                p.rounded(rect, theme::RADIUS_CONTROL, fill);
            }
            draw(p, rect);
        });
    }

    fn reload(&mut self) {
        let active = self.model.active_tab;
        let loading = active.is_some_and(|id| self.model.is_tab_loading(id));
        let motion = &self.ui.reload_motion;
        let spin = if motion.is_active(self.now) {
            motion.value(self.now) * TAU
        } else {
            0.0
        };
        let tint = self.button_tint(Target::Reload);
        self.toolbar_button(Target::Reload, Some(theme::SURFACE_CONTROL), |p, r| {
            let (cx, cy) = r.center();
            let square = |side: f32| Rect::centered(cx, cy, bar(side), bar(side));
            if loading {
                p.icon(Icon::Close, square(16.0), tint);
            } else {
                p.icon_rotated(Icon::Reload, square(20.0), spin, tint);
            }
        });
    }

    /// The downloads icon, inside a ring that fills up while files are saving.
    fn downloads_icon(&mut self, rect: Rect) {
        let (cx, cy) = rect.center();
        if let Some(done) = self.model.active_download_progress() {
            let track = Ink::line(theme::SURFACE_CONTROL, 2.0);
            self.list.circle(cx, cy, bar(17.0), track);
            let end = TAU.mul_add(done.max(0.05), -FRAC_PI_2);
            let mut arc = Path::new();
            arc.arc(cx, cy, bar(17.0), -FRAC_PI_2, end, Solidity::Hole);
            let ink = Ink::line(theme::ACCENT_MAIN, 2.0).round_ends();
            self.list.path(arc, ink);
        }
        let icon = Rect::centered(cx, cy, bar(20.0), bar(20.0));
        self.icon(Icon::Download, icon, None);
    }

    fn address(&mut self) {
        let rect = self.scene.address;
        let focused = self.ui.editing() == Some(Target::Address);
        let (border, width) = if focused {
            (theme::ACCENT_MAIN, 2.0)
        } else if self.hovered(Target::Address) {
            (theme::STROKE_WINDOW, 1.0)
        } else {
            (theme::STROKE_ADDRESS, 1.0)
        };
        self.bordered(
            rect,
            theme::RADIUS_ADDRESS,
            theme::SURFACE_ADDRESS,
            border,
            width,
        );

        if focused {
            self.icon(
                Icon::SearchSmall,
                rect.child(bar(22.0), bar(12.0), bar(16.0), bar(16.0)),
                Some(theme::TEXT_SECONDARY),
            );
            self.single_line_field(
                Target::Address,
                self.model.search_engine.search_placeholder(),
                rect.y + bar(12.0),
                bar(18.0),
            );
        } else {
            let url = self.model.active().map_or(NEW_TAB_URL, |tab| &tab.url);
            let room = rect.w - bar(100.0);
            let label = self.ui.text.fit(display_url(url), BAR_ADDRESS, room);
            let cx = rect.center().0;
            self.text_centered(
                &label,
                BAR_ADDRESS,
                theme::TEXT_ADDRESS,
                cx,
                rect.y + bar(12.0),
            );
            if self.scene.region(Target::Star).is_some() {
                let star = Rect::centered(
                    rect.right() - bar(23.0),
                    rect.center().1,
                    bar(20.0),
                    bar(20.0),
                );
                let fill = self.ui.star_motion.value(self.now);
                let rest = if self.hovered(Target::Star) {
                    theme::TEXT_PRIMARY
                } else {
                    theme::ICON_NEUTRAL
                };
                let outline = theme::mix(rest, theme::ACCENT_MAIN, fill);
                let scale = self.press_scale(Target::Star);
                self.scaled(star.center(), scale, |p| {
                    if fill > 0.0 {
                        // Grows from the middle until it meets the outline.
                        let (cx, cy) = star.center();
                        let size = star.w * (0.3 + 0.7 * fill);
                        let solid = Rect::centered(cx, cy, size, size);
                        let color = with_alpha(theme::ACCENT_MAIN, fill);
                        p.list.solid_icon(&p.art.icons, Icon::Star, solid, color);
                    }
                    p.icon(Icon::Star, star, Some(outline));
                });
            }
        }
    }

    // --- Bookmarks bar -------------------------------------------------------------------------

    pub(crate) fn bookmarks(&mut self) {
        let scene = self.scene;
        let Some(row) = scene.bookmarks_bar else {
            return;
        };
        self.rect(row, theme::SURFACE_TOOLBAR);
        if scene.bar_items.is_empty() && scene.more_bookmarks.is_none() {
            self.text(
                "Star a page to keep it here.",
                BAR_LABEL,
                theme::TEXT_SECONDARY,
                row.x + bar(22.0),
                row.y + bar(8.0),
            );
        }
        if let Some(x) = scene.folder_divider {
            self.rect(
                Rect::new(x, row.y + bar(7.0), 1.0, bar(18.0)),
                theme::STROKE_BOOKMARK_DIVIDER,
            );
        }
        for item in &scene.bar_items {
            let rect = item.rect;
            if self.hovered(item.target) {
                let color = if self.pressed(item.target) {
                    theme::STROKE_ADDRESS
                } else {
                    theme::SURFACE_CONTROL
                };
                self.rounded(rect, theme::RADIUS_BOOKMARK, color);
            }
            if item.icon == Icon::Folder {
                self.icon(
                    Icon::Folder,
                    rect.child(bar(9.125), bar(9.15), bar(15.75), bar(11.7)),
                    None,
                );
                self.text(
                    &item.label,
                    BAR_LABEL,
                    theme::TEXT_BOOKMARK,
                    rect.x + bar(34.0),
                    rect.y + bar(7.0),
                );
            } else {
                let icon = rect.child(bar(8.0), bar(7.0), bar(16.0), bar(16.0));
                self.icon(item.icon, icon, None);
                self.text(
                    &item.label,
                    BAR_LABEL,
                    theme::TEXT_BOOKMARK,
                    rect.x + bar(32.0),
                    rect.y + bar(7.0),
                );
            }
        }

        if let Some(more) = scene.more_bookmarks {
            let (cx, cy) = more.center();
            let visual = Rect::centered(cx, cy, bar(36.0), bar(30.0));
            let fill = if self.pressed(Target::MoreBookmarks) {
                theme::STROKE_ADDRESS
            } else {
                theme::SURFACE_CONTROL
            };
            self.rounded(visual, theme::RADIUS_BOOKMARK, fill);
            self.icon(
                Icon::More,
                Rect::centered(cx, cy, bar(16.0), bar(16.0)),
                Some(theme::ICON_NEUTRAL),
            );
        }
    }
}
