pub struct TideFontFamilies;

impl TideFontFamilies {
    pub const SANS: &'static str = "Inter";
    pub const MONO: &'static str = "IBM Plex Mono";
    pub const LINUX_CJK_FALLBACK: &'static str = "NotoSansSC-LinuxFallback";
}

pub struct TideTypography;

macro_rules! typo_consts {
    ($($k:ident : $v:expr),* $(,)?) => { $(pub const $k: f32 = $v;)* };
}

impl TideTypography {
    typo_consts!(
        DISPLAY: 22.0, TITLE_LG: 18.0, TITLE: 16.0, BODY_MOBILE: 15.0, BODY_DESKTOP: 14.0,
        SUBHEAD: 13.0, CAPTION: 12.0, MICRO: 11.0, CHAT_BODY_MOBILE: 16.0, CHAT_BODY_DESKTOP: 15.0,
        CHAT_LINE_HEIGHT_MOBILE_PX: 24.0, CHAT_LINE_HEIGHT_DESKTOP_PX: 23.0,
        CHAT_SENDER_MOBILE: 15.0, CHAT_SENDER_DESKTOP: 14.0, THREAD_SENDER_MOBILE: 14.0,
        THREAD_SENDER_DESKTOP: 14.0, CHAT_TIMESTAMP: Self::CAPTION, CHAT_EDITED_LABEL: Self::MICRO,
        // Canonical explicit pixel line heights (descender-safe, 1:1 with docs/brand/TYPOGRAPHY_STANDARD.md)
        DISPLAY_LINE_HEIGHT_PX: 28.0, TITLE_LG_LINE_HEIGHT_PX: 24.0, TITLE_LINE_HEIGHT_PX: 22.0,
        BODY_MOBILE_LINE_HEIGHT_PX: 22.0, BODY_DESKTOP_LINE_HEIGHT_PX: 20.0,
        SUBHEAD_LINE_HEIGHT_PX: 18.0, CAPTION_LINE_HEIGHT_PX: 17.0, MICRO_LINE_HEIGHT_PX: 15.0,
        NOTEBOOK_LINE_HEIGHT_DESKTOP_PX: 24.0, NOTEBOOK_LINE_HEIGHT_MOBILE_PX: 26.0,
        // Optical tracking ladder (points for NSH `.letter_spacing(px(...))`)
        TRACKING_DISPLAY_PX: -0.4, TRACKING_TITLE_LG_PX: -0.3, TRACKING_TITLE_PX: -0.2,
        TRACKING_EYEBROW_PX: 0.7,
        // Optical inline-code ratio (~88% of surrounding body text) & prose reading measure caps
        INLINE_CODE_RATIO: 0.88,
        PROSE_MAX_WIDTH_PX: 660.0,
        CHAT_PROSE_MAX_WIDTH_PX: 680.0,
    );

    pub fn scaled(base: f32, text_scale: f32) -> f32 {
        ((base * text_scale.clamp(0.85, 1.50)) * 2.0).round() / 2.0
    }

    pub fn scaled_line_height(base_px: f32, text_scale: f32) -> f32 {
        (base_px * text_scale.clamp(0.85, 1.50)).round()
    }

    /// Optical inline monospace size (`~88%` of surrounding proportional body text,
    /// snapped to half-points and floored at `11.5pt`).
    pub fn inline_code_size(body_size: f32) -> f32 {
        ((body_size * Self::INLINE_CODE_RATIO).max(11.5) * 2.0).round() / 2.0
    }

    /// Explicit, descender-safe pixel line height for any UI font size so truncated
    /// or `overflow_hidden` text nodes never clip `g/y/p/q/j` descenders.
    pub fn default_line_height(font_size: f32) -> f32 {
        if font_size <= 10.25 {
            (font_size * 1.35).round().max(font_size + 3.0)
        } else if font_size <= 11.25 {
            Self::MICRO_LINE_HEIGHT_PX
        } else if font_size <= 12.25 {
            Self::CAPTION_LINE_HEIGHT_PX
        } else if font_size <= 13.25 {
            Self::SUBHEAD_LINE_HEIGHT_PX
        } else if font_size <= 14.25 {
            Self::BODY_DESKTOP_LINE_HEIGHT_PX
        } else if font_size <= 16.25 {
            Self::TITLE_LINE_HEIGHT_PX
        } else if font_size <= 18.25 {
            Self::TITLE_LG_LINE_HEIGHT_PX
        } else if font_size <= 21.5 {
            (font_size * 1.33).round()
        } else if font_size <= 22.5 {
            Self::DISPLAY_LINE_HEIGHT_PX
        } else {
            (font_size * 1.25).round()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_quiet_precision_v5_typography_scale_and_130_percent_scaling() {
        assert_eq!(TideFontFamilies::SANS, "Inter");
        assert_eq!(TideFontFamilies::MONO, "IBM Plex Mono");
        assert_eq!(TideTypography::CHAT_BODY_MOBILE, 16.0);
        assert_eq!(TideTypography::CHAT_BODY_DESKTOP, 15.0);
        assert_eq!(TideTypography::CHAT_LINE_HEIGHT_MOBILE_PX, 24.0);
        assert_eq!(TideTypography::CHAT_LINE_HEIGHT_DESKTOP_PX, 23.0);
        assert_eq!(TideTypography::scaled(15.0, 1.3), 19.5);
        assert_eq!(TideTypography::scaled_line_height(24.0, 1.3), 31.0);
    }

    #[test]
    fn locks_typography_standard_line_heights_tracking_and_inline_code_calibration() {
        assert_eq!(
            TideTypography::default_line_height(TideTypography::MICRO),
            15.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::CAPTION),
            17.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::SUBHEAD),
            18.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::BODY_DESKTOP),
            20.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::BODY_MOBILE),
            22.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::TITLE),
            22.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::TITLE_LG),
            24.0
        );
        assert_eq!(
            TideTypography::default_line_height(TideTypography::DISPLAY),
            28.0
        );
        assert_eq!(TideTypography::default_line_height(19.5), 26.0);
        assert_eq!(TideTypography::inline_code_size(16.0), 14.0);
        assert_eq!(TideTypography::inline_code_size(15.0), 13.0);
        assert_eq!(TideTypography::inline_code_size(14.0), 12.5);
        assert_eq!(TideTypography::inline_code_size(12.0), 11.5);
        assert_eq!(TideTypography::TRACKING_DISPLAY_PX, -0.4);
        assert_eq!(TideTypography::TRACKING_EYEBROW_PX, 0.7);
        assert_eq!(TideTypography::PROSE_MAX_WIDTH_PX, 660.0);
        assert_eq!(TideTypography::CHAT_PROSE_MAX_WIDTH_PX, 680.0);
    }
}
