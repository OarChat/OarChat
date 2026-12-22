use oarchat_theme::TideTypography as T;

pub const K_MOBILE_SHELL_BREAKPOINT: f32 = 900.0;
pub const K_COMPACT_OVERLAY_BREAKPOINT: f32 = 600.0;
pub const K_DESKTOP_TOP_BAR_HEIGHT: f32 = 48.0;
pub const K_MOBILE_TOP_BAR_HEIGHT: f32 = 52.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowControlsSide {
    #[default]
    None,
    Leading,
    Trailing,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowChromeInsets {
    pub titlebar_height: f32,
    pub top_leading_inset: f32,
    pub top_trailing_inset: f32,
    pub controls_side: WindowControlsSide,
    pub top_band_intercepts_clicks: bool,
    pub safe_top: f32,
    pub safe_bottom: f32,
    pub safe_left: f32,
    pub safe_right: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportProfile {
    pub width: f32,
    pub is_touch: bool,
    pub text_scale: f32,
    pub reduce_motion: bool,
    pub chrome: WindowChromeInsets,
}

macro_rules! vp_impls {
    (const_wc { $(fn $cn:ident($($ca:tt)*) -> $cr:ty => $cb:expr;)+ } wc { $(fn $wn:ident($($wa:tt)*) -> $wr:ty => $wb:expr;)+ } vp { $(fn $vn:ident(&$vs:ident) -> $vr:ty => $vb:expr;)+ }) => {
        impl WindowChromeInsets {
            $(pub const fn $cn($($ca)*) -> $cr { $cb })+
            $(pub fn $wn($($wa)*) -> $wr { $wb })+
        }
        impl Default for ViewportProfile {
            fn default() -> Self { Self { width: 1280.0, is_touch: false, text_scale: 1.0, reduce_motion: false, chrome: WindowChromeInsets::linux_ssd() } }
        }
        impl ViewportProfile { $(pub fn $vn(&$vs) -> $vr { $vb })+ }
    };
}

vp_impls!(
    const_wc {
        fn linux_ssd() -> Self => Self { titlebar_height: 0.0, top_leading_inset: 0.0, top_trailing_inset: 0.0, controls_side: WindowControlsSide::None, top_band_intercepts_clicks: false, safe_top: 0.0, safe_bottom: 0.0, safe_left: 0.0, safe_right: 0.0 };
        fn macos_windowed(r: f32) -> Self => Self { titlebar_height: 28.0, top_leading_inset: r + 16.0, controls_side: WindowControlsSide::Leading, ..Self::linux_ssd() };
        fn windows_app_controls() -> Self => Self { titlebar_height: 32.0, top_trailing_inset: 150.0, controls_side: WindowControlsSide::Trailing, top_band_intercepts_clicks: true, ..Self::linux_ssd() };
    }
    wc {
        fn full_bleed_top_inset(&self) -> f32 => self.titlebar_height.max(self.safe_top);
        fn dialog_top_inset(&self, base: f32) -> f32 => { let t = self.full_bleed_top_inset(); if t > 0.0 { base.max(t + 8.0) } else { base } };
    }
    vp {
        fn is_compact_shell(&self) -> bool => self.is_touch || self.width < K_MOBILE_SHELL_BREAKPOINT;
        fn is_compact_overlay(&self) -> bool => self.is_touch || self.width < K_COMPACT_OVERLAY_BREAKPOINT;
        fn control_height(&self) -> f32 => [32.0, 44.0][self.is_touch as usize];
        fn chat_body_size(&self) -> f32 => T::scaled([T::CHAT_BODY_DESKTOP, T::CHAT_BODY_MOBILE][self.is_touch as usize], self.text_scale);
        fn chat_line_height_px(&self) -> f32 => T::scaled_line_height([T::CHAT_LINE_HEIGHT_DESKTOP_PX, T::CHAT_LINE_HEIGHT_MOBILE_PX][self.is_touch as usize], self.text_scale);
        fn ui_body_size(&self) -> f32 => T::scaled([T::BODY_DESKTOP, T::BODY_MOBILE][self.is_touch as usize], self.text_scale);
    }
);
