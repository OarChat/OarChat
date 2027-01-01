pub mod editor;
pub mod emoji;
pub mod rich;

pub use editor::{
    ALL_FORMATTING_MODES, ActiveMarkdownModes, ApplyMarkdownResult, MarkdownMode, apply_code_fence,
    apply_markdown, byte_to_utf16_offset, close_unclosed_code_block_if_needed,
    detect_active_markdown_modes, insert_text_at_selection, is_within_unclosed_code_block,
    utf16_to_byte_offset,
};
pub use emoji::{JumboEmojiMetrics, K_MAX_JUMBO_EMOJI_COUNT, analyze_jumbo_emoji};
pub use rich::{
    CalloutKind, SmartLinkChip, SmartLinkKind, detect_smart_link_chip, escape_csv_cell,
    format_latex_display, inline_nodes_to_plain_text, is_csv_ignorable_unicode_char,
    should_suggest_code_attachment, suggest_code_filename, table_to_csv, table_to_markdown,
    toggle_task_checkbox, tsv_or_csv_to_markdown_table, unescape_bare_url_escapes,
    unescape_wysiwyg_extensions,
};

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd,
};
use serde::{Deserialize, Serialize};

macro_rules! md_items {
    ($($vis:vis fn $n:ident $(<$lt:lifetime>)? ($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => { $($vis fn $n $(<$lt>)? ($($a)*) $(-> $r)? { $b })* };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InlineNode {
    Text(String),
    Code(String),
    Math(String),
    Strong(Vec<InlineNode>),
    Emphasis(Vec<InlineNode>),
    Strikethrough(Vec<InlineNode>),
    Spoiler(Vec<InlineNode>),
    Link { url: String, label: Vec<InlineNode> },
    SoftBreak,
    HardBreak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableData {
    pub alignments: Vec<TableAlignment>,
    pub headers: Vec<Vec<InlineNode>>,
    pub rows: Vec<Vec<Vec<InlineNode>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<MarkdownBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkdownBlock {
    Paragraph(Vec<InlineNode>),
    Heading {
        level: u8,
        inlines: Vec<InlineNode>,
    },
    CodeCard {
        language: Option<String>,
        code: String,
        line_count: usize,
        show_line_numbers: bool,
    },
    BlockQuote(Vec<MarkdownBlock>),
    Callout {
        kind: CalloutKind,
        title: Option<String>,
        blocks: Vec<MarkdownBlock>,
    },
    Details {
        summary: String,
        blocks: Vec<MarkdownBlock>,
    },
    MathBlock(String),
    List {
        ordered_start: Option<u64>,
        items: Vec<ListItem>,
    },
    Table(TableData),
    ThematicBreak,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMessageContent {
    pub jumbo_emoji: Option<JumboEmojiMetrics>,
    pub blocks: Vec<MarkdownBlock>,
}

enum BCont {
    Root(Vec<MarkdownBlock>),
    Quote(Option<CalloutKind>, Vec<MarkdownBlock>),
    Details(String, Vec<MarkdownBlock>, String),
    List(Option<u64>, Vec<ListItem>),
    Item(Option<bool>, Vec<MarkdownBlock>),
    Table(TableData),
}
enum ICont {
    Para(Vec<InlineNode>, bool),
    Head(u8, Vec<InlineNode>),
    Cell(Vec<InlineNode>),
    Wrap(fn(Vec<InlineNode>) -> InlineNode, Vec<InlineNode>),
    Link(String, Vec<InlineNode>),
}

pub(crate) const MAX_DETAILS_NESTING_DEPTH: usize = 8;
pub(crate) const MAX_DETAILS_SUBPARSES: usize = 128;
pub const MAX_MARKDOWN_BLOCK_NESTING: usize = 24;
pub const MAX_MARKDOWN_INLINE_NESTING: usize = 24;

md_items! {
    fn strip_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> => s.as_bytes().get(..p.len())?.eq_ignore_ascii_case(p.as_bytes()).then(|| &s[p.len()..]);
    pub fn normalize_markdown_link(raw: &str) -> Option<String> => {
        let t = raw.trim_matches(' ');
        if t.is_empty() { return None; }
        let c = if strip_ci(t, "www.").is_some() {
            let auth = t.split(['/', '?', '#']).next().unwrap_or("");
            if !auth.contains('@') && is_valid_http_authority(auth) {
                format!("https://{t}")
            } else {
                return None;
            }
        } else {
            t.to_string()
        };
        is_safe_link_url(&c).then_some(c)
    };
    fn ensure_inl(st: &mut Vec<ICont>) => if st.is_empty() { st.push(ICont::Para(Vec::new(), true)); };
    fn post_inlines(v: Vec<InlineNode>) -> Vec<InlineNode> => autolink(rich::split_inline_spoilers(v));
    fn flush_imp(ist: &mut Vec<ICont>, bst: &mut [BCont]) => if matches!(ist.last(), Some(ICont::Para(_, true))) && let Some(ICont::Para(v, _)) = ist.pop() && !v.is_empty() { push_blk(bst, MarkdownBlock::Paragraph(post_inlines(v))); };
    fn push_blk(st: &mut [BCont], b: MarkdownBlock) => match st.last_mut() {
        Some(BCont::Root(v) | BCont::Quote(_, v) | BCont::Details(_, v, _) | BCont::Item(_, v)) => v.push(b),
        Some(BCont::List(_, items)) => items.push(ListItem { checked: None, blocks: vec![b] }),
        _ => {}
    };
    fn push_inl(st: &mut [ICont], n: InlineNode) => if let Some(ICont::Para(v, _) | ICont::Head(_, v) | ICont::Cell(v) | ICont::Wrap(_, v) | ICont::Link(_, v)) = st.last_mut() {
        if let (Some(InlineNode::Text(prev)), InlineNode::Text(next)) = (v.last_mut(), &n) {
            prev.push_str(next);
        } else {
            v.push(n);
        }
    };
    fn map_align(a: Alignment) -> TableAlignment => match a { Alignment::None => TableAlignment::None, Alignment::Left => TableAlignment::Left, Alignment::Center => TableAlignment::Center, Alignment::Right => TableAlignment::Right };
    fn map_callout(k: BlockQuoteKind) -> CalloutKind => match k {
        BlockQuoteKind::Note => CalloutKind::Note,
        BlockQuoteKind::Tip => CalloutKind::Tip,
        BlockQuoteKind::Important => CalloutKind::Important,
        BlockQuoteKind::Warning => CalloutKind::Warning,
        BlockQuoteKind::Caution => CalloutKind::Caution,
    };
    fn is_blk_ev(ev: &Event<'_>) -> bool => matches!(ev, Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::Table(_)) | Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::Table) | Event::Rule);
    fn is_inl_ev(ev: &Event<'_>, code: bool) -> bool => matches!(ev, Event::Start(Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. }) | Event::Code(_) | Event::InlineMath(_)) || (!code && matches!(ev, Event::Text(_) | Event::InlineHtml(_) | Event::Html(_)));
    fn mk_code_or_details(info: Option<String>, mut code: String, depth: usize, budget: &mut usize, outer_protected: &[(String, String)]) -> MarkdownBlock => {
        code.truncate(code.trim_end_matches('\n').len());
        if let Some(ref raw_info) = info {
            let trimmed = raw_info.trim();
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            let head = parts.next().unwrap_or("");
            if (head.eq_ignore_ascii_case("spoiler") || head.eq_ignore_ascii_case("details"))
                && depth < MAX_DETAILS_NESTING_DEPTH
                && *budget > 0
            {
                *budget -= 1;
                let summary = parts.next().map(str::trim).unwrap_or("").to_string();
                let blocks = parse_message_with_depth(&code, depth + 1, budget, outer_protected).blocks;
                return MarkdownBlock::Details { summary, blocks };
            }
            if head.eq_ignore_ascii_case("math") || head.eq_ignore_ascii_case("latex") {
                return MarkdownBlock::MathBlock(code);
            }
        }
        let language = info
            .as_deref()
            .and_then(|i| i.split_whitespace().next())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let line_count = if code.is_empty() { 0 } else { code.lines().count() };
        MarkdownBlock::CodeCard { language, code, line_count, show_line_numbers: line_count >= 3 }
    };
    fn commit_row(bst: &mut [BCont], cells: &mut Vec<Vec<InlineNode>>, head: bool) => {
        let c = std::mem::take(cells);
        if !c.is_empty() && let Some(BCont::Table(td)) = bst.last_mut() { if head { td.headers = c; } else { td.rows.push(c); } }
    };
    fn pop_para(ist: &mut Vec<ICont>, bst: &mut [BCont]) => if let Some(ICont::Para(v, _)) = ist.pop() && !v.is_empty() { push_blk(bst, MarkdownBlock::Paragraph(post_inlines(v))); };
    fn pop_head(ist: &mut Vec<ICont>, bst: &mut [BCont]) => if let Some(ICont::Head(level, v)) = ist.pop() { push_blk(bst, MarkdownBlock::Heading { level, inlines: post_inlines(v) }); };
    fn pop_cell(ist: &mut Vec<ICont>, cells: &mut Vec<Vec<InlineNode>>) => if let Some(ICont::Cell(v)) = ist.pop() { cells.push(post_inlines(v)); };
    fn pop_wrap(ist: &mut Vec<ICont>) => if let Some(ICont::Wrap(f, v)) = ist.pop() { push_inl(ist, f(v)); };
    fn pop_link(ist: &mut Vec<ICont>, protected: &[(String, String)]) => if let Some(ICont::Link(u, v)) = ist.pop() {
        let restored: std::borrow::Cow<'_, str> = if protected.is_empty() || !u.contains(URL_SENTINEL_START) {
            std::borrow::Cow::Borrowed(u.as_str())
        } else {
            std::borrow::Cow::Owned(restore_protected_urls_plain(&u, protected))
        };
        if let Some(url) = normalize_markdown_link(restored.as_ref()) { push_inl(ist, InlineNode::Link { url, label: v }); } else { for n in v { push_inl(ist, n); } }
    };
    fn mark_task(bst: &mut [BCont], ist: &mut Vec<ICont>, c: bool) => if let Some(BCont::Item(slot, _)) = bst.last_mut() { *slot = Some(c); } else { ensure_inl(ist); push_inl(ist, InlineNode::Text(["[ ] ", "[x] "][c as usize].into())); };
    fn code_info(k: CodeBlockKind<'_>) -> Option<String> => if let CodeBlockKind::Fenced(i) = k { let t = i.trim(); (!t.is_empty()).then(|| t.to_string()) } else { None };
    fn mk_tbl(a: Vec<Alignment>) -> BCont => BCont::Table(TableData { alignments: a.into_iter().map(map_align).collect(), headers: Vec::new(), rows: Vec::new() });
    pub(crate) fn is_cjk_ideograph(c: char) -> bool => ('\u{2E80}'..='\u{9FFF}').contains(&c) || ('\u{F900}'..='\u{FAFF}').contains(&c);
    pub(crate) fn is_cjk_punct(c: char) -> bool => ('\u{3000}'..='\u{303F}').contains(&c) || ('\u{FE30}'..='\u{FE4F}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c);
    pub(crate) fn url_bound(c: char) -> bool => c.is_whitespace() || "([{\"'<".contains(c) || is_cjk_ideograph(c) || is_cjk_punct(c) || is_bare_url_stop_char(c);
    pub(crate) fn url_ch(c: char) -> bool => !is_forbidden_url_char(c) && !matches!(c, '<' | '>' | '"' | '\'' | '`' | '|' | '\\' | '^' | '{' | '}') && !is_cjk_punct(c) && !is_bare_url_stop_char(c);
    fn url_pfx_len(rb: &[u8]) -> usize => [(b"https://" as &[u8], 8), (b"http://", 7), (b"www.", 4)].into_iter().find_map(|(p, n)| rb.get(..n)?.eq_ignore_ascii_case(p).then_some(n)).unwrap_or(0);
    pub fn parse_message_chunk(inputs: &[(String, String)], cur: usize, sz: usize) -> (Vec<(String, ParsedMessageContent)>, usize) => {
        let s = cur.min(inputs.len());
        let e = s.saturating_add(sz.max(1)).min(inputs.len());
        (inputs[s..e].iter().map(|(id, b)| (id.clone(), parse_message(b))).collect(), e)
    };
}

#[inline]
pub(crate) fn contains_url_hint_ci(s: &str) -> bool {
    if s.contains("://") {
        return true;
    }
    let b = s.as_bytes();
    b.len() >= 4 && b.windows(4).any(|w| w.eq_ignore_ascii_case(b"www."))
}

#[inline]
pub(crate) fn is_bare_url_escape_byte(b: u8) -> bool {
    matches!(b, b'&' | b'_' | b'~' | b'*' | b'[' | b']' | b'!' | b'$')
}

#[inline]
pub(crate) fn is_forbidden_url_char(c: char) -> bool {
    c.is_control()
        || c.is_whitespace()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

#[inline]
pub(crate) fn is_bare_url_stop_char(c: char) -> bool {
    matches!(
        c,
        '\u{00A9}'
            | '\u{00AB}'
            | '\u{00AE}'
            | '\u{00BB}'
            | '\u{200B}'..='\u{200D}'
            | '\u{2013}'..='\u{2015}'
            | '\u{2018}'..='\u{201F}'
            | '\u{2026}'
            | '\u{2039}'..='\u{203A}'
            | '\u{203C}'
            | '\u{2049}'
            | '\u{20E3}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2194}'..='\u{2199}'
            | '\u{21A9}'..='\u{21AA}'
            | '\u{231A}'..='\u{231B}'
            | '\u{2328}'
            | '\u{23CF}'
            | '\u{23E9}'..='\u{23F3}'
            | '\u{23F8}'..='\u{23FA}'
            | '\u{24C2}'
            | '\u{25AA}'..='\u{25AB}'
            | '\u{25B6}'
            | '\u{25C0}'
            | '\u{25FB}'..='\u{25FE}'
            | '\u{2600}'..='\u{27BF}'
            | '\u{2934}'..='\u{2935}'
            | '\u{2B05}'..='\u{2B07}'
            | '\u{2B1B}'..='\u{2B1C}'
            | '\u{2B50}'
            | '\u{2B55}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{FE0E}'..='\u{FE0F}'
            | '\u{1F000}'..='\u{1FAFF}'
    )
}

fn is_valid_port(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0)
}

fn split_http_authority_host_port(auth: &str) -> Option<(&str, Option<&str>)> {
    if auth.is_empty() || auth.contains('\\') {
        return None;
    }
    let host_port = match auth.rsplit_once('@') {
        Some((userinfo, hp)) if !userinfo.is_empty() && !hp.is_empty() => hp,
        Some(_) => return None,
        None => auth,
    };
    if let Some(rest) = host_port.strip_prefix('[') {
        let (ip, after) = rest.split_once(']')?;
        if ip.is_empty()
            || !ip.contains(':')
            || !ip
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let port = if after.is_empty() {
            None
        } else {
            let p = after.strip_prefix(':')?;
            if !is_valid_port(p) {
                return None;
            }
            Some(p)
        };
        return Some((&host_port[..ip.len() + 2], port));
    }
    let (host, port) = match host_port.split_once(':') {
        Some((h, p)) => {
            if !is_valid_port(p) {
                return None;
            }
            (h, Some(p))
        }
        None => (host_port, None),
    };
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.chars().any(|c| {
            matches!(
                c,
                '<' | '>' | '"' | '\'' | '`' | '[' | ']' | '{' | '}' | '|' | '\\' | '^'
            )
        })
    {
        return None;
    }
    Some((host, port))
}

fn is_valid_http_authority(auth: &str) -> bool {
    split_http_authority_host_port(auth).is_some()
}

fn is_valid_bare_url_authority(auth: &str, is_www: bool) -> bool {
    if is_www && auth.contains('@') {
        return false;
    }
    let Some((host, _port)) = split_http_authority_host_port(auth) else {
        return false;
    };
    if host.starts_with('[') {
        return !is_www;
    }
    if is_www {
        return host.len() > 4 && host.contains('.');
    }
    host.contains('.') || host.eq_ignore_ascii_case("localhost")
}

fn bare_url_authority(u: &str, plen: usize) -> Option<&str> {
    if u.len() <= plen {
        return None;
    }
    let rest = if plen == 4 { u } else { &u[plen..] };
    Some(rest.split(['/', '?', '#']).next().unwrap_or(""))
}

pub fn is_safe_link_url(raw: &str) -> bool {
    let t = raw.trim_matches(' ');
    if t.is_empty() || t.chars().any(is_forbidden_url_char) {
        return false;
    }
    if let Some(r) = strip_ci(t, "https://").or_else(|| strip_ci(t, "http://")) {
        let a = r.split(['/', '?', '#']).next().unwrap_or("");
        return is_valid_http_authority(a);
    }
    if let Some(r) = strip_ci(t, "mailto:") {
        return !r.is_empty();
    }
    let Some(r) = strip_ci(t, "oarchat://") else {
        return false;
    };
    if r.is_empty() || r.contains('\\') || r.contains("..") {
        return false;
    }
    let h = r
        .trim_start_matches('/')
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    ["invite", "verify", "reset", "oauth", "magic-link", "sso"]
        .iter()
        .any(|k| h.eq_ignore_ascii_case(k))
}

fn flush_details_html_buf(
    bst: &mut [BCont],
    depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) {
    if let Some(BCont::Details(_, blocks, html_buf)) = bst.last_mut()
        && !html_buf.is_empty()
    {
        let raw_buf = std::mem::take(html_buf);
        let trimmed = raw_buf.trim();
        if !trimmed.is_empty() {
            if depth < MAX_DETAILS_NESTING_DEPTH && *budget > 0 {
                *budget -= 1;
                blocks.extend(
                    parse_message_with_depth(trimmed, depth + 1, budget, outer_protected).blocks,
                );
            } else {
                blocks.push(MarkdownBlock::Paragraph(vec![InlineNode::Text(
                    trimmed.to_string(),
                )]));
            }
        }
    }
}

pub(crate) fn has_html_tag_prefix(lower: &str, tag: &str) -> bool {
    lower
        .strip_prefix(tag)
        .is_some_and(|rest| rest.starts_with('>') || rest.starts_with(char::is_whitespace))
}

/// Extracts a `<summary>...</summary>` element ONLY when `span_raw` (after
/// trimming leading whitespace) immediately starts with `<summary`. This
/// prevents an outer `<details>` without its own `<summary>` from stealing a
/// nested `<details>`'s `<summary>` and dropping content between them.
pub(crate) fn extract_leading_summary(span_raw: &str, span_lower: &str) -> Option<(String, usize)> {
    debug_assert_eq!(span_raw.len(), span_lower.len());
    let lead = span_raw.len() - span_raw.trim_start().len();
    let lower_trimmed = &span_lower[lead..];
    if !has_html_tag_prefix(lower_trimmed, "<summary") {
        return None;
    }
    let s_open_end = span_raw[lead..].find('>')?;
    if span_raw[lead + 1..lead + s_open_end].contains('<') {
        return None;
    }
    let content_start = lead + s_open_end + 1;
    let s_close = span_lower[content_start..].find("</summary>")?;
    let summary = span_raw[content_start..content_start + s_close]
        .trim()
        .to_string();
    let body_start_rel = content_start + s_close + "</summary>".len();
    Some((summary, body_start_rel))
}

fn find_html_tag(lower: &str, tag: &str) -> Option<usize> {
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find(tag) {
        let abs = from + pos;
        if has_html_tag_prefix(&lower[abs..], tag) {
            return Some(abs);
        }
        from = abs + tag.len();
    }
    None
}

/// Finds the byte offset of the `</details>` closing tag that balances nested
/// `<details...>` tags starting from `nested = 0` inside `lower` (ASCII-lowercased slice).
/// Scans left-to-right over `'<'` bytes in strict O(N) time.
pub(crate) fn find_matching_details_close(lower: &str) -> Option<usize> {
    const OPEN: &str = "<details";
    const CLOSE: &str = "</details>";
    let mut nested = 0usize;
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find('<') {
        let abs = pos + rel;
        let tail = &lower[abs..];
        if has_html_tag_prefix(tail, OPEN) {
            nested += 1;
            pos = abs + OPEN.len();
        } else if tail.starts_with(CLOSE) {
            if nested == 0 {
                return Some(abs);
            }
            nested -= 1;
            pos = abs + CLOSE.len();
        } else {
            pos = abs + 1;
        }
    }
    None
}

fn pop_blk(
    st: &mut Vec<BCont>,
    depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) {
    if matches!(st.last(), Some(BCont::Root(_)) | None) {
        return;
    }
    let stack_det = st
        .iter()
        .filter(|b| matches!(b, BCont::Details(_, _, _)))
        .count();
    flush_details_html_buf(
        st,
        depth.saturating_add(stack_det.saturating_sub(1)),
        budget,
        outer_protected,
    );
    match st.pop() {
        Some(BCont::Quote(Some(kind), blocks)) => {
            push_blk(
                st,
                MarkdownBlock::Callout {
                    kind,
                    title: None,
                    blocks,
                },
            );
        }
        Some(BCont::Quote(None, v)) => match rich::extract_obsidian_callout(v) {
            Ok((kind, title, blocks)) => {
                push_blk(
                    st,
                    MarkdownBlock::Callout {
                        kind,
                        title,
                        blocks,
                    },
                );
            }
            Err(blocks) => push_blk(st, MarkdownBlock::BlockQuote(blocks)),
        },
        Some(BCont::Details(summary, blocks, _)) => {
            push_blk(st, MarkdownBlock::Details { summary, blocks });
        }
        Some(BCont::List(ordered_start, items)) => push_blk(
            st,
            MarkdownBlock::List {
                ordered_start,
                items,
            },
        ),
        Some(BCont::Item(checked, blocks)) => {
            if let Some(BCont::List(_, items)) = st.last_mut() {
                items.push(ListItem { checked, blocks });
            } else {
                for b in blocks {
                    push_blk(st, b);
                }
            }
        }
        Some(BCont::Table(td)) if !td.headers.is_empty() || !td.rows.is_empty() => {
            push_blk(st, MarkdownBlock::Table(td))
        }
        _ => {}
    }
}

fn matches_tag_end(cont: &BCont, tag_end: TagEnd) -> bool {
    matches!(
        (cont, tag_end),
        (BCont::Quote(_, _), TagEnd::BlockQuote(_))
            | (BCont::List(_, _), TagEnd::List(_))
            | (BCont::Item(_, _), TagEnd::Item)
            | (BCont::Table(_), TagEnd::Table)
    )
}

fn pop_blk_for(
    tag_end: TagEnd,
    st: &mut Vec<BCont>,
    depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) {
    // Automatically unwind and close any unclosed `<details>` containers sitting
    // above the closing Markdown container so `bst` stays synchronized with
    // `pulldown-cmark`'s balanced `Start`/`End` block events.
    while matches!(st.last(), Some(BCont::Details(_, _, _))) {
        pop_blk(st, depth, budget, outer_protected);
    }
    if st.last().is_some_and(|c| matches_tag_end(c, tag_end)) {
        pop_blk(st, depth, budget, outer_protected);
    }
}

fn parse_subslice_bounded(
    slice: &str,
    next_depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) -> Vec<MarkdownBlock> {
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if next_depth <= MAX_DETAILS_NESTING_DEPTH && *budget > 0 {
        *budget -= 1;
        parse_message_with_depth(trimmed, next_depth, budget, outer_protected).blocks
    } else {
        vec![MarkdownBlock::Paragraph(vec![InlineNode::Text(
            trimmed.to_string(),
        )])]
    }
}

/// Safely handles `<details>`, `<summary>...</summary>`, and `</details>` HTML
/// tags as structured `MarkdownBlock::Details` without executing raw HTML.
/// Iterates sibling/trailing segments in-place using a single pre-lowercased
/// scan buffer and a sibling cap so repeated sibling `<details>` blocks run in
/// bounded O(N) time and constant recursion depth (M40).
#[allow(clippy::too_many_arguments)]
fn try_handle_details_html(
    raw: &str,
    is_block_html: bool,
    bst: &mut Vec<BCont>,
    ist: &mut Vec<ICont>,
    block_tag_pushed: &mut [bool],
    depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) -> bool {
    const MAX_DETAILS_SIBLING_BLOCKS: usize = 128;
    let raw_lower = raw.to_ascii_lowercase();
    let mut pos = 0usize;
    let mut handled_any = false;
    let mut details_seen = 0usize;

    while pos < raw.len() {
        let rest = &raw[pos..];
        let trimmed_start = rest.trim_start();
        if trimmed_start.is_empty() {
            break;
        }
        let start = pos + (rest.len() - trimmed_start.len());
        let trimmed = trimmed_start.trim_end();
        let end = start + trimmed.len();
        let lower = &raw_lower[start..end];
        let stack_det = bst
            .iter()
            .filter(|b| matches!(b, BCont::Details(_, _, _)))
            .count();
        let cur_depth = depth.saturating_add(stack_det);

        if has_html_tag_prefix(lower, "<details") && trimmed.contains('>') {
            if cur_depth >= MAX_DETAILS_NESTING_DEPTH
                || bst.len() > MAX_MARKDOWN_BLOCK_NESTING
                || details_seen >= MAX_DETAILS_SIBLING_BLOCKS
            {
                if !handled_any {
                    return false;
                }
                push_blk(
                    bst,
                    MarkdownBlock::Paragraph(vec![InlineNode::Text(trimmed.to_string())]),
                );
                return true;
            }
            handled_any = true;
            details_seen += 1;
            flush_details_html_buf(bst, cur_depth.saturating_sub(1), budget, outer_protected);
            flush_imp(ist, bst);
            if matches!(ist.last(), Some(ICont::Para(v, _)) if !v.is_empty()) {
                pop_para(ist, bst);
            }
            let Some(gt) = trimmed.find('>') else {
                break;
            };
            let after_open = start + gt + 1;
            let after_open_lower = &raw_lower[after_open..end];
            if let Some(close_rel) = find_matching_details_close(after_open_lower) {
                let close_abs = after_open + close_rel;
                let span_raw = &raw[after_open..close_abs];
                let span_lower = &raw_lower[after_open..close_abs];
                let (summary, body_start_rel) =
                    extract_leading_summary(span_raw, span_lower).unwrap_or_default();
                let inner = span_raw[body_start_rel..].trim();
                let blocks = if inner.is_empty() {
                    Vec::new()
                } else {
                    parse_subslice_bounded(inner, cur_depth + 1, budget, outer_protected)
                };
                push_blk(bst, MarkdownBlock::Details { summary, blocks });
                pos = close_abs + "</details>".len();
                continue;
            } else {
                let span_raw = &raw[after_open..end];
                let span_lower = &raw_lower[after_open..end];
                let (summary, body_start_rel) =
                    extract_leading_summary(span_raw, span_lower).unwrap_or_default();
                bst.push(BCont::Details(summary, Vec::new(), String::new()));
                let tail = span_raw[body_start_rel..].trim();
                if !tail.is_empty() {
                    for b in parse_subslice_bounded(tail, cur_depth + 1, budget, outer_protected) {
                        push_blk(bst, b);
                    }
                }
                return true;
            }
        }

        if let Some(BCont::Details(sum_slot, blocks, html_buf)) = bst.last_mut()
            && sum_slot.is_empty()
            && blocks.is_empty()
            && html_buf.trim().is_empty()
            && has_html_tag_prefix(lower, "<summary")
            && let Some((parsed_summary, after_sum_rel)) =
                extract_leading_summary(&raw[start..end], lower)
        {
            handled_any = true;
            *sum_slot = parsed_summary;
            let trailing_start = start + after_sum_rel;
            let trailing_raw = raw[trailing_start..end].trim();
            if trailing_raw.is_empty() {
                return true;
            }
            let trailing_lower = &raw_lower[trailing_start..end];
            if let Some(dc) = find_matching_details_close(trailing_lower) {
                let inner = raw[trailing_start..trailing_start + dc].trim();
                if !inner.is_empty() {
                    for b in parse_subslice_bounded(inner, cur_depth + 1, budget, outer_protected) {
                        push_blk(bst, b);
                    }
                }
                pop_blk(bst, depth, budget, outer_protected);
                pos = trailing_start + dc + "</details>".len();
                continue;
            }
            for b in parse_subslice_bounded(trailing_raw, cur_depth + 1, budget, outer_protected) {
                push_blk(bst, b);
            }
            return true;
        }

        if let Some(close_idx) = find_matching_details_close(lower)
            && stack_det > 0
        {
            handled_any = true;
            let before = trimmed[..close_idx].trim();
            if !before.is_empty() {
                if let Some(BCont::Details(_, _, html_buf)) = bst.last_mut() {
                    html_buf.push_str(before);
                    html_buf.push('\n');
                } else {
                    for b in parse_subslice_bounded(before, cur_depth + 1, budget, outer_protected)
                    {
                        push_blk(bst, b);
                    }
                }
            }
            flush_imp(ist, bst);
            if matches!(ist.last(), Some(ICont::Para(_, _))) {
                pop_para(ist, bst);
            }
            while bst.len() > 1 {
                let is_det = matches!(bst.last(), Some(BCont::Details(_, _, _)));
                pop_blk(bst, depth, budget, outer_protected);
                if is_det {
                    break;
                }
                // Keep `block_tag_pushed` synchronized whenever `</details>` unwinds
                // an inner non-`Details` container (`Quote`/`List`/`Item`/`Table`), so
                // its later `Event::End(TagEnd::...)` will not pop an enclosing container.
                if let Some(slot) = block_tag_pushed.iter_mut().rev().find(|p| **p) {
                    *slot = false;
                }
            }
            pos = start + close_idx + "</details>".len();
            continue;
        }

        if handled_any {
            if details_seen < MAX_DETAILS_SIBLING_BLOCKS
                && let Some(next_det) = find_html_tag(lower, "<details")
                // `next_det == 0` means an unterminated `<details …` (no `>`) that
                // no branch above consumed; jumping to it would not advance `pos`
                // and spin forever. Fall through and treat the rest as text.
                && next_det > 0
            {
                let prefix = trimmed[..next_det].trim();
                if !prefix.is_empty() {
                    for b in parse_subslice_bounded(prefix, cur_depth + 1, budget, outer_protected)
                    {
                        push_blk(bst, b);
                    }
                }
                pos = start + next_det;
                continue;
            }
            for b in parse_subslice_bounded(trimmed, cur_depth + 1, budget, outer_protected) {
                push_blk(bst, b);
            }
            return true;
        }

        if is_block_html && let Some(BCont::Details(_, _, html_buf)) = bst.last_mut() {
            html_buf.push_str(&raw[pos..]);
            return true;
        }
        return false;
    }

    handled_any
}

pub fn parse_message(raw: &str) -> ParsedMessageContent {
    let mut budget = MAX_DETAILS_SUBPARSES;
    parse_message_with_depth(raw, 0, &mut budget, &[])
}

fn parse_message_with_depth(
    raw: &str,
    depth: usize,
    budget: &mut usize,
    outer_protected: &[(String, String)],
) -> ParsedMessageContent {
    if depth == 0
        && let Some(j) = analyze_jumbo_emoji(raw, K_MAX_JUMBO_EMOJI_COUNT)
    {
        return ParsedMessageContent {
            jumbo_emoji: Some(j),
            blocks: Vec::new(),
        };
    }
    let (protected_raw, local_protected) = protect_bare_urls_for_markdown(raw);
    let active_protected: &[(String, String)] = if !local_protected.is_empty() {
        &local_protected
    } else {
        outer_protected
    };
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH;
    let (mut bst, mut ist, mut cells) = (vec![BCont::Root(Vec::new())], Vec::new(), Vec::new());
    let mut block_tag_pushed: Vec<bool> = Vec::new();
    let mut inline_tag_pushed: Vec<bool> = Vec::new();
    let (mut in_code, mut lang, mut cbuf) = (false, None, String::new());

    for ev in Parser::new_ext(protected_raw.as_ref(), opts) {
        if !in_code {
            match &ev {
                Event::Html(h)
                    if try_handle_details_html(
                        h,
                        true,
                        &mut bst,
                        &mut ist,
                        &mut block_tag_pushed,
                        depth,
                        budget,
                        active_protected,
                    ) =>
                {
                    continue;
                }
                Event::InlineHtml(h)
                    if try_handle_details_html(
                        h,
                        false,
                        &mut bst,
                        &mut ist,
                        &mut block_tag_pushed,
                        depth,
                        budget,
                        active_protected,
                    ) =>
                {
                    continue;
                }
                _ => {
                    let sdet = bst
                        .iter()
                        .filter(|b| matches!(b, BCont::Details(_, _, _)))
                        .count();
                    flush_details_html_buf(
                        &mut bst,
                        depth.saturating_add(sdet.saturating_sub(1)),
                        budget,
                        active_protected,
                    );
                }
            }
        }
        if is_blk_ev(&ev) {
            flush_imp(&mut ist, &mut bst);
        }
        if is_inl_ev(&ev, in_code) {
            ensure_inl(&mut ist);
        }
        match ev {
            Event::Start(Tag::Paragraph) => ist.push(ICont::Para(Vec::new(), false)),
            Event::End(TagEnd::Paragraph) => pop_para(&mut ist, &mut bst),
            Event::Start(Tag::Heading { level, .. }) => {
                ist.push(ICont::Head(level as u8, Vec::new()))
            }
            Event::End(TagEnd::Heading(_)) => pop_head(&mut ist, &mut bst),
            Event::Start(Tag::CodeBlock(k)) => {
                (in_code, lang) = (true, code_info(k));
                cbuf.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code = false;
                let sdet = bst
                    .iter()
                    .filter(|b| matches!(b, BCont::Details(_, _, _)))
                    .count();
                push_blk(
                    &mut bst,
                    mk_code_or_details(
                        lang.take(),
                        std::mem::take(&mut cbuf),
                        depth.saturating_add(sdet),
                        budget,
                        active_protected,
                    ),
                );
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                if bst.len() <= MAX_MARKDOWN_BLOCK_NESTING {
                    bst.push(BCont::Quote(kind.map(map_callout), Vec::new()));
                    block_tag_pushed.push(true);
                } else {
                    block_tag_pushed.push(false);
                }
            }
            Event::Start(Tag::List(ord)) => {
                if bst.len() <= MAX_MARKDOWN_BLOCK_NESTING {
                    bst.push(BCont::List(ord, Vec::new()));
                    block_tag_pushed.push(true);
                } else {
                    block_tag_pushed.push(false);
                }
            }
            Event::Start(Tag::Item) => {
                if bst.len() <= MAX_MARKDOWN_BLOCK_NESTING
                    && matches!(bst.last(), Some(BCont::List(_, _)))
                {
                    bst.push(BCont::Item(None, Vec::new()));
                    block_tag_pushed.push(true);
                } else {
                    block_tag_pushed.push(false);
                }
            }
            Event::Start(Tag::Table(a)) => {
                if bst.len() <= MAX_MARKDOWN_BLOCK_NESTING {
                    bst.push(mk_tbl(a));
                    block_tag_pushed.push(true);
                } else {
                    block_tag_pushed.push(false);
                }
            }
            Event::End(
                tag_end @ (TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::Table),
            ) => {
                if block_tag_pushed.pop().unwrap_or(false) {
                    pop_blk_for(tag_end, &mut bst, depth, budget, active_protected);
                }
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => cells.clear(),
            Event::End(TagEnd::TableHead) => commit_row(&mut bst, &mut cells, true),
            Event::End(TagEnd::TableRow) => commit_row(&mut bst, &mut cells, false),
            Event::Start(Tag::TableCell) => ist.push(ICont::Cell(Vec::new())),
            Event::End(TagEnd::TableCell) => pop_cell(&mut ist, &mut cells),
            Event::TaskListMarker(c) => mark_task(&mut bst, &mut ist, c),
            Event::Start(Tag::Strong) => {
                if ist.len() <= MAX_MARKDOWN_INLINE_NESTING {
                    ist.push(ICont::Wrap(InlineNode::Strong, Vec::new()));
                    inline_tag_pushed.push(true);
                } else {
                    inline_tag_pushed.push(false);
                }
            }
            Event::Start(Tag::Emphasis) => {
                if ist.len() <= MAX_MARKDOWN_INLINE_NESTING {
                    ist.push(ICont::Wrap(InlineNode::Emphasis, Vec::new()));
                    inline_tag_pushed.push(true);
                } else {
                    inline_tag_pushed.push(false);
                }
            }
            Event::Start(Tag::Strikethrough) => {
                if ist.len() <= MAX_MARKDOWN_INLINE_NESTING {
                    ist.push(ICont::Wrap(InlineNode::Strikethrough, Vec::new()));
                    inline_tag_pushed.push(true);
                } else {
                    inline_tag_pushed.push(false);
                }
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                if inline_tag_pushed.pop().unwrap_or(true) {
                    pop_wrap(&mut ist);
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if ist.len() <= MAX_MARKDOWN_INLINE_NESTING {
                    ist.push(ICont::Link(dest_url.to_string(), Vec::new()));
                    inline_tag_pushed.push(true);
                } else {
                    inline_tag_pushed.push(false);
                }
            }
            Event::End(TagEnd::Link) => {
                if inline_tag_pushed.pop().unwrap_or(true) {
                    pop_link(&mut ist, active_protected);
                }
            }
            Event::Text(t) | Event::InlineHtml(t) | Event::Html(t) => {
                if in_code {
                    cbuf.push_str(&t)
                } else {
                    push_inl(&mut ist, InlineNode::Text(t.to_string()))
                }
            }
            Event::Code(c) => push_inl(&mut ist, InlineNode::Code(c.to_string())),
            Event::InlineMath(tex) => {
                let s = tex.as_ref();
                if rich::is_likely_currency_math(s) {
                    push_inl(&mut ist, InlineNode::Text(format!("${s}$")));
                } else {
                    push_inl(&mut ist, InlineNode::Math(s.to_string()));
                }
            }
            Event::DisplayMath(tex) => {
                let trimmed = tex.trim();
                if !trimmed.is_empty() {
                    let can_push_block = (ist.is_empty()
                        || (ist.len() == 1 && matches!(ist[0], ICont::Para(_, _))))
                        && matches!(
                            bst.last(),
                            Some(
                                BCont::Root(_)
                                    | BCont::Quote(_, _)
                                    | BCont::Details(_, _, _)
                                    | BCont::Item(_, _)
                                    | BCont::List(_, _)
                            )
                        );
                    if can_push_block {
                        flush_imp(&mut ist, &mut bst);
                        if let Some(ICont::Para(v, _)) = ist.last_mut()
                            && !v.is_empty()
                        {
                            let flushed = std::mem::take(v);
                            push_blk(&mut bst, MarkdownBlock::Paragraph(post_inlines(flushed)));
                        }
                        push_blk(&mut bst, MarkdownBlock::MathBlock(trimmed.to_string()));
                    } else {
                        ensure_inl(&mut ist);
                        push_inl(&mut ist, InlineNode::Math(trimmed.to_string()));
                    }
                }
            }
            Event::SoftBreak => push_inl(&mut ist, InlineNode::SoftBreak),
            Event::HardBreak => push_inl(&mut ist, InlineNode::HardBreak),
            Event::Rule => push_blk(&mut bst, MarkdownBlock::ThematicBreak),
            _ => {}
        }
    }

    flush_imp(&mut ist, &mut bst);
    while let Some(c) = ist.pop() {
        if let ICont::Para(v, _) = c
            && !v.is_empty()
        {
            push_blk(&mut bst, MarkdownBlock::Paragraph(post_inlines(v)));
        }
    }
    while bst.len() > 1 {
        pop_blk(&mut bst, depth, budget, active_protected);
    }
    let mut blocks = if let Some(BCont::Root(b)) = bst.pop() {
        b
    } else {
        Vec::new()
    };
    if !local_protected.is_empty() {
        restore_protected_urls_in_blocks(&mut blocks, &local_protected);
    }
    ParsedMessageContent {
        jumbo_emoji: None,
        blocks,
    }
}

/// Flattens Markdown to plain display text (stripping emphasis, heading, quote,
/// callout, spoiler, details, math, and link syntax while preserving code text, URLs, and emojis).
pub fn plain_text_from_markdown(source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let has_md_syntax = source.as_bytes().iter().any(|b| {
        matches!(
            b,
            b'*' | b'_'
                | b'~'
                | b'`'
                | b'['
                | b'#'
                | b'>'
                | b'\\'
                | b'|'
                | b'<'
                | b'-'
                | b'+'
                | b'$'
                | b'.'
                | b'='
                | b'&'
        )
    });
    if !has_md_syntax {
        return source.trim_end().to_string();
    }
    let parsed = parse_message(source);
    if parsed.jumbo_emoji.is_some() {
        return source.trim().to_string();
    }
    let mut out = String::with_capacity(source.len());
    flatten_blocks_plain(&parsed.blocks, &mut out);
    out.trim_end().to_string()
}

fn flatten_blocks_plain(blocks: &[MarkdownBlock], out: &mut String) {
    enum Work<'a> {
        Block {
            block: &'a MarkdownBlock,
            sep: Option<&'static str>,
        },
        Str(&'a str),
        Static(&'static str),
    }
    let mut stack: Vec<Work<'_>> = Vec::with_capacity(blocks.len());
    for (idx, blk) in blocks.iter().enumerate().rev() {
        stack.push(Work::Block {
            block: blk,
            sep: (idx > 0).then_some("\n\n"),
        });
    }
    while let Some(work) = stack.pop() {
        match work {
            Work::Str(s) => out.push_str(s),
            Work::Static(s) => out.push_str(s),
            Work::Block { block, sep } => {
                if let Some(sep) = sep
                    && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push_str(sep);
                }
                match block {
                    MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. } => {
                        out.push_str(&rich::inline_nodes_to_plain_text(inlines));
                    }
                    MarkdownBlock::CodeCard { code, .. } => out.push_str(code),
                    MarkdownBlock::MathBlock(tex) => out.push_str(&rich::format_latex_display(tex)),
                    MarkdownBlock::BlockQuote(inner) => {
                        for (idx, blk) in inner.iter().enumerate().rev() {
                            stack.push(Work::Block {
                                block: blk,
                                sep: (idx > 0).then_some("\n\n"),
                            });
                        }
                    }
                    MarkdownBlock::Callout { title, blocks, .. } => {
                        for (idx, blk) in blocks.iter().enumerate().rev() {
                            stack.push(Work::Block {
                                block: blk,
                                sep: (idx > 0).then_some("\n\n"),
                            });
                        }
                        if let Some(t) = title {
                            if !blocks.is_empty() {
                                stack.push(Work::Static("\n"));
                            }
                            stack.push(Work::Str(t));
                        }
                    }
                    MarkdownBlock::Details { summary, blocks } => {
                        for (idx, blk) in blocks.iter().enumerate().rev() {
                            stack.push(Work::Block {
                                block: blk,
                                sep: (idx > 0).then_some("\n\n"),
                            });
                        }
                        if !summary.is_empty() {
                            if !blocks.is_empty() {
                                stack.push(Work::Static("\n"));
                            }
                            stack.push(Work::Str(summary));
                        }
                    }
                    MarkdownBlock::List { items, .. } => {
                        for (i, item) in items.iter().enumerate().rev() {
                            for (bi, blk) in item.blocks.iter().enumerate().rev() {
                                stack.push(Work::Block {
                                    block: blk,
                                    sep: (bi > 0).then_some("\n\n"),
                                });
                            }
                            if let Some(checked) = item.checked {
                                stack.push(Work::Static(if checked { "[x] " } else { "[ ] " }));
                            }
                            if i > 0 {
                                stack.push(Work::Static("\n"));
                            }
                        }
                    }
                    MarkdownBlock::Table(td) => {
                        if !td.headers.is_empty() {
                            for (ci, c) in td.headers.iter().enumerate() {
                                if ci > 0 {
                                    out.push('\t');
                                }
                                out.push_str(&rich::inline_nodes_to_plain_text(c));
                            }
                            if !td.rows.is_empty() {
                                out.push('\n');
                            }
                        }
                        for (ri, r) in td.rows.iter().enumerate() {
                            if ri > 0 {
                                out.push('\n');
                            }
                            for (ci, c) in r.iter().enumerate() {
                                if ci > 0 {
                                    out.push('\t');
                                }
                                out.push_str(&rich::inline_nodes_to_plain_text(c));
                            }
                        }
                    }
                    MarkdownBlock::ThematicBreak => {}
                }
            }
        }
    }
}

/// Flattens Markdown to a single-line plain preview suitable for quote cards
/// and composer reply banners.
pub fn single_line_plain_text_from_markdown(source: &str) -> String {
    let plain = plain_text_from_markdown(source);
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn autolink(nodes: Vec<InlineNode>) -> Vec<InlineNode> {
    autolink_depth(nodes, 0)
}

fn autolink_depth(nodes: Vec<InlineNode>, depth: usize) -> Vec<InlineNode> {
    if depth >= MAX_MARKDOWN_INLINE_NESTING {
        return nodes;
    }
    let mut out = Vec::with_capacity(nodes.len());
    for n in nodes {
        match n {
            InlineNode::Text(s) => split_bare_urls(s, &mut out),
            InlineNode::Strong(v) => out.push(InlineNode::Strong(autolink_depth(v, depth + 1))),
            InlineNode::Emphasis(v) => out.push(InlineNode::Emphasis(autolink_depth(v, depth + 1))),
            InlineNode::Strikethrough(v) => {
                out.push(InlineNode::Strikethrough(autolink_depth(v, depth + 1)))
            }
            InlineNode::Spoiler(v) => out.push(InlineNode::Spoiler(autolink_depth(v, depth + 1))),
            other => out.push(other),
        }
    }
    out
}

fn trim_url(mut u: &str, (po, mut pc): (usize, usize), (bo, mut bc): (usize, usize)) -> &str {
    while let Some(c) = u.chars().next_back() {
        if ".,;:!?~".contains(c) {
            u = &u[..u.len() - c.len_utf8()];
        } else if c == ')' && pc > po {
            pc -= 1;
            u = &u[..u.len() - 1];
        } else if c == ']' && bc > bo {
            bc -= 1;
            u = &u[..u.len() - 1];
        } else {
            break;
        }
    }
    u
}

const URL_SENTINEL_START: char = '\u{E000}';
const URL_SENTINEL_END: char = '\u{E001}';

#[derive(Default, Clone)]
struct SeenMdDelims {
    star: usize,
    dstar: usize,
    under: usize,
    dunder: usize,
    dtilde: usize,
    prev: Option<u8>,
}

impl SeenMdDelims {
    #[inline]
    fn observe_opaque(&mut self, bytes: &[u8]) {
        if let Some(&last) = bytes.last() {
            self.prev = Some(last);
        }
    }

    #[inline]
    fn observe_plain_delim(&mut self, line: &[u8], idx: usize) -> usize {
        let b = line[idx];
        let run = line[idx..].iter().take_while(|&&c| c == b).count();
        let before = self.prev;
        let after = line.get(idx + run).copied();
        let before_ws = before.is_none_or(|c| c.is_ascii_whitespace());
        let after_ws = after.is_none_or(|c| c.is_ascii_whitespace());
        let before_punct = before.is_some_and(|c| c.is_ascii_punctuation());
        let after_punct = after.is_some_and(|c| c.is_ascii_punctuation());
        let before_word = before.is_some_and(|c| c.is_ascii_alphanumeric() || c >= 0x80);
        let after_word = after.is_some_and(|c| c.is_ascii_alphanumeric() || c >= 0x80);
        let left_flanking = !after_ws && (!after_punct || before_ws || before_punct);
        let right_flanking = !before_ws && (!before_punct || after_ws || after_punct);

        match b {
            b'*' => {
                let mut rem = run;
                while rem >= 2 {
                    if right_flanking && self.dstar > 0 {
                        self.dstar -= 1;
                    } else if left_flanking {
                        self.dstar += 1;
                    }
                    rem -= 2;
                }
                if rem == 1 {
                    if right_flanking && self.star > 0 {
                        self.star -= 1;
                    } else if left_flanking {
                        self.star += 1;
                    }
                }
            }
            b'_' => {
                // CommonMark: intraword `_` (e.g. `foo_bar`, `my_var`) neither opens nor closes emphasis.
                let can_open = left_flanking && (!before_word || before_punct);
                let can_close = right_flanking && (!after_word || after_punct);
                let mut rem = run;
                while rem >= 2 {
                    if can_close && self.dunder > 0 {
                        self.dunder -= 1;
                    } else if can_open {
                        self.dunder += 1;
                    }
                    rem -= 2;
                }
                if rem == 1 {
                    if can_close && self.under > 0 {
                        self.under -= 1;
                    } else if can_open {
                        self.under += 1;
                    }
                }
            }
            b'~' if run >= 2 => {
                if right_flanking && self.dtilde > 0 {
                    self.dtilde -= 1;
                } else if left_flanking {
                    self.dtilde += 1;
                }
            }
            _ => {}
        }
        self.prev = Some(b);
        run
    }
}

fn trim_outer_md_delims<'a>(mut u: &'a str, rem: &mut SeenMdDelims) -> &'a str {
    loop {
        let before = u;
        if u.ends_with("**") && rem.dstar > 0 {
            u = &u[..u.len() - 2];
            rem.dstar -= 1;
        } else if u.ends_with('*') && rem.star > 0 {
            u = &u[..u.len() - 1];
            rem.star -= 1;
        } else if u.ends_with("__") && rem.dunder > 0 {
            u = &u[..u.len() - 2];
            rem.dunder -= 1;
        } else if u.ends_with('_') && rem.under > 0 {
            u = &u[..u.len() - 1];
            rem.under -= 1;
        } else if u.ends_with("~~") && rem.dtilde > 0 {
            u = &u[..u.len() - 2];
            rem.dtilde -= 1;
        }
        if u.len() == before.len() {
            break;
        }
    }
    u
}

pub(crate) fn strip_n_blockquote_prefixes(mut s: &str, max_depth: usize) -> (&str, usize) {
    let mut depth = 0usize;
    while depth < max_depth {
        let lead = s.bytes().take_while(|&b| b == b' ').count();
        if lead <= 3 && s.as_bytes().get(lead) == Some(&b'>') {
            let mut next = lead + 1;
            if s.as_bytes().get(next) == Some(&b' ') {
                next += 1;
            }
            s = &s[next..];
            depth += 1;
        } else {
            break;
        }
    }
    (s, depth)
}

pub(crate) fn strip_blockquote_prefixes_with_depth(s: &str) -> (&str, usize) {
    strip_n_blockquote_prefixes(s, usize::MAX)
}

pub(crate) fn is_indented_code_line(after_bq: &str) -> bool {
    let mut cols = 0usize;
    for b in after_bq.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - (cols % 4),
            _ => return cols >= 4,
        }
        if cols >= 4 {
            return !after_bq.trim().is_empty();
        }
    }
    false
}

pub(crate) fn is_fence_opening_line(after_bq: &str) -> bool {
    let lead_spaces = after_bq.bytes().take_while(|&b| b == b' ').count();
    if lead_spaces > 3 {
        return false;
    }
    let trimmed = &after_bq[lead_spaces..];
    if let Some(first) = trimmed.chars().next()
        && (first == '`' || first == '~')
    {
        let run = trimmed.chars().take_while(|&c| c == first).count();
        return run >= 3 && (first == '~' || !trimmed[run..].contains('`'));
    }
    false
}

/// Returns `Some(rest_after_colon)` if `after_bq` is a single-line CommonMark link
/// reference definition (`[label]: ...`).
fn match_link_ref_definition_line(after_bq: &str) -> Option<&str> {
    let lead = after_bq.bytes().take_while(|&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &after_bq[lead..];
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut i = 1usize;
    let mut has_non_ws = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => {
                has_non_ws = true;
                i += 2;
            }
            b'[' => return None,
            b']' => {
                return (has_non_ws && bytes.get(i + 1) == Some(&b':')).then(|| &rest[i + 2..]);
            }
            b => {
                if !b.is_ascii_whitespace() {
                    has_non_ws = true;
                }
                i += 1;
            }
        }
    }
    None
}

/// Returns `true` if `after_bq` begins a potential multi-line link reference label
/// (`[label...` with 0..=3 leading spaces and no unescaped `[` or `]` after the opener).
fn starts_multiline_ref_label(after_bq: &str) -> bool {
    let lead = after_bq.bytes().take_while(|&b| b == b' ').count();
    if lead > 3 {
        return false;
    }
    let bytes = &after_bq.as_bytes()[lead..];
    if bytes.first() != Some(&b'[') {
        return false;
    }
    let mut i = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'[' | b']' => return false,
            _ => i += 1,
        }
    }
    true
}

/// Returns `Some(rest_after_colon)` if a continuation line closes a multi-line link
/// reference label (`...]: ...`) without an unescaped `[` before `]`.
fn closes_multiline_ref_label(after_bq: &str) -> Option<&str> {
    let bytes = after_bq.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'[' => return None,
            b']' => {
                return (bytes.get(i + 1) == Some(&b':')).then(|| &after_bq[i + 2..]);
            }
            _ => i += 1,
        }
    }
    None
}

pub(crate) struct LineTickIndex {
    runs: std::collections::HashMap<usize, Vec<usize>>,
}

impl LineTickIndex {
    pub(crate) fn build(bytes: &[u8]) -> Self {
        let mut runs: std::collections::HashMap<usize, Vec<usize>> =
            std::collections::HashMap::new();
        let mut p = 0usize;
        while p < bytes.len() {
            if bytes[p] == b'`' {
                let start = p;
                while p < bytes.len() && bytes[p] == b'`' {
                    p += 1;
                }
                runs.entry(p - start).or_default().push(start);
            } else {
                p += 1;
            }
        }
        Self { runs }
    }

    pub(crate) fn find_closing_end(&self, min_pos: usize, tick_len: usize) -> Option<usize> {
        let positions = self.runs.get(&tick_len)?;
        let idx = positions.partition_point(|&pos| pos < min_pos);
        positions.get(idx).map(|&pos| pos + tick_len)
    }
}

struct LineLinkDelims {
    // open `[` byte index -> (close `]` byte index, had_nested_open_bracket)
    bracket_close: std::collections::HashMap<usize, (usize, bool)>,
    // open `(` byte index -> close `)` byte index
    paren_close: std::collections::HashMap<usize, usize>,
}

impl LineLinkDelims {
    fn build(bytes: &[u8], ticks: Option<&LineTickIndex>) -> Self {
        let mut bracket_close = std::collections::HashMap::new();
        let mut paren_close = std::collections::HashMap::new();
        let mut bracket_stack: Vec<(usize, bool)> = Vec::new();
        let mut paren_stack: Vec<usize> = Vec::new();
        let len = bytes.len();
        let mut p = 0usize;
        while p < len {
            match bytes[p] {
                b'\\' if p + 1 < len && bytes[p + 1].is_ascii_punctuation() => {
                    p += 2;
                }
                b'`' => {
                    let tick_len = bytes[p..].iter().take_while(|&&b| b == b'`').count();
                    if let Some(end) =
                        ticks.and_then(|t| t.find_closing_end(p + tick_len, tick_len))
                    {
                        p = end;
                    } else {
                        p += tick_len;
                    }
                }
                b'[' => {
                    if let Some(parent) = bracket_stack.last_mut() {
                        parent.1 = true;
                    }
                    bracket_stack.push((p, false));
                    p += 1;
                }
                b']' => {
                    if let Some((open, nested)) = bracket_stack.pop() {
                        bracket_close.insert(open, (p, nested));
                    }
                    p += 1;
                }
                b'(' => {
                    paren_stack.push(p);
                    p += 1;
                }
                b')' => {
                    if let Some(open) = paren_stack.pop() {
                        paren_close.insert(open, p);
                    }
                    p += 1;
                }
                _ => p += 1,
            }
        }
        Self {
            bracket_close,
            paren_close,
        }
    }
}

/// Lazily indexed per-paragraph lookahead so unclosed inline code spans and
/// multi-line link destinations never materialize `.join("\n")` or rescan
/// subsequent paragraph lines more than once total (`O(P)` worst-case).
pub(crate) struct ParaLookahead {
    pub(crate) para_end: usize,
    tick_last_line: Option<std::collections::HashMap<usize, usize>>,
    last_rparen_line: Option<Option<usize>>,
}

impl ParaLookahead {
    pub(crate) fn ensure<'a>(
        slot: &'a mut Option<Self>,
        lines: &[&str],
        cur_idx: usize,
    ) -> &'a mut Self {
        slot.get_or_insert_with(|| {
            let (_, mut prev_bq) = strip_blockquote_prefixes_with_depth(lines[cur_idx]);
            let mut end = cur_idx + 1;
            while end < lines.len() {
                let (ab, bq) = strip_blockquote_prefixes_with_depth(lines[end]);
                if bq > prev_bq || ab.trim().is_empty() || is_fence_opening_line(ab) {
                    break;
                }
                prev_bq = bq;
                end += 1;
            }
            Self {
                para_end: end,
                tick_last_line: None,
                last_rparen_line: None,
            }
        })
    }

    pub(crate) fn has_exact_ticks_after(
        slot: &mut Option<Self>,
        lines: &[&str],
        cur_idx: usize,
        tick_len: usize,
    ) -> bool {
        let para = Self::ensure(slot, lines, cur_idx);
        let map = para.tick_last_line.get_or_insert_with(|| {
            let mut m = std::collections::HashMap::new();
            for (line_i, &ln) in lines
                .iter()
                .enumerate()
                .take(para.para_end)
                .skip(cur_idx + 1)
            {
                let b = ln.as_bytes();
                let mut p = 0usize;
                while p < b.len() {
                    if b[p] == b'`' {
                        let start = p;
                        while p < b.len() && b[p] == b'`' {
                            p += 1;
                        }
                        m.insert(p - start, line_i);
                    } else {
                        p += 1;
                    }
                }
            }
            m
        });
        map.get(&tick_len).is_some_and(|&last| last > cur_idx)
    }

    fn has_rparen_after(slot: &mut Option<Self>, lines: &[&str], cur_idx: usize) -> bool {
        let para = Self::ensure(slot, lines, cur_idx);
        let last = *para.last_rparen_line.get_or_insert_with(|| {
            (cur_idx + 1..para.para_end)
                .rev()
                .find(|&line_i| lines[line_i].contains(')'))
        });
        last.is_some_and(|l| l > cur_idx)
    }
}

struct MultilineDestScanner {
    // Cached `(ws_byte_idx, after_ws_starts_title)` for monotonic O(L) scanning.
    next_ws: Option<(usize, bool)>,
}

impl MultilineDestScanner {
    fn new() -> Self {
        Self { next_ws: None }
    }

    fn can_start_at(&mut self, line: &str, from: usize) -> bool {
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut non_ws = from;
        while non_ws < len && matches!(bytes[non_ws], b' ' | b'\t') {
            non_ws += 1;
        }
        if non_ws >= len || bytes[non_ws] == b'<' {
            return true;
        }
        if let Some((ws_pos, starts_title)) = self.next_ws
            && ws_pos >= non_ws
        {
            return starts_title;
        }
        let result = match line[non_ws..].find(char::is_whitespace) {
            None => (len, true),
            Some(rel_ws) => {
                let ws_pos = non_ws + rel_ws;
                let starts_title = line[ws_pos..].trim_start().starts_with(['"', '\'', '(']);
                (ws_pos, starts_title)
            }
        };
        self.next_ws = Some(result);
        result.1
    }
}

fn count_unclosed_paren_depth(bytes: &[u8]) -> usize {
    let mut depth = 0usize;
    let mut p = 0usize;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' if p + 1 < bytes.len() && bytes[p + 1].is_ascii_punctuation() => p += 2,
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                p += 1;
            }
            _ => p += 1,
        }
    }
    depth
}

/// Returns the end byte index if `bytes[start..]` begins an explicit single-line
/// Markdown link or image (`[label](dest)`, `![alt](dest)`, `[label][ref]`,
/// `![alt][ref]`) in O(1) using pre-matched line delimiters.
fn skip_explicit_markdown_link(
    bytes: &[u8],
    start: usize,
    delims: &LineLinkDelims,
) -> Option<usize> {
    let bracket_open = if bytes.get(start) == Some(&b'!') && bytes.get(start + 1) == Some(&b'[') {
        start + 1
    } else if bytes.get(start) == Some(&b'[') {
        start
    } else {
        return None;
    };
    let &(close_bracket, _) = delims.bracket_close.get(&bracket_open)?;
    let after = close_bracket + 1;
    if bytes.get(after) == Some(&b'(') {
        let &close_paren = delims.paren_close.get(&after)?;
        return Some(close_paren + 1);
    }
    if bytes.get(after) == Some(&b'[') {
        let &(close_ref, nested) = delims.bracket_close.get(&after)?;
        if !nested {
            return Some(close_ref + 1);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn protect_bare_urls_in_plain_line(
    line: &str,
    lines: &[&str],
    line_idx: usize,
    para_cache: &mut Option<ParaLookahead>,
    open_code_ticks: &mut Option<usize>,
    open_link_dest_depth: &mut usize,
    protected: &mut Vec<(String, String)>,
) -> String {
    let bytes = line.as_bytes();
    let len = bytes.len();
    if open_code_ticks.is_none()
        && *open_link_dest_depth == 0
        && !contains_url_hint_ci(line)
        && !line.contains('`')
        && !line.contains("](")
    {
        return line.to_string();
    }
    let tick_index = line.contains('`').then(|| LineTickIndex::build(bytes));
    let link_delims = (line.contains('[') || line.contains("]("))
        .then(|| LineLinkDelims::build(bytes, tick_index.as_ref()));

    let mut out = String::with_capacity(len);
    let mut seen_md = SeenMdDelims::default();
    let mut ml_dest_scan = MultilineDestScanner::new();
    let mut no_gt_from = usize::MAX;
    let mut i = 0usize;
    while i < len {
        // Continue an open multi-line inline code span until the matching backtick run closes it.
        // Backslashes are literal inside CommonMark code spans.
        if let Some(tick_len) = *open_code_ticks {
            if bytes[i] == b'`' {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                seen_md.observe_opaque(&bytes[i..i + run]);
                out.push_str(&line[i..i + run]);
                i += run;
                if run == tick_len {
                    *open_code_ticks = None;
                }
                continue;
            }
            let ch = line[i..].chars().next().unwrap();
            let next_i = i + ch.len_utf8();
            seen_md.observe_opaque(&bytes[i..next_i]);
            out.push(ch);
            i = next_i;
            continue;
        }

        // Continue an open multi-line explicit Markdown link destination `(...\n...)`.
        if *open_link_dest_depth > 0 {
            if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
                seen_md.observe_opaque(&bytes[i..i + 2]);
                out.push_str(&line[i..i + 2]);
                i += 2;
                continue;
            }
            let ch = line[i..].chars().next().unwrap();
            match ch {
                '(' => *open_link_dest_depth += 1,
                ')' => *open_link_dest_depth = open_link_dest_depth.saturating_sub(1),
                _ => {}
            }
            let next_i = i + ch.len_utf8();
            seen_md.observe_opaque(&bytes[i..next_i]);
            out.push(ch);
            i = next_i;
            continue;
        }

        // Respect CommonMark backslash escapes outside code spans so `\` (escaped backtick),
        // `\[`, `\<`, `\_`, etc. never desync code-span, link/tag, or emphasis state.
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
            seen_md.observe_opaque(&bytes[i..i + 2]);
            out.push_str(&line[i..i + 2]);
            i += 2;
            continue;
        }

        // Skip inline code spans (CommonMark exact backtick-run length, including multi-line spans).
        if bytes[i] == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if let Some(end) = tick_index
                .as_ref()
                .and_then(|ti| ti.find_closing_end(i + tick_len, tick_len))
            {
                seen_md.observe_opaque(&bytes[i..end]);
                out.push_str(&line[i..end]);
                i = end;
            } else if ParaLookahead::has_exact_ticks_after(para_cache, lines, line_idx, tick_len) {
                // Opens a multi-line code span that closes on a subsequent line of this paragraph.
                out.push_str(&line[i..]);
                *open_code_ticks = Some(tick_len);
                break;
            } else {
                seen_md.observe_opaque(&bytes[i..i + tick_len]);
                out.push_str(&line[i..i + tick_len]);
                i += tick_len;
            }
            continue;
        }

        // Skip explicit Markdown links/images (`[label](dest)`, `![alt](dest)`, `[label][ref]`),
        // including multi-line destinations (`[label](\n  https://...\n)`).
        if let Some(delims) = link_delims.as_ref()
            && (bytes[i] == b'[' || (bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[')))
        {
            if let Some(end) = skip_explicit_markdown_link(bytes, i, delims) {
                seen_md.observe_opaque(&bytes[i..end]);
                out.push_str(&line[i..end]);
                i = end;
                continue;
            }
            let bracket_open = if bytes[i] == b'!' { i + 1 } else { i };
            if let Some(&(close_bracket, _)) = delims.bracket_close.get(&bracket_open)
                && bytes.get(close_bracket + 1) == Some(&b'(')
                && !delims.paren_close.contains_key(&(close_bracket + 1))
                && ParaLookahead::has_rparen_after(para_cache, lines, line_idx)
                && ml_dest_scan.can_start_at(line, close_bracket + 2)
            {
                *open_link_dest_depth = count_unclosed_paren_depth(&bytes[close_bracket + 1..]);
                out.push_str(&line[i..]);
                break;
            }
        }

        // Skip explicit Markdown link destination `](...)` (for multi-line link labels and
        // multi-line destinations).
        if bytes[i] == b']' && i + 1 < len && bytes[i + 1] == b'(' {
            if let Some(&close_paren) = link_delims
                .as_ref()
                .and_then(|d| d.paren_close.get(&(i + 1)))
            {
                let end = close_paren + 1;
                seen_md.observe_opaque(&bytes[i..end]);
                out.push_str(&line[i..end]);
                i = end;
                continue;
            }
            if ParaLookahead::has_rparen_after(para_cache, lines, line_idx)
                && ml_dest_scan.can_start_at(line, i + 2)
            {
                *open_link_dest_depth = count_unclosed_paren_depth(&bytes[i + 1..]);
                out.push_str(&line[i..]);
                break;
            }
        }

        // Skip angle-bracket autolinks (`<https://...>`) and HTML tags (`<a href="...">`).
        if bytes[i] == b'<'
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'/')
            && i < no_gt_from
        {
            if let Some(rel_gt) = line[i..].find('>') {
                let end = i + rel_gt + 1;
                seen_md.observe_opaque(&bytes[i..end]);
                out.push_str(&line[i..end]);
                i = end;
                continue;
            }
            no_gt_from = i;
        }

        let plen = url_pfx_len(&bytes[i..]);
        let prev_char = line[..i].chars().next_back();
        let at_bound =
            i == 0 || prev_char.is_some_and(|c| url_bound(c) || matches!(c, '*' | '_' | '~' | '|'));
        if plen > 0 && at_bound {
            let hs = i + plen;
            let is_ipv6_lit = bytes.get(hs) == Some(&b'[');
            let mut ae = hs;
            let mut saw_rbracket = false;
            while ae < len {
                let c = line[ae..].chars().next().unwrap();
                if !c.is_ascii()
                    || !url_ch(c)
                    || "/?#(){}".contains(c)
                    || (c == '[' && ae > hs)
                    || (c == ']' && (!is_ipv6_lit || saw_rbracket))
                {
                    break;
                }
                if c == ']' {
                    saw_rbracket = true;
                }
                ae += c.len_utf8();
            }
            let has_path = ae < len && matches!(bytes[ae], b'/' | b'?' | b'#');
            let raw_auth = if plen == 4 {
                &line[i..ae]
            } else {
                &line[hs..ae]
            };
            let authority_ok = if has_path {
                is_valid_bare_url_authority(raw_auth, plen == 4)
            } else {
                !raw_auth.is_empty()
            };
            if authority_ok {
                let mut end = ae;
                let mut in_path = false;
                let mut prev_c = line[..ae].chars().next_back();
                let mut po = 0usize;
                let mut pc = 0usize;
                let mut bo = 0usize;
                let mut bc = 0usize;
                let mut has_backslash_esc = false;
                if has_path {
                    while end < len {
                        if bytes[end] == b'\\'
                            && end + 1 < len
                            && is_bare_url_escape_byte(bytes[end + 1])
                        {
                            if bytes[end + 1] == b']' && bc >= bo {
                                break;
                            }
                            has_backslash_esc = true;
                            let ec = bytes[end + 1] as char;
                            match ec {
                                '[' => bo += 1,
                                ']' => bc += 1,
                                _ => {}
                            }
                            prev_c = Some(ec);
                            end += 2;
                            continue;
                        }
                        let c = line[end..].chars().next().unwrap();
                        if !url_ch(c) || (c == ']' && bc >= bo) || (c == ')' && pc >= po) {
                            break;
                        }
                        if is_cjk_ideograph(c) {
                            let prev_allows_iri = in_path
                                && prev_c.is_some_and(|p| {
                                    is_cjk_ideograph(p)
                                        || matches!(
                                            p,
                                            '/' | '=' | '#' | '_' | '-' | '&' | '%' | '?'
                                        )
                                });
                            if !prev_allows_iri {
                                break;
                            }
                        }
                        if matches!(c, '/' | '?' | '#') {
                            in_path = true;
                        }
                        match c {
                            '(' => po += 1,
                            ')' => pc += 1,
                            '[' => bo += 1,
                            ']' => bc += 1,
                            _ => {}
                        }
                        prev_c = Some(c);
                        end += c.len_utf8();
                    }
                }
                let raw_span = &line[i..end];
                let mut rem_md = seen_md.clone();
                let mut trimmed_raw = trim_url(
                    trim_outer_md_delims(raw_span, &mut rem_md),
                    (po, pc),
                    (bo, bc),
                );
                trimmed_raw = trim_outer_md_delims(trimmed_raw, &mut rem_md);
                while let Some(without_bs) = trimmed_raw.strip_suffix('\\') {
                    trimmed_raw = trim_url(
                        trim_outer_md_delims(without_bs, &mut rem_md),
                        (po, pc),
                        (bo, bc),
                    );
                    trimmed_raw = trim_outer_md_delims(trimmed_raw, &mut rem_md);
                }
                let needs_protection = has_backslash_esc
                    || trimmed_raw.bytes().any(|b| {
                        matches!(b, b'&' | b'_' | b'*' | b'~' | b'$' | b'[' | b']') || b >= 0x80
                    });
                if needs_protection && !trimmed_raw.is_empty() {
                    let display = if has_backslash_esc {
                        rich::unescape_bare_url_escapes(trimmed_raw)
                    } else {
                        trimmed_raw.to_string()
                    };
                    if bare_url_authority(&display, plen)
                        .is_some_and(|a| is_valid_bare_url_authority(a, plen == 4))
                        && let Some(norm) = normalize_markdown_link(&display)
                    {
                        let idx = protected.len();
                        protected.push((display, norm));
                        out.push(URL_SENTINEL_START);
                        out.push('U');
                        out.push_str(&idx.to_string());
                        out.push(URL_SENTINEL_END);
                        let next_i = i + trimmed_raw.len();
                        seen_md.observe_opaque(&bytes[i..next_i]);
                        i = next_i;
                        continue;
                    }
                }
                // Advance past the entire scanned URL span even when sentinel protection
                // is unnecessary so nested bare URLs such as repeated `https://a.example/(`
                // never trigger quadratic suffix rescanning (F-8ecba56731).
                if end > i {
                    seen_md.observe_opaque(&bytes[i..end]);
                    out.push_str(&line[i..end]);
                    i = end;
                    continue;
                }
            }
        }
        if matches!(bytes[i], b'*' | b'_' | b'~') {
            let run = seen_md.observe_plain_delim(bytes, i);
            out.push_str(&line[i..i + run]);
            i += run;
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        let next_i = i + ch.len_utf8();
        seen_md.observe_opaque(&bytes[i..next_i]);
        out.push(ch);
        i = next_i;
    }
    out
}

/// Returns `true` if `raw` contains literal sentinel characters (`U+E000`/`U+E001`) or
/// numeric HTML character references (`&#57344;`, `&#xE000;`, `&#57345;`, `&#xE001;`) that
/// CommonMark entity decoding would turn into those sentinel characters (F-8e29562cf1).
fn contains_sentinel_char_or_entity(raw: &str) -> bool {
    if raw.contains(URL_SENTINEL_START) || raw.contains(URL_SENTINEL_END) {
        return true;
    }
    if !raw.contains("&#") {
        return false;
    }
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        let Some(rel) = raw[i..].find("&#") else {
            break;
        };
        let start = i + rel + 2;
        if start >= bytes.len() {
            break;
        }
        let (is_hex, mut p) = if matches!(bytes[start], b'x' | b'X') {
            (true, start + 1)
        } else {
            (false, start)
        };
        let dstart = p;
        while p < bytes.len()
            && p - dstart < 12
            && if is_hex {
                bytes[p].is_ascii_hexdigit()
            } else {
                bytes[p].is_ascii_digit()
            }
        {
            p += 1;
        }
        if p > dstart && p < bytes.len() && bytes[p] == b';' {
            let digits = &raw[dstart..p];
            let radix = if is_hex { 16 } else { 10 };
            if let Ok(cp) = u32::from_str_radix(digits, radix)
                && (cp == URL_SENTINEL_START as u32 || cp == URL_SENTINEL_END as u32)
            {
                return true;
            }
            i = p + 1;
        } else {
            i = start;
        }
    }
    false
}

/// Protects bare URLs containing Markdown-active characters (`&`, `_`, `*`, `~`, `$`, `[`, `]`),
/// non-ASCII IRI paths, or legacy WYSIWYG backslash escapes (`\&`, `\_`) from being split or
/// mangled by `pulldown-cmark`, while leaving fenced code blocks (including inside blockquotes),
/// indented code blocks, single- and multi-line inline code spans, HTML tags, single- and
/// multi-line explicit Markdown links, and single- and multi-line link reference definitions
/// untouched.
fn protect_bare_urls_for_markdown(raw: &str) -> (std::borrow::Cow<'_, str>, Vec<(String, String)>) {
    if contains_sentinel_char_or_entity(raw) || !contains_url_hint_ci(raw) {
        return (std::borrow::Cow::Borrowed(raw), Vec::new());
    }
    let lines: Vec<&str> = raw.split('\n').collect();
    let mut protected = Vec::new();
    let mut out = String::with_capacity(raw.len());
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    let mut fence_bq_depth = 0usize;
    let mut open_code_ticks: Option<usize> = None;
    let mut open_link_dest_depth: usize = 0;
    let mut open_ref_label = false;
    let mut expect_ref_def_dest = false;
    let mut prev_blank_or_indented = true;
    let mut prev_bq_depth = 0usize;
    let mut prev_was_ref_def = false;
    let mut para_cache: Option<ParaLookahead> = None;

    for (idx, &line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if para_cache.as_ref().is_some_and(|p| idx >= p.para_end) {
            para_cache = None;
        }
        if in_fence {
            let (after_fence_bq, matched_depth) = strip_n_blockquote_prefixes(line, fence_bq_depth);
            if matched_depth < fence_bq_depth {
                // The enclosing blockquote ended, which implicitly closes the fence inside it.
                in_fence = false;
                fence_bq_depth = 0;
                open_code_ticks = None;
                open_link_dest_depth = 0;
                open_ref_label = false;
                expect_ref_def_dest = false;
                prev_blank_or_indented = true;
                prev_was_ref_def = false;
                para_cache = None;
            } else {
                let lead_spaces = after_fence_bq.bytes().take_while(|&b| b == b' ').count();
                if lead_spaces <= 3 {
                    let trimmed = &after_fence_bq[lead_spaces..];
                    if trimmed.starts_with(fence_char) {
                        let run = trimmed.chars().take_while(|&c| c == fence_char).count();
                        if run >= fence_len && trimmed[run..].trim().is_empty() {
                            in_fence = false;
                            fence_bq_depth = 0;
                            open_code_ticks = None;
                            open_link_dest_depth = 0;
                            open_ref_label = false;
                            expect_ref_def_dest = false;
                            prev_blank_or_indented = true;
                            prev_bq_depth = matched_depth;
                            prev_was_ref_def = false;
                            para_cache = None;
                            out.push_str(line);
                            continue;
                        }
                    }
                }
                out.push_str(line);
                continue;
            }
        }
        let (after_bq, bq_depth) = strip_blockquote_prefixes_with_depth(line);
        let is_blank = after_bq.trim().is_empty();
        if is_blank {
            open_code_ticks = None;
            open_link_dest_depth = 0;
            open_ref_label = false;
            expect_ref_def_dest = false;
            prev_blank_or_indented = true;
            prev_bq_depth = bq_depth;
            prev_was_ref_def = false;
            para_cache = None;
            out.push_str(line);
            continue;
        }
        if bq_depth > prev_bq_depth {
            // Entering a deeper blockquote starts a new container/paragraph.
            open_code_ticks = None;
            open_link_dest_depth = 0;
            open_ref_label = false;
            expect_ref_def_dest = false;
            prev_blank_or_indented = true;
            prev_was_ref_def = false;
            para_cache = None;
        }
        let lead_spaces = after_bq.bytes().take_while(|&b| b == b' ').count();
        if lead_spaces <= 3 {
            let trimmed = &after_bq[lead_spaces..];
            if let Some(first) = trimmed.chars().next()
                && (first == '`' || first == '~')
            {
                let run = trimmed.chars().take_while(|&c| c == first).count();
                if run >= 3 && (first == '~' || !trimmed[run..].contains('`')) {
                    in_fence = true;
                    fence_char = first;
                    fence_len = run;
                    fence_bq_depth = bq_depth;
                    open_code_ticks = None;
                    open_link_dest_depth = 0;
                    open_ref_label = false;
                    expect_ref_def_dest = false;
                    prev_blank_or_indented = false;
                    prev_bq_depth = bq_depth;
                    prev_was_ref_def = false;
                    para_cache = None;
                    out.push_str(line);
                    continue;
                }
            }
        }
        // Destination line immediately following `[ref]:` (or multi-line `[ref\nlabel]:`).
        if expect_ref_def_dest {
            expect_ref_def_dest = false;
            prev_blank_or_indented = false;
            prev_bq_depth = bq_depth;
            prev_was_ref_def = true;
            out.push_str(line);
            continue;
        }
        // Skip CommonMark indented code blocks (4+ spaces or leading tab after blank/indented line).
        if open_code_ticks.is_none()
            && open_link_dest_depth == 0
            && prev_blank_or_indented
            && is_indented_code_line(after_bq)
        {
            prev_blank_or_indented = true;
            prev_bq_depth = bq_depth;
            prev_was_ref_def = false;
            open_ref_label = false;
            out.push_str(line);
            continue;
        }
        // Skip single-line link reference definitions (`[ref]: https://...` or `[ref]:\n  https://...`).
        if open_code_ticks.is_none()
            && open_link_dest_depth == 0
            && let Some(after_colon) = match_link_ref_definition_line(after_bq)
        {
            if after_colon.trim().is_empty() {
                expect_ref_def_dest = true;
            }
            open_ref_label = false;
            prev_blank_or_indented = false;
            prev_bq_depth = bq_depth;
            prev_was_ref_def = true;
            out.push_str(line);
            continue;
        }
        // Skip closing line of a multi-line link reference definition (`[multi\nline]: https://...`).
        if open_ref_label
            && open_code_ticks.is_none()
            && open_link_dest_depth == 0
            && let Some(after_colon) = closes_multiline_ref_label(after_bq)
        {
            if after_colon.trim().is_empty() {
                expect_ref_def_dest = true;
            }
            open_ref_label = false;
            prev_blank_or_indented = false;
            prev_bq_depth = bq_depth;
            prev_was_ref_def = true;
            out.push_str(line);
            continue;
        }
        if open_code_ticks.is_none() && open_link_dest_depth == 0 {
            if (prev_blank_or_indented || prev_was_ref_def) && starts_multiline_ref_label(after_bq)
            {
                open_ref_label = true;
            } else if open_ref_label && (after_bq.contains('[') || after_bq.contains(']')) {
                open_ref_label = false;
            }
        }
        prev_blank_or_indented = false;
        prev_bq_depth = bq_depth;
        prev_was_ref_def = false;
        out.push_str(&protect_bare_urls_in_plain_line(
            line,
            &lines,
            idx,
            &mut para_cache,
            &mut open_code_ticks,
            &mut open_link_dest_depth,
            &mut protected,
        ));
    }
    if protected.is_empty() {
        (std::borrow::Cow::Borrowed(raw), protected)
    } else {
        (std::borrow::Cow::Owned(out), protected)
    }
}

/// Matches a single `\u{E000}U<digits>\u{E001}` sentinel immediately starting at `after_s`
/// in O(1) time without scanning the rest of `s` (F-8e29562cf1).
#[inline]
fn parse_sentinel_at(s: &str, after_s: usize, protected_len: usize) -> Option<(usize, usize)> {
    let rest = s.get(after_s..)?;
    let digits_start = rest.strip_prefix('U')?;
    let digit_len = digits_start.bytes().take_while(u8::is_ascii_digit).count();
    if digit_len == 0 || digit_len > 20 {
        return None;
    }
    if !digits_start[digit_len..].starts_with(URL_SENTINEL_END) {
        return None;
    }
    let idx = digits_start[..digit_len].parse::<usize>().ok()?;
    if idx >= protected_len {
        return None;
    }
    let end = after_s + 1 + digit_len + URL_SENTINEL_END.len_utf8();
    Some((idx, end))
}

fn restore_protected_urls_plain(s: &str, protected: &[(String, String)]) -> String {
    if !s.contains(URL_SENTINEL_START) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut cur = 0usize;
    while let Some(rel_s) = s[cur..].find(URL_SENTINEL_START) {
        let start = cur + rel_s;
        out.push_str(&s[cur..start]);
        let after_s = start + URL_SENTINEL_START.len_utf8();
        if let Some((idx, end)) = parse_sentinel_at(s, after_s, protected.len())
            && let Some((display, _)) = protected.get(idx)
        {
            out.push_str(display);
            cur = end;
            continue;
        }
        out.push(URL_SENTINEL_START);
        cur = after_s;
    }
    out.push_str(&s[cur..]);
    out
}

fn expand_sentinel_text(
    s: &str,
    protected: &[(String, String)],
    in_link: bool,
    out: &mut Vec<InlineNode>,
) {
    let mut cur = 0usize;
    while let Some(rel_s) = s[cur..].find(URL_SENTINEL_START) {
        let start = cur + rel_s;
        if start > cur {
            out.push(InlineNode::Text(s[cur..start].to_string()));
        }
        let after_s = start + URL_SENTINEL_START.len_utf8();
        if let Some((idx, end)) = parse_sentinel_at(s, after_s, protected.len())
            && let Some((display, url)) = protected.get(idx)
        {
            if in_link {
                out.push(InlineNode::Text(display.clone()));
            } else {
                out.push(InlineNode::Link {
                    url: url.clone(),
                    label: vec![InlineNode::Text(display.clone())],
                });
            }
            cur = end;
            continue;
        }
        out.push(InlineNode::Text(URL_SENTINEL_START.to_string()));
        cur = after_s;
    }
    if cur < s.len() {
        out.push(InlineNode::Text(s[cur..].to_string()));
    }
}

/// Iteratively restores all URL sentinels across an inline AST with no depth cap
/// (so arbitrarily nested trees never leak PUA sentinels or overflow the stack),
/// re-validating any restored `InlineNode::Link` URL and downgrading unsafe links
/// back to plain inline nodes.
fn restore_protected_urls_in_inlines(root: &mut Vec<InlineNode>, protected: &[(String, String)]) {
    let mut stack: Vec<(&mut Vec<InlineNode>, bool)> = vec![(root, false)];
    while let Some((vec, in_link)) = stack.pop() {
        let mut cur_in_link = in_link;
        loop {
            let needs_rewrite = vec.iter().any(|n| match n {
                InlineNode::Text(s) => s.contains(URL_SENTINEL_START),
                InlineNode::Link { url, .. } => url.contains(URL_SENTINEL_START),
                _ => false,
            });
            if !needs_rewrite {
                break;
            }
            let taken = std::mem::take(vec);
            vec.reserve(taken.len());
            let mut any_downgraded = false;
            for n in taken {
                match n {
                    InlineNode::Text(s) if s.contains(URL_SENTINEL_START) => {
                        expand_sentinel_text(&s, protected, cur_in_link, vec);
                    }
                    InlineNode::Link { url, label } if url.contains(URL_SENTINEL_START) => {
                        let restored = restore_protected_urls_plain(&url, protected);
                        if let Some(safe_url) = normalize_markdown_link(&restored) {
                            vec.push(InlineNode::Link {
                                url: safe_url,
                                label,
                            });
                        } else {
                            vec.extend(label);
                            any_downgraded = true;
                        }
                    }
                    other => vec.push(other),
                }
            }
            if !any_downgraded {
                break;
            }
            cur_in_link = true;
        }

        for node in vec.iter_mut() {
            match node {
                InlineNode::Code(s) if s.contains(URL_SENTINEL_START) => {
                    *s = restore_protected_urls_plain(s, protected);
                }
                InlineNode::Math(s) if s.contains(URL_SENTINEL_START) => {
                    *s = restore_protected_urls_plain(s, protected);
                }
                InlineNode::Strong(v)
                | InlineNode::Emphasis(v)
                | InlineNode::Strikethrough(v)
                | InlineNode::Spoiler(v) => stack.push((v, in_link)),
                InlineNode::Link { label, .. } => stack.push((label, true)),
                InlineNode::Text(_)
                | InlineNode::Code(_)
                | InlineNode::Math(_)
                | InlineNode::SoftBreak
                | InlineNode::HardBreak => {}
            }
        }
    }
}

/// Iteratively restores all URL sentinels across every block and inline field
/// with no artificial depth cap so no parser-produced AST can ever leak raw
/// `\u{E000}U...\u{E001}` placeholders.
fn restore_protected_urls_in_blocks(blocks: &mut [MarkdownBlock], protected: &[(String, String)]) {
    let mut stack: Vec<&mut MarkdownBlock> = blocks.iter_mut().collect();
    while let Some(blk) = stack.pop() {
        match blk {
            MarkdownBlock::Paragraph(v) => {
                restore_protected_urls_in_inlines(v, protected);
            }
            MarkdownBlock::Heading { inlines, .. } => {
                restore_protected_urls_in_inlines(inlines, protected);
            }
            MarkdownBlock::BlockQuote(bs) => {
                stack.extend(bs.iter_mut());
            }
            MarkdownBlock::Callout {
                title, blocks: bs, ..
            } => {
                if let Some(t) = title.as_mut()
                    && t.contains(URL_SENTINEL_START)
                {
                    *t = restore_protected_urls_plain(t, protected);
                }
                stack.extend(bs.iter_mut());
            }
            MarkdownBlock::Details {
                summary,
                blocks: bs,
            } => {
                if summary.contains(URL_SENTINEL_START) {
                    *summary = restore_protected_urls_plain(summary, protected);
                }
                stack.extend(bs.iter_mut());
            }
            MarkdownBlock::List { items, .. } => {
                for it in items.iter_mut() {
                    stack.extend(it.blocks.iter_mut());
                }
            }
            MarkdownBlock::Table(td) => {
                for cell in td.headers.iter_mut() {
                    restore_protected_urls_in_inlines(cell, protected);
                }
                for row in td.rows.iter_mut() {
                    for cell in row.iter_mut() {
                        restore_protected_urls_in_inlines(cell, protected);
                    }
                }
            }
            MarkdownBlock::CodeCard { code, language, .. } => {
                if code.contains(URL_SENTINEL_START) {
                    *code = restore_protected_urls_plain(code, protected);
                }
                if let Some(lang) = language.as_mut()
                    && lang.contains(URL_SENTINEL_START)
                {
                    *lang = restore_protected_urls_plain(lang, protected);
                }
            }
            MarkdownBlock::MathBlock(tex) => {
                if tex.contains(URL_SENTINEL_START) {
                    *tex = restore_protected_urls_plain(tex, protected);
                }
            }
            MarkdownBlock::ThematicBreak => {}
        }
    }
}

fn split_bare_urls(s: String, out: &mut Vec<InlineNode>) {
    if !contains_url_hint_ci(&s) {
        out.push(InlineNode::Text(s));
        return;
    }
    let (len, mut cur, mut scan) = (s.len(), 0usize, 0usize);
    while scan < len {
        let plen = url_pfx_len(&s.as_bytes()[scan..]);
        if plen > 0 && (scan == 0 || s[..scan].chars().next_back().is_some_and(url_bound)) {
            let (hs, mut ae) = (scan + plen, scan + plen);
            let is_ipv6_lit = s.as_bytes().get(hs) == Some(&b'[');
            let mut saw_rbracket = false;
            while ae < len {
                let c = s[ae..].chars().next().unwrap();
                if !c.is_ascii()
                    || !url_ch(c)
                    || "/?#(){}".contains(c)
                    || (c == '[' && ae > hs)
                    || (c == ']' && (!is_ipv6_lit || saw_rbracket))
                {
                    break;
                }
                if c == ']' {
                    saw_rbracket = true;
                }
                ae += c.len_utf8();
            }
            let has_path = ae < len && matches!(s.as_bytes()[ae], b'/' | b'?' | b'#');
            let raw_auth = if plen == 4 { &s[scan..ae] } else { &s[hs..ae] };
            let authority_ok = if has_path {
                is_valid_bare_url_authority(raw_auth, plen == 4)
            } else {
                !raw_auth.is_empty()
            };
            if !authority_ok {
                scan = ae.max(hs);
                continue;
            }
            let (mut end, mut po, mut pc, mut bo, mut bc) = (ae, 0, 0, 0, 0);
            let mut in_path = false;
            let mut prev_c = s[..ae].chars().next_back();
            if has_path {
                while end < len {
                    let c = s[end..].chars().next().unwrap();
                    if !url_ch(c) || (c == ']' && bc >= bo) || (c == ')' && pc >= po) {
                        break;
                    }
                    if is_cjk_ideograph(c) {
                        let prev_allows_iri = in_path
                            && prev_c.is_some_and(|p| {
                                is_cjk_ideograph(p)
                                    || matches!(p, '/' | '=' | '#' | '_' | '-' | '&' | '%' | '?')
                            });
                        if !prev_allows_iri {
                            break;
                        }
                    }
                    if matches!(c, '/' | '?' | '#') {
                        in_path = true;
                    }
                    match c {
                        '(' => po += 1,
                        ')' => pc += 1,
                        '[' => bo += 1,
                        ']' => bc += 1,
                        _ => {}
                    }
                    prev_c = Some(c);
                    end += c.len_utf8();
                }
            }
            let u = trim_url(&s[scan..end], (po, pc), (bo, bc));
            if !u.is_empty()
                && bare_url_authority(u, plen)
                    .is_some_and(|a| is_valid_bare_url_authority(a, plen == 4))
                && let Some(url) = normalize_markdown_link(u)
            {
                if scan > cur {
                    out.push(InlineNode::Text(s[cur..scan].to_string()));
                }
                out.push(InlineNode::Link {
                    url,
                    label: vec![InlineNode::Text(u.to_string())],
                });
                (scan, cur) = (scan + u.len(), scan + u.len());
                continue;
            }
            scan = end.max(hs);
            continue;
        }
        scan += s[scan..].chars().next().unwrap().len_utf8();
    }
    if cur == 0 {
        out.push(InlineNode::Text(s));
    } else if cur < len {
        out.push(InlineNode::Text(s[cur..].to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_card_shows_line_numbers_at_3_lines_and_handles_untagged_blocks() {
        let short = parse_message("```\nlet a = 1;\nlet b = 2;\n```");
        assert_eq!(short.blocks.len(), 1);
        match &short.blocks[0] {
            MarkdownBlock::CodeCard {
                language,
                line_count,
                show_line_numbers,
                ..
            } => {
                assert_eq!(language, &None);
                assert_eq!(*line_count, 2);
                assert!(!show_line_numbers);
            }
            other => panic!("expected CodeCard, got {other:?}"),
        }

        let three = parse_message("```rust\nfn main() {\n    println!(\"hi\");\n}\n```");
        match &three.blocks[0] {
            MarkdownBlock::CodeCard {
                language,
                line_count,
                show_line_numbers,
                ..
            } => {
                assert_eq!(language.as_deref(), Some("rust"));
                assert_eq!(*line_count, 3);
                assert!(*show_line_numbers);
            }
            other => panic!("expected CodeCard, got {other:?}"),
        }
    }

    #[test]
    fn jumbo_emoji_messages_bypass_markdown_and_scale_40_32_26() {
        let one = parse_message("🔥");
        let m1 = one.jumbo_emoji.expect("single emoji");
        assert_eq!(m1.count, 1);
        assert_eq!(m1.resolve_font_size(14.0, 1.0), 40.0);

        let two = parse_message("👍 ✨");
        let m2 = two.jumbo_emoji.expect("two emojis");
        assert_eq!(m2.count, 2);
        assert_eq!(m2.resolve_font_size(14.0, 1.0), 32.0);

        let four = parse_message("🔥🚀🎯✨");
        let m4 = four.jumbo_emoji.expect("four emojis");
        assert_eq!(m4.count, 4);
        assert_eq!(m4.resolve_font_size(14.0, 1.0), 26.0);

        assert!(parse_message("🔥 hello").jumbo_emoji.is_none());
    }

    #[test]
    fn parses_structured_tables_task_lists_bare_urls_and_sanitizes_xss() {
        assert!(is_safe_link_url("https://oarchat.com/docs"));
        assert!(is_safe_link_url("HTTP://localhost:8091"));
        assert!(is_safe_link_url("mailto:hi@oarchat.com"));
        assert!(is_safe_link_url("oarchat://invite/ABCD1234"));
        assert_eq!(
            normalize_markdown_link("www.oarchat.com/pricing").as_deref(),
            Some("https://www.oarchat.com/pricing")
        );
        assert!(!is_safe_link_url("javascript:alert(1)"));
        assert!(!is_safe_link_url(
            "data:text/html,<script>alert(1)</script>"
        ));
        assert!(!is_safe_link_url("file:///etc/passwd"));

        let xss = parse_message("[click](javascript:alert(1)) and [ok](www.oarchat.com)");
        assert_eq!(
            xss.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("click and ".into()),
                InlineNode::Link {
                    url: "https://www.oarchat.com".into(),
                    label: vec![InlineNode::Text("ok".into())],
                },
            ])]
        );

        // Bare URL autolinking (https + www + trailing punctuation trimmed + CJK safe)
        let bare = parse_message("访问 https://oarchat.com/docs，或者 www.oarchat.com！@所有人");
        assert_eq!(
            bare.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("访问 ".into()),
                InlineNode::Link {
                    url: "https://oarchat.com/docs".into(),
                    label: vec![InlineNode::Text("https://oarchat.com/docs".into())],
                },
                InlineNode::Text("，或者 ".into()),
                InlineNode::Link {
                    url: "https://www.oarchat.com".into(),
                    label: vec![InlineNode::Text("www.oarchat.com".into())],
                },
                InlineNode::Text("！@所有人".into()),
            ])]
        );

        // Structured GFM table with alignments
        let tbl =
            parse_message("| Name | Score | Notes |\n|:---|:---:|---:|\n| Alice | **98** | `ok` |");
        assert_eq!(tbl.blocks.len(), 1);
        match &tbl.blocks[0] {
            MarkdownBlock::Table(data) => {
                assert_eq!(
                    data.alignments,
                    vec![
                        TableAlignment::Left,
                        TableAlignment::Center,
                        TableAlignment::Right
                    ]
                );
                assert_eq!(data.headers.len(), 3);
                assert_eq!(data.rows.len(), 1);
                assert_eq!(data.rows[0].len(), 3);
            }
            other => panic!("expected structured Table, got {other:?}"),
        }

        // GFM task list preserves checked state
        let tasks = parse_message("- [x] Done task\n- [ ] Pending task");
        match &tasks.blocks[0] {
            MarkdownBlock::List {
                ordered_start,
                items,
            } => {
                assert_eq!(*ordered_start, None);
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].checked, Some(true));
                assert_eq!(items[1].checked, Some(false));
            }
            other => panic!("expected Task List, got {other:?}"),
        }

        // Nested quotes
        let nested = parse_message("> outer\n>> inner");
        match &nested.blocks[0] {
            MarkdownBlock::BlockQuote(outer) => {
                assert_eq!(outer.len(), 2);
                assert!(matches!(outer[1], MarkdownBlock::BlockQuote(_)));
            }
            other => panic!("expected nested BlockQuote, got {other:?}"),
        }

        let generics = parse_message("Use Vec<String> with <token> safely");
        assert_eq!(
            generics.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Text(
                "Use Vec<String> with <token> safely".into()
            )])]
        );

        let inputs = vec![("1".to_string(), "hi".to_string())];
        let (empty, end) = parse_message_chunk(&inputs, 99, usize::MAX);
        assert!(empty.is_empty());
        assert_eq!(end, 1);
    }

    #[test]
    fn editor_toggles_all_9_modes_multiline_numbering_and_auto_closes_code_fence() {
        // Bold toggle on & off
        let r1 = apply_markdown("hello world", 6, 11, MarkdownMode::Bold);
        assert_eq!(r1.message, "hello **world**");
        assert_eq!((r1.sel_start_u16, r1.sel_end_u16), (8, 13));
        let r2 = apply_markdown(
            &r1.message,
            r1.sel_start_u16,
            r1.sel_end_u16,
            MarkdownMode::Bold,
        );
        assert_eq!(r2.message, "hello world");

        // Bold + Italic combined toggle
        let b = apply_markdown("hi", 0, 2, MarkdownMode::Bold);
        let bi = apply_markdown(
            &b.message,
            b.sel_start_u16,
            b.sel_end_u16,
            MarkdownMode::Italic,
        );
        assert_eq!(bi.message, "***hi***");
        let active = detect_active_markdown_modes(&bi.message, bi.sel_start_u16, bi.sel_end_u16);
        assert!(active.contains(MarkdownMode::Bold));
        assert!(active.contains(MarkdownMode::Italic));
        let only_b = apply_markdown(
            &bi.message,
            bi.sel_start_u16,
            bi.sel_end_u16,
            MarkdownMode::Italic,
        );
        assert_eq!(only_b.message, "**hi**");

        // Strike toggle
        let st = apply_markdown("old", 0, 3, MarkdownMode::Strike);
        assert_eq!(st.message, "~~old~~");
        let st_off = apply_markdown(
            &st.message,
            st.sel_start_u16,
            st.sel_end_u16,
            MarkdownMode::Strike,
        );
        assert_eq!(st_off.message, "old");

        // Heading uses Mattermost/Flutter `### ` and toggles off
        let h = apply_markdown("Title", 0, 5, MarkdownMode::Heading);
        assert_eq!(h.message, "### Title");
        assert!(
            detect_active_markdown_modes(&h.message, h.sel_start_u16, h.sel_end_u16)
                .contains(MarkdownMode::Heading)
        );
        let h_off = apply_markdown(
            &h.message,
            h.sel_start_u16,
            h.sel_end_u16,
            MarkdownMode::Heading,
        );
        assert_eq!(h_off.message, "Title");

        // Multiline ordered list numbers 1., 2., 3. and toggles cleanly off
        let ol = apply_markdown("alpha\nbeta\ngamma", 0, 16, MarkdownMode::Ol);
        assert_eq!(ol.message, "1. alpha\n2. beta\n3. gamma");
        let ol_off = apply_markdown(
            &ol.message,
            ol.sel_start_u16,
            ol.sel_end_u16,
            MarkdownMode::Ol,
        );
        assert_eq!(ol_off.message, "alpha\nbeta\ngamma");

        // Smart code: single-line inline vs multiline fenced
        let inline_c = apply_markdown("foo", 0, 3, MarkdownMode::Code);
        assert_eq!(inline_c.message, "`foo`");
        let fenced_c = apply_markdown("a\nb", 0, 3, MarkdownMode::Code);
        assert_eq!(fenced_c.message, "```\na\nb\n```");

        // Unclosed code fence detection + auto-close
        let unclosed = "```rust\nlet x = 1;";
        assert!(is_within_unclosed_code_block(
            unclosed,
            unclosed.encode_utf16().count()
        ));
        assert_eq!(
            close_unclosed_code_block_if_needed(unclosed),
            "```rust\nlet x = 1;\n```"
        );
        assert_eq!(
            close_unclosed_code_block_if_needed("```\nok\n```"),
            "```\nok\n```"
        );

        // UTF-16 CJK + emoji caret insertion
        let ins = insert_text_at_selection("你好世界", 2, 2, "🚀", false);
        assert_eq!(ins.message, "你好🚀世界");
        assert_eq!(ins.sel_start_u16, 4); // 2 CJK + 2 UTF-16 code units for 🚀
    }

    #[test]
    fn plain_text_from_markdown_strips_syntax_for_quote_previews() {
        assert_eq!(
            single_line_plain_text_from_markdown("**重点** `code` [设计稿](https://example.com)"),
            "重点 code 设计稿"
        );
        assert_eq!(
            single_line_plain_text_from_markdown("### 标题\n> 引用\n\n第一行\n第二行"),
            "标题 引用 第一行 第二行"
        );
        assert_eq!(
            single_line_plain_text_from_markdown("http://192.168.1.10:4321/zh/"),
            "http://192.168.1.10:4321/zh/"
        );
        assert_eq!(single_line_plain_text_from_markdown("👍🎉"), "👍🎉");
        assert_eq!(
            single_line_plain_text_from_markdown(
                "> [!WARNING] 发布提醒\n> 包含 ||剧透|| 与 $E=mc^2$"
            ),
            "发布提醒 包含 剧透 与 E=mc²"
        );
    }

    #[test]
    fn parses_callouts_details_spoilers_math_and_protects_currency() {
        // GitHub bare alert
        let note = parse_message("> [!NOTE]\n> Keep layouts on the 4pt grid.");
        assert!(matches!(
            note.blocks.as_slice(),
            [MarkdownBlock::Callout {
                kind: CalloutKind::Note,
                title: None,
                blocks
            }] if !blocks.is_empty()
        ));

        // Obsidian custom-title callout
        let warn = parse_message("> [!WARNING] Migration window\n> Freeze schema changes.");
        match &warn.blocks[0] {
            MarkdownBlock::Callout {
                kind,
                title,
                blocks,
            } => {
                assert_eq!(*kind, CalloutKind::Warning);
                assert_eq!(title.as_deref(), Some("Migration window"));
                assert_eq!(blocks.len(), 1);
            }
            other => panic!("expected Callout, got {other:?}"),
        }

        // Collapsible details via HTML tags & Zulip spoiler fence
        let det_html =
            parse_message("<details><summary>Stack trace</summary>\n\nLine 1\n</details>");
        match &det_html.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(summary, "Stack trace");
                assert_eq!(blocks.len(), 1);
            }
            other => panic!("expected Details from HTML, got {other:?}"),
        }
        let det_fence = parse_message("```spoiler Build logs\nAll **passed**\n```");
        match &det_fence.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(summary, "Build logs");
                assert_eq!(blocks.len(), 1);
            }
            other => panic!("expected Details from spoiler fence, got {other:?}"),
        }

        // Inline spoiler
        let sp = parse_message("Answer is ||42|| and `||code||` stays code");
        assert_eq!(
            sp.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("Answer is ".into()),
                InlineNode::Spoiler(vec![InlineNode::Text("42".into())]),
                InlineNode::Text(" and ".into()),
                InlineNode::Code("||code||".into()),
                InlineNode::Text(" stays code".into()),
            ])]
        );

        // Inline & display math + currency protection
        let m = parse_message(
            "Formula $E = mc^2$ and costs $5 and $10.\n\n$$\\sum_{i=1}^{n} x_i = \\frac{a+b}{2}$$",
        );
        assert!(
            matches!(&m.blocks[0], MarkdownBlock::Paragraph(nodes) if nodes.iter().any(|n| matches!(n, InlineNode::Math(t) if t == "E = mc^2")))
        );
        assert!(
            matches!(&m.blocks[0], MarkdownBlock::Paragraph(nodes) if !nodes.iter().any(|n| matches!(n, InlineNode::Math(t) if t.contains("5 and"))))
        );
        assert!(matches!(&m.blocks[1], MarkdownBlock::MathBlock(t) if t.contains("\\frac")));

        let pretty = format_latex_display(r"\sum_{i=1}^{n} \alpha_i + \frac{1}{2} \leq \infty");
        assert!(pretty.contains('∑'));
        assert!(pretty.contains('α'));
        assert!(pretty.contains("1/2"));
        assert!(pretty.contains('≤'));
        assert!(pretty.contains('∞'));
    }

    #[test]
    fn toggles_task_checkboxes_exports_tables_and_detects_spreadsheets_and_large_pastes() {
        let src = "```md\n- [ ] code block ignored\n```\n- [ ] First\n- [x] Second";
        let t0 = toggle_task_checkbox(src, 0).expect("toggle 0");
        assert!(t0.contains("```md\n- [ ] code block ignored\n```"));
        assert!(t0.contains("- [x] First\n- [x] Second"));
        let t1 = toggle_task_checkbox(&t0, 1).expect("toggle 1");
        assert!(t1.contains("- [x] First\n- [ ] Second"));
        assert!(toggle_task_checkbox(src, 5).is_none());

        let parsed = parse_message("| Name | Score |\n|:---|---:|\n| Alice, A | **98** |");
        let MarkdownBlock::Table(ref td) = parsed.blocks[0] else {
            panic!("expected table");
        };
        let md = table_to_markdown(td);
        assert!(md.contains("| Name | Score |"));
        assert!(md.contains("| :--- | ---: |"));
        assert!(md.contains("| Alice, A | **98** |"));
        let csv = table_to_csv(td);
        assert_eq!(csv, "Name,Score\n\"Alice, A\",98");

        let tsv = "Metric\tBefore\tAfter\nLatency\t48ms\t12ms";
        let conv = tsv_or_csv_to_markdown_table(tsv).expect("tsv converted");
        assert!(conv.contains("| Metric | Before | After |"));
        assert!(conv.contains("| Latency | 48ms | 12ms |"));
        assert!(tsv_or_csv_to_markdown_table("Just a normal sentence, with a comma.").is_none());

        let big_code: String = (0..22).map(|i| format!("let line_{i} = {i};\n")).collect();
        assert!(should_suggest_code_attachment(&big_code));
        assert_eq!(
            suggest_code_filename("pub fn main() {\n    println!(\"hi\");\n}"),
            "snippet.rs"
        );
        assert_eq!(
            suggest_code_filename("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@"),
            "snippet.diff"
        );

        // Cross-node inline spoiler (`||**bold** secret||`)
        let cross_sp = parse_message("See ||**bold** and `code` secret|| now");
        assert_eq!(
            cross_sp.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("See ".into()),
                InlineNode::Spoiler(vec![
                    InlineNode::Strong(vec![InlineNode::Text("bold".into())]),
                    InlineNode::Text(" and ".into()),
                    InlineNode::Code("code".into()),
                    InlineNode::Text(" secret".into()),
                ]),
                InlineNode::Text(" now".into()),
            ])]
        );

        // Smart inline link chips
        assert_eq!(
            detect_smart_link_chip("https://github.com/longbridge/nsh/pull/42"),
            Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubPr,
                badge: "PR",
                label: "longbridge/nsh#42".into(),
            })
        );
        assert_eq!(
            detect_smart_link_chip("https://github.com/longbridge/nsh/issues/99"),
            Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubIssue,
                badge: "Issue",
                label: "longbridge/nsh#99".into(),
            })
        );
        assert_eq!(
            detect_smart_link_chip("https://github.com/longbridge/nsh/commit/abcdef1234567890"),
            Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubCommit,
                badge: "Commit",
                label: "longbridge/nsh@abcdef1".into(),
            })
        );
        assert_eq!(
            detect_smart_link_chip("https://linear.app/oarchat/issue/ENG-321/markdown-upgrade"),
            Some(SmartLinkChip {
                kind: SmartLinkKind::LinearIssue,
                badge: "Linear",
                label: "ENG-321".into(),
            })
        );
        assert_eq!(
            detect_smart_link_chip("https://www.figma.com/design/abc123/Quiet-Precision-v5"),
            Some(SmartLinkChip {
                kind: SmartLinkKind::Figma,
                badge: "Figma",
                label: "Quiet Precision v5".into(),
            })
        );
        assert!(detect_smart_link_chip("https://example.com/docs").is_none());

        // WYSIWYG unescape preserves code blocks/spans while restoring callouts, spoilers, and details
        let raw_escaped = "> \\[!NOTE\\] Heading\n> body with \\|\\|hidden\\|\\| and `\\|\\|code\\|\\|`\n\n\\<details>\\<summary>Logs\\</summary>\n\n```md\n> \\[!NOTE\\]\n```";
        let unescaped = unescape_wysiwyg_extensions(raw_escaped);
        assert!(unescaped.contains("> [!NOTE] Heading"));
        assert!(unescaped.contains("||hidden||"));
        assert!(unescaped.contains("`\\|\\|code\\|\\|`"));
        assert!(unescaped.contains("<details><summary>Logs</summary>"));
        assert!(unescaped.contains("```md\n> \\[!NOTE\\]\n```"));
    }

    #[test]
    fn ocr_markdown_regressions_details_spoilers_math_tasks_unescape_and_callout_spacing() {
        // H2a: `</details>` inside open quote must NEVER pop BCont::Root or wipe prior message content
        let nested_close = "Hello\n\n<details>\n<summary>Info</summary>\n\n> quoted\n> </details>";
        let parsed = parse_message(nested_close);
        assert!(
            parsed.blocks.len() >= 2,
            "prior paragraph + details must survive unclosed quote closing details, got {:?}",
            parsed.blocks
        );
        assert!(matches!(parsed.blocks[0], MarkdownBlock::Paragraph(_)));
        assert!(matches!(parsed.blocks[1], MarkdownBlock::Details { .. }));

        // H2b: `<details>\n<summary>Logs</summary>\nAll **passed**\n</details>` without blank line parses Markdown
        let tight_details = "<details>\n<summary>Logs</summary>\nAll **passed**\n</details>";
        let parsed_tight = parse_message(tight_details);
        assert_eq!(parsed_tight.blocks.len(), 1);
        match &parsed_tight.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(summary, "Logs");
                assert_eq!(
                    blocks,
                    &vec![MarkdownBlock::Paragraph(vec![
                        InlineNode::Text("All ".into()),
                        InlineNode::Strong(vec![InlineNode::Text("passed".into())]),
                    ])]
                );
            }
            other => panic!("expected Details with parsed Strong inner, got {other:?}"),
        }

        // H2c: `<details_log>` must NOT match `<details`, and trailing text after `</details>` survives
        let fake_tag = "<details_log>ignored</details_log>";
        let parsed_fake = parse_message(fake_tag);
        assert!(
            !parsed_fake
                .blocks
                .iter()
                .any(|b| matches!(b, MarkdownBlock::Details { .. })),
            "<details_log> must not be parsed as Details"
        );
        let trailing = "<details><summary>S</summary>Inner</details> Trailing";
        let parsed_trail = parse_message(trailing);
        assert_eq!(parsed_trail.blocks.len(), 2);
        assert!(matches!(
            parsed_trail.blocks[0],
            MarkdownBlock::Details { .. }
        ));
        assert!(matches!(
            parsed_trail.blocks[1],
            MarkdownBlock::Paragraph(_)
        ));

        // H3: spoilers wrapping bare URLs (both trailing and leading) keep spoiler intact + autolinked
        let sp_trail = parse_message("||Check https://example.com/secret||");
        assert_eq!(
            sp_trail.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Spoiler(vec![
                InlineNode::Text("Check ".into()),
                InlineNode::Link {
                    url: "https://example.com/secret".into(),
                    label: vec![InlineNode::Text("https://example.com/secret".into())],
                },
            ])])]
        );
        let sp_lead = parse_message("||https://example.com/secret||");
        assert_eq!(
            sp_lead.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Spoiler(vec![
                InlineNode::Link {
                    url: "https://example.com/secret".into(),
                    label: vec![InlineNode::Text("https://example.com/secret".into())],
                },
            ])])]
        );

        // H4: toggle_task_checkbox accounts for tasks inside fenced details/spoiler AND tight HTML details
        let fenced_tasks = "```details Checklist\n- [ ] Inner task\n```\n\n- [ ] Outer task";
        let t0 = toggle_task_checkbox(fenced_tasks, 0).expect("toggle inner fenced task");
        assert!(t0.contains("- [x] Inner task"));
        assert!(t0.contains("- [ ] Outer task"));
        let t1 = toggle_task_checkbox(fenced_tasks, 1).expect("toggle outer task after fence");
        assert!(t1.contains("- [ ] Inner task"));
        assert!(t1.contains("- [x] Outer task"));

        let html_tasks =
            "<details>\n<summary>Tasks</summary>\n- [ ] Html inner\n</details>\n\n- [ ] Html outer";
        let ht0 = toggle_task_checkbox(html_tasks, 0).expect("toggle html inner task");
        assert!(ht0.contains("- [x] Html inner"));
        assert!(ht0.contains("- [ ] Html outer"));
        let ht1 = toggle_task_checkbox(html_tasks, 1).expect("toggle html outer task");
        assert!(ht1.contains("- [ ] Html inner"));
        assert!(ht1.contains("- [x] Html outer"));

        // M1: DisplayMath inside GFM table cells or headings degrades to InlineNode::Math instead of dropping
        let tbl_math = parse_message("| Formula |\n| --- |\n| $$E=mc^2$$ |");
        match &tbl_math.blocks[0] {
            MarkdownBlock::Table(td) => {
                assert_eq!(td.rows.len(), 1);
                assert_eq!(td.rows[0][0], vec![InlineNode::Math("E=mc^2".into())]);
            }
            other => panic!("expected Table preserving cell math, got {other:?}"),
        }

        // M2: unescape_wysiwyg_extensions follows CommonMark exact backtick runs, spans code, and ignores invalid fences
        let tricky_code = "``a ``` `` `\\|\\|keep\\|\\|` \\|\\|**bold** `code`\\|\\|";
        let u1 = unescape_wysiwyg_extensions(tricky_code);
        assert!(
            u1.contains("``a ``` ``"),
            "multi-backtick span intact: {u1}"
        );
        assert!(
            u1.contains("`\\|\\|keep\\|\\|`"),
            "inline code preserved: {u1}"
        );
        assert!(
            u1.contains("||**bold** `code`||"),
            "spoiler across inline code restored: {u1}"
        );

        let inline_triple = "``` `x` ```\n\\|\\|after\\|\\|";
        let u2 = unescape_wysiwyg_extensions(inline_triple);
        assert!(
            u2.contains("||after||"),
            "single-line triple-backtick code span must not lock fence state: {u2}"
        );

        // M3: Obsidian custom callout title preserves space before inline formatted nodes
        let callout = parse_message("> [!NOTE] Check **Important** window\n> body");
        match &callout.blocks[0] {
            MarkdownBlock::Callout { title, .. } => {
                assert_eq!(title.as_deref(), Some("Check Important window"));
            }
            other => panic!("expected Callout with spaced custom title, got {other:?}"),
        }
    }

    #[test]
    fn review_pass2_markdown_depth_cap_nested_details_unescape_table_plain_latex_and_figma() {
        // P1-1a: Deeply nested <details> and ```details must never stack overflow
        let deep_html = format!(
            "{}leaf{}",
            "<details><summary>L</summary>\n".repeat(200),
            "\n</details>".repeat(200)
        );
        let parsed_deep_html = parse_message(&deep_html);
        assert!(!parsed_deep_html.blocks.is_empty());

        let mut deep_fenced = String::new();
        for i in 0..200 {
            let ticks = "`".repeat(3 + (200 - i));
            deep_fenced.push_str(&ticks);
            deep_fenced.push_str("details Layer\n");
        }
        deep_fenced.push_str("- [ ] Deep leaf\n");
        for i in (0..200).rev() {
            let ticks = "`".repeat(3 + (200 - i));
            deep_fenced.push_str(&ticks);
            deep_fenced.push('\n');
        }
        let parsed_deep_fenced = parse_message(&deep_fenced);
        assert!(!parsed_deep_fenced.blocks.is_empty());
        let _ = toggle_task_checkbox(&deep_html, 0);
        let _ = toggle_task_checkbox(&deep_fenced, 0);

        // P1-1b: Nested <details> balances closing tags without premature truncation & aligns task_idx
        let nested_html = "<details><summary>Outer</summary>\n<details><summary>Inner</summary>\n- [ ] Inner task\n</details>\n- [ ] After inner\n</details>\n\n- [ ] Outside";
        let parsed_nested = parse_message(nested_html);
        assert_eq!(
            parsed_nested.blocks.len(),
            2,
            "nested <details> must yield 1 outer Details + 1 outside task list, got {:?}",
            parsed_nested.blocks
        );
        assert!(
            matches!(&parsed_nested.blocks[1], MarkdownBlock::List { items, .. } if items.len() == 1 && items[0].checked == Some(false)),
            "outside block must be a task list, got {:?}",
            parsed_nested.blocks[1]
        );
        match &parsed_nested.blocks[0] {
            MarkdownBlock::Details {
                summary, blocks, ..
            } => {
                assert_eq!(summary, "Outer");
                assert_eq!(
                    blocks.len(),
                    2,
                    "outer details must contain inner Details + trailing task list, got {blocks:?}"
                );
                assert!(
                    matches!(&blocks[0], MarkdownBlock::Details { summary, .. } if summary == "Inner")
                );
            }
            other => panic!("expected outer Details, got {other:?}"),
        }
        let nt0 = toggle_task_checkbox(nested_html, 0).expect("toggle task 0 (inner)");
        assert!(
            nt0.contains("- [x] Inner task")
                && nt0.contains("- [ ] After inner")
                && nt0.contains("- [ ] Outside")
        );
        let nt1 = toggle_task_checkbox(nested_html, 1).expect("toggle task 1 (after inner)");
        assert!(
            nt1.contains("- [ ] Inner task")
                && nt1.contains("- [x] After inner")
                && nt1.contains("- [ ] Outside")
        );
        let nt2 = toggle_task_checkbox(nested_html, 2).expect("toggle task 2 (outside)");
        assert!(
            nt2.contains("- [ ] Inner task")
                && nt2.contains("- [ ] After inner")
                && nt2.contains("- [x] Outside")
        );

        // Same-slice inline nested <details> must balance tags instead of truncating at the first </details>
        let inline_nested = "<details><summary>Outer</summary><details><summary>Inner</summary>body</details>tail</details>";
        let parsed_inline_nested = parse_message(inline_nested);
        assert_eq!(parsed_inline_nested.blocks.len(), 1);
        match &parsed_inline_nested.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(summary, "Outer");
                assert!(
                    blocks.len() >= 2
                        && matches!(&blocks[0], MarkdownBlock::Details { summary, .. } if summary == "Inner"),
                    "same-slice nested <details> must keep inner Details + outer tail inside Outer, got {blocks:?}"
                );
            }
            other => panic!("expected balanced outer Details, got {other:?}"),
        }

        // P2-1: Multi-level blockquote callout unescaping (`> > \[!NOTE\]`)
        let nested_callout = unescape_wysiwyg_extensions("> > \\[!NOTE\\] Nested\n> > body");
        assert_eq!(nested_callout, "> > [!NOTE] Nested\n> > body");

        // P2-2: 4-space indented ``` inside a fenced code block must NOT close the fence
        let indented_fence =
            "```md\n    ```\n\\|\\|stay escaped\\|\\|\n```\n\\|\\|outside spoiler\\|\\|";
        let unescaped = unescape_wysiwyg_extensions(indented_fence);
        assert!(
            unescaped.contains("\\|\\|stay escaped\\|\\|"),
            "4-space indented fence must not close outer code fence: {unescaped}"
        );
        assert!(
            unescaped.contains("||outside spoiler||"),
            "text after real closing fence must unescape: {unescaped}"
        );

        // P2-3: table_to_markdown escapes URL `|` / `)` and escalates backticks / strips newlines in code
        let td = TableData {
            headers: vec![
                vec![InlineNode::Text("Link".into())],
                vec![InlineNode::Text("Code".into())],
            ],
            alignments: vec![TableAlignment::None, TableAlignment::None],
            rows: vec![vec![
                vec![InlineNode::Link {
                    url: "https://example.com/a|b(c)".into(),
                    label: vec![InlineNode::Text("Doc".into())],
                }],
                vec![InlineNode::Code("a `b` | c\nd".into())],
            ]],
        };
        let md_tbl = table_to_markdown(&td);
        assert!(
            md_tbl.contains("https://example.com/a%7Cb%28c%29"),
            "table_to_markdown must percent-encode | and () in URLs: {md_tbl}"
        );
        assert!(
            md_tbl.contains("``a `b` \\| c d``"),
            "table_to_markdown must escalate backticks, escape |, and flatten newlines in inline code: {md_tbl}"
        );
        let reparsed_tbl = parse_message(&md_tbl);
        assert!(
            matches!(&reparsed_tbl.blocks[0], MarkdownBlock::Table(t) if t.rows.len() == 1 && t.rows[0].len() == 2),
            "re-parsing copied table markdown must keep exact 2 columns: {reparsed_tbl:?}"
        );

        // P2-4-md: plain_text_from_markdown strips ordered lists & Setext underlines; empty LaTeX \hat{} emits no dangling mark
        let ol_plain = plain_text_from_markdown("1. Alpha\n2. Beta");
        assert!(
            !ol_plain.contains("1.") && ol_plain.contains("Alpha") && ol_plain.contains("Beta"),
            "ordered list marker must be flattened in plain text: {ol_plain:?}"
        );
        let setext_plain = plain_text_from_markdown("Release Notes\n===");
        assert!(
            !setext_plain.contains("===") && setext_plain.contains("Release Notes"),
            "Setext underline must be stripped in plain text: {setext_plain:?}"
        );
        let tex_empty = format_latex_display(r"\hat{} \bar{} \hat{x}");
        assert!(
            !tex_empty.starts_with('\u{0302}')
                && !tex_empty.contains(" \u{0304}")
                && tex_empty.contains("x\u{0302}"),
            "empty \\hat{{}}/\\bar{{}} must not emit dangling combining diacritics: {tex_empty:?}"
        );

        // P3-2-figma: Percent-encoded UTF-8 Figma link title is decoded cleanly
        let chip = detect_smart_link_chip(
            "https://www.figma.com/design/abc123/%E8%AE%BE%E8%AE%A1-%E7%A8%BF?node-id=1-2",
        )
        .expect("Figma smart chip");
        assert_eq!(chip.kind, SmartLinkKind::Figma);
        assert_eq!(chip.label, "设计 稿");
    }

    #[test]
    fn ocr_pass3_blockquote_details_tasks_unescape_tags_and_entities() {
        // M1: Blockquote-wrapped <details> containing a fenced code block with `- [ ]` must keep task indices aligned
        let bq_html = "> <details>\n> <summary>清单</summary>\n> ```\n> - [ ] 代码块内示例\n> ```\n> - [ ] 折叠块内真实待办\n> </details>\n\n- [ ] 外部待办";
        let t0 = toggle_task_checkbox(bq_html, 0).expect("toggle task 0 inside quoted details");
        assert!(
            t0.contains("> - [ ] 代码块内示例")
                && t0.contains("> - [x] 折叠块内真实待办")
                && t0.contains("\n- [ ] 外部待办"),
            "M1: task 0 must toggle real task inside quoted details, not code block or outer task:\n{t0}"
        );
        let t1 = toggle_task_checkbox(bq_html, 1).expect("toggle task 1 outside quoted details");
        assert!(
            t1.contains("> - [ ] 代码块内示例")
                && t1.contains("> - [ ] 折叠块内真实待办")
                && t1.contains("\n- [x] 外部待办"),
            "M1: task 1 must toggle outer task:\n{t1}"
        );

        let bq_fenced = "> ````details 清单\n> ```\n> - [ ] 代码示例\n> ```\n> - [ ] 真实待办\n> ````\n\n- [ ] 外部";
        let ft0 =
            toggle_task_checkbox(bq_fenced, 0).expect("toggle task 0 inside quoted fenced details");
        assert!(
            ft0.contains("> - [ ] 代码示例")
                && ft0.contains("> - [x] 真实待办")
                && ft0.contains("\n- [ ] 外部"),
            "M1: quoted fenced details task 0 must stay aligned:\n{ft0}"
        );

        // L4: Case-insensitive details/summary unescape with arbitrary attributes and backslash parity check
        assert_eq!(
            unescape_wysiwyg_extensions(
                r#"\<DETAILS open id="x">\<SUMMARY class="a">T\</SUMMARY>\</Details>"#
            ),
            r#"<DETAILS open id="x"><SUMMARY class="a">T</SUMMARY></Details>"#
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"\\<details> literal and \\\<details> escaped"),
            r"\\<details> literal and \\<details> escaped"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"\<div>keep</div>"),
            r"\<div>keep</div>"
        );

        // L5: plain_text_from_markdown decodes HTML entities even when no other Markdown syntax is present
        assert_eq!(
            plain_text_from_markdown("AT&amp;T &lt;dev&gt;"),
            "AT&T <dev>"
        );
    }

    #[test]
    fn ocr_pass4_ordered_list_nested_details_task_checkboxes() {
        // R2-L1: 4-space continuation indent in ordered list (`10. <details>`) must not turn
        // fenced code blocks inside <details> into indented code blocks that swallow real tasks.
        let ol_details = "10. <details>\n    <summary>列表折叠</summary>\n    ```\n    - [ ] 代码内假待办\n    ```\n    - [ ] 列表折叠真待办\n    </details>\n\n- [ ] 外部待办";
        let t0 = toggle_task_checkbox(ol_details, 0)
            .expect("toggle task 0 inside 4-space ordered list details");
        assert!(
            t0.contains("    - [ ] 代码内假待办")
                && t0.contains("    - [x] 列表折叠真待办")
                && t0.contains("\n- [ ] 外部待办"),
            "R2-L1: task 0 in `10. <details>` must toggle real task, not code block:\n{t0}"
        );
        let t1 = toggle_task_checkbox(ol_details, 1)
            .expect("toggle task 1 outside 4-space ordered list details");
        assert!(
            t1.contains("    - [ ] 代码内假待办")
                && t1.contains("    - [ ] 列表折叠真待办")
                && t1.contains("\n- [x] 外部待办"),
            "R2-L1: task 1 outside `10. <details>` must toggle outer task:\n{t1}"
        );

        let ol_bq_details = "10. > <details>\n    > <summary>混合容器</summary>\n    > ```\n    > - [ ] 代码内假待办\n    > ```\n    > - [ ] 混合容器真待办\n    > </details>\n\n- [ ] 外部待办";
        let m0 =
            toggle_task_checkbox(ol_bq_details, 0).expect("toggle task 0 inside `10. > <details>`");
        assert!(
            m0.contains("    > - [ ] 代码内假待办")
                && m0.contains("    > - [x] 混合容器真待办")
                && m0.contains("\n- [ ] 外部待办"),
            "R2-L1: task 0 in `10. > <details>` must stay aligned:\n{m0}"
        );
    }

    #[test]
    fn security_audit_csv_formula_sibling_details_nesting_and_latex_caps() {
        // M1: CSV table export neutralizes formula cells (headers, rows, leading whitespace/control chars)
        let td = TableData {
            alignments: vec![TableAlignment::None; 5],
            headers: vec![
                vec![InlineNode::Text("=SUM(A1:A2)".into())],
                vec![InlineNode::Text("Normal".into())],
                vec![InlineNode::Text("+cmd|' /C calc'!A0".into())],
                vec![InlineNode::Text("-2+3".into())],
                vec![InlineNode::Text("@SUM(1+1)".into())],
            ],
            rows: vec![vec![
                vec![InlineNode::Text("  =1+1".into())],
                vec![InlineNode::Text("\t1+1".into())],
                vec![InlineNode::Text("\x00=1+1".into())],
                vec![InlineNode::Text("safe, value".into())],
                vec![InlineNode::Text("ok".into())],
            ]],
        };
        let csv = table_to_csv(&td);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("'=SUM(A1:A2),Normal,'+cmd"));
        assert!(lines[0].contains(",'-2+3,'@SUM(1+1)"));
        assert!(lines[1].starts_with("'=1+1,'1+1,'\x00=1+1,\"safe, value\",ok"));

        // M40: Thousands of consecutive sibling `<details>` must NOT stack-overflow or go quadratic
        let sibling_details = "<details><summary>S</summary>x</details>".repeat(1500);
        let parsed = parse_message(&sibling_details);
        assert!(parsed.blocks.len() >= 100);
        let _ = toggle_task_checkbox(&sibling_details, 0);

        // M41: Deeply nested blockquotes, lists, and inline wrappers must not overflow stack or Drop
        let deep_bq = format!("{}leaf", "> ".repeat(2000));
        let parsed_bq = parse_message(&deep_bq);
        assert!(!parsed_bq.blocks.is_empty());
        assert_eq!(plain_text_from_markdown(&deep_bq), "leaf");

        let deep_inline = format!("{}leaf{}", "*".repeat(1000), "*".repeat(1000));
        let parsed_in = parse_message(&deep_inline);
        assert!(!parsed_in.blocks.is_empty());
        assert!(plain_text_from_markdown(&deep_inline).contains("leaf"));

        // L28: Deeply nested LaTeX formatting must not overflow stack
        let deep_tex = format!("{}x{}", r"\sqrt{".repeat(2000), "}".repeat(2000));
        let rendered_tex = format_latex_display(&deep_tex);
        assert!(rendered_tex.contains('x'));
    }

    #[test]
    fn ocr_delegate_unterminated_sibling_details_does_not_spin() {
        // A handled `<details>` followed by an unterminated `<details …` (no `>`)
        // used to reset `pos` to the same offset forever (remote client hang).
        for raw in [
            "<details><summary>S</summary>x</details><details foo",
            "<details><summary>a</summary>b</details>hi <details x",
        ] {
            let parsed = parse_message(raw);
            assert!(!parsed.blocks.is_empty(), "{raw}");
        }
    }

    #[test]
    fn bare_urls_preserve_query_ampersands_underscores_entities_cjk_and_wysiwyg_escapes() {
        // 1. WYSIWYG serializer backslash escapes inside bare URLs (`\&`, `\_`, `\~`, `\*`)
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE\&s=46"
            ),
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"https://mp.weixin.qq.com/s?\_\_biz=MzA1\&mid=265\&idx=1\&sn=abc\_def#rd"
            ),
            "https://mp.weixin.qq.com/s?__biz=MzA1&mid=265&idx=1&sn=abc_def#rd"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"`https://x.com/?a=1\&s=46` \|\|https://x.com/?a=1\&s=46\|\|"
            ),
            r"`https://x.com/?a=1\&s=46` ||https://x.com/?a=1&s=46||"
        );

        // 2. X / Twitter URL with `&s=46` (both clean AND legacy `\&s=46` stored in DB!)
        for raw in [
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46",
            r"https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE\&s=46",
        ] {
            let parsed = parse_message(raw);
            assert_eq!(
                parsed.blocks,
                vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                    url: "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46".into(),
                    label: vec![InlineNode::Text(
                        "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46".into()
                    )],
                }])],
                "URL must never split at &s=46 for input {raw}"
            );
        }

        // 3. WeChat multi-param URL with paired `__` and `&`, plus HTML-entity-like params (`&copy=1&reg=2`)
        let wechat = "https://mp.weixin.qq.com/s?__biz=MzA1&mid=265&idx=1&sn=abc_def_ghi&__x=1&copy=1&reg=2#rd";
        let parsed_wx = parse_message(wechat);
        assert_eq!(
            parsed_wx.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: wechat.into(),
                label: vec![InlineNode::Text(wechat.into())],
            }])]
        );

        // 4. URLs containing `~`, `*`, `$` must not be mangled into strikethrough/emphasis/math
        let tricky = "https://example.com/~alice/~bob/a*b*c?p=$10&q=$20&r=1";
        assert_eq!(
            parse_message(tricky).blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: tricky.into(),
                label: vec![InlineNode::Text(tricky.into())],
            }])]
        );

        // 5. CJK boundary + CJK path IRI + trailing CJK punctuation
        let cjk = parse_message("看这个https://zh.wikipedia.org/wiki/量子计算?a=1&b=2，真不错！");
        assert_eq!(
            cjk.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("看这个".into()),
                InlineNode::Link {
                    url: "https://zh.wikipedia.org/wiki/量子计算?a=1&b=2".into(),
                    label: vec![InlineNode::Text(
                        "https://zh.wikipedia.org/wiki/量子计算?a=1&b=2".into()
                    )],
                },
                InlineNode::Text("，真不错！".into()),
            ])]
        );

        // 6. Outer Markdown formatting (`**...**`, `||...||`) stays intact around query-param URLs
        let bold_url = parse_message("**https://x.com/a/status/1?a=1&s=46**");
        assert_eq!(
            bold_url.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Strong(vec![
                InlineNode::Link {
                    url: "https://x.com/a/status/1?a=1&s=46".into(),
                    label: vec![InlineNode::Text("https://x.com/a/status/1?a=1&s=46".into())],
                }
            ])])]
        );
        let sp_url = parse_message("||Check https://example.com/secret?a=1&b=2||");
        assert_eq!(
            sp_url.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Spoiler(vec![
                InlineNode::Text("Check ".into()),
                InlineNode::Link {
                    url: "https://example.com/secret?a=1&b=2".into(),
                    label: vec![InlineNode::Text(
                        "https://example.com/secret?a=1&b=2".into()
                    )],
                },
            ])])]
        );

        // 7. Trailing underscores in bare URLs (e.g. `https://x.com/OpenBot_`) must NEVER
        //    be trimmed by earlier intraword `_`, code spans, closed emphasis, or earlier URLs,
        //    while genuine wrapping emphasis (`_https://x.com/OpenBot__`) trims only the closing `_`.
        for (input, expected_url) in [
            ("https://x.com/OpenBot_", "https://x.com/OpenBot_"),
            (r"https://x.com/OpenBot\_", "https://x.com/OpenBot_"),
            ("prod_demo https://x.com/OpenBot_", "https://x.com/OpenBot_"),
            ("`my_var` https://x.com/OpenBot_", "https://x.com/OpenBot_"),
            ("_done_ https://x.com/OpenBot_", "https://x.com/OpenBot_"),
            (
                "https://x.com/foo_bar https://x.com/OpenBot_",
                "https://x.com/OpenBot_",
            ),
        ] {
            let parsed = parse_message(input);
            let links: Vec<String> = match &parsed.blocks[0] {
                MarkdownBlock::Paragraph(nodes) => nodes
                    .iter()
                    .filter_map(|n| match n {
                        InlineNode::Link { url, .. } => Some(url.clone()),
                        _ => None,
                    })
                    .collect(),
                other => panic!("unexpected block for {input:?}: {other:?}"),
            };
            assert!(
                links.contains(&expected_url.to_string()),
                "trailing underscore URL lost for {input:?}, got links={links:?}"
            );
        }
        let italic_trailing_under = parse_message("_https://x.com/OpenBot__");
        assert_eq!(
            italic_trailing_under.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Emphasis(vec![
                InlineNode::Link {
                    url: "https://x.com/OpenBot_".into(),
                    label: vec![InlineNode::Text("https://x.com/OpenBot_".into())],
                }
            ])])]
        );
    }

    #[test]
    fn explicit_links_ref_defs_and_code_blocks_preserve_urls_without_sentinel_leak() {
        // 1. Explicit Markdown link whose label is also a URL (`[https://a.example/](https://b.example/)`)
        let explicit = parse_message("[https://a.example/](https://b.example/)");
        assert_eq!(
            explicit.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://b.example/".into(),
                label: vec![InlineNode::Text("https://a.example/".into())],
            }])]
        );

        let explicit_amp =
            parse_message("[https://a.example/?x=1&y=2](https://b.example/?a=3&b=4)");
        assert_eq!(
            explicit_amp.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://b.example/?a=3&b=4".into(),
                label: vec![InlineNode::Text("https://a.example/?x=1&y=2".into())],
            }])]
        );

        // 2. Link reference definition with `&` query params
        let ref_def = parse_message("[docs]: https://a.example/path?a=1&b=2\n\n[Read docs][docs]");
        assert_eq!(
            ref_def.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://a.example/path?a=1&b=2".into(),
                label: vec![InlineNode::Text("Read docs".into())],
            }])]
        );

        // 3. Indented code block containing `&` URL must NOT leak sentinel placeholder
        let indented = parse_message("    https://example.com/api?a=1&b=2");
        assert_eq!(indented.blocks.len(), 1);
        match &indented.blocks[0] {
            MarkdownBlock::CodeCard { code, .. } => {
                assert_eq!(code.trim(), "https://example.com/api?a=1&b=2");
                assert!(!code.contains(URL_SENTINEL_START));
            }
            other => panic!("expected CodeCard for indented code block, got {other:?}"),
        }

        // 4. Fenced code block inside a blockquote containing `&` URL
        let quoted_code = parse_message("> ```\n> https://example.com/q?a=1&b=2\n> ```");
        assert_eq!(quoted_code.blocks.len(), 1);
        match &quoted_code.blocks[0] {
            MarkdownBlock::BlockQuote(inner) => match &inner[0] {
                MarkdownBlock::CodeCard { code, .. } => {
                    assert_eq!(code.trim(), "https://example.com/q?a=1&b=2");
                    assert!(!code.contains(URL_SENTINEL_START));
                }
                other => panic!("expected CodeCard inside BlockQuote, got {other:?}"),
            },
            other => panic!("expected BlockQuote, got {other:?}"),
        }

        // 5. Multi-line inline code span containing `&` URL
        let multiline_inline = parse_message("`prefix\nhttps://example.com/ml?a=1&b=2\nsuffix`");
        assert_eq!(multiline_inline.blocks.len(), 1);
        match &multiline_inline.blocks[0] {
            MarkdownBlock::Paragraph(inlines) => match &inlines[0] {
                InlineNode::Code(code) => {
                    assert!(
                        code.contains("https://example.com/ml?a=1&b=2"),
                        "multi-line inline code must preserve URL verbatim: {code:?}"
                    );
                    assert!(!code.contains(URL_SENTINEL_START));
                }
                other => panic!("expected InlineNode::Code, got {other:?}"),
            },
            other => panic!("expected Paragraph, got {other:?}"),
        }
    }

    fn collect_links_and_assert_no_sentinels(parsed: &ParsedMessageContent) -> Vec<String> {
        let mut links = Vec::new();
        let check_str = |s: &str| {
            assert!(
                !s.contains(URL_SENTINEL_START) && !s.contains(URL_SENTINEL_END),
                "raw URL sentinel leaked into AST string: {s:?}"
            );
        };
        let mut inline_stack: Vec<&InlineNode> = Vec::new();
        let mut block_stack: Vec<&MarkdownBlock> = parsed.blocks.iter().collect();
        while let Some(blk) = block_stack.pop() {
            match blk {
                MarkdownBlock::Paragraph(v) | MarkdownBlock::Heading { inlines: v, .. } => {
                    inline_stack.extend(v.iter());
                }
                MarkdownBlock::CodeCard { code, language, .. } => {
                    check_str(code);
                    if let Some(lang) = language {
                        check_str(lang);
                    }
                }
                MarkdownBlock::BlockQuote(bs) => block_stack.extend(bs.iter()),
                MarkdownBlock::Callout { title, blocks, .. } => {
                    if let Some(t) = title {
                        check_str(t);
                    }
                    block_stack.extend(blocks.iter());
                }
                MarkdownBlock::Details { summary, blocks } => {
                    check_str(summary);
                    block_stack.extend(blocks.iter());
                }
                MarkdownBlock::MathBlock(tex) => check_str(tex),
                MarkdownBlock::List { items, .. } => {
                    for it in items {
                        block_stack.extend(it.blocks.iter());
                    }
                }
                MarkdownBlock::Table(td) => {
                    for cell in &td.headers {
                        inline_stack.extend(cell.iter());
                    }
                    for row in &td.rows {
                        for cell in row {
                            inline_stack.extend(cell.iter());
                        }
                    }
                }
                MarkdownBlock::ThematicBreak => {}
            }
            while let Some(inl) = inline_stack.pop() {
                match inl {
                    InlineNode::Text(s) | InlineNode::Code(s) | InlineNode::Math(s) => {
                        check_str(s);
                    }
                    InlineNode::Strong(v)
                    | InlineNode::Emphasis(v)
                    | InlineNode::Strikethrough(v)
                    | InlineNode::Spoiler(v) => inline_stack.extend(v.iter()),
                    InlineNode::Link { url, label } => {
                        check_str(url);
                        links.push(url.clone());
                        inline_stack.extend(label.iter());
                    }
                    InlineNode::SoftBreak | InlineNode::HardBreak => {}
                }
            }
        }
        links
    }

    fn assert_no_sentinels_in_ast(parsed: &ParsedMessageContent) {
        let _ = collect_links_and_assert_no_sentinels(parsed);
    }

    #[test]
    fn audit_bare_url_prescan_linear_time_under_adversarial_backticks_brackets_and_angles() {
        // 1. Multi-thousand-line paragraph with inline code on every line + URL at the end:
        // must NOT allocate O(N^2) via `.join("\n")`.
        let mut many_lines = String::with_capacity(64 * 1024);
        for i in 0..4000 {
            many_lines.push_str("`code_");
            many_lines.push_str(&i.to_string());
            many_lines.push_str("` line\n");
        }
        many_lines.push_str("https://example.com/end?a=1&b=2");

        // 2. Thousands of unmatched backticks across lines and on one line.
        let unmatched_para = format!(
            "{}https://example.com/bt?a=1&b=2",
            "`unclosed line\n".repeat(4000)
        );
        let unmatched_same_line =
            format!("{} https://example.com/bt2?a=1&b=2", "` ".repeat(10_000));

        // 3. Repeated unclosed `[` / `[[[...a]` / `[a](` / `<a` on a single line.
        let unclosed_brackets = format!("{} https://example.com/b1?a=1&b=2", "[".repeat(20_000));
        let nested_unclosed_brackets =
            format!("{}a] https://example.com/b2?a=1&b=2", "[".repeat(20_000));
        let unclosed_link_dests =
            format!("{} https://example.com/b3?a=1&b=2", "[a](".repeat(10_000));
        let unclosed_link_dests_next_line_paren = format!(
            "{} foo bar\n) https://example.com/b3b?a=1&b=2",
            "[a](".repeat(10_000)
        );
        let unclosed_angles = format!("{} https://example.com/b4?a=1&b=2", "<a".repeat(20_000));

        let started = std::time::Instant::now();
        for (name, input) in [
            ("many_lines", &many_lines),
            ("unmatched_para", &unmatched_para),
            ("unmatched_same_line", &unmatched_same_line),
            ("unclosed_brackets", &unclosed_brackets),
            ("nested_unclosed_brackets", &nested_unclosed_brackets),
            ("unclosed_link_dests", &unclosed_link_dests),
            (
                "unclosed_link_dests_next_line_paren",
                &unclosed_link_dests_next_line_paren,
            ),
            ("unclosed_angles", &unclosed_angles),
        ] {
            let parsed = parse_message(input);
            assert_no_sentinels_in_ast(&parsed);
            assert!(
                !parsed.blocks.is_empty(),
                "adversarial case {name} must produce blocks"
            );
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "adversarial pre-scan cases must finish in linear time, took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn audit_sentinel_security_callout_title_deep_nesting_and_multiline_links() {
        // 1. Sentinel bypass attempt against `is_safe_link_url`:
        // `oarchat://invite/(https://evil.com/..?a=1&b=2)` contains `..` and MUST be rejected
        // across single-line, multi-line destination, and link reference forms.
        for attack in [
            "[click](oarchat://invite/(https://evil.com/..?a=1&b=2))",
            "[click\nme](oarchat://invite/(https://evil.com/..?a=1&b=2))",
            "[click](\n  oarchat://invite/(https://evil.com/..?a=1&b=2)\n)",
            "[bad]:\n  oarchat://invite/(https://evil.com/..?a=1&b=2)\n\n[click][bad]",
            "[bad\nref]: oarchat://invite/(https://evil.com/..?a=1&b=2)\n\n[click][bad ref]",
            "<details><summary>S</summary>\n[click](\n  oarchat://invite/(https://evil.com/..?a=1&b=2)\n)\n</details>",
        ] {
            let parsed = parse_message(attack);
            let links = collect_links_and_assert_no_sentinels(&parsed);
            assert!(
                links.is_empty(),
                "unsafe oarchat:// link with `..` must NEVER survive as InlineNode::Link for {attack:?}, got {links:?}"
            );
        }

        // 2. Legitimate multi-line links & multi-line link reference definitions preserve URL cleanly.
        let ml_dest = parse_message("[Open docs](\n  https://example.com/docs?a=1&b=2\n)");
        assert_no_sentinels_in_ast(&ml_dest);
        assert_eq!(
            ml_dest.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://example.com/docs?a=1&b=2".into(),
                label: vec![InlineNode::Text("Open docs".into())],
            }])]
        );

        let ml_label_and_dest =
            parse_message("[Open\ndocs](\n  https://example.com/docs?a=1&b=2\n)");
        assert_no_sentinels_in_ast(&ml_label_and_dest);
        assert!(matches!(
            &ml_label_and_dest.blocks[0],
            MarkdownBlock::Paragraph(inlines)
                if matches!(&inlines[0], InlineNode::Link { url, .. } if url == "https://example.com/docs?a=1&b=2")
        ));

        let ml_ref_next_line =
            parse_message("[docs]:\n  https://example.com/ref?a=1&b=2\n\n[Read][docs]");
        assert_no_sentinels_in_ast(&ml_ref_next_line);
        assert_eq!(
            ml_ref_next_line.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://example.com/ref?a=1&b=2".into(),
                label: vec![InlineNode::Text("Read".into())],
            }])]
        );

        let ml_ref_label =
            parse_message("[multi\nline]: https://example.com/ref2?a=1&b=2\n\n[Read][multi line]");
        assert_no_sentinels_in_ast(&ml_ref_label);
        assert_eq!(
            ml_ref_label.blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: "https://example.com/ref2?a=1&b=2".into(),
                label: vec![InlineNode::Text("Read".into())],
            }])]
        );

        // 3. Callout.title restores protected URLs without leaking PUA sentinels.
        let callout = parse_message("> [!NOTE] See https://example.com/spec?a=1&b=2\n> body");
        assert_no_sentinels_in_ast(&callout);
        match &callout.blocks[0] {
            MarkdownBlock::Callout { title, .. } => {
                assert_eq!(
                    title.as_deref(),
                    Some("See https://example.com/spec?a=1&b=2")
                );
            }
            other => panic!("expected Callout, got {other:?}"),
        }

        // 4. Depth >= 24 nested blocks & nested inline wrappers NEVER leak PUA sentinels.
        let deep_blocks = format!("{}https://example.com/deep-block?a=1&b=2", "> ".repeat(32));
        let parsed_deep_blocks = parse_message(&deep_blocks);
        assert_no_sentinels_in_ast(&parsed_deep_blocks);
        assert!(
            plain_text_from_markdown(&deep_blocks)
                .contains("https://example.com/deep-block?a=1&b=2")
        );

        let deep_inlines = format!(
            "||{}https://example.com/deep-inline?a=1&b=2{}||",
            "*".repeat(60),
            "*".repeat(60)
        );
        let parsed_deep_inlines = parse_message(&deep_inlines);
        assert_no_sentinels_in_ast(&parsed_deep_inlines);
        assert!(
            plain_text_from_markdown(&deep_inlines)
                .contains("https://example.com/deep-inline?a=1&b=2")
        );
    }

    #[test]
    fn audit_url_safety_unicode_boundaries_unescape_details_fences_escaped_backticks_and_www_ci() {
        // 1. C0/C1 control chars and Unicode Bidi formatting/override chars rejected by is_safe_link_url.
        for unsafe_url in [
            "https://example.com/\u{0085}nel",
            "https://example.com/\u{009B}csi",
            "https://example.com/\u{0000}nul",
            "https://example.com/\u{202E}evil",
            "https://example.com/\u{202A}lre",
            "https://example.com/\u{2066}lri",
            "https://example.com/\u{2069}pdi",
            "https://example.com/\u{200E}lrm",
            "https://example.com/\u{200F}rlm",
            "https://example.com/\u{061C}alm",
            "\u{FEFF}https://example.com/bom",
            "https://example.com/bom\u{FEFF}",
        ] {
            assert!(
                !is_safe_link_url(unsafe_url),
                "must reject control/bidi URL: {unsafe_url:?}"
            );
        }

        // 2. Bare URLs stop cleanly before Emoji, ellipsis, em/en dashes, curly quotes, CJK quotes, and Bidi chars.
        let boundary_cases = [
            ("https://example.com/a🔥", "https://example.com/a", "🔥"),
            ("https://example.com/a…", "https://example.com/a", "…"),
            (
                "https://example.com/a—cool",
                "https://example.com/a",
                "—cool",
            ),
            (
                "https://example.com/a–next",
                "https://example.com/a",
                "–next",
            ),
            (
                "“https://example.com/a?x=1&y=2”",
                "https://example.com/a?x=1&y=2",
                "”",
            ),
            ("‘https://example.com/a’", "https://example.com/a", "’"),
            (
                "「https://example.com/a?x=1&y=2」",
                "https://example.com/a?x=1&y=2",
                "」",
            ),
            ("【https://example.com/a】", "https://example.com/a", "】"),
            ("《https://example.com/a》", "https://example.com/a", "》"),
            (
                "https://example.com/a\u{202E}spoof",
                "https://example.com/a",
                "\u{202E}spoof",
            ),
        ];
        for (input, expected_url, expected_tail) in boundary_cases {
            let parsed = parse_message(input);
            assert_no_sentinels_in_ast(&parsed);
            let MarkdownBlock::Paragraph(inlines) = &parsed.blocks[0] else {
                panic!("expected Paragraph for {input:?}, got {:?}", parsed.blocks);
            };
            assert!(
                inlines
                    .iter()
                    .any(|n| matches!(n, InlineNode::Link { url, .. } if url == expected_url)),
                "expected link {expected_url:?} in {inlines:?} for {input:?}"
            );
            assert!(
                inlines
                    .iter()
                    .any(|n| matches!(n, InlineNode::Text(t) if t == expected_tail)),
                "expected trailing text {expected_tail:?} in {inlines:?} for {input:?}"
            );
        }

        // 3. unescape_bare_url_escapes excludes `<url>` autolinks and balances `]` / `)`.
        assert_eq!(
            unescape_bare_url_escapes(r"<https://example.com/?a=1\&b=2>"),
            r"<https://example.com/?a=1\&b=2>"
        );
        assert_eq!(
            unescape_bare_url_escapes(r"[https://a.com/?x=1\&y=2](https://b.com/?c=3\&d=4)"),
            r"[https://a.com/?x=1&y=2](https://b.com/?c=3\&d=4)"
        );
        assert_eq!(
            unescape_bare_url_escapes(r"(https://a.com/?x=1\&y=2)\_not\_url\_"),
            r"(https://a.com/?x=1&y=2)\_not\_url\_"
        );
        assert_eq!(
            unescape_bare_url_escapes(r"\[https://a.com/?x=1\&y=2\]\_after\_"),
            r"\[https://a.com/?x=1&y=2\]\_after\_"
        );
        assert_eq!(
            unescape_bare_url_escapes(r"https://a.com/?arr\[0\]=1\&b=2"),
            "https://a.com/?arr[0]=1&b=2"
        );

        // 4. Bare URLs inside fenced `details` / `spoiler` containers ARE protected, while real code fences stay verbatim.
        let fenced_details =
            "```details Build logs\nSee https://mp.weixin.qq.com/s?__biz=1&__x=2\n```";
        let parsed_fd = parse_message(fenced_details);
        assert_no_sentinels_in_ast(&parsed_fd);
        match &parsed_fd.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(summary, "Build logs");
                assert_eq!(
                    blocks,
                    &vec![MarkdownBlock::Paragraph(vec![
                        InlineNode::Text("See ".into()),
                        InlineNode::Link {
                            url: "https://mp.weixin.qq.com/s?__biz=1&__x=2".into(),
                            label: vec![InlineNode::Text(
                                "https://mp.weixin.qq.com/s?__biz=1&__x=2".into()
                            )],
                        },
                    ])]
                );
            }
            other => panic!("expected Details, got {other:?}"),
        }

        let fenced_spoiler = "````spoiler Nested\n```rust\nlet u = \"https://a.com/?__x=1&__y=2\";\n```\nhttps://a.com/?__x=1&__y=2\n````";
        let parsed_fs = parse_message(fenced_spoiler);
        assert_no_sentinels_in_ast(&parsed_fs);
        match &parsed_fs.blocks[0] {
            MarkdownBlock::Details { blocks, .. } => {
                assert!(matches!(
                    &blocks[0],
                    MarkdownBlock::CodeCard { code, .. }
                        if code.contains("https://a.com/?__x=1&__y=2")
                ));
                assert_eq!(
                    blocks[1],
                    MarkdownBlock::Paragraph(vec![InlineNode::Link {
                        url: "https://a.com/?__x=1&__y=2".into(),
                        label: vec![InlineNode::Text("https://a.com/?__x=1&__y=2".into())],
                    }])
                );
            }
            other => panic!("expected Details with CodeCard + protected Link, got {other:?}"),
        }

        // 5. Escaped backtick `\` must NOT desync `open_code_ticks`.
        let esc_tick = "\\`not code\nhttps://mp.weixin.qq.com/s?__biz=1&__x=2\n`";
        let parsed_esc = parse_message(esc_tick);
        assert_no_sentinels_in_ast(&parsed_esc);
        match &parsed_esc.blocks[0] {
            MarkdownBlock::Paragraph(inlines) => {
                assert!(
                    inlines.iter().any(|n| matches!(
                        n,
                        InlineNode::Link { url, .. }
                            if url == "https://mp.weixin.qq.com/s?__biz=1&__x=2"
                    )),
                    "escaped backtick must not suppress bare URL protection: {inlines:?}"
                );
            }
            other => panic!("expected Paragraph, got {other:?}"),
        }
        // Double backslash before backtick IS a real multi-line code span.
        let real_tick = "\\\\`real code\nhttps://mp.weixin.qq.com/s?__biz=1&__x=2\n`";
        let parsed_real = parse_message(real_tick);
        assert_no_sentinels_in_ast(&parsed_real);
        match &parsed_real.blocks[0] {
            MarkdownBlock::Paragraph(inlines) => {
                assert!(
                    inlines.iter().any(|n| matches!(
                        n,
                        InlineNode::Code(c) if c.contains("https://mp.weixin.qq.com/s?__biz=1&__x=2")
                    )),
                    "escaped backslash before backtick must open a real code span: {inlines:?}"
                );
            }
            other => panic!("expected Paragraph, got {other:?}"),
        }

        // 6. Case-insensitive `www.` fast-path (`Www.example.com`) in both `lib.rs` and `rich.rs`.
        let mixed_www = parse_message("Visit Www.example.com/path?__a=1&__b=2 today");
        assert_no_sentinels_in_ast(&mixed_www);
        assert_eq!(
            mixed_www.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("Visit ".into()),
                InlineNode::Link {
                    url: "https://Www.example.com/path?__a=1&__b=2".into(),
                    label: vec![InlineNode::Text("Www.example.com/path?__a=1&__b=2".into())],
                },
                InlineNode::Text(" today".into()),
            ])]
        );
        let simple_mixed_www = parse_message("Visit Www.example.com/docs");
        assert_eq!(
            simple_mixed_www.blocks,
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("Visit ".into()),
                InlineNode::Link {
                    url: "https://Www.example.com/docs".into(),
                    label: vec![InlineNode::Text("Www.example.com/docs".into())],
                },
            ])]
        );
        assert_eq!(
            unescape_bare_url_escapes(r"Www.example.com/?a=1\&b=2"),
            "Www.example.com/?a=1&b=2"
        );
    }

    #[test]
    fn batch1_item18_unescape_linear_time_code_regions_and_unclosed_md_links() {
        // 18(a): Adversarial unclosed HTML tags must run in guaranteed O(N) time.
        let many_details = r"\<details ".repeat(30_000);
        let many_details_with_gt = format!("{many_details}>");
        let many_other_tags = r"\<foo".repeat(30_000);
        // 18(b): Adversarial unmatched backticks on a single line must run in O(L) via LineTickIndex.
        let many_ticks = format!("{} \\|\\|sp\\|\\|", "` ".repeat(20_000));
        // 18(d): Adversarial unclosed `](` followed by bare URL and valid `[ok](url)`.
        let many_unclosed_links = format!(
            "{}bar https://a.com/?x=1\\&y=2 [ok](https://b.com/?c=3\\&d=4)",
            "[a](".repeat(20_000)
        );

        let started = std::time::Instant::now();
        assert_eq!(unescape_wysiwyg_extensions(&many_details), many_details);
        let with_gt_out = unescape_wysiwyg_extensions(&many_details_with_gt);
        assert!(with_gt_out.ends_with("<details >"));
        assert!(with_gt_out.starts_with(r"\<details "));
        assert_eq!(
            unescape_wysiwyg_extensions(&many_other_tags),
            many_other_tags
        );
        let ticks_out = unescape_wysiwyg_extensions(&many_ticks);
        assert!(ticks_out.ends_with(" ||sp||"));
        let links_out = unescape_bare_url_escapes(&many_unclosed_links);
        assert!(links_out.contains(" https://a.com/?x=1&y=2 "));
        assert!(links_out.ends_with(r"[ok](https://b.com/?c=3\&d=4)"));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "adversarial unescape inputs must finish in linear time, took {:?}",
            started.elapsed()
        );

        // 18(c): Fenced code block inside blockquote preserves escapes; text after closing fence unescapes.
        let quoted_fence = concat!(
            "> ```md\n",
            "> > \\[!NOTE\\]\n",
            "> \\|\\|stay escaped\\|\\|\n",
            "> \\<details>\n",
            "> https://x.com/?a=1\\&b=2\n",
            "> ```\n",
            "> \\|\\|after quoted fence\\|\\|"
        );
        let qf_out = unescape_wysiwyg_extensions(quoted_fence);
        assert!(qf_out.contains("> > \\[!NOTE\\]"));
        assert!(qf_out.contains("> \\|\\|stay escaped\\|\\|"));
        assert!(qf_out.contains("> \\<details>"));
        assert!(qf_out.contains("> https://x.com/?a=1\\&b=2"));
        assert!(qf_out.contains("> ||after quoted fence||"));

        // 18(c): Unclosed fence inside blockquote ends when blockquote ends.
        let unclosed_qf = "> ```md\n> \\|\\|inside\\|\\|\n\\|\\|outside\\|\\|";
        assert_eq!(
            unescape_wysiwyg_extensions(unclosed_qf),
            "> ```md\n> \\|\\|inside\\|\\|\n||outside||"
        );

        // 18(c): 4-space & tab indented code blocks preserve escapes, while paragraph continuation unescapes.
        let indented = "    \\|\\|indented\\|\\|\n    \\<details>\n\thttps://x.com/?a=1\\&b=2\n\n\\|\\|para\\|\\|\n    \\|\\|para continuation\\|\\|";
        assert_eq!(
            unescape_wysiwyg_extensions(indented),
            "    \\|\\|indented\\|\\|\n    \\<details>\n\thttps://x.com/?a=1\\&b=2\n\n||para||\n    ||para continuation||"
        );

        // 18(c): Multi-line inline code spans preserve escapes across lines (both top-level and inside blockquote).
        let ml_code = "`start\n\\|\\|stay\\|\\|\n\\<details>\nhttps://x.com/?a=1\\&b=2\nend` \\|\\|after\\|\\|";
        assert_eq!(
            unescape_wysiwyg_extensions(ml_code),
            "`start\n\\|\\|stay\\|\\|\n\\<details>\nhttps://x.com/?a=1\\&b=2\nend` ||after||"
        );
        let ml_quoted_code =
            "> `start\n> \\[!NOTE\\]\n> \\|\\|stay\\|\\|\n> \\<details>\n> end` \\|\\|after\\|\\|";
        assert_eq!(
            unescape_wysiwyg_extensions(ml_quoted_code),
            "> `start\n> \\[!NOTE\\]\n> \\|\\|stay\\|\\|\n> \\<details>\n> end` ||after||"
        );
        let ml_two_ticks = "``start\n` \\|\\|stay\\|\\|\nend`` \\|\\|after\\|\\|";
        assert_eq!(
            unescape_wysiwyg_extensions(ml_two_ticks),
            "``start\n` \\|\\|stay\\|\\|\nend`` ||after||"
        );

        // 18(d): Unclosed `](` or `]((` does NOT disable skipping subsequent valid `[label](url)`.
        assert_eq!(
            unescape_bare_url_escapes(
                r#"foo](((bar https://a.com/?x=1\&y=2 [label](https://b.com/?c=3\&d=4 "see https://c.com/?e=1\&f=2")"#
            ),
            r#"foo](((bar https://a.com/?x=1&y=2 [label](https://b.com/?c=3\&d=4 "see https://c.com/?e=1\&f=2")"#
        );

        // 18(d): Aligned escape set (`\&`, `\_`, `\~`, `\*`, `\[`, `\]`, `\!`, `\$`) across rich.rs and lib.rs.
        let escaped_url = r"https://example.com/#\!/app?p=\$10\&q=\$20\&arr\[0\]=a\_b\~c\*d";
        let expected_url = "https://example.com/#!/app?p=$10&q=$20&arr[0]=a_b~c*d";
        assert_eq!(unescape_bare_url_escapes(escaped_url), expected_url);
        assert_eq!(
            parse_message(escaped_url).blocks,
            vec![MarkdownBlock::Paragraph(vec![InlineNode::Link {
                url: expected_url.into(),
                label: vec![InlineNode::Text(expected_url.into())],
            }])]
        );

        // Trailing escaped punctuation must never slice a `\X` escape and leave a dangling `\` in the URL.
        for (raw, expected_link) in [
            (r"https://example.com/a\~", "https://example.com/a"),
            (r"https://example.com/a\!", "https://example.com/a"),
        ] {
            let parsed = parse_message(raw);
            let links = collect_links_and_assert_no_sentinels(&parsed);
            assert_eq!(links, vec![expected_link.to_string()], "raw={raw:?}");
        }
    }

    #[test]
    fn batch1_item19_details_stack_sync_nested_summary_and_bare_url_boundaries() {
        // 19(a): Unclosed `<details>` inside a BlockQuote auto-unwinds at `End(BlockQuote)`.
        let unclosed_in_quote = "> <details><summary>Open</summary>\n>\n> inside\n\noutside root";
        let parsed_q = parse_message(unclosed_in_quote);
        assert_eq!(
            parsed_q.blocks,
            vec![
                MarkdownBlock::BlockQuote(vec![MarkdownBlock::Details {
                    summary: "Open".into(),
                    blocks: vec![MarkdownBlock::Paragraph(vec![InlineNode::Text(
                        "inside".into()
                    )])],
                }]),
                MarkdownBlock::Paragraph(vec![InlineNode::Text("outside root".into())]),
            ]
        );

        // 19(a): Unclosed `<details>` inside a List item auto-unwinds at `End(Item)` so item 2 stays intact.
        let unclosed_in_list =
            "- <details><summary>Item 1</summary>\n\n  body 1\n- item 2\n\nafter list";
        let parsed_l = parse_message(unclosed_in_list);
        assert_eq!(parsed_l.blocks.len(), 2, "got {:?}", parsed_l.blocks);
        match &parsed_l.blocks[0] {
            MarkdownBlock::List { items, .. } => {
                assert_eq!(items.len(), 2, "item 2 must not be swallowed into item 1");
                assert!(matches!(
                    items[0].blocks.as_slice(),
                    [MarkdownBlock::Details { summary, .. }] if summary == "Item 1"
                ));
                assert_eq!(
                    items[1].blocks,
                    vec![MarkdownBlock::Paragraph(vec![InlineNode::Text(
                        "item 2".into()
                    )])]
                );
            }
            other => panic!("expected List, got {other:?}"),
        }
        assert_eq!(
            parsed_l.blocks[1],
            MarkdownBlock::Paragraph(vec![InlineNode::Text("after list".into())])
        );

        // 19(a): `</details>` unwinding an inner quote inside an outer quote keeps `block_tag_pushed` in sync.
        let unwind_nested_quote = concat!(
            "> outer before\n",
            ">\n",
            "> <details>\n",
            "> <summary>Fold</summary>\n",
            ">\n",
            "> > inner quote\n",
            "> > </details>\n",
            ">\n",
            "> outer after\n",
            "\n",
            "root after"
        );
        let parsed_uq = parse_message(unwind_nested_quote);
        assert_eq!(
            parsed_uq.blocks.len(),
            2,
            "outer quote + root paragraph must remain distinct, got {:?}",
            parsed_uq.blocks
        );
        match &parsed_uq.blocks[0] {
            MarkdownBlock::BlockQuote(inner) => {
                assert_eq!(
                    inner.len(),
                    3,
                    "outer quote must keep before, Details, and after, got {inner:?}"
                );
                assert_eq!(
                    inner[0],
                    MarkdownBlock::Paragraph(vec![InlineNode::Text("outer before".into())])
                );
                assert!(matches!(
                    &inner[1],
                    MarkdownBlock::Details { summary, blocks }
                        if summary == "Fold" && matches!(blocks.as_slice(), [MarkdownBlock::BlockQuote(_)])
                ));
                assert_eq!(
                    inner[2],
                    MarkdownBlock::Paragraph(vec![InlineNode::Text("outer after".into())])
                );
            }
            other => panic!("expected outer BlockQuote, got {other:?}"),
        }
        assert_eq!(
            parsed_uq.blocks[1],
            MarkdownBlock::Paragraph(vec![InlineNode::Text("root after".into())])
        );

        // 19(b): Outer `<details>` without `<summary>` must NOT steal inner `<details>`'s `<summary>` or drop content.
        let nested_no_outer_summary = concat!(
            "<details>\n",
            "Before inner\n",
            "<details><summary>Inner</summary>Inner body</details>\n",
            "After inner\n",
            "</details>"
        );
        let parsed_nest = parse_message(nested_no_outer_summary);
        assert_eq!(parsed_nest.blocks.len(), 1);
        match &parsed_nest.blocks[0] {
            MarkdownBlock::Details { summary, blocks } => {
                assert_eq!(
                    summary, "",
                    "outer <details> must NOT steal inner <summary>"
                );
                assert_eq!(
                    blocks,
                    &vec![
                        MarkdownBlock::Paragraph(vec![InlineNode::Text("Before inner".into())]),
                        MarkdownBlock::Details {
                            summary: "Inner".into(),
                            blocks: vec![MarkdownBlock::Paragraph(vec![InlineNode::Text(
                                "Inner body".into()
                            )])],
                        },
                        MarkdownBlock::Paragraph(vec![InlineNode::Text("After inner".into())]),
                    ]
                );
            }
            other => panic!("expected outer Details, got {other:?}"),
        }

        // 19(b) in rich.rs (`toggle_task_checkbox`): task before inner `<details><summary>` is NOT skipped.
        let nested_tasks_no_outer_sum = concat!(
            "<details>\n",
            "- [ ] Before inner\n",
            "<details><summary>Inner</summary>\n",
            "- [ ] Inner task\n",
            "</details>\n",
            "</details>"
        );
        let t0 = toggle_task_checkbox(nested_tasks_no_outer_sum, 0)
            .expect("toggle task 0 before inner details");
        assert!(
            t0.contains("- [x] Before inner") && t0.contains("- [ ] Inner task"),
            "task 0 must toggle Before inner: {t0}"
        );
        let t1 = toggle_task_checkbox(nested_tasks_no_outer_sum, 1)
            .expect("toggle task 1 inside inner details");
        assert!(
            t1.contains("- [ ] Before inner") && t1.contains("- [x] Inner task"),
            "task 1 must toggle Inner task: {t1}"
        );

        // 19(c): `is_localhost` exact boundary (reject `localhostfoo`, allow `localhost` & `localhost:8091`).
        for bad_local in [
            "http://localhostfoo",
            "http://localhostfoo/docs",
            "https://localhostbar:8080/x?a=1&b=2",
        ] {
            let links = collect_links_and_assert_no_sentinels(&parse_message(bad_local));
            assert!(
                links.is_empty(),
                "{bad_local:?} must NOT autolink as localhost, got {links:?}"
            );
        }
        for good_local in [
            "http://localhost",
            "http://localhost:8091/api",
            "http://LOCALHOST:3000/test?a=1&b=2",
        ] {
            let links = collect_links_and_assert_no_sentinels(&parse_message(good_local));
            assert_eq!(links, vec![good_local.to_string()]);
        }

        // 19(c): `www.` with port and `:` inside path/query/fragment.
        for (raw, expected) in [
            (
                "www.example.com:8080/docs",
                "https://www.example.com:8080/docs",
            ),
            (
                "www.example.com/wiki/Category:Rust",
                "https://www.example.com/wiki/Category:Rust",
            ),
            (
                "www.example.com:8080/wiki/Category:Rust?a=1&b=2",
                "https://www.example.com:8080/wiki/Category:Rust?a=1&b=2",
            ),
            (
                "https://example.com/wiki/Category:Rust",
                "https://example.com/wiki/Category:Rust",
            ),
            ("https://[::1]:8080/api", "https://[::1]:8080/api"),
        ] {
            assert_eq!(normalize_markdown_link(raw).as_deref(), Some(expected));
            let links = collect_links_and_assert_no_sentinels(&parse_message(raw));
            assert_eq!(links, vec![expected.to_string()], "raw={raw:?}");
        }
        assert_eq!(
            normalize_markdown_link("www.evil:javascript:alert(1)"),
            None
        );
        assert_eq!(
            normalize_markdown_link("www.example.com:notaport/docs"),
            None
        );

        // 19(c): Reject empty-label hosts while preserving trailing sentence punctuation trimming.
        for bad_host in [
            "https://./foo",
            "https://..",
            "https://../etc/passwd",
            "https://foo..bar/x",
            "https://foo..bar/x?a=1&b=2",
            "https://.example.com/x",
            "https://example.com./x",
            "www..example.com/x",
            "www./foo",
        ] {
            assert!(
                !is_safe_link_url(bad_host),
                "is_safe_link_url must reject empty-label host {bad_host:?}"
            );
            assert_eq!(
                normalize_markdown_link(bad_host),
                None,
                "normalize_markdown_link must reject {bad_host:?}"
            );
            let links = collect_links_and_assert_no_sentinels(&parse_message(bad_host));
            assert!(
                links.is_empty(),
                "bare URL parser must reject empty-label host {bad_host:?}, got {links:?}"
            );
        }
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parse_message("Visit https://oarchat.com.")),
            vec!["https://oarchat.com".to_string()]
        );
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parse_message("Open http://localhost: works!")),
            vec!["http://localhost".to_string()]
        );
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parse_message("See [https://oarchat.com]")),
            vec!["https://oarchat.com".to_string()]
        );

        // 19(c): Reject zero-width characters (`\u{200B}..\u{200D}` and `\u{FEFF}`) in safe/explicit/bare links.
        for zw in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{FEFF}'] {
            let explicit = format!("https://example.com/{zw}foo");
            assert!(
                !is_safe_link_url(&explicit),
                "is_safe_link_url must reject zero-width {zw:?}"
            );
            assert_eq!(normalize_markdown_link(&explicit), None);
            let md_link = format!("[click]({explicit})");
            assert!(
                collect_links_and_assert_no_sentinels(&parse_message(&md_link)).is_empty(),
                "explicit link with zero-width char must be downgraded: {md_link:?}"
            );

            let bare_with_zw = format!("https://example.com/ok{zw}rest");
            let parsed_zw = parse_message(&bare_with_zw);
            assert_eq!(
                parsed_zw.blocks,
                vec![MarkdownBlock::Paragraph(vec![
                    InlineNode::Link {
                        url: "https://example.com/ok".into(),
                        label: vec![InlineNode::Text("https://example.com/ok".into())],
                    },
                    InlineNode::Text(format!("{zw}rest")),
                ])]
            );
        }
    }

    #[test]
    fn find_matching_details_close_is_linear_on_large_inputs() {
        let n = 4_000usize;
        let mut balanced = String::with_capacity(n * 32 + 16);
        for _ in 0..n {
            balanced.push_str("<div class=\"x\"><details>");
        }
        for _ in 0..n {
            balanced.push_str("</details></div>");
        }
        let expected = balanced.len();
        balanced.push_str("</details>");

        let mut unbalanced = String::with_capacity(n * 24 + 16);
        for _ in 0..n {
            unbalanced.push_str("<details><div class=\"y\">");
        }
        unbalanced.push_str("</details>");

        let t0 = std::time::Instant::now();
        assert_eq!(find_matching_details_close(&balanced), Some(expected));
        assert_eq!(find_matching_details_close(&unbalanced), None);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "find_matching_details_close must complete in linear time, took {elapsed:?}"
        );
    }

    #[test]
    fn protect_bare_urls_tracks_blockquote_fence_depth_and_implicit_close() {
        // 1. Exiting a blockquote implicitly closes an unclosed code fence inside it,
        // so bare URLs after the blockquote (both with and without a blank line) are protected & linkified.
        let exit_with_blank = concat!(
            "> ```\n",
            "> https://example.com/in_fence?a=1&b=2\n",
            "\n",
            "https://example.com/after_blank?a=1&b=2"
        );
        let parsed_blank = parse_message(exit_with_blank);
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parsed_blank),
            vec!["https://example.com/after_blank?a=1&b=2".to_string()],
            "URL inside quoted fence must stay literal while URL after blank line must linkify"
        );
        assert!(matches!(
            parsed_blank.blocks.first(),
            Some(MarkdownBlock::BlockQuote(bs))
                if matches!(bs.as_slice(), [MarkdownBlock::CodeCard { code, .. }] if code.contains("https://example.com/in_fence?a=1&b=2"))
        ));

        let exit_immediate = concat!(
            "> ```\n",
            "> https://example.com/in_fence?a=1&b=2\n",
            "https://example.com/after_quote?a=1&b=2"
        );
        let parsed_imm = parse_message(exit_immediate);
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parsed_imm),
            vec!["https://example.com/after_quote?a=1&b=2".to_string()],
            "exiting blockquote directly must implicitly close the quoted fence"
        );

        // 2. A deeper nested `> > ``` ` line inside an outer `> ``` ` fence must NOT close the outer fence.
        let nested_fence_marker = concat!(
            "> ```\n",
            "> > ```\n",
            "> https://example.com/still_fenced?a=1&b=2\n",
            "> ```\n",
            "> https://example.com/after_close?a=1&b=2"
        );
        let parsed_nested = parse_message(nested_fence_marker);
        assert_eq!(
            collect_links_and_assert_no_sentinels(&parsed_nested),
            vec!["https://example.com/after_close?a=1&b=2".to_string()],
            "nested `> > ``` ` must not prematurely close outer `> ``` ` fence"
        );
        match parsed_nested.blocks.first() {
            Some(MarkdownBlock::BlockQuote(bs)) => {
                assert!(
                    matches!(
                        bs.first(),
                        Some(MarkdownBlock::CodeCard { code, .. })
                            if code.contains("https://example.com/still_fenced?a=1&b=2")
                    ),
                    "fenced URL must remain verbatim inside CodeCard, got {bs:?}"
                );
            }
            other => panic!("expected BlockQuote, got {other:?}"),
        }
    }

    #[test]
    fn table_to_csv_neutralizes_bom_format_chars_and_tab_semicolon_formulas() {
        let td = TableData {
            alignments: vec![TableAlignment::None; 5],
            headers: vec![
                vec![InlineNode::Text("\u{FEFF}=cmd|' /C calc'!A0".into())],
                vec![InlineNode::Text("\u{200B}+1+1".into())],
                vec![InlineNode::Text("\u{2060}@SUM(A1)".into())],
                vec![InlineNode::Text("x\t=1+1".into())],
                vec![InlineNode::Text("y;=2+2".into())],
            ],
            rows: vec![vec![
                vec![InlineNode::Text("a; \u{FEFF}=3+3".into())],
                vec![InlineNode::Text("b\n=4+4".into())],
                vec![InlineNode::Text("c\r-5+5".into())],
                vec![InlineNode::Text("plain;text".into())],
                vec![InlineNode::Text("ok".into())],
            ]],
        };
        let csv = table_to_csv(&td);
        assert!(
            csv.starts_with("'\u{FEFF}=cmd"),
            "leading BOM before formula must be prefixed with apostrophe, got {csv:?}"
        );
        assert!(csv.contains(",'\u{200B}+1+1,"));
        assert!(csv.contains(",'\u{2060}@SUM(A1),"));
        assert!(
            csv.contains("\"x\t'=1+1\""),
            "tab-delimited formula must be double-quoted and neutralized: {csv:?}"
        );
        assert!(
            csv.contains("\"y;'=2+2\""),
            "semicolon-delimited formula must be double-quoted and neutralized: {csv:?}"
        );
        assert!(csv.contains("\"a;' \u{FEFF}=3+3\""));
        assert!(csv.contains("\"b\n'=4+4\""));
        assert!(csv.contains("\"c\r'-5+5\""));
        assert!(csv.contains("\"plain;text\""));
    }

    #[test]
    fn nested_bare_urls_and_entity_decoded_sentinels_parse_in_linear_time() {
        // F-8ecba56731: repeated nested `https://a.example/(` must stay strictly linear.
        let nested = "https://a.example/(".repeat(4_000);
        let t0 = std::time::Instant::now();
        let _ = parse_message(&nested);
        let elapsed_nested = t0.elapsed();
        assert!(
            elapsed_nested < std::time::Duration::from_millis(500),
            "nested bare-URL prescan went super-linear: {elapsed_nested:?}"
        );

        // F-8e29562cf1: forged entity-decoded U+E000 sentinels must neither forge links nor go quadratic.
        let forged_many = format!(
            "https://a.example/x_y {} &#57344;U0&#57345; &#xE000;U0&#xE001;",
            "&#57344;".repeat(4_000)
        );
        let t1 = std::time::Instant::now();
        let parsed = parse_message(&forged_many);
        let elapsed_forged = t1.elapsed();
        assert!(
            elapsed_forged < std::time::Duration::from_millis(500),
            "entity-decoded sentinel restore went super-linear: {elapsed_forged:?}"
        );
        let link_count = parsed
            .blocks
            .iter()
            .filter_map(|b| match b {
                MarkdownBlock::Paragraph(inlines) => Some(
                    inlines
                        .iter()
                        .filter(|n| matches!(n, InlineNode::Link { .. }))
                        .count(),
                ),
                _ => None,
            })
            .sum::<usize>();
        assert!(
            link_count <= 1,
            "forged &#57344;U0&#57345; entities must never expand into extra links: {link_count}"
        );

        // Also directly test expand_sentinel_text and restore_protected_urls_plain with unmatched U+E000.
        let raw_unmatched = "\u{E000}".repeat(20_000);
        let protected = vec![(
            "https://a.example/x_y".to_string(),
            "https://a.example/x_y".to_string(),
        )];
        let t2 = std::time::Instant::now();
        let plain = restore_protected_urls_plain(&raw_unmatched, &protected);
        let mut nodes = Vec::new();
        expand_sentinel_text(&raw_unmatched, &protected, false, &mut nodes);
        let elapsed_direct = t2.elapsed();
        assert_eq!(plain.len(), raw_unmatched.len());
        assert!(
            elapsed_direct < std::time::Duration::from_millis(200),
            "direct sentinel restoration must be strictly linear: {elapsed_direct:?}"
        );
    }
}
