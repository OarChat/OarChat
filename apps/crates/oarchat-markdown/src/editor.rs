use std::fmt::Write as _;

macro_rules! def_md_modes {
    ($($v:ident : $id:literal, $key:literal, $mac:expr, $other:expr);* $(;)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum MarkdownMode { $($v,)* }
        pub const ALL_FORMATTING_MODES: [MarkdownMode; 9] = [$(MarkdownMode::$v,)*];
        impl MarkdownMode {
            pub const fn id(self) -> &'static str { match self { $(Self::$v => $id,)* } }
            pub const fn i18n_label_key(self) -> &'static str { match self { $(Self::$v => $key,)* } }
            pub const fn shortcut_hint(self, is_macos: bool) -> Option<&'static str> {
                match self { $(Self::$v => if is_macos { $mac } else { $other },)* }
            }
            const fn bit(self) -> u16 { 1u16 << (self as u8) }
        }
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct ActiveMarkdownModes(u16);
        impl ActiveMarkdownModes {
            pub const fn empty() -> Self { Self(0) }
            pub fn insert(&mut self, m: MarkdownMode) { self.0 |= m.bit(); }
            pub const fn contains(self, m: MarkdownMode) -> bool { (self.0 & m.bit()) != 0 }
            pub const fn is_empty(self) -> bool { self.0 == 0 }
            fn add(&mut self, c: bool, m: MarkdownMode) { self.0 |= u16::from(c) * m.bit(); }
        }
    };
}

def_md_modes!(
    Bold: "bold", "bold", Some("⌘B"), Some("Ctrl+B");
    Italic: "italic", "italic", Some("⌘I"), Some("Ctrl+I");
    Strike: "strike", "strikethrough", Some("⇧⌥X"), Some("Shift+Alt+X");
    Heading: "heading", "heading", None, None;
    Link: "link", "markdownLink", Some("⌘⇧U"), Some("Ctrl+Shift+U");
    Code: "code", "markdownCode", Some("⌘E"), Some("Ctrl+E");
    Quote: "quote", "blockquote", Some("⇧⌥9"), Some("Shift+Alt+9");
    Ul: "ul", "bulletedList", Some("⇧⌥8"), Some("Shift+Alt+8");
    Ol: "ol", "numberedList", Some("⇧⌥7"), Some("Shift+Alt+7");
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyMarkdownResult {
    pub message: String,
    pub sel_start_u16: usize,
    pub sel_end_u16: usize,
}

macro_rules! ed_fns {
    ($($vis:vis fn $n:ident($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($vis fn $n($($a)*) -> $r { $b })* };
}

ed_fns! {
    fn clamp_char_boundary(text: &str, byte_off: usize) -> usize => {
        let mut idx = byte_off.min(text.len());
        while idx > 0 && !text.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    };
    pub fn byte_to_utf16_offset(text: &str, byte_off: usize) -> usize => {
        let idx = clamp_char_boundary(text, byte_off);
        text[..idx].encode_utf16().count()
    };
    fn res_bytes(message: String, bs: usize, be: usize) -> ApplyMarkdownResult => {
        let bs = clamp_char_boundary(&message, bs);
        let be = clamp_char_boundary(&message, be).max(bs);
        let s16 = byte_to_utf16_offset(&message, bs);
        ApplyMarkdownResult { sel_start_u16: s16, sel_end_u16: s16 + message[bs..be].encode_utf16().count(), message }
    };
    fn splice(pre: &str, mid: &str, suf: &str) -> ApplyMarkdownResult => res_bytes(format!("{pre}{mid}{suf}"), pre.len(), pre.len() + mid.len());
    fn wrap_with(pre: &str, o: &str, sel: &str, c: &str, suf: &str) -> ApplyMarkdownResult => res_bytes(format!("{pre}{o}{sel}{c}{suf}"), pre.len() + o.len(), pre.len() + o.len() + sel.len());
    fn norm_sel(t: &str, a: usize, b: usize) -> (usize, usize) => (utf16_to_byte_offset(t, a.min(b)).min(t.len()), utf16_to_byte_offset(t, a.max(b)).min(t.len()));
    fn line_bounds(msg: &str, s: usize, e: usize) -> (usize, usize) => (msg[..s].rfind('\n').map_or(0, |i| i + 1), msg[e..].find('\n').map_or(msg.len(), |i| e + i));
    fn toggle_pfx(msg: &str, s: usize, e: usize, p: &str) -> ApplyMarkdownResult => toggle_lines(msg, s, e, |l| l.strip_prefix(p).map(|r| (p.len(), r)), |_, o| o.push_str(p));
    fn strip_ol(l: &str) -> Option<(usize, &str)> => { let n = l.bytes().take_while(u8::is_ascii_digit).count(); (n > 0).then(|| l[n..].strip_prefix(". ").map(|r| (n + 2, r))).flatten() };
    fn unclosed_fence(s: &str) -> bool => s.split('\n').filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1;
    pub fn is_within_unclosed_code_block(msg: &str, caret_u16: usize) -> bool => unclosed_fence(&msg[..utf16_to_byte_offset(msg, caret_u16)]);
    pub fn close_unclosed_code_block_if_needed(msg: &str) -> String => if unclosed_fence(msg) { format!("{msg}{}```", ["\n", ""][msg.ends_with('\n') as usize]) } else { msg.to_string() };
    pub fn insert_text_at_selection(t: &str, s16: usize, e16: usize, ins: &str, end0: bool) -> ApplyMarkdownResult => {
        let (mut s, mut e) = norm_sel(t, s16, e16);
        if end0 && s == 0 && e == 0 && !t.is_empty() { (s, e) = (t.len(), t.len()); }
        res_bytes(format!("{}{ins}{}", &t[..s], &t[e..]), s + ins.len(), s + ins.len())
    };
    pub fn apply_code_fence(msg: &str, s16: usize, e16: usize) -> ApplyMarkdownResult => {
        let (mut s, mut e) = norm_sel(msg, s16, e16);
        if s == 0 && e == 0 && !msg.is_empty() { (s, e) = (msg.len(), msg.len()); }
        apply_fence(msg, s, e)
    };
}

pub fn utf16_to_byte_offset(text: &str, u16_off: usize) -> usize {
    let mut seen = 0usize;
    for (idx, ch) in text.char_indices() {
        if seen >= u16_off {
            return idx;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

fn trim_sp(msg: &str, mut s: usize, mut e: usize) -> (usize, usize) {
    while s < e && msg.as_bytes()[e - 1] == b' ' {
        e -= 1;
    }
    while s < e && msg.as_bytes()[s] == b' ' {
        s += 1;
    }
    (s, e)
}

pub fn apply_markdown(
    msg: &str,
    s16: usize,
    e16: usize,
    mode: MarkdownMode,
) -> ApplyMarkdownResult {
    let (s, e) = norm_sel(msg, s16, e16);
    match mode {
        MarkdownMode::Bold => apply_bi(msg, s, e, true),
        MarkdownMode::Italic => apply_bi(msg, s, e, false),
        MarkdownMode::Strike => apply_inline(msg, s, e, "~~"),
        MarkdownMode::Heading => toggle_pfx(msg, s, e, "### "),
        MarkdownMode::Quote => toggle_pfx(msg, s, e, "> "),
        MarkdownMode::Ul => toggle_pfx(msg, s, e, "- "),
        MarkdownMode::Ol => toggle_lines(msg, s, e, strip_ol, |i, o| {
            let _ = write!(o, "{}. ", i + 1);
        }),
        MarkdownMode::Code if msg[s..e].contains('\n') => apply_fence(msg, s, e),
        MarkdownMode::Code => apply_inline(msg, s, e, "`"),
        MarkdownMode::Link => {
            let (pre, sel, suf) = (&msg[..s], &msg[s..e], &msg[e..]);
            let (bs, be) = if sel.is_empty() {
                (pre.len() + 1, pre.len() + 1)
            } else {
                (pre.len() + sel.len() + 3, pre.len() + sel.len() + 6)
            };
            res_bytes(format!("{pre}[{sel}](url){suf}"), bs, be)
        }
    }
}

fn apply_fence(msg: &str, s: usize, e: usize) -> ApplyMarkdownResult {
    let (pre, sel, suf) = (&msg[..s], &msg[s..e], &msg[e..]);
    if let (Some(p), Some(su)) = (pre.strip_suffix("```\n"), suf.strip_prefix("\n```")) {
        return splice(p, sel, su);
    }
    let o = ["```\n", "\n```\n"][(!pre.is_empty() && !pre.ends_with('\n')) as usize];
    let c = ["\n```", "\n```\n"][(!suf.is_empty() && !suf.starts_with('\n')) as usize];
    wrap_with(pre, o, sel, c, suf)
}

fn apply_inline(msg: &str, s: usize, e: usize, d: &str) -> ApplyMarkdownResult {
    if let (Some(p), Some(su)) = (msg[..s].strip_suffix(d), msg[e..].strip_prefix(d)) {
        return splice(p, &msg[s..e], su);
    }
    let (ns, ne) = trim_sp(msg, s, e);
    let (pre, sel, suf) = (&msg[..ns], &msg[ns..ne], &msg[ne..]);
    if let (Some(p), Some(su)) = (pre.strip_suffix(d), suf.strip_prefix(d)) {
        return splice(p, sel, su);
    }
    if sel.len() >= d.len() * 2 && sel.starts_with(d) && sel.ends_with(d) {
        let inner = &sel[d.len()..sel.len() - d.len()];
        if !inner.contains(d) {
            return splice(pre, inner, suf);
        }
    }
    wrap_with(pre, d, sel, d, suf)
}

fn apply_bi(msg: &str, s: usize, e: usize, bold: bool) -> ApplyMarkdownResult {
    let d = ["*", "**"][bold as usize];
    let ok = |p: &str, su: &str| {
        (p.ends_with("***") && su.starts_with("***"))
            || (p.ends_with(d)
                && su.starts_with(d)
                && (bold || !p.ends_with("**") || !su.starts_with("**")))
    };
    if ok(&msg[..s], &msg[e..]) {
        return splice(&msg[..s - d.len()], &msg[s..e], &msg[e + d.len()..]);
    }
    let (ns, ne) = trim_sp(msg, s, e);
    let (pre, sel, suf) = (&msg[..ns], &msg[ns..ne], &msg[ne..]);
    if ok(pre, suf) {
        return splice(&msg[..ns - d.len()], sel, &msg[ne + d.len()..]);
    }
    if !sel.is_empty() {
        let l = sel.bytes().take_while(|&b| b == b'*').count();
        let r = sel.bytes().rev().take_while(|&b| b == b'*').count();
        let (n, all) = (sel.len(), l == sel.len());
        let both = n >= 6 && (all || (l >= 3 && r >= 3 && !sel[3..n - 3].contains('*')));
        let bo = !both
            && ((all && n == 4)
                || (!all && n >= 4 && l >= 2 && r >= 2 && !sel[2..n - 2].contains("**")));
        let io = !both
            && !bo
            && ((all && n == 2)
                || (!all
                    && n >= 2
                    && l % 2 == 1
                    && r % 2 == 1
                    && single_stars(&sel[1..n - 1]) == 0));
        if both || (bold && bo) || (!bold && io) {
            return splice(pre, &sel[d.len()..n - d.len()], suf);
        }
    }
    wrap_with(pre, d, sel, d, suf)
}

fn toggle_lines<'a>(
    msg: &'a str,
    s: usize,
    e: usize,
    strip: impl Fn(&'a str) -> Option<(usize, &'a str)>,
    add: impl Fn(usize, &mut String),
) -> ApplyMarkdownResult {
    let (ls, le) = line_bounds(msg, s, e);
    let (blk, rem) = (
        &msg[ls..le],
        msg[ls..le].split('\n').all(|l| strip(l).is_some()),
    );
    let (mut out, mut dp, mut dt, mut cur) =
        (String::with_capacity(msg.len() + 32), 0usize, 0usize, ls);
    out.push_str(&msg[..ls]);
    for (idx, line) in blk.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
            cur += 1;
        }
        if rem {
            let (pl, rest) = strip(line).unwrap_or((0, line));
            out.push_str(rest);
            if cur <= s {
                dp += pl.min(s - cur);
            }
            if cur <= e {
                dt += pl.min(e - cur);
            }
        } else {
            let b0 = out.len();
            add(idx, &mut out);
            let pl = out.len() - b0;
            out.push_str(line);
            if cur <= s {
                dp += pl;
            }
            if cur <= e {
                dt += pl;
            }
        }
        cur += line.len();
    }
    out.push_str(&msg[le..]);
    let ns = (if rem {
        s.saturating_sub(dp).max(ls)
    } else {
        s + dp
    })
    .min(out.len());
    let ne = (if rem {
        e.saturating_sub(dt).max(ns)
    } else {
        e + dt
    })
    .min(out.len());
    res_bytes(out, ns, ne)
}

pub fn detect_active_markdown_modes(msg: &str, s16: usize, e16: usize) -> ActiveMarkdownModes {
    let mut m = ActiveMarkdownModes::empty();
    if msg.is_empty() {
        return m;
    }
    let (s, e) = norm_sel(msg, s16, e16);
    if unclosed_fence(&msg[..s]) {
        m.insert(MarkdownMode::Code);
        return m;
    }
    let (ls, le) = line_bounds(msg, s, e);
    let tr = msg[ls..le].trim_start();
    let h = tr.bytes().take_while(|&b| b == b'#').count();
    m.add(
        (1..=6).contains(&h) && tr.as_bytes().get(h) == Some(&b' '),
        MarkdownMode::Heading,
    );
    m.add(tr.starts_with("> "), MarkdownMode::Quote);
    m.add(
        ["- ", "* ", "+ "].iter().any(|p| tr.starts_with(p)),
        MarkdownMode::Ul,
    );
    m.add(strip_ol(tr).is_some(), MarkdownMode::Ol);

    let (pre, sel, suf) = (&msg[ls..s], &msg[s..e], &msg[e..le]);
    let wrap = |d: &str| {
        (pre.ends_with(d) && suf.starts_with(d))
            || (sel.len() >= d.len() * 2 && sel.starts_with(d) && sel.ends_with(d))
    };
    let pair = |d: &str| pre.matches(d).count() % 2 == 1 && suf.matches(d).count() >= 1;
    let (b3, it_star) = (
        wrap("***"),
        single_stars(pre) % 2 == 1 && single_stars(suf) >= 1,
    );
    m.add(b3 || wrap("**") || pair("**"), MarkdownMode::Bold);
    m.add(
        b3 || (wrap("*") && !wrap("**")) || it_star,
        MarkdownMode::Italic,
    );
    m.add(wrap("~~") || pair("~~"), MarkdownMode::Strike);
    m.add(wrap("`") || pair("`"), MarkdownMode::Code);
    let link = pre.rfind('[').is_some_and(|o| !pre[o..].contains(']'))
        && suf.find("](").is_some_and(|c| suf[c + 2..].contains(')'));
    m.add(link, MarkdownMode::Link);
    m
}

fn single_stars(s: &str) -> usize {
    let (b, mut i, mut n) = (s.as_bytes(), 0usize, 0usize);
    while i < b.len() {
        let st = i;
        while i < b.len() && b[i] == b'*' {
            i += 1;
        }
        (n, i) = (n + (i - st) % 2, i + usize::from(i == st));
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_to_utf16_offset_clamps_mid_multibyte_char_safely() {
        let s = "a🚀中b"; // 'a' (1B,1u16), '🚀' (4B,2u16), '中' (3B,1u16), 'b' (1B,1u16)
        assert_eq!(byte_to_utf16_offset(s, 0), 0);
        assert_eq!(byte_to_utf16_offset(s, 1), 1);
        // Inside '🚀' (bytes 2, 3, 4) -> clamps back to byte 1 (1 UTF-16 code unit)
        assert_eq!(byte_to_utf16_offset(s, 2), 1);
        assert_eq!(byte_to_utf16_offset(s, 3), 1);
        assert_eq!(byte_to_utf16_offset(s, 4), 1);
        assert_eq!(byte_to_utf16_offset(s, 5), 3);
        // Inside '中' (bytes 6, 7) -> clamps back to byte 5 (3 UTF-16 code units)
        assert_eq!(byte_to_utf16_offset(s, 6), 3);
        assert_eq!(byte_to_utf16_offset(s, 7), 3);
        assert_eq!(byte_to_utf16_offset(s, 8), 4);
        assert_eq!(byte_to_utf16_offset(s, 999), 5);
    }

    #[test]
    fn toggle_lines_unformat_selection_inside_prefix_never_panics_on_multibyte_text() {
        // F-a2f6376d78: unformatting quoted multibyte lines with selection ending at or inside
        // the next line's stripped prefix must map cleanly without slicing mid-codepoint.
        let quoted = "> 中\n> b";
        let line2_start_u16 = "> 中\n".encode_utf16().count();
        for end_u16 in [line2_start_u16, line2_start_u16 + 1, line2_start_u16 + 2] {
            let res = apply_markdown(quoted, 0, end_u16, MarkdownMode::Quote);
            assert_eq!(res.message, "中\nb");
            assert_eq!(res.sel_start_u16, 0);
            assert_eq!(res.sel_end_u16, "中\n".encode_utf16().count());
        }

        let headed = "### 🚀\n### title";
        let h_line2_u16 = "### 🚀\n".encode_utf16().count();
        for delta in 0..=4 {
            let res = apply_markdown(headed, 1, h_line2_u16 + delta, MarkdownMode::Heading);
            assert_eq!(res.message, "🚀\ntitle");
            assert_eq!(res.sel_start_u16, 0);
            assert_eq!(res.sel_end_u16, "🚀\n".encode_utf16().count());
        }
    }
}
