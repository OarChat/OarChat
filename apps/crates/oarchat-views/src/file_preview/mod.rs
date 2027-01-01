//! Pure Rust, zero-cloud-leak multi-format file preview decoders and UI views.
//!
//! All binary and structured parsing executes off the UI/Engine thread via
//! `nsh_core::prelude::blocking(...)` under strict anti-bomb, anti-XXE, and
//! memory bounds so private DM / E2EE attachments never leave the client.

pub mod parsers;
#[cfg(test)]
mod tests;
pub mod view;

use crate::attachments as att;
use std::sync::Arc;

pub const MAX_TEXT_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_BINARY_PREVIEW_BYTES: usize = 15 * 1024 * 1024;
pub const MAX_INFLATED_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SHEET_ROWS: usize = 10_000;
pub const MAX_SHEET_COLS: usize = 100;
pub const MAX_SHEETS: usize = 32;
pub const MAX_ARCHIVE_ENTRIES: usize = 1_000;
pub const MAX_ARCHIVE_SUBFILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_SLIDES: usize = 80;
pub const MAX_DOC_BLOCKS: usize = 600;
pub const MAX_DOC_INLINE_IMAGES: usize = 8;
pub const MAX_PDF_PAGES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewFormat {
    Spreadsheet,
    DelimitedTable,
    WordDocument,
    SlideDeck,
    PdfDocument,
    ArchiveTree,
    VectorSvg,
    StructuredData,
    UnifiedDiff,
    Markdown,
    CodeOrText,
    Unsupported,
}

impl PreviewFormat {
    pub fn is_binary_rich(self) -> bool {
        matches!(
            self,
            Self::Spreadsheet
                | Self::WordDocument
                | Self::SlideDeck
                | Self::PdfDocument
                | Self::ArchiveTree
        )
    }

    pub fn is_text_based(self) -> bool {
        matches!(
            self,
            Self::DelimitedTable
                | Self::VectorSvg
                | Self::StructuredData
                | Self::UnifiedDiff
                | Self::Markdown
                | Self::CodeOrText
        )
    }

    pub fn is_supported(self) -> bool {
        self != Self::Unsupported
    }

    pub fn max_download_bytes(self) -> usize {
        if self.is_binary_rich() {
            MAX_BINARY_PREVIEW_BYTES
        } else {
            MAX_TEXT_PREVIEW_BYTES
        }
    }
}

pub fn classify_preview_format(name: &str, mime: &str) -> PreviewFormat {
    let ext = att::file_extension_lower(name);
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => return PreviewFormat::Spreadsheet,
        "csv" | "tsv" | "jsonl" | "ndjson" => return PreviewFormat::DelimitedTable,
        "docx" | "odt" | "rtf" => return PreviewFormat::WordDocument,
        "pptx" | "odp" => return PreviewFormat::SlideDeck,
        "pdf" => return PreviewFormat::PdfDocument,
        "zip" | "tar" | "tar.gz" | "tgz" | "gz" | "jar" | "epub" => {
            return PreviewFormat::ArchiveTree;
        }
        "svg" => return PreviewFormat::VectorSvg,
        "json" | "jsonc" | "yaml" | "yml" | "toml" => return PreviewFormat::StructuredData,
        "diff" | "patch" => return PreviewFormat::UnifiedDiff,
        "md" | "markdown" | "mkd" | "mkdown" => return PreviewFormat::Markdown,
        _ => {}
    }

    if m == "application/pdf" {
        return PreviewFormat::PdfDocument;
    }
    if m.contains("spreadsheetml")
        || m == "application/vnd.ms-excel"
        || m == "application/vnd.oasis.opendocument.spreadsheet"
    {
        return PreviewFormat::Spreadsheet;
    }
    if m.contains("wordprocessingml")
        || m == "application/vnd.oasis.opendocument.text"
        || m == "application/rtf"
        || m == "text/rtf"
    {
        return PreviewFormat::WordDocument;
    }
    if m.contains("presentationml") || m == "application/vnd.oasis.opendocument.presentation" {
        return PreviewFormat::SlideDeck;
    }
    if matches!(
        m.as_str(),
        "application/zip"
            | "application/x-zip-compressed"
            | "application/x-tar"
            | "application/gzip"
            | "application/x-gzip"
            | "application/epub+zip"
    ) {
        return PreviewFormat::ArchiveTree;
    }
    if m == "image/svg+xml" {
        return PreviewFormat::VectorSvg;
    }
    if matches!(m.as_str(), "text/csv" | "text/tab-separated-values") {
        return PreviewFormat::DelimitedTable;
    }
    if matches!(
        m.as_str(),
        "application/json" | "application/yaml" | "application/x-yaml" | "application/toml"
    ) {
        return PreviewFormat::StructuredData;
    }
    if m == "text/markdown" {
        return PreviewFormat::Markdown;
    }
    if m.starts_with("text/")
        || matches!(
            m.as_str(),
            "application/xml" | "application/javascript" | "application/typescript"
        )
        || is_extended_text_ext(ext.as_str())
    {
        return PreviewFormat::CodeOrText;
    }

    PreviewFormat::Unsupported
}

pub fn is_extended_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "log"
            | "xml"
            | "xsl"
            | "plist"
            | "rss"
            | "html"
            | "htm"
            | "xhtml"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "rs"
            | "ts"
            | "tsx"
            | "d.ts"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "go"
            | "dart"
            | "java"
            | "kt"
            | "kts"
            | "swift"
            | "m"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "hpp"
            | "cs"
            | "rb"
            | "php"
            | "lua"
            | "r"
            | "scala"
            | "zig"
            | "nim"
            | "ex"
            | "exs"
            | "erl"
            | "hs"
            | "pl"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "ps1"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "properties"
            | "gradle"
            | "cmake"
            | "vue"
            | "svelte"
            | "astro"
            | "wgsl"
            | "proto"
            | "thrift"
            | "prisma"
            | "graphql"
            | "gql"
            | "tf"
            | "hcl"
            | "nix"
            | "dockerfile"
            | "makefile"
            | "gitignore"
            | "json5"
    )
}

/// Maps filename extension or MIME to a localized human-readable file type i18n key
/// so fallback cards never expose raw 68-character OOXML MIME strings.
pub fn friendly_format_label_key(name: &str, mime: &str) -> &'static str {
    let ext = att::file_extension_lower(name);
    match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" | "et" | "numbers" => "fileTypeExcel",
        "csv" | "tsv" => "fileTypeCsv",
        "docx" | "doc" | "odt" | "rtf" | "wps" | "pages" => "fileTypeWord",
        "pptx" | "ppt" | "odp" | "dps" | "key" => "fileTypePowerPoint",
        "pdf" => "fileTypePdf",
        "zip" | "tar" | "tar.gz" | "tgz" | "gz" | "bz2" | "tar.bz2" | "xz" | "tar.xz" | "zst"
        | "tar.zst" | "7z" | "rar" | "jar" | "war" => "fileTypeArchive",
        "epub" | "mobi" => "fileTypeEbook",
        "svg" => "fileTypeSvg",
        "json" | "jsonl" | "ndjson" | "jsonc" | "yaml" | "yml" | "toml" => "fileTypeStructured",
        "diff" | "patch" => "fileTypeDiff",
        "md" | "markdown" | "mkd" | "mkdown" => "fileTypeMarkdown",
        "dmg" | "iso" => "fileTypeDiskImage",
        "exe" | "msi" | "pkg" | "apk" | "aab" | "ipa" | "deb" | "rpm" | "appimage" => {
            "fileTypeInstaller"
        }
        "psd" | "ai" | "fig" | "sketch" | "xd" | "eps" | "indd" | "blend" | "dwg" | "dxf" => {
            "fileTypeDesign"
        }
        _ => match classify_preview_format(name, mime) {
            PreviewFormat::Spreadsheet => "fileTypeExcel",
            PreviewFormat::DelimitedTable => "fileTypeCsv",
            PreviewFormat::WordDocument => "fileTypeWord",
            PreviewFormat::SlideDeck => "fileTypePowerPoint",
            PreviewFormat::PdfDocument => "fileTypePdf",
            PreviewFormat::ArchiveTree => "fileTypeArchive",
            PreviewFormat::VectorSvg => "fileTypeSvg",
            PreviewFormat::StructuredData => "fileTypeStructured",
            PreviewFormat::UnifiedDiff => "fileTypeDiff",
            PreviewFormat::Markdown => "fileTypeMarkdown",
            PreviewFormat::CodeOrText => "fileTypeCode",
            PreviewFormat::Unsupported => "fileTypeBinary",
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePreviewDecodeError {
    TooLarge { max_bytes: u64 },
    Encrypted,
    BombLimitExceeded,
    Malformed,
    FetchFailed,
    Unsupported,
}

impl FilePreviewDecodeError {
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Self::TooLarge { .. } => "nshFilePreviewErrTooLarge",
            Self::Encrypted => "nshFilePreviewErrEncrypted",
            Self::BombLimitExceeded => "nshFilePreviewErrSafetyLimit",
            Self::Malformed => "nshFilePreviewErrMalformed",
            Self::FetchFailed => "nshFilePreviewErrFetchFailed",
            Self::Unsupported => "nshFilePreviewUnsupportedHint",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderedPageBitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpreadsheetSheet {
    pub name: String,
    pub title_banner: Option<String>,
    pub first_data_row_num: usize,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub numeric_cols: Vec<bool>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSpreadsheet {
    pub sheets: Vec<SpreadsheetSheet>,
    pub raw_source: Option<String>,
    pub format_badge: &'static str,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DocTocItem {
    pub block_index: usize,
    pub level: u8,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DocTextRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DocBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        runs: Vec<DocTextRun>,
    },
    ListItem {
        ordered: bool,
        index: usize,
        text: String,
    },
    Callout {
        text: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image {
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
        caption: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedWordDoc {
    pub blocks: Vec<DocBlock>,
    pub toc: Vec<DocTocItem>,
    pub plain_text: String,
    pub word_count: usize,
    pub est_pages: usize,
    pub table_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSlide {
    pub number: usize,
    pub title: String,
    pub body_items: Vec<String>,
    pub tables: Vec<(Vec<String>, Vec<Vec<String>>)>,
    pub image: Option<RenderedPageBitmap>,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSlideDeck {
    pub slides: Vec<ParsedSlide>,
    pub aspect_ratio: f32,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPdfDoc {
    pub raw_bytes: Arc<Vec<u8>>,
    pub page_count: usize,
    pub page_sizes: Vec<(f32, f32)>,
    pub first_page: Option<RenderedPageBitmap>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
    GzipSingle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveEntry {
    pub path: String,
    pub folder: String,
    pub file_name: String,
    pub raw_size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
    pub previewable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedArchive {
    pub raw_bytes: Arc<Vec<u8>>,
    pub kind: ArchiveKind,
    pub entries: Vec<ArchiveEntry>,
    pub total_raw_bytes: u64,
    pub total_compressed_bytes: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSvg {
    pub bitmap: RenderedPageBitmap,
    pub viewbox_w: f32,
    pub viewbox_h: f32,
    pub path_count: usize,
    pub raw_source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StructuredValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<StructuredNode>),
    Object(Vec<StructuredNode>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructuredNode {
    pub key: String,
    pub path: String,
    pub value: StructuredValue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedStructuredData {
    pub format_label: &'static str,
    pub root: StructuredNode,
    pub key_count: usize,
    pub raw_source: String,
    pub valid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    FileHeader,
    Hunk,
    Context,
    Addition,
    Deletion,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDiff {
    pub lines: Vec<DiffLine>,
    pub files_changed: usize,
    pub additions: usize,
    pub deletions: usize,
    pub raw_source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedFilePreview {
    Spreadsheet(ParsedSpreadsheet),
    WordDoc(ParsedWordDoc),
    SlideDeck(ParsedSlideDeck),
    Pdf(ParsedPdfDoc),
    Archive(ParsedArchive),
    Svg(ParsedSvg),
    Structured(ParsedStructuredData),
    Diff(ParsedDiff),
    RasterImage(RenderedPageBitmap),
    PlainText {
        text: String,
        language: Option<&'static str>,
        truncated: bool,
    },
}

pub fn decode_file_preview(
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> Result<ParsedFilePreview, FilePreviewDecodeError> {
    parsers::decode_file_preview_inner(name, mime, bytes, 0)
}

pub fn decode_text_preview(name: &str, mime: &str, text: &str) -> Option<ParsedFilePreview> {
    parsers::decode_text_preview_inner(name, mime, text)
}

pub fn spreadsheet_col_letter(mut col_index: usize) -> String {
    let mut out = String::new();
    loop {
        let rem = col_index % 26;
        out.insert(0, (b'A' + rem as u8) as char);
        if col_index < 26 {
            break;
        }
        col_index = (col_index / 26) - 1;
    }
    out
}
