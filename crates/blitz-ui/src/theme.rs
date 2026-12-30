//! Design tokens from the "Foundations" page of "Browser Studies — Split B" (monochrome dark).

use femtovg::Color;

const fn hex(rgb: u32) -> Color {
    Color {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

// Eight dark surfaces: lighter means closer.
pub const SURFACE_PAGE: Color = hex(0x0010_1114);
pub const SURFACE_TABS: Color = hex(0x0016_171B);
pub const SURFACE_ADDRESS: Color = hex(0x001C_1D22);
pub const SURFACE_PANEL: Color = hex(0x0020_2126);
pub const SURFACE_SEARCH: Color = hex(0x0024_252B);
pub const SURFACE_RAISED: Color = hex(0x0025_262C);
pub const SURFACE_NEW_TAB: Color = hex(0x0026_272D);
pub const SURFACE_TOOLBAR: Color = hex(0x0029_2A30);
pub const SURFACE_CONTROL: Color = hex(0x0037_383F);
pub const SURFACE_WALLPAPER_CONTROLS: Color = hex(0x001C_1D21);

// Status surfaces & switch tracks.
pub const SURFACE_SAFE: Color = hex(0x0037_383F);
pub const SURFACE_PAUSED: Color = hex(0x0024_252B);
pub const SURFACE_OFF: Color = hex(0x0058_595F);

// Solid white marks your move; no hue accent is used.
pub const ACCENT_MAIN: Color = hex(0x00F6_F5F2);
pub const ICON_ON_ACCENT: Color = hex(0x0010_1114);
pub const DECOR_BUTTERFLY: Color = hex(0x008E_909B);
pub const STATUS_PROTECTED: Color = hex(0x00F6_F5F2);
pub const STATUS_PAUSED: Color = hex(0x00B0_B2BD);

// Strokes & dividers.
pub const STROKE_WINDOW: Color = hex(0x0051_5158);
pub const STROKE_BOOKMARK_DIVIDER: Color = hex(0x0051_525A);
pub const STROKE_NAV_SEPARATOR: Color = hex(0x0050_5157);
pub const STROKE_SEARCH: Color = hex(0x0048_4951);
pub const STROKE_PANEL: Color = hex(0x0045_464F);
pub const STROKE_ADDRESS: Color = hex(0x0042_434B);
pub const STROKE_WALLPAPER_DIVIDER: Color = hex(0x0040_4147);
pub const STROKE_WALLPAPER_CONTROLS: Color = hex(0x0030_3137);

// Text tokens.
pub const TEXT_PRIMARY: Color = hex(0x00F6_F5F2);
pub const TEXT_BOOKMARK: Color = hex(0x00EC_ECF1);
pub const TEXT_SHORTCUT: Color = hex(0x00DA_DBE2);
pub const TEXT_PLACEHOLDER: Color = hex(0x00CB_CDD6);
pub const TEXT_ADDRESS: Color = hex(0x00B7_B9C3);
pub const TEXT_SECONDARY: Color = hex(0x00B0_B2BD);
pub const TEXT_MUTED: Color = hex(0x008E_909B);
pub const TEXT_CLOCK: Color = hex(0x00F7_F7F5);

// Icon tokens.
pub const ICON_NEUTRAL: Color = hex(0x00E0_E1E7);
pub const ICON_WINDOW: Color = hex(0x00E8_E8EC);

/// Windows' own close-button red, used only while the window close button is hovered.
pub const WINDOW_CLOSE_HOVER: Color = hex(0x00C4_2B1C);

// Corner radii.
pub const RADIUS_CHECKBOX: f32 = 5.0;
pub const RADIUS_BOOKMARK: f32 = bar(7.0);
pub const RADIUS_WINDOW: f32 = 8.0;
pub const RADIUS_TAB_HOVER: f32 = bar(10.0);
pub const RADIUS_ROW: f32 = 12.0;
pub const RADIUS_NEW_TAB: f32 = bar(13.0);
pub const RADIUS_CARD: f32 = 14.0;
pub const RADIUS_CONTROL: f32 = bar(17.0);
pub const RADIUS_ADDRESS: f32 = bar(18.0);
pub const RADIUS_BUBBLE: f32 = 16.0;
pub const RADIUS_COMPOSER: f32 = 18.0;
pub const RADIUS_POPOVER: f32 = 20.0;
pub const RADIUS_WALLPAPER_CONTROLS: f32 = 21.0;
pub const RADIUS_SEARCH: f32 = 24.0;
pub const RADIUS_SHORTCUT: f32 = 24.0;

// Band dimensions & breakpoints.
/// The size of everything in the bars at the top of the window, compared with the design.
const BAR_SCALE: f32 = 0.9;

/// A length in the bars at the top of the window, from the one in the design.
#[must_use]
pub const fn bar(length: f32) -> f32 {
    length * BAR_SCALE
}

pub const TITLE_BAR_HEIGHT: f32 = bar(48.0);
pub const TOOLBAR_HEIGHT: f32 = bar(56.0);
pub const BOOKMARKS_HEIGHT: f32 = bar(38.0);
pub const AI_PANEL_WIDTH: f32 = 380.0;
/// Below this window width, Bolt covers the page instead of squeezing it.
pub const AI_OVERLAY_BREAKPOINT: f32 = 1000.0;
/// Minimum interactive target size (44 px).
pub const TARGET_MIN: f32 = 44.0;

/// Return `color` with its alpha multiplied by `alpha`.
#[must_use]
pub const fn with_alpha(color: Color, alpha: f32) -> Color {
    Color {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a * alpha,
    }
}

/// Linearly interpolate between two colours.
#[must_use]
pub fn mix(from: Color, to: Color, t: f32) -> Color {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Color::rgbaf(
        lerp(from.r, to.r),
        lerp(from.g, to.g),
        lerp(from.b, to.b),
        lerp(from.a, to.a),
    )
}
