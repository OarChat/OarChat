use crate::palette::{Rgba8, TidePalette};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpsToastTone {
    Success,
    Info,
    Warning,
    Error,
}

impl OpsToastTone {
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::Error => 3600,
            Self::Warning => 3200,
            Self::Success | Self::Info => 2200,
        }
    }
}

pub struct OpsToastSpec;

macro_rules! toast_colors {
    ($($k:ident : $v:expr),* $(,)?) => { $(pub const $k: Rgba8 = $v;)* };
}

impl OpsToastSpec {
    toast_colors!(
        LIGHT_BG: Rgba8::rgba(20, 20, 19, 242), LIGHT_BG_MOBILE: Rgba8::from_argb(0xFA141413),
        LIGHT_FG: Rgba8::rgb(255, 255, 255), LIGHT_BORDER: Rgba8::from_argb(0x24FFFFFF),
        LIGHT_CLOSE_FG: Rgba8::from_argb(0x99FFFFFF), DARK_BG: Rgba8::from_argb(0xFF1F2229),
        DARK_FG: Rgba8::from_argb(0xFFECEBE8), DARK_BORDER: Rgba8::from_argb(0x1EFFFFFF),
        DARK_CLOSE_FG: TidePalette::dark().ink3, CLOSE_HOVER_BG: Rgba8::from_argb(0x1FFFFFFF),
        ICON_SUCCESS_LIGHT: Rgba8::from_argb(0xFF22C55E), ICON_SUCCESS_DARK: TidePalette::dark().green,
        ICON_INFO: TidePalette::dark().accent, ICON_WARNING: Rgba8::from_argb(0xFFFBBF24),
        ICON_ERROR: Rgba8::from_argb(0xFFF87171),
    );
    pub const CAPSULE_RADIUS_PX: f32 = 999.0;
    pub const CARD_RADIUS_PX: f32 = 12.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_toast_conforms_to_option_a_spec() {
        assert_eq!(OpsToastTone::Error.duration_ms(), 3600);
        assert_eq!(OpsToastTone::Warning.duration_ms(), 3200);
        assert_eq!(OpsToastTone::Success.duration_ms(), 2200);
        assert_eq!(OpsToastTone::Info.duration_ms(), 2200);
        assert_eq!(OpsToastSpec::DARK_BG, Rgba8::from_argb(0xFF1F2229));
        assert_eq!(OpsToastSpec::DARK_FG, Rgba8::from_argb(0xFFECEBE8));
        assert_eq!(OpsToastSpec::LIGHT_BORDER, Rgba8::from_argb(0x24FFFFFF));
        assert_eq!(OpsToastSpec::DARK_BORDER, Rgba8::from_argb(0x1EFFFFFF));
        assert_eq!(
            OpsToastSpec::ICON_SUCCESS_LIGHT,
            Rgba8::from_argb(0xFF22C55E)
        );
        assert_eq!(OpsToastSpec::ICON_WARNING, Rgba8::from_argb(0xFFFBBF24));
        assert_eq!(OpsToastSpec::ICON_ERROR, Rgba8::from_argb(0xFFF87171));
        assert_eq!(OpsToastSpec::CAPSULE_RADIUS_PX, 999.0);
        assert_eq!(OpsToastSpec::CARD_RADIUS_PX, 12.0);
    }
}
