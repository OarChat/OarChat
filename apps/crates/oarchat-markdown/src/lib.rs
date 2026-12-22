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
    CalloutKind, SmartLinkChip, SmartLinkKind, detect_smart_link_chip, format_latex_display,
    inline_nodes_to_plain_text, should_suggest_code_attachment, suggest_code_filename,
    table_to_csv, table_to_markdown, toggle_task_checkbox, tsv_or_csv_to_markdown_table,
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
        let t = raw.trim();
        if t.is_empty() { return None; }
        let c = if strip_ci(t, "www.").is_some() && !t.contains(':') { format!("https://{t}") } else { t.to_string() };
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
    fn push_inl(st: &mut [ICont], n: InlineNode) => if let Some(ICont::Para(v, _) | ICont::Head(_, v) | ICont::Cell(v) | ICont::Wrap(_, v) | ICont::Link(_, v)) = st.last_mut() { v.push(n); };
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
    fn mk_code_or_details(info: Option<String>, mut code: String, depth: usize, budget: &mut usize) -> MarkdownBlock => {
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
                let blocks = parse_message_with_depth(&code, depth + 1, budget).blocks;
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
    fn pop_link(ist: &mut Vec<ICont>) => if let Some(ICont::Link(u, v)) = ist.pop() {
        if let Some(url) = normalize_markdown_link(&u) { push_inl(ist, InlineNode::Link { url, label: v }); } else { for n in v { push_inl(ist, n); } }
    };
    fn mark_task(bst: &mut [BCont], ist: &mut Vec<ICont>, c: bool) => if let Some(BCont::Item(slot, _)) = bst.last_mut() { *slot = Some(c); } else { ensure_inl(ist); push_inl(ist, InlineNode::Text(["[ ] ", "[x] "][c as usize].into())); };
    fn code_info(k: CodeBlockKind<'_>) -> Option<String> => if let CodeBlockKind::Fenced(i) = k { let t = i.trim(); (!t.is_empty()).then(|| t.to_string()) } else { None };
    fn mk_tbl(a: Vec<Alignment>) -> BCont => BCont::Table(TableData { alignments: a.into_iter().map(map_align).collect(), headers: Vec::new(), rows: Vec::new() });
    fn url_bound(c: char) -> bool => c.is_whitespace() || "([{\"'<（【，。：".contains(c);
    fn url_ch(c: char) -> bool => c.is_ascii() && !c.is_whitespace() && !c.is_ascii_control() && !"<>\"'`，。！？；）】".contains(c);
    fn url_pfx_len(rb: &[u8]) -> usize => [(b"https://" as &[u8], 8), (b"http://", 7), (b"www.", 4)].into_iter().find_map(|(p, n)| rb.get(..n)?.eq_ignore_ascii_case(p).then_some(n)).unwrap_or(0);
    pub fn parse_message_chunk(inputs: &[(String, String)], cur: usize, sz: usize) -> (Vec<(String, ParsedMessageContent)>, usize) => {
        let s = cur.min(inputs.len());
        let e = s.saturating_add(sz.max(1)).min(inputs.len());
        (inputs[s..e].iter().map(|(id, b)| (id.clone(), parse_message(b))).collect(), e)
    };
}

pub fn is_safe_link_url(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() || t.chars().any(|c| c.is_ascii_control() || c.is_whitespace()) {
        return false;
    }
    if let Some(r) = strip_ci(t, "https://").or_else(|| strip_ci(t, "http://")) {
        let a = r.split(['/', '?', '#']).next().unwrap_or("");
        return !a.is_empty() && !a.contains('\\');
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

fn flush_details_html_buf(bst: &mut [BCont], depth: usize, budget: &mut usize) {
    if let Some(BCont::Details(_, blocks, html_buf)) = bst.last_mut()
        && !html_buf.is_empty()
    {
        let raw_buf = std::mem::take(html_buf);
        let trimmed = raw_buf.trim();
        if !trimmed.is_empty() {
            if depth < MAX_DETAILS_NESTING_DEPTH && *budget > 0 {
                *budget -= 1;
                blocks.extend(parse_message_with_depth(trimmed, depth + 1, budget).blocks);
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
pub(crate) fn find_matching_details_close(lower: &str) -> Option<usize> {
    const OPEN: &str = "<details";
    const CLOSE: &str = "</details>";
    let mut nested = 0usize;
    let mut pos = 0usize;
    while pos < lower.len() {
        let next_open = find_html_tag(&lower[pos..], OPEN).map(|r| pos + r);
        let next_close = lower[pos..].find(CLOSE).map(|r| pos + r);
        match (next_open, next_close) {
            (_, None) => return None,
            (Some(o), Some(c)) if o < c => {
                nested += 1;
                pos = o + OPEN.len();
            }
            (_, Some(c)) => {
                if nested == 0 {
                    return Some(c);
                }
                nested -= 1;
                pos = c + CLOSE.len();
            }
        }
    }
    None
}

fn pop_blk(st: &mut Vec<BCont>, depth: usize, budget: &mut usize) {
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

fn parse_subslice_bounded(
    slice: &str,
    next_depth: usize,
    budget: &mut usize,
) -> Vec<MarkdownBlock> {
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if next_depth <= MAX_DETAILS_NESTING_DEPTH && *budget > 0 {
        *budget -= 1;
        parse_message_with_depth(trimmed, next_depth, budget).blocks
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
fn try_handle_details_html(
    raw: &str,
    is_block_html: bool,
    bst: &mut Vec<BCont>,
    ist: &mut Vec<ICont>,
    depth: usize,
    budget: &mut usize,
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
            flush_details_html_buf(bst, cur_depth.saturating_sub(1), budget);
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
                let mut summary = String::new();
                let mut body_start_rel = 0usize;
                if let Some(s_start) = find_html_tag(span_lower, "<summary")
                    && let Some(s_open_end) = span_raw[s_start..].find('>')
                {
                    let content_start = s_start + s_open_end + 1;
                    if let Some(s_close) = span_lower[content_start..].find("</summary>") {
                        summary = span_raw[content_start..content_start + s_close]
                            .trim()
                            .to_string();
                        body_start_rel = content_start + s_close + "</summary>".len();
                    }
                }
                let inner = span_raw[body_start_rel..].trim();
                let blocks = if inner.is_empty() {
                    Vec::new()
                } else {
                    parse_subslice_bounded(inner, cur_depth + 1, budget)
                };
                push_blk(bst, MarkdownBlock::Details { summary, blocks });
                pos = close_abs + "</details>".len();
                continue;
            } else {
                let span_raw = &raw[after_open..end];
                let span_lower = &raw_lower[after_open..end];
                let mut summary = String::new();
                let mut body_start_rel = 0usize;
                if let Some(s_start) = find_html_tag(span_lower, "<summary")
                    && let Some(s_open_end) = span_raw[s_start..].find('>')
                {
                    let content_start = s_start + s_open_end + 1;
                    if let Some(s_close) = span_lower[content_start..].find("</summary>") {
                        summary = span_raw[content_start..content_start + s_close]
                            .trim()
                            .to_string();
                        body_start_rel = content_start + s_close + "</summary>".len();
                    }
                }
                bst.push(BCont::Details(summary, Vec::new(), String::new()));
                let tail = span_raw[body_start_rel..].trim();
                if !tail.is_empty() {
                    for b in parse_subslice_bounded(tail, cur_depth + 1, budget) {
                        push_blk(bst, b);
                    }
                }
                return true;
            }
        }

        if let Some(BCont::Details(sum_slot, _, _)) = bst.last_mut()
            && has_html_tag_prefix(lower, "<summary")
            && let Some(gt) = trimmed.find('>')
        {
            let after_gt_abs = start + gt + 1;
            let after_gt_lower = &raw_lower[after_gt_abs..end];
            if let Some(close) = after_gt_lower.find("</summary>") {
                handled_any = true;
                *sum_slot = raw[after_gt_abs..after_gt_abs + close].trim().to_string();
                let trailing_start = after_gt_abs + close + "</summary>".len();
                let trailing_raw = raw[trailing_start..end].trim();
                if trailing_raw.is_empty() {
                    return true;
                }
                let trailing_lower = &raw_lower[trailing_start..end];
                if let Some(dc) = find_matching_details_close(trailing_lower) {
                    let inner = raw[trailing_start..trailing_start + dc].trim();
                    if !inner.is_empty() {
                        for b in parse_subslice_bounded(inner, cur_depth + 1, budget) {
                            push_blk(bst, b);
                        }
                    }
                    pop_blk(bst, depth, budget);
                    pos = trailing_start + dc + "</details>".len();
                    continue;
                }
                for b in parse_subslice_bounded(trailing_raw, cur_depth + 1, budget) {
                    push_blk(bst, b);
                }
                return true;
            }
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
                    for b in parse_subslice_bounded(before, cur_depth + 1, budget) {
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
                pop_blk(bst, depth, budget);
                if is_det {
                    break;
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
                    for b in parse_subslice_bounded(prefix, cur_depth + 1, budget) {
                        push_blk(bst, b);
                    }
                }
                pos = start + next_det;
                continue;
            }
            for b in parse_subslice_bounded(trimmed, cur_depth + 1, budget) {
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
    parse_message_with_depth(raw, 0, &mut budget)
}

fn parse_message_with_depth(raw: &str, depth: usize, budget: &mut usize) -> ParsedMessageContent {
    if depth == 0
        && let Some(j) = analyze_jumbo_emoji(raw, K_MAX_JUMBO_EMOJI_COUNT)
    {
        return ParsedMessageContent {
            jumbo_emoji: Some(j),
            blocks: Vec::new(),
        };
    }
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH;
    let (mut bst, mut ist, mut cells) = (vec![BCont::Root(Vec::new())], Vec::new(), Vec::new());
    let mut block_tag_pushed: Vec<bool> = Vec::new();
    let mut inline_tag_pushed: Vec<bool> = Vec::new();
    let (mut in_code, mut lang, mut cbuf) = (false, None, String::new());

    for ev in Parser::new_ext(raw, opts) {
        if !in_code {
            match &ev {
                Event::Html(h)
                    if try_handle_details_html(h, true, &mut bst, &mut ist, depth, budget) =>
                {
                    continue;
                }
                Event::InlineHtml(h)
                    if try_handle_details_html(h, false, &mut bst, &mut ist, depth, budget) =>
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
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::Table) => {
                if block_tag_pushed.pop().unwrap_or(true) {
                    pop_blk(&mut bst, depth, budget);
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
                    pop_link(&mut ist);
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
        pop_blk(&mut bst, depth, budget);
    }
    let blocks = if let Some(BCont::Root(b)) = bst.pop() {
        b
    } else {
        Vec::new()
    };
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

fn split_bare_urls(s: String, out: &mut Vec<InlineNode>) {
    if !s.contains("://") && !s.contains("www.") && !s.contains("WWW.") {
        out.push(InlineNode::Text(s));
        return;
    }
    let (len, mut cur, mut scan) = (s.len(), 0usize, 0usize);
    while scan < len {
        let plen = url_pfx_len(&s.as_bytes()[scan..]);
        if plen > 0 && (scan == 0 || s[..scan].chars().next_back().is_some_and(url_bound)) {
            let (hs, mut ae) = (scan + plen, scan + plen);
            while ae < len {
                let c = s[ae..].chars().next().unwrap();
                if !url_ch(c) || "/?#(){}".contains(c) || (c == '[' && ae > hs) {
                    break;
                }
                ae += c.len_utf8();
            }
            let host = if plen == 4 { &s[scan..ae] } else { &s[hs..ae] };
            if host.is_empty() || (!host.contains('.') && !host.starts_with("localhost")) {
                scan = ae.max(hs);
                continue;
            }
            let (mut end, mut po, mut pc, mut bo, mut bc) = (ae, 0, 0, 0, 0);
            while end < len {
                let c = s[end..].chars().next().unwrap();
                if !url_ch(c) {
                    break;
                }
                match c {
                    '(' => po += 1,
                    ')' => pc += 1,
                    '[' => bo += 1,
                    ']' => bc += 1,
                    _ => {}
                }
                end += c.len_utf8();
            }
            let u = trim_url(&s[scan..end], (po, pc), (bo, bc));
            if !u.is_empty()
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
                InlineNode::Text("click".into()),
                InlineNode::Text(" and ".into()),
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
            vec![MarkdownBlock::Paragraph(vec![
                InlineNode::Text("Use Vec".into()),
                InlineNode::Text("<String>".into()),
                InlineNode::Text(" with ".into()),
                InlineNode::Text("<token>".into()),
                InlineNode::Text(" safely".into()),
            ])]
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
}
