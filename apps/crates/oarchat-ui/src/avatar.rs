use crate::color::TideAdaptivePalette as P;
use crate::controls::{ui_pressable, ui_row, ui_txt};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use oarchat_theme::{PresetAvatar, TideRadius as R, TideTypography as T, preset_avatar_by_id};
use std::sync::OnceLock;

macro_rules! av_fns {
    ($($vis:vis fn $n:ident($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($vis fn $n($($a)*) -> $r { $b })* };
}

fn encode_b64(input: &[u8]) -> String {
    const B: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for c in input.chunks(3) {
        let (b0, b1, b2) = (c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0));
        let c2 = if c.len() > 1 {
            B[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        };
        let c3 = if c.len() > 2 {
            B[(b2 & 63) as usize] as char
        } else {
            '='
        };
        for ch in [
            B[(b0 >> 2) as usize] as char,
            B[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char,
            c2,
            c3,
        ] {
            out.push(ch);
        }
    }
    out
}

pub const MAX_SAFE_RASTER_DATA_URI_LEN: usize = 256 * 1024;

pub fn detect_safe_raster_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

fn decode_base64_prefix_12(b64: &str) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes = b64.as_bytes();
    let take = bytes.len().min(16);
    let mut out = Vec::with_capacity(12);
    let mut i = 0usize;
    while i + 3 < take {
        let (a, b) = (val(bytes[i])?, val(bytes[i + 1])?);
        out.push((a << 2) | (b >> 4));
        if bytes[i + 2] != b'=' {
            let c = val(bytes[i + 2])?;
            out.push((b << 4) | (c >> 2));
            if bytes[i + 3] != b'=' {
                let d = val(bytes[i + 3])?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

pub fn is_safe_raster_data_uri_with_limit(raw: &str, max_len: usize) -> bool {
    if raw.len() > max_len || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some((prefix, payload)) = raw.split_once(',') else {
        return false;
    };
    let expected_mime = match prefix.to_ascii_lowercase().as_str() {
        "data:image/png;base64" => "image/png",
        "data:image/jpeg;base64" => "image/jpeg",
        "data:image/webp;base64" => "image/webp",
        "data:image/gif;base64" => "image/gif",
        _ => return false,
    };
    let Some(head_bytes) = decode_base64_prefix_12(payload) else {
        return false;
    };
    detect_safe_raster_image_mime(&head_bytes) == Some(expected_mime)
}

pub fn is_safe_raster_data_uri(raw: &str) -> bool {
    is_safe_raster_data_uri_with_limit(raw, MAX_SAFE_RASTER_DATA_URI_LEN)
}

av_fns! {
    pub fn bundled_avatar_uri(key: &str) -> Option<&'static str> => {
        static C: [OnceLock<String>; 4] = [const { OnceLock::new() }; 4];
        let u = |i: usize, b: &'static [u8]| C[i].get_or_init(|| format!("data:image/jpeg;base64,{}", encode_b64(b))).as_str();
        match key {
            "bundled:lin" => Some(u(0, include_bytes!("../assets/ui/avatar-lin.jpg"))),
            "bundled:su" => Some(u(1, include_bytes!("../assets/ui/avatar-su.jpg"))),
            "bundled:chen" => Some(u(2, include_bytes!("../assets/ui/avatar-chen.jpg"))),
            "bundled:zhao" => Some(u(3, include_bytes!("../assets/ui/avatar-zhao.jpg"))),
            _ => None,
        }
    };
    fn is_url(s: &str) -> bool => {
        if s.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return false;
        }
        let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
        lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("blob:")
            || is_safe_raster_data_uri(s)
    };
    pub fn resolve_avatar_src(avatar_url: Option<&str>, _name: &str) -> Option<SharedString> => {
        let r = avatar_url?.trim();
        if r.starts_with("preset:") && preset_avatar_by_id(r).is_some() {
            return Some(r.to_string().into());
        }
        bundled_avatar_uri(r).map(SharedString::from).or_else(|| is_url(r).then(|| r.to_string().into()))
    };
    pub fn resolve_avatar_shared_src(avatar_url: Option<&SharedString>) -> Option<SharedString> => {
        let sh = avatar_url?;
        let r = sh.trim();
        if r.starts_with("preset:") && preset_avatar_by_id(r).is_some() {
            return Some(if r.len() == sh.len() { sh.clone() } else { r.to_string().into() });
        }
        if let Some(u) = bundled_avatar_uri(r) { return Some(SharedString::from(u)); }
        is_url(r).then(|| if r.len() == sh.len() { sh.clone() } else { r.to_string().into() })
    };
    fn initials(name: &str) -> String => {
        let s: String = name.split_whitespace().take(2).filter_map(|p| p.chars().next()).flat_map(char::to_uppercase).collect();
        if s.is_empty() { "?".into() } else { s }
    };
    pub fn tide_avatar(n: &str, u: Option<&str>, sz: f32, c: bool, on: Option<bool>) -> View => avatar_inner_styled(n, resolve_avatar_src(u, n), sz, c, on, false, P::surface());
    pub fn tide_avatar_shared(n: &str, u: Option<&SharedString>, sz: f32, c: bool, on: Option<bool>) -> View => avatar_inner_styled(n, resolve_avatar_shared_src(u), sz, c, on, false, P::surface());
    pub fn tide_avatar_status(n: &str, u: Option<&SharedString>, sz: f32, c: bool, on: Option<bool>, focus_active: bool, ring_color: AdaptiveColor) -> View => avatar_inner_styled(n, resolve_avatar_shared_src(u), sz, c, on, focus_active, ring_color);
}

pub fn preset_avatar_svg_view(preset: &PresetAvatar, sz: f32) -> View {
    let src = ImageSrc::svg_markup(preset.svg_markup());
    view()
        .w(px(sz))
        .h(px(sz))
        .overflow_hidden()
        .child(svg(src).w(px(sz)).h(px(sz)))
}

fn avatar_inner_styled(
    n: &str,
    src: Option<SharedString>,
    sz: f32,
    circ: bool,
    on: Option<bool>,
    focus_active: bool,
    ring_color: AdaptiveColor,
) -> View {
    let rad = if circ {
        R::FULL
    } else {
        (sz * 0.28).clamp(4.0, 18.0)
    };
    let h = n
        .bytes()
        .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let (bg, fg) = [
        (P::accent_soft(), P::accent()),
        (P::green_soft(), P::green()),
        (P::amber_soft(), P::amber_text()),
        (P::purple_soft(), P::purple()),
    ][(h % 4) as usize];
    let b = view().w(px(sz)).h(px(sz)).rounded(px(rad));
    let b = b.bg(bg).border_1().border_color(P::line());
    let core = if let Some(src) = src {
        if let Some(preset) = src
            .as_ref()
            .strip_prefix("preset:")
            .and_then(preset_avatar_by_id)
        {
            b.overflow_hidden()
                .child(preset_avatar_svg_view(preset, sz))
        } else {
            b.overflow_hidden()
                .child(image(src).w(px(sz)).h(px(sz)).object_fit(ResizeMode::Cover))
        }
    } else {
        let init_sz = if sz < 22.0 {
            (sz * 0.36).clamp(6.0, 10.0)
        } else {
            (sz * 0.38).clamp(10.0, 22.0)
        };
        let lbl = ui_txt(initials(n), init_sz, FontWeight::SEMIBOLD, fg);
        b.items_center().justify_center().child(lbl)
    };
    let mut w = view().relative().w(px(sz)).h(px(sz)).child(core);
    if let Some(on) = on {
        let (d, off, bw) = if sz >= 26.0 {
            ((sz * 0.30).clamp(7.0, 11.0), -2.0, 2.0)
        } else {
            ((sz * 0.30).clamp(7.0, 11.0), -2.0, 1.5)
        };
        let dot_color = if on {
            if focus_active {
                P::amber()
            } else {
                P::green_dot()
            }
        } else {
            P::ink4()
        };
        let dot = view().absolute().right(px(off)).bottom(px(off));
        let dot = dot.w(px(d)).h(px(d)).rounded(px(R::FULL)).bg(dot_color);
        w = w.child(dot.border(px(bw)).border_color(ring_color));
    }
    w
}

fn stack_avatars(m: &[(String, Option<SharedString>)], n: usize, sz: f32, ml: f32) -> View {
    let mut st = ui_row(0.0);
    for (i, (name, url)) in m.iter().take(n).enumerate() {
        let it = view()
            .rounded(px(R::FULL))
            .border_2()
            .border_color(P::surface());
        let it = it.child(tide_avatar_shared(name, url.as_ref(), sz, true, None));
        st = st.child(if i > 0 { it.ml(px(ml)) } else { it });
    }
    st
}

pub fn avatar_stack_pill(
    id: &str,
    m: &[(String, Option<SharedString>)],
    cnt: usize,
    cb: impl Fn() + 'static,
) -> View {
    let v = ui_pressable(id, cb)
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(R::FULL));
    let v = v
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .gap(px(6.0));
    let v = v.hover(|s| s.bg(P::well()).border_color(P::line_strong()));
    let c = ui_txt(cnt.to_string(), T::CAPTION, FontWeight::SEMIBOLD, P::ink()).tabular_nums();
    v.child(stack_avatars(m, 3, 20.0, -7.0)).child(c)
}

pub fn mobile_avatar_stack(
    id: &str,
    m: &[(String, Option<SharedString>)],
    cb: impl Fn() + 'static,
) -> View {
    let v = ui_pressable(id, cb)
        .min_w(px(44.0))
        .h(px(44.0))
        .px(px(4.0))
        .rounded(px(R::MD));
    let v = v.hover(|s| s.bg(P::subtle())).active(|s| s.opacity(0.82));
    v.items_center()
        .justify_center()
        .child(stack_avatars(m, 2, 24.0, -8.0))
}
