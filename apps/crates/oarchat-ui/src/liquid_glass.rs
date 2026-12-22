use crate::color::{TideAdaptivePalette as P, adaptive, to_nsh_color};
use nsh_core::prelude::*;
use nsh_core::shader::Shader;
use oarchat_theme::LiquidGlassSpec;
use std::sync::OnceLock;

static SHADER: OnceLock<Option<Shader>> = OnceLock::new();

pub fn compiled_liquid_glass_shader() -> Option<Shader> {
    SHADER
        .get_or_init(|| Shader::compile(LiquidGlassSpec::WGSL_SHADER).ok())
        .clone()
}

pub fn oarchat_liquid_glass(id: &str, child: impl IntoElement) -> View {
    let (l, d) = (
        LiquidGlassSpec::palette(false),
        LiquidGlassSpec::palette(true),
    );
    let prog = (!cfg!(target_os = "linux") && shaders_available())
        .then(compiled_liquid_glass_shader)
        .flatten();
    let bc = if prog.is_some() {
        adaptive(l.outer_hairline, d.outer_hairline)
    } else {
        P::line_strong()
    };
    let base = view()
        .test_id(id)
        .rounded(px(LiquidGlassSpec::BORDER_RADIUS_PX));
    let base = base.border_1().border_color(bc).overflow_hidden();
    let Some(prog) = prog else {
        return base.bg(P::surface()).child(child);
    };
    let u = |a, b| move || to_nsh_color([a, b][dark() as usize]);
    let sh = shader()
        .source(prog)
        .uniform("blur_px", LiquidGlassSpec::BLUR_SIGMA);
    let sh = sh
        .uniform("top_tint", u(l.top_tint, d.top_tint))
        .uniform("bottom_tint", u(l.bottom_tint, d.bottom_tint));
    let sh = sh
        .uniform("rim_color", u(l.rim_top_left, d.rim_top_left))
        .absolute()
        .size_full();
    let inner = view().relative().w_full().child(sh).child(child);
    base.child(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_glass_wgsl_validates_with_naga_shader_compiler() {
        let compiled = Shader::compile(LiquidGlassSpec::WGSL_SHADER)
            .expect("LiquidGlassSpec::WGSL_SHADER must compile via NSH Shader::compile");
        assert!(
            !compiled.uniforms().is_empty(),
            "shader must reflect its Uniforms struct"
        );
    }
}
