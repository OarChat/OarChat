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
        CHAT_SENDER_MOBILE: 15.0, CHAT_SENDER_DESKTOP: 14.5, THREAD_SENDER_MOBILE: 14.5,
        THREAD_SENDER_DESKTOP: 14.0, CHAT_TIMESTAMP: Self::CAPTION, CHAT_EDITED_LABEL: 11.5,
    );

    pub fn scaled(base: f32, text_scale: f32) -> f32 {
        ((base * text_scale.clamp(0.85, 1.50)) * 2.0).round() / 2.0
    }

    pub fn scaled_line_height(base_px: f32, text_scale: f32) -> f32 {
        (base_px * text_scale.clamp(0.85, 1.50)).round()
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
}
