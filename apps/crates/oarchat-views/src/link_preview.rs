use crate::state::{ActiveOverlay, ClientStore, LinkPreviewItem};
use nsh_core::prelude::*;
use oarchat_theme::TideRadius as R;
use oarchat_ui::{
    TideAdaptivePalette as P, TideIcon as I, oarchat_tooltip, skeleton_pulse, tide_icon, ui_col,
    ui_divider, ui_pressable, ui_row, ui_txt,
};
use std::{borrow::Cow, sync::Arc};
use uuid::Uuid;

pub const MAX_MESSAGE_LINK_PREVIEWS: usize = 3;

const TRAILING_PUNCT: &[char] = &[
    '.', ',', ';', ':', '!', '?', '\'', '"', ')', ']', '}', '\u{FF0C}', '\u{3002}', '\u{FF1B}',
    '\u{FF1A}', '\u{FF01}', '\u{FF1F}', '\u{3001}', '\u{3011}', '\u{300B}', '\u{300D}', '\u{300F}',
];
const TRACKING_KEYS: &[&str] = &[
    "s",
    "t",
    "a",
    "si",
    "spm",
    "spm_id_from",
    "vd_source",
    "from_spmid",
    "share_source",
    "share_medium",
    "share_session_id",
    "share_plat",
    "share_from",
    "fbclid",
    "gclid",
    "yclid",
    "igshid",
    "mc_cid",
    "mc_eid",
    "feature",
    "ref",
    "ref_src",
    "ref_url",
    "source",
    "ved",
];
const HOST_PROVIDERS: &[(&str, bool, &str)] = &[
    ("x.com", true, "x"),
    ("twitter.com", true, "x"),
    ("fxtwitter.com", false, "x"),
    ("vxtwitter.com", false, "x"),
    ("fixupx.com", false, "x"),
    ("fixvx.com", false, "x"),
    ("mp.weixin.qq.com", false, "wechat"),
    ("weixin.qq.com", true, "wechat"),
    ("github.com", true, "github"),
    ("gitlab.com", true, "gitlab"),
    ("figma.com", true, "figma"),
    ("linear.app", true, "linear"),
    ("notion.so", false, "notion"),
    ("notion.site", true, "notion"),
    ("notion.com", true, "notion"),
    ("youtube.com", true, "youtube"),
    ("youtu.be", false, "youtube"),
    ("bilibili.com", true, "bilibili"),
    ("b23.tv", false, "bilibili"),
    ("feishu.cn", true, "feishu"),
    (".larksuite.com", true, "feishu"),
    ("larkoffice.com", true, "feishu"),
    ("docs.google.com", false, "google_docs"),
    ("drive.google.com", false, "google_docs"),
    ("zhihu.com", true, "zhihu"),
    ("juejin.cn", true, "juejin"),
    ("xiaohongshu.com", true, "xiaohongshu"),
    ("xhslink.com", false, "xiaohongshu"),
    ("weibo.com", true, "weibo"),
    ("weibo.cn", true, "weibo"),
    ("yuque.com", true, "yuque"),
    ("douyin.com", true, "douyin"),
    ("iesdouyin.com", true, "douyin"),
    ("tiktok.com", true, "tiktok"),
    ("csdn.net", true, "csdn"),
    ("cnblogs.com", true, "cnblogs"),
    ("sspai.com", true, "sspai"),
    ("v2ex.com", true, "v2ex"),
    ("huggingface.co", true, "huggingface"),
    ("arxiv.org", true, "arxiv"),
    ("vercel.com", true, "vercel"),
    ("apple.com", true, "apple"),
    ("taobao.com", true, "taobao"),
    ("tmall.com", true, "taobao"),
    ("jd.com", true, "jd"),
    ("vimeo.com", true, "vimeo"),
    ("open.spotify.com", false, "spotify"),
    ("spotify.com", false, "spotify"),
    ("soundcloud.com", true, "soundcloud"),
    ("reddit.com", true, "reddit"),
    ("stackoverflow.com", false, "stackoverflow"),
    ("serverfault.com", false, "stackoverflow"),
    ("superuser.com", false, "stackoverflow"),
    ("askubuntu.com", false, "stackoverflow"),
    (".stackexchange.com", true, "stackoverflow"),
    ("npmjs.com", true, "npm"),
    ("crates.io", false, "crates"),
    ("douban.com", true, "douban"),
    ("wikipedia.org", true, "wikipedia"),
    ("bsky.app", true, "bluesky"),
    ("news.ycombinator.com", false, "hackernews"),
    ("threads.net", true, "threads"),
    ("threads.com", true, "threads"),
    ("instagram.com", true, "instagram"),
    ("pypi.org", true, "pypi"),
    ("store.steampowered.com", false, "steam"),
    ("steamcommunity.com", false, "steam"),
    ("linkedin.com", true, "linkedin"),
    ("substack.com", true, "substack"),
    ("medium.com", true, "medium"),
    ("twitch.tv", true, "twitch"),
    ("discord.com", true, "discord"),
    ("discord.gg", false, "discord"),
    ("music.163.com", false, "netease_music"),
    ("y.music.163.com", false, "netease_music"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanedLinkPreviewMeta {
    pub provider: &'static str,
    pub display_host: String,
    pub site_line: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub is_video_provider: bool,
}

#[derive(Clone, PartialEq, Eq)]
enum Slot {
    Loaded(Arc<LinkPreviewItem>),
    Loading(String),
}

pub fn probe_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let sz = imagesize::blob_size(bytes).ok()?;
    let w = u32::try_from(sz.width).ok()?;
    let h = u32::try_from(sz.height).ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

pub fn is_wide_cover_dimensions(width: u32, height: u32) -> bool {
    width >= 320 && height > 0 && (width as f32 / height as f32) >= 1.45
}

pub fn is_video_provider(provider: &str) -> bool {
    matches!(
        provider,
        "youtube" | "bilibili" | "vimeo" | "douyin" | "tiktok"
    )
}

/// Normalizes a user-supplied link input from the InsertLink dialog or
/// paste-on-selection flow: accepts `http://`, `https://`, `mailto:`,
/// `oarchat://`, or auto-prepends `https://` for bare `www.` / domain URLs.
pub fn normalize_user_link_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    if oarchat_markdown::is_safe_link_url(trimmed) {
        return Some(trimmed.to_string());
    }
    if trimmed.contains("://") {
        // Explicit unsupported scheme (e.g. ftp://, file://)
        return None;
    }
    // Distinguish bare `host:port/...` (e.g. `example.com:8080/api`, `localhost:3000`)
    // from unsupported URI schemes (`javascript:alert(1)`, `data:text/html,...`).
    let auth = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    let (host_part, port_part) = match auth.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (auth, None),
    };
    if let Some(port_s) = port_part {
        if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let Ok(port) = port_s.parse::<u16>() else {
            return None;
        };
        if port == 0 {
            return None;
        }
    }
    let host = host_part.to_ascii_lowercase();
    let valid_host = !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.starts_with('-')
        && !host.ends_with('-')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        && (host.contains('.') || (port_part.is_some() && host == "localhost"));
    if valid_host {
        let candidate = format!("https://{trimmed}");
        if oarchat_markdown::is_safe_link_url(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn copy_link_url(s: ClientStore, u: String) {
    s.trigger_haptic(nsh_core::Haptic::Selection);
    s.copy_text_with_toast(u, s.tr("linkCopied"));
}

pub fn open_link_url(s: ClientStore, url: String) {
    s.open_safe_external_url(&url);
}

fn strip_code_regions<'a>(raw: &'a str) -> Cow<'a, str> {
    if !raw.contains('`') {
        return Cow::Borrowed(raw);
    }
    let (mut out, b, mut i, mut fence, mut inl) = (
        String::with_capacity(raw.len()),
        raw.as_bytes(),
        0,
        false,
        false,
    );
    while i < b.len() {
        if !inl && b[i..].starts_with(b"```") {
            fence = !fence;
            out.push(' ');
            i += 3;
        } else if !fence && b[i] == b'`' {
            inl = !inl;
            out.push(' ');
            i += 1;
        } else if fence {
            i += 1;
        } else if inl {
            if b[i] == b'\n' {
                inl = false;
                out.push('\n');
            }
            i += 1;
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Cow::Owned(out)
}

fn trim_trailing_url_punctuation(mut c: &str) -> &str {
    let (mut po, mut pc, mut bo, mut bc) = (0usize, 0usize, 0usize, 0usize);
    for b in c.bytes() {
        match b {
            b'(' => po += 1,
            b')' => pc += 1,
            b'[' => bo += 1,
            b']' => bc += 1,
            _ => {}
        }
    }
    while let Some(last) = c.chars().next_back() {
        if last == ')' {
            if pc > po {
                pc -= 1;
                c = &c[..c.len() - 1];
                continue;
            }
            break;
        } else if last == ']' {
            if bc > bo {
                bc -= 1;
                c = &c[..c.len() - 1];
                continue;
            }
            break;
        } else if TRAILING_PUNCT.contains(&last) {
            c = &c[..c.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    c
}

#[inline]
fn is_cjk_ideograph(c: char) -> bool {
    ('\u{2E80}'..='\u{9FFF}').contains(&c) || ('\u{F900}'..='\u{FAFF}').contains(&c)
}

#[inline]
fn is_cjk_punctuation(c: char) -> bool {
    ('\u{3000}'..='\u{303F}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}

#[inline]
fn is_bare_url_invalid(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`')
}

#[inline]
fn starts_url_scheme_or_www(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        Some(8)
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        Some(7)
    } else if b.len() >= 4 && b[..4].eq_ignore_ascii_case(b"www.") {
        Some(4)
    } else {
        None
    }
}

fn contains_secondary_url_token(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let sb = &bytes[i..];
        let http = sb
            .get(..8)
            .is_some_and(|x| x.eq_ignore_ascii_case(b"https://"))
            || sb
                .get(..7)
                .is_some_and(|x| x.eq_ignore_ascii_case(b"http://"));
        let www = !http
            && sb.len() >= 5
            && sb.get(..4).is_some_and(|x| x.eq_ignore_ascii_case(b"www."))
            && (i == 0
                || !tail[..i].chars().next_back().is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-')
                }));
        if http || www {
            return true;
        }
        i += tail[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn has_ascii_alnum_followed_by_cjk(s: &str) -> bool {
    let mut prev_alnum = false;
    for c in s.chars() {
        if prev_alnum && is_cjk_ideograph(c) {
            return true;
        }
        prev_alnum = c.is_ascii_alphanumeric();
    }
    false
}

fn split_delimited_secondary_urls<'a>(raw: &'a str) -> Cow<'a, str> {
    if !raw.contains(',') && !raw.contains(';') {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let b = raw.as_bytes();
    while i < b.len() {
        if matches!(b[i], b',' | b';') && starts_url_scheme_or_www(&raw[i + 1..]).is_some() {
            out.push(' ');
            i += 1;
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Cow::Owned(out)
}

fn strip_http_scheme_ci(url: &str) -> &str {
    let b = url.as_bytes();
    if b.get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
    {
        &url[8..]
    } else if b
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
    {
        &url[7..]
    } else {
        url
    }
}

pub fn extract_url_host(url: &str) -> String {
    let s = strip_http_scheme_ci(url);
    let auth = s.split(['/', '?', '#']).next().unwrap_or("");
    auth.rsplit('@')
        .next()
        .unwrap_or(auth)
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Extracts deduplicated, normalized HTTP(S) preview URLs from message text:
/// - Skips fenced and inline code regions
/// - Preserves non-ASCII/CJK IRI path slugs (e.g. `zh.wikipedia.org/wiki/量子计算`)
///   while stopping before glued Chinese prose after ASCII alphanumerics
/// - Splits comma/semicolon-glued secondary URLs (`https://a.com,https://b.com`)
/// - Strips trailing ASCII/CJK punctuation while preserving balanced `()` / `[]`
pub fn extract_preview_urls(raw: &str, max_count: usize) -> Vec<String> {
    if raw.len() < 7
        || max_count == 0
        || (!raw.contains("://") && !raw.contains("www.") && !raw.contains("WWW."))
    {
        return Vec::new();
    }
    let cleaned_code = strip_code_regions(raw);
    let cleaned = if cleaned_code.contains('\\') {
        Cow::Owned(oarchat_markdown::unescape_bare_url_escapes(&cleaned_code))
    } else {
        cleaned_code
    };
    let mut urls = Vec::new();

    // 1. Standalone bare URL fast-path (matches Flutter IRI preservation)
    let mut bare = cleaned.trim();
    let mut was_bracketed = false;
    if bare.starts_with('<') && bare.ends_with('>') && bare.len() > 2 {
        bare = bare[1..bare.len() - 1].trim();
        was_bracketed = true;
    }
    if !bare.is_empty()
        && !bare.chars().any(is_bare_url_invalid)
        && let Some(prefix_len) = starts_url_scheme_or_www(bare)
    {
        let cand = trim_trailing_url_punctuation(bare);
        let tail_start = if prefix_len == 7 || prefix_len == 8 {
            if cand
                .get(prefix_len..prefix_len + 4)
                .is_some_and(|w| w.eq_ignore_ascii_case("www."))
            {
                prefix_len + 4
            } else {
                prefix_len
            }
        } else {
            prefix_len
        };
        let has_secondary =
            tail_start < cand.len() && contains_secondary_url_token(&cand[tail_start..]);
        let has_glued_cjk = !was_bracketed && has_ascii_alnum_followed_by_cjk(cand);
        if !has_secondary && !has_glued_cjk && !cand.chars().any(is_cjk_punctuation) {
            let norm = if prefix_len == 4 {
                format!("https://{cand}")
            } else {
                cand.to_string()
            };
            if oarchat_markdown::is_safe_link_url(&norm) {
                let h = extract_url_host(&norm);
                if !h.is_empty()
                    && h.contains('.')
                    && !h
                        .chars()
                        .any(|c| is_cjk_ideograph(c) || is_cjk_punctuation(c))
                {
                    urls.push(norm);
                    return urls;
                }
            }
        }
    }

    // 2. General multi-URL scan with comma/semicolon splitting & safe path-IRI support
    let scan = split_delimited_secondary_urls(&cleaned);
    let bytes = scan.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && urls.len() < max_count {
        let (sl, sb) = (&scan[i..], &bytes[i..]);
        let http = sb
            .get(..8)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"))
            || sb
                .get(..7)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"));
        let www = !http
            && sb.len() >= 5
            && sb.get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"www."))
            && (i == 0
                || !scan[..i].chars().next_back().is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-')
                }));
        if http || www {
            let mut end = i;
            let mut in_path = false;
            let mut prev_ch: Option<char> = None;
            let scheme_skip = if sb
                .get(..8)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"))
            {
                8
            } else if sb
                .get(..7)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"))
            {
                7
            } else {
                0
            };
            for (off, ch) in sl.char_indices() {
                if is_bare_url_invalid(ch) || is_cjk_punctuation(ch) {
                    break;
                }
                if is_cjk_ideograph(ch) {
                    // Allow CJK path slugs (e.g. `/wiki/量子计算`) only inside the path/query
                    // and never when directly glued after an ASCII alphanumeric (`nsh很好用`).
                    let prev_allows_iri = in_path
                        && prev_ch.is_some_and(|p| {
                            is_cjk_ideograph(p)
                                || matches!(p, '/' | '=' | '#' | '_' | '-' | '&' | '%' | '?')
                        });
                    if !prev_allows_iri {
                        break;
                    }
                }
                if off >= scheme_skip && matches!(ch, '/' | '?' | '#') {
                    in_path = true;
                }
                prev_ch = Some(ch);
                end = i + off + ch.len_utf8();
            }
            let cand = trim_trailing_url_punctuation(&scan[i..end]);
            let norm = if www {
                format!("https://{cand}")
            } else {
                cand.to_string()
            };
            if oarchat_markdown::is_safe_link_url(&norm) {
                let h = extract_url_host(&norm);
                if !h.is_empty()
                    && h.contains('.')
                    && !h
                        .chars()
                        .any(|c| is_cjk_ideograph(c) || is_cjk_punctuation(c))
                    && !urls.contains(&norm)
                {
                    urls.push(norm);
                }
            }
            i = end.max(i + 1);
        } else {
            i += sl.chars().next().unwrap().len_utf8();
        }
    }
    urls
}

pub fn is_standalone_single_url_message(raw_text: &str, preview_urls: &[String]) -> bool {
    if preview_urls.len() != 1 {
        return false;
    }
    let unescaped = if raw_text.contains('\\') {
        Cow::Owned(oarchat_markdown::unescape_bare_url_escapes(raw_text))
    } else {
        Cow::Borrowed(raw_text)
    };
    let mut t = unescaped.trim();
    if t.starts_with('<') && t.ends_with('>') && t.len() > 2 {
        t = t[1..t.len() - 1].trim();
    }
    !t.is_empty()
        && !t.chars().any(char::is_whitespace)
        && oarchat_markdown::normalize_markdown_link(trim_trailing_url_punctuation(t))
            .is_some_and(|n| n == preview_urls[0])
}

pub fn format_compact_url_display(raw_url: &str, max_chars: usize) -> String {
    let s = strip_http_scheme_ci(raw_url);
    let nf = s.split('#').next().unwrap_or(s);
    let (hp, q_opt) = nf.split_once('?').map_or((nf, None), |(a, b)| (a, Some(b)));
    let chp = if hp
        .as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"www."))
    {
        &hp[4..]
    } else {
        hp
    }
    .trim_end_matches('/');
    let is_x_cleanable_path = {
        let h = extract_url_host(raw_url);
        let h = h.strip_prefix("www.").unwrap_or(&h);
        let h = h.strip_prefix("mobile.").unwrap_or(h);
        matches!(h, "x.com" | "twitter.com") && {
            let after_host = chp.split_once('/').map(|(_, r)| r).unwrap_or("");
            let segs: Vec<&str> = after_host.split('/').filter(|p| !p.is_empty()).collect();
            segs.windows(2).any(|w| {
                (w[0].eq_ignore_ascii_case("status") || w[0].eq_ignore_ascii_case("statuses"))
                    && !w[1].is_empty()
                    && w[1].chars().all(|c| c.is_ascii_digit())
            }) || (segs.len() == 1
                && !matches!(
                    segs[0].to_ascii_lowercase().as_str(),
                    "home" | "explore" | "search" | "notifications" | "messages" | "i"
                ))
        }
    };
    let kept: Vec<&str> = if is_x_cleanable_path {
        Vec::new()
    } else {
        q_opt
            .into_iter()
            .flat_map(|q| q.split('&'))
            .filter(|p| {
                !p.is_empty() && {
                    let k = p.split('=').next().unwrap_or(p).to_ascii_lowercase();
                    !k.starts_with("utm_") && !TRACKING_KEYS.contains(&k.as_str())
                }
            })
            .collect()
    };
    let clean = if kept.is_empty() {
        chp.to_string()
    } else {
        format!("{chp}?{}", kept.join("&"))
    };
    if clean.chars().count() <= max_chars {
        clean
    } else {
        format!(
            "{}…",
            clean
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    }
}

fn fallback_path_display(raw_url: &str, max_chars: usize) -> String {
    let s = strip_http_scheme_ci(raw_url);
    if let Some(slash) = s.find('/') {
        let rest = s[slash..].split('#').next().unwrap_or(&s[slash..]);
        if rest.len() > 1 {
            return if rest.chars().count() <= max_chars {
                rest.to_string()
            } else {
                format!(
                    "{}…",
                    rest.chars()
                        .take(max_chars.saturating_sub(1))
                        .collect::<String>()
                )
            };
        }
    }
    format_compact_url_display(raw_url, max_chars)
}

pub fn infer_link_provider(url: &str, declared: &str) -> &'static str {
    match declared.trim().to_ascii_lowercase().as_str() {
        "github" => return "github",
        "gitlab" => return "gitlab",
        "figma" => return "figma",
        "linear" => return "linear",
        "notion" => return "notion",
        "youtube" => return "youtube",
        "bilibili" => return "bilibili",
        "feishu" | "lark" => return "feishu",
        "google_docs" => return "google_docs",
        "x" | "twitter" => return "x",
        "wechat" => return "wechat",
        "zhihu" => return "zhihu",
        "juejin" => return "juejin",
        "xiaohongshu" => return "xiaohongshu",
        "weibo" => return "weibo",
        "yuque" => return "yuque",
        "vimeo" => return "vimeo",
        "spotify" => return "spotify",
        "soundcloud" => return "soundcloud",
        "reddit" => return "reddit",
        "stackoverflow" => return "stackoverflow",
        "crates" => return "crates",
        "npm" => return "npm",
        "douban" => return "douban",
        "wikipedia" => return "wikipedia",
        "bluesky" => return "bluesky",
        "hackernews" => return "hackernews",
        "threads" => return "threads",
        "instagram" => return "instagram",
        "pypi" => return "pypi",
        "steam" => return "steam",
        "linkedin" => return "linkedin",
        "substack" => return "substack",
        "medium" => return "medium",
        "twitch" => return "twitch",
        "discord" => return "discord",
        "netease_music" => return "netease_music",
        "douyin" => return "douyin",
        "tiktok" => return "tiktok",
        "csdn" => return "csdn",
        "cnblogs" => return "cnblogs",
        "sspai" => return "sspai",
        "v2ex" => return "v2ex",
        "huggingface" => return "huggingface",
        "arxiv" => return "arxiv",
        "vercel" => return "vercel",
        "apple" => return "apple",
        "taobao" => return "taobao",
        "jd" => return "jd",
        _ => {}
    }
    let rh = extract_url_host(url);
    let h = rh.strip_prefix("www.").unwrap_or(&rh);
    for &(dom, allow_sub, prov) in HOST_PROVIDERS {
        if dom.starts_with('.') {
            if h.ends_with(dom) {
                return prov;
            }
        } else if h == dom
            || (allow_sub
                && h.len() > dom.len()
                && h.ends_with(dom)
                && h.as_bytes()[h.len() - dom.len() - 1] == b'.')
        {
            return prov;
        }
    }
    "web"
}

fn strip_outer_quotes(input: &str) -> String {
    let mut v = input.trim();
    const PAIRS: &[(&str, &str)] = &[
        ("\u{201C}", "\u{201D}"),
        ("\"", "\""),
        ("\u{2018}", "\u{2019}"),
        ("'", "'"),
        ("\u{300C}", "\u{300D}"),
    ];
    for &(open, close) in PAIRS {
        if let Some(after) = v.strip_prefix(open)
            && !after.is_empty()
        {
            v = after
                .strip_suffix(close)
                .filter(|s| !s.is_empty())
                .unwrap_or(after)
                .trim();
            break;
        }
    }
    v.to_string()
}

fn strip_formerly_twitter(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let Some(idx) = lower.find("(formerly") else {
        return s.trim().to_string();
    };
    if let Some(rel_end) = lower[idx..].find("twitter)") {
        let end = idx + rel_end + "twitter)".len();
        let before = s[..idx].trim_end();
        let after = s[end..].trim_start();
        if after.is_empty() {
            before.trim().to_string()
        } else if before.is_empty() {
            after.trim().to_string()
        } else {
            format!("{before} {after}")
        }
    } else {
        s.trim().to_string()
    }
}

const BILIBILI_SUFFIX_FULL: &str = "_\u{54D4}\u{54E9}\u{54D4}\u{54E9}_bilibili";
const BILIBILI_SUFFIX_SHORT: &str = " - \u{54D4}\u{54E9}\u{54D4}\u{54E9}";
const X_ZH_ON_MARKER: &str = "\u{4E0A}\u{7684}";

fn strip_bilibili_suffix(title: &str) -> String {
    let t = title.trim();
    let lower = t.to_lowercase();
    for suffix in [BILIBILI_SUFFIX_FULL, BILIBILI_SUFFIX_SHORT] {
        if lower.ends_with(suffix) {
            return t[..t.len() - suffix.len()].trim().to_string();
        }
    }
    t.to_string()
}

fn strip_x_media_shortlinks_client(input: &str) -> String {
    let mut tokens: Vec<&str> = input.split_whitespace().collect();
    while let Some(&last) = tokens.last() {
        let l = last.to_ascii_lowercase();
        let is_media_short = l.starts_with("pic.twitter.com/")
            || l.starts_with("pic.x.com/")
            || l.starts_with("https://pic.twitter.com/")
            || l.starts_with("https://pic.x.com/")
            || l.starts_with("https://t.co/")
            || l.starts_with("http://t.co/");
        if is_media_short {
            tokens.pop();
        } else {
            break;
        }
    }
    tokens.join(" ")
}

/// Extracts `(display_author_label, optional_handle)` from X SSR titles like:
/// - `"Shen Huang (@ShenHuang) on X"` / `"OpenBot (@OpenBot_) on X"`
/// - `"X 上的 Shen Huang (@ShenHuang)"` / `"X 上的 OpenBot (@OpenBot_)"`
/// - `"OpenBot (@OpenBot_) / X"`
fn extract_x_ssr_author_header(title: &str) -> Option<(String, Option<String>)> {
    let t = title.trim();
    let core = if let Some(rest) = t
        .strip_prefix('X')
        .map(str::trim_start)
        .and_then(|r| r.strip_prefix(X_ZH_ON_MARKER))
    {
        let r = rest.trim();
        if r.contains(':') || r.contains('\u{FF1A}') {
            return None;
        }
        r
    } else if let Some(idx) = t.to_ascii_lowercase().rfind(" on x")
        && idx + " on x".len() == t.len()
    {
        let before = t[..idx].trim();
        if before.is_empty() {
            return None;
        }
        before
    } else if let Some(idx) = t.to_ascii_lowercase().rfind(" / x")
        && idx + " / x".len() == t.len()
    {
        let before = t[..idx].trim();
        if before.is_empty() || before.contains(':') || before.contains('"') {
            return None;
        }
        before
    } else {
        return None;
    };
    if let Some(open) = core.rfind("(@")
        && core.ends_with(')')
    {
        let name = core[..open].trim();
        let handle = core[open + 1..core.len() - 1].trim();
        if !name.is_empty() && handle.starts_with('@') && handle.len() > 1 {
            return Some((name.to_string(), Some(handle.to_string())));
        }
    }
    (!core.is_empty()).then(|| (core.to_string(), None))
}

fn is_x_status_url_client(url: &str) -> bool {
    let s = strip_http_scheme_ci(url);
    let path = s
        .split_once('/')
        .map(|(_, r)| r)
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let segs: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    segs.windows(2).any(|w| {
        (w[0].eq_ignore_ascii_case("status") || w[0].eq_ignore_ascii_case("statuses"))
            && !w[1].is_empty()
            && w[1].chars().all(|c| c.is_ascii_digit())
    })
}

fn extract_x_author_and_body(title: &str) -> Option<(String, String)> {
    let t = title.trim();
    // Chinese form: "X <on> Author: \"body\""
    if let Some(rest) = t
        .strip_prefix('X')
        .map(str::trim_start)
        .and_then(|r| r.strip_prefix(X_ZH_ON_MARKER))
    {
        let rest = rest.trim_start();
        let colon_pos = rest
            .find(':')
            .into_iter()
            .chain(rest.find('\u{FF1A}'))
            .min()?;
        let author = rest[..colon_pos].trim();
        let colon_len = rest[colon_pos..].chars().next()?.len_utf8();
        let body = strip_outer_quotes(&rest[colon_pos + colon_len..]);
        if !author.is_empty() && !body.is_empty() {
            return Some((author.to_string(), body));
        }
    }
    // English form: "Author on X: \"body\"" (case-insensitive "on x:")
    let lower = t.to_ascii_lowercase();
    if let Some(idx) = lower.find(" on x:") {
        let author = t[..idx].trim();
        let body = strip_outer_quotes(&t[idx + " on x:".len()..]);
        if !author.is_empty() && !body.is_empty() {
            return Some((author.to_string(), body));
        }
    }
    None
}

fn normalize_for_overlap(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '\u{00A0}'
                        | '"'
                        | '\u{201C}'
                        | '\u{201D}'
                        | '\u{2018}'
                        | '\u{2019}'
                        | '\''
                        | '\u{2026}'
                        | '.'
                        | ','
                        | '!'
                        | '?'
                        | '\u{3002}'
                        | '\u{FF0C}'
                        | '\u{FF01}'
                        | '\u{FF1F}'
                        | ':'
                        | '\u{FF1A}'
                        | '\u{2014}'
                        | '-'
                )
        })
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn clean_link_preview_meta(p: &LinkPreviewItem, wechat_lbl: &str) -> CleanedLinkPreviewMeta {
    let provider = infer_link_provider(&p.url, &p.provider);
    let is_video = is_video_provider(provider);
    let raw_host = if p.host.trim().is_empty() {
        extract_url_host(&p.url)
    } else {
        p.host.trim().to_ascii_lowercase()
    };
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();

    let mut site_label = strip_formerly_twitter(&p.site_name);
    if provider == "x"
        && (site_label.is_empty()
            || site_label.eq_ignore_ascii_case("twitter")
            || site_label.eq_ignore_ascii_case("x.com"))
    {
        site_label = "X".to_string();
    } else if provider == "wechat"
        && !wechat_lbl.is_empty()
        && (site_label.is_empty() || site_label.eq_ignore_ascii_case("mp.weixin.qq.com"))
    {
        site_label = wechat_lbl.to_string();
    }
    if site_label.is_empty() {
        site_label = display_host.clone();
    }

    let mut clean_title = {
        let t = p.title.trim();
        let cleaned = if provider == "bilibili" {
            strip_bilibili_suffix(t)
        } else {
            t.to_string()
        };
        (!cleaned.is_empty()).then_some(cleaned)
    };
    let mut clean_desc = {
        let d = p.description.trim();
        (!d.is_empty()).then(|| d.to_string())
    };

    let mut extracted_author: Option<String> = None;
    if provider == "x" {
        if let Some(ref ct) = clean_title
            && let Some((author, body)) = extract_x_author_and_body(ct)
        {
            extracted_author = Some(author);
            let cleaned_body = strip_x_media_shortlinks_client(&body);
            clean_title = (!cleaned_body.is_empty()).then_some(cleaned_body);
        } else if let Some(ref ct) = clean_title
            && let Some((author, handle_opt)) = extract_x_ssr_author_header(ct)
        {
            let is_status = is_x_status_url_client(&p.url);
            if is_status {
                extracted_author = Some(match handle_opt {
                    Some(ref h) if !author.eq_ignore_ascii_case(h.trim_start_matches('@')) => {
                        format!("{author} · {h}")
                    }
                    _ => author,
                });
                if let Some(cd) = clean_desc.take() {
                    let cleaned_body = strip_x_media_shortlinks_client(&cd);
                    clean_title = (!cleaned_body.is_empty()).then_some(cleaned_body);
                } else {
                    clean_title = None;
                }
            } else {
                // X profile page (e.g. `https://x.com/OpenBot_`): keep clean bold name + handle
                // as title, show `X · @handle` in site line, and bio in description.
                extracted_author = handle_opt.clone();
                clean_title = Some(match handle_opt {
                    Some(ref h) if !author.eq_ignore_ascii_case(h.trim_start_matches('@')) => {
                        format!("{author} ({h})")
                    }
                    _ => author,
                });
            }
        } else if let Some(ref ct) = clean_title {
            let cleaned_body = strip_x_media_shortlinks_client(ct);
            clean_title = (!cleaned_body.is_empty()).then_some(cleaned_body);
        }
        if let Some(ref cd) = clean_desc {
            let cleaned_desc = strip_x_media_shortlinks_client(cd);
            clean_desc = (!cleaned_desc.is_empty()).then_some(cleaned_desc);
        }
    }

    if let (Some(ct), Some(cd)) = (clean_title.as_deref(), clean_desc.as_deref()) {
        let nt = normalize_for_overlap(ct);
        let nd = normalize_for_overlap(cd);
        let nt_chars: Vec<char> = nt.chars().collect();
        let nd_chars: Vec<char> = nd.chars().collect();
        if nt_chars.len() >= 8 && nd_chars.len() >= 8 {
            if nd.starts_with(&nt) || nd.contains(&nt) {
                clean_title = Some(strip_outer_quotes(cd));
                clean_desc = None;
            } else if nt.starts_with(&nd) || nt.contains(&nd) {
                clean_desc = None;
            } else {
                let compare_len = nt_chars.len().min(nd_chars.len()).min(16);
                if compare_len >= 12 && nt_chars[..compare_len] == nd_chars[..compare_len] {
                    if nd_chars.len() > nt_chars.len() {
                        clean_title = Some(strip_outer_quotes(cd));
                    }
                    clean_desc = None;
                }
            }
        }
    }

    let site_line = if let Some(ref author) = extracted_author
        && !author.is_empty()
    {
        format!("{site_label} · {author}")
    } else if !display_host.is_empty() && !site_label.eq_ignore_ascii_case(&display_host) {
        format!("{site_label} · {display_host}")
    } else {
        site_label
    };

    CleanedLinkPreviewMeta {
        provider,
        display_host,
        site_line,
        title: clean_title,
        description: clean_desc,
        is_video_provider: is_video,
    }
}

/// Flutter 1:1 `16×16` borderless `4.5pt`-rounded provider micro-badge covering 22+ sites.
fn provider_micro_badge(s: ClientStore, provider: &str) -> View {
    enum Glyph {
        Icon(I, f32),
        Label(&'static str, f32),
    }
    let (bg, fg, glyph) = match provider {
        "x" => (P::ink(), P::on_ink(), Glyph::Label("X", 9.5)),
        "github" => (P::ink(), P::on_ink(), Glyph::Icon(I::FileCode, 10.0)),
        "gitlab" | "stackoverflow" => (
            P::amber_soft(),
            P::amber_text(),
            Glyph::Icon(I::FileCode, 10.0),
        ),
        "figma" => (P::purple_soft(), P::purple(), Glyph::Icon(I::Palette, 10.0)),
        "linear" => (
            P::purple_soft(),
            P::purple(),
            Glyph::Icon(I::Sparkles, 10.0),
        ),
        "youtube" => (P::red_soft(), P::red(), Glyph::Icon(I::Play, 9.0)),
        "bilibili" => (P::red_soft(), P::red(), Glyph::Label("B", 9.5)),
        "wechat" => (P::green_soft(), P::green(), Glyph::Icon(I::Chat, 10.0)),
        "zhihu" => (
            P::accent_soft(),
            P::accent(),
            Glyph::Label(s.t("linkBadgeZhihu"), 9.0),
        ),
        "juejin" => (
            P::accent_soft(),
            P::accent(),
            Glyph::Icon(I::FileCode, 10.0),
        ),
        "xiaohongshu" | "weibo" => (P::red_soft(), P::red(), Glyph::Icon(I::Sparkles, 10.0)),
        "vimeo" => (P::accent_soft(), P::accent(), Glyph::Icon(I::Play, 9.0)),
        "spotify" => (P::green_soft(), P::green(), Glyph::Icon(I::Play, 9.0)),
        "soundcloud" => (P::amber_soft(), P::amber_text(), Glyph::Icon(I::Play, 9.0)),
        "reddit" => (P::amber_soft(), P::amber_text(), Glyph::Icon(I::Chat, 10.0)),
        "npm" => (P::red_soft(), P::red(), Glyph::Icon(I::FileCode, 10.0)),
        "crates" => (
            P::amber_soft(),
            P::amber_text(),
            Glyph::Icon(I::FileCode, 10.0),
        ),
        "douban" => (
            P::green_soft(),
            P::green(),
            Glyph::Label(s.t("linkBadgeDouban"), 9.0),
        ),
        "wikipedia" => (P::paper2(), P::ink(), Glyph::Label("W", 9.0)),
        "bluesky" => (P::accent_soft(), P::accent(), Glyph::Label("B", 9.5)),
        "hackernews" => (P::amber_soft(), P::amber_text(), Glyph::Label("Y", 9.5)),
        "threads" => (P::ink(), P::on_ink(), Glyph::Label("@", 9.5)),
        "instagram" => (
            P::purple_soft(),
            P::purple(),
            Glyph::Icon(I::Sparkles, 10.0),
        ),
        "pypi" => (
            P::accent_soft(),
            P::accent(),
            Glyph::Icon(I::FileCode, 10.0),
        ),
        "steam" => (P::ink(), P::on_ink(), Glyph::Icon(I::Play, 9.0)),
        "linkedin" => (P::accent_soft(), P::accent(), Glyph::Label("in", 8.5)),
        "substack" => (
            P::amber_soft(),
            P::amber_text(),
            Glyph::Icon(I::FileText, 10.0),
        ),
        "medium" => (P::ink(), P::on_ink(), Glyph::Label("M", 9.0)),
        "twitch" => (P::purple_soft(), P::purple(), Glyph::Icon(I::Play, 9.0)),
        "discord" => (P::purple_soft(), P::purple(), Glyph::Icon(I::Chat, 10.0)),
        "netease_music" => (P::red_soft(), P::red(), Glyph::Icon(I::Play, 9.0)),
        "douyin" | "tiktok" => (P::ink(), P::on_ink(), Glyph::Icon(I::Play, 9.0)),
        "csdn" | "cnblogs" | "v2ex" => (
            P::accent_soft(),
            P::accent(),
            Glyph::Icon(I::FileCode, 10.0),
        ),
        "vercel" => (P::ink(), P::on_ink(), Glyph::Icon(I::FileCode, 10.0)),
        "sspai" | "arxiv" => (P::red_soft(), P::red(), Glyph::Icon(I::FileText, 10.0)),
        "huggingface" => (
            P::amber_soft(),
            P::amber_text(),
            Glyph::Icon(I::Sparkles, 10.0),
        ),
        "apple" => (P::paper2(), P::ink(), Glyph::Icon(I::Sparkles, 10.0)),
        "taobao" | "jd" => (P::amber_soft(), P::amber_text(), Glyph::Icon(I::Link, 10.0)),
        "notion" | "feishu" | "yuque" | "google_docs" => (
            P::accent_soft(),
            P::accent(),
            Glyph::Icon(I::FileText, 10.0),
        ),
        _ => (P::accent_soft(), P::accent(), Glyph::Icon(I::Link, 10.0)),
    };
    let inner = match glyph {
        Glyph::Icon(ic, sz) => tide_icon(ic, sz, fg).into_element(),
        Glyph::Label(txt, sz) => ui_txt(txt, sz, FontWeight::BOLD, fg).into_element(),
    };
    view()
        .flex_shrink_0()
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(4.5))
        .bg(bg)
        .items_center()
        .justify_center()
        .child(inner)
}

static NEXT_LINK_CTX_INSTANCE_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

fn next_link_ctx_key() -> u64 {
    NEXT_LINK_CTX_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn desktop_link_context_overlay(
    s: ClientStore,
    anchor: &ElementRef,
    menu_key: u64,
    url: String,
    collapse_key: Option<(String, bool)>,
) -> Overlay {
    let close = move || {
        if s.link_context_menu_key.get_untracked() == Some(menu_key) {
            s.dismiss_link_context_menu();
        }
    };
    let mk_item = |tid: &str, ic: I, lbl: &'static str, cb: Box<dyn Fn()>| {
        ui_pressable(tid, move || {
            close();
            cb();
        })
        .w_full()
        .min_h(px(32.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(R::XS))
        .bg(P::transparent())
        .hover(|st| st.bg(P::subtle()))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(tide_icon(ic, 14.0, P::ink2()))
        .child(ui_txt(lbl, 13.0, FontWeight::NORMAL, P::ink()))
    };

    let mut col = ui_col(2.0).w_full();
    if let Some((ref ck, true)) = collapse_key {
        let ek = ck.clone();
        col = col.child(mk_item(
            "link-ctx-expand",
            I::ChevronDown,
            s.t("linkExpandPreview"),
            Box::new(move || s.toggle_link_preview_collapsed(ek.clone())),
        ));
    }
    let u_cp = url.clone();
    col = col.child(mk_item(
        "link-ctx-copy",
        I::Copy,
        s.t("linkCopyTooltip"),
        Box::new(move || copy_link_url(s, u_cp.clone())),
    ));
    let u_op = url;
    col = col.child(mk_item(
        "link-ctx-open",
        I::ExternalLink,
        s.t("linkOpenAction"),
        Box::new(move || open_link_url(s, u_op.clone())),
    ));
    if let Some((ck, false)) = collapse_key {
        col = col
            .child(view().w_full().px(px(5.0)).py(px(3.0)).child(ui_divider()))
            .child(mk_item(
                "link-ctx-collapse",
                I::ChevronUp,
                s.t("linkDismissPreview"),
                Box::new(move || s.toggle_link_preview_collapsed(ck.clone())),
            ));
    }

    let menu = view()
        .test_id("link-context-menu")
        .w(px(188.0))
        .p(px(5.0))
        .rounded(px(R::MD))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_md()
        .child(col);

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(4.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| {
            s.mark_escape_consumed();
            close();
        })
        .child(menu)
}

/// Flutter 1:1 `CompactMessageLinkPill` with zero hover layout shift:
/// - Borderless `R::XS` (6pt) `accent_soft` pill (`accent_soft_hover` on hover)
/// - Desktop: fixed `24px` height, full-URL tooltip, right-click context menu,
///   and a trailing `24×24` copy button OUTSIDE the pill that fades in via opacity
///   (so the pill itself NEVER grows wider or taller on hover!)
/// - Mobile (`touch`): `44pt` min-height, full width, tap opens link, long-press
///   copies link with light haptic feedback
pub fn render_compact_message_link_pill(s: ClientStore, url: String, touch: bool) -> View {
    let t = touch as usize;
    let lbl = format_compact_url_display(&url, [54, 36][t]);
    let (u_open, u_cp, u_tip, u_ctx) = (url.clone(), url.clone(), url.clone(), url);
    let menu_key = next_link_ctx_key();
    let (hov, pill_ref) = (signal(false), element_ref());
    let ctx_open = move || s.link_context_menu_key.get() == Some(menu_key);

    let mut pill = view()
        .test_id("compact-link-pill")
        .element_ref(&pill_ref)
        .role(AccessibilityRole::Link)
        .cursor_pointer()
        .rounded(px(R::XS))
        .bg(P::accent_soft())
        .hover(|st| st.bg(P::accent_soft_hover()))
        .flex_row()
        .items_center()
        .gap(px([5.0, 8.0][t]))
        .on_press(move |_: &()| {
            if touch {
                s.trigger_haptic(nsh_core::Haptic::Selection);
            }
            open_link_url(s, u_open.clone());
        });

    if touch {
        let u_lp = u_cp.clone();
        pill = pill
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(44.0))
            .px(px(12.0))
            .py(px(8.0))
            .on_long_press(move |_: &()| {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                copy_link_url(s, u_lp.clone());
            });
    } else {
        pill = pill
            .max_w(px(432.0))
            .h(px(24.0))
            .px(px(8.0))
            .tooltip(oarchat_tooltip(move || SharedString::from(u_tip.clone())))
            .on_context_menu(move |_: &ContextMenuEvent| {
                s.open_link_context_menu(menu_key);
            });
    }

    let pill = pill.child(tide_icon(I::Link, 12.5, P::accent())).child(
        ui_txt(lbl, 12.0, FontWeight::MEDIUM, P::accent())
            .min_w(px(0.0))
            .truncate(),
    );

    if touch {
        return view().w_full().pt(px(2.0)).flex_row().child(pill);
    }

    let show_copy = move || hov.get() || ctx_open();
    let copy_btn = ui_pressable("compact-link-pill-copy", move || {
        copy_link_url(s, u_cp.clone())
    })
    .flex_shrink_0()
    .w(px(24.0))
    .h(px(24.0))
    .rounded(px(R::XS))
    .hover(|st| st.bg(P::paper2()))
    .tooltip(oarchat_tooltip(move || {
        SharedString::from(s.tr("linkCopyTooltip"))
    }))
    .items_center()
    .justify_center()
    .transition()
    .opacity(move || if show_copy() { 1.0_f32 } else { 0.0_f32 })
    .pointer_events(move || {
        if show_copy() {
            PointerEvents::Auto
        } else {
            PointerEvents::None
        }
    })
    .child(tide_icon(I::Copy, 12.0, P::ink3()));

    let ctx_ov = when(ctx_open, move || {
        desktop_link_context_overlay(s, &pill_ref, menu_key, u_ctx.clone(), None)
    });

    ui_row(4.0)
        .pt(px(2.0))
        .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
        .child(pill)
        .child(copy_btn)
        .child(ctx_ov)
}

fn is_safe_preview_image_uri(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    oarchat_markdown::is_safe_link_url(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("blob:"))
        || oarchat_ui::is_safe_raster_data_uri(trimmed)
}

fn render_card(
    s: ClientStore,
    mid: Uuid,
    p: LinkPreviewItem,
    touch: bool,
    hide_empty_fallback: bool,
) -> View {
    let t = touch as usize;
    let ck = format!("{mid}:{}", p.url);
    let meta = clean_link_preview_meta(&p, &s.tr("linkProviderWechat"));
    let fallback_path = fallback_path_display(&p.url, [60, 40][t]);
    let has_title = meta.title.as_deref().is_some_and(|v| !v.is_empty());
    let has_desc = meta.description.as_deref().is_some_and(|v| !v.is_empty());
    let safe_img_opt = p.image_url.filter(|v| is_safe_preview_image_uri(v));
    let safe_avatar_opt = p.avatar_url.filter(|v| is_safe_preview_image_uri(v));
    let has_image = safe_img_opt.is_some();
    let img_kind = p.image_kind.as_deref().unwrap_or("");
    let is_banner_card = has_image && img_kind == "banner";
    let is_avatar_or_icon = matches!(img_kind, "avatar" | "icon");

    if hide_empty_fallback && !has_title && !has_desc && !has_image {
        return view();
    }

    let is_wide_img = p.image_width.zip(p.image_height).is_some_and(|(w, h)| {
        is_wide_cover_dimensions(w, h) || (w >= 280 && h > 0 && (w as f32 / h as f32) >= 1.25)
    });
    let is_social_media_card = has_image
        && !is_banner_card
        && !is_avatar_or_icon
        && matches!(
            meta.provider,
            "x" | "xiaohongshu" | "weibo" | "reddit" | "bluesky" | "threads" | "instagram"
        )
        && p.image_width.is_none_or(|w| w >= 180);
    let use_wide_cover = has_image
        && !is_banner_card
        && !is_avatar_or_icon
        && !is_social_media_card
        && (meta.is_video_provider || is_wide_img);
    let is_social_body_only =
        matches!(meta.provider, "x" | "weibo" | "bluesky") && has_title && !has_desc;

    let (k_m, k_e, k_c) = (ck.clone(), ck.clone(), ck);
    let (u_op, u_cp, img_opt, avatar_opt) = (p.url.clone(), p.url, safe_img_opt, safe_avatar_opt);
    let is_col = computed(move || s.collapsed_link_previews.with(|set| set.contains(&k_m)));
    let menu_key = next_link_ctx_key();

    view().w_full().child(dynamic(move || {
        let card_ref = element_ref();
        let ctx_open = move || s.link_context_menu_key.get() == Some(menu_key);

        if is_col.get() {
            let ek = k_e.clone();
            let ek_sheet = k_e.clone();
            let ek_ctx = k_e.clone();
            let u_sheet = u_op.clone();
            let u_ctx = u_op.clone();
            let sum = if let Some(ref title) = meta.title {
                format!("{} · {title}", meta.site_line)
            } else if !fallback_path.is_empty()
                && !fallback_path.eq_ignore_ascii_case(&meta.site_line)
            {
                format!("{} · {fallback_path}", meta.site_line)
            } else {
                meta.site_line.clone()
            };
            let exp = ui_row(2.0)
                .flex_shrink_0()
                .child(ui_txt(
                    s.t("linkExpandPreview"),
                    11.0,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ))
                .child(tide_icon(I::ChevronDown, 13.5, P::ink3()));

            let mut row = ui_pressable(&format!("link-preview-collapsed-{mid}"), move || {
                if touch {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                }
                s.toggle_link_preview_collapsed(ek.clone());
            })
            .element_ref(&card_ref)
            .w_full()
            .min_h(px([32.0, 44.0][t]))
            .px(px(10.0))
            .py(px([6.0, 10.0][t]))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .hover(|st| st.bg(P::paper2()).border_color(P::line_strong()))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(provider_micro_badge(s, meta.provider))
            .child(
                text(sum)
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(P::ink3()),
            )
            .child(exp);

            if !touch {
                row = row
                    .max_w(px(460.0))
                    .tooltip(oarchat_tooltip(move || {
                        SharedString::from(s.tr("linkExpandPreview"))
                    }))
                    .on_context_menu(move |_: &ContextMenuEvent| {
                        s.open_link_context_menu(menu_key);
                    });
            } else {
                row = row.on_long_press(move |_: &()| {
                    s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                    s.overlay.set(Some(ActiveOverlay::LinkActionSheet {
                        url: u_sheet.clone(),
                        collapse_key: Some(ek_sheet.clone()),
                        collapsed: true,
                    }));
                });
            }

            if touch {
                return row.key("lp-collapsed");
            }
            let ctx_ov = when(ctx_open, move || {
                desktop_link_context_overlay(
                    s,
                    &card_ref,
                    menu_key,
                    u_ctx.clone(),
                    Some((ek_ctx.clone(), true)),
                )
            });
            return view().key("lp-collapsed").w_full().child(row).child(ctx_ov);
        }

        let hov = signal(false);
        let show_tools = move || !touch && (hov.get() || ctx_open());
        let (op_u, cp_u, ck_u, u_sheet, ck_sheet, u_ctx, ck_ctx) = (
            u_op.clone(),
            u_cp.clone(),
            k_c.clone(),
            u_op.clone(),
            k_c.clone(),
            u_op.clone(),
            k_c.clone(),
        );
        let show_ext_arrow = !has_image || is_social_media_card;

        // Meta row: STRICT FIXED 24px HEIGHT -> 0.0px vertical or horizontal layout shift on hover!
        let mut meta_row = view()
            .relative()
            .w_full()
            .h(px(24.0))
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(provider_micro_badge(s, meta.provider))
            .child(
                ui_txt(
                    meta.site_line.clone(),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .pr(px([54.0, 18.0][t])),
            );

        if show_ext_arrow {
            let arrow = view()
                .absolute()
                .right(px(0.0))
                .top(px(0.0))
                .w(px(24.0))
                .h(px(24.0))
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .transition()
                .opacity(move || if show_tools() { 0.0_f32 } else { 1.0_f32 })
                .child(tide_icon(I::ArrowUpRight, 12.5, P::ink4()));
            meta_row = meta_row.child(arrow);
        }

        if !touch {
            let mk_tool = |id: String, ic: I, isz: f32, tip: &'static str, cb: Box<dyn Fn()>| {
                ui_pressable(&id, cb)
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(R::XS))
                    .hover(|st| st.bg(P::surface()))
                    .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip))))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(ic, isz, P::ink3()))
            };
            let tools = ui_row(2.0)
                .absolute()
                .right(px(0.0))
                .top(px(0.0))
                .h(px(24.0))
                .transition()
                .opacity(move || if show_tools() { 1.0_f32 } else { 0.0_f32 })
                .pointer_events(move || {
                    if show_tools() {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .child(mk_tool(
                    format!("link-preview-copy-{mid}"),
                    I::Copy,
                    12.5,
                    "linkCopyTooltip",
                    Box::new(move || copy_link_url(s, cp_u.clone())),
                ))
                .child(mk_tool(
                    format!("link-preview-collapse-{mid}"),
                    I::ChevronUp,
                    13.5,
                    "linkDismissPreview",
                    Box::new(move || s.toggle_link_preview_collapsed(ck_u.clone())),
                ));
            meta_row = meta_row.child(tools);
        }

        let title_str = meta.title.clone().unwrap_or_else(|| {
            if fallback_path.eq_ignore_ascii_case(&meta.site_line) {
                u_op.clone()
            } else {
                fallback_path.clone()
            }
        });
        let title_max_lines: u32 = if !has_title {
            1
        } else if is_social_body_only {
            4
        } else if use_wide_cover || has_desc {
            2
        } else {
            3
        };
        let desc_max_lines: u32 = if use_wide_cover { 1 } else { 2 };
        let title_weight = if is_social_body_only {
            FontWeight::NORMAL
        } else {
            FontWeight::SEMIBOLD
        };

        let mut text_stack = ui_col(2.0).flex_1().min_w(px(0.0)).child(meta_row).child(
            ui_txt(title_str, [13.0, 13.0][t], title_weight, P::ink())
                .line_height(px(if is_social_body_only {
                    [19.0, 19.5][t]
                } else {
                    [18.0, 18.5][t]
                }))
                .number_of_lines(title_max_lines),
        );
        if let Some(ref d) = meta.description {
            text_stack = text_stack.child(
                text(d.clone())
                    .pt(px(1.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(P::ink2())
                    .number_of_lines(desc_max_lines),
            );
        }

        let img_broken = signal(false);
        let av_broken = signal(false);
        let card_body = if is_banner_card && let Some(ref tu) = img_opt {
            let banner_h = [126.0, 108.0][t];
            let banner_src = tu.clone();
            let banner_slot = when(
                move || !img_broken.get(),
                move || {
                    view()
                        .test_id(&format!("link-preview-cover-{mid}"))
                        .relative()
                        .w_full()
                        .h(px(banner_h))
                        .bg(P::paper2())
                        .border_b_1()
                        .border_color(P::line())
                        .overflow_hidden()
                        .child(
                            image(banner_src.clone())
                                .w_full()
                                .h(px(banner_h))
                                .object_fit(ResizeMode::Cover)
                                .on_error(move |_: &str| img_broken.set(true)),
                        )
                },
            );
            let mut body_row = view()
                .w_full()
                .pl(px(12.0))
                .pr(px(12.0))
                .pt(px(8.0))
                .pb(px(11.0))
                .flex_row()
                .items_start()
                .gap(px(10.0));
            if let Some(ref av) = avatar_opt {
                let av_src = av.clone();
                body_row = body_row.child(when(
                    move || !av_broken.get(),
                    move || {
                        view()
                            .flex_shrink_0()
                            .mt(px(2.0))
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(R::SM))
                            .overflow_hidden()
                            .bg(P::paper2())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                image(av_src.clone())
                                    .w(px(40.0))
                                    .h(px(40.0))
                                    .object_fit(ResizeMode::Cover)
                                    .on_error(move |_: &str| av_broken.set(true)),
                            )
                    },
                ));
            }
            view()
                .w_full()
                .flex_col()
                .child(banner_slot)
                .child(body_row.child(text_stack))
        } else if is_social_media_card && let Some(ref tu) = img_opt {
            let media_h = [180.0, 152.0][t];
            let media_src = tu.clone();
            let media_box = when(
                move || !img_broken.get(),
                move || {
                    view()
                        .test_id(&format!("link-preview-cover-{mid}"))
                        .relative()
                        .w_full()
                        .h(px(media_h))
                        .mt(px(8.0))
                        .rounded(px(R::SM))
                        .bg(P::paper2())
                        .border_1()
                        .border_color(P::line())
                        .overflow_hidden()
                        .child(
                            image(media_src.clone())
                                .w_full()
                                .h(px(media_h))
                                .object_fit(ResizeMode::Cover)
                                .on_error(move |_: &str| img_broken.set(true)),
                        )
                },
            );
            view()
                .w_full()
                .flex_col()
                .px(px(12.0))
                .pt(px(8.0))
                .pb(px(11.0))
                .child(text_stack)
                .child(media_box)
        } else if use_wide_cover && let Some(ref tu) = img_opt {
            let cover_h = [164.0, 136.0][t];
            let cover_src = tu.clone();
            let is_vid = meta.is_video_provider;
            let cover_slot = when(
                move || !img_broken.get(),
                move || {
                    let mut cover = view()
                        .test_id(&format!("link-preview-cover-{mid}"))
                        .relative()
                        .w_full()
                        .h(px(cover_h))
                        .bg(P::paper2())
                        .border_b_1()
                        .border_color(P::line())
                        .overflow_hidden()
                        .child(
                            image(cover_src.clone())
                                .w_full()
                                .h(px(cover_h))
                                .object_fit(ResizeMode::Cover)
                                .on_error(move |_: &str| img_broken.set(true)),
                        );
                    if is_vid {
                        let play_circle = view()
                            .test_id(&format!("link-preview-play-{mid}"))
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(R::FULL))
                            .bg(P::media_play_circle_bg())
                            .border_1()
                            .border_color(P::media_play_circle_border())
                            .items_center()
                            .justify_center()
                            .pl(px(2.0))
                            .child(tide_icon(I::Play, 16.0, P::lightbox_ink()));
                        cover = cover.child(
                            view()
                                .absolute()
                                .inset(px(0.0))
                                .items_center()
                                .justify_center()
                                .pointer_events(PointerEvents::None)
                                .child(play_circle),
                        );
                    }
                    cover
                },
            );
            view().w_full().flex_col().child(cover_slot).child(
                view()
                    .w_full()
                    .pl(px(12.0))
                    .pr(px(12.0))
                    .pt(px(8.0))
                    .pb(px(11.0))
                    .child(text_stack),
            )
        } else {
            let mut row = view()
                .w_full()
                .pl(px(12.0))
                .pr(px(if has_image { 10.0 } else { 12.0 }))
                .pt(px(8.0))
                .pb(px(10.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(text_stack);
            if let Some(ref tu) = img_opt {
                let sz = [76.0, 68.0][t];
                let thumb_src = tu.clone();
                row = row.child(when(
                    move || !img_broken.get(),
                    move || {
                        view()
                            .flex_shrink_0()
                            .w(px(sz))
                            .h(px(sz))
                            .rounded(px(R::SM))
                            .overflow_hidden()
                            .bg(P::paper2())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                image(thumb_src.clone())
                                    .w(px(sz))
                                    .h(px(sz))
                                    .object_fit(ResizeMode::Cover)
                                    .on_error(move |_: &str| img_broken.set(true)),
                            )
                    },
                ));
            }
            row
        };

        // Full-card Quiet Precision container (NO left accent bar!)
        let mut card = view()
            .test_id(&format!("link-preview-card-{mid}"))
            .element_ref(&card_ref)
            .role(AccessibilityRole::Link)
            .cursor_pointer()
            .w_full()
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .hover(|st| st.bg(P::paper2()).border_color(P::line_strong()))
            .overflow_hidden()
            .on_press(move |_: &()| {
                if touch {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                }
                open_link_url(s, op_u.clone());
            })
            .child(card_body);

        if !touch {
            card = card
                .max_w(px(460.0))
                .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
                .on_context_menu(move |_: &ContextMenuEvent| {
                    s.open_link_context_menu(menu_key);
                });
            let ctx_ov = when(ctx_open, move || {
                desktop_link_context_overlay(
                    s,
                    &card_ref,
                    menu_key,
                    u_ctx.clone(),
                    Some((ck_ctx.clone(), false)),
                )
            });
            view().key("lp-expanded").w_full().child(card).child(ctx_ov)
        } else {
            card.key("lp-expanded").on_long_press(move |_: &()| {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::LinkActionSheet {
                    url: u_sheet.clone(),
                    collapse_key: Some(ck_sheet.clone()),
                    collapsed: false,
                }));
            })
        }
    }))
}

fn render_skeleton(s: ClientStore, mid: Uuid, url: &str, touch: bool) -> View {
    let h = extract_url_host(url);
    let dh = h.strip_prefix("www.").unwrap_or(&h).to_string();
    let sk_bar = |w: f32, bh: f32| view().w(px(w)).h(px(bh)).rounded(px(4.0)).bg(P::paper2());
    let body = ui_col(6.0)
        .w_full()
        .pl(px(12.0))
        .pr(px(12.0))
        .pt(px(8.0))
        .pb(px(10.0))
        .child(
            ui_row(6.0)
                .h(px(24.0))
                .child(provider_micro_badge(s, infer_link_provider(url, "")))
                .child(
                    text(dh)
                        .truncate()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::ink3()),
                ),
        )
        .child(sk_bar(210.0, 12.0))
        .child(sk_bar(150.0, 10.0));
    let mut card = view()
        .test_id(&format!("link-preview-skeleton-{mid}"))
        .w_full()
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(body);
    if !touch {
        card = card.max_w(px(460.0));
    }
    skeleton_pulse(card, s.viewport.get_untracked().reduce_motion)
}

pub fn render_message_link_previews_for_urls_ext(
    s: ClientStore,
    msg_id: Uuid,
    urls: Vec<String>,
    is_touch: bool,
    hide_empty_fallback: bool,
) -> View {
    if urls.is_empty() {
        return view();
    }
    let effect_urls = urls.clone();
    effect(move || {
        if s.link_previews_enabled.get() && s.is_live_connected() {
            for u in &effect_urls {
                crate::live_api_ext::unfurl_link(s, u.clone());
            }
        }
    });
    let slots = computed(move || {
        if !s.link_previews_enabled.get() {
            return Vec::new();
        }
        urls.iter()
            .filter_map(|u| {
                if let Some(it) = s.link_previews.watch(u.clone()) {
                    let is_empty_meta = it.is_empty_fallback();
                    if hide_empty_fallback && is_empty_meta {
                        None
                    } else {
                        Some(Slot::Loaded(it))
                    }
                } else if s.unfurl_inflight.with(|set| set.contains(u)) {
                    Some(Slot::Loading(u.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    });
    view().w_full().child(dynamic(move || {
        let sl = slots.get();
        if sl.is_empty() {
            return view().key("lp-empty");
        }
        sl.into_iter().fold(
            ui_col(6.0).key("lp-list").w_full().mt(px(6.0)),
            |c, slot| match slot {
                Slot::Loaded(it) => {
                    let k = format!("lp-loaded-{}", it.url);
                    c.child(
                        render_card(s, msg_id, (*it).clone(), is_touch, hide_empty_fallback).key(k),
                    )
                }
                Slot::Loading(u) => {
                    let k = format!("lp-loading-{u}");
                    c.child(render_skeleton(s, msg_id, &u, is_touch).key(k))
                }
            },
        )
    }))
}

pub fn render_message_link_previews_for_urls(
    s: ClientStore,
    msg_id: Uuid,
    urls: Vec<String>,
    is_touch: bool,
) -> View {
    render_message_link_previews_for_urls_ext(s, msg_id, urls, is_touch, false)
}

pub fn render_message_link_previews(
    s: ClientStore,
    msg_id: Uuid,
    body: &str,
    is_touch: bool,
) -> View {
    let urls = extract_preview_urls(body, MAX_MESSAGE_LINK_PREVIEWS);
    let hide_empty = is_standalone_single_url_message(body, &urls);
    render_message_link_previews_for_urls_ext(s, msg_id, urls, is_touch, hide_empty)
}
