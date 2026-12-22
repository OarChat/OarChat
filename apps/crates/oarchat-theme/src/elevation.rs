use crate::palette::Rgba8;
use crate::radius::TideRadius;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadowSpec {
    pub color: Rgba8,
    pub blur_radius: f32,
    pub spread_radius: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl BoxShadowSpec {
    pub(crate) const fn y(argb: u32, blur_radius: f32, spread_radius: f32, offset_y: f32) -> Self {
        Self {
            color: Rgba8::from_argb(argb),
            blur_radius,
            spread_radius,
            offset_x: 0.0,
            offset_y,
        }
    }
}

pub struct TideElevation;
macro_rules! def_elev {
    ($($fn_n:ident: [$($l:expr),+] / [$($d:expr),+]);+ $(;)?) => {
        impl TideElevation {
            pub const ISLAND_RADIUS: f32 = TideRadius::LG;
            pub const COMPOSER_RADIUS: f32 = TideRadius::LG;
            pub const fn floating_bar_border_color(dark: bool) -> Rgba8 { Rgba8::from_argb([0x10141413, 0x18FFFFFF][dark as usize]) }
            $(pub const fn $fn_n(dark: bool) -> &'static [BoxShadowSpec] { [const { &[$($l),+] as &[BoxShadowSpec] }, const { &[$($d),+] as &[BoxShadowSpec] }][dark as usize] })+
        }
    };
}
def_elev!(
    card_shadows: [BoxShadowSpec::y(0x0A141413, 8.0, -2.0, 2.0)] / [BoxShadowSpec::y(0x3D000000, 10.0, -2.0, 2.0)];
    island_shadows: [BoxShadowSpec::y(0x0C0F0F0E, 12.0, -2.0, 3.0)] / [BoxShadowSpec::y(0x5C000000, 20.0, -4.0, 4.0)];
    floating_bar_shadows: [BoxShadowSpec::y(0x0E141413, 2.0, -0.5, 1.0), BoxShadowSpec::y(0x17141413, 14.0, -4.0, 5.0)] / [BoxShadowSpec::y(0x55000000, 6.0, -1.0, 2.0), BoxShadowSpec::y(0x8A000000, 22.0, -6.0, 8.0)];
);
