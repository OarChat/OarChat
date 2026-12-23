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
/// Trusted avatar `data:image/*;base64,...` ceiling (4 MiB base64 ≈ 3 MiB raw PNG/JPEG/WebP),
/// covering cropped 512×512 PNG photo avatars and the backend 2 MiB default avatar upload limit.
pub const MAX_AVATAR_DATA_URI_LEN: usize = 4 * 1024 * 1024;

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
        if bytes[i + 2] == b'=' {
            // Padding terminates a Base64 stream; reject single '=' with non-'=' 4th byte.
            if bytes[i + 3] != b'=' {
                return None;
            }
            break;
        }
        let c = val(bytes[i + 2])?;
        out.push((b << 4) | (c >> 2));
        if bytes[i + 3] == b'=' {
            break;
        }
        let d = val(bytes[i + 3])?;
        out.push((c << 6) | d);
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
        "data:image/jpeg;base64" | "data:image/jpg;base64" => "image/jpeg",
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

fn is_invisible_initial_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x00AD
                | 0x061C
                | 0x180E
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2060..=0x206F
                | 0xFEFF
        )
}

fn is_regional_indicator(c: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(c as u32))
}

fn is_grapheme_extend(c: char) -> bool {
    let u = c as u32;
    // Combining Diacritical Marks, Variation Selectors, Keycap Enclosing,
    // Fitzpatrick Skin Tone Modifiers, Emoji Tag Specifiers, and general Mn/Me ranges.
    matches!(
        u,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

/// Extracts the first visible extended grapheme cluster from `s`, skipping leading
/// control and zero-width format characters while preserving combining marks,
/// regional indicator flag pairs, variation selectors, skin-tone modifiers, and ZWJ sequences.
fn first_visible_grapheme(s: &str) -> Option<&str> {
    let mut it = s.char_indices().peekable();
    let (start, first) = loop {
        let (idx, ch) = it.next()?;
        if !is_invisible_initial_char(ch) && !is_grapheme_extend(ch) {
            break (idx, ch);
        }
    };
    let mut end = start + first.len_utf8();
    if is_regional_indicator(first)
        && let Some(&(idx, next)) = it.peek()
        && is_regional_indicator(next)
    {
        it.next();
        end = idx + next.len_utf8();
    }
    while let Some(&(idx, next)) = it.peek() {
        if next == '\u{200D}' {
            // ZWJ joins the following visible scalar (e.g. 👨‍👩‍👧‍👦 or 👩‍💻).
            it.next();
            if let Some(&(after_idx, after_ch)) = it.peek()
                && !after_ch.is_whitespace()
                && !is_invisible_initial_char(after_ch)
            {
                it.next();
                end = after_idx + after_ch.len_utf8();
                continue;
            }
            break;
        }
        if is_grapheme_extend(next) {
            it.next();
            end = idx + next.len_utf8();
            continue;
        }
        break;
    }
    Some(&s[start..end])
}

fn split_graphemes_capped(s: &str, max_clusters: usize) -> String {
    let mut out = String::new();
    let mut rest = s;
    let mut count = 0usize;
    while count < max_clusters && !rest.is_empty() {
        let Some(cluster) = first_visible_grapheme(rest) else {
            break;
        };
        out.push_str(cluster);
        count += 1;
        let offset = cluster.as_ptr() as usize - rest.as_ptr() as usize + cluster.len();
        rest = &rest[offset..];
    }
    out
}

fn initials(name: &str) -> String {
    let mut out = String::new();
    let mut clusters = 0usize;
    for word in name.split_whitespace() {
        if clusters >= 2 {
            break;
        }
        let Some(g) = first_visible_grapheme(word) else {
            continue;
        };
        let upper = g.to_uppercase();
        let remaining = 2 - clusters;
        let piece = split_graphemes_capped(&upper, remaining);
        if piece.is_empty() {
            continue;
        }
        // Count how many clusters were actually appended (e.g. "ß" -> "SS" uses 2 clusters).
        let mut r = piece.as_str();
        while let Some(c) = first_visible_grapheme(r) {
            clusters += 1;
            let off = c.as_ptr() as usize - r.as_ptr() as usize + c.len();
            r = &r[off..];
        }
        out.push_str(&piece);
    }
    if out.is_empty() { "?".into() } else { out }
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
            || is_safe_raster_data_uri_with_limit(s, MAX_AVATAR_DATA_URI_LEN)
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
    pub fn tide_avatar(n: &str, u: Option<&str>, sz: f32, c: bool, on: Option<bool>) -> View => avatar_inner_styled(n, resolve_avatar_src(u, n), sz, c, on, false, P::surface(), None);
    pub fn tide_avatar_shared(n: &str, u: Option<&SharedString>, sz: f32, c: bool, on: Option<bool>) -> View => avatar_inner_styled(n, resolve_avatar_shared_src(u), sz, c, on, false, P::surface(), None);
    pub fn tide_avatar_shared_recoverable(n: &str, u: Option<&SharedString>, sz: f32, c: bool, on: Option<bool>, on_err: Option<std::rc::Rc<dyn Fn()>>) -> View => avatar_inner_styled(n, resolve_avatar_shared_src(u), sz, c, on, false, P::surface(), on_err);
    pub fn tide_avatar_status(n: &str, u: Option<&SharedString>, sz: f32, c: bool, on: Option<bool>, focus_active: bool, ring_color: AdaptiveColor) -> View => avatar_inner_styled(n, resolve_avatar_shared_src(u), sz, c, on, focus_active, ring_color, None);
}

#[allow(clippy::too_many_arguments)]
pub fn tide_avatar_status_recoverable(
    n: &str,
    u: Option<&SharedString>,
    sz: f32,
    c: bool,
    on: Option<bool>,
    focus_active: bool,
    ring_color: AdaptiveColor,
    on_err: Option<std::rc::Rc<dyn Fn()>>,
) -> View {
    avatar_inner_styled(
        n,
        resolve_avatar_shared_src(u),
        sz,
        c,
        on,
        focus_active,
        ring_color,
        on_err,
    )
}

pub fn preset_avatar_svg_view(preset: &PresetAvatar, sz: f32) -> View {
    let src = ImageSrc::svg_markup(preset.svg_markup());
    view()
        .w(px(sz))
        .h(px(sz))
        .overflow_hidden()
        .child(svg(src).w(px(sz)).h(px(sz)))
}

#[allow(clippy::too_many_arguments)]
fn avatar_inner_styled(
    n: &str,
    src: Option<SharedString>,
    sz: f32,
    circ: bool,
    on: Option<bool>,
    focus_active: bool,
    ring_color: AdaptiveColor,
    on_err: Option<std::rc::Rc<dyn Fn()>>,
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
    let init_sz = if sz < 22.0 {
        (sz * 0.36).clamp(6.0, 10.0)
    } else {
        (sz * 0.38).clamp(10.0, 22.0)
    };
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
            let load_failed = signal(false);
            let fallback_init = initials(n);
            b.overflow_hidden().child(dynamic(move || {
                if load_failed.get() {
                    view()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            fallback_init.clone(),
                            init_sz,
                            FontWeight::SEMIBOLD,
                            fg,
                        ))
                } else {
                    let err_cb = on_err.clone();
                    view().size_full().child(
                        image(src.clone())
                            .w(px(sz))
                            .h(px(sz))
                            .object_fit(ResizeMode::Cover)
                            .on_error(move |_: &str| {
                                load_failed.set(true);
                                if let Some(ref cb) = err_cb {
                                    cb();
                                }
                            }),
                    )
                }
            }))
        }
    } else {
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

pub fn mobile_avatar_stack_views(id: &str, avatars: Vec<View>, cb: impl Fn() + 'static) -> View {
    let mut st = ui_row(0.0);
    for (i, av) in avatars.into_iter().take(2).enumerate() {
        let it = view()
            .rounded(px(R::FULL))
            .border_2()
            .border_color(P::surface())
            .child(av);
        st = st.child(if i > 0 { it.ml(px(-8.0)) } else { it });
    }
    let v = ui_pressable(id, cb)
        .min_w(px(44.0))
        .h(px(44.0))
        .px(px(4.0))
        .rounded(px(R::MD));
    let v = v.hover(|s| s.bg(P::subtle())).active(|s| s.opacity(0.82));
    v.items_center().justify_center().child(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_accepts_large_photo_png_data_uri_above_256kb_and_rejects_svg_or_oversized() {
        // Real 512x512 photo PNG avatars are commonly 350–700 KiB raw (~470–930 KiB base64),
        // well above the 256 KiB untrusted link-preview cap.
        let mut fake_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        fake_png.resize(360 * 1024, 0x42);
        let large_uri = format!("data:image/png;base64,{}", encode_b64(&fake_png));
        assert!(large_uri.len() > MAX_SAFE_RASTER_DATA_URI_LEN);
        assert!(large_uri.len() < MAX_AVATAR_DATA_URI_LEN);

        // Untrusted link-preview helper keeps strict 256 KiB cap.
        assert!(!is_safe_raster_data_uri(&large_uri));
        // Avatar URL resolver accepts large valid raster PNG/JPEG/WebP data URIs up to 4 MiB.
        assert!(resolve_avatar_src(Some(&large_uri), "Alice").is_some());
        let shared = SharedString::from(large_uri);
        assert!(resolve_avatar_shared_src(Some(&shared)).is_some());

        // SVG data URIs and >4 MiB payloads remain strictly blocked.
        let svg_uri = "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=";
        assert!(resolve_avatar_src(Some(svg_uri), "Alice").is_none());
        let mut huge_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        huge_png.resize(3_200 * 1024, 0x11);
        let huge_uri = format!("data:image/png;base64,{}", encode_b64(&huge_png));
        assert!(huge_uri.len() > MAX_AVATAR_DATA_URI_LEN);
        assert!(resolve_avatar_src(Some(&huge_uri), "Alice").is_none());
    }

    #[test]
    fn avatar_initials_preserve_grapheme_clusters_and_base64_stops_at_padding() {
        assert_eq!(initials("Alice Bob"), "AB");
        assert_eq!(initials("许雄峰"), "许");
        // Skip leading zero-width/control characters cleanly
        assert_eq!(initials("\u{200B}\u{FEFF}Bob \u{0007}Chen"), "BC");
        assert_eq!(initials("\u{200B}\u{200C}\u{FEFF}"), "?");
        // Preserve regional indicator flag pairs, ZWJ emoji, and NFD combining marks
        assert_eq!(initials("🇺🇸 Team"), "🇺🇸T");
        assert_eq!(initials("👩‍💻 Dev"), "👩‍💻D");
        assert_eq!(initials("e\u{0301}lan vital"), "E\u{0301}V");
        // Cap uppercase expansion (ß -> SS) to at most 2 grapheme clusters
        assert_eq!(initials("ß ß"), "SS");
        assert_eq!(initials("ß Alice"), "SS");

        // decode_base64_prefix_12 stops immediately at '=' padding (never reads past it)
        // "AA==" is 1 byte [0x00]; trailing junk "AAAA" after "==" must be ignored.
        assert_eq!(decode_base64_prefix_12("AA==AAAA"), Some(vec![0x00]));
        // Malformed single '=' in third position without fourth '=' is rejected.
        assert_eq!(decode_base64_prefix_12("AA=A"), None);
    }
}
