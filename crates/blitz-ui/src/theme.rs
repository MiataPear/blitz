//! Design tokens from the Foundations page in Figma. The interface is monochrome: state is shown by
//! brightness, shape, and words, never by colour alone.

use femtovg::Color;

const fn hex(rgb: u32) -> Color {
    Color {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

pub const SURFACE_PAGE: Color = hex(0x0010_1114);
pub const SURFACE_TABS: Color = hex(0x0016_171B);
pub const SURFACE_TOOLBAR: Color = hex(0x0029_2A30);
pub const SURFACE_SEARCH: Color = hex(0x0024_252B);
pub const SURFACE_CONTROL: Color = hex(0x0037_383F);
pub const SURFACE_ADDRESS: Color = hex(0x001C_1D22);
pub const SURFACE_PANEL: Color = hex(0x0019_1A1F);
pub const SURFACE_POPOVER: Color = hex(0x0020_2126);
pub const SURFACE_COMPOSER: Color = hex(0x0025_262C);
pub const SURFACE_CHIP: Color = hex(0x0035_363E);
pub const SURFACE_NEW_TAB: Color = hex(0x0026_272D);
pub const SURFACE_WALLPAPER_CONTROLS: Color = hex(0x001C_1D21);
pub const SURFACE_SHIELD_PAUSED: Color = hex(0x0024_252B);
pub const SURFACE_BLOCKING_ACTIVE: Color = hex(0x0037_383F);
pub const SURFACE_BLOCKING_PAUSED: Color = hex(0x0024_252B);

pub const STROKE_WINDOW: Color = hex(0x0051_5158);
pub const STROKE_ADDRESS: Color = hex(0x0042_434B);
pub const STROKE_SEARCH: Color = hex(0x0048_4951);
pub const STROKE_POPOVER: Color = hex(0x0045_464F);
pub const STROKE_COMPOSER: Color = hex(0x0046_4750);
pub const STROKE_SUGGESTION: Color = hex(0x0034_353B);
pub const STROKE_PANEL: Color = hex(0x0038_3941);
pub const STROKE_RULE: Color = hex(0x0031_3239);
pub const STROKE_WALLPAPER_CONTROLS: Color = hex(0x0030_3137);
pub const STROKE_BOOKMARK_DIVIDER: Color = hex(0x0051_525A);
pub const STROKE_NAV_SEPARATOR: Color = hex(0x0050_5157);
pub const STROKE_WALLPAPER_DIVIDER: Color = hex(0x0040_4147);

pub const TEXT_PRIMARY: Color = hex(0x00F6_F5F2);
pub const TEXT_SECONDARY: Color = hex(0x00B0_B2BD);
pub const TEXT_ADDRESS: Color = hex(0x00B7_B9C3);
pub const TEXT_SEARCH: Color = hex(0x00CB_CDD6);
pub const TEXT_SHORTCUT: Color = hex(0x00DA_DBE2);
pub const TEXT_BOOKMARK: Color = hex(0x00EC_ECF1);
pub const TEXT_CLOCK: Color = hex(0x00F7_F7F5);
pub const TEXT_STATUS_DETAIL: Color = hex(0x00B0_B2BD);

pub const ICON_NEUTRAL: Color = hex(0x00E0_E1E7);
pub const ICON_WINDOW: Color = hex(0x00E8_E8EC);

/// Focus, selection, and the one action that matters.
pub const ACCENT: Color = hex(0x00F6_F5F2);
pub const WALLPAPER: Color = hex(0x008E_909B);
pub const STATUS_PROTECTED: Color = hex(0x00F6_F5F2);
pub const STATUS_PAUSED: Color = hex(0x00F6_F5F2);
pub const SWITCH_THUMB_ON: Color = hex(0x0010_1114);
pub const SWITCH_TRACK_OFF: Color = hex(0x0058_595F);

/// Windows' own close-button red, used only while the window close button is hovered.
pub const WINDOW_CLOSE_HOVER: Color = hex(0x00C4_2B1C);

pub const RADIUS_WINDOW: f32 = 8.0;
pub const RADIUS_CONTROL: f32 = 17.0;
pub const RADIUS_ADDRESS: f32 = 18.0;
pub const RADIUS_SEARCH: f32 = 26.0;
pub const RADIUS_POPOVER: f32 = 20.0;

pub const TITLE_BAR_HEIGHT: f32 = 48.0;
pub const TOOLBAR_HEIGHT: f32 = 56.0;
pub const BOOKMARKS_HEIGHT: f32 = 38.0;
pub const AI_PANEL_WIDTH: f32 = 380.0;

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
