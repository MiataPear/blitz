//! Tab strip, toolbar, address bar, and bookmarks bar painting.

use std::f32::consts::FRAC_PI_2;

use femtovg::{LineCap, Paint, Path, Renderer};

use crate::geometry::{Corner, Rect, angled_tab_path};
use crate::icons::Icon;
use crate::model::{NEW_TAB_URL, display_url};
use crate::paint::Painter;
use crate::scene::{ADDRESS_TEXT, LABEL, Target};
use crate::text::{Face, TextStyle};
use crate::theme::{self, with_alpha};

const PLUS_GLYPH: TextStyle = TextStyle::new(Face::Regular, 22.0);

impl<R: Renderer> Painter<'_, R> {
    // --- Title bar & tabs ----------------------------------------------------------------------

    pub(crate) fn tab_strip(&mut self) {
        let scene = self.scene;
        self.rect(scene.title_bar, theme::SURFACE_TABS);

        self.canvas.save();
        let clip = scene.tab_clip;
        self.canvas
            .intersect_scissor(clip.x, clip.y, clip.w, clip.h);
        for tab in &scene.tabs {
            let target = Target::Tab(tab.id);
            let hovered = self.hovered(target) || self.hovered(Target::CloseTab(tab.id));
            if tab.selected {
                let path = angled_tab_path(tab.rect);
                self.canvas
                    .fill_path(&path, &Paint::color(theme::SURFACE_TOOLBAR));
            } else if hovered {
                let hover = Rect::new(tab.rect.x, tab.rect.y + 4.0, tab.rect.w, 32.0);
                self.shape(
                    hover,
                    theme::RADIUS_TAB_HOVER,
                    Corner::Round,
                    theme::SURFACE_SEARCH,
                );
            }
            if tab.separator {
                let rect = Rect::new(tab.rect.x - 3.0, 17.0, 1.0, 19.0);
                self.rect(rect, theme::SURFACE_CONTROL);
            }

            let icon_x = if tab.narrow {
                16.0
            } else if tab.selected {
                14.0
            } else {
                12.0
            };
            let icon_rect = Rect::new(tab.rect.x + icon_x, tab.rect.y + 12.0, 16.0, 16.0);
            if tab.loading {
                let angle = self.spinner_angle();
                self.icon_rotated(Icon::Loading, icon_rect, angle, Some(theme::ICON_NEUTRAL));
            } else {
                if tab.sleeping {
                    self.canvas.save();
                    self.canvas.set_global_alpha(0.5);
                }
                self.icon(tab.icon, icon_rect, None);
                if tab.sleeping {
                    self.canvas.restore();
                }
            }

            // Shared with Bolt's white sparkle badge.
            if tab.shared_with_ai {
                let badge = if tab.selected {
                    (
                        Icon::SharedBadgeSelected,
                        Rect::new(tab.rect.x + 22.0, tab.rect.y + 19.0, 14.0, 14.0),
                    )
                } else {
                    (
                        Icon::SharedBadge,
                        Rect::new(tab.rect.x + 20.0, tab.rect.y + 19.0, 14.0, 14.0),
                    )
                };
                self.icon(badge.0, badge.1, None);
            }

            // Narrow sleeping moon badge.
            if tab.narrow && tab.sleeping {
                let bx = tab.rect.x + 24.0;
                let by = tab.rect.y + 19.0;
                self.circle(bx + 7.0, by + 7.0, 7.0, theme::SURFACE_TABS);
                self.icon(Icon::Moon, Rect::new(bx + 1.5, by + 1.5, 11.0, 11.0), None);
            }

            if !tab.narrow {
                let color = if tab.sleeping {
                    theme::TEXT_MUTED
                } else if tab.selected || hovered {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                };
                self.text(
                    &tab.title,
                    LABEL,
                    color,
                    tab.rect.x + 36.0,
                    tab.rect.y + 12.0,
                );
                if tab.sleeping {
                    self.icon(
                        Icon::Moon,
                        Rect::new(tab.rect.right() - 28.0, tab.rect.y + 12.0, 16.0, 16.0),
                        None,
                    );
                } else if let Some(close) = tab.close {
                    let (cx, cy) = (close.x + 18.0, tab.rect.y + 20.5);
                    if self.hovered(Target::CloseTab(tab.id)) {
                        let circle = Rect::centered(cx, cy, 22.0, 22.0);
                        self.rounded(circle, 9.0, theme::STROKE_ADDRESS);
                    }
                    self.cross(cx, cy, 3.9, 0.9, theme::ICON_WINDOW);
                }
            }
        }
        self.canvas.restore();

        let button = scene.new_tab;
        let color = if self.hovered(Target::NewTab) {
            theme::SURFACE_CONTROL
        } else {
            theme::SURFACE_NEW_TAB
        };
        let scale = self.press_scale(Target::NewTab);
        self.scaled(button.center(), scale, |p| {
            p.rounded(button, theme::RADIUS_NEW_TAB, color);
            p.text(
                "+",
                PLUS_GLYPH,
                theme::TEXT_PRIMARY,
                button.x + 8.0,
                button.y + 1.0,
            );
        });
        self.window_buttons();
    }

    fn window_buttons(&mut self) {
        if self.model.window_controls == crate::model::WindowControlsStyle::MacOs {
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
            match target {
                Target::Minimize => self.rect(rect.child(18.0, 24.0, 10.0, 1.0), color),
                Target::Maximize if self.model.maximized => {
                    self.outline(rect.child(18.0, 21.0, 8.0, 8.0), 1.5, color, 1.0);
                    self.line(
                        [
                            (rect.x + 20.0, rect.y + 19.5),
                            (rect.x + 28.5, rect.y + 19.5),
                        ],
                        1.0,
                        color,
                    );
                    self.line(
                        [
                            (rect.x + 28.5, rect.y + 19.0),
                            (rect.x + 28.5, rect.y + 27.0),
                        ],
                        1.0,
                        color,
                    );
                }
                Target::Maximize => {
                    self.outline(rect.child(18.0, 19.0, 10.0, 10.0), 1.5, color, 1.0);
                }
                _ => self.cross(rect.x + 23.0, rect.y + 24.0, 4.95, 1.0, color),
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
        let bar = self.scene.toolbar;
        self.rect(bar, theme::SURFACE_TOOLBAR);

        let pill = self.scene.nav_pill;
        self.rounded(pill, theme::RADIUS_CONTROL, theme::SURFACE_CONTROL);
        for (target, x) in [(Target::Back, 0.0), (Target::Forward, 44.0)] {
            if self.enabled(target) && self.hovered(target) {
                let color = if self.pressed(target) {
                    theme::STROKE_SEARCH
                } else {
                    theme::STROKE_ADDRESS
                };
                self.canvas.save();
                self.canvas
                    .intersect_scissor(pill.x + x, pill.y, 44.0, 38.0);
                self.rounded(pill, theme::RADIUS_CONTROL, color);
                self.canvas.restore();
            }
        }
        for (target, icon, x) in [
            (Target::Back, Icon::Back, 12.0),
            (Target::Forward, Icon::Forward, 56.0),
        ] {
            let tint = (!self.enabled(target)).then(|| with_alpha(theme::TEXT_SECONDARY, 0.4));
            let rect = pill.child(x, 9.0, 20.0, 20.0);
            let scale = self.press_scale(target);
            self.scaled(rect.center(), scale, |p| p.icon(icon, rect, tint));
        }
        self.rect(
            pill.child(43.5, 10.0, 1.0, 18.0),
            theme::STROKE_NAV_SEPARATOR,
        );

        let loading = self
            .model
            .active_tab
            .is_some_and(|id| self.model.is_tab_loading(id));
        self.toolbar_button(Target::Reload, true, |p, r| {
            let tint = (!p.enabled(Target::Reload)).then(|| with_alpha(theme::TEXT_SECONDARY, 0.4));
            if loading {
                p.icon(Icon::Close, r.child(11.0, 11.0, 16.0, 16.0), tint);
            } else {
                let icon_rect = r.child(9.0, 9.0, 20.0, 20.0);
                let spin = if p.ui.reload_motion.is_active(p.now) {
                    p.ui.reload_motion.value(p.now) * std::f32::consts::TAU
                } else {
                    0.0
                };
                if spin > 0.0 {
                    let (cx, cy) = icon_rect.center();
                    p.canvas.save();
                    p.canvas.translate(cx, cy);
                    p.canvas.rotate(spin);
                    p.canvas.translate(-cx, -cy);
                    p.icon(Icon::Reload, icon_rect, tint);
                    p.canvas.restore();
                } else {
                    p.icon(Icon::Reload, icon_rect, tint);
                }
            }
        });

        self.address();

        let paused = self.ui.state.blocking_paused;
        self.toolbar_button(Target::Shield, false, |p, r| {
            if paused {
                p.icon(Icon::ShieldPaused, r.child(7.0, 7.0, 20.95, 22.45), None);
            } else {
                p.icon(Icon::Shield, r.child(10.05, 8.55, 17.9, 20.9), None);
            }
        });
        self.toolbar_button(Target::Ai, false, |p, r| {
            p.sparkle(r.x + 8.0, r.y + 8.0, None);
        });
        let progress = self.model.active_download_progress();
        self.toolbar_button(Target::Downloads, false, |p, r| {
            let (cx, cy) = r.center();
            if let Some(frac) = progress {
                let mut track = Path::new();
                track.circle(cx, cy, 17.0);
                p.canvas.stroke_path(
                    &track,
                    &Paint::color(theme::SURFACE_CONTROL).with_line_width(2.0),
                );
                let mut arc = Path::new();
                arc.arc(
                    cx,
                    cy,
                    17.0,
                    -FRAC_PI_2,
                    -FRAC_PI_2 + std::f32::consts::TAU * frac.max(0.05),
                    femtovg::Solidity::Hole,
                );
                let paint = Paint::color(theme::ACCENT_MAIN)
                    .with_line_width(2.0)
                    .with_line_cap(LineCap::Round);
                p.canvas.stroke_path(&arc, &paint);
            }
            p.icon(Icon::Download, r.child(9.0, 9.0, 20.0, 20.0), None);
        });
        self.toolbar_button(Target::Menu, false, |p, r| {
            let (cx, cy) = r.center();
            for offset in [-7.0, 0.0, 7.0] {
                p.circle(cx + offset, cy, 1.5, theme::ICON_NEUTRAL);
            }
        });
    }

    fn toolbar_button(
        &mut self,
        target: Target,
        always_filled: bool,
        draw: impl FnOnce(&mut Self, Rect),
    ) {
        let Some(region) = self.scene.region(target) else {
            return;
        };
        let (cx, cy) = region.rect.center();
        let rect = Rect::centered(cx, cy, 38.0, 38.0);
        let fill = if self.pressed(target) && self.hovered(target) {
            Some(theme::STROKE_ADDRESS)
        } else if self.hovered(target) || always_filled {
            Some(theme::SURFACE_CONTROL)
        } else {
            None
        };
        let scale = self.press_scale(target);
        self.scaled((cx, cy), scale, |p| {
            if let Some(fill) = fill {
                p.rounded(rect, theme::RADIUS_CONTROL, fill);
            }
            draw(p, rect);
        });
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
                rect.child(22.0, 12.0, 16.0, 16.0),
                Some(theme::TEXT_SECONDARY),
            );
            self.single_line_field(
                Target::Address,
                self.model.search_engine.search_placeholder(),
                rect.y + 11.0,
                18.0,
            );
        } else {
            let url = self.model.active().map_or(NEW_TAB_URL, |tab| &tab.url);
            let label = self
                .ui
                .text
                .fit(display_url(url), ADDRESS_TEXT, rect.w - 100.0);
            let cx = rect.center().0;
            self.text_centered(&label, ADDRESS_TEXT, theme::TEXT_ADDRESS, cx, rect.y + 11.0);
            if self.scene.region(Target::Star).is_some() {
                let star = rect.child(rect.w - 33.0, 10.0, 20.0, 20.0);
                let saved = self.scene.region(Target::Star).and_then(|r| r.selected) == Some(true);
                let tint = if saved {
                    Some(theme::ACCENT_MAIN)
                } else if self.hovered(Target::Star) {
                    Some(theme::TEXT_PRIMARY)
                } else {
                    None
                };
                let scale = self.press_scale(Target::Star);
                self.scaled(star.center(), scale, |p| p.icon(Icon::Star, star, tint));
            }
        }
    }

    // --- Bookmarks bar -------------------------------------------------------------------------

    pub(crate) fn bookmarks(&mut self) {
        let scene = self.scene;
        let Some(bar) = scene.bookmarks_bar else {
            return;
        };
        self.rect(bar, theme::SURFACE_TOOLBAR);
        if scene.bar_items.is_empty() && scene.more_bookmarks.is_none() {
            self.text(
                "Star a page to keep it here.",
                crate::scene::CAPTION_TEXT,
                theme::TEXT_SECONDARY,
                bar.x + 22.0,
                bar.y + 9.0,
            );
        }
        if let Some(x) = scene.folder_divider {
            self.rect(
                Rect::new(x, bar.y + 8.0, 1.0, 18.0),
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
                self.icon(Icon::Folder, rect.child(8.0, 6.0, 18.0, 18.0), None);
                self.text(
                    &item.label,
                    LABEL,
                    theme::TEXT_BOOKMARK,
                    rect.x + 34.0,
                    rect.y + 7.0,
                );
            } else {
                self.site_icon(item.icon, rect.x + 8.0, rect.y + 7.0);
                self.text(
                    &item.label,
                    LABEL,
                    theme::TEXT_BOOKMARK,
                    rect.x + 32.0,
                    rect.y + 7.0,
                );
            }
        }

        if let Some(more) = scene.more_bookmarks {
            let (cx, cy) = more.center();
            let visual = Rect::centered(cx, cy, 36.0, 30.0);
            let fill = if self.pressed(Target::MoreBookmarks) {
                theme::STROKE_ADDRESS
            } else {
                theme::SURFACE_CONTROL
            };
            self.rounded(visual, theme::RADIUS_BOOKMARK, fill);
            self.icon(
                Icon::More,
                Rect::centered(cx, cy, 16.0, 16.0),
                Some(theme::ICON_NEUTRAL),
            );
        }
    }
}
