use crate::{
    InlineNode, LineTickIndex, MAX_DETAILS_NESTING_DEPTH, MAX_DETAILS_SUBPARSES,
    MAX_MARKDOWN_INLINE_NESTING, MarkdownBlock, ParaLookahead, TableAlignment, TableData,
    extract_leading_summary, find_matching_details_close, has_html_tag_prefix,
    is_bare_url_escape_byte, is_indented_code_line, strip_blockquote_prefixes_with_depth,
    strip_n_blockquote_prefixes,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag.trim().to_ascii_uppercase().as_str() {
            "NOTE" | "INFO" => Some(Self::Note),
            "TIP" | "HINT" => Some(Self::Tip),
            "IMPORTANT" => Some(Self::Important),
            "WARNING" | "WARN" => Some(Self::Warning),
            "CAUTION" | "DANGER" => Some(Self::Caution),
            _ => None,
        }
    }

    pub const fn i18n_label_key(self) -> &'static str {
        match self {
            Self::Note => "calloutNote",
            Self::Tip => "calloutTip",
            Self::Important => "calloutImportant",
            Self::Warning => "calloutWarning",
            Self::Caution => "calloutCaution",
        }
    }
}

/// Safely toggles the N-th GFM task list checkbox (`- [ ]` <-> `- [x]`) in raw Markdown,
/// recursing into fenced `spoiler` / `details` blocks and raw HTML `<details>` blocks in the
/// exact order `parse_message` produces task items, while ignoring regular code blocks and inline code.
pub fn toggle_task_checkbox(markdown: &str, task_index: usize) -> Option<String> {
    let mut seen = 0usize;
    let mut budget = MAX_DETAILS_SUBPARSES;
    let (start, end, checked) =
        find_nth_task_range(markdown, 0, task_index, &mut seen, 0, &mut budget)?;
    if end > markdown.len() || start >= end {
        return None;
    }
    let replacement = if checked { "[ ]" } else { "[x]" };
    let mut out = String::with_capacity(markdown.len() + 2);
    out.push_str(&markdown[..start]);
    out.push_str(replacement);
    out.push_str(&markdown[end..]);
    Some(out)
}

fn is_details_fence_info(info: &str) -> bool {
    let head = info.split_whitespace().next().unwrap_or("");
    head.eq_ignore_ascii_case("spoiler") || head.eq_ignore_ascii_case("details")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerPrefix {
    BlockQuote,
    ListIndent(usize),
}

fn strip_container_prefixes_from_line(line: &str, containers: &[ContainerPrefix]) -> usize {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    for &c in containers {
        match c {
            ContainerPrefix::BlockQuote => {
                let mut p = pos;
                let mut spaces = 0usize;
                while p < bytes.len() && bytes[p] == b' ' && spaces < 3 {
                    p += 1;
                    spaces += 1;
                }
                if p < bytes.len() && bytes[p] == b'>' {
                    p += 1;
                    if p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
                        p += 1;
                    }
                    pos = p;
                } else {
                    break;
                }
            }
            ContainerPrefix::ListIndent(cols) => {
                let mut used = 0usize;
                while pos < bytes.len() && used < cols {
                    match bytes[pos] {
                        b' ' => {
                            pos += 1;
                            used += 1;
                        }
                        b'\t' => {
                            let step = 4 - (used % 4);
                            if used + step <= cols {
                                pos += 1;
                                used += step;
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
            }
        }
    }
    pos
}

fn measure_list_item_indent(
    markdown: &str,
    item_start: usize,
    outer_containers: &[ContainerPrefix],
) -> usize {
    let line_start = markdown[..item_start].rfind('\n').map_or(0, |nl| nl + 1);
    let line_end = markdown[line_start..]
        .find('\n')
        .map_or(markdown.len(), |nl| line_start + nl);
    let line = &markdown[line_start..line_end];
    let base = strip_container_prefixes_from_line(line, outer_containers);
    let bytes = &line.as_bytes()[base..];
    let mut p = 0usize;
    let mut lead = 0usize;
    while p < bytes.len() && bytes[p] == b' ' && lead < 3 {
        p += 1;
        lead += 1;
    }
    let marker_len = if p < bytes.len() && matches!(bytes[p], b'-' | b'*' | b'+') {
        p += 1;
        1
    } else {
        let dig_start = p;
        while p < bytes.len() && bytes[p].is_ascii_digit() && (p - dig_start) < 9 {
            p += 1;
        }
        if p > dig_start && p < bytes.len() && matches!(bytes[p], b'.' | b')') {
            p += 1;
            p - dig_start
        } else {
            return 2;
        }
    };
    let mut after_cols = 0usize;
    while p < bytes.len() {
        match bytes[p] {
            b' ' => {
                p += 1;
                after_cols += 1;
            }
            b'\t' => {
                p += 1;
                after_cols += 4 - ((lead + marker_len + after_cols) % 4);
            }
            _ => break,
        }
    }
    let rest_blank = p >= bytes.len() || bytes[p] == b'\r';
    if after_cols == 0 || after_cols >= 5 || rest_blank {
        lead + marker_len + 1
    } else {
        lead + marker_len + after_cols
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_task_subslice(
    markdown: &str,
    (s, e): (usize, usize),
    base_offset: usize,
    containers: &[ContainerPrefix],
    target: usize,
    seen: &mut usize,
    next_depth: usize,
    budget: &mut usize,
) -> Option<(usize, usize, bool)> {
    if next_depth > MAX_DETAILS_NESTING_DEPTH
        || *budget == 0
        || s >= e
        || e > markdown.len()
        || (e - s) >= markdown.len()
    {
        return None;
    }
    *budget -= 1;
    let slice = &markdown[s..e];
    if containers.is_empty() {
        return find_nth_task_range(slice, base_offset + s, target, seen, next_depth, budget);
    }
    // Inside a blockquote or list item, `pulldown-cmark` sets `s` past the outer container
    // marker on line 0, while subsequent lines in `&markdown[s..e]` still carry their `> `
    // markers and/or list continuation indentation. Strip them per line with an exact byte map.
    let first_line_at_bol = s == 0 || markdown.as_bytes()[s - 1] == b'\n';
    let mut stripped = String::with_capacity(slice.len());
    let mut byte_map = Vec::with_capacity(slice.len() + 1);
    let mut off = 0usize;
    let mut line_idx = 0usize;
    while off < slice.len() {
        let line_end = slice[off..]
            .find('\n')
            .map_or(slice.len(), |nl| off + nl + 1);
        let line = &slice[off..line_end];
        let skip = if line_idx == 0 && !first_line_at_bol {
            0
        } else {
            strip_container_prefixes_from_line(line, containers)
        };
        let copy_start = off + skip;
        stripped.push_str(&slice[copy_start..line_end]);
        for orig in copy_start..line_end {
            byte_map.push(base_offset + s + orig);
        }
        off = line_end;
        line_idx += 1;
    }
    byte_map.push(base_offset + e);
    if stripped.is_empty() {
        return None;
    }
    let (rs, re, checked) = find_nth_task_range(&stripped, 0, target, seen, next_depth, budget)?;
    let mapped_s = *byte_map.get(rs)?;
    let mapped_e = *byte_map.get(re)?;
    Some((mapped_s, mapped_e, checked))
}

fn find_nth_task_range(
    markdown: &str,
    base_offset: usize,
    target: usize,
    seen: &mut usize,
    depth: usize,
    budget: &mut usize,
) -> Option<(usize, usize, bool)> {
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH;
    let mut details_fence_span: Option<(usize, usize)> = None;
    let mut in_details_fence = false;
    let mut html_details_depth = 0usize;
    let mut containers: Vec<ContainerPrefix> = Vec::new();
    let mut container_details_depths: Vec<usize> = Vec::new();
    let mut list_details_depths: Vec<usize> = Vec::new();
    let mut table_details_depths: Vec<usize> = Vec::new();
    let mut html_buf_span: Option<(usize, usize)> = None;

    let flush_html_span = |span: &mut Option<(usize, usize)>,
                           seen: &mut usize,
                           cur_html_depth: usize,
                           cur_containers: &[ContainerPrefix],
                           budget: &mut usize|
     -> Option<(usize, usize, bool)> {
        let range = span.take()?;
        let next_depth = depth.saturating_add(cur_html_depth);
        scan_task_subslice(
            markdown,
            range,
            base_offset,
            cur_containers,
            target,
            seen,
            next_depth,
            budget,
        )
    };

    for (ev, range) in Parser::new_ext(markdown, opts).into_offset_iter() {
        match ev {
            Event::Start(Tag::BlockQuote(_)) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                containers.push(ContainerPrefix::BlockQuote);
                container_details_depths.push(html_details_depth);
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                if let Some(pos) = containers
                    .iter()
                    .rposition(|c| matches!(c, ContainerPrefix::BlockQuote))
                {
                    containers.remove(pos);
                    if pos < container_details_depths.len() {
                        let saved = container_details_depths.remove(pos);
                        html_details_depth = html_details_depth.min(saved);
                    }
                }
            }
            Event::Start(Tag::Item) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                let indent = measure_list_item_indent(markdown, range.start, &containers);
                containers.push(ContainerPrefix::ListIndent(indent));
                container_details_depths.push(html_details_depth);
            }
            Event::End(TagEnd::Item) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                if let Some(pos) = containers
                    .iter()
                    .rposition(|c| matches!(c, ContainerPrefix::ListIndent(_)))
                {
                    containers.remove(pos);
                    if pos < container_details_depths.len() {
                        let saved = container_details_depths.remove(pos);
                        html_details_depth = html_details_depth.min(saved);
                    }
                }
            }
            Event::Start(Tag::List(_)) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                list_details_depths.push(html_details_depth);
            }
            Event::End(TagEnd::List(_)) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                if let Some(saved) = list_details_depths.pop() {
                    html_details_depth = html_details_depth.min(saved);
                }
            }
            Event::Start(Tag::Table(_)) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                table_details_depths.push(html_details_depth);
            }
            Event::End(TagEnd::Table) => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
                if let Some(saved) = table_details_depths.pop() {
                    html_details_depth = html_details_depth.min(saved);
                }
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(ref info)))
                if is_details_fence_info(info)
                    && depth.saturating_add(html_details_depth) < MAX_DETAILS_NESTING_DEPTH =>
            {
                if let Some(found) = flush_html_span(
                    &mut html_buf_span,
                    seen,
                    html_details_depth,
                    &containers,
                    budget,
                ) {
                    return Some(found);
                }
                in_details_fence = true;
                details_fence_span = None;
            }
            Event::Text(_) if in_details_fence => {
                details_fence_span = match details_fence_span {
                    Some((s, _)) => Some((s, range.end)),
                    None => Some((range.start, range.end)),
                };
            }
            Event::End(TagEnd::CodeBlock) if in_details_fence => {
                in_details_fence = false;
                let next_depth = depth.saturating_add(html_details_depth).saturating_add(1);
                if let Some(span) = details_fence_span.take()
                    && let Some(found) = scan_task_subslice(
                        markdown,
                        span,
                        base_offset,
                        &containers,
                        target,
                        seen,
                        next_depth,
                        budget,
                    )
                {
                    return Some(found);
                }
            }
            Event::Html(ref h) | Event::InlineHtml(ref h) if !in_details_fence => {
                const MAX_DETAILS_SIBLING_BLOCKS: usize = 128;
                let span_lower = markdown[range.start..range.end].to_ascii_lowercase();
                let mut cur_start = range.start;
                let mut handled_any = false;
                let mut details_seen = 0usize;
                while cur_start < range.end {
                    let raw = &markdown[cur_start..range.end];
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    let lead = raw.len() - raw.trim_start().len();
                    let trim_start_rel = (cur_start - range.start) + lead;
                    let lower = &span_lower[trim_start_rel..trim_start_rel + trimmed.len()];
                    let cur_depth = depth.saturating_add(html_details_depth);
                    if has_html_tag_prefix(lower, "<details") && trimmed.contains('>') {
                        if cur_depth >= MAX_DETAILS_NESTING_DEPTH
                            || details_seen >= MAX_DETAILS_SIBLING_BLOCKS
                        {
                            break;
                        }
                        handled_any = true;
                        details_seen += 1;
                        if let Some(found) = flush_html_span(
                            &mut html_buf_span,
                            seen,
                            html_details_depth,
                            &containers,
                            budget,
                        ) {
                            return Some(found);
                        }
                        let Some(gt) = raw.find('>') else {
                            break;
                        };
                        let after_open = cur_start + gt + 1;
                        let after_open_lower = &span_lower[after_open - range.start..];
                        if let Some(dc) = find_matching_details_close(after_open_lower) {
                            let close_abs = after_open + dc;
                            let span_raw = &markdown[after_open..close_abs];
                            let span_in_det =
                                &span_lower[after_open - range.start..close_abs - range.start];
                            let abs_s = match extract_leading_summary(span_raw, span_in_det) {
                                Some((_, body_start_rel)) => after_open + body_start_rel,
                                None => after_open,
                            };
                            if let Some(found) = scan_task_subslice(
                                markdown,
                                (abs_s, close_abs),
                                base_offset,
                                &containers,
                                target,
                                seen,
                                cur_depth + 1,
                                budget,
                            ) {
                                return Some(found);
                            }
                            cur_start = close_abs + "</details>".len();
                            continue;
                        } else {
                            html_details_depth += 1;
                            let span_raw = &markdown[after_open..range.end];
                            let abs_s = match extract_leading_summary(span_raw, after_open_lower) {
                                Some((_, body_start_rel)) => after_open + body_start_rel,
                                None => after_open,
                            };
                            if let Some(found) = scan_task_subslice(
                                markdown,
                                (abs_s, range.end),
                                base_offset,
                                &containers,
                                target,
                                seen,
                                cur_depth + 1,
                                budget,
                            ) {
                                return Some(found);
                            }
                            break;
                        }
                    } else if html_details_depth > 0
                        && has_html_tag_prefix(lower, "<summary")
                        && trimmed.contains('>')
                    {
                        let raw_lower_slice = &span_lower[cur_start - range.start..];
                        if let Some((_, after_sum_rel)) =
                            extract_leading_summary(raw, raw_lower_slice)
                        {
                            handled_any = true;
                            let abs_s = cur_start + after_sum_rel;
                            let tail_lower = &raw_lower_slice[after_sum_rel..];
                            let (end_rel, closed) = match find_matching_details_close(tail_lower) {
                                Some(dc) => (abs_s + dc, true),
                                None => (range.end, false),
                            };
                            if let Some(found) = scan_task_subslice(
                                markdown,
                                (abs_s, end_rel),
                                base_offset,
                                &containers,
                                target,
                                seen,
                                cur_depth + 1,
                                budget,
                            ) {
                                return Some(found);
                            }
                            if closed {
                                html_details_depth = html_details_depth.saturating_sub(1);
                                cur_start = end_rel + "</details>".len();
                                continue;
                            }
                            break;
                        }
                        break;
                    } else if html_details_depth > 0
                        && let Some(dc) =
                            find_matching_details_close(&span_lower[cur_start - range.start..])
                    {
                        handled_any = true;
                        let before_end = cur_start + dc;
                        if before_end > cur_start {
                            html_buf_span = match html_buf_span {
                                Some((s, _)) => Some((s, before_end)),
                                None => Some((cur_start, before_end)),
                            };
                        }
                        if let Some(found) = flush_html_span(
                            &mut html_buf_span,
                            seen,
                            html_details_depth,
                            &containers,
                            budget,
                        ) {
                            return Some(found);
                        }
                        html_details_depth = html_details_depth.saturating_sub(1);
                        cur_start = before_end + "</details>".len();
                        continue;
                    } else if handled_any {
                        if let Some(found) = scan_task_subslice(
                            markdown,
                            (cur_start, range.end),
                            base_offset,
                            &containers,
                            target,
                            seen,
                            cur_depth + 1,
                            budget,
                        ) {
                            return Some(found);
                        }
                        break;
                    } else {
                        if html_details_depth > 0 && matches!(ev, Event::Html(_)) {
                            html_buf_span = match html_buf_span {
                                Some((s, _)) => Some((s, range.end)),
                                None => Some((range.start, range.end)),
                            };
                        }
                        let _ = h;
                        break;
                    }
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(found) = flush_html_span(
                    &mut html_buf_span,
                    seen,
                    html_details_depth,
                    &containers,
                    budget,
                ) {
                    return Some(found);
                }
                if *seen == target {
                    return Some((base_offset + range.start, base_offset + range.end, checked));
                }
                *seen += 1;
            }
            _ => {
                if !in_details_fence
                    && let Some(found) = flush_html_span(
                        &mut html_buf_span,
                        seen,
                        html_details_depth,
                        &containers,
                        budget,
                    )
                {
                    return Some(found);
                }
            }
        }
    }
    flush_html_span(
        &mut html_buf_span,
        seen,
        html_details_depth,
        &containers,
        budget,
    )
}

/// Flattens inline AST nodes to plain text (preserving code, links, math, and spoiler text).
pub fn inline_nodes_to_plain_text(nodes: &[InlineNode]) -> String {
    let mut out = String::new();
    push_inlines_plain(nodes, &mut out);
    out
}

fn push_inlines_plain(nodes: &[InlineNode], out: &mut String) {
    let mut stack: Vec<&InlineNode> = nodes.iter().rev().collect();
    while let Some(n) = stack.pop() {
        match n {
            InlineNode::Text(s) | InlineNode::Code(s) => out.push_str(s),
            InlineNode::Math(tex) => out.push_str(&format_latex_display(tex)),
            InlineNode::Strong(v)
            | InlineNode::Emphasis(v)
            | InlineNode::Strikethrough(v)
            | InlineNode::Spoiler(v)
            | InlineNode::Link { label: v, .. } => {
                for child in v.iter().rev() {
                    stack.push(child);
                }
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => out.push(' '),
        }
    }
}

fn push_inlines_markdown_cell(nodes: &[InlineNode], out: &mut String) {
    push_inlines_markdown_cell_depth(nodes, out, 0);
}

fn push_inlines_markdown_cell_depth(nodes: &[InlineNode], out: &mut String, depth: usize) {
    if depth >= MAX_MARKDOWN_INLINE_NESTING {
        push_inlines_plain(nodes, out);
        return;
    }
    for n in nodes {
        match n {
            InlineNode::Text(s) => {
                for ch in s.chars() {
                    if ch == '|' {
                        out.push_str("\\|");
                    } else if ch == '\n' {
                        out.push_str("<br>");
                    } else {
                        out.push(ch);
                    }
                }
            }
            InlineNode::Code(c) => {
                let single_line = c.replace(['\r', '\n'], " ").replace('|', "\\|");
                let mut max_ticks = 0usize;
                let mut cur_ticks = 0usize;
                for ch in single_line.chars() {
                    if ch == '`' {
                        cur_ticks += 1;
                        max_ticks = max_ticks.max(cur_ticks);
                    } else {
                        cur_ticks = 0;
                    }
                }
                let fence = "`".repeat(max_ticks + 1);
                let pad = single_line.starts_with('`')
                    || single_line.ends_with('`')
                    || (single_line.starts_with(' ')
                        && single_line.ends_with(' ')
                        && single_line.chars().any(|c| c != ' '));
                out.push_str(&fence);
                if pad {
                    out.push(' ');
                }
                out.push_str(&single_line);
                if pad {
                    out.push(' ');
                }
                out.push_str(&fence);
            }
            InlineNode::Math(tex) => {
                out.push('$');
                out.push_str(&tex.replace('|', "\\|"));
                out.push('$');
            }
            InlineNode::Strong(v) => {
                out.push_str("**");
                push_inlines_markdown_cell_depth(v, out, depth + 1);
                out.push_str("**");
            }
            InlineNode::Emphasis(v) => {
                out.push('*');
                push_inlines_markdown_cell_depth(v, out, depth + 1);
                out.push('*');
            }
            InlineNode::Strikethrough(v) => {
                out.push_str("~~");
                push_inlines_markdown_cell_depth(v, out, depth + 1);
                out.push_str("~~");
            }
            InlineNode::Spoiler(v) => {
                out.push_str("||");
                push_inlines_markdown_cell_depth(v, out, depth + 1);
                out.push_str("||");
            }
            InlineNode::Link { url, label } => {
                out.push('[');
                push_inlines_markdown_cell_depth(label, out, depth + 1);
                out.push_str("](");
                for ch in url.chars() {
                    match ch {
                        '|' => out.push_str("%7C"),
                        ')' => out.push_str("%29"),
                        '(' => out.push_str("%28"),
                        ' ' => out.push_str("%20"),
                        other => out.push(other),
                    }
                }
                out.push(')');
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => out.push_str("<br>"),
        }
    }
}

/// Serializes a parsed GFM table back to clean Markdown pipe-table syntax.
pub fn table_to_markdown(table: &TableData) -> String {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    let write_row = |cells: &[Vec<InlineNode>], buf: &mut String| {
        buf.push('|');
        for ci in 0..cols {
            buf.push(' ');
            if let Some(cell) = cells.get(ci) {
                push_inlines_markdown_cell(cell, buf);
            }
            buf.push_str(" |");
        }
        buf.push('\n');
    };
    write_row(&table.headers, &mut out);
    out.push('|');
    for ci in 0..cols {
        let sep = match table
            .alignments
            .get(ci)
            .copied()
            .unwrap_or(TableAlignment::None)
        {
            TableAlignment::Left => " :--- |",
            TableAlignment::Center => " :---: |",
            TableAlignment::Right => " ---: |",
            TableAlignment::None => " --- |",
        };
        out.push_str(sep);
    }
    out.push('\n');
    for row in &table.rows {
        write_row(row, &mut out);
    }
    out.trim_end_matches('\n').to_string()
}

/// Returns `true` for control characters, BOM, zero-width / bidi / Unicode format (`Cf`)
/// characters that spreadsheets may strip or ignore before parsing a cell formula.
#[inline]
pub fn is_csv_ignorable_unicode_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E01EF}'
        )
}

#[inline]
fn fragment_starts_with_formula_trigger(fragment: &str) -> bool {
    fragment
        .chars()
        .find(|&c| !c.is_whitespace() && !is_csv_ignorable_unicode_char(c))
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'))
}

/// Escapes a CSV cell according to RFC 4180 while neutralizing spreadsheet formula
/// injection across:
/// - leading formula triggers (`=`, `+`, `-`, `@`) preceded by arbitrary whitespace,
///   control characters, BOM (`U+FEFF`), or Unicode format/invisible characters;
/// - formula triggers appearing after embedded field/record delimiters (`\t`, `;`, `\r`, `\n`);
/// - always quoting cells containing `,`, `"`, `\n`, `\r`, `\t`, or `;`.
pub fn escape_csv_cell(raw: &str, trim_whitespace: bool) -> String {
    let val = if trim_whitespace { raw.trim() } else { raw };
    let dangerous_lead = raw.starts_with(['\t', '\r'])
        || val
            .chars()
            .next()
            .is_some_and(is_csv_ignorable_unicode_char)
        || fragment_starts_with_formula_trigger(val);

    let mut neutralized = String::with_capacity(val.len() + 4);
    if dangerous_lead {
        neutralized.push('\'');
    }
    for (idx, ch) in val.char_indices() {
        neutralized.push(ch);
        if matches!(ch, '\t' | ';' | '\r' | '\n') {
            let after = idx + ch.len_utf8();
            let rest = &val[after..];
            let frag_end = rest.find(['\t', ';', '\r', '\n']).unwrap_or(rest.len());
            if fragment_starts_with_formula_trigger(&rest[..frag_end]) {
                neutralized.push('\'');
            }
        }
    }

    let needs_quote = neutralized.contains([',', '"', '\n', '\r', '\t', ';']);
    if !needs_quote {
        return neutralized;
    }
    let mut out = String::with_capacity(neutralized.len() + 4);
    out.push('"');
    if neutralized.contains('"') {
        for ch in neutralized.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
    } else {
        out.push_str(&neutralized);
    }
    out.push('"');
    out
}

/// Serializes a parsed GFM table to RFC 4180 CSV with spreadsheet formula neutralization.
pub fn table_to_csv(table: &TableData) -> String {
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    let write_row = |cells: &[Vec<InlineNode>], buf: &mut String| {
        for ci in 0..cols {
            if ci > 0 {
                buf.push(',');
            }
            let raw = cells
                .get(ci)
                .map_or_else(String::new, |c| inline_nodes_to_plain_text(c));
            buf.push_str(&escape_csv_cell(&raw, true));
        }
        buf.push('\n');
    };
    if !table.headers.is_empty() {
        write_row(&table.headers, &mut out);
    }
    for row in &table.rows {
        write_row(row, &mut out);
    }
    out.trim_end_matches('\n').to_string()
}

fn parse_csv_line(line: &str) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == ',' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    if in_quotes {
        return None;
    }
    cells.push(cur.trim().to_string());
    Some(cells)
}

/// Detects spreadsheet TSV (Excel / Google Sheets / Numbers) or clean uniform CSV
/// clipboard pastes and converts them into a GFM Markdown table.
pub fn tsv_or_csv_to_markdown_table(raw: &str) -> Option<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.len() < 2 || lines.len() > 200 {
        return None;
    }
    if lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("```") || t.starts_with('|')
    }) {
        return None;
    }

    let rows: Vec<Vec<String>> = if lines.iter().all(|l| l.contains('\t')) {
        let r: Vec<Vec<String>> = lines
            .iter()
            .map(|l| l.split('\t').map(|c| c.trim().to_string()).collect())
            .collect();
        let max_cols = r.iter().map(Vec::len).max().unwrap_or(0);
        let min_cols = r.iter().map(Vec::len).min().unwrap_or(0);
        if min_cols < 2 || max_cols > 20 {
            return None;
        }
        r
    } else if lines.iter().all(|l| l.contains(',')) {
        let mut r = Vec::with_capacity(lines.len());
        for l in &lines {
            let parsed = parse_csv_line(l)?;
            r.push(parsed);
        }
        let cols = r[0].len();
        if !(2..=12).contains(&cols) || !r.iter().all(|row| row.len() == cols) {
            return None;
        }
        // Reject prose paragraphs that happen to contain commas on every line
        let avg_cell_len: usize = r
            .iter()
            .flat_map(|row| row.iter())
            .map(String::len)
            .sum::<usize>()
            / (r.len() * cols);
        if avg_cell_len > 48
            || r.iter()
                .flat_map(|row| row.iter())
                .any(|c| c.ends_with('。') || c.len() > 120)
        {
            return None;
        }
        r
    } else {
        return None;
    };

    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols < 2 {
        return None;
    }
    let esc = |s: &str| s.replace('|', "\\|");
    let mut out = String::new();
    let emit = |row: &[String], buf: &mut String| {
        buf.push('|');
        for ci in 0..cols {
            buf.push(' ');
            if let Some(cell) = row.get(ci) {
                buf.push_str(&esc(cell));
            }
            buf.push_str(" |");
        }
        buf.push('\n');
    };
    emit(&rows[0], &mut out);
    out.push('|');
    for _ in 0..cols {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in &rows[1..] {
        emit(row, &mut out);
    }
    Some(out.trim_end_matches('\n').to_string())
}

/// Returns true when pasted text is large enough to offer 1-click conversion
/// into a code/text file attachment.
pub fn should_suggest_code_attachment(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lines = trimmed.lines().count();
    lines >= 18 || (trimmed.len() >= 2000 && lines >= 6)
}

/// Guesses a sensible filename (e.g., `snippet.rs`, `patch.diff`, `data.json`)
/// for a large pasted text block converted to a file attachment.
pub fn suggest_code_filename(text: &str) -> String {
    let t = text.trim();
    if t.starts_with("diff --git")
        || (t.contains("\n@@ ") && (t.contains("\n--- ") || t.contains("\n+++ ")))
    {
        return "snippet.diff".to_string();
    }
    if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        return "snippet.json".to_string();
    }
    if t.contains("fn main(")
        || t.contains("pub fn ")
        || t.contains("impl ")
        || t.contains("use std::")
    {
        return "snippet.rs".to_string();
    }
    if t.contains("interface ")
        || t.contains("export const ")
        || t.contains("import {")
        || t.contains("function ")
    {
        return "snippet.ts".to_string();
    }
    if t.contains("def ") && (t.contains(":\n") || t.contains("import ")) {
        return "snippet.py".to_string();
    }
    if t.contains("package main") || t.contains("func ") {
        return "snippet.go".to_string();
    }
    let upper = t.to_ascii_uppercase();
    if upper.contains("SELECT ") && upper.contains("FROM ") {
        return "query.sql".to_string();
    }
    if t.starts_with("#!/") {
        return "script.sh".to_string();
    }
    if t.starts_with("<!DOCTYPE") || t.starts_with("<html") {
        return "snippet.html".to_string();
    }
    if t.lines().take(5).any(|l| {
        l.contains("ERROR") || l.contains("WARN") || l.contains("INFO") || l.contains("TRACE")
    }) {
        return "paste.log".to_string();
    }
    "snippet.txt".to_string()
}

/// Guards against natural currency prose like `$5 and $10` being misread as LaTeX math.
pub fn is_likely_currency_math(tex: &str) -> bool {
    let trimmed = tex.trim();
    if trimmed.is_empty() || tex != trimmed {
        return true;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(first) = parts.next() else {
        return true;
    };
    let starts_money_num = first.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && first.chars().all(|c| {
            c.is_ascii_digit() || matches!(c, '.' | ',' | 'k' | 'K' | 'm' | 'M' | 'b' | 'B')
        });
    if starts_money_num
        && let Some(second) = parts.next()
        && second.chars().all(|c| c.is_ascii_alphabetic())
        && matches!(
            second.to_ascii_lowercase().as_str(),
            "and"
                | "or"
                | "to"
                | "for"
                | "per"
                | "each"
                | "is"
                | "are"
                | "was"
                | "more"
                | "less"
                | "off"
                | "usd"
                | "eur"
                | "cny"
        )
    {
        return true;
    }
    false
}

/// Converts standard LaTeX math syntax into clean Unicode mathematical typography
/// without requiring C/native font shaping dependencies (`wasm32`-clean).
pub fn format_latex_display(tex: &str) -> String {
    let input = tex.trim();
    if input.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 16);
    render_tex_slice(&chars, 0, chars.len(), &mut out, 0);
    // Collapse redundant spaces while preserving intentional spacing
    let mut cleaned = String::with_capacity(out.len());
    let mut prev_space = false;
    for ch in out.chars() {
        if ch == ' ' {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
            }
            prev_space = true;
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    cleaned.trim().to_string()
}

fn read_group(chars: &[char], mut i: usize, end: usize) -> (usize, usize, usize) {
    while i < end && chars[i].is_whitespace() {
        i += 1;
    }
    if i >= end {
        return (end, end, end);
    }
    if chars[i] == '{' {
        let start = i + 1;
        let mut depth = 1usize;
        let mut j = start;
        while j < end && depth > 0 {
            if chars[j] == '\\' && j + 1 < end {
                j += 2;
                continue;
            }
            if chars[j] == '{' {
                depth += 1;
            } else if chars[j] == '}' {
                depth -= 1;
                if depth == 0 {
                    return (start, j, j + 1);
                }
            }
            j += 1;
        }
        return (start, end, end);
    }
    if chars[i] == '\\' {
        let start = i;
        let mut j = i + 1;
        while j < end && chars[j].is_ascii_alphabetic() {
            j += 1;
        }
        if j == i + 1 && j < end {
            j += 1;
        }
        return (start, j, j);
    }
    (i, i + 1, i + 1)
}

fn to_superscript_char(c: char) -> Option<char> {
    match c {
        '0' => Some('⁰'),
        '1' => Some('¹'),
        '2' => Some('²'),
        '3' => Some('³'),
        '4' => Some('⁴'),
        '5' => Some('⁵'),
        '6' => Some('⁶'),
        '7' => Some('⁷'),
        '8' => Some('⁸'),
        '9' => Some('⁹'),
        '+' => Some('⁺'),
        '-' | '−' => Some('⁻'),
        '=' => Some('⁼'),
        '(' => Some('⁽'),
        ')' => Some('⁾'),
        'n' => Some('ⁿ'),
        'i' => Some('ⁱ'),
        'x' => Some('ˣ'),
        'y' => Some('ʸ'),
        'k' => Some('ᵏ'),
        'm' => Some('ᵐ'),
        't' => Some('ᵗ'),
        'T' => Some('ᵀ'),
        _ => None,
    }
}

fn to_subscript_char(c: char) -> Option<char> {
    match c {
        '0' => Some('₀'),
        '1' => Some('₁'),
        '2' => Some('₂'),
        '3' => Some('₃'),
        '4' => Some('₄'),
        '5' => Some('₅'),
        '6' => Some('₆'),
        '7' => Some('₇'),
        '8' => Some('₈'),
        '9' => Some('₉'),
        '+' => Some('₊'),
        '-' | '−' => Some('₋'),
        '=' => Some('₌'),
        '(' => Some('₍'),
        ')' => Some('₎'),
        'a' => Some('ₐ'),
        'e' => Some('ₑ'),
        'h' => Some('ₕ'),
        'i' => Some('ᵢ'),
        'j' => Some('ⱼ'),
        'k' => Some('ₖ'),
        'l' => Some('ₗ'),
        'm' => Some('ₘ'),
        'n' => Some('ₙ'),
        'o' => Some('ₒ'),
        'p' => Some('ₚ'),
        'r' => Some('ᵣ'),
        's' => Some('ₛ'),
        't' => Some('ₜ'),
        'u' => Some('ᵤ'),
        'v' => Some('ᵥ'),
        'x' => Some('ₓ'),
        _ => None,
    }
}

fn lookup_tex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        // Greek lowercase
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        // Greek uppercase
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        // Operators & relations
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "cdots" => "⋯",
        "ldots" | "dots" => "…",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" | "cong" => "≅",
        "propto" => "∝",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "lnot" | "neg" => "¬",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "perp" => "⊥",
        "parallel" => "∥",
        "angle" => "∠",
        "degree" | "circ" => "∘",
        "star" => "⋆",
        "dagger" => "†",
        "ell" => "ℓ",
        "hbar" => "ℏ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "quad" => "  ",
        "qquad" => "   ",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "lim" => "lim",
        "max" => "max",
        "min" => "min",
        "arg" => "arg",
        "det" => "det",
        "mod" => "mod",
        _ => return None,
    })
}

fn is_simple_token(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.chars().count() <= 3 && !t.contains([' ', '+', '-', '−', '/', '·'])
}

const MAX_LATEX_NESTING_DEPTH: usize = 16;

fn render_tex_slice(chars: &[char], mut i: usize, end: usize, out: &mut String, depth: usize) {
    if depth >= MAX_LATEX_NESTING_DEPTH {
        for &ch in &chars[i..end] {
            out.push(ch);
        }
        return;
    }
    while i < end {
        let ch = chars[i];
        if ch == '\\' {
            if i + 1 >= end {
                break;
            }
            let next = chars[i + 1];
            if !next.is_ascii_alphabetic() {
                match next {
                    ',' | ';' | ':' | ' ' => out.push(' '),
                    '!' => {}
                    '\\' => out.push('\n'),
                    '{' | '}' | '%' | '$' | '&' | '#' | '_' => out.push(next),
                    _ => out.push(next),
                }
                i += 2;
                continue;
            }
            let start = i + 1;
            let mut j = start;
            while j < end && chars[j].is_ascii_alphabetic() {
                j += 1;
            }
            let cmd: String = chars[start..j].iter().collect();
            i = j;
            match cmd.as_str() {
                "left" | "right" | "displaystyle" | "textstyle" | "bigl" | "bigr" | "Bigl"
                | "Bigr" | "limits" | "nolimits" => {}
                "frac" | "dfrac" | "tfrac" => {
                    let (ns, ne, after_n) = read_group(chars, i, end);
                    let (ds, de, after_d) = read_group(chars, after_n, end);
                    let (mut num, mut den) = (String::new(), String::new());
                    render_tex_slice(chars, ns, ne, &mut num, depth + 1);
                    render_tex_slice(chars, ds, de, &mut den, depth + 1);
                    let (nt, dt) = (num.trim(), den.trim());
                    if is_simple_token(nt) && is_simple_token(dt) {
                        let _ = write!(out, "{nt}/{dt}");
                    } else {
                        let l = if is_simple_token(nt) {
                            nt.to_string()
                        } else {
                            format!("({nt})")
                        };
                        let r = if is_simple_token(dt) {
                            dt.to_string()
                        } else {
                            format!("({dt})")
                        };
                        let _ = write!(out, "{l} / {r}");
                    }
                    i = after_d;
                }
                "sqrt" => {
                    while i < end && chars[i].is_whitespace() {
                        i += 1;
                    }
                    if i < end && chars[i] == '[' {
                        let mut k = i + 1;
                        while k < end && chars[k] != ']' {
                            k += 1;
                        }
                        let mut root = String::new();
                        render_tex_slice(chars, i + 1, k.min(end), &mut root, depth + 1);
                        if root.chars().all(|c| to_superscript_char(c).is_some()) {
                            for c in root.chars() {
                                out.push(to_superscript_char(c).unwrap());
                            }
                        } else {
                            out.push_str(&root);
                        }
                        i = (k + 1).min(end);
                    }
                    let (gs, ge, after) = read_group(chars, i, end);
                    let mut inner = String::new();
                    render_tex_slice(chars, gs, ge, &mut inner, depth + 1);
                    let it = inner.trim();
                    if is_simple_token(it) {
                        let _ = write!(out, "√{it}");
                    } else {
                        let _ = write!(out, "√({it})");
                    }
                    i = after;
                }
                "mathbb" => {
                    let (gs, ge, after) = read_group(chars, i, end);
                    for &c in &chars[gs..ge] {
                        match c {
                            'R' => out.push('ℝ'),
                            'N' => out.push('ℕ'),
                            'Z' => out.push('ℤ'),
                            'Q' => out.push('ℚ'),
                            'C' => out.push('ℂ'),
                            'E' => out.push('𝔼'),
                            'P' => out.push('ℙ'),
                            other => out.push(other),
                        }
                    }
                    i = after;
                }
                "text" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt" | "mathcal"
                | "operatorname" | "boldsymbol" | "bm" => {
                    let (gs, ge, after) = read_group(chars, i, end);
                    render_tex_slice(chars, gs, ge, out, depth + 1);
                    i = after;
                }
                "bar" | "overline" => {
                    let (gs, ge, after) = read_group(chars, i, end);
                    let mut inner = String::new();
                    render_tex_slice(chars, gs, ge, &mut inner, depth + 1);
                    let t = inner.trim();
                    if !t.is_empty() {
                        out.push_str(t);
                        out.push('\u{0304}');
                    }
                    i = after;
                }
                "hat" => {
                    let (gs, ge, after) = read_group(chars, i, end);
                    let mut inner = String::new();
                    render_tex_slice(chars, gs, ge, &mut inner, depth + 1);
                    let t = inner.trim();
                    if !t.is_empty() {
                        out.push_str(t);
                        out.push('\u{0302}');
                    }
                    i = after;
                }
                "vec" => {
                    let (gs, ge, after) = read_group(chars, i, end);
                    let mut inner = String::new();
                    render_tex_slice(chars, gs, ge, &mut inner, depth + 1);
                    let t = inner.trim();
                    if !t.is_empty() {
                        out.push_str(t);
                        out.push('\u{20D7}');
                    }
                    i = after;
                }
                other => {
                    if let Some(sym) = lookup_tex_symbol(other) {
                        out.push_str(sym);
                    } else {
                        out.push('\\');
                        out.push_str(other);
                    }
                }
            }
        } else if ch == '^' || ch == '_' {
            let is_sup = ch == '^';
            let (gs, ge, after) = read_group(chars, i + 1, end);
            let mut inner = String::new();
            render_tex_slice(chars, gs, ge, &mut inner, depth + 1);
            let it = inner.trim();
            let mapper = if is_sup {
                to_superscript_char
            } else {
                to_subscript_char
            };
            if !it.is_empty() && it.chars().all(|c| mapper(c).is_some()) {
                for c in it.chars() {
                    out.push(mapper(c).unwrap());
                }
            } else if !it.is_empty() {
                out.push(ch);
                if it.chars().count() > 1 {
                    out.push('(');
                    out.push_str(it);
                    out.push(')');
                } else {
                    out.push_str(it);
                }
            }
            i = after;
        } else if ch == '{' || ch == '}' {
            i += 1;
        } else if ch == '-' {
            out.push('−');
            i += 1;
        } else {
            out.push(ch);
            i += 1;
        }
    }
}

/// Splits `||hidden spoiler||` spans across both single text nodes and formatted
/// sibling inline nodes (e.g. `||**bold** secret||`), while leaving code spans,
/// math, links, empty `||||`, and unmatched delimiters untouched.
pub fn split_inline_spoilers(nodes: Vec<InlineNode>) -> Vec<InlineNode> {
    split_inline_spoilers_depth(nodes, 0)
}

fn split_inline_spoilers_depth(nodes: Vec<InlineNode>, depth: usize) -> Vec<InlineNode> {
    if depth >= MAX_MARKDOWN_INLINE_NESTING {
        return nodes;
    }
    enum Tok {
        Delim,
        Node(InlineNode),
    }
    let mut toks: Vec<Tok> = Vec::with_capacity(nodes.len());
    let mut delim_count = 0usize;
    for node in nodes {
        match node {
            InlineNode::Text(s) => {
                if s.contains("||") {
                    let mut rest = s.as_str();
                    while let Some(pos) = rest.find("||") {
                        if pos > 0 {
                            toks.push(Tok::Node(InlineNode::Text(rest[..pos].to_string())));
                        }
                        toks.push(Tok::Delim);
                        delim_count += 1;
                        rest = &rest[pos + 2..];
                    }
                    if !rest.is_empty() {
                        toks.push(Tok::Node(InlineNode::Text(rest.to_string())));
                    }
                } else {
                    toks.push(Tok::Node(InlineNode::Text(s)));
                }
            }
            InlineNode::Strong(v) => toks.push(Tok::Node(InlineNode::Strong(
                split_inline_spoilers_depth(v, depth + 1),
            ))),
            InlineNode::Emphasis(v) => toks.push(Tok::Node(InlineNode::Emphasis(
                split_inline_spoilers_depth(v, depth + 1),
            ))),
            InlineNode::Strikethrough(v) => toks.push(Tok::Node(InlineNode::Strikethrough(
                split_inline_spoilers_depth(v, depth + 1),
            ))),
            InlineNode::Spoiler(v) => toks.push(Tok::Node(InlineNode::Spoiler(
                split_inline_spoilers_depth(v, depth + 1),
            ))),
            other => toks.push(Tok::Node(other)),
        }
    }
    if delim_count < 2 {
        return toks
            .into_iter()
            .map(|t| match t {
                Tok::Delim => InlineNode::Text("||".to_string()),
                Tok::Node(n) => n,
            })
            .collect();
    }
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0usize;
    while i < toks.len() {
        if matches!(toks[i], Tok::Delim) {
            if let Some(rel_close) = toks[i + 1..].iter().position(|t| matches!(t, Tok::Delim)) {
                let close = i + 1 + rel_close;
                let has_non_ws = toks[i + 1..close].iter().any(|t| match t {
                    Tok::Node(InlineNode::Text(s)) => !s.trim().is_empty(),
                    Tok::Node(_) => true,
                    Tok::Delim => false,
                });
                if has_non_ws {
                    let mut inner = Vec::with_capacity(close - i - 1);
                    for t in &toks[i + 1..close] {
                        if let Tok::Node(n) = t {
                            inner.push(n.clone());
                        }
                    }
                    out.push(InlineNode::Spoiler(inner));
                    i = close + 1;
                    continue;
                }
            }
            out.push(InlineNode::Text("||".to_string()));
            i += 1;
        } else {
            if let Tok::Node(ref n) = toks[i] {
                out.push(n.clone());
            }
            i += 1;
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SmartLinkKind {
    GitHubPr,
    GitHubIssue,
    GitHubCommit,
    GitHubRepo,
    GitLabMr,
    GitLabIssue,
    LinearIssue,
    Figma,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartLinkChip {
    pub kind: SmartLinkKind,
    pub badge: &'static str,
    pub label: String,
}

fn percent_decode_utf8(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let b = input.as_bytes();
    let mut raw = Vec::with_capacity(b.len());
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
            && let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            raw.push(val);
            i += 3;
        } else {
            raw.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(raw).unwrap_or_else(|_| input.to_string())
}

/// Recognizes high-frequency engineering URLs (GitHub PR/Issue/Commit/Repo,
/// GitLab MR/Issue, Linear Issue, Figma design files) for inline semantic chip rendering.
pub fn detect_smart_link_chip(url: &str) -> Option<SmartLinkChip> {
    let trimmed = url.trim();
    let b = trimmed.as_bytes();
    let without_scheme = if b
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
    {
        &trimmed[8..]
    } else if b
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
    {
        &trimmed[7..]
    } else {
        return None;
    };
    let no_frag = without_scheme.split('#').next().unwrap_or(without_scheme);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let mut parts = no_query.split('/').filter(|s| !s.is_empty());
    let host = parts.next()?.to_ascii_lowercase();
    let segs: Vec<&str> = parts.collect();

    if host == "github.com" || host == "www.github.com" {
        if segs.len() >= 4 && segs[2] == "pull" && segs[3].chars().all(|c| c.is_ascii_digit()) {
            return Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubPr,
                badge: "PR",
                label: format!("{}/{}#{}", segs[0], segs[1], segs[3]),
            });
        }
        if segs.len() >= 4 && segs[2] == "issues" && segs[3].chars().all(|c| c.is_ascii_digit()) {
            return Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubIssue,
                badge: "Issue",
                label: format!("{}/{}#{}", segs[0], segs[1], segs[3]),
            });
        }
        if segs.len() >= 4
            && segs[2] == "commit"
            && segs[3].len() >= 7
            && segs[3].chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubCommit,
                badge: "Commit",
                label: format!("{}/{}@{}", segs[0], segs[1], &segs[3][..7]),
            });
        }
        if segs.len() == 2
            && !matches!(
                segs[0].to_ascii_lowercase().as_str(),
                "settings"
                    | "topics"
                    | "explore"
                    | "notifications"
                    | "marketplace"
                    | "features"
                    | "pricing"
                    | "login"
                    | "signup"
                    | "orgs"
                    | "users"
                    | "search"
            )
        {
            return Some(SmartLinkChip {
                kind: SmartLinkKind::GitHubRepo,
                badge: "GitHub",
                label: format!("{}/{}", segs[0], segs[1]),
            });
        }
    } else if host == "gitlab.com" || host == "www.gitlab.com" {
        if let Some(dash) = segs.iter().position(|&s| s == "-")
            && dash >= 2
            && segs.len() >= dash + 3
            && segs[dash + 2].chars().all(|c| c.is_ascii_digit())
        {
            let repo = segs[dash - 1];
            if segs[dash + 1] == "merge_requests" {
                return Some(SmartLinkChip {
                    kind: SmartLinkKind::GitLabMr,
                    badge: "MR",
                    label: format!("{repo}!{}", segs[dash + 2]),
                });
            }
            if segs[dash + 1] == "issues" {
                return Some(SmartLinkChip {
                    kind: SmartLinkKind::GitLabIssue,
                    badge: "Issue",
                    label: format!("{repo}#{}", segs[dash + 2]),
                });
            }
        }
    } else if (host == "linear.app" || host == "www.linear.app")
        && segs.len() >= 3
        && segs[1] == "issue"
        && segs[2].contains('-')
    {
        return Some(SmartLinkChip {
            kind: SmartLinkKind::LinearIssue,
            badge: "Linear",
            label: segs[2].to_string(),
        });
    } else if (host == "figma.com" || host == "www.figma.com")
        && segs.len() >= 2
        && matches!(segs[0], "file" | "design" | "board" | "proto")
    {
        let title = segs
            .get(2)
            .map(|s| {
                percent_decode_utf8(s)
                    .replace(['-', '_'], " ")
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Design".to_string());
        return Some(SmartLinkChip {
            kind: SmartLinkKind::Figma,
            badge: "Figma",
            label: title,
        });
    }
    None
}

/// Restores OarChat Markdown extensions (Callouts `> [!NOTE]`, inline spoilers `||...||`,
/// and `<details>` / `<summary>` disclosure tags) that a generic ProseMirror Markdown
/// serializer conservatively escapes with backslashes — while never modifying anything
/// inside fenced code blocks (including inside blockquotes), 4-space indented code blocks,
/// or single- and multi-line inline code spans.
pub fn unescape_wysiwyg_extensions(md: &str) -> String {
    if !md.contains('\\') && !md.contains("&#32;") && !md.contains("&#9;") {
        return md.to_string();
    }
    let lines: Vec<&str> = md.split('\n').collect();
    let mut out = String::with_capacity(md.len());
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    let mut fence_bq_depth = 0usize;
    let mut open_code_ticks: Option<usize> = None;
    let mut prev_blank_or_indented = true;
    let mut prev_bq_depth = 0usize;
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
                prev_blank_or_indented = true;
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
                            prev_blank_or_indented = true;
                            prev_bq_depth = matched_depth;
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
            prev_blank_or_indented = true;
            prev_bq_depth = bq_depth;
            para_cache = None;
            out.push_str(line);
            continue;
        }
        if bq_depth > prev_bq_depth {
            // Entering a deeper blockquote starts a new container/paragraph.
            open_code_ticks = None;
            prev_blank_or_indented = true;
            para_cache = None;
        }

        // CommonMark §4.5: fenced code delimiters allow at most 0..=3 leading spaces
        // (after stripping any enclosing blockquote markers).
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
                    prev_blank_or_indented = false;
                    prev_bq_depth = bq_depth;
                    para_cache = None;
                    out.push_str(line);
                    continue;
                }
            }
        }

        // CommonMark §4.4: 4-space / tab indented code blocks after blank/indented lines
        // (or on the first line of a newly opened blockquote).
        if open_code_ticks.is_none() && prev_blank_or_indented && is_indented_code_line(after_bq) {
            prev_blank_or_indented = true;
            prev_bq_depth = bq_depth;
            out.push_str(line);
            continue;
        }

        prev_blank_or_indented = false;
        prev_bq_depth = bq_depth;
        let fixed = unescape_line_outside_inline_code(
            line,
            &lines,
            idx,
            &mut para_cache,
            &mut open_code_ticks,
        );
        out.push_str(&fixed);
    }
    out
}

fn unescape_line_outside_inline_code(
    line: &str,
    lines: &[&str],
    line_idx: usize,
    para_cache: &mut Option<ParaLookahead>,
    open_code_ticks: &mut Option<usize>,
) -> String {
    // Fast-path when continuing an open multi-line inline code span across a line
    // with no backticks at all: the entire line stays verbatim code.
    if open_code_ticks.is_some() && !line.contains('`') {
        return line.to_string();
    }

    // Handle single- and multi-level blockquote callout prefixes (`> > \[!NOTE\]` -> `> > [!NOTE]`)
    // only when not continuing an open multi-line inline code span.
    let mut working = line.to_string();
    if open_code_ticks.is_none() {
        let mut cursor = 0usize;
        let mut quote_depth = 0usize;
        loop {
            let ws_len = working[cursor..]
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            let after_ws = cursor + ws_len;
            if working.as_bytes().get(after_ws) == Some(&b'>') {
                quote_depth += 1;
                cursor = after_ws + 1;
            } else {
                cursor = after_ws;
                break;
            }
        }
        if quote_depth > 0
            && let Some(rest) = working[cursor..].strip_prefix(r"\[!")
            && let Some(close) = rest.find(r"\]")
            && CalloutKind::from_tag(&rest[..close]).is_some()
        {
            let tag = &rest[..close];
            let tail = &rest[close + 2..];
            working = format!("{}[!{tag}]{tail}", &working[..cursor]);
        }
    }

    // Tokenize into Plain / CodeSpan segments per CommonMark exact backtick-run length
    // using `LineTickIndex` (`O(L)`), so inline code (single- and multi-line) is never
    // modified while `\|\|...\|\|` can pair cleanly across inline code spans.
    enum LineSeg {
        Plain(String),
        Code(String),
    }

    let started_in_code_span = open_code_ticks.is_some();
    let bytes = working.as_bytes();
    let tick_index = working.contains('`').then(|| LineTickIndex::build(bytes));
    let mut segs: Vec<LineSeg> = Vec::new();
    let mut pos = 0usize;
    let mut plain_start = 0usize;

    if let Some(tick_len) = *open_code_ticks {
        if let Some(close_end) = tick_index
            .as_ref()
            .and_then(|ti| ti.find_closing_end(0, tick_len))
        {
            segs.push(LineSeg::Code(working[..close_end].to_string()));
            *open_code_ticks = None;
            pos = close_end;
            plain_start = close_end;
        } else {
            return working;
        }
    }

    while pos < bytes.len() {
        if bytes[pos] == b'\\' && pos + 1 < bytes.len() && bytes[pos + 1].is_ascii_punctuation() {
            pos += 2;
            continue;
        }
        if bytes[pos] == b'`' {
            let tick_len = bytes[pos..].iter().take_while(|&&b| b == b'`').count();
            if let Some(end) = tick_index
                .as_ref()
                .and_then(|ti| ti.find_closing_end(pos + tick_len, tick_len))
            {
                if plain_start < pos {
                    segs.push(LineSeg::Plain(unescape_html_tags(
                        &working[plain_start..pos],
                    )));
                }
                segs.push(LineSeg::Code(working[pos..end].to_string()));
                pos = end;
                plain_start = end;
            } else if ParaLookahead::has_exact_ticks_after(para_cache, lines, line_idx, tick_len) {
                if plain_start < pos {
                    segs.push(LineSeg::Plain(unescape_html_tags(
                        &working[plain_start..pos],
                    )));
                }
                segs.push(LineSeg::Code(working[pos..].to_string()));
                *open_code_ticks = Some(tick_len);
                plain_start = working.len();
                break;
            } else {
                // Unclosed backtick run is literal text in CommonMark; skip the whole run.
                pos += tick_len;
            }
        } else {
            pos += 1;
        }
    }
    if plain_start < working.len() {
        segs.push(LineSeg::Plain(unescape_html_tags(&working[plain_start..])));
    }

    // Decode NSH 0.11+ `MarkdownFormat` line-boundary whitespace character references
    // (`&#32;` -> `' '`, `&#9;` -> `'\t'`) outside fenced/indented/inline code spans,
    // preserving user-typed literal `\&#32;` / `\&#9;` (preceded by an odd number of `\`).
    if !started_in_code_span && let Some(LineSeg::Plain(first)) = segs.first_mut() {
        decode_leading_space_ref(first);
    }
    if let Some(LineSeg::Plain(last)) = segs.last_mut() {
        decode_trailing_space_ref(last);
    }

    // Collect every `\|\|` marker across Plain segments (ignoring Code segments)
    const ESC_SP: &str = r"\|\|";
    let mut markers: Vec<(usize, usize)> = Vec::new();
    for (si, seg) in segs.iter().enumerate() {
        if let LineSeg::Plain(s) = seg {
            let mut from = 0usize;
            while let Some(rel) = s[from..].find(ESC_SP) {
                let abs = from + rel;
                markers.push((si, abs));
                from = abs + ESC_SP.len();
            }
        }
    }

    // Pair markers sequentially whenever content between open and close is non-whitespace
    let mut replace_positions: Vec<(usize, usize)> = Vec::new();
    let mut mi = 0usize;
    while mi + 1 < markers.len() {
        let (s1, p1) = markers[mi];
        let (s2, p2) = markers[mi + 1];
        let has_content = if s1 == s2 {
            let LineSeg::Plain(ref s) = segs[s1] else {
                unreachable!()
            };
            !s[p1 + ESC_SP.len()..p2].trim().is_empty()
        } else {
            // Spanning across at least one Code segment always has non-empty content
            true
        };
        if has_content {
            replace_positions.push((s1, p1));
            replace_positions.push((s2, p2));
            mi += 2;
        } else {
            mi += 1;
        }
    }

    // Reconstruct the line replacing only matched `\|\|` markers with `||`,
    // then unescape Markdown backslash-escapes (`\&`, `\_`, `\~`, `\*`, `\[`, `\]`)
    // that `MarkdownFormat::serialize` injected inside bare URLs.
    let mut out = String::with_capacity(working.len());
    let mut r_idx = 0usize;
    for (si, seg) in segs.into_iter().enumerate() {
        match seg {
            LineSeg::Code(c) => out.push_str(&c),
            LineSeg::Plain(s) => {
                let mut plain_buf = String::with_capacity(s.len());
                let mut cur = 0usize;
                while r_idx < replace_positions.len() && replace_positions[r_idx].0 == si {
                    let at = replace_positions[r_idx].1;
                    plain_buf.push_str(&s[cur..at]);
                    plain_buf.push_str("||");
                    cur = at + ESC_SP.len();
                    r_idx += 1;
                }
                plain_buf.push_str(&s[cur..]);
                let urls_fixed = unescape_bare_url_escapes(&plain_buf);
                out.push_str(&unescape_bare_email_escapes(&urls_fixed));
            }
        }
    }
    out
}

#[inline]
fn skip_task_list_checkbox(b: &[u8], after_list: usize) -> usize {
    let len = b.len();
    let mut t = after_list;
    while t < len && matches!(b[t], b' ' | b'\t') {
        t += 1;
    }
    if t + 3 < len
        && b[t] == b'['
        && matches!(b[t + 1], b' ' | b'x' | b'X')
        && b[t + 2] == b']'
        && matches!(b[t + 3], b' ' | b'\t')
    {
        t + 4
    } else {
        after_list
    }
}

#[inline]
fn line_container_prefix_len(s: &str) -> usize {
    let b = s.as_bytes();
    let len = b.len();
    let mut p = 0usize;
    // Skip any leading blockquote markers (`> ` / `>\t` / `>`).
    loop {
        let mut q = p;
        let mut spaces = 0usize;
        while q < len && b[q] == b' ' && spaces < 3 {
            q += 1;
            spaces += 1;
        }
        if q < len && b[q] == b'>' {
            q += 1;
            if q < len && matches!(b[q], b' ' | b'\t') {
                q += 1;
            }
            p = q;
        } else {
            break;
        }
    }
    // Skip up to 3 spaces before an ATX heading (`# `..`###### `) or list marker (`- `, `1. `),
    // including GFM task list checkboxes (`- [ ] `, `- [x] `, `1. [ ] `).
    let mut q = p;
    let mut spaces = 0usize;
    while q < len && b[q] == b' ' && spaces < 3 {
        q += 1;
        spaces += 1;
    }
    if q < len && b[q] == b'#' {
        let mut h = q;
        while h < len && b[h] == b'#' && h - q < 6 {
            h += 1;
        }
        if h < len && matches!(b[h], b' ' | b'\t') {
            return h + 1;
        }
    } else if q + 1 < len && matches!(b[q], b'-' | b'*' | b'+') && matches!(b[q + 1], b' ' | b'\t')
    {
        return skip_task_list_checkbox(b, q + 2);
    } else if q < len && b[q].is_ascii_digit() {
        let mut d = q;
        while d < len && b[d].is_ascii_digit() && d - q < 9 {
            d += 1;
        }
        if d + 1 < len && matches!(b[d], b'.' | b')') && matches!(b[d + 1], b' ' | b'\t') {
            return skip_task_list_checkbox(b, d + 2);
        }
    }
    p
}

fn decode_leading_space_ref(s: &mut String) {
    let p = line_container_prefix_len(s);
    let tail = &s[p..];
    if tail.starts_with("&#32;") {
        s.replace_range(p..p + 5, " ");
    } else if tail.starts_with("&#9;") {
        s.replace_range(p..p + 4, "\t");
    }
}

fn decode_trailing_space_ref(s: &mut String) {
    let end = if s.ends_with('\r') {
        s.len() - 1
    } else {
        s.len()
    };
    let head = &s[..end];
    let (entity_len, ch) = if head.ends_with("&#32;") {
        (5usize, " ")
    } else if head.ends_with("&#9;") {
        (4usize, "\t")
    } else {
        return;
    };
    let start = end - entity_len;
    let bs = s.as_bytes()[..start]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    if bs % 2 == 0 {
        s.replace_range(start..end, ch);
    }
}

#[inline]
fn is_bare_url_boundary_before(c: char) -> bool {
    crate::url_bound(c) || matches!(c, '*' | '_' | '~' | '|')
}

#[inline]
fn contains_bare_url_hint_or_escaped_ci(s: &str) -> bool {
    if crate::contains_url_hint_ci(s) || s.contains(r"\://") {
        return true;
    }
    let b = s.as_bytes();
    b.len() >= 5
        && b.windows(5)
            .any(|w| w[..3].eq_ignore_ascii_case(b"www") && &w[3..] == b"\\.")
}

/// Returns `(consumed_bytes, optional_backslash_offset_to_drop)` for bare URL prefixes,
/// including NSH 0.11+ `MarkdownFormat` autolink-separator escapes (`https\://`, `http\://`, `www\.`).
#[inline]
fn bare_url_prefix_match(rb: &[u8]) -> Option<(usize, Option<usize>)> {
    if rb.len() >= 8 && rb[..8].eq_ignore_ascii_case(b"https://") {
        Some((8, None))
    } else if rb.len() >= 9 && rb[..5].eq_ignore_ascii_case(b"https") && &rb[5..9] == b"\\://" {
        Some((9, Some(5)))
    } else if rb.len() >= 7 && rb[..7].eq_ignore_ascii_case(b"http://") {
        Some((7, None))
    } else if rb.len() >= 8 && rb[..4].eq_ignore_ascii_case(b"http") && &rb[4..8] == b"\\://" {
        Some((8, Some(4)))
    } else if rb.len() >= 4 && rb[..4].eq_ignore_ascii_case(b"www.") {
        Some((4, None))
    } else if rb.len() >= 5 && rb[..3].eq_ignore_ascii_case(b"www") && &rb[3..5] == b"\\." {
        Some((5, Some(3)))
    } else {
        None
    }
}

fn build_paren_close_map(bytes: &[u8]) -> std::collections::HashMap<usize, usize> {
    let mut paren_close = std::collections::HashMap::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut p = 0usize;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' if p + 1 < bytes.len() && bytes[p + 1].is_ascii_punctuation() => p += 2,
            b'(' => {
                stack.push(p);
                p += 1;
            }
            b')' => {
                if let Some(open) = stack.pop() {
                    paren_close.insert(open, p);
                }
                p += 1;
            }
            _ => p += 1,
        }
    }
    paren_close
}

/// Matches a valid CommonMark/GFM `<...>` autolink (no whitespace or nested `<`, containing `:`
/// or `@`) or HTML open/close tag starting at `start`, returning the exclusive end byte offset.
/// Plain prose inequalities like `if x<y then email alice\@oarchat.com and z>0` return `None`.
fn match_angle_autolink_or_html_tag(seg: &str, start: usize) -> Option<usize> {
    let b = seg.as_bytes();
    let len = b.len();
    if start + 2 >= len || b[start] != b'<' {
        return None;
    }
    // 1. Closing HTML tag: `</tagname\s*>`
    if b[start + 1] == b'/' {
        let mut p = start + 2;
        if p >= len || !b[p].is_ascii_alphabetic() {
            return None;
        }
        p += 1;
        while p < len && (b[p].is_ascii_alphanumeric() || b[p] == b'-') {
            p += 1;
        }
        while p < len && b[p].is_ascii_whitespace() {
            p += 1;
        }
        return (p < len && b[p] == b'>').then_some(p + 1);
    }
    if !b[start + 1].is_ascii_alphabetic() {
        return None;
    }
    // 2. Autolink: `<scheme:...>` or `<user@domain>` with no whitespace or `<`.
    {
        let mut p = start + 1;
        let mut has_sep = false;
        while p < len && !b[p].is_ascii_whitespace() && b[p] != b'<' && b[p] != b'>' {
            if b[p] == b':' || b[p] == b'@' {
                has_sep = true;
            }
            p += 1;
        }
        if p < len && b[p] == b'>' && has_sep {
            return Some(p + 1);
        }
    }
    // 3. CommonMark HTML open / self-closing tag:
    //    `<tagname (ws+ attr_name (ws* '=' ws* attr_val)?)* ws* '/'? '>'`
    let mut p = start + 2;
    while p < len && (b[p].is_ascii_alphanumeric() || b[p] == b'-') {
        p += 1;
    }
    loop {
        let ws_start = p;
        while p < len && b[p].is_ascii_whitespace() {
            p += 1;
        }
        if p >= len {
            return None;
        }
        if b[p] == b'>' {
            return Some(p + 1);
        }
        if b[p] == b'/' {
            return (p + 1 < len && b[p + 1] == b'>').then_some(p + 2);
        }
        if p == ws_start {
            return None;
        }
        // Attribute name: `[A-Za-z_:][A-Za-z0-9_.:-]*`
        if !(b[p].is_ascii_alphabetic() || b[p] == b'_' || b[p] == b':') {
            return None;
        }
        p += 1;
        while p < len && (b[p].is_ascii_alphanumeric() || matches!(b[p], b'_' | b'.' | b':' | b'-'))
        {
            p += 1;
        }
        let after_name = p;
        while p < len && b[p].is_ascii_whitespace() {
            p += 1;
        }
        if p < len && b[p] == b'=' {
            p += 1;
            while p < len && b[p].is_ascii_whitespace() {
                p += 1;
            }
            if p >= len {
                return None;
            }
            if b[p] == b'"' || b[p] == b'\'' {
                let quote = b[p];
                p += 1;
                while p < len && b[p] != quote {
                    p += 1;
                }
                if p >= len {
                    return None;
                }
                p += 1;
            } else {
                let val_start = p;
                while p < len
                    && !b[p].is_ascii_whitespace()
                    && !matches!(b[p], b'"' | b'\'' | b'=' | b'<' | b'>' | b'`')
                {
                    p += 1;
                }
                if p == val_start {
                    return None;
                }
            }
        } else {
            p = after_name;
        }
    }
}

/// Removes Markdown backslash escapes (`\&`, `\_`, `\~`, `\*`, `\[`, `\]`, `\!`, `\$`)
/// injected inside bare `http://` / `https://` / `www.` URLs by WYSIWYG
/// Markdown serializers, without touching code spans, `<url>` autolinks,
/// explicit `](url)` destinations, or non-URL text after unbalanced `]` / `)`.
pub fn unescape_bare_url_escapes(seg: &str) -> String {
    if !seg.contains('\\') || !contains_bare_url_hint_or_escaped_ci(seg) {
        return seg.to_string();
    }
    let bytes = seg.as_bytes();
    let len = bytes.len();
    let paren_close = seg.contains("](").then(|| build_paren_close_map(bytes));
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    while i < len {
        // Respect backslash escapes outside bare URLs (`\<`, `\]`, etc.).
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1].is_ascii_punctuation() {
            out.push_str(&seg[i..i + 2]);
            i += 2;
            continue;
        }
        // Never rewrite `<url>` autolinks or HTML tags (`<a href="...">`).
        if bytes[i] == b'<'
            && let Some(end) = match_angle_autolink_or_html_tag(seg, i)
        {
            out.push_str(&seg[i..end]);
            i = end;
            continue;
        }
        // Never rewrite balanced explicit Markdown link destinations `](...)`.
        // Pre-matched O(N) parens ensure an earlier unclosed `](` never breaks
        // skipping a subsequent valid `[label](url)` span.
        if bytes[i] == b']'
            && i + 1 < len
            && bytes[i + 1] == b'('
            && let Some(&close_paren) = paren_close.as_ref().and_then(|m| m.get(&(i + 1)))
        {
            let end = close_paren + 1;
            out.push_str(&seg[i..end]);
            i = end;
            continue;
        }

        if let Some((plen, drop_bs)) = bare_url_prefix_match(&bytes[i..]) {
            let has_host_after =
                drop_bs.is_none() || seg[i + plen..].chars().next().is_some_and(crate::url_ch);
            let at_bound = i == 0
                || seg[..i]
                    .chars()
                    .next_back()
                    .is_some_and(is_bare_url_boundary_before);
            let inside_md_dest = (i >= 2 && &bytes[i - 2..i] == b"](")
                || seg[..i].trim_end_matches([' ', '\t']).ends_with("](");
            let inside_angle = i >= 1 && bytes[i - 1] == b'<' && {
                let bs = bytes[..i - 1]
                    .iter()
                    .rev()
                    .take_while(|&&b| b == b'\\')
                    .count();
                bs % 2 == 0
            };
            if has_host_after && at_bound && !inside_md_dest && !inside_angle {
                if let Some(bs_rel) = drop_bs {
                    out.push_str(&seg[i..i + bs_rel]);
                    out.push_str(&seg[i + bs_rel + 1..i + plen]);
                } else {
                    out.push_str(&seg[i..i + plen]);
                }
                i += plen;
                let mut in_path = false;
                let mut prev_ch: Option<char> = None;
                let mut po = 0usize;
                let mut pc = 0usize;
                let mut bo = 0usize;
                let mut bc = 0usize;
                while i < len {
                    let b = bytes[i];
                    if b == b'\\'
                        && i + 1 < len
                        && (is_bare_url_escape_byte(bytes[i + 1])
                            || bytes[i + 1] == b'@'
                            || (bytes[i + 1] == b':' && bytes.get(i + 2..i + 4) == Some(b"//")))
                    {
                        if bytes[i + 1] == b']' && bc >= bo {
                            break;
                        }
                        let next_c = bytes[i + 1] as char;
                        match next_c {
                            '[' => bo += 1,
                            ']' => bc += 1,
                            _ => {}
                        }
                        out.push(next_c);
                        prev_ch = Some(next_c);
                        i += 2;
                        continue;
                    }
                    let ch = seg[i..].chars().next().unwrap();
                    if !crate::url_ch(ch) || (ch == ']' && bc >= bo) || (ch == ')' && pc >= po) {
                        break;
                    }
                    if crate::is_cjk_ideograph(ch) {
                        let prev_allows_iri = in_path
                            && prev_ch.is_some_and(|p| {
                                crate::is_cjk_ideograph(p)
                                    || matches!(p, '/' | '=' | '#' | '_' | '-' | '&' | '%' | '?')
                            });
                        if !prev_allows_iri {
                            break;
                        }
                    }
                    if matches!(ch, '/' | '?' | '#') {
                        in_path = true;
                    }
                    match ch {
                        '(' => po += 1,
                        ')' => pc += 1,
                        '[' => bo += 1,
                        ']' => bc += 1,
                        _ => {}
                    }
                    out.push(ch);
                    prev_ch = Some(ch);
                    i += ch.len_utf8();
                }
                continue;
            }
        }
        let ch = seg[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Removes NSH 0.11+ `MarkdownFormat` autolink-separator backslash escapes (`user\@domain.tld`,
/// including escaped underscores in the local part such as `john\_doe\@oarchat.com`)
/// on bare email addresses outside `<...>` autolinks, HTML tags, and balanced `](...)` destinations.
fn unescape_bare_email_escapes(seg: &str) -> std::borrow::Cow<'_, str> {
    if !seg.contains(r"\@") {
        return std::borrow::Cow::Borrowed(seg);
    }
    let bytes = seg.as_bytes();
    let len = bytes.len();
    let paren_close = seg.contains("](").then(|| build_paren_close_map(bytes));
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'\\' && i + 1 < len {
            if bytes[i + 1] == b'@' {
                // Check local part immediately before `\@` (`[A-Za-z0-9+._-]+`, also allowing
                // `MarkdownFormat`-escaped `\_` segments, not immediately after `/`).
                let out_bytes = out.as_bytes();
                let mut ls = out_bytes.len();
                let mut has_escaped_underscore = false;
                while ls > 0 {
                    let b = out_bytes[ls - 1];
                    if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.') {
                        ls -= 1;
                    } else if b == b'_' {
                        // Count consecutive backslashes before `_`; an odd count means `\_` is escaped.
                        let bs = out_bytes[..ls - 1]
                            .iter()
                            .rev()
                            .take_while(|&&c| c == b'\\')
                            .count();
                        if bs % 2 == 1 {
                            has_escaped_underscore = true;
                            ls -= 2;
                        } else {
                            ls -= 1;
                        }
                    } else {
                        break;
                    }
                }
                let valid_local = ls < out_bytes.len() && (ls == 0 || out_bytes[ls - 1] != b'/');
                // Check domain immediately after `@`: at least one `.` before alnum, ending with alpha.
                let mut valid_domain = false;
                if valid_local {
                    let mut has_dot = false;
                    let mut last_alpha = false;
                    let mut d = i + 2;
                    while d < len {
                        let b = bytes[d];
                        if b == b'.' && bytes.get(d + 1).is_some_and(u8::is_ascii_alphanumeric) {
                            has_dot = true;
                            last_alpha = false;
                        } else if b.is_ascii_alphabetic() {
                            last_alpha = true;
                        } else if b.is_ascii_digit() || b == b'-' {
                            last_alpha = false;
                        } else {
                            break;
                        }
                        d += 1;
                    }
                    valid_domain = has_dot && last_alpha;
                }
                if valid_domain {
                    if has_escaped_underscore {
                        let unescaped_local = out[ls..].replace(r"\_", "_");
                        out.replace_range(ls.., &unescaped_local);
                    }
                    out.push('@');
                } else {
                    out.push_str(r"\@");
                }
                i += 2;
                continue;
            }
            if bytes[i + 1].is_ascii_punctuation() {
                out.push_str(&seg[i..i + 2]);
                i += 2;
                continue;
            }
        }
        if bytes[i] == b'<'
            && let Some(end) = match_angle_autolink_or_html_tag(seg, i)
        {
            out.push_str(&seg[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b']'
            && i + 1 < len
            && bytes[i + 1] == b'('
            && let Some(&close_paren) = paren_close.as_ref().and_then(|m| m.get(&(i + 1)))
        {
            let end = close_paren + 1;
            out.push_str(&seg[i..end]);
            i = end;
            continue;
        }
        let ch = seg[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    std::borrow::Cow::Owned(out)
}

fn matched_details_or_summary_prefix_len(tail: &str) -> Option<usize> {
    for tag in ["<details", "</details", "<summary", "</summary"] {
        if tail
            .as_bytes()
            .get(..tag.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(tag.as_bytes()))
            && tail[tag.len()..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_whitespace())
        {
            return Some(tag.len());
        }
    }
    None
}

fn unescape_html_tags(seg: &str) -> String {
    if !seg.contains(r"\<") {
        return seg.to_string();
    }
    let bytes = seg.as_bytes();
    let mut out = String::with_capacity(seg.len());
    let mut no_gt_from = usize::MAX;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let bs_start = i;
            while i < bytes.len() && bytes[i] == b'\\' {
                i += 1;
            }
            let bs_count = i - bs_start;
            let is_details_or_summary = (bs_count % 2 == 1)
                && i < bytes.len()
                && bytes[i] == b'<'
                && i < no_gt_from
                && matched_details_or_summary_prefix_len(&seg[i..]).is_some_and(|pfx_len| {
                    let mut p = i + pfx_len;
                    while p < bytes.len() {
                        match bytes[p] {
                            b'>' => return true,
                            b'<' => return false,
                            _ => p += 1,
                        }
                    }
                    no_gt_from = i;
                    false
                });
            if is_details_or_summary {
                // Drop only the single escaping backslash immediately before `<`.
                out.push_str(&seg[bs_start..i - 1]);
            } else {
                out.push_str(&seg[bs_start..i]);
            }
        } else {
            let ch = seg[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Detects Obsidian/GitHub callout syntax (`> [!NOTE] Optional title\n> body`)
/// inside a plain `BlockQuote` when `pulldown-cmark` did not parse it as a bare
/// GFM alert (for example when a custom title is present on the tag line).
pub fn extract_obsidian_callout(
    mut blocks: Vec<MarkdownBlock>,
) -> Result<(CalloutKind, Option<String>, Vec<MarkdownBlock>), Vec<MarkdownBlock>> {
    let Some(MarkdownBlock::Paragraph(first_inlines)) = blocks.first() else {
        return Err(blocks);
    };
    // `pulldown-cmark` emits `[` and `]` as separate `Event::Text` tokens;
    // collect the first line's leading text prefix to parse `[!TAG] Optional title`.
    let mut lead_text = String::new();
    let mut lead_text_count = 0usize;
    for node in first_inlines {
        if let InlineNode::Text(s) = node {
            lead_text.push_str(s);
            lead_text_count += 1;
            if s.contains('\n') {
                break;
            }
        } else {
            break;
        }
    }
    let trimmed = lead_text.trim_start();
    let Some(rest) = trimmed.strip_prefix("[!") else {
        return Err(blocks);
    };
    let Some(close_bracket) = rest.find(']') else {
        return Err(blocks);
    };
    let tag = &rest[..close_bracket];
    let Some(kind) = CalloutKind::from_tag(tag) else {
        return Err(blocks);
    };
    let after_bracket = &rest[close_bracket + 1..];
    if !after_bracket.is_empty() && !after_bracket.starts_with(char::is_whitespace) {
        return Err(blocks);
    }
    let after_tag_owned = after_bracket.trim_start_matches([' ', '\t']).to_string();

    // Separate the first line (optional custom title) from the remaining body lines
    let MarkdownBlock::Paragraph(mut inlines) = blocks.remove(0) else {
        unreachable!();
    };
    let mut title_parts = Vec::new();
    let mut remaining_inlines = Vec::new();
    let mut hit_break = false;

    let after_tag_text = after_tag_owned.as_str();
    if let Some((title_line, body_rest)) = after_tag_text.split_once('\n') {
        let t = title_line.trim();
        if !t.is_empty() {
            title_parts.push(t.to_string());
        }
        if !body_rest.is_empty() {
            remaining_inlines.push(InlineNode::Text(body_rest.to_string()));
        }
        hit_break = true;
    } else if !after_tag_text.is_empty() {
        title_parts.push(after_tag_text.to_string());
    }

    for node in inlines.drain(lead_text_count..) {
        if hit_break {
            remaining_inlines.push(node);
        } else if matches!(node, InlineNode::SoftBreak | InlineNode::HardBreak) {
            hit_break = true;
        } else {
            let mut buf = String::new();
            push_inlines_plain(&[node], &mut buf);
            if !buf.is_empty() {
                title_parts.push(buf);
            }
        }
    }

    if !remaining_inlines.is_empty() {
        blocks.insert(0, MarkdownBlock::Paragraph(remaining_inlines));
    }
    let custom_title = {
        let joined = title_parts.join("").trim().to_string();
        (!joined.is_empty()).then_some(joined)
    };
    Ok((kind, custom_title, blocks))
}

#[cfg(test)]
mod tests {
    use super::{toggle_task_checkbox, unescape_bare_url_escapes, unescape_wysiwyg_extensions};

    #[test]
    fn unescape_wysiwyg_nsh_0_11_space_refs_and_autolink_escapes() {
        // Trailing/leading whitespace character references emitted by NSH 0.11 `MarkdownFormat`
        assert_eq!(
            unescape_wysiwyg_extensions("hello @Alice&#32;"),
            "hello @Alice "
        );
        assert_eq!(
            unescape_wysiwyg_extensions("请看 @林一&#32;"),
            "请看 @林一 "
        );
        assert_eq!(
            unescape_wysiwyg_extensions("&#32;indented&#9;"),
            " indented\t"
        );
        assert_eq!(
            unescape_wysiwyg_extensions("> &#32;# Quote&#32;"),
            ">  # Quote "
        );
        assert_eq!(unescape_wysiwyg_extensions("- &#32;item&#32;"), "-  item ");
        assert_eq!(
            unescape_wysiwyg_extensions("### &#32;Plan&#32;"),
            "###  Plan "
        );
        // Escaped literal `\&#32;` and code spans/blocks stay verbatim
        assert_eq!(
            unescape_wysiwyg_extensions(r"literal \&#32;"),
            r"literal \&#32;"
        );
        assert_eq!(unescape_wysiwyg_extensions(r"slash \\&#32;"), r"slash \\ ");
        assert_eq!(
            unescape_wysiwyg_extensions("inline `&#32;`"),
            "inline `&#32;`"
        );
        assert_eq!(unescape_wysiwyg_extensions("`code`&#32;"), "`code` ");
        assert_eq!(
            unescape_wysiwyg_extensions("```txt\nhello&#32;\n```"),
            "```txt\nhello&#32;\n```"
        );
        // Bare URL autolink separator escapes emitted by NSH 0.11 (`https\://`, `http\://`, `www\.`)
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"https\://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE\&s=46"
            ),
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"see http\://example.com/?next=https\://b.com\&e=a\@b.com"
            ),
            "see http://example.com/?next=https://b.com&e=a@b.com"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"visit Www\.example.com/a\_b\&c=1"),
            "visit Www.example.com/a_b&c=1"
        );
        // Explicit link destinations and angle autolinks stay untouched
        assert_eq!(
            unescape_bare_url_escapes(r"[label](https\://b.com/?c=3\&d=4)"),
            r"[label](https\://b.com/?c=3\&d=4)"
        );
        assert_eq!(
            unescape_bare_url_escapes(r"<https\://example.com/?a=1\&b=2>"),
            r"<https\://example.com/?a=1\&b=2>"
        );
        // Bare email autolink separator escapes emitted by NSH 0.11 (`alice\@oarchat.com`)
        assert_eq!(
            unescape_wysiwyg_extensions(
                r"Contact alice\@oarchat.com and bob.smith+1\@sub.example.co.uk&#32;"
            ),
            "Contact alice@oarchat.com and bob.smith+1@sub.example.co.uk "
        );
        // Plain prose inequalities (`x<y ... z>0`) must NOT swallow bare email escapes between `<` and `>`
        assert_eq!(
            unescape_wysiwyg_extensions(r"if x<y then email alice\@oarchat.com and z>0"),
            "if x<y then email alice@oarchat.com and z>0"
        );
        // Real HTML tags and angle autolinks still keep their interior escapes untouched
        assert_eq!(
            unescape_wysiwyg_extensions(r#"<a href="mailto:alice\@oarchat.com">mail</a>"#),
            r#"<a href="mailto:alice\@oarchat.com">mail</a>"#
        );
        // Task list checkboxes (`- [ ] `, `- [x] `, `- [X] `, `1. [ ] `) decode leading space refs cleanly
        assert_eq!(
            unescape_wysiwyg_extensions("- [ ] &#32;task&#32;"),
            "- [ ]  task "
        );
        assert_eq!(
            unescape_wysiwyg_extensions("- [x] &#9;done"),
            "- [x] \tdone"
        );
        assert_eq!(
            unescape_wysiwyg_extensions("- [X] &#32;done"),
            "- [X]  done"
        );
        assert_eq!(
            unescape_wysiwyg_extensions("1. [ ] &#32;ordered task"),
            "1. [ ]  ordered task"
        );
        assert_eq!(
            unescape_wysiwyg_extensions("> - [ ] &#32;quoted task"),
            "> - [ ]  quoted task"
        );
        // Underscore email addresses serialized by NSH 0.11 `MarkdownFormat` (`john\_doe\@oarchat.com`)
        // round-trip cleanly back to `john_doe@oarchat.com` without stranding `\_`
        assert_eq!(
            unescape_wysiwyg_extensions(r"Mail john\_doe\@oarchat.com or a\_b\_c\@sub.example.org"),
            "Mail john_doe@oarchat.com or a_b_c@sub.example.org"
        );
        // Non-email, double-backslash, inline code, angle autolink & link dest stay untouched
        assert_eq!(unescape_wysiwyg_extensions(r"not\@domain"), r"not\@domain");
        assert_eq!(
            unescape_wysiwyg_extensions(r"keep\\@oarchat.com"),
            r"keep\\@oarchat.com"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"`alice\@oarchat.com`"),
            r"`alice\@oarchat.com`"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"<alice\@oarchat.com>"),
            r"<alice\@oarchat.com>"
        );
        assert_eq!(
            unescape_wysiwyg_extensions(r"[mail](mailto:alice\@oarchat.com)"),
            r"[mail](mailto:alice\@oarchat.com)"
        );
    }

    #[test]
    fn unescape_bare_url_escapes_is_linear_on_whitespace_heavy_input() {
        let spaces = " ".repeat(50_000);
        let bare = format!("{spaces}https://example.com/a\\&b\\_c");
        let expected_bare = format!("{spaces}https://example.com/a&b_c");
        let in_md_dest = format!("]({spaces}https://example.com/a\\&b");

        let t0 = std::time::Instant::now();
        assert_eq!(unescape_bare_url_escapes(&bare), expected_bare);
        assert_eq!(unescape_bare_url_escapes(&in_md_dest), in_md_dest);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "unescape_bare_url_escapes must be linear on whitespace-heavy strings, took {elapsed:?}"
        );
    }

    #[test]
    fn toggle_task_checkbox_unwinds_unclosed_details_at_blockquote_list_item_and_table_end() {
        // 1. Unclosed `<details>` inside BlockQuote, Item, and Table must unwind when those
        // containers close so a subsequent raw `<summary>Fake</summary>\n- [ ] raw\n</details>`
        // block outside the container is NOT mis-scanned as task 0 (fails without unwind!).
        let trailing_probe = concat!(
            "<summary>Fake</summary>\n",
            "- [ ] raw\n",
            "</details>\n",
            "\n",
            "- [ ] real"
        );
        let cases = [
            (
                "blockquote",
                format!("> <details><summary>Open</summary>\n\n{trailing_probe}"),
            ),
            (
                "list_item",
                format!("- <details><summary>Open</summary>\n\n{trailing_probe}"),
            ),
            (
                "table",
                format!("| Col |\n| --- |\n| <details> |\n\n{trailing_probe}"),
            ),
        ];
        for (label, md) in cases {
            let toggled = toggle_task_checkbox(&md, 0)
                .unwrap_or_else(|| panic!("{label}: expected task 0 to toggle"));
            assert!(
                toggled.contains("- [ ] raw") && toggled.contains("- [x] real"),
                "{label}: container end must unwind html_details_depth so raw block is not treated as task 0:\n{toggled}"
            );
        }

        // 2. >= 8 unclosed `<details>` inside Table cells, List Items, and BlockQuotes must
        // unwind rather than saturating MAX_DETAILS_NESTING_DEPTH (8) and hiding a following
        // `<details>` task checkbox (fails without unwind!).
        let table_8 = concat!(
            "| A | B |\n",
            "| --- | --- |\n",
            "| <details> | <details> |\n",
            "| <details> | <details> |\n",
            "| <details> | <details> |\n",
            "| <details> | <details> |\n",
            "\n",
            "<details><summary>After table</summary>\n",
            "\n",
            "- [ ] after table checkbox\n",
            "\n",
            "</details>"
        );
        let toggled_t = toggle_task_checkbox(table_8, 0)
            .expect("toggle checkbox after 8 unclosed table-cell details");
        assert!(
            toggled_t.contains("- [x] after table checkbox"),
            "table end must unwind html_details_depth: {toggled_t}"
        );

        let list_8 = concat!(
            "- <details><summary>1</summary>\n",
            "- <details><summary>2</summary>\n",
            "- <details><summary>3</summary>\n",
            "- <details><summary>4</summary>\n",
            "- <details><summary>5</summary>\n",
            "- <details><summary>6</summary>\n",
            "- <details><summary>7</summary>\n",
            "- <details><summary>8</summary>\n",
            "\n",
            "<details><summary>After list</summary>\n",
            "\n",
            "- [ ] after list checkbox\n",
            "\n",
            "</details>"
        );
        let toggled_l =
            toggle_task_checkbox(list_8, 0).expect("toggle checkbox after 8 unclosed list details");
        assert!(
            toggled_l.contains("- [x] after list checkbox"),
            "list/item end must unwind html_details_depth: {toggled_l}"
        );

        let quote_8 = concat!(
            "> <details><summary>1</summary>\n\n",
            "> <details><summary>2</summary>\n\n",
            "> <details><summary>3</summary>\n\n",
            "> <details><summary>4</summary>\n\n",
            "> <details><summary>5</summary>\n\n",
            "> <details><summary>6</summary>\n\n",
            "> <details><summary>7</summary>\n\n",
            "> <details><summary>8</summary>\n\n",
            "<details><summary>After quotes</summary>\n",
            "\n",
            "- [ ] after quotes checkbox\n",
            "\n",
            "</details>"
        );
        let toggled_q = toggle_task_checkbox(quote_8, 0)
            .expect("toggle checkbox after 8 unclosed blockquote details");
        assert!(
            toggled_q.contains("- [x] after quotes checkbox"),
            "blockquote end must unwind html_details_depth: {toggled_q}"
        );
    }
}
