use crate::elevation::BoxShadowSpec;
use crate::palette::Rgba8;

macro_rules! def_lg {
    ($($f:ident : $l:literal / $d:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct LiquidGlassPalette { $(pub $f: Rgba8,)+ }
        const LG_PALS: [LiquidGlassPalette; 2] = [
            LiquidGlassPalette { $($f: Rgba8::from_argb($l),)+ },
            LiquidGlassPalette { $($f: Rgba8::from_argb($d),)+ },
        ];
    };
}
def_lg!(
    top_tint: 0xD4FFFFFF / 0xBD252A36, bottom_tint: 0xBCFAF9F6 / 0xA6161922,
    rim_top_left: 0xFFFFFFFF / 0x3DFFFFFF, rim_mid: 0xA8FFFFFF / 0x16FFFFFF,
    rim_bottom_right: 0xEBFFFFFF / 0x26FFFFFF, outer_hairline: 0x0E141413 / 0x14FFFFFF,
);

pub struct LiquidGlassSpec;
impl LiquidGlassSpec {
    pub const BORDER_RADIUS_PX: f32 = 28.0;
    pub const BLUR_SIGMA: f32 = 22.0;
    pub const DARK_OUTER_SHADOW: BoxShadowSpec = BoxShadowSpec::y(0x66000000, 24.0, -4.0, 8.0);
    pub const LIGHT_OUTER_SHADOW: BoxShadowSpec = BoxShadowSpec::y(0x1A141413, 20.0, -4.0, 6.0);
    pub const fn palette(dark: bool) -> LiquidGlassPalette {
        LG_PALS[dark as usize]
    }
    pub const WGSL_SHADER: &'static str = r#"
struct Uniforms { top_tint: vec4f, bottom_tint: vec4f, rim_color: vec4f, blur_px: f32 }
fn shade(uv: vec2f) -> vec4f {
    let size = max(nsh.size, vec2f(1.0, 1.0));
    let t = vec2f(uniforms.blur_px / size.x, uniforms.blur_px / size.y);
    let d = t * 0.7;
    var acc = sample_backdrop(uv) * 0.24
        + (sample_backdrop(clamp(uv + vec2f(t.x, 0.0), vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv - vec2f(t.x, 0.0), vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv + vec2f(0.0, t.y), vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv - vec2f(0.0, t.y), vec2f(0.0), vec2f(1.0)))) * 0.12
        + (sample_backdrop(clamp(uv + d, vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv + vec2f(-d.x, d.y), vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv + vec2f(d.x, -d.y), vec2f(0.0), vec2f(1.0)))
         + sample_backdrop(clamp(uv - d, vec2f(0.0), vec2f(1.0)))) * 0.07;
    let tint = mix(uniforms.top_tint, uniforms.bottom_tint, clamp(uv.y, 0.0, 1.0));
    let edge = min(min(uv.x * size.x, (1.0 - uv.x) * size.x), min(uv.y * size.y, (1.0 - uv.y) * size.y));
    return vec4f(mix(mix(acc.rgb, tint.rgb, tint.a), uniforms.rim_color.rgb, smoothstep(1.5, 0.0, edge) * uniforms.rim_color.a), 1.0);
}
"#;
}
