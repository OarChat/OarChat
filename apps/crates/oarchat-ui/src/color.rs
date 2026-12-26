use nsh_core::prelude::{AdaptiveColor, Hsla, rgba, transparent_black};
use oarchat_theme::{Rgba8, TidePalette};
use std::sync::OnceLock;

#[inline]
pub fn to_nsh_color(c: Rgba8) -> Hsla {
    rgba(((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | (c.a as u32)).into()
}

#[inline]
pub fn adaptive(light: Rgba8, dark: Rgba8) -> AdaptiveColor {
    AdaptiveColor::new(to_nsh_color(light), to_nsh_color(dark))
}

pub struct TideAdaptivePalette;

macro_rules! def_adaptive {
    ($l:ident, $d:ident; $($k:ident : $v:expr),* $(,)?) => {
        struct CachedAdaptivePalette { $($k: AdaptiveColor,)* }
        #[inline]
        fn cached_palette() -> &'static CachedAdaptivePalette {
            static P: OnceLock<CachedAdaptivePalette> = OnceLock::new();
            P.get_or_init(|| {
                let ($l, $d) = (TidePalette::light(), TidePalette::dark());
                CachedAdaptivePalette { $($k: $v,)* }
            })
        }
        impl TideAdaptivePalette {
            $(#[inline] pub fn $k() -> AdaptiveColor { cached_palette().$k })*
        }
    };
}

def_adaptive!(l, d;
    transparent: AdaptiveColor::new(transparent_black(), transparent_black()),
    canvas: adaptive(l.canvas(), d.canvas()), surface: adaptive(l.surface(), d.surface()), paper2: adaptive(l.paper2, d.paper2),
    active_pill: adaptive(l.active_pill, d.active_pill), sheet_bg: adaptive(l.sheet_bg, d.sheet_bg),
    menu_surface: adaptive(l.paper, d.sheet_bg), menu_border: adaptive(l.line, d.specular),
    dialog_footer_bg: adaptive(l.subtle(), d.paper), keycap_bg: adaptive(l.paper, d.active_pill),
    status_badge_bg: adaptive(l.subtle(), d.active_pill), status_tile_bg: adaptive(l.paper, d.paper3),
    status_tile_border: adaptive(l.line_strong, d.line), expiry_pill_bg: adaptive(l.paper, d.paper2),
    subtle: adaptive(l.subtle(), d.subtle()), well: adaptive(l.well(), d.well()),
    recessed_pill: adaptive(l.paper4, d.paper3), recessed_pill_hover: adaptive(l.paper3, d.paper4),
    ink: adaptive(l.ink, d.ink), on_ink: adaptive(l.on_ink(), d.on_ink()),
    ink2: adaptive(l.ink2, d.ink2), ink3: adaptive(l.ink3, d.ink3), ink4: adaptive(l.ink4, d.ink4),
    line: adaptive(l.line, d.line), line_strong: adaptive(l.line_strong, d.line_strong),
    accent: adaptive(l.accent, d.accent), accent_soft: adaptive(l.accent_soft, d.accent_soft),
    accent_soft_hover: adaptive(l.accent_soft_hover(), d.accent_soft_hover()),
    accent_border: adaptive(l.accent_border(), d.accent_border()), brand_surface: adaptive(l.brand_surface(), d.brand_surface()),
    on_brand: adaptive(l.on_brand(), d.on_brand()), selection_border: adaptive(l.selection_border(), d.selection_border()),
    selection_card_bg: adaptive(l.selection_card_bg(), d.selection_card_bg()), red: adaptive(l.red, d.red),
    red_text: adaptive(l.red_text(), d.red_text()), danger_surface: adaptive(l.danger_surface(), d.danger_surface()),
    red_soft: adaptive(l.red_soft, d.red_soft), danger_border: adaptive(l.danger_border(), d.danger_border()),
    green: adaptive(l.green, d.green), green_text: adaptive(l.green_text(), d.green_text()), green_dot: adaptive(l.green_dot(), d.green_dot()), green_soft: adaptive(l.green_soft, d.green_soft),
    amber: adaptive(l.amber, d.amber), amber_text: adaptive(l.amber_text(), d.amber_text()), amber_soft: adaptive(l.amber_soft, d.amber_soft),
    amber_border: adaptive(l.amber_border(), d.amber_border()), purple: adaptive(l.purple, d.purple),
    purple_soft: adaptive(l.purple_soft, d.purple_soft), backdrop: adaptive(l.backdrop(), d.backdrop()),
    lightbox_scrim: adaptive(l.lightbox_scrim(), d.lightbox_scrim()),
    avatar_hover_scrim: adaptive(l.avatar_hover_scrim(), d.avatar_hover_scrim()),
    specular: adaptive(l.specular, d.specular),
    lightbox_mobile_bg: adaptive(l.lightbox_mobile_bg(), d.lightbox_mobile_bg()),
    lightbox_windows_bar: adaptive(l.lightbox_windows_bar(), d.lightbox_windows_bar()),
    lightbox_chrome_bg: adaptive(l.lightbox_chrome_bg(), d.lightbox_chrome_bg()),
    lightbox_chrome_hover: adaptive(l.lightbox_chrome_hover(), d.lightbox_chrome_hover()),
    lightbox_dock_bg: adaptive(l.lightbox_dock_bg(), d.lightbox_dock_bg()),
    lightbox_dock_hover: adaptive(l.lightbox_dock_hover(), d.lightbox_dock_hover()),
    lightbox_circle_bg: adaptive(l.lightbox_circle_bg(), d.lightbox_circle_bg()),
    lightbox_circle_hover: adaptive(l.lightbox_circle_hover(), d.lightbox_circle_hover()),
    lightbox_counter_bg: adaptive(l.lightbox_counter_bg(), d.lightbox_counter_bg()),
    lightbox_keycap_bg: adaptive(l.lightbox_keycap_bg(), d.lightbox_keycap_bg()),
    lightbox_border: adaptive(l.lightbox_border(), d.lightbox_border()),
    lightbox_border_strong: adaptive(l.lightbox_border_strong(), d.lightbox_border_strong()),
    lightbox_ink: adaptive(l.lightbox_ink(), d.lightbox_ink()),
    lightbox_ink_soft: adaptive(l.lightbox_ink_soft(), d.lightbox_ink_soft()),
    lightbox_ink_muted: adaptive(l.lightbox_ink_muted(), d.lightbox_ink_muted()),
    lightbox_ink_disabled: adaptive(l.lightbox_ink_disabled(), d.lightbox_ink_disabled()),
    video_stage_bg: adaptive(l.video_stage_bg(), d.video_stage_bg()),
    video_deck_bg: adaptive(l.video_deck_bg(), d.video_deck_bg()),
    video_error_card_bg: adaptive(l.video_error_card_bg(), d.video_error_card_bg()),
    video_poster_bg: adaptive(l.video_poster_bg(), d.video_poster_bg()),
    video_poster_fallback_glow: adaptive(l.video_poster_fallback_glow(), d.video_poster_fallback_glow()),
    media_badge_bg: adaptive(l.media_badge_bg(), d.media_badge_bg()),
    media_scrim_top: adaptive(l.media_scrim_top(), d.media_scrim_top()),
    media_scrim_bottom: adaptive(l.media_scrim_bottom(), d.media_scrim_bottom()),
    media_play_circle_bg: adaptive(l.media_play_circle_bg(), d.media_play_circle_bg()),
    media_play_circle_hover_bg: adaptive(l.media_play_circle_hover_bg(), d.media_play_circle_hover_bg()),
    media_play_circle_border: adaptive(l.media_play_circle_border(), d.media_play_circle_border()),
    brand_surface_deep: adaptive(l.brand_surface_deep(), d.brand_surface_deep()),
    code_surface: adaptive(l.code_surface(), d.code_surface()), quote_accent_bar: adaptive(l.quote_accent_bar(), d.quote_accent_bar()),
    green_border: adaptive(l.green_border(), d.green_border()), purple_border: adaptive(l.purple_border(), d.purple_border()),
    diff_add_bg: adaptive(l.diff_add_bg(), d.diff_add_bg()), diff_add_text: adaptive(l.diff_add_text(), d.diff_add_text()),
    diff_del_bg: adaptive(l.diff_del_bg(), d.diff_del_bg()), diff_del_text: adaptive(l.diff_del_text(), d.diff_del_text()),
    diff_hunk_bg: adaptive(l.diff_hunk_bg(), d.diff_hunk_bg()), diff_hunk_text: adaptive(l.diff_hunk_text(), d.diff_hunk_text()),
    spoiler_bg: adaptive(l.spoiler_bg(), d.spoiler_bg()), spoiler_hover: adaptive(l.spoiler_hover(), d.spoiler_hover()),
    sheet_canvas: adaptive(l.sheet_canvas(), d.sheet_canvas()),
    sheet_card: adaptive(l.sheet_card(), d.sheet_card()),
    sheet_card_border: adaptive(l.sheet_card_border(), d.sheet_card_border()),
    sheet_divider: adaptive(l.sheet_divider(), d.sheet_divider()),
    sheet_icon_bg: adaptive(l.sheet_icon_bg(), d.sheet_icon_bg()),
    sheet_close_bg: adaptive(l.sheet_close_bg(), d.sheet_close_bg()),
    sheet_close_hover: adaptive(l.sheet_close_hover(), d.sheet_close_hover()),
    obsidian_sheet_bg: adaptive(l.obsidian_sheet_bg(), d.obsidian_sheet_bg()),
    obsidian_sheet_card: adaptive(l.obsidian_sheet_card(), d.obsidian_sheet_card()),
    obsidian_sheet_card_hover: adaptive(l.obsidian_sheet_card_hover(), d.obsidian_sheet_card_hover()),
    obsidian_sheet_border: adaptive(l.obsidian_sheet_border(), d.obsidian_sheet_border()),
    obsidian_sheet_line: adaptive(l.obsidian_sheet_line(), d.obsidian_sheet_line()),
    obsidian_sheet_icon_bg: adaptive(l.obsidian_sheet_icon_bg(), d.obsidian_sheet_icon_bg()),
    obsidian_sheet_grab: adaptive(l.obsidian_sheet_grab(), d.obsidian_sheet_grab()),
    obsidian_sheet_close_bg: adaptive(l.obsidian_sheet_close_bg(), d.obsidian_sheet_close_bg()),
    obsidian_sheet_close_hover: adaptive(l.obsidian_sheet_close_hover(), d.obsidian_sheet_close_hover()),
    obsidian_sheet_accent_bg: adaptive(l.obsidian_sheet_accent_bg(), d.obsidian_sheet_accent_bg()),
    obsidian_sheet_accent_fg: adaptive(l.obsidian_sheet_accent_fg(), d.obsidian_sheet_accent_fg()),
    obsidian_sheet_amber_bg: adaptive(l.obsidian_sheet_amber_bg(), d.obsidian_sheet_amber_bg()),
    obsidian_sheet_amber_fg: adaptive(l.obsidian_sheet_amber_fg(), d.obsidian_sheet_amber_fg()),
    obsidian_sheet_danger_bg: adaptive(l.obsidian_sheet_danger_bg(), d.obsidian_sheet_danger_bg()),
    obsidian_sheet_danger_fg: adaptive(l.obsidian_sheet_danger_fg(), d.obsidian_sheet_danger_fg()),
    support_preset_oarchat: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_OARCHAT,
        oarchat_theme::TideColors::SUPPORT_PRESET_OARCHAT_DARK,
    ),
    support_preset_minimal: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_MINIMAL,
        oarchat_theme::TideColors::SUPPORT_PRESET_MINIMAL_DARK,
    ),
    support_preset_warm: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_WARM,
        oarchat_theme::TideColors::SUPPORT_PRESET_WARM_DARK,
    ),
    support_preset_emerald: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_EMERALD,
        oarchat_theme::TideColors::SUPPORT_PRESET_EMERALD_DARK,
    ),
    support_preset_warm_stream: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_WARM_STREAM,
        oarchat_theme::TideColors::SUPPORT_PRESET_WARM_STREAM_DARK,
    ),
    support_preset_emerald_stream: adaptive(
        oarchat_theme::TideColors::SUPPORT_PRESET_EMERALD_STREAM,
        oarchat_theme::TideColors::SUPPORT_PRESET_EMERALD_STREAM_DARK,
    ),
);

impl TideAdaptivePalette {
    #[inline]
    pub fn support_preset_swatch(preset: &str) -> AdaptiveColor {
        match preset {
            "minimal-dark" => Self::support_preset_minimal(),
            "warm-editorial" => Self::support_preset_warm(),
            "brand-emerald" => Self::support_preset_emerald(),
            _ => Self::support_preset_oarchat(),
        }
    }

    #[inline]
    pub fn support_preset_header_bg(preset: &str) -> AdaptiveColor {
        match preset {
            "brand-emerald" => Self::support_preset_emerald(),
            _ => Self::surface(),
        }
    }

    #[inline]
    pub fn support_preset_header_text(preset: &str) -> AdaptiveColor {
        match preset {
            "brand-emerald" => Self::on_brand(),
            _ => Self::ink(),
        }
    }

    #[inline]
    pub fn support_preset_stream_bg(preset: &str) -> AdaptiveColor {
        match preset {
            "warm-editorial" => Self::support_preset_warm_stream(),
            "brand-emerald" => Self::support_preset_emerald_stream(),
            _ => Self::sheet_bg(),
        }
    }

    /// Resolves live preview colors & radii for Settings -> Live Support by layering any
    /// valid `--oarchat-*` overrides typed into `custom_css` on top of the selected preset.
    #[allow(clippy::type_complexity)]
    pub fn support_preview_resolved(
        preset: &str,
        custom_css: &str,
    ) -> (
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        AdaptiveColor,
        f32,
        f32,
    ) {
        let ov = oarchat_theme::parse_support_css_preview(custom_css);
        let solid = |c: Rgba8| adaptive(c, c);
        let primary = ov
            .primary
            .map(solid)
            .unwrap_or_else(|| Self::support_preset_swatch(preset));
        let on_primary = ov.on_primary.map(solid).unwrap_or_else(|| {
            if preset == "minimal-dark" && ov.primary.is_none() {
                Self::on_ink()
            } else {
                Self::on_brand()
            }
        });
        let header_bg = ov
            .header_bg
            .map(solid)
            .unwrap_or_else(|| Self::support_preset_header_bg(preset));
        let header_text = ov.header_text.map(solid).unwrap_or_else(|| {
            if let Some(bg) = ov.header_bg {
                let dark_ink = oarchat_theme::TideColors::INK;
                let light_ink = oarchat_theme::TideColors::WHITE;
                let chosen = if dark_ink.contrast_ratio(bg) >= light_ink.contrast_ratio(bg) {
                    dark_ink
                } else {
                    light_ink
                };
                solid(chosen)
            } else {
                Self::support_preset_header_text(preset)
            }
        });
        let stream_bg = ov
            .stream_bg
            .map(solid)
            .unwrap_or_else(|| Self::support_preset_stream_bg(preset));
        let surface_bg = ov.surface_bg.map(solid).unwrap_or_else(Self::surface);
        // If custom_css overrides `--oarchat-bg` to a light ceramic surface while the client is
        // in dark mode and `--oarchat-text` is absent, pick high-contrast ink automatically.
        let text_color = ov.text_color.map(solid).unwrap_or_else(|| {
            if let Some(bg) = ov.surface_bg {
                let dark_ink = oarchat_theme::TideColors::INK;
                let light_ink = oarchat_theme::TideColors::WHITE;
                let chosen = if dark_ink.contrast_ratio(bg) >= light_ink.contrast_ratio(bg) {
                    dark_ink
                } else {
                    light_ink
                };
                solid(chosen)
            } else {
                Self::ink()
            }
        });
        let muted_color = ov.muted_color.map(solid).unwrap_or_else(|| {
            if let Some(bg) = ov.surface_bg {
                let dark_m = oarchat_theme::TideColors::INK2;
                let light_m = oarchat_theme::TideColors::WHITE;
                let chosen = if dark_m.contrast_ratio(bg) >= light_m.contrast_ratio(bg) {
                    dark_m
                } else {
                    light_m
                };
                solid(chosen)
            } else {
                Self::ink3()
            }
        });
        let default_radius = match preset {
            "minimal-dark" => 8.0,
            "warm-editorial" | "brand-emerald" => 18.0,
            _ => 14.0,
        };
        let default_bubble = match preset {
            "minimal-dark" => 6.0,
            "warm-editorial" | "brand-emerald" => 14.0,
            _ => 12.0,
        };
        (
            primary,
            on_primary,
            header_bg,
            header_text,
            stream_bg,
            surface_bg,
            text_color,
            muted_color,
            ov.radius.unwrap_or(default_radius),
            ov.bubble_radius.unwrap_or(default_bubble),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_preview_auto_derives_contrasting_header_text_when_header_bg_is_overridden() {
        let (_, _, hdr_bg, hdr_fg, _, _, _, _, _, _) =
            TideAdaptivePalette::support_preview_resolved(
                "brand-emerald",
                ":root { --oarchat-header-bg: #FFFFFF; }",
            );
        assert!(
            hdr_fg.light.contrast_ratio(hdr_bg.light) >= 7.0,
            "light header_bg override without explicit header_text must derive dark contrasting ink"
        );
        assert!(
            hdr_fg.dark.contrast_ratio(hdr_bg.dark) >= 7.0,
            "dark theme preview with light header_bg override must also stay high contrast"
        );
    }
}
