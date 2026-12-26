pub mod elevation;
pub mod liquid_glass;
pub mod motion;
pub mod ops_toast;
pub mod palette;
pub mod preset_avatars;
pub mod radius;
pub mod typography;

pub use elevation::{BoxShadowSpec, TideElevation};
pub use liquid_glass::{LiquidGlassPalette, LiquidGlassSpec};
pub use motion::TideMotion;
pub use ops_toast::{OpsToastSpec, OpsToastTone};
pub use palette::{
    GOOGLE_G_MARK_SVG, Rgba8, SupportCssPreviewOverrides, TideColors, TidePalette,
    desktop_tray_icon_svg, parse_css_hex_color, parse_support_css_preview,
};
pub use preset_avatars::{PRESET_AVATARS, PresetAvatar, preset_avatar_by_id};
pub use radius::TideRadius;
pub use typography::{TideFontFamilies, TideTypography};
