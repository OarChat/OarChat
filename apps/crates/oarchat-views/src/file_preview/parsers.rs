//! Bounded, zero-cloud, Pure Rust parsers for spreadsheets, Word, PowerPoint,
//! PDF, archives, SVG, JSON/YAML/TOML, and unified diff files.

use super::{
    ArchiveEntry, ArchiveKind, DiffLine, DiffLineKind, DocBlock, DocTextRun, DocTocItem,
    FilePreviewDecodeError, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_SUBFILE_BYTES, MAX_DOC_BLOCKS,
    MAX_DOC_INLINE_IMAGES, MAX_INFLATED_BYTES, MAX_PDF_PAGES, MAX_SHEET_COLS, MAX_SHEET_ROWS,
    MAX_SHEETS, MAX_SLIDES, MAX_TEXT_PREVIEW_BYTES, ParsedArchive, ParsedDiff, ParsedFilePreview,
    ParsedPdfDoc, ParsedSlide, ParsedSlideDeck, ParsedSpreadsheet, ParsedStructuredData, ParsedSvg,
    ParsedWordDoc, PreviewFormat, RenderedPageBitmap, SpreadsheetSheet, StructuredNode,
    StructuredValue, classify_preview_format,
};
use crate::attachments as att;
use calamine::{Data, DataRef, Reader, Xls, XlsOptions, Xlsb, Xlsx, open_workbook_from_rs};
use flate2::read::{GzDecoder, ZlibDecoder};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::sync::{Arc, OnceLock};

const MAX_STRUCTURED_NODES: usize = 4_000;
const MAX_DIFF_LINES: usize = 4_000;
const MAX_SVG_RASTER_DIM: u32 = 1024;
const MAX_PDF_RASTER_DIM: u32 = 1600;
const MAX_NESTED_PREVIEW_DEPTH: u8 = 1;
const MAX_EMBEDDED_IMAGE_DIM: u32 = 1024;
const MAX_DOC_TOTAL_RGBA_BYTES: usize = 24 * 1024 * 1024;
const MAX_PDF_TOTAL_INFLATED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PDF_SINGLE_STREAM_BYTES: usize = 24 * 1024 * 1024;
const MAX_SHEET_SCANNED_CELLS: usize = 500_000;
const MAX_SVG_USE_ELEMENTS: usize = 500;
const MAX_SVG_EXPANDED_USE_NODES: usize = 5_000;
const MAX_SVG_EMBEDDED_RASTER_BYTES: usize = 2 * 1024 * 1024;
const MAX_SVG_EMBEDDED_RASTER_DIM: u32 = 4096;
const MAX_SVG_EMBEDDED_RASTER_PIXELS: usize = 4_000_000;

pub(super) fn decode_file_preview_inner(
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
    depth: u8,
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let fmt = classify_preview_format(name, mime);
    if fmt == PreviewFormat::Unsupported {
        // Inside archives, raster images can be previewed directly via our local decoder.
        if depth > 0
            && att::is_raster_image_attachment(name, mime)
            && let Some((w, h, rgba)) = crate::media::decode_avatar_rgba(&bytes)
        {
            return Ok(ParsedFilePreview::RasterImage(RenderedPageBitmap {
                width: w,
                height: h,
                rgba: Arc::new(rgba),
            }));
        }
        return Err(FilePreviewDecodeError::Unsupported);
    }

    let max_bytes = fmt.max_download_bytes();
    if bytes.len() > max_bytes {
        return Err(FilePreviewDecodeError::TooLarge {
            max_bytes: max_bytes as u64,
        });
    }

    match fmt {
        PreviewFormat::Spreadsheet => parse_spreadsheet_binary(bytes),
        PreviewFormat::DelimitedTable => {
            let text = decode_text_smart(&bytes);
            parse_delimited_text(name, &text)
        }
        PreviewFormat::WordDocument => parse_word_document(name, &bytes),
        PreviewFormat::SlideDeck => parse_slide_deck(name, &bytes),
        PreviewFormat::PdfDocument => parse_pdf_document(bytes),
        PreviewFormat::ArchiveTree => {
            if depth >= MAX_NESTED_PREVIEW_DEPTH {
                return Err(FilePreviewDecodeError::Unsupported);
            }
            parse_archive(name, bytes)
        }
        PreviewFormat::VectorSvg => {
            let text = decode_text_smart(&bytes);
            parse_svg_document(&text)
        }
        PreviewFormat::StructuredData => {
            let text = decode_text_smart(&bytes);
            Ok(ParsedFilePreview::Structured(parse_structured_data(
                name, &text,
            )))
        }
        PreviewFormat::UnifiedDiff => {
            let text = decode_text_smart(&bytes);
            Ok(ParsedFilePreview::Diff(parse_unified_diff(&text)))
        }
        PreviewFormat::Markdown | PreviewFormat::CodeOrText => {
            const MAX_PREVIEW_CHARS: usize = 256 * 1024;
            let truncated = bytes.len() > MAX_PREVIEW_CHARS;
            let slice = &bytes[..bytes.len().min(MAX_PREVIEW_CHARS)];
            let text = decode_text_smart(slice);
            Ok(ParsedFilePreview::PlainText {
                text,
                language: att::code_language_for_filename(name),
                truncated,
            })
        }
        PreviewFormat::Unsupported => Err(FilePreviewDecodeError::Unsupported),
    }
}

pub(super) fn decode_text_preview_inner(
    name: &str,
    mime: &str,
    text: &str,
) -> Option<ParsedFilePreview> {
    if text.len() > MAX_TEXT_PREVIEW_BYTES {
        return None;
    }
    match classify_preview_format(name, mime) {
        PreviewFormat::DelimitedTable => parse_delimited_text(name, text).ok(),
        PreviewFormat::VectorSvg => parse_svg_document(text).ok(),
        PreviewFormat::StructuredData => Some(ParsedFilePreview::Structured(
            parse_structured_data(name, text),
        )),
        PreviewFormat::UnifiedDiff => Some(ParsedFilePreview::Diff(parse_unified_diff(text))),
        _ => None,
    }
}

/// Smartly decodes UTF-8 (with optional BOM and safe multi-byte boundary trimming when
/// a byte prefix slice cuts a trailing UTF-8 sequence), UTF-16LE/BE (with BOM), and falls
/// back to GB18030 (covering GBK/GB2312 Chinese Excel CSV exports and legacy text files).
pub fn decode_text_smart(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(s) => s.to_string(),
            Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => {
                String::from_utf8_lossy(&rest[..e.valid_up_to()]).into_owned()
            }
            Err(_) => String::from_utf8_lossy(rest).into_owned(),
        };
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let aligned = &rest[..rest.len() & !1];
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(aligned);
        return cow.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let aligned = &rest[..rest.len() & !1];
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(aligned);
        return cow.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(utf8) => return utf8.to_string(),
        Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => {
            if let Ok(valid_prefix) = std::str::from_utf8(&bytes[..e.valid_up_to()]) {
                return valid_prefix.to_string();
            }
        }
        Err(_) => {}
    }
    let (cow, _, had_errors) = encoding_rs::GB18030.decode(bytes);
    if !had_errors {
        cow.into_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

// ── Security Helpers: Anti-Zip-Bomb & Path Sanitization ──────────────────────

pub fn sanitize_archive_entry_path(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." || s.contains('\0') {
            return None;
        }
        parts.push(s);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// Verifies BOTH declared ZIP headers AND actual decompressed byte totals across every
/// entry using `Read::take()` so forged Central Directory sizes or prepended garbage bytes
/// before EOCD-discoverable ZIPs cannot bypass bomb limits.
fn verify_zip_inflated_budget(bytes: &[u8]) -> Result<(), FilePreviewDecodeError> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;
    if archive.len() > 20_000 {
        return Err(FilePreviewDecodeError::BombLimitExceeded);
    }
    let mut total_declared: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|_| FilePreviewDecodeError::Malformed)?;
        if entry.encrypted() {
            return Err(FilePreviewDecodeError::Encrypted);
        }
        total_declared = total_declared.saturating_add(entry.size());
        if total_declared > MAX_INFLATED_BYTES as u64 {
            return Err(FilePreviewDecodeError::BombLimitExceeded);
        }
    }

    let mut total_actual: u64 = 0;
    let mut scratch = [0u8; 8192];
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| match e {
            zip::result::ZipError::UnsupportedArchive(_) => FilePreviewDecodeError::Encrypted,
            _ => FilePreviewDecodeError::Malformed,
        })?;
        if entry.encrypted() {
            return Err(FilePreviewDecodeError::Encrypted);
        }
        if entry.is_dir() {
            continue;
        }
        let remaining = (MAX_INFLATED_BYTES as u64).saturating_sub(total_actual);
        let mut limited = entry.take(remaining.saturating_add(1));
        loop {
            let n = limited
                .read(&mut scratch)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if n == 0 {
                break;
            }
            total_actual = total_actual.saturating_add(n as u64);
            if total_actual > MAX_INFLATED_BYTES as u64 {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
        }
    }
    Ok(())
}

fn downsample_rgba_if_needed(w: u32, h: u32, rgba: Vec<u8>, max_dim: u32) -> (u32, u32, Vec<u8>) {
    if w == 0 || h == 0 || (w <= max_dim && h <= max_dim) {
        return (w, h, rgba);
    }
    let scale = max_dim as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).clamp(1, max_dim);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, max_dim);
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    for ny in 0..nh {
        let sy = ((ny as u64 * h as u64) / nh as u64).min((h - 1) as u64) as usize;
        for nx in 0..nw {
            let sx = ((nx as u64 * w as u64) / nw as u64).min((w - 1) as u64) as usize;
            let src_off = (sy * w as usize + sx) * 4;
            let dst_off = (ny as usize * nw as usize + nx as usize) * 4;
            if src_off + 4 <= rgba.len() && dst_off + 4 <= out.len() {
                out[dst_off..dst_off + 4].copy_from_slice(&rgba[src_off..src_off + 4]);
            }
        }
    }
    (nw, nh, out)
}

fn decode_embedded_doc_image_bounded(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    media_path: &str,
    cache: &mut HashMap<String, Option<RenderedPageBitmap>>,
    remaining_rgba_bytes: &mut usize,
) -> Option<RenderedPageBitmap> {
    if let Some(cached) = cache.get(media_path) {
        return cached.clone();
    }
    let decoded = (|| {
        let img_bytes = read_zip_entry_bounded(archive, media_path, 2 * 1024 * 1024).ok()?;
        let (w, h, rgba) = crate::media::decode_avatar_rgba(&img_bytes)?;
        let (dw, dh, drgba) = downsample_rgba_if_needed(w, h, rgba, MAX_EMBEDDED_IMAGE_DIM);
        if drgba.len() > *remaining_rgba_bytes {
            return None;
        }
        *remaining_rgba_bytes = remaining_rgba_bytes.saturating_sub(drgba.len());
        Some(RenderedPageBitmap {
            width: dw,
            height: dh,
            rgba: Arc::new(drgba),
        })
    })();
    cache.insert(media_path.to_string(), decoded.clone());
    decoded
}

fn read_zip_entry_bounded(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    path: &str,
    limit: usize,
) -> Result<Vec<u8>, FilePreviewDecodeError> {
    let entry = archive.by_name(path).map_err(|e| match e {
        zip::result::ZipError::UnsupportedArchive(_) => FilePreviewDecodeError::Encrypted,
        _ => FilePreviewDecodeError::Malformed,
    })?;
    if entry.encrypted() {
        return Err(FilePreviewDecodeError::Encrypted);
    }
    if entry.size() > limit as u64 {
        return Err(FilePreviewDecodeError::BombLimitExceeded);
    }
    let mut buf = Vec::with_capacity((entry.size() as usize).min(limit).min(64 * 1024));
    let mut limited = entry.take((limit as u64).saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .map_err(|_| FilePreviewDecodeError::Malformed)?;
    if buf.len() > limit {
        return Err(FilePreviewDecodeError::BombLimitExceeded);
    }
    Ok(buf)
}

fn parse_xml_safe(xml_bytes: &[u8]) -> Result<roxmltree::Document<'_>, FilePreviewDecodeError> {
    let xml = std::str::from_utf8(xml_bytes).map_err(|_| FilePreviewDecodeError::Malformed)?;
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 250_000,
            ..Default::default()
        },
    )
    .map_err(|_| FilePreviewDecodeError::Malformed)
}

// ── 1. Spreadsheets (.xlsx / .xlsm / .xls / .xlsb / .ods / .csv / .tsv / .jsonl) ─

fn parse_spreadsheet_binary(bytes: Vec<u8>) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    // 1. OLE2 legacy `.xls`: detect encrypted files and open with strict `XlsOptions::max_cells`
    // so sparse `.xls` coordinates cannot trigger a dense 100M-cell OOM.
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        if bytes.windows(16).any(|w| w == b"E\0n\0c\0r\0y\0p\0t\0e") {
            return Err(FilePreviewDecodeError::Encrypted);
        }
        let max_cells = (MAX_SHEET_ROWS + 1).saturating_mul(MAX_SHEET_COLS);
        let mut opts = XlsOptions::default();
        opts.max_cells = max_cells;
        let mut xls = Xls::new_with_options(Cursor::new(bytes), opts).map_err(|e| match e {
            calamine::XlsError::CellLimitExceeded { .. } => {
                FilePreviewDecodeError::BombLimitExceeded
            }
            calamine::XlsError::Password => FilePreviewDecodeError::Encrypted,
            _ => FilePreviewDecodeError::Malformed,
        })?;
        let sheet_names = xls.sheet_names();
        if sheet_names.is_empty() {
            return Err(FilePreviewDecodeError::Malformed);
        }
        let mut sheets = Vec::new();
        let mut any_truncated = sheet_names.len() > MAX_SHEETS;
        for sheet_name in sheet_names.into_iter().take(MAX_SHEETS) {
            let Ok(range) = xls.worksheet_range(&sheet_name) else {
                continue;
            };
            let (raw_rows, raw_cols) = range.get_size();
            if raw_rows == 0 || raw_cols == 0 {
                sheets.push(empty_spreadsheet_sheet(sheet_name));
                continue;
            }
            let capped_rows = raw_rows.min(MAX_SHEET_ROWS + 1);
            let capped_cols = raw_cols.min(MAX_SHEET_COLS);
            let sheet_truncated = raw_rows > MAX_SHEET_ROWS + 1 || raw_cols > MAX_SHEET_COLS;
            if sheet_truncated {
                any_truncated = true;
            }
            let mut grid: Vec<Vec<String>> = Vec::with_capacity(capped_rows.min(256));
            for row in range.rows().take(capped_rows) {
                let cells: Vec<String> = row
                    .iter()
                    .take(capped_cols)
                    .map(format_calamine_cell)
                    .collect();
                grid.push(cells);
            }
            let leading_empty = trim_empty_grid_edges(&mut grid);
            sheets.push(build_sheet_from_grid(
                sheet_name,
                grid,
                sheet_truncated,
                leading_empty,
            ));
        }
        if sheets.is_empty() {
            return Err(FilePreviewDecodeError::Malformed);
        }
        return Ok(ParsedFilePreview::Spreadsheet(ParsedSpreadsheet {
            sheets,
            raw_source: None,
            format_badge: "XLS",
            truncated: any_truncated,
        }));
    }

    // 2. ZIP-based spreadsheets (.xlsx / .xlsm / .xlsb / .ods): stream-verify real inflated size.
    verify_zip_inflated_budget(&bytes)?;

    // Handle `.ods` directly via bounded XML parsing to avoid calamine's dense MAX_CELLS allocation.
    if is_ods_zip(&bytes) {
        return parse_ods_spreadsheet_bounded(&bytes);
    }

    // 3. Stream `.xlsx` / `.xlsm` / `.xlsb` sparsely via `worksheet_cells_reader()` so a 2 KB
    // file with cells at `A1` and `CV1000000` uses <1 KB RAM instead of a 6.4 GB dense range.
    // Explicitly open ONLY `Xlsx` or `Xlsb` (never `open_workbook_auto_from_rs`, which can
    // fall back to `calamine::Ods` with a dense 100M-cell allocator).
    let mut sheets = Vec::new();
    let mut any_truncated;
    let format_badge: &'static str;

    if let Ok(mut wb) = open_workbook_from_rs::<Xlsx<_>, _>(Cursor::new(bytes.as_slice())) {
        format_badge = "XLSX";
        let sheet_names = wb.sheet_names();
        if sheet_names.is_empty() {
            return Err(FilePreviewDecodeError::Malformed);
        }
        any_truncated = sheet_names.len() > MAX_SHEETS;
        for sheet_name in sheet_names.into_iter().take(MAX_SHEETS) {
            let Ok(mut reader) = wb.worksheet_cells_reader(&sheet_name) else {
                continue;
            };
            let (mut grid, sheet_truncated) = collect_sparse_cells(|| {
                reader
                    .next_cell()
                    .ok()
                    .flatten()
                    .map(|c| (c.get_position(), format_calamine_dataref(c.get_value())))
            });
            if sheet_truncated {
                any_truncated = true;
            }
            if grid.is_empty() {
                sheets.push(empty_spreadsheet_sheet(sheet_name));
            } else {
                let leading_empty = trim_empty_grid_edges(&mut grid);
                sheets.push(build_sheet_from_grid(
                    sheet_name,
                    grid,
                    sheet_truncated,
                    leading_empty,
                ));
            }
        }
    } else if let Ok(mut wb) = open_workbook_from_rs::<Xlsb<_>, _>(Cursor::new(bytes.as_slice())) {
        format_badge = "XLSB";
        let sheet_names = wb.sheet_names();
        if sheet_names.is_empty() {
            return Err(FilePreviewDecodeError::Malformed);
        }
        any_truncated = sheet_names.len() > MAX_SHEETS;
        for sheet_name in sheet_names.into_iter().take(MAX_SHEETS) {
            let Ok(mut reader) = wb.worksheet_cells_reader(&sheet_name) else {
                continue;
            };
            let (mut grid, sheet_truncated) = collect_sparse_cells(|| {
                reader
                    .next_cell()
                    .ok()
                    .flatten()
                    .map(|c| (c.get_position(), format_calamine_dataref(c.get_value())))
            });
            if sheet_truncated {
                any_truncated = true;
            }
            if grid.is_empty() {
                sheets.push(empty_spreadsheet_sheet(sheet_name));
            } else {
                let leading_empty = trim_empty_grid_edges(&mut grid);
                sheets.push(build_sheet_from_grid(
                    sheet_name,
                    grid,
                    sheet_truncated,
                    leading_empty,
                ));
            }
        }
    } else {
        return Err(FilePreviewDecodeError::Malformed);
    }

    if sheets.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }

    Ok(ParsedFilePreview::Spreadsheet(ParsedSpreadsheet {
        sheets,
        raw_source: None,
        format_badge,
        truncated: any_truncated,
    }))
}

fn empty_spreadsheet_sheet(name: String) -> SpreadsheetSheet {
    SpreadsheetSheet {
        name,
        title_banner: None,
        first_data_row_num: 2,
        headers: Vec::new(),
        rows: Vec::new(),
        numeric_cols: Vec::new(),
        truncated: false,
    }
}

/// Collects cells from a streaming sparse cell reader while strictly discarding any cell
/// outside `[0..=MAX_SHEET_ROWS] x [0..MAX_SHEET_COLS]` so huge sparse coordinates never OOM.
fn collect_sparse_cells(
    mut next: impl FnMut() -> Option<((u32, u32), String)>,
) -> (Vec<Vec<String>>, bool) {
    let row_cap = MAX_SHEET_ROWS + 1;
    let col_cap = MAX_SHEET_COLS;
    let mut sparse_rows: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    let mut min_row = usize::MAX;
    let mut max_row = 0usize;
    let mut max_col = 0usize;
    let mut truncated = false;
    let mut scanned = 0usize;

    while let Some(((r_u32, c_u32), text)) = next() {
        scanned += 1;
        if scanned > MAX_SHEET_SCANNED_CELLS {
            truncated = true;
            break;
        }
        if text.is_empty() {
            continue;
        }
        let r = r_u32 as usize;
        let c = c_u32 as usize;
        if r >= row_cap || c >= col_cap {
            truncated = true;
            continue;
        }
        min_row = min_row.min(r);
        max_row = max_row.max(r);
        max_col = max_col.max(c);
        sparse_rows.entry(r).or_default().push((c, text));
    }

    if sparse_rows.is_empty() {
        return (Vec::new(), truncated);
    }

    let width = (max_col + 1).min(col_cap);
    let total_rows = (max_row + 1).min(row_cap);
    let mut grid = Vec::with_capacity(total_rows.min(256));
    for r in 0..total_rows {
        let mut row_cells = vec![String::new(); width];
        if let Some(entries) = sparse_rows.remove(&r) {
            for (c, val) in entries {
                if c < width {
                    row_cells[c] = val;
                }
            }
        }
        grid.push(row_cells);
    }
    (grid, truncated)
}

fn is_ods_zip(bytes: &[u8]) -> bool {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return false;
    };
    if let Ok(entry) = archive.by_name("mimetype") {
        let mut head = Vec::with_capacity(128);
        let _ = entry.take(512).read_to_end(&mut head);
        if let Ok(s) = std::str::from_utf8(&head)
            && s.trim().contains("opendocument.spreadsheet")
        {
            return true;
        }
    }
    archive.by_name("content.xml").is_ok() && archive.by_name("xl/workbook.xml").is_err()
}

fn parse_ods_spreadsheet_bounded(
    bytes: &[u8],
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;
    let xml_bytes = read_zip_entry_bounded(&mut archive, "content.xml", 12 * 1024 * 1024)?;
    let doc = parse_xml_safe(&xml_bytes)?;

    let mut sheets = Vec::new();
    let mut any_truncated = false;
    let tables: Vec<_> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "table")
        .collect();
    if tables.len() > MAX_SHEETS {
        any_truncated = true;
    }

    for (idx, tbl) in tables.into_iter().take(MAX_SHEETS).enumerate() {
        let sheet_name = tbl
            .attributes()
            .find(|a| a.name() == "name")
            .map(|a| a.value().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Sheet{}", idx + 1));

        let mut grid: Vec<Vec<String>> = Vec::new();
        let mut sheet_truncated = false;

        for row_node in tbl
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "table-row")
        {
            if grid.len() >= MAX_SHEET_ROWS + 1 {
                sheet_truncated = true;
                break;
            }
            let row_repeat = row_node
                .attributes()
                .find(|a| a.name() == "number-rows-repeated")
                .and_then(|a| a.value().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);

            let mut row_cells: Vec<String> = Vec::new();
            for cell_node in row_node.children().filter(|n| {
                n.is_element() && matches!(n.tag_name().name(), "table-cell" | "covered-table-cell")
            }) {
                if row_cells.len() >= MAX_SHEET_COLS {
                    sheet_truncated = true;
                    break;
                }
                let col_repeat = cell_node
                    .attributes()
                    .find(|a| a.name() == "number-columns-repeated")
                    .and_then(|a| a.value().parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);

                let mut text_parts = Vec::new();
                for p in cell_node
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "p")
                {
                    let mut line = String::new();
                    for d in p.descendants() {
                        if d.is_text()
                            && let Some(t) = d.text()
                        {
                            line.push_str(t);
                        }
                    }
                    text_parts.push(line);
                }
                let val = text_parts.join("\n").trim_end().to_string();
                if val.is_empty() && col_repeat > MAX_SHEET_COLS {
                    // Trailing repeated empty cells in ODS are standard padding; stop this row.
                    break;
                }
                let max_add = MAX_SHEET_COLS.saturating_sub(row_cells.len());
                if col_repeat > max_add {
                    sheet_truncated = true;
                }
                for _ in 0..col_repeat.min(max_add) {
                    row_cells.push(val.clone());
                }
            }

            let row_is_empty = row_cells.iter().all(|c| c.is_empty());
            if row_is_empty && row_repeat > MAX_SHEET_ROWS {
                break;
            }
            let max_rows_add = (MAX_SHEET_ROWS + 1).saturating_sub(grid.len());
            if row_repeat > max_rows_add {
                sheet_truncated = true;
            }
            let copies = if row_is_empty {
                row_repeat.min(max_rows_add).min(64)
            } else {
                row_repeat.min(max_rows_add)
            };
            for _ in 0..copies {
                grid.push(row_cells.clone());
            }
        }

        if sheet_truncated {
            any_truncated = true;
        }
        if grid.is_empty() {
            sheets.push(empty_spreadsheet_sheet(sheet_name));
        } else {
            let leading_empty = trim_empty_grid_edges(&mut grid);
            sheets.push(build_sheet_from_grid(
                sheet_name,
                grid,
                sheet_truncated,
                leading_empty,
            ));
        }
    }

    if sheets.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }
    Ok(ParsedFilePreview::Spreadsheet(ParsedSpreadsheet {
        sheets,
        raw_source: None,
        format_badge: "ODS",
        truncated: any_truncated,
    }))
}

fn format_calamine_dataref(cell: &DataRef<'_>) -> String {
    match cell {
        DataRef::Empty => String::new(),
        DataRef::String(s) => s.trim_end().to_string(),
        DataRef::SharedString(s) => s.trim_end().to_string(),
        DataRef::Int(i) => i.to_string(),
        DataRef::Float(f) => format_clean_number(*f),
        DataRef::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        DataRef::DateTime(dt) => {
            if let Some(ndt) = dt.as_datetime() {
                if ndt.format("%H:%M:%S").to_string() == "00:00:00" {
                    ndt.format("%Y-%m-%d").to_string()
                } else {
                    ndt.format("%Y-%m-%d %H:%M").to_string()
                }
            } else {
                format_clean_number(dt.as_f64())
            }
        }
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.clone(),
        DataRef::Error(e) => format!("#{e:?}"),
    }
}

fn format_calamine_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.trim_end().to_string(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => format_clean_number(*f),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(dt) => {
            if let Some(ndt) = dt.as_datetime() {
                if ndt.format("%H:%M:%S").to_string() == "00:00:00" {
                    ndt.format("%Y-%m-%d").to_string()
                } else {
                    ndt.format("%Y-%m-%d %H:%M").to_string()
                }
            } else {
                format_clean_number(dt.as_f64())
            }
        }
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}

fn format_clean_number(f: f64) -> String {
    if !f.is_finite() {
        return String::new();
    }
    if (f - f.round()).abs() < 1e-9 && f.abs() < 1e15 {
        return format!("{}", f.round() as i64);
    }
    let rounded = (f * 1_000_000.0).round() / 1_000_000.0;
    let s = format!("{rounded}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

fn parse_delimited_text(
    name: &str,
    text: &str,
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let ext = att::file_extension_lower(name);
    if matches!(ext.as_str(), "jsonl" | "ndjson") {
        return parse_jsonl_table(text);
    }

    let delimiter = if ext == "tsv" {
        b'\t'
    } else {
        detect_csv_delimiter(text)
    };
    let (mut grid, truncated) = parse_rfc4180(text, delimiter);
    let leading_empty = trim_empty_grid_edges(&mut grid);
    let sheet_name = att::split_filename_and_extension(name).0;
    let sheet = build_sheet_from_grid(
        if sheet_name.is_empty() {
            "Sheet1".to_string()
        } else {
            sheet_name.to_string()
        },
        grid,
        truncated,
        leading_empty,
    );
    Ok(ParsedFilePreview::Spreadsheet(ParsedSpreadsheet {
        sheets: vec![sheet],
        raw_source: Some(text.to_string()),
        format_badge: if ext == "tsv" { "TSV" } else { "CSV" },
        truncated,
    }))
}

fn detect_csv_delimiter(text: &str) -> u8 {
    let sample: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
    let commas = sample.matches(',').count();
    let tabs = sample.matches('\t').count();
    let semis = sample.matches(';').count();
    if tabs > commas && tabs >= semis && tabs > 0 {
        b'\t'
    } else if semis > commas && semis > 0 && commas == 0 {
        b';'
    } else {
        b','
    }
}

fn parse_rfc4180(text: &str, delimiter: u8) -> (Vec<Vec<String>>, bool) {
    let bytes = text.as_bytes();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut i = 0usize;
    let mut truncated = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
                i += 1;
                continue;
            }
            let ch = text[i..].chars().next().unwrap_or('\u{FFFD}');
            field.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' && field.is_empty() {
            in_quotes = true;
            i += 1;
            continue;
        }
        if b == delimiter {
            if row.len() < MAX_SHEET_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
                truncated = true;
            }
            i += 1;
            continue;
        }
        if b == b'\r' || b == b'\n' {
            if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
            if row.len() < MAX_SHEET_COLS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
                truncated = true;
            }
            rows.push(std::mem::take(&mut row));
            if rows.len() > MAX_SHEET_ROWS {
                if i < bytes.len() {
                    truncated = true;
                }
                break;
            }
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or('\u{FFFD}');
        field.push(ch);
        i += ch.len_utf8();
    }

    if !field.is_empty() || !row.is_empty() {
        if row.len() < MAX_SHEET_COLS {
            row.push(field);
        }
        if rows.len() < MAX_SHEET_ROWS + 1 {
            rows.push(row);
        } else {
            truncated = true;
        }
    }
    (rows, truncated)
}

fn parse_jsonl_table(text: &str) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let mut keys: Vec<String> = Vec::new();
    let mut key_idx: HashMap<String, usize> = HashMap::new();
    let mut objects: Vec<serde_json::Map<String, serde_json::Value>> = Vec::new();
    let mut truncated = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if objects.len() >= MAX_SHEET_ROWS {
            truncated = true;
            break;
        }
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        else {
            continue;
        };
        for k in map.keys() {
            if !key_idx.contains_key(k) && keys.len() < MAX_SHEET_COLS {
                key_idx.insert(k.clone(), keys.len());
                keys.push(k.clone());
            }
        }
        objects.push(map);
    }

    if keys.is_empty() || objects.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }

    let mut grid = Vec::with_capacity(objects.len() + 1);
    grid.push(keys.clone());
    for obj in objects {
        let mut row = vec![String::new(); keys.len()];
        for (k, v) in obj {
            if let Some(&idx) = key_idx.get(&k) {
                row[idx] = match v {
                    serde_json::Value::Null => String::new(),
                    serde_json::Value::String(s) => s,
                    serde_json::Value::Bool(b) => b.to_string(),
                    serde_json::Value::Number(n) => n.to_string(),
                    other => other.to_string(),
                };
            }
        }
        grid.push(row);
    }
    let sheet = build_sheet_from_grid("JSONL".to_string(), grid, truncated, 0);
    Ok(ParsedFilePreview::Spreadsheet(ParsedSpreadsheet {
        sheets: vec![sheet],
        raw_source: Some(text.to_string()),
        format_badge: "JSONL",
        truncated,
    }))
}

fn trim_empty_grid_edges(grid: &mut Vec<Vec<String>>) -> usize {
    let leading_empty = grid
        .iter()
        .take_while(|r| r.iter().all(|c| c.trim().is_empty()))
        .count();
    if leading_empty > 0 {
        grid.drain(0..leading_empty);
    }
    while grid
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        grid.pop();
    }
    let min_non_empty_col = grid
        .iter()
        .filter_map(|r| r.iter().position(|c| !c.trim().is_empty()))
        .min()
        .unwrap_or(0);
    if min_non_empty_col > 0 {
        for row in grid.iter_mut() {
            if row.len() > min_non_empty_col {
                row.drain(0..min_non_empty_col);
            } else {
                row.clear();
            }
        }
    }
    let max_non_empty_col = grid
        .iter()
        .filter_map(|r| r.iter().rposition(|c| !c.trim().is_empty()).map(|i| i + 1))
        .max()
        .unwrap_or(0);
    for row in grid.iter_mut() {
        row.truncate(max_non_empty_col);
        if row.len() < max_non_empty_col {
            row.resize(max_non_empty_col, String::new());
        }
    }
    leading_empty
}

fn build_sheet_from_grid(
    name: String,
    mut grid: Vec<Vec<String>>,
    truncated: bool,
    leading_empty_rows: usize,
) -> SpreadsheetSheet {
    let base_row_num = 2 + leading_empty_rows;
    if grid.is_empty() {
        return SpreadsheetSheet {
            name,
            title_banner: None,
            first_data_row_num: base_row_num,
            headers: Vec::new(),
            rows: Vec::new(),
            numeric_cols: Vec::new(),
            truncated,
        };
    }
    let col_count = grid.iter().map(Vec::len).max().unwrap_or(0);
    for r in &mut grid {
        if r.len() < col_count {
            r.resize(col_count, String::new());
        }
    }

    // Detect merged-banner Row 1 (e.g. a single title cell across A1:G1 above the real header row)
    let mut title_banner = None;
    let mut first_data_row_num = base_row_num;
    if grid.len() >= 2 && col_count >= 2 {
        let r0_non_empty: Vec<&str> = grid[0]
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let r1_non_empty = grid[1].iter().filter(|s| !s.trim().is_empty()).count();
        if r0_non_empty.len() == 1 && r1_non_empty >= 2 {
            title_banner = Some(r0_non_empty[0].to_string());
            grid.remove(0);
            first_data_row_num = base_row_num + 1;
        }
    }

    let headers = grid.remove(0);
    let mut numeric_cols = vec![false; col_count];
    for (c, is_num) in numeric_cols.iter_mut().enumerate() {
        let mut non_empty = 0usize;
        let mut numeric = 0usize;
        for row in grid.iter().take(200) {
            let v = row[c].trim();
            if v.is_empty() {
                continue;
            }
            non_empty += 1;
            if parse_cell_f64(v).is_some() {
                numeric += 1;
            }
        }
        *is_num = non_empty > 0 && numeric * 10 >= non_empty * 7;
    }
    SpreadsheetSheet {
        name,
        title_banner,
        first_data_row_num,
        headers,
        rows: grid,
        numeric_cols,
        truncated,
    }
}

pub fn parse_cell_f64(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .trim_start_matches(['$', '¥', '€', '£'])
        .trim_end_matches('%')
        .replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let n = cleaned.parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}

// ── 2. Word Documents (.docx / .odt / .rtf) ──────────────────────────────────

fn parse_word_document(
    name: &str,
    bytes: &[u8],
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let ext = att::file_extension_lower(name);
    if ext == "rtf" || bytes.starts_with(b"{\\rtf") {
        return parse_rtf_document(bytes);
    }
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Err(FilePreviewDecodeError::Encrypted);
    }
    verify_zip_inflated_budget(bytes)?;
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;

    if ext == "odt" || archive.by_name("content.xml").is_ok() {
        drop(archive);
        return parse_odt_document(bytes);
    }

    // Parse word/styles.xml for styleId -> heading level mapping
    let mut style_headings: HashMap<String, u8> = HashMap::new();
    if let Ok(styles_xml) = read_zip_entry_bounded(&mut archive, "word/styles.xml", 4 * 1024 * 1024)
        && let Ok(doc) = parse_xml_safe(&styles_xml)
    {
        for node in doc.descendants().filter(|n| n.tag_name().name() == "style") {
            let Some(sid) = node
                .attribute((
                    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                    "styleId",
                ))
                .or_else(|| node.attribute("styleId"))
            else {
                continue;
            };
            let name_val = node
                .children()
                .find(|c| c.tag_name().name() == "name")
                .and_then(|c| {
                    c.attribute((
                        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                        "val",
                    ))
                    .or_else(|| c.attribute("val"))
                })
                .unwrap_or("");
            let outline_lvl = node
                .descendants()
                .find(|c| c.tag_name().name() == "outlineLvl")
                .and_then(|c| {
                    c.attribute((
                        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                        "val",
                    ))
                    .or_else(|| c.attribute("val"))
                })
                .and_then(|v| v.parse::<u8>().ok())
                .map(|v| (v + 1).min(4));
            if let Some(lvl) = outline_lvl
                .or_else(|| infer_heading_level(sid))
                .or_else(|| infer_heading_level(name_val))
            {
                style_headings.insert(sid.to_string(), lvl);
            }
        }
    }

    // Parse word/_rels/document.xml.rels for embedded image mapping
    let mut rels_media: HashMap<String, String> = HashMap::new();
    if let Ok(rels_xml) = read_zip_entry_bounded(
        &mut archive,
        "word/_rels/document.xml.rels",
        2 * 1024 * 1024,
    ) && let Ok(doc) = parse_xml_safe(&rels_xml)
    {
        for node in doc
            .descendants()
            .filter(|n| n.tag_name().name() == "Relationship")
        {
            if let (Some(id), Some(target)) = (node.attribute("Id"), node.attribute("Target")) {
                let target_clean = target.trim_start_matches('/');
                let full = if target_clean.starts_with("word/") {
                    target_clean.to_string()
                } else {
                    format!("word/{target_clean}")
                };
                if full.starts_with("word/media/") {
                    rels_media.insert(id.to_string(), full);
                }
            }
        }
    }

    let doc_xml = read_zip_entry_bounded(&mut archive, "word/document.xml", 12 * 1024 * 1024)?;
    let doc = parse_xml_safe(&doc_xml)?;
    let Some(body) = doc.descendants().find(|n| n.tag_name().name() == "body") else {
        return Err(FilePreviewDecodeError::Malformed);
    };

    let mut blocks = Vec::new();
    let mut toc = Vec::new();
    let mut plain_parts = Vec::new();
    let mut table_count = 0usize;
    let mut inline_img_count = 0usize;
    let mut list_counter = 0usize;
    let mut truncated = false;
    let mut decoded_media_cache: HashMap<String, Option<RenderedPageBitmap>> = HashMap::new();
    let mut remaining_rgba_bytes: usize = MAX_DOC_TOTAL_RGBA_BYTES;

    for child in body.children().filter(|n| n.is_element()) {
        if blocks.len() >= MAX_DOC_BLOCKS {
            truncated = true;
            break;
        }
        match child.tag_name().name() {
            "p" => {
                // Check embedded drawing / blip image references (deduplicated & RGBA-budgeted)
                if inline_img_count < MAX_DOC_INLINE_IMAGES {
                    for blip in child
                        .descendants()
                        .filter(|n| n.tag_name().name() == "blip")
                    {
                        let embed_id = blip
                            .attributes()
                            .find(|a| a.name() == "embed")
                            .map(|a| a.value());
                        if let Some(rid) = embed_id
                            && let Some(media_path) = rels_media.get(rid)
                            && let Some(bmp) = decode_embedded_doc_image_bounded(
                                &mut archive,
                                media_path,
                                &mut decoded_media_cache,
                                &mut remaining_rgba_bytes,
                            )
                        {
                            let caption =
                                media_path.rsplit('/').next().unwrap_or("image").to_string();
                            blocks.push(DocBlock::Image {
                                width: bmp.width,
                                height: bmp.height,
                                rgba: bmp.rgba,
                                caption,
                            });
                            inline_img_count += 1;
                            break;
                        }
                    }
                }

                let ppr = child.children().find(|n| n.tag_name().name() == "pPr");
                let p_style = ppr
                    .and_then(|pr| pr.children().find(|n| n.tag_name().name() == "pStyle"))
                    .and_then(|st| st.attributes().find(|a| a.name() == "val"))
                    .map(|a| a.value().to_string());
                let p_outline_lvl = ppr
                    .and_then(|pr| pr.children().find(|n| n.tag_name().name() == "outlineLvl"))
                    .and_then(|ol| ol.attributes().find(|a| a.name() == "val"))
                    .and_then(|a| a.value().parse::<u8>().ok())
                    .filter(|&v| v < 9)
                    .map(|v| (v + 1).min(4));
                let is_list = ppr
                    .and_then(|pr| pr.children().find(|n| n.tag_name().name() == "numPr"))
                    .is_some();

                let runs = extract_docx_runs(child);
                let combined: String = runs.iter().map(|r| r.text.as_str()).collect();
                let trimmed = combined.trim();
                if trimmed.is_empty() {
                    continue;
                }
                plain_parts.push(trimmed.to_string());

                let heading_level = p_outline_lvl.or_else(|| {
                    p_style.as_deref().and_then(|sid| {
                        style_headings
                            .get(sid)
                            .copied()
                            .or_else(|| infer_heading_level(sid))
                    })
                });
                let is_quote = p_style
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains("quote"));

                if let Some(level) = heading_level {
                    list_counter = 0;
                    let idx = blocks.len();
                    toc.push(DocTocItem {
                        block_index: idx,
                        level,
                        title: trimmed.to_string(),
                    });
                    blocks.push(DocBlock::Heading {
                        level,
                        text: trimmed.to_string(),
                    });
                } else if is_quote {
                    list_counter = 0;
                    blocks.push(DocBlock::Callout {
                        text: trimmed.to_string(),
                    });
                } else if is_list {
                    list_counter += 1;
                    blocks.push(DocBlock::ListItem {
                        ordered: false,
                        index: list_counter,
                        text: trimmed.to_string(),
                    });
                } else {
                    list_counter = 0;
                    blocks.push(DocBlock::Paragraph { runs });
                }
            }
            "tbl" => {
                list_counter = 0;
                let mut rows: Vec<Vec<String>> = Vec::new();
                for tr in child
                    .children()
                    .filter(|n| n.tag_name().name() == "tr")
                    .take(200)
                {
                    let mut cells = Vec::new();
                    for tc in tr
                        .children()
                        .filter(|n| n.tag_name().name() == "tc")
                        .take(30)
                    {
                        let cell_txt = collect_ooxml_text(tc, "t");
                        cells.push(cell_txt);
                    }
                    if !cells.is_empty() {
                        plain_parts.push(cells.join(" | "));
                        rows.push(cells);
                    }
                }
                if !rows.is_empty() {
                    let headers = rows.remove(0);
                    table_count += 1;
                    blocks.push(DocBlock::Table { headers, rows });
                }
            }
            _ => {}
        }
    }

    let plain_text = plain_parts.join("\n\n");
    let word_count = count_doc_words(&plain_text);
    let est_pages = (word_count / 450).max(1);

    Ok(ParsedFilePreview::WordDoc(ParsedWordDoc {
        blocks,
        toc,
        plain_text,
        word_count,
        est_pages,
        table_count,
        truncated,
    }))
}

fn infer_heading_level(style: &str) -> Option<u8> {
    let low = style.trim().to_ascii_lowercase();
    let zh_heading = "\u{6807}\u{9898}";
    let zh_subtitle = "\u{526F}\u{6807}\u{9898}";
    if low == "title"
        || low == "heading1"
        || low == "heading 1"
        || low == "1"
        || low == zh_heading
        || low == format!("{zh_heading}1")
        || low == format!("{zh_heading} 1")
    {
        Some(1)
    } else if low == "subtitle"
        || low == "heading2"
        || low == "heading 2"
        || low == "2"
        || low == zh_subtitle
        || low == format!("{zh_heading}2")
        || low == format!("{zh_heading} 2")
    {
        Some(2)
    } else if low == "heading3"
        || low == "heading 3"
        || low == "3"
        || low == format!("{zh_heading}3")
        || low == format!("{zh_heading} 3")
    {
        Some(3)
    } else if low.starts_with("heading") || low.starts_with(zh_heading) {
        Some(4)
    } else {
        None
    }
}

fn ooxml_toggle_on(rpr: roxmltree::Node<'_, '_>, tag: &str) -> bool {
    rpr.children()
        .find(|c| c.tag_name().name() == tag)
        .is_some_and(|c| {
            let val = c
                .attributes()
                .find(|a| a.name() == "val")
                .map(|a| a.value().trim().to_ascii_lowercase());
            !matches!(val.as_deref(), Some("0" | "false" | "off"))
        })
}

fn extract_docx_runs(p_node: roxmltree::Node<'_, '_>) -> Vec<DocTextRun> {
    let mut runs = Vec::new();
    for r in p_node.descendants().filter(|n| n.tag_name().name() == "r") {
        let mut bold = false;
        let mut italic = false;
        let mut code = false;
        if let Some(rpr) = r.children().find(|n| n.tag_name().name() == "rPr") {
            bold = ooxml_toggle_on(rpr, "b");
            italic = ooxml_toggle_on(rpr, "i");
            code = rpr
                .children()
                .find(|c| c.tag_name().name() == "rFonts")
                .is_some_and(|f| {
                    f.attributes().any(|a| {
                        let v = a.value().to_ascii_lowercase();
                        v.contains("mono") || v.contains("consolas") || v.contains("courier")
                    })
                });
        }
        let mut txt = String::new();
        for c in r.children() {
            match c.tag_name().name() {
                "t" => {
                    if let Some(s) = c.text() {
                        txt.push_str(s);
                    }
                }
                "tab" => txt.push('\t'),
                "br" => txt.push('\n'),
                _ => {}
            }
        }
        if !txt.is_empty() {
            runs.push(DocTextRun {
                text: txt,
                bold,
                italic,
                code,
            });
        }
    }
    runs
}

fn collect_ooxml_text(node: roxmltree::Node<'_, '_>, text_tag: &str) -> String {
    let mut parts = Vec::new();
    for p in node.descendants().filter(|n| n.tag_name().name() == "p") {
        let mut line = String::new();
        for d in p.descendants() {
            if d.tag_name().name() == text_tag
                && let Some(s) = d.text()
            {
                line.push_str(s);
            } else if d.tag_name().name() == "br" {
                line.push('\n');
            }
        }
        let t = line.trim();
        if !t.is_empty() {
            parts.push(t.to_string());
        }
    }
    parts.join(" ")
}

fn parse_odt_document(bytes: &[u8]) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;
    let xml_bytes = read_zip_entry_bounded(&mut archive, "content.xml", 12 * 1024 * 1024)?;
    let doc = parse_xml_safe(&xml_bytes)?;

    let mut blocks = Vec::new();
    let mut toc = Vec::new();
    let mut plain_parts = Vec::new();
    let mut table_count = 0usize;
    let mut truncated = false;

    let Some(text_root) = doc.descendants().find(|n| n.tag_name().name() == "text") else {
        return Err(FilePreviewDecodeError::Malformed);
    };
    for node in text_root.children().filter(|n| n.is_element()) {
        if blocks.len() >= MAX_DOC_BLOCKS {
            truncated = true;
            break;
        }
        match node.tag_name().name() {
            "h" => {
                let text = collect_all_node_text(node);
                if !text.is_empty() {
                    let level = node
                        .attributes()
                        .find(|a| a.name() == "outline-level")
                        .and_then(|a| a.value().parse::<u8>().ok())
                        .unwrap_or(1)
                        .clamp(1, 4);
                    toc.push(DocTocItem {
                        block_index: blocks.len(),
                        level,
                        title: text.clone(),
                    });
                    plain_parts.push(text.clone());
                    blocks.push(DocBlock::Heading { level, text });
                }
            }
            "p" => {
                let text = collect_all_node_text(node);
                if !text.is_empty() {
                    plain_parts.push(text.clone());
                    blocks.push(DocBlock::Paragraph {
                        runs: vec![DocTextRun {
                            text,
                            bold: false,
                            italic: false,
                            code: false,
                        }],
                    });
                }
            }
            "list" => {
                for (idx, li) in node
                    .descendants()
                    .filter(|n| n.tag_name().name() == "list-item")
                    .enumerate()
                {
                    let text = collect_all_node_text(li);
                    if !text.is_empty() {
                        plain_parts.push(text.clone());
                        blocks.push(DocBlock::ListItem {
                            ordered: false,
                            index: idx + 1,
                            text,
                        });
                    }
                }
            }
            "table" => {
                let mut rows = Vec::new();
                for tr in node
                    .children()
                    .filter(|n| n.tag_name().name() == "table-row")
                    .take(200)
                {
                    let mut cells = Vec::new();
                    for tc in tr
                        .children()
                        .filter(|n| n.tag_name().name() == "table-cell")
                        .take(30)
                    {
                        cells.push(collect_all_node_text(tc));
                    }
                    if !cells.is_empty() {
                        plain_parts.push(cells.join(" | "));
                        rows.push(cells);
                    }
                }
                if !rows.is_empty() {
                    let headers = rows.remove(0);
                    table_count += 1;
                    blocks.push(DocBlock::Table { headers, rows });
                }
            }
            _ => {}
        }
    }

    let plain_text = plain_parts.join("\n\n");
    let word_count = count_doc_words(&plain_text);
    Ok(ParsedFilePreview::WordDoc(ParsedWordDoc {
        blocks,
        toc,
        plain_text,
        word_count,
        est_pages: (word_count / 450).max(1),
        table_count,
        truncated,
    }))
}

fn flush_rtf_hex_bytes(hex_buf: &mut Vec<u8>, out: &mut String) {
    if hex_buf.is_empty() {
        return;
    }
    let (decoded, _, _) = encoding_rs::GB18030.decode(hex_buf);
    out.push_str(&decoded);
    hex_buf.clear();
}

fn parse_rtf_document(bytes: &[u8]) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let raw = decode_text_smart(bytes);
    let mut out = String::new();
    let mut hex_buf: Vec<u8> = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut skip_depth: Option<i32> = None;

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '{' => {
                flush_rtf_hex_bytes(&mut hex_buf, &mut out);
                depth += 1;
                i += 1;
            }
            '}' => {
                flush_rtf_hex_bytes(&mut hex_buf, &mut out);
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                depth = (depth - 1).max(0);
                i += 1;
            }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                let next = chars[i];
                if next == '\'' && i + 2 < chars.len() {
                    let hex: String = chars[i + 1..i + 3].iter().collect();
                    if skip_depth.is_none()
                        && let Ok(b) = u8::from_str_radix(&hex, 16)
                    {
                        hex_buf.push(b);
                    }
                    i += 3;
                } else {
                    flush_rtf_hex_bytes(&mut hex_buf, &mut out);
                    if next == '\\' || next == '{' || next == '}' {
                        if skip_depth.is_none() {
                            out.push(next);
                        }
                        i += 1;
                    } else if next == '*' {
                        if skip_depth.is_none() {
                            skip_depth = Some(depth);
                        }
                        i += 1;
                    } else if next.is_ascii_alphabetic() {
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        let word: String = chars[start..i].iter().collect();
                        let num_start = i;
                        if i < chars.len() && (chars[i] == '-' || chars[i].is_ascii_digit()) {
                            i += 1;
                            while i < chars.len() && chars[i].is_ascii_digit() {
                                i += 1;
                            }
                        }
                        let num_str: String = chars[num_start..i].iter().collect();
                        if i < chars.len() && chars[i] == ' ' {
                            i += 1;
                        }
                        if matches!(
                            word.as_str(),
                            "fonttbl"
                                | "colortbl"
                                | "stylesheet"
                                | "info"
                                | "pict"
                                | "header"
                                | "footer"
                        ) {
                            if skip_depth.is_none() {
                                skip_depth = Some(depth);
                            }
                        } else if skip_depth.is_none() {
                            match word.as_str() {
                                "par" | "line" => out.push('\n'),
                                "tab" => out.push('\t'),
                                "u" => {
                                    if let Ok(code) = num_str.parse::<i32>() {
                                        let u = if code < 0 {
                                            (code + 65536) as u32
                                        } else {
                                            code as u32
                                        };
                                        if let Some(c) = char::from_u32(u) {
                                            out.push(c);
                                        }
                                        if i < chars.len() && chars[i] == '?' {
                                            i += 1;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            '\r' | '\n' => i += 1,
            _ => {
                flush_rtf_hex_bytes(&mut hex_buf, &mut out);
                if skip_depth.is_none() {
                    out.push(ch);
                }
                i += 1;
            }
        }
    }
    flush_rtf_hex_bytes(&mut hex_buf, &mut out);

    let mut blocks = Vec::new();
    let mut plain_parts = Vec::new();
    for line in out.lines().take(MAX_DOC_BLOCKS) {
        let t = line.trim();
        if !t.is_empty() {
            plain_parts.push(t.to_string());
            blocks.push(DocBlock::Paragraph {
                runs: vec![DocTextRun {
                    text: t.to_string(),
                    bold: false,
                    italic: false,
                    code: false,
                }],
            });
        }
    }
    let plain_text = plain_parts.join("\n\n");
    let word_count = count_doc_words(&plain_text);
    Ok(ParsedFilePreview::WordDoc(ParsedWordDoc {
        blocks,
        toc: Vec::new(),
        plain_text,
        word_count,
        est_pages: (word_count / 450).max(1),
        table_count: 0,
        truncated: false,
    }))
}

fn collect_all_node_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut s = String::new();
    for d in node.descendants() {
        if d.is_text()
            && let Some(t) = d.text()
        {
            s.push_str(t);
        }
    }
    s.trim().to_string()
}

fn count_doc_words(text: &str) -> usize {
    let mut count = 0usize;
    let mut in_latin = false;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{AC00}'..='\u{D7AF}').contains(&ch)
        {
            count += 1;
            in_latin = false;
        } else if ch.is_alphanumeric() {
            if !in_latin {
                count += 1;
                in_latin = true;
            }
        } else {
            in_latin = false;
        }
    }
    count
}

// ── 3. PowerPoint / OpenDocument Presentations (.pptx / .odp) ────────────────

fn parse_slide_deck(name: &str, bytes: &[u8]) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Err(FilePreviewDecodeError::Encrypted);
    }
    verify_zip_inflated_budget(bytes)?;
    let ext = att::file_extension_lower(name);
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;

    if ext == "odp" || archive.by_name("content.xml").is_ok() {
        drop(archive);
        return parse_odp_deck(bytes);
    }

    // Determine aspect ratio from ppt/presentation.xml (default 16:9)
    let mut aspect_ratio = 16.0_f32 / 9.0;
    let mut ordered_slide_paths: Vec<String> = Vec::new();
    let mut pres_rels: HashMap<String, String> = HashMap::new();
    if let Ok(rels_xml) = read_zip_entry_bounded(
        &mut archive,
        "ppt/_rels/presentation.xml.rels",
        2 * 1024 * 1024,
    ) && let Ok(doc) = parse_xml_safe(&rels_xml)
    {
        for rel in doc
            .descendants()
            .filter(|n| n.tag_name().name() == "Relationship")
        {
            if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) {
                let clean = target.trim_start_matches('/');
                let full = if clean.starts_with("ppt/") {
                    clean.to_string()
                } else {
                    format!("ppt/{clean}")
                };
                pres_rels.insert(id.to_string(), full);
            }
        }
    }
    if let Ok(pres_xml) =
        read_zip_entry_bounded(&mut archive, "ppt/presentation.xml", 4 * 1024 * 1024)
        && let Ok(doc) = parse_xml_safe(&pres_xml)
    {
        if let Some(sz) = doc.descendants().find(|n| n.tag_name().name() == "sldSz")
            && let (Some(cx), Some(cy)) = (
                sz.attribute("cx").and_then(|v| v.parse::<f32>().ok()),
                sz.attribute("cy").and_then(|v| v.parse::<f32>().ok()),
            )
            && cy > 0.0
        {
            aspect_ratio = (cx / cy).clamp(1.1, 2.2);
        }
        for sld_id in doc.descendants().filter(|n| n.tag_name().name() == "sldId") {
            if let Some(rid) = sld_id
                .attributes()
                .find(|a| a.name() == "id")
                .map(|a| a.value())
                && let Some(path) = pres_rels.get(rid)
            {
                ordered_slide_paths.push(path.clone());
            }
        }
    }

    if ordered_slide_paths.is_empty() {
        let mut fallback_paths: Vec<(usize, String)> = Vec::new();
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index_raw(i)
                && let Ok(name_cow) = entry.name()
            {
                let p = name_cow.into_owned();
                if p.starts_with("ppt/slides/slide") && p.ends_with(".xml") {
                    let num = p
                        .trim_start_matches("ppt/slides/slide")
                        .trim_end_matches(".xml")
                        .parse::<usize>()
                        .unwrap_or(9999);
                    fallback_paths.push((num, p));
                }
            }
        }
        fallback_paths.sort_by_key(|(n, _)| *n);
        ordered_slide_paths = fallback_paths.into_iter().map(|(_, p)| p).collect();
    }

    if ordered_slide_paths.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }

    let truncated = ordered_slide_paths.len() > MAX_SLIDES;
    let mut slides = Vec::new();
    let mut decoded_media_cache: HashMap<String, Option<RenderedPageBitmap>> = HashMap::new();
    let mut remaining_rgba_bytes: usize = MAX_DOC_TOTAL_RGBA_BYTES;

    for (idx, slide_path) in ordered_slide_paths.into_iter().take(MAX_SLIDES).enumerate() {
        let Ok(xml_bytes) = read_zip_entry_bounded(&mut archive, &slide_path, 4 * 1024 * 1024)
        else {
            continue;
        };
        let Ok(doc) = parse_xml_safe(&xml_bytes) else {
            continue;
        };

        let mut title = String::new();
        let mut body_items = Vec::new();
        let mut tables = Vec::new();

        for sp in doc.descendants().filter(|n| n.tag_name().name() == "sp") {
            let is_title = sp
                .descendants()
                .find(|n| n.tag_name().name() == "ph")
                .and_then(|ph| ph.attribute("type"))
                .is_some_and(|t| matches!(t, "title" | "ctrTitle"));

            let mut paras = Vec::new();
            for p in sp.descendants().filter(|n| n.tag_name().name() == "p") {
                let mut line = String::new();
                for t in p.descendants().filter(|n| n.tag_name().name() == "t") {
                    if let Some(s) = t.text() {
                        line.push_str(s);
                    }
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    paras.push(trimmed.to_string());
                }
            }
            if paras.is_empty() {
                continue;
            }
            if is_title && title.is_empty() {
                title = paras.join(" ");
            } else {
                body_items.extend(paras);
            }
        }

        if title.is_empty() && !body_items.is_empty() {
            title = body_items.remove(0);
        }

        for tbl in doc.descendants().filter(|n| n.tag_name().name() == "tbl") {
            let mut rows = Vec::new();
            for tr in tbl
                .children()
                .filter(|n| n.tag_name().name() == "tr")
                .take(40)
            {
                let mut cells = Vec::new();
                for tc in tr
                    .children()
                    .filter(|n| n.tag_name().name() == "tc")
                    .take(12)
                {
                    cells.push(collect_ooxml_text(tc, "t"));
                }
                if !cells.is_empty() {
                    rows.push(cells);
                }
            }
            if !rows.is_empty() {
                let headers = rows.remove(0);
                tables.push((headers, rows));
            }
        }

        // Resolve optional embedded slide image + speaker notes via slide .rels
        let slide_file = slide_path.rsplit('/').next().unwrap_or("");
        let rels_path = format!("ppt/slides/_rels/{slide_file}.rels");
        let mut slide_image = None;
        let mut notes = String::new();
        if let Ok(rels_bytes) = read_zip_entry_bounded(&mut archive, &rels_path, 1024 * 1024)
            && let Ok(rels_doc) = parse_xml_safe(&rels_bytes)
        {
            for rel in rels_doc
                .descendants()
                .filter(|n| n.tag_name().name() == "Relationship")
            {
                let Some(target) = rel.attribute("Target") else {
                    continue;
                };
                let rel_type = rel.attribute("Type").unwrap_or("");
                if slide_image.is_none() && rel_type.contains("/image") {
                    let clean = target.trim_start_matches("../").trim_start_matches('/');
                    let media_path = if clean.starts_with("ppt/") {
                        clean.to_string()
                    } else {
                        format!("ppt/{clean}")
                    };
                    if let Some(bmp) = decode_embedded_doc_image_bounded(
                        &mut archive,
                        &media_path,
                        &mut decoded_media_cache,
                        &mut remaining_rgba_bytes,
                    ) {
                        slide_image = Some(bmp);
                    }
                } else if notes.is_empty() && rel_type.contains("notesSlide") {
                    let clean = target.trim_start_matches("../").trim_start_matches('/');
                    let notes_path = if clean.starts_with("ppt/") {
                        clean.to_string()
                    } else {
                        format!("ppt/{clean}")
                    };
                    if let Ok(n_bytes) =
                        read_zip_entry_bounded(&mut archive, &notes_path, 1024 * 1024)
                        && let Ok(n_doc) = parse_xml_safe(&n_bytes)
                    {
                        let mut note_parts = Vec::new();
                        for sp in n_doc.descendants().filter(|n| n.tag_name().name() == "sp") {
                            let ph_type = sp
                                .descendants()
                                .find(|n| n.tag_name().name() == "ph")
                                .and_then(|ph| ph.attribute("type"));
                            if matches!(ph_type, Some("sldNum" | "hdr" | "ftr" | "dt")) {
                                continue;
                            }
                            let chunk = collect_ooxml_text(sp, "t");
                            if !chunk.is_empty() {
                                note_parts.push(chunk);
                            }
                        }
                        notes = note_parts.join("\n");
                    }
                }
            }
        }

        slides.push(ParsedSlide {
            number: idx + 1,
            title,
            body_items,
            tables,
            image: slide_image,
            notes,
        });
    }

    if slides.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }

    Ok(ParsedFilePreview::SlideDeck(ParsedSlideDeck {
        slides,
        aspect_ratio,
        truncated,
    }))
}

fn parse_odp_deck(bytes: &[u8]) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| FilePreviewDecodeError::Malformed)?;
    let xml_bytes = read_zip_entry_bounded(&mut archive, "content.xml", 12 * 1024 * 1024)?;
    let doc = parse_xml_safe(&xml_bytes)?;

    let mut slides = Vec::new();
    let pages: Vec<_> = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "page")
        .collect();
    let truncated = pages.len() > MAX_SLIDES;

    for (idx, page) in pages.into_iter().take(MAX_SLIDES).enumerate() {
        let mut texts = Vec::new();
        for p in page.descendants().filter(|n| n.tag_name().name() == "p") {
            let t = collect_all_node_text(p);
            if !t.is_empty() {
                texts.push(t);
            }
        }
        let title = if texts.is_empty() {
            String::new()
        } else {
            texts.remove(0)
        };
        slides.push(ParsedSlide {
            number: idx + 1,
            title,
            body_items: texts,
            tables: Vec::new(),
            image: None,
            notes: String::new(),
        });
    }

    if slides.is_empty() {
        return Err(FilePreviewDecodeError::Malformed);
    }

    Ok(ParsedFilePreview::SlideDeck(ParsedSlideDeck {
        slides,
        aspect_ratio: 16.0 / 9.0,
        truncated,
    }))
}

// ── 4. PDF Pure Rust Document Renderer (hayro + System CJK Font Resolver) ────

fn load_system_cjk_font_bytes() -> Option<Arc<Vec<u8>>> {
    static CJK_FONT: OnceLock<Option<Arc<Vec<u8>>>> = OnceLock::new();
    CJK_FONT
        .get_or_init(|| {
            #[cfg(not(target_arch = "wasm32"))]
            {
                const CANDIDATES: &[&str] = &[
                    // macOS
                    "/System/Library/Fonts/PingFang.ttc",
                    "/System/Library/Fonts/STHeiti Medium.ttc",
                    "/System/Library/Fonts/Hiragino Sans GB.ttc",
                    // Windows
                    "C:\\Windows\\Fonts\\msyh.ttc",
                    "C:\\Windows\\Fonts\\simhei.ttf",
                    "C:\\Windows\\Fonts\\simsun.ttc",
                    // Linux
                    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
                    // Android
                    "/system/fonts/NotoSansCJK-Regular.ttc",
                ];
                for path in CANDIDATES {
                    if let Ok(data) = std::fs::read(path)
                        && !data.is_empty()
                    {
                        return Some(Arc::new(data));
                    }
                }
            }
            None
        })
        .clone()
}

fn is_cjk_font_query(q: &hayro::hayro_interpret::font::FallbackFontQuery) -> bool {
    let check = |s: &Option<String>| {
        s.as_deref().is_some_and(|raw| {
            let l = raw.to_ascii_lowercase();
            l.contains("cjk")
                || l.contains("song")
                || l.contains("hei")
                || l.contains("kai")
                || l.contains("fang")
                || l.contains("pingfang")
                || l.contains("yahei")
                || l.contains("msyh")
                || l.contains("simsun")
                || l.contains("simhei")
                || l.contains("ming")
                || l.contains("gothic")
                || l.contains("hiragino")
                || l.contains("sourcehan")
                || l.contains("noto")
                || l.contains("gb1")
                || l.contains("cns1")
                || l.contains("japan")
                || l.contains("korea")
        })
    };
    check(&q.post_script_name) || check(&q.font_name) || check(&q.font_family)
}

fn pdf_interpreter_settings() -> hayro::hayro_interpret::InterpreterSettings {
    use hayro::hayro_interpret::font::{FontData, FontQuery};
    hayro::hayro_interpret::InterpreterSettings {
        font_resolver: Arc::new(|query| match query {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) => {
                if is_cjk_font_query(f)
                    && let Some(cjk) = load_system_cjk_font_bytes()
                {
                    return Some((cjk as FontData, 0));
                }
                Some(f.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}

fn is_pdf_delim_or_ws(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\r'
            | b'\n'
            | b'\x0c'
            | 0
            | b'('
            | b')'
            | b'<'
            | b'>'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'/'
            | b'%'
    )
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strips PDF `%...` comments and unescapes `#XX` hex sequences inside PDF names so
/// obfuscated `/F#6cateDecode` or `/F#6c` filter names are normalized before checking.
fn decode_pdf_dict_for_filter_scan(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len().min(4096));
    let mut i = 0usize;
    let mut in_comment = false;
    while i < raw.len() {
        let b = raw[i];
        if in_comment {
            if b == b'\n' || b == b'\r' {
                in_comment = false;
                out.push(b' ');
            }
            i += 1;
            continue;
        }
        if b == b'%' {
            in_comment = true;
            i += 1;
            continue;
        }
        if b == b'#'
            && i + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

fn count_pdf_flate_filters(decoded_dict: &[u8]) -> usize {
    let mut count = 0usize;
    let mut i = 0usize;
    while i < decoded_dict.len() {
        if decoded_dict[i] == b'/' {
            let rest = &decoded_dict[i + 1..];
            let name_len = rest
                .iter()
                .position(|&b| is_pdf_delim_or_ws(b))
                .unwrap_or(rest.len());
            let name = &rest[..name_len];
            if name == b"FlateDecode" || name == b"Fl" {
                count += 1;
            }
            i += 1 + name_len;
        } else {
            i += 1;
        }
    }
    count
}

fn has_valid_zlib_header(data: &[u8]) -> bool {
    if data.len() < 2 {
        return false;
    }
    let cmf = data[0];
    let flg = data[1];
    (cmf & 0x0f) == 8 && (cmf >> 4) <= 7 && (((cmf as u16) << 8) | (flg as u16)) % 31 == 0
}

fn find_pdf_stream_dict_slice(bytes: &[u8], kw_pos: usize) -> Option<&[u8]> {
    const MAX_PDF_DICT_SCAN_BYTES: usize = 128 * 1024;
    let floor = kw_pos.saturating_sub(MAX_PDF_DICT_SCAN_BYTES);
    let window = &bytes[floor..kw_pos];
    // Find the start of this object's header (after the previous `endobj` / `endstream`),
    // so arbitrarily padded dictionaries (>1024B) are still inspected completely.
    let mut boundary = 0usize;
    for marker in [b"endobj".as_slice(), b"endstream".as_slice()] {
        if let Some(rel) = window.windows(marker.len()).rposition(|w| w == marker) {
            boundary = boundary.max(rel + marker.len());
        }
    }
    let slice = &window[boundary..];
    // If we hit the scan cap without seeing `<<`, treat the dictionary as oversized/unknown.
    if floor > 0 && boundary == 0 && !slice.windows(2).any(|w| w == b"<<") {
        return None;
    }
    Some(slice)
}

/// Pre-flight guard against `/FlateDecode` zlib decompression bombs (including `#XX`-escaped
/// filter names, chained `[/FlateDecode /FlateDecode]` stacks, and >1KB padded dictionaries)
/// before invoking `hayro`.
fn verify_pdf_flate_budget(bytes: &[u8]) -> Result<(), FilePreviewDecodeError> {
    const MAX_PDF_FLATE_LAYERS: usize = 8;
    let mut total_inflated: usize = 0;
    let mut scratch = [0u8; 8192];
    let mut pos = 0usize;
    let stream_kw = b"stream";
    let endstream_kw = b"endstream";

    while pos + stream_kw.len() < bytes.len() {
        let Some(rel) = bytes[pos..]
            .windows(stream_kw.len())
            .position(|w| w == stream_kw)
        else {
            break;
        };
        let kw_pos = pos + rel;
        // Skip `endstream` matches (preceded by `end`).
        if kw_pos >= 3 && &bytes[kw_pos - 3..kw_pos] == b"end" {
            pos = kw_pos + stream_kw.len();
            continue;
        }
        let mut data_start = kw_pos + stream_kw.len();
        if bytes.get(data_start) == Some(&b'\r') && bytes.get(data_start + 1) == Some(&b'\n') {
            data_start += 2;
        } else if bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            pos = data_start;
            continue;
        }
        let Some(end_rel) = bytes[data_start..]
            .windows(endstream_kw.len())
            .position(|w| w == endstream_kw)
        else {
            break;
        };
        let data_end = data_start + end_rel;

        if data_end > data_start {
            let stream_bytes = &bytes[data_start..data_end];
            let (declared_layers, probe_multi) = match find_pdf_stream_dict_slice(bytes, kw_pos) {
                Some(dict_raw) => {
                    let decoded = decode_pdf_dict_for_filter_scan(dict_raw);
                    let cnt = count_pdf_flate_filters(&decoded);
                    if cnt > MAX_PDF_FLATE_LAYERS {
                        return Err(FilePreviewDecodeError::BombLimitExceeded);
                    }
                    let has_indirect_filter = decoded.windows(7).any(|w| w == b"/Filter")
                        && decoded.windows(2).any(|w| w == b" R");
                    (cnt, cnt >= 2 || has_indirect_filter)
                }
                None => (1, true),
            };

            let should_check = declared_layers > 0 || has_valid_zlib_header(stream_bytes);
            if should_check {
                if !probe_multi {
                    let stream_limit = MAX_PDF_SINGLE_STREAM_BYTES
                        .min(MAX_PDF_TOTAL_INFLATED_BYTES.saturating_sub(total_inflated));
                    let mut dec = ZlibDecoder::new(stream_bytes).take((stream_limit as u64) + 1);
                    let mut stream_inflated = 0usize;
                    loop {
                        match dec.read(&mut scratch) {
                            Ok(0) => break,
                            Ok(n) => {
                                stream_inflated = stream_inflated.saturating_add(n);
                                total_inflated = total_inflated.saturating_add(n);
                                if stream_inflated > MAX_PDF_SINGLE_STREAM_BYTES
                                    || total_inflated > MAX_PDF_TOTAL_INFLATED_BYTES
                                {
                                    return Err(FilePreviewDecodeError::BombLimitExceeded);
                                }
                            }
                            Err(_) => break,
                        }
                    }
                } else {
                    // Multi-layer / indirect-filter stream: iteratively inflate up to
                    // `MAX_PDF_FLATE_LAYERS` layers under strict per-stream and total budgets.
                    let max_layers = declared_layers.max(2).min(MAX_PDF_FLATE_LAYERS);
                    let mut cur_buf: Option<Vec<u8>> = None;
                    for layer in 0..max_layers {
                        let input: &[u8] = match cur_buf.as_deref() {
                            Some(b) => b,
                            None => stream_bytes,
                        };
                        if layer > 0 && !has_valid_zlib_header(input) {
                            break;
                        }
                        let stream_limit = MAX_PDF_SINGLE_STREAM_BYTES
                            .min(MAX_PDF_TOTAL_INFLATED_BYTES.saturating_sub(total_inflated));
                        let mut dec = ZlibDecoder::new(input).take((stream_limit as u64) + 1);
                        let mut next_buf = Vec::new();
                        let mut layer_inflated = 0usize;
                        let mut decode_failed = false;
                        loop {
                            match dec.read(&mut scratch) {
                                Ok(0) => break,
                                Ok(n) => {
                                    layer_inflated = layer_inflated.saturating_add(n);
                                    total_inflated = total_inflated.saturating_add(n);
                                    if layer_inflated > MAX_PDF_SINGLE_STREAM_BYTES
                                        || total_inflated > MAX_PDF_TOTAL_INFLATED_BYTES
                                    {
                                        return Err(FilePreviewDecodeError::BombLimitExceeded);
                                    }
                                    if layer + 1 < max_layers {
                                        next_buf.extend_from_slice(&scratch[..n]);
                                    }
                                }
                                Err(_) => {
                                    decode_failed = true;
                                    break;
                                }
                            }
                        }
                        if decode_failed || layer_inflated == 0 {
                            break;
                        }
                        cur_buf = Some(next_buf);
                    }
                }
            }
        }
        pos = data_end + endstream_kw.len();
    }
    Ok(())
}

fn parse_pdf_document(bytes: Vec<u8>) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    verify_pdf_flate_budget(&bytes)?;
    let raw = Arc::new(bytes);
    let pdf = hayro::hayro_syntax::Pdf::new(Arc::clone(&raw)).map_err(|e| match e {
        hayro::hayro_syntax::LoadPdfError::Decryption(_) => FilePreviewDecodeError::Encrypted,
        _ => FilePreviewDecodeError::Malformed,
    })?;

    let pages = pdf.pages();
    let total_pages = pages.len();
    if total_pages == 0 {
        return Err(FilePreviewDecodeError::Malformed);
    }
    let truncated = total_pages > MAX_PDF_PAGES;
    let visible_count = total_pages.min(MAX_PDF_PAGES);
    let page_sizes: Vec<(f32, f32)> = pages
        .iter()
        .take(visible_count)
        .map(|p| p.render_dimensions())
        .collect();

    let first_page = rasterize_pdf_page_from_doc(&pdf, 0, 1.5);

    Ok(ParsedFilePreview::Pdf(ParsedPdfDoc {
        raw_bytes: raw,
        page_count: visible_count,
        page_sizes,
        first_page,
        truncated,
    }))
}

pub fn render_pdf_page_bytes(
    raw_bytes: Arc<Vec<u8>>,
    page_index: usize,
    scale: f32,
) -> Option<RenderedPageBitmap> {
    let pdf = hayro::hayro_syntax::Pdf::new(raw_bytes).ok()?;
    rasterize_pdf_page_from_doc(&pdf, page_index, scale)
}

fn rasterize_pdf_page_from_doc(
    pdf: &hayro::hayro_syntax::Pdf,
    page_index: usize,
    requested_scale: f32,
) -> Option<RenderedPageBitmap> {
    let page = pdf.pages().get(page_index)?;
    let (pw, ph) = page.render_dimensions();
    if pw <= 0.0 || ph <= 0.0 {
        return None;
    }
    let max_side = pw.max(ph);
    let capped_scale = requested_scale
        .clamp(0.5, 2.5)
        .min(MAX_PDF_RASTER_DIM as f32 / max_side);
    let cache = hayro::RenderCache::new();
    let interp = pdf_interpreter_settings();
    let render_settings = hayro::RenderSettings::default();
    let pixmap = hayro::render(
        page,
        &cache,
        &interp,
        &render_settings,
        &hayro::PixmapSettings {
            x_scale: capped_scale,
            y_scale: capped_scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    let w = pixmap.width() as u32;
    let h = pixmap.height() as u32;
    if w == 0 || h == 0 {
        return None;
    }
    Some(RenderedPageBitmap {
        width: w,
        height: h,
        rgba: Arc::new(pixmap.data_as_u8_slice().to_vec()),
    })
}

// ── 5. Archives (.zip / .tar / .tar.gz / .tgz / .gz / .jar / .epub) ──────────

fn parse_archive(name: &str, bytes: Vec<u8>) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let ext = att::file_extension_lower(name);
    let kind = if matches!(ext.as_str(), "tar.gz" | "tgz") {
        ArchiveKind::TarGz
    } else if ext == "tar" {
        ArchiveKind::Tar
    } else if ext == "gz" {
        ArchiveKind::GzipSingle
    } else {
        ArchiveKind::Zip
    };

    let mut entries = Vec::new();
    let mut total_raw: u64 = 0;
    let mut total_comp: u64 = 0;
    let mut truncated = false;

    match kind {
        ArchiveKind::Zip => {
            verify_zip_inflated_budget(&bytes)?;
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if archive.len() > MAX_ARCHIVE_ENTRIES {
                truncated = true;
            }
            for i in 0..archive.len().min(MAX_ARCHIVE_ENTRIES) {
                let Ok(e) = archive.by_index_raw(i) else {
                    continue;
                };
                if e.encrypted() {
                    return Err(FilePreviewDecodeError::Encrypted);
                }
                let is_dir = e.is_dir();
                let decoded_name = decode_text_smart(e.name_raw());
                let Some(path) = sanitize_archive_entry_path(&decoded_name) else {
                    continue;
                };
                if is_dir || path.starts_with("__MACOSX/") {
                    continue;
                }
                let raw_size = e.size();
                let comp_size = e.compressed_size();
                total_raw = total_raw.saturating_add(raw_size);
                total_comp = total_comp.saturating_add(comp_size);
                entries.push(build_archive_entry(path, raw_size, comp_size));
            }
        }
        ArchiveKind::Tar => {
            collect_tar_entries(
                Cursor::new(bytes.as_slice()),
                &mut entries,
                &mut total_raw,
                &mut truncated,
            )?;
            total_comp = bytes.len() as u64;
        }
        ArchiveKind::TarGz => {
            let gz = GzDecoder::new(Cursor::new(bytes.as_slice()));
            let bounded = gz.take((MAX_INFLATED_BYTES as u64).saturating_add(1));
            collect_tar_entries(bounded, &mut entries, &mut total_raw, &mut truncated)?;
            total_comp = bytes.len() as u64;
        }
        ArchiveKind::GzipSingle => {
            let inner_name = name
                .strip_suffix(".gz")
                .or_else(|| name.strip_suffix(".GZ"))
                .unwrap_or("content.txt")
                .to_string();
            let mut gz = GzDecoder::new(Cursor::new(bytes.as_slice()))
                .take((MAX_ARCHIVE_SUBFILE_BYTES as u64).saturating_add(1));
            let mut probe = Vec::new();
            gz.read_to_end(&mut probe)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if probe.len() > MAX_ARCHIVE_SUBFILE_BYTES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
            total_raw = probe.len() as u64;
            total_comp = bytes.len() as u64;
            entries.push(build_archive_entry(inner_name, total_raw, total_comp));
        }
    }

    entries.sort_by(|a, b| a.folder.cmp(&b.folder).then(a.file_name.cmp(&b.file_name)));

    Ok(ParsedFilePreview::Archive(ParsedArchive {
        raw_bytes: Arc::new(bytes),
        kind,
        entries,
        total_raw_bytes: total_raw,
        total_compressed_bytes: total_comp,
        truncated,
    }))
}

fn collect_tar_entries<R: Read>(
    reader: R,
    entries: &mut Vec<ArchiveEntry>,
    total_raw: &mut u64,
    truncated: &mut bool,
) -> Result<(), FilePreviewDecodeError> {
    let mut tar_archive = tar::Archive::new(reader);
    let iter = tar_archive
        .entries()
        .map_err(|_| FilePreviewDecodeError::Malformed)?;
    for entry_res in iter {
        let Ok(entry) = entry_res else {
            break;
        };
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let Ok(path_cow) = entry.path() else {
            continue;
        };
        let Some(path) = sanitize_archive_entry_path(&path_cow.to_string_lossy()) else {
            continue;
        };
        let raw_size = entry.size();
        *total_raw = total_raw.saturating_add(raw_size);
        if *total_raw > MAX_INFLATED_BYTES as u64 {
            return Err(FilePreviewDecodeError::BombLimitExceeded);
        }
        if entries.len() >= MAX_ARCHIVE_ENTRIES {
            *truncated = true;
            break;
        }
        entries.push(build_archive_entry(path, raw_size, raw_size));
    }
    Ok(())
}

fn build_archive_entry(path: String, raw_size: u64, compressed_size: u64) -> ArchiveEntry {
    let (folder, file_name) = match path.rsplit_once('/') {
        Some((dir, fname)) => (format!("{dir}/"), fname.to_string()),
        None => (String::new(), path.clone()),
    };
    let fmt = classify_preview_format(&file_name, "");
    let previewable = raw_size <= MAX_ARCHIVE_SUBFILE_BYTES as u64
        && (fmt.is_supported() && fmt != PreviewFormat::ArchiveTree
            || att::is_raster_image_attachment(&file_name, ""));
    ArchiveEntry {
        path,
        folder,
        file_name,
        raw_size,
        compressed_size,
        is_dir: false,
        previewable,
    }
}

/// Extracts and decodes a single sub-file inside an archive in-memory (no extraction to disk).
pub fn decode_archive_subfile(
    raw_archive: Arc<Vec<u8>>,
    kind: ArchiveKind,
    target_path: &str,
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    let Some(clean_target) = sanitize_archive_entry_path(target_path) else {
        return Err(FilePreviewDecodeError::Malformed);
    };
    let sub_bytes: Vec<u8> = match kind {
        ArchiveKind::Zip => {
            let mut archive = zip::ZipArchive::new(Cursor::new(raw_archive.as_slice()))
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            let mut found_idx = None;
            for i in 0..archive.len().min(MAX_ARCHIVE_ENTRIES) {
                if let Ok(e) = archive.by_index_raw(i) {
                    let decoded_name = decode_text_smart(e.name_raw());
                    if sanitize_archive_entry_path(&decoded_name).as_deref()
                        == Some(clean_target.as_str())
                    {
                        found_idx = Some(i);
                        break;
                    }
                }
            }
            let idx = found_idx.ok_or(FilePreviewDecodeError::Malformed)?;
            let entry = archive
                .by_index(idx)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if entry.encrypted() {
                return Err(FilePreviewDecodeError::Encrypted);
            }
            if entry.size() > MAX_ARCHIVE_SUBFILE_BYTES as u64 {
                return Err(FilePreviewDecodeError::TooLarge {
                    max_bytes: MAX_ARCHIVE_SUBFILE_BYTES as u64,
                });
            }
            let mut buf = Vec::new();
            entry
                .take((MAX_ARCHIVE_SUBFILE_BYTES as u64).saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if buf.len() > MAX_ARCHIVE_SUBFILE_BYTES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
            buf
        }
        ArchiveKind::Tar => extract_tar_entry(Cursor::new(raw_archive.as_slice()), &clean_target)?,
        ArchiveKind::TarGz => {
            let gz = GzDecoder::new(Cursor::new(raw_archive.as_slice()));
            extract_tar_entry(
                gz.take((MAX_INFLATED_BYTES as u64).saturating_add(1)),
                &clean_target,
            )?
        }
        ArchiveKind::GzipSingle => {
            let mut gz = GzDecoder::new(Cursor::new(raw_archive.as_slice()))
                .take((MAX_ARCHIVE_SUBFILE_BYTES as u64).saturating_add(1));
            let mut buf = Vec::new();
            gz.read_to_end(&mut buf)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if buf.len() > MAX_ARCHIVE_SUBFILE_BYTES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
            buf
        }
    };

    let file_name = clean_target.rsplit('/').next().unwrap_or(&clean_target);
    decode_file_preview_inner(file_name, "", sub_bytes, 1)
}

fn extract_tar_entry<R: Read>(
    reader: R,
    clean_target: &str,
) -> Result<Vec<u8>, FilePreviewDecodeError> {
    let mut tar_archive = tar::Archive::new(reader);
    let iter = tar_archive
        .entries()
        .map_err(|_| FilePreviewDecodeError::Malformed)?;
    for entry_res in iter {
        let Ok(entry) = entry_res else {
            break;
        };
        let Ok(p) = entry.path() else {
            continue;
        };
        if sanitize_archive_entry_path(&p.to_string_lossy()).as_deref() == Some(clean_target) {
            if entry.size() > MAX_ARCHIVE_SUBFILE_BYTES as u64 {
                return Err(FilePreviewDecodeError::TooLarge {
                    max_bytes: MAX_ARCHIVE_SUBFILE_BYTES as u64,
                });
            }
            let mut buf = Vec::new();
            entry
                .take((MAX_ARCHIVE_SUBFILE_BYTES as u64).saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|_| FilePreviewDecodeError::Malformed)?;
            if buf.len() > MAX_ARCHIVE_SUBFILE_BYTES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
            return Ok(buf);
        }
    }
    Err(FilePreviewDecodeError::Malformed)
}

// ── 6. Vector SVG Safe Rasterizer (resvg + tiny-skia, zero script / zero SSRF) ─

fn verify_svg_use_dag_and_limits(raw_svg: &str) -> Result<(), FilePreviewDecodeError> {
    let doc = roxmltree::Document::parse_with_options(
        raw_svg,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 50_000,
            ..Default::default()
        },
    )
    .map_err(|_| FilePreviewDecodeError::Malformed)?;

    let mut by_id: HashMap<&str, roxmltree::Node<'_, '_>> = HashMap::new();
    let mut use_nodes = Vec::new();
    for node in doc.descendants().filter(|n| n.is_element()) {
        if let Some(id) = node.attribute("id")
            && !id.is_empty()
        {
            by_id.insert(id, node);
        }
        if node.tag_name().name() == "use" {
            use_nodes.push(node);
            if use_nodes.len() > MAX_SVG_USE_ELEMENTS {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
        }
    }

    if use_nodes.is_empty() {
        return Ok(());
    }

    fn resolve_use_href<'a>(node: roxmltree::Node<'a, 'a>) -> Option<&'a str> {
        let raw = node
            .attribute("href")
            .or_else(|| node.attribute(("http://www.w3.org/1999/xlink", "href")))?;
        raw.trim().strip_prefix('#').filter(|s| !s.is_empty())
    }

    fn expanded_cost<'a>(
        node: roxmltree::Node<'a, 'a>,
        by_id: &HashMap<&'a str, roxmltree::Node<'a, 'a>>,
        memo: &mut HashMap<roxmltree::NodeId, usize>,
        visiting: &mut HashSet<roxmltree::NodeId>,
    ) -> Result<usize, FilePreviewDecodeError> {
        if let Some(&cached) = memo.get(&node.id()) {
            return Ok(cached);
        }
        if !visiting.insert(node.id()) {
            return Err(FilePreviewDecodeError::BombLimitExceeded);
        }
        let mut total = 1usize;
        if node.tag_name().name() == "use"
            && let Some(target_id) = resolve_use_href(node)
            && let Some(&target) = by_id.get(target_id)
        {
            let sub = expanded_cost(target, by_id, memo, visiting)?;
            total = total.saturating_add(sub);
            if total > MAX_SVG_EXPANDED_USE_NODES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
        }
        for child in node.children().filter(|c| c.is_element()) {
            let sub = expanded_cost(child, by_id, memo, visiting)?;
            total = total.saturating_add(sub);
            if total > MAX_SVG_EXPANDED_USE_NODES {
                return Err(FilePreviewDecodeError::BombLimitExceeded);
            }
        }
        visiting.remove(&node.id());
        memo.insert(node.id(), total);
        Ok(total)
    }

    let mut memo = HashMap::new();
    let mut visiting = HashSet::new();
    let mut root_total = 0usize;
    for u in use_nodes {
        let cost = expanded_cost(u, &by_id, &mut memo, &mut visiting)?;
        root_total = root_total.saturating_add(cost);
        if root_total > MAX_SVG_EXPANDED_USE_NODES {
            return Err(FilePreviewDecodeError::BombLimitExceeded);
        }
    }
    Ok(())
}

fn embedded_raster_dims_safe(mime: &str, data: &[u8]) -> bool {
    if data.len() > MAX_SVG_EMBEDDED_RASTER_BYTES {
        return false;
    }
    let dims = if mime == "image/png"
        || data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
    {
        if data.len() < 24 {
            return false;
        }
        let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        Some((w, h))
    } else if mime == "image/gif" || data.starts_with(b"GIF8") {
        if data.len() < 10 {
            return false;
        }
        let w = u16::from_le_bytes([data[6], data[7]]) as u32;
        let h = u16::from_le_bytes([data[8], data[9]]) as u32;
        Some((w, h))
    } else if matches!(mime, "image/jpeg" | "image/jpg") || data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let mut i = 2usize;
        let mut found = None;
        while i + 8 < data.len() {
            if data[i] != 0xFF {
                break;
            }
            while i < data.len() && data[i] == 0xFF {
                i += 1;
            }
            if i >= data.len() {
                break;
            }
            let marker = data[i];
            i += 1;
            if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
                continue;
            }
            if i + 2 > data.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
            if seg_len < 2 || i + seg_len > data.len() {
                break;
            }
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
                && seg_len >= 7
            {
                let h = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
                let w = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
                found = Some((w, h));
                break;
            }
            i += seg_len;
        }
        found
    } else if mime == "image/webp"
        || (data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP")
    {
        imagesize::blob_size(data).ok().and_then(|sz| {
            Some((
                u32::try_from(sz.width).ok()?,
                u32::try_from(sz.height).ok()?,
            ))
        })
    } else {
        None
    };

    let Some((w, h)) = dims else {
        return false;
    };
    w > 0
        && h > 0
        && w <= MAX_SVG_EMBEDDED_RASTER_DIM
        && h <= MAX_SVG_EMBEDDED_RASTER_DIM
        && (w as usize)
            .checked_mul(h as usize)
            .is_some_and(|px| px <= MAX_SVG_EMBEDDED_RASTER_PIXELS)
}

fn parse_svg_document(raw_svg: &str) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    verify_svg_use_dag_and_limits(raw_svg)?;

    let opts = resvg::usvg::Options {
        resources_dir: None,
        ..Default::default()
    };
    let mut resolvers = resvg::usvg::Resolvers::default();
    // Forbid arbitrary file/URL `<image xlink:href="...">` loads for untrusted SVG attachments.
    resolvers.image_href.resolve_string = Box::new(|_, _, _| None);
    // Bound inline `data:image/*` rasters and disallow nested SVG-in-SVG expansion.
    resolvers.image_href.resolve_data = Box::new(|mime, data, _, _| {
        let lower = mime.trim().to_ascii_lowercase();
        if !embedded_raster_dims_safe(&lower, &data) {
            return None;
        }
        match lower.as_str() {
            "image/png" => Some(resvg::usvg::ImageKind::PNG(data)),
            "image/jpeg" | "image/jpg" => Some(resvg::usvg::ImageKind::JPEG(data)),
            "image/gif" => Some(resvg::usvg::ImageKind::GIF(data)),
            "image/webp" => Some(resvg::usvg::ImageKind::WEBP(data)),
            _ => None,
        }
    });
    let tree = resvg::usvg::Tree::from_str(raw_svg, &opts, &resolvers)
        .map_err(|_| FilePreviewDecodeError::Malformed)?;
    let sz = tree.size();
    let vw = sz.width().max(1.0);
    let vh = sz.height().max(1.0);

    // Rasterize at crisp 2x up to MAX_SVG_RASTER_DIM
    let target_max = 512.0_f32.min(MAX_SVG_RASTER_DIM as f32);
    let scale = (target_max / vw.max(vh)).clamp(0.25, 8.0);
    let pw = (vw * scale).round().clamp(1.0, MAX_SVG_RASTER_DIM as f32) as u32;
    let ph = (vh * scale).round().clamp(1.0, MAX_SVG_RASTER_DIM as f32) as u32;

    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or(FilePreviewDecodeError::Malformed)?;
    let transform = tiny_skia::Transform::from_scale(pw as f32 / vw, ph as f32 / vh);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Unpremultiply alpha from tiny-skia's premultiplied RGBA8 into straight RGBA8
    let mut rgba = pixmap.take();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            px[0] = ((px[0] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[1] = ((px[1] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[2] = ((px[2] as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }

    let path_count = raw_svg.matches("<path").count()
        + raw_svg.matches("<circle").count()
        + raw_svg.matches("<rect").count()
        + raw_svg.matches("<polygon").count();

    Ok(ParsedFilePreview::Svg(ParsedSvg {
        bitmap: RenderedPageBitmap {
            width: pw,
            height: ph,
            rgba: Arc::new(rgba),
        },
        viewbox_w: vw,
        viewbox_h: vh,
        path_count,
        raw_source: raw_svg.to_string(),
    }))
}

// ── 7. Structured Data Tree (JSON / TOML / YAML) ─────────────────────────────

fn parse_structured_data(name: &str, text: &str) -> ParsedStructuredData {
    let ext = att::file_extension_lower(name);
    let mut budget = MAX_STRUCTURED_NODES;
    let mut key_count = 0usize;

    match ext.as_str() {
        "toml" => match text.parse::<toml::Value>() {
            Ok(val) => {
                let root = toml_to_node("root", "$", &val, &mut budget, &mut key_count);
                ParsedStructuredData {
                    format_label: "TOML",
                    root,
                    key_count,
                    raw_source: text.to_string(),
                    valid: true,
                }
            }
            Err(_) => invalid_structured("TOML", text),
        },
        "yaml" | "yml" => {
            let root = parse_lightweight_yaml(text, &mut key_count);
            let valid = !matches!(root.value, StructuredValue::Object(ref v) if v.is_empty());
            ParsedStructuredData {
                format_label: "YAML",
                root,
                key_count,
                raw_source: text.to_string(),
                valid,
            }
        }
        _ => {
            let cleaned = if ext == "jsonc" {
                strip_jsonc_comments(text)
            } else {
                text.to_string()
            };
            match serde_json::from_str::<serde_json::Value>(&cleaned) {
                Ok(val) => {
                    let root = json_to_node("root", "$", &val, &mut budget, &mut key_count);
                    ParsedStructuredData {
                        format_label: if ext == "jsonc" { "JSONC" } else { "JSON" },
                        root,
                        key_count,
                        raw_source: text.to_string(),
                        valid: true,
                    }
                }
                Err(_) => invalid_structured(if ext == "jsonc" { "JSONC" } else { "JSON" }, text),
            }
        }
    }
}

/// Strips `//` line comments, `/* ... */` block comments, and trailing commas from JSONC
/// while preserving string literals verbatim.
fn strip_jsonc_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut escape = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
            no_comments.push(ch);
            i += ch.len_utf8();
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
            no_comments.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        no_comments.push(ch);
        i += ch.len_utf8();
    }

    // Strip trailing commas before `}` or `]` outside strings
    let nb = no_comments.as_bytes();
    let mut out = String::with_capacity(no_comments.len());
    let mut j = 0usize;
    in_str = false;
    escape = false;
    while j < nb.len() {
        let b = nb[j];
        if in_str {
            let ch = no_comments[j..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            j += ch.len_utf8();
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            j += 1;
            continue;
        }
        if b == b',' {
            let mut k = j + 1;
            while k < nb.len() && nb[k].is_ascii_whitespace() {
                k += 1;
            }
            if matches!(nb.get(k), Some(b'}' | b']')) {
                j += 1;
                continue;
            }
        }
        let ch = no_comments[j..].chars().next().unwrap_or('\u{FFFD}');
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

fn invalid_structured(label: &'static str, text: &str) -> ParsedStructuredData {
    ParsedStructuredData {
        format_label: label,
        root: StructuredNode {
            key: "root".to_string(),
            path: "$".to_string(),
            value: StructuredValue::Object(Vec::new()),
        },
        key_count: 0,
        raw_source: text.to_string(),
        valid: false,
    }
}

fn json_to_node(
    key: &str,
    path: &str,
    val: &serde_json::Value,
    budget: &mut usize,
    key_count: &mut usize,
) -> StructuredNode {
    if *budget == 0 {
        return StructuredNode {
            key: key.to_string(),
            path: path.to_string(),
            value: StructuredValue::String("...".to_string()),
        };
    }
    *budget -= 1;
    let value = match val {
        serde_json::Value::Null => StructuredValue::Null,
        serde_json::Value::Bool(b) => StructuredValue::Bool(*b),
        serde_json::Value::Number(n) => StructuredValue::Number(n.to_string()),
        serde_json::Value::String(s) => StructuredValue::String(s.clone()),
        serde_json::Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len().min(64));
            for (idx, item) in items.iter().enumerate() {
                if *budget == 0 {
                    break;
                }
                *key_count += 1;
                let k = format!("[{idx}]");
                let child_path = format!("{path}[{idx}]");
                out.push(json_to_node(&k, &child_path, item, budget, key_count));
            }
            StructuredValue::Array(out)
        }
        serde_json::Value::Object(map) => {
            let mut out = Vec::with_capacity(map.len().min(64));
            for (k, v) in map {
                if *budget == 0 {
                    break;
                }
                *key_count += 1;
                let child_path = format!("{path}.{k}");
                out.push(json_to_node(k, &child_path, v, budget, key_count));
            }
            StructuredValue::Object(out)
        }
    };
    StructuredNode {
        key: key.to_string(),
        path: path.to_string(),
        value,
    }
}

fn toml_to_node(
    key: &str,
    path: &str,
    val: &toml::Value,
    budget: &mut usize,
    key_count: &mut usize,
) -> StructuredNode {
    if *budget == 0 {
        return StructuredNode {
            key: key.to_string(),
            path: path.to_string(),
            value: StructuredValue::String("...".to_string()),
        };
    }
    *budget -= 1;
    let value = match val {
        toml::Value::Boolean(b) => StructuredValue::Bool(*b),
        toml::Value::Integer(i) => StructuredValue::Number(i.to_string()),
        toml::Value::Float(f) => StructuredValue::Number(format_clean_number(*f)),
        toml::Value::String(s) => StructuredValue::String(s.clone()),
        toml::Value::Datetime(dt) => StructuredValue::String(dt.to_string()),
        toml::Value::Array(items) => {
            let mut out = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                if *budget == 0 {
                    break;
                }
                *key_count += 1;
                out.push(toml_to_node(
                    &format!("[{idx}]"),
                    &format!("{path}[{idx}]"),
                    item,
                    budget,
                    key_count,
                ));
            }
            StructuredValue::Array(out)
        }
        toml::Value::Table(map) => {
            let mut out = Vec::new();
            for (k, v) in map {
                if *budget == 0 {
                    break;
                }
                *key_count += 1;
                out.push(toml_to_node(
                    k,
                    &format!("{path}.{k}"),
                    v,
                    budget,
                    key_count,
                ));
            }
            StructuredValue::Object(out)
        }
    };
    StructuredNode {
        key: key.to_string(),
        path: path.to_string(),
        value,
    }
}

fn parse_lightweight_yaml(text: &str, key_count: &mut usize) -> StructuredNode {
    let lines: Vec<(usize, &str)> = text
        .lines()
        .take(MAX_STRUCTURED_NODES)
        .filter_map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed == "---"
                || trimmed == "..."
            {
                return None;
            }
            let indent = raw.chars().take_while(|&c| c == ' ').count();
            Some((indent, trimmed))
        })
        .collect();
    let mut pos = 0usize;
    let children = parse_yaml_block(&lines, &mut pos, 0, "$", key_count, 0);
    StructuredNode {
        key: "root".to_string(),
        path: "$".to_string(),
        value: StructuredValue::Object(children),
    }
}

fn parse_yaml_block(
    lines: &[(usize, &str)],
    pos: &mut usize,
    min_indent: usize,
    parent_path: &str,
    key_count: &mut usize,
    depth: usize,
) -> Vec<StructuredNode> {
    let mut out = Vec::new();
    if depth >= 16 {
        return out;
    }
    while *pos < lines.len() {
        let (indent, trimmed) = lines[*pos];
        if indent < min_indent {
            break;
        }
        if indent > min_indent && !out.is_empty() {
            // Unexpected extra indentation without parent key: skip safely
            *pos += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            let idx = out.len();
            let item_key = format!("[{idx}]");
            let item_path = format!("{parent_path}[{idx}]");
            *pos += 1;
            *key_count += 1;
            let rest_t = rest.trim();
            if let Some((k, v)) = split_yaml_kv(rest_t) {
                let mut map_items = Vec::new();
                let child_path = format!("{item_path}.{k}");
                if v.is_empty() {
                    let sub_indent = lines.get(*pos).map(|(i, _)| *i).unwrap_or(indent + 2);
                    let nested = if sub_indent > indent {
                        parse_yaml_block(lines, pos, sub_indent, &child_path, key_count, depth + 1)
                    } else {
                        Vec::new()
                    };
                    map_items.push(StructuredNode {
                        key: k,
                        path: child_path,
                        value: wrap_yaml_children(nested),
                    });
                } else {
                    map_items.push(StructuredNode {
                        key: k,
                        path: child_path,
                        value: classify_yaml_scalar(v),
                    });
                }
                if let Some(&(next_i, _)) = lines.get(*pos)
                    && next_i > indent
                {
                    let extra =
                        parse_yaml_block(lines, pos, next_i, &item_path, key_count, depth + 1);
                    map_items.extend(extra);
                }
                out.push(StructuredNode {
                    key: item_key,
                    path: item_path,
                    value: StructuredValue::Object(map_items),
                });
            } else if rest_t.is_empty() {
                let nested = if let Some(&(next_i, _)) = lines.get(*pos)
                    && next_i > indent
                {
                    parse_yaml_block(lines, pos, next_i, &item_path, key_count, depth + 1)
                } else {
                    Vec::new()
                };
                out.push(StructuredNode {
                    key: item_key,
                    path: item_path,
                    value: wrap_yaml_children(nested),
                });
            } else {
                out.push(StructuredNode {
                    key: item_key,
                    path: item_path,
                    value: classify_yaml_scalar(rest_t),
                });
            }
            continue;
        }
        if let Some((key, val_str)) = split_yaml_kv(trimmed) {
            let child_path = format!("{parent_path}.{key}");
            *pos += 1;
            *key_count += 1;
            if val_str.is_empty() {
                let nested = if let Some(&(next_i, _)) = lines.get(*pos)
                    && next_i > indent
                {
                    parse_yaml_block(lines, pos, next_i, &child_path, key_count, depth + 1)
                } else {
                    Vec::new()
                };
                out.push(StructuredNode {
                    key,
                    path: child_path,
                    value: wrap_yaml_children(nested),
                });
            } else {
                out.push(StructuredNode {
                    key,
                    path: child_path,
                    value: classify_yaml_scalar(val_str),
                });
            }
            continue;
        }
        *pos += 1;
    }
    out
}

fn split_yaml_kv(line: &str) -> Option<(String, &str)> {
    let (k, v) = line.split_once(':')?;
    let key = k.trim().trim_matches(['"', '\'']);
    if key.is_empty() {
        return None;
    }
    // Avoid splitting URLs like `https://example.com`
    if v.starts_with("//") {
        return None;
    }
    Some((key.to_string(), v.trim()))
}

fn wrap_yaml_children(children: Vec<StructuredNode>) -> StructuredValue {
    if !children.is_empty() && children.iter().all(|c| c.key.starts_with('[')) {
        StructuredValue::Array(children)
    } else {
        StructuredValue::Object(children)
    }
}

fn classify_yaml_scalar(raw: &str) -> StructuredValue {
    let s = raw.split(" #").next().unwrap_or(raw).trim();
    if s.is_empty() || s == "null" || s == "~" {
        StructuredValue::Null
    } else if s == "true" {
        StructuredValue::Bool(true)
    } else if s == "false" {
        StructuredValue::Bool(false)
    } else if s.parse::<f64>().is_ok() {
        StructuredValue::Number(s.to_string())
    } else {
        StructuredValue::String(s.trim_matches(['"', '\'']).to_string())
    }
}

// ── 8. Unified Diff / Patch Parser ───────────────────────────────────────────

fn parse_unified_diff(text: &str) -> ParsedDiff {
    let mut lines = Vec::new();
    let mut files_changed = 0usize;
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut old_ln: u32 = 0;
    let mut new_ln: u32 = 0;

    for raw in text.lines().take(MAX_DIFF_LINES) {
        if raw.starts_with("diff --git ")
            || raw.starts_with("--- ")
            || raw.starts_with("+++ ")
            || raw.starts_with("index ")
        {
            if raw.starts_with("+++ ") {
                files_changed += 1;
            }
            lines.push(DiffLine {
                kind: DiffLineKind::FileHeader,
                old_line: None,
                new_line: None,
                content: raw.to_string(),
            });
        } else if raw.starts_with("@@ ") {
            if let Some((o, n)) = parse_diff_hunk_starts(raw) {
                old_ln = o;
                new_ln = n;
            }
            lines.push(DiffLine {
                kind: DiffLineKind::Hunk,
                old_line: None,
                new_line: None,
                content: raw.to_string(),
            });
        } else if let Some(rest) = raw.strip_prefix('+') {
            additions += 1;
            lines.push(DiffLine {
                kind: DiffLineKind::Addition,
                old_line: None,
                new_line: Some(new_ln),
                content: rest.to_string(),
            });
            new_ln = new_ln.saturating_add(1);
        } else if let Some(rest) = raw.strip_prefix('-') {
            deletions += 1;
            lines.push(DiffLine {
                kind: DiffLineKind::Deletion,
                old_line: Some(old_ln),
                new_line: None,
                content: rest.to_string(),
            });
            old_ln = old_ln.saturating_add(1);
        } else {
            let content = raw.strip_prefix(' ').unwrap_or(raw).to_string();
            lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: (old_ln > 0).then_some(old_ln),
                new_line: (new_ln > 0).then_some(new_ln),
                content,
            });
            if old_ln > 0 {
                old_ln = old_ln.saturating_add(1);
            }
            if new_ln > 0 {
                new_ln = new_ln.saturating_add(1);
            }
        }
    }

    if files_changed == 0 && (additions > 0 || deletions > 0) {
        files_changed = 1;
    }

    ParsedDiff {
        lines,
        files_changed,
        additions,
        deletions,
        raw_source: text.to_string(),
    }
}

fn parse_diff_hunk_starts(hunk: &str) -> Option<(u32, u32)> {
    let inner = hunk.strip_prefix("@@ ")?.split(" @@").next()?;
    let mut parts = inner.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<u32>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<u32>().ok()?;
    Some((old_start.max(1), new_start.max(1)))
}
