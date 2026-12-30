use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

macro_rules! rgba_fns {
    (const { $(fn $cn:ident($($ca:tt)*) -> $cr:ty => $cb:expr;)* } dyn { $(fn $dn:ident($($da:tt)*) -> $dr:ty => $db:expr;)* }) => {
        impl Rgba8 {
            $(pub const fn $cn($($ca)*) -> $cr { $cb })*
            $(pub fn $dn($($da)*) -> $dr { $db })*
        }
    };
}

rgba_fns!(
    const {
        fn from_argb(v: u32) -> Self => Self { a: (v >> 24) as u8, r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 };
        fn rgb(r: u8, g: u8, b: u8) -> Self => Self { r, g, b, a: 255 };
        fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self => Self { r, g, b, a };
        fn to_argb(self) -> u32 => ((self.a as u32) << 24) | ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32);
    }
    dyn {
        fn with_alpha_f32(self, alpha: f32) -> Self => Self { a: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8, ..self };
        fn to_css_rgba(self) -> String => if self.a == 255 { format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b) } else { format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, self.a as f32 / 255.0) };
        fn relative_luminance(self) -> f64 => {
            let lin = |c: u8| { let s = c as f64 / 255.0; if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) } };
            0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
        };
        fn over(self, bg: Rgba8) -> Rgba8 => {
            if self.a == 255 { return self; }
            let (a, inv) = (self.a as f64 / 255.0, 1.0 - self.a as f64 / 255.0);
            let mix = |f: u8, b: u8| (f as f64 * a + b as f64 * inv).round() as u8;
            Rgba8::rgb(mix(self.r, bg.r), mix(self.g, bg.g), mix(self.b, bg.b))
        };
        fn contrast_ratio(self, bg: Rgba8) -> f64 => {
            let (l1, l2) = (self.over(bg).relative_luminance(), bg.relative_luminance());
            (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
        };
    }
);

pub struct TideColors;
macro_rules! def_colors { ($($k:ident : $hex:literal),* $(,)?) => { impl TideColors { $(pub const $k: Rgba8 = Rgba8::from_argb($hex);)* } }; }
def_colors!(
    WHITE: 0xFFFFFFFF, INK: 0xFF141413, INK2: 0xFF555450, INK3: 0xFF8A8883, INK4: 0xFFBCB9B2,
    PAPER: 0xFFFFFFFF, PAPER2: 0xFFF2F1ED, PAPER3: 0xFFF7F6F3, PAPER4: 0xFFEAE8E2,
    RAIL_BG: 0xFFF2F1ED, ACTIVE_PILL: 0xFFFFFFFF, SHEET_BG: 0xFFFAF9F6, SPECULAR: 0xBFFFFFFF,
    LINE: 0x13141413, LINE_STRONG: 0x22141413, ACCENT: 0xFF2B5B84, ACCENT_SOFT: 0x1A2B5B84,
    ACCENT_RING: 0x2E2B5B84, RED: 0xFFDC2626, RED_SOFT: 0xFFFEF2F2, GREEN: 0xFF16A34A,
    GREEN_DOT: 0xFF22C55E, GREEN_SOFT: 0xFFECFDF3, AMBER: 0xFFD97706, AMBER_SOFT: 0xFFFEF3C7,
    PURPLE: 0xFF7C3AED, PURPLE_SOFT: 0xFFF3E8FF, DARK_BRAND_SURFACE: 0xFF3B6E9C,
    DARK_ON_INK: 0xFF111214, LIGHT_AMBER_TEXT: 0xFFB45309, LIGHT_GREEN_TEXT: 0xFF147639,
    LIGHT_RED_TEXT: 0xFFB91C1C, DARK_RED_TEXT: 0xFFFCA5A5, LIGHT_DANGER_SURFACE: 0xFFDC2626,
    DARK_DANGER_SURFACE: 0xFFC81E1E, LIGHT_BACKDROP: 0x55141413,
    DARK_BACKDROP: 0x88000000, LIGHTBOX_SCRIM: 0xE0090A0D, LIGHTBOX_MOBILE_BG: 0xFF000000,
    LIGHTBOX_WINDOWS_BAR: 0xBA0C0D11, LIGHTBOX_CHROME_BG: 0xAD181A1F, LIGHTBOX_CHROME_HOVER: 0xD82E323C,
    LIGHTBOX_DOCK_BG: 0xD6181A1F, LIGHTBOX_DOCK_HOVER: 0x21FFFFFF, LIGHTBOX_CIRCLE_BG: 0x66181A1F,
    LIGHTBOX_CIRCLE_HOVER: 0x99252830, LIGHTBOX_COUNTER_BG: 0x88141416, LIGHTBOX_KEYCAP_BG: 0x1AFFFFFF,
    LIGHTBOX_BORDER: 0x24FFFFFF, LIGHTBOX_BORDER_STRONG: 0x47FFFFFF, LIGHTBOX_INK: 0xFFF5F4F0,
    LIGHTBOX_INK_SOFT: 0xE6F5F4F0, LIGHTBOX_INK_MUTED: 0xB3F5F4F0, LIGHTBOX_INK_DISABLED: 0x52F5F4F0,
    VIDEO_STAGE_BG: 0xFF0B0D10, VIDEO_DECK_BG: 0xCC181B20, VIDEO_ERROR_CARD_BG: 0xFF16191E,
    VIDEO_POSTER_BG: 0xFF181E27, VIDEO_POSTER_FALLBACK_GLOW: 0x2E3B6E9C,
    MEDIA_BADGE_BG: 0xBF141413, MEDIA_SCRIM_TOP: 0x990B0D11, MEDIA_SCRIM_BOTTOM: 0x850B0D11,
    MEDIA_PLAY_CIRCLE_BG: 0x9E121418, MEDIA_PLAY_CIRCLE_HOVER_BG: 0xCC121418,
    MEDIA_PLAY_CIRCLE_BORDER: 0x78FFFFFF, LIGHT_BRAND_SURFACE_DEEP: 0xFF214869,
    DARK_BRAND_SURFACE_DEEP: 0xFF2E5880, LIGHT_CODE_SURFACE: 0xFFFAF9F6, DARK_CODE_SURFACE: 0xFF12141A,
    LIGHT_DIFF_ADD_BG: 0xFFECFDF3, DARK_DIFF_ADD_BG: 0x2416A34A,
    LIGHT_DIFF_ADD_TEXT: 0xFF15803D, DARK_DIFF_ADD_TEXT: 0xFF6EE7B7,
    LIGHT_DIFF_DEL_BG: 0xFFFEF2F2, DARK_DIFF_DEL_BG: 0x26DC2626,
    LIGHT_DIFF_DEL_TEXT: 0xFFB91C1C, DARK_DIFF_DEL_TEXT: 0xFFFCA5A5,
    LIGHT_DIFF_HUNK_BG: 0x142B5B84, DARK_DIFF_HUNK_BG: 0x246EA8DC,
    LIGHT_DIFF_HUNK_TEXT: 0xFF2B5B84, DARK_DIFF_HUNK_TEXT: 0xFF93C5FD,
    LIGHT_SPOILER_BG: 0xFFE4E2DC, DARK_SPOILER_BG: 0xFF2B2F3A,
    LIGHT_SPOILER_HOVER: 0xFFD9D6CE, DARK_SPOILER_HOVER: 0xFF353A48,
    LIGHT_SHEET_CANVAS: 0xFFF5F4F0, DARK_SHEET_CANVAS: 0xFF15171C,
    LIGHT_SHEET_CARD: 0xFFFFFFFF, DARK_SHEET_CARD: 0xFF1E2128,
    LIGHT_SHEET_CARD_BORDER: 0x0F141413, DARK_SHEET_CARD_BORDER: 0x11FFFFFF,
    LIGHT_SHEET_DIVIDER: 0x0E141413, DARK_SHEET_DIVIDER: 0x10FFFFFF,
    LIGHT_SHEET_ICON_BG: 0xFFF3F2EE, DARK_SHEET_ICON_BG: 0x11FFFFFF,
    LIGHT_SHEET_CLOSE_BG: 0x10141413, DARK_SHEET_CLOSE_BG: 0x14FFFFFF,
    LIGHT_SHEET_CLOSE_HOVER: 0x1C141413, DARK_SHEET_CLOSE_HOVER: 0x24FFFFFF,
    OBSIDIAN_SHEET_BG: 0xF0181A1F, OBSIDIAN_SHEET_CARD: 0x13FFFFFF,
    OBSIDIAN_SHEET_CARD_HOVER: 0x1EFFFFFF, OBSIDIAN_SHEET_BORDER: 0x18FFFFFF,
    OBSIDIAN_SHEET_LINE: 0x14FFFFFF, OBSIDIAN_SHEET_ICON_BG: 0x16FFFFFF,
    OBSIDIAN_SHEET_GRAB: 0x3DFFFFFF, OBSIDIAN_SHEET_CLOSE_BG: 0x1AFFFFFF,
    OBSIDIAN_SHEET_CLOSE_HOVER: 0x2EFFFFFF, OBSIDIAN_SHEET_ACCENT_BG: 0x386EA8DC,
    OBSIDIAN_SHEET_ACCENT_FG: 0xFF8FC0EB, OBSIDIAN_SHEET_AMBER_BG: 0x33FBBF24,
    OBSIDIAN_SHEET_AMBER_FG: 0xFFFCD34D, OBSIDIAN_SHEET_DANGER_BG: 0x29F87171,
    OBSIDIAN_SHEET_DANGER_FG: 0xFFF87171,
    SUPPORT_PRESET_OARCHAT: 0xFF2B5B84, SUPPORT_PRESET_OARCHAT_DARK: 0xFF3B6E9C,
    SUPPORT_PRESET_MINIMAL: 0xFF141413, SUPPORT_PRESET_MINIMAL_DARK: 0xFFEAE8E2,
    SUPPORT_PRESET_WARM: 0xFFA44A2A, SUPPORT_PRESET_WARM_DARK: 0xFFAC4E2D,
    SUPPORT_PRESET_EMERALD: 0xFF0F766E, SUPPORT_PRESET_EMERALD_DARK: 0xFF0E7D73,
    SUPPORT_PRESET_WARM_STREAM: 0xFFF6EFE6, SUPPORT_PRESET_WARM_STREAM_DARK: 0xFF1A1613,
    SUPPORT_PRESET_EMERALD_STREAM: 0xFFF5FAF9, SUPPORT_PRESET_EMERALD_STREAM_DARK: 0xFF101918,
);

pub const GOOGLE_G_MARK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92c-.26 1.37-1.04 2.53-2.21 3.31v2.77h3.57c2.08-1.92 3.28-4.74 3.28-8.09z"/><path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84C3.99 20.53 7.7 23 12 23z"/><path fill="#FBBC05" d="M5.84 14.09c-.22-.66-.35-1.36-.35-2.09s.13-1.43.35-2.09V7.07H2.18C1.43 8.55 1 10.22 1 12s.43 3.45 1.18 4.93l2.85-2.22.81-.62z"/><path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15C17.45 2.09 14.97 1 12 1 7.7 1 3.99 3.47 2.18 7.07l3.66 2.84c.87-2.6 3.3-4.53 6.16-4.53z"/></svg>"##;

const OARCHAT_TWIN_OAR_PATH_A: &str = "M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z";
const OARCHAT_TWIN_OAR_PATH_B: &str = "M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z";

/// Generates the OarChat desktop status-bar / system-tray icon SVG using the official
/// twin-oar brand mark and Quiet Precision v5.0 palette tokens.
///
/// - `template_monochrome = true` (macOS): transparent canvas + black alpha-channel twin-oar
///   mark so AppKit `NSImage::setTemplate(true)` automatically renders crisp white on dark
///   menu bars and crisp black on light menu bars (`dimmed_dnd` softens alpha to 0.45).
/// - `template_monochrome = false` (Windows / Linux): high-contrast carbon ceramic squircle
///   with subtle light border and white twin-oar mark so the icon stays legible on both Light
///   and Dark taskbars/panels, plus an optional top-right red unread notification dot.
pub fn desktop_tray_icon_svg(
    template_monochrome: bool,
    unread_dot: bool,
    dimmed_dnd: bool,
) -> String {
    if template_monochrome {
        let opacity = if dimmed_dnd { "0.45" } else { "1" };
        let fill = TideColors::INK.to_css_rgba();
        return format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 64 64" fill="none"><g fill="{fill}" fill-opacity="{opacity}" transform="translate(-1.92 -1.92) scale(1.06)"><path d="{OARCHAT_TWIN_OAR_PATH_A}"/><path d="{OARCHAT_TWIN_OAR_PATH_B}"/></g></svg>"#
        );
    }
    let bg_top = TideColors::DARK_SHEET_CARD.to_css_rgba();
    let bg = TideColors::INK.to_css_rgba();
    let border = TideColors::WHITE.with_alpha_f32(0.36).to_css_rgba();
    let fg = TideColors::WHITE.to_css_rgba();
    let fg_opacity = if dimmed_dnd { "0.55" } else { "1" };
    let dot = if unread_dot && !dimmed_dnd {
        let red = TideColors::RED.to_css_rgba();
        format!(
            r#"<circle cx="53" cy="11" r="9.5" fill="{red}" stroke="{bg}" stroke-width="2.5"/>"#
        )
    } else {
        String::new()
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 64 64" fill="none"><defs><linearGradient id="oarTrayBg" x1="10" y1="4" x2="54" y2="60" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="{bg_top}"/><stop offset="100%" stop-color="{bg}"/></linearGradient></defs><rect x="2.25" y="2.25" width="59.5" height="59.5" rx="15" fill="url(#oarTrayBg)" stroke="{border}" stroke-width="2.5"/><g fill="{fg}" fill-opacity="{fg_opacity}" transform="translate(5.12 5.12) scale(0.84)"><path d="{OARCHAT_TWIN_OAR_PATH_A}"/><path d="{OARCHAT_TWIN_OAR_PATH_B}"/></g>{dot}</svg>"#
    )
}

macro_rules! def_palette {
    ($($f:ident: $light:ident / $dark:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct TidePalette { pub is_dark: bool, $(pub $f: Rgba8,)* }
        impl TidePalette {
            pub const fn light() -> Self { Self { is_dark: false, $($f: TideColors::$light,)* } }
            pub const fn dark() -> Self { Self { is_dark: true, $($f: Rgba8::from_argb($dark),)* } }
        }
    };
}
def_palette!(
    ink: INK / 0xFFECEBE8, ink2: INK2 / 0xFFA6A5A0, ink3: INK3 / 0xFF74736E, ink4: INK4 / 0xFF4A4945,
    paper: PAPER / 0xFF131417, paper2: PAPER2 / 0xFF191B21, paper3: PAPER3 / 0xFF1D2027, paper4: PAPER4 / 0xFF232730,
    rail_bg: RAIL_BG / 0xFF0C0D0F, active_pill: ACTIVE_PILL / 0xFF1F2229, sheet_bg: SHEET_BG / 0xFF16181D,
    specular: SPECULAR / 0x12FFFFFF, line: LINE / 0x14FFFFFF, line_strong: LINE_STRONG / 0x24FFFFFF,
    accent: ACCENT / 0xFF6EA8DC, accent_soft: ACCENT_SOFT / 0x2E6EA8DC, red: RED / 0xFFF87171, red_soft: RED_SOFT / 0x24F87171,
    green: GREEN / 0xFF34D399, green_soft: GREEN_SOFT / 0x2134D399, amber: AMBER / 0xFFFBBF24, amber_soft: AMBER_SOFT / 0x24FBBF24,
    purple: PURPLE / 0xFFA78BFA, purple_soft: PURPLE_SOFT / 0x24A78BFA,
);

macro_rules! pal_methods {
    (const { $($cn:ident($cs:ident) => $cb:expr),* $(,)? } dyn { $($dn:ident($ds:ident) => $db:expr),* $(,)? }) => {
        impl TidePalette { $(pub const fn $cn($cs) -> Rgba8 { $cb })* $(pub fn $dn($ds) -> Rgba8 { $db })* }
    };
}
pal_methods!(
    const {
        canvas(self) => self.rail_bg, surface(self) => self.paper, well(self) => self.paper4, subtle(self) => self.paper3,
        lightbox_scrim(self) => TideColors::LIGHTBOX_SCRIM, lightbox_mobile_bg(self) => TideColors::LIGHTBOX_MOBILE_BG,
        lightbox_windows_bar(self) => TideColors::LIGHTBOX_WINDOWS_BAR, lightbox_chrome_bg(self) => TideColors::LIGHTBOX_CHROME_BG,
        lightbox_chrome_hover(self) => TideColors::LIGHTBOX_CHROME_HOVER, lightbox_dock_bg(self) => TideColors::LIGHTBOX_DOCK_BG,
        lightbox_dock_hover(self) => TideColors::LIGHTBOX_DOCK_HOVER, lightbox_circle_bg(self) => TideColors::LIGHTBOX_CIRCLE_BG,
        lightbox_circle_hover(self) => TideColors::LIGHTBOX_CIRCLE_HOVER, lightbox_counter_bg(self) => TideColors::LIGHTBOX_COUNTER_BG,
        lightbox_keycap_bg(self) => TideColors::LIGHTBOX_KEYCAP_BG, lightbox_border(self) => TideColors::LIGHTBOX_BORDER,
        lightbox_border_strong(self) => TideColors::LIGHTBOX_BORDER_STRONG, lightbox_ink(self) => TideColors::LIGHTBOX_INK,
        lightbox_ink_soft(self) => TideColors::LIGHTBOX_INK_SOFT, lightbox_ink_muted(self) => TideColors::LIGHTBOX_INK_MUTED,
        lightbox_ink_disabled(self) => TideColors::LIGHTBOX_INK_DISABLED, video_stage_bg(self) => TideColors::VIDEO_STAGE_BG,
        video_deck_bg(self) => TideColors::VIDEO_DECK_BG, video_error_card_bg(self) => TideColors::VIDEO_ERROR_CARD_BG,
        video_poster_bg(self) => TideColors::VIDEO_POSTER_BG,
        video_poster_fallback_glow(self) => TideColors::VIDEO_POSTER_FALLBACK_GLOW,
        media_badge_bg(self) => TideColors::MEDIA_BADGE_BG,
        media_scrim_top(self) => TideColors::MEDIA_SCRIM_TOP,
        media_scrim_bottom(self) => TideColors::MEDIA_SCRIM_BOTTOM,
        media_play_circle_bg(self) => TideColors::MEDIA_PLAY_CIRCLE_BG,
        media_play_circle_hover_bg(self) => TideColors::MEDIA_PLAY_CIRCLE_HOVER_BG,
        media_play_circle_border(self) => TideColors::MEDIA_PLAY_CIRCLE_BORDER,
        on_brand(self) => TideColors::WHITE, avatar_hover_scrim(self) => Rgba8::rgba(0, 0, 0, 122),
        focus_border(self) => self.accent, selection_border(self) => self.accent, unselected_card_bg(self) => self.sheet_bg,
        on_ink(self) => [TideColors::WHITE, TideColors::DARK_ON_INK][self.is_dark as usize],
        brand_surface(self) => [self.accent, TideColors::DARK_BRAND_SURFACE][self.is_dark as usize],
        brand_surface_deep(self) => [TideColors::LIGHT_BRAND_SURFACE_DEEP, TideColors::DARK_BRAND_SURFACE_DEEP][self.is_dark as usize],
        backdrop(self) => [TideColors::LIGHT_BACKDROP, TideColors::DARK_BACKDROP][self.is_dark as usize],
        danger_surface(self) => [TideColors::LIGHT_DANGER_SURFACE, TideColors::DARK_DANGER_SURFACE][self.is_dark as usize],
        amber_text(self) => [TideColors::LIGHT_AMBER_TEXT, self.amber][self.is_dark as usize],
        green_text(self) => [TideColors::LIGHT_GREEN_TEXT, self.green][self.is_dark as usize],
        red_text(self) => [TideColors::LIGHT_RED_TEXT, TideColors::DARK_RED_TEXT][self.is_dark as usize],
        accent_ring(self) => [TideColors::ACCENT_RING, Rgba8::from_argb(0x3D6EA8DC)][self.is_dark as usize],
        green_dot(self) => [TideColors::GREEN_DOT, self.green][self.is_dark as usize],
        focus_halo(self) => Rgba8::from_argb([0x242B5B84, 0x336EA8DC][self.is_dark as usize]),
        selection_card_bg(self) => [self.paper, self.active_pill][self.is_dark as usize],
        code_surface(self) => [TideColors::LIGHT_CODE_SURFACE, TideColors::DARK_CODE_SURFACE][self.is_dark as usize],
        diff_add_bg(self) => [TideColors::LIGHT_DIFF_ADD_BG, TideColors::DARK_DIFF_ADD_BG][self.is_dark as usize],
        diff_add_text(self) => [TideColors::LIGHT_DIFF_ADD_TEXT, TideColors::DARK_DIFF_ADD_TEXT][self.is_dark as usize],
        diff_del_bg(self) => [TideColors::LIGHT_DIFF_DEL_BG, TideColors::DARK_DIFF_DEL_BG][self.is_dark as usize],
        diff_del_text(self) => [TideColors::LIGHT_DIFF_DEL_TEXT, TideColors::DARK_DIFF_DEL_TEXT][self.is_dark as usize],
        diff_hunk_bg(self) => [TideColors::LIGHT_DIFF_HUNK_BG, TideColors::DARK_DIFF_HUNK_BG][self.is_dark as usize],
        diff_hunk_text(self) => [TideColors::LIGHT_DIFF_HUNK_TEXT, TideColors::DARK_DIFF_HUNK_TEXT][self.is_dark as usize],
        spoiler_bg(self) => [TideColors::LIGHT_SPOILER_BG, TideColors::DARK_SPOILER_BG][self.is_dark as usize],
        spoiler_hover(self) => [TideColors::LIGHT_SPOILER_HOVER, TideColors::DARK_SPOILER_HOVER][self.is_dark as usize],
        sheet_canvas(self) => [TideColors::LIGHT_SHEET_CANVAS, TideColors::DARK_SHEET_CANVAS][self.is_dark as usize],
        sheet_card(self) => [TideColors::LIGHT_SHEET_CARD, TideColors::DARK_SHEET_CARD][self.is_dark as usize],
        sheet_card_border(self) => [TideColors::LIGHT_SHEET_CARD_BORDER, TideColors::DARK_SHEET_CARD_BORDER][self.is_dark as usize],
        sheet_divider(self) => [TideColors::LIGHT_SHEET_DIVIDER, TideColors::DARK_SHEET_DIVIDER][self.is_dark as usize],
        sheet_icon_bg(self) => [TideColors::LIGHT_SHEET_ICON_BG, TideColors::DARK_SHEET_ICON_BG][self.is_dark as usize],
        sheet_close_bg(self) => [TideColors::LIGHT_SHEET_CLOSE_BG, TideColors::DARK_SHEET_CLOSE_BG][self.is_dark as usize],
        sheet_close_hover(self) => [TideColors::LIGHT_SHEET_CLOSE_HOVER, TideColors::DARK_SHEET_CLOSE_HOVER][self.is_dark as usize],
        obsidian_sheet_bg(self) => TideColors::OBSIDIAN_SHEET_BG,
        obsidian_sheet_card(self) => TideColors::OBSIDIAN_SHEET_CARD,
        obsidian_sheet_card_hover(self) => TideColors::OBSIDIAN_SHEET_CARD_HOVER,
        obsidian_sheet_border(self) => TideColors::OBSIDIAN_SHEET_BORDER,
        obsidian_sheet_line(self) => TideColors::OBSIDIAN_SHEET_LINE,
        obsidian_sheet_icon_bg(self) => TideColors::OBSIDIAN_SHEET_ICON_BG,
        obsidian_sheet_grab(self) => TideColors::OBSIDIAN_SHEET_GRAB,
        obsidian_sheet_close_bg(self) => TideColors::OBSIDIAN_SHEET_CLOSE_BG,
        obsidian_sheet_close_hover(self) => TideColors::OBSIDIAN_SHEET_CLOSE_HOVER,
        obsidian_sheet_accent_bg(self) => TideColors::OBSIDIAN_SHEET_ACCENT_BG,
        obsidian_sheet_accent_fg(self) => TideColors::OBSIDIAN_SHEET_ACCENT_FG,
        obsidian_sheet_amber_bg(self) => TideColors::OBSIDIAN_SHEET_AMBER_BG,
        obsidian_sheet_amber_fg(self) => TideColors::OBSIDIAN_SHEET_AMBER_FG,
        obsidian_sheet_danger_bg(self) => TideColors::OBSIDIAN_SHEET_DANGER_BG,
        obsidian_sheet_danger_fg(self) => TideColors::OBSIDIAN_SHEET_DANGER_FG,
    }
    dyn {
        accent_border(self) => self.accent.with_alpha_f32([0.28, 0.34][self.is_dark as usize]),
        accent_soft_hover(self) => self.accent.with_alpha_f32([0.145, 0.24][self.is_dark as usize]),
        amber_border(self) => self.amber.with_alpha_f32([0.28, 0.34][self.is_dark as usize]),
        danger_border(self) => self.red.with_alpha_f32([0.24, 0.30][self.is_dark as usize]),
        quote_accent_bar(self) => self.accent.with_alpha_f32(0.72),
        green_border(self) => self.green.with_alpha_f32([0.24, 0.32][self.is_dark as usize]),
        purple_border(self) => self.purple.with_alpha_f32([0.24, 0.32][self.is_dark as usize]),
    }
);

/// Parsed visual override tokens extracted from the Live Support Settings `custom_css`
/// editor so the client-side Live Widget Preview reflects manual CSS edits in real time
/// (hex parsing stays encapsulated inside `oarchat-theme` to keep client crates color-literal-free).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SupportCssPreviewOverrides {
    pub primary: Option<Rgba8>,
    pub on_primary: Option<Rgba8>,
    pub header_bg: Option<Rgba8>,
    pub header_text: Option<Rgba8>,
    pub stream_bg: Option<Rgba8>,
    pub surface_bg: Option<Rgba8>,
    pub text_color: Option<Rgba8>,
    pub muted_color: Option<Rgba8>,
    pub radius: Option<f32>,
    pub bubble_radius: Option<f32>,
}

fn strip_preview_css_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                break;
            }
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn parse_css_hex_color(raw: &str) -> Option<Rgba8> {
    let idx = raw.find('#')?;
    let rest = &raw[idx + 1..];
    let hex_len = rest.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
    let hex = &rest[..hex_len];
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Rgba8::rgb(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Rgba8::rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Rgba8::rgba(r, g, b, a))
        }
        _ => None,
    }
}

fn parse_css_px(raw: &str) -> Option<f32> {
    let trimmed = raw.trim().trim_end_matches("px").trim();
    let v: f32 = trimmed.parse().ok()?;
    v.is_finite().then(|| v.clamp(0.0, 28.0))
}

pub fn parse_support_css_preview(css: &str) -> SupportCssPreviewOverrides {
    let cleaned = strip_preview_css_comments(css);
    let mut out = SupportCssPreviewOverrides::default();
    for decl in cleaned.split([';', '{', '}']) {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "--oarchat-primary" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.primary = Some(c);
                }
            }
            "--oarchat-on-primary" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.on_primary = Some(c);
                }
            }
            "--oarchat-header-bg" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.header_bg = Some(c);
                }
            }
            "--oarchat-header-text" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.header_text = Some(c);
                }
            }
            "--oarchat-stream-bg" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.stream_bg = Some(c);
                }
            }
            "--oarchat-bg" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.surface_bg = Some(c);
                }
            }
            "--oarchat-text" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.text_color = Some(c);
                }
            }
            "--oarchat-muted" => {
                if let Some(c) = parse_css_hex_color(val) {
                    out.muted_color = Some(c);
                }
            }
            "--oarchat-radius" => {
                if let Some(r) = parse_css_px(val) {
                    out.radius = Some(r);
                }
            }
            "--oarchat-bubble-radius" => {
                if let Some(r) = parse_css_px(val) {
                    out.bubble_radius = Some(r);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_support_custom_css_preview_variables() {
        let ov = parse_support_css_preview(
            "/* --oarchat-primary: #FF0000; */\n:root {\n  --oarchat-primary: #0F766E;\n  --oarchat-header-bg: linear-gradient(135deg, #0F766E 0%, #059669 100%);\n  --oarchat-header-text: #FFF;\n  --oarchat-stream-bg: #F5FAF9;\n  --oarchat-text: #141413;\n  --oarchat-muted: #5F6B68;\n  --oarchat-radius: 20px;\n}",
        );
        assert_eq!(ov.primary, Some(Rgba8::rgb(0x0F, 0x76, 0x6E)));
        assert_eq!(ov.header_bg, Some(Rgba8::rgb(0x0F, 0x76, 0x6E)));
        assert_eq!(ov.header_text, Some(Rgba8::rgb(0xFF, 0xFF, 0xFF)));
        assert_eq!(ov.stream_bg, Some(Rgba8::rgb(0xF5, 0xFA, 0xF9)));
        assert_eq!(ov.text_color, Some(Rgba8::rgb(0x14, 0x14, 0x13)));
        assert_eq!(ov.muted_color, Some(Rgba8::rgb(0x5F, 0x6B, 0x68)));
        assert_eq!(ov.radius, Some(20.0));

        // Verify dark/light support preset button contrast meets WCAG AA (>= 4.5:1)
        assert!(
            TideColors::WHITE.contrast_ratio(TideColors::SUPPORT_PRESET_WARM_DARK) >= 4.5,
            "warm dark preset primary must satisfy WCAG AA with white text"
        );
        assert!(
            TideColors::WHITE.contrast_ratio(TideColors::SUPPORT_PRESET_EMERALD_DARK) >= 4.5,
            "emerald dark preset primary must satisfy WCAG AA with white text"
        );
        assert!(
            TideColors::DARK_ON_INK.contrast_ratio(TideColors::SUPPORT_PRESET_MINIMAL_DARK) >= 10.0,
            "minimal dark preset primary must use dark on_ink text"
        );
    }

    #[test]
    fn light_and_dark_palettes_meet_quiet_precision_v5_wcag_contrast() {
        let light = TidePalette::light();
        let dark = TidePalette::dark();

        // AAA body text
        assert!(light.ink.contrast_ratio(light.surface()) >= 15.0);
        assert!(light.ink2.contrast_ratio(light.surface()) >= 7.0);
        assert!(dark.ink.contrast_ratio(dark.surface()) >= 14.0);
        assert!(dark.ink2.contrast_ratio(dark.surface()) >= 7.0);

        // Brand CTA AA+ contrast
        assert!(light.on_brand().contrast_ratio(light.brand_surface()) >= 7.0);
        assert!(dark.on_brand().contrast_ratio(dark.brand_surface()) >= 5.0);
        assert!(dark.accent.contrast_ratio(dark.surface()) >= 7.0);

        // Amber alert text AA contrast on amber_soft
        assert!(
            light
                .amber_text()
                .contrast_ratio(light.amber_soft.over(light.surface()))
                >= 4.5
        );

        // Destructive button surface + semantic success/error banner text WCAG AA (>= 4.5:1)
        assert!(
            light.on_brand().contrast_ratio(light.danger_surface()) >= 4.5,
            "light Danger button contrast must meet WCAG AA"
        );
        assert!(
            dark.on_brand().contrast_ratio(dark.danger_surface()) >= 4.5,
            "dark Danger button contrast must meet WCAG AA"
        );
        assert!(
            light
                .green_text()
                .contrast_ratio(light.green_soft.over(light.surface()))
                >= 4.5,
            "light Success banner text contrast must meet WCAG AA"
        );
        assert!(
            dark.green_text()
                .contrast_ratio(dark.green_soft.over(dark.surface()))
                >= 4.5,
            "dark Success banner text contrast must meet WCAG AA"
        );
        assert!(
            light
                .red_text()
                .contrast_ratio(light.red_soft.over(light.surface()))
                >= 4.5,
            "light Error banner text contrast must meet WCAG AA"
        );
        assert!(
            dark.red_text()
                .contrast_ratio(dark.red_soft.over(dark.surface()))
                >= 4.5,
            "dark Error banner text contrast must meet WCAG AA"
        );

        // Semantic diff token contrast on code_surface (Light & Dark AA+)
        assert!(
            light
                .diff_add_text()
                .contrast_ratio(light.diff_add_bg().over(light.code_surface()))
                >= 4.5
        );
        assert!(
            light
                .diff_del_text()
                .contrast_ratio(light.diff_del_bg().over(light.code_surface()))
                >= 4.5
        );
        assert!(
            light
                .diff_hunk_text()
                .contrast_ratio(light.diff_hunk_bg().over(light.code_surface()))
                >= 4.5
        );
        assert!(
            dark.diff_add_text()
                .contrast_ratio(dark.diff_add_bg().over(dark.code_surface()))
                >= 4.5
        );
        assert!(
            dark.diff_del_text()
                .contrast_ratio(dark.diff_del_bg().over(dark.code_surface()))
                >= 4.5
        );
        assert!(
            dark.diff_hunk_text()
                .contrast_ratio(dark.diff_hunk_bg().over(dark.code_surface()))
                >= 4.5
        );

        // Video cover overlay legibility over pure-white bright frames (WCAG AA+/AAA)
        assert!(
            light
                .lightbox_ink()
                .contrast_ratio(light.media_scrim_top().over(TideColors::WHITE))
                >= 4.5,
            "video cover top scrim must preserve >= 4.5:1 contrast over bright white frames"
        );
        assert!(
            light
                .lightbox_ink_soft()
                .contrast_ratio(light.media_badge_bg().over(TideColors::WHITE))
                >= 6.0,
            "standalone media frosted badge must preserve >= 6.0:1 contrast over pure white"
        );
        assert!(
            light.lightbox_ink_soft().contrast_ratio(
                light
                    .media_badge_bg()
                    .over(light.media_scrim_bottom().over(TideColors::WHITE))
            ) >= 10.0,
            "video metadata frosted pill over bottom scrim must preserve >= 10.0:1 AAA contrast over pure white"
        );
    }
}
