use crate::state::{
    ActiveOverlay, AttachmentItem, ClientStore, ComposerScope, ComposerUploadItem,
    ComposerUploadPhase, MAX_ATTACHMENTS_PER_MSG, MediaVariant,
};
use nsh_core::{element::ImageSrc, prelude::*};
use oarchat_theme::{TideFontFamilies, TideMotion as M, TideRadius as R};
use oarchat_ui::{
    ContextMenuGroup, ContextMenuRow, ContextMenuSpec, OarChatScrollExt, TideAdaptivePalette as P,
    TideIcon as I, ViewportProfile, enter_surface_fade, oarchat_confirm_dialog,
    oarchat_context_menu_card, oarchat_progress_ring, oarchat_tooltip, skeleton_pulse, tide_icon,
    ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkspaceFileCategory {
    All,
    Image,
    Document,
    Code,
    Spreadsheet,
    Media,
    Archive,
    Other,
}

impl WorkspaceFileCategory {
    pub const ALL_VARIANTS: [Self; 8] = [
        Self::All,
        Self::Image,
        Self::Document,
        Self::Code,
        Self::Spreadsheet,
        Self::Media,
        Self::Archive,
        Self::Other,
    ];

    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Image => "image",
            Self::Document => "document",
            Self::Code => "code",
            Self::Spreadsheet => "spreadsheet",
            Self::Media => "media",
            Self::Archive => "archive",
            Self::Other => "other",
        }
    }

    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::All => "threadsFilterAll",
            Self::Image => "filesCategoryImages",
            Self::Document => "filesCategoryDocuments",
            Self::Code => "filesCategoryCode",
            Self::Spreadsheet => "filesCategorySheetsSlides",
            Self::Media => "filesCategoryMedia",
            Self::Archive => "filesCategoryArchives",
            Self::Other => "filesCategoryOther",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCategory {
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Code,
    Archive,
    Audio,
    Video,
    Image,
    Generic,
}

#[derive(Debug, Clone)]
pub struct FileBadgeStyle {
    pub category: FileCategory,
    pub icon: I,
    pub short_label: String,
    pub fg: AdaptiveColor,
    pub bg: AdaptiveColor,
    pub border: AdaptiveColor,
    pub is_code_glyph: bool,
}

const COMPOUND_EXTS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".d.ts"];
const RASTER_IMG_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];
const IMG_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "heif", "avif",
];
const DESIGN_VECTOR_EXTS: &[&str] = &[
    "svg",
    "fig",
    "sketch",
    "xd",
    "psd",
    "ai",
    "eps",
    "indd",
    "cdr",
    "heic",
    "heif",
    "tif",
    "tiff",
    "avif",
    "jxl",
    "ico",
    "raw",
    "dng",
    "cr2",
    "nef",
    "arw",
    "blend",
    "c4d",
    "obj",
    "fbx",
    "glb",
    "gltf",
    "stl",
    "dwg",
    "dxf",
    "excalidraw",
    "drawio",
];
const VID_EXTS: &[&str] = &[
    "mp4", "mov", "m4v", "webm", "mkv", "avi", "wmv", "mpg", "mpeg", "flv", "3gp", "3g2", "mts",
    "m2ts", "ogv", "m3u8",
];
const AUD_EXTS: &[&str] = &[
    "mp3", "wav", "wma", "m4a", "m4r", "aac", "flac", "ogg", "oga", "opus", "aiff", "aif", "amr",
    "caf", "mid", "midi",
];
const SHEET_EXTS: &[&str] = &[
    "xls", "xlsx", "et", "csv", "tsv", "ods", "numbers", "parquet",
];
const SLIDE_EXTS: &[&str] = &["ppt", "pptx", "dps", "key", "odp"];
const ARCH_EXTS: &[&str] = &[
    "zip", "tar", "gz", "tar.gz", "tgz", "bz2", "tar.bz2", "xz", "tar.xz", "zst", "tar.zst", "lz4",
    "rar", "7z", "iso", "dmg", "pkg", "apk", "aab", "ipa", "deb", "rpm", "appimage", "whl", "jar",
    "war",
];
const CODE_EXTS: &[&str] = &[
    "rs",
    "ts",
    "tsx",
    "d.ts",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "py",
    "go",
    "dart",
    "java",
    "kt",
    "kts",
    "swift",
    "m",
    "c",
    "cc",
    "cpp",
    "h",
    "hpp",
    "cs",
    "rb",
    "php",
    "lua",
    "r",
    "scala",
    "zig",
    "nim",
    "ex",
    "exs",
    "erl",
    "hs",
    "pl",
    "sql",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "json",
    "jsonc",
    "json5",
    "jsonl",
    "ndjson",
    "yaml",
    "yml",
    "toml",
    "xml",
    "xsl",
    "plist",
    "rss",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "gradle",
    "cmake",
    "html",
    "htm",
    "xhtml",
    "css",
    "scss",
    "sass",
    "less",
    "vue",
    "svelte",
    "astro",
    "wgsl",
    "proto",
    "thrift",
    "prisma",
    "graphql",
    "gql",
    "tf",
    "hcl",
    "nix",
    "diff",
    "patch",
    "log",
    "dockerfile",
    "makefile",
    "gitignore",
];
const DOC_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "wps", "rtf", "odt", "pages", "epub", "mobi", "ofd", "xmind", "mm",
    "opml", "md", "markdown", "mkd", "mkdown", "txt",
];
const CODE_LANGS: &[(&[&str], &str)] = &[
    (&["rs"], "rust"),
    (&["ts", "tsx", "d.ts"], "typescript"),
    (&["js", "jsx", "mjs", "cjs"], "javascript"),
    (&["json", "jsonc", "jsonl", "ndjson"], "json"),
    (&["toml"], "toml"),
    (&["yaml", "yml"], "yaml"),
    (&["xml", "svg", "plist", "xsl", "rss"], "xml"),
    (&["html", "htm", "xhtml", "vue", "svelte"], "html"),
    (&["css", "scss", "sass", "less"], "css"),
    (&["py"], "python"),
    (&["go"], "go"),
    (&["dart"], "dart"),
    (&["java", "gradle"], "java"),
    (&["kt", "kts"], "kotlin"),
    (&["swift"], "swift"),
    (&["c", "h"], "c"),
    (&["cc", "cpp", "hpp"], "cpp"),
    (&["cs"], "csharp"),
    (&["rb"], "ruby"),
    (&["php"], "php"),
    (&["lua"], "lua"),
    (&["sql"], "sql"),
    (&["sh", "bash", "zsh", "fish"], "bash"),
    (&["diff", "patch"], "diff"),
    (&["ini", "cfg", "conf", "env", "properties"], "ini"),
    (&["md", "markdown", "mkd", "mkdown"], "markdown"),
];

macro_rules! att_fns {
    ($($(#[$m:meta])* $vis:vis fn $n:ident $(<$lt:lifetime>)? ($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => {
        $($(#[$m])* $vis fn $n $(<$lt>)? ($($a)*) $(-> $r)? { $b })*
    };
}

pub const SPOILER_ATTACHMENT_PREFIX: &str = "SPOILER_";

att_fns! {
    pub fn is_spoiler_attachment_name(name: &str) -> bool => {
        name.trim_start().starts_with(SPOILER_ATTACHMENT_PREFIX)
    };
    pub fn display_attachment_name<'a>(name: &'a str) -> &'a str => {
        let t = name.trim_start();
        t.strip_prefix(SPOILER_ATTACHMENT_PREFIX).filter(|s| !s.is_empty()).unwrap_or(name)
    };
    pub fn apply_spoiler_attachment_name(name: &str, spoiler: bool) -> String => {
        let clean = display_attachment_name(name);
        if spoiler {
            format!("{SPOILER_ATTACHMENT_PREFIX}{clean}")
        } else {
            clean.to_string()
        }
    };
    pub fn split_filename_and_extension<'a>(name: &'a str) -> (&'a str, &'a str) => {
        let t = name.trim();
        if t.is_empty() { return ("", ""); }
        let low = t.to_ascii_lowercase();
        for &c in COMPOUND_EXTS {
            if low.ends_with(c) && t.len() > c.len() && t.is_char_boundary(t.len() - c.len()) {
                return (&t[..t.len() - c.len()], &t[t.len() - c.len()..]);
            }
        }
        if let Some(d) = t.rfind('.') && d > 0 && d + 1 < t.len() {
            let eb = &t[d + 1..];
            if eb.len() <= 8 && eb.bytes().all(|b| b.is_ascii_alphanumeric()) { return (&t[..d], &t[d..]); }
        }
        (t, "")
    };
    pub fn format_file_size(bytes: u64) -> String => {
        if bytes >= 1 << 30 { format!("{:.2}\u{00A0}GB", bytes as f64 / (1u64 << 30) as f64) }
        else if bytes >= 1 << 20 { format!("{:.1}\u{00A0}MB", bytes as f64 / (1u64 << 20) as f64) }
        else if bytes >= 1 << 10 { format!("{:.1}\u{00A0}KB", bytes as f64 / 1024.0) }
        else { format!("{bytes}\u{00A0}B") }
    };
    pub fn file_extension_lower(name: &str) -> String => split_filename_and_extension(name).1.trim_start_matches('.').to_ascii_lowercase();
    pub fn is_raster_image_attachment(name: &str, mime: &str) -> bool => {
        let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let ext = file_extension_lower(name);
        // Reject vector / active / non-raster extensions regardless of declared MIME.
        if matches!(
            ext.as_str(),
            "svg" | "svgz" | "psd" | "ai" | "eps" | "html" | "htm" | "xhtml" | "xml" | "js" | "mjs"
        ) {
            return false;
        }
        // Check explicit MIME type strictly whenever declared (including `application/octet-stream`
        // / `binary/octet-stream`, which the server uses when downgrading active web content) so
        // non-raster or generic MIMEs cannot be smuggled via a spoofed `.png` filename (F-e882f04236).
        if !m.is_empty() {
            return matches!(
                m.as_str(),
                "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
            );
        }
        RASTER_IMG_EXTS.contains(&ext.as_str())
    };
    pub fn is_image_attachment(name: &str, mime: &str) -> bool => {
        mime.to_ascii_lowercase().starts_with("image/") || IMG_EXTS.contains(&file_extension_lower(name).as_str())
    };
    pub fn is_video_attachment(name: &str, mime: &str) -> bool => {
        mime.to_ascii_lowercase().starts_with("video/") || VID_EXTS.contains(&file_extension_lower(name).as_str())
    };
    pub fn effective_video_mime<'a>(name: &str, mime: &'a str) -> &'a str => {
        if mime.trim().to_ascii_lowercase().starts_with("video/") {
            mime.trim()
        } else if is_video_attachment(name, mime) {
            "video/mp4"
        } else {
            mime
        }
    };
    pub fn is_audio_attachment(name: &str, mime: &str) -> bool => {
        mime.to_ascii_lowercase().starts_with("audio/") || AUD_EXTS.contains(&file_extension_lower(name).as_str())
    };
    pub fn workspace_file_category(name: &str, mime: &str) -> WorkspaceFileCategory => {
        let ext = file_extension_lower(name);
        let ex = ext.as_str();
        let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if is_raster_image_attachment(name, mime) || m.starts_with("image/") || DESIGN_VECTOR_EXTS.contains(&ex) {
            return WorkspaceFileCategory::Image;
        }
        if CODE_EXTS.contains(&ex)
            || matches!(
                m.as_str(),
                "application/json"
                    | "application/xml"
                    | "application/javascript"
                    | "text/javascript"
                    | "application/typescript"
                    | "text/typescript"
                    | "application/yaml"
                    | "application/x-yaml"
                    | "application/toml"
            )
        {
            return WorkspaceFileCategory::Code;
        }
        if SHEET_EXTS.contains(&ex)
            || SLIDE_EXTS.contains(&ex)
            || m.contains("spreadsheet")
            || m.contains("excel")
            || m.contains("presentation")
            || m.contains("powerpoint")
            || matches!(m.as_str(), "text/csv" | "text/tab-separated-values")
        {
            return WorkspaceFileCategory::Spreadsheet;
        }
        if AUD_EXTS.contains(&ex) || VID_EXTS.contains(&ex) || m.starts_with("audio/") || m.starts_with("video/") {
            return WorkspaceFileCategory::Media;
        }
        if ARCH_EXTS.contains(&ex)
            || matches!(
                m.as_str(),
                "application/zip"
                    | "application/gzip"
                    | "application/x-tar"
                    | "application/x-7z-compressed"
                    | "application/vnd.rar"
                    | "application/x-rar-compressed"
            )
        {
            return WorkspaceFileCategory::Archive;
        }
        if DOC_EXTS.contains(&ex)
            || m == "application/pdf"
            || m.starts_with("text/")
            || m.contains("wordprocessingml")
            || matches!(m.as_str(), "application/msword" | "application/epub+zip")
        {
            return WorkspaceFileCategory::Document;
        }
        WorkspaceFileCategory::Other
    };
    pub fn code_language_for_filename(name: &str) -> Option<&'static str> => {
        let ext = file_extension_lower(name);
        CODE_LANGS.iter().find_map(|(exts, lang)| exts.contains(&ext.as_str()).then_some(*lang))
    };
    pub fn is_inline_previewable(name: &str, mime: &str, size_bytes: u64) -> bool => {
        let fmt = crate::file_preview::classify_preview_format(name, mime);
        fmt.is_supported() && size_bytes <= fmt.max_download_bytes() as u64
    };
    pub fn file_badge_style(name: &str, mime: &str) -> FileBadgeStyle => {
        use FileCategory as C;
        let (ext, m) = (file_extension_lower(name), mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
        let cat = workspace_file_category(name, mime);
        let raw = if !ext.is_empty() { ext.rsplit('.').next().unwrap_or(&ext).to_ascii_uppercase() }
            else {
                match cat {
                    WorkspaceFileCategory::Image => "IMG",
                    WorkspaceFileCategory::Document => "DOC",
                    WorkspaceFileCategory::Code => "CODE",
                    WorkspaceFileCategory::Spreadsheet => "SHEET",
                    WorkspaceFileCategory::Media => "MEDIA",
                    WorkspaceFileCategory::Archive => "ZIP",
                    _ => "FILE",
                }
                .into()
            };
        let mut short_label: String = raw.chars().take(5).collect();
        let ex = ext.as_str();
        let mut is_code_glyph = false;
        let (category, icon, (fg, bg, border)) = if ex == "pdf" || m == "application/pdf" {
            short_label = "PDF".into();
            (C::Pdf, I::FileText, (P::red(), P::red_soft(), P::danger_border()))
        } else if SLIDE_EXTS.contains(&ex) || m.contains("presentation") || m.contains("powerpoint") {
            (C::Presentation, I::Presentation, (P::amber_text(), P::amber_soft(), P::amber_border()))
        } else if cat == WorkspaceFileCategory::Spreadsheet {
            (C::Spreadsheet, I::FileSpreadsheet, (P::green(), P::green_soft(), P::green_border()))
        } else if cat == WorkspaceFileCategory::Code {
            is_code_glyph = true;
            (C::Code, I::FileCode, (P::accent(), P::accent_soft(), P::accent_border()))
        } else if is_audio_attachment(name, mime) {
            (C::Audio, I::Music, (P::purple(), P::purple_soft(), P::purple_border()))
        } else if cat == WorkspaceFileCategory::Media {
            (C::Video, I::Video, (P::purple(), P::purple_soft(), P::purple_border()))
        } else if cat == WorkspaceFileCategory::Archive {
            (C::Archive, I::FileArchive, (P::ink2(), P::paper2(), P::line_strong()))
        } else if cat == WorkspaceFileCategory::Image {
            let ic = if DESIGN_VECTOR_EXTS.contains(&ex) { I::Layers } else { I::Image };
            (C::Image, ic, (P::accent(), P::accent_soft(), P::accent_border()))
        } else if cat == WorkspaceFileCategory::Document {
            (C::Document, I::FileText, (P::accent(), P::accent_soft(), P::accent_border()))
        } else {
            (C::Generic, I::FileText, (P::ink2(), P::paper2(), P::line_strong()))
        };
        FileBadgeStyle { category, icon, short_label, fg, bg, border, is_code_glyph }
    };
    pub fn file_emblem_box(b: &FileBadgeStyle, compact: bool, mini: bool) -> View => {
        if mini {
            let inner = if !b.short_label.is_empty() {
                ui_txt(b.short_label.clone(), 10.5, FontWeight::BOLD, b.fg)
                    .font_family(TideFontFamilies::MONO)
                    .line_height(px(13.0))
                    .letter_spacing(px(0.3))
                    .into_element()
            } else {
                tide_icon(b.icon, 15.0, b.fg).into_element()
            };
            return view().flex_shrink_0().w(px(34.0)).h(px(34.0)).rounded(px(R::SM))
                .bg(b.bg).border_1().border_color(b.border).items_center().justify_center().child(inner);
        }
        let mut inner = ui_col(2.0).items_center().justify_center().child(tide_icon(b.icon, [14.5, 15.0][compact as usize], b.fg));
        if !b.short_label.is_empty() {
            inner = inner.child(
                ui_txt(b.short_label.clone(), 10.0, FontWeight::BOLD, b.fg)
                    .font_family(TideFontFamilies::MONO)
                    .line_height(px(12.0))
                    .letter_spacing(px(0.3)),
            );
        }
        view().flex_shrink_0().w(px(40.0)).h(px(44.0)).rounded(px(9.0)).bg(b.bg).border_1().border_color(b.border).items_center().justify_center().child(inner)
    };
    pub fn extension_preserving_filename(name: &str, font_size: f32) -> View => {
        let (stem, ext) = split_filename_and_extension(name);
        if ext.is_empty() {
            return view().w_full().min_w(px(0.0)).child(ui_txt(name.to_string(), font_size, FontWeight::SEMIBOLD, P::ink()).truncate());
        }
        view().w_full().min_w(px(0.0)).flex_row().items_baseline()
            .child(view().min_w(px(0.0)).flex_shrink(1.0).child(ui_txt(stem.to_string(), font_size, FontWeight::SEMIBOLD, P::ink()).truncate()))
            .child(ui_txt(ext.to_string(), font_size, FontWeight::SEMIBOLD, P::ink2()).flex_shrink_0())
    };
    fn ghost_download_button(s: ClientStore, fid: Uuid, touch: bool) -> View => {
        let (bsz, isz) = ([30.0, 44.0][touch as usize], [15.0, 17.0][touch as usize]);
        ui_pressable(&format!("download-attachment-{fid}"), move || {
            s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
            crate::live_api_ext::open_file_download(s, fid);
        }).flex_shrink_0().w(px(bsz)).h(px(bsz)).rounded(px(R::SM)).bg(P::transparent()).hover(|st| st.bg(P::surface()))
          .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("download"))))
          .items_center().justify_center().child(tide_icon(I::Download, isz, P::ink3()))
    };
    fn resolve_origin_message(s: ClientStore, mid: Uuid) -> Option<crate::state::ChatMessageItem> => {
        s.messages
            .with_untracked(|ms| ms.iter().find(|m| m.id == mid || m.stable_key() == mid).cloned())
            .or_else(|| {
                [
                    s.threads_list,
                    s.pinned_items,
                    s.saved_items,
                    s.later_items,
                    s.mentions_list,
                ]
                .into_iter()
                .find_map(|sig| {
                    sig.with_untracked(|ms| {
                        ms.iter()
                            .find(|m| m.id == mid || m.stable_key() == mid)
                            .cloned()
                    })
                })
            })
    };
    fn resolve_origin_message_id(s: ClientStore, mid: Uuid) -> Uuid => {
        resolve_origin_message(s, mid).map_or(mid, |m| m.id)
    };
    fn resolve_preview_origin(s: ClientStore, origin: Option<crate::state::PreviewOrigin>) -> Option<crate::state::PreviewOrigin> => {
        origin.map(|orig| crate::state::PreviewOrigin {
            channel_id: orig.channel_id,
            message_id: resolve_origin_message_id(s, orig.message_id),
            parent_id: orig.parent_id.map(|pid| resolve_origin_message_id(s, pid)),
        })
    };
    fn open_file_preview_modal(s: ClientStore, att: &AttachmentItem, origin: Option<crate::state::PreviewOrigin>) => {
        s.trigger_haptic(nsh_core::Haptic::Selection);
        let _ = s.begin_file_preview_request();
        let local_body = s
            .local_snippet_bodies
            .with(|m| m.get(&att.id).cloned())
            .or_else(|| {
                s.inline_snippet_previews
                    .with_untracked(|m| m.get(&att.id).cloned())
            })
            .unwrap_or_default();
        s.overlay.set(Some(ActiveOverlay::FilePreview {
            file_id: Some(att.id),
            name: display_attachment_name(&att.name).to_string(),
            mime: att.mime.clone(),
            size_bytes: att.size_bytes,
            snippet: local_body.clone(),
            origin: resolve_preview_origin(s, origin),
        }));
        if is_inline_previewable(&att.name, &att.mime, att.size_bytes) {
            if s.is_live_connected_untracked() {
                crate::live_api_ext::fetch_file_preview(
                    s,
                    att.id,
                    att.name.clone(),
                    att.mime.clone(),
                    att.size_bytes,
                );
            } else if !local_body.is_empty()
                && let Some(parsed) =
                    crate::file_preview::decode_text_preview(&att.name, &att.mime, &local_body)
            {
                s.file_preview_content.set(Some((att.id, local_body)));
                s.file_preview_parsed.set(Some((att.id, std::sync::Arc::new(parsed))));
            }
        } else {
            let fmt = crate::file_preview::classify_preview_format(&att.name, &att.mime);
            if fmt.is_supported() && att.size_bytes > fmt.max_download_bytes() as u64 {
                s.file_preview_error.set(Some((
                    att.id,
                    crate::file_preview::FilePreviewDecodeError::TooLarge {
                        max_bytes: fmt.max_download_bytes() as u64,
                    },
                )));
            }
        }
    };
    fn open_image_lightbox(s: ClientStore, gallery: Vec<AttachmentItem>, index: usize, origin: Option<crate::state::PreviewOrigin>) => {
        let Some(att) = gallery.get(index).or_else(|| gallery.first()).cloned() else { return; };
        s.trigger_haptic(nsh_core::Haptic::Selection);
        s.lightbox_zoom.set(Default::default());
        s.lightbox_rotation_deg.set(0);
        if s.is_live_connected_untracked() {
            crate::live_api::resolve_file_media_url_priority(s, att.id, "original", &att.mime, true);
            for adj in [index.checked_sub(1), Some(index + 1)].into_iter().flatten() {
                if let Some(n) = gallery.get(adj) {
                    crate::live_api::resolve_file_media_url(s, n.id, "original", &n.mime);
                }
            }
        }
        s.overlay.set(Some(ActiveOverlay::ImageLightbox {
            file_id: Some(att.id),
            title: display_attachment_name(&att.name).to_string(),
            url: None,
            size_bytes: att.size_bytes,
            width: att.width,
            height: att.height,
            gallery,
            index,
            origin: resolve_preview_origin(s, origin),
        }));
    };
    fn open_media_overlay(s: ClientStore, att: &AttachmentItem, video: bool, origin: Option<crate::state::PreviewOrigin>) => {
        if !video {
            open_image_lightbox(s, vec![att.clone()], 0, origin);
            return;
        }
        s.trigger_haptic(nsh_core::Haptic::Selection);
        if s.is_live_connected_untracked() {
            crate::live_api::resolve_file_media_url_priority(s, att.id, "original", &att.mime, true);
        }
        s.overlay.set(Some(ActiveOverlay::VideoPlayer {
            file_id: Some(att.id),
            title: display_attachment_name(&att.name).to_string(),
            url: None,
            size_bytes: att.size_bytes,
            origin: resolve_preview_origin(s, origin),
        }));
    };
    fn single_hero_image_frame(att: &AttachmentItem, touch: bool) -> (f32, f32, ResizeMode, bool) => {
        let max_w = [360.0_f32, 300.0][touch as usize];
        let max_h = [270.0_f32, 240.0][touch as usize];
        let is_long = att.is_long_image();
        if let Some(raw_ratio) = att.natural_aspect_ratio() {
            let ratio = if is_long { 0.72 } else { raw_ratio.clamp(0.46, 2.4) };
            let mut w = max_w;
            let mut h = w / ratio;
            if h > max_h {
                h = max_h;
                w = h * ratio;
            }
            (w.clamp(112.0, max_w), h.clamp(88.0, max_h), ResizeMode::Cover, is_long)
        } else {
            ([280.0, 260.0][touch as usize], [200.0, 184.0][touch as usize], ResizeMode::Contain, false)
        }
    };
    #[allow(clippy::too_many_arguments)]
    fn render_image_tile(
        s: ClientStore,
        att: &AttachmentItem,
        gallery_ctx: (Vec<AttachmentItem>, usize),
        origin: Option<crate::state::PreviewOrigin>,
        h_pt: f32,
        touch: bool,
        hero: bool,
        more: usize,
        enable_shared_bounds: bool,
    ) -> View => {
        let (gallery, gallery_index) = gallery_ctx;
        let (fid, nm, hov) = (att.id, display_attachment_name(&att.name).to_string(), signal(false));
        let att_size = att.size_bytes;
        let (tile_w, tile_h, fit_mode, show_long) = if hero {
            let (w, h, fit, long) = single_hero_image_frame(att, touch);
            (Some(w), h, fit, long && more == 0)
        } else {
            (None, h_pt, ResizeMode::Cover, false)
        };
        let att_mime = att.mime.clone();
        let att_mime_err = att.mime.clone();
        let att_mime_retry = att.mime.clone();
        let img_failed = signal(false);
        let auto_retried = stored(false);
        // Strict quality hierarchy: Original (when already cached in RAM) > Retina Thumbnail > ThumbHash.
        // Never downgrade Original -> Thumbnail, and keep the native `Image` node mounted across
        // source upgrades (`ThumbHash -> Thumbnail -> Original`) by binding `ImageSrc` reactively
        // instead of recreating the `Image` inside `dynamic(...)`. Under NSH 0.11+, `shared_bounds`
        // with `SharedResize::Layout` and `shared_scope("lightbox")` transitions layout cleanly into
        // the fullscreen Lightbox without stretched or clipped return jumps.
        let m_src = computed(move || {
            let resolved = s
                .resolved_file_urls
                .watch((fid, MediaVariant::Original))
                .or_else(|| s.resolved_file_urls.watch((fid, MediaVariant::Thumbnail)));
            if resolved.is_none() && s.is_live_connected_untracked() {
                crate::live_api::resolve_file_media_url(s, fid, "thumbnail", &att_mime);
            }
            resolved
                .map(ImageSrc::from)
                .or_else(|| s.thumbhash_srcs.watch(fid))
        });
        let has_src = computed(move || m_src.with(Option::is_some));
        let surf = dynamic(move || {
            let rm = s.viewport.get_untracked().reduce_motion;
            if img_failed.get() {
                let retry_mime = att_mime_retry.clone();
                ui_pressable(&format!("att-img-retry-{fid}"), move || {
                    img_failed.set(false);
                    auto_retried.replace(false);
                    s.evict_resolved_file_url(fid, None);
                    crate::live_api::resolve_file_media_url_priority(
                        s,
                        fid,
                        "original",
                        &retry_mime,
                        true,
                    );
                })
                .key("att-img-error")
                .w_full()
                .h(px(tile_h))
                .px(px(10.0))
                .bg(P::paper2())
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(tide_icon(I::RefreshCw, 20.0, P::ink3()))
                .child(
                    ui_txt(s.t("mediaImageFailedRetry"), 11.0, FontWeight::MEDIUM, P::ink3())
                        .truncate(),
                )
            } else if has_src.get() {
                let err_mime = att_mime_err.clone();
                let mut loaded = view().key("att-img-loaded").test_id(&format!("att-img-surface-{fid}")).w_full().h(px(tile_h));
                if !rm && enable_shared_bounds {
                    loaded = loaded
                        .shared_bounds(Some(std::sync::Arc::<str>::from(format!(
                            "lightbox-img-{fid}"
                        ))))
                        .shared_scope(Some(std::sync::Arc::<str>::from("lightbox")))
                        .shared_resize(nsh_core::SharedResize::Layout);
                }
                let loaded = loaded
                    .child(
                        image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                            .w_full()
                            .h(px(tile_h))
                            .object_fit(fit_mode)
                            .on_error(move |_: &str| {
                                // Only escalate on real resolved URL errors (never transient empty strings).
                                let has_resolved = s
                                    .resolved_file_urls
                                    .get_untracked(&(fid, MediaVariant::Original))
                                    .is_some()
                                    || s.resolved_file_urls
                                        .get_untracked(&(fid, MediaVariant::Thumbnail))
                                        .is_some();
                                if !has_resolved {
                                    return;
                                }
                                let already = auto_retried.with(|r| {
                                    let prev = *r;
                                    *r = true;
                                    prev
                                });
                                s.evict_resolved_file_url(fid, None);
                                if !already && s.is_live_connected_untracked() {
                                    crate::live_api::resolve_file_media_url_priority(
                                        s,
                                        fid,
                                        "original",
                                        &err_mime,
                                        true,
                                    );
                                } else {
                                    img_failed.set(true);
                                }
                            }),
                    );
                enter_surface_fade(loaded, rm)
            } else {
                let ph = view().key("att-img-placeholder").w_full().h(px(tile_h)).bg(P::paper2()).items_center().justify_center().gap(px(6.0))
                    .child(tide_icon(I::Image, 24.0, P::ink3()));
                if s.is_live_connected_untracked() {
                    skeleton_pulse(ph, rm)
                } else {
                    ph
                }
            }
        });
        let tile_ref = element_ref();
        let ctx_pos: Signal<Option<Point<Points>>> = signal(None);
        let prewarm_gen: Stored<u64> = stored(0);
        let tile_owner = Owner::current();
        let prewarm_mime = att.mime.clone();
        let ctx_mime = att.mime.clone();
        let gallery_press = gallery.clone();
        let is_spoiler_img = is_spoiler_attachment_name(&att.name);
        let spoiler_key = format!("att-spoiler:{fid}");
        let spoiler_key_press = spoiler_key.clone();
        let spoiler_key_veil = spoiler_key.clone();
        let mut card = ui_pressable(&format!("att-img-{fid}"), move || {
            if is_spoiler_img
                && !s
                    .revealed_spoiler_ids
                    .with_untracked(|set| set.contains(&spoiler_key_press))
            {
                s.toggle_spoiler_revealed(spoiler_key_press.clone());
                return;
            }
            open_image_lightbox(s, gallery_press.clone(), gallery_index, origin);
        })
            .element_ref(&tile_ref)
            .relative().rounded(px(10.0)).bg(P::paper2()).border_1().border_color(P::line())
            .hover(|st| st.border_color(P::line_strong())).overflow_hidden()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !touch {
                    hov.set(true);
                    // Like Telegram/WeChat Desktop: after a brief 180ms hover dwell on an inline
                    // image, pre-warm its Original variant so right-click Copy Image or opening
                    // the Lightbox is instantaneous without wasting bandwidth while scrolling past.
                    if s.is_live_connected_untracked()
                        && att_size <= 16 * 1024 * 1024
                        && s.resolved_file_urls
                            .get_untracked(&(fid, MediaVariant::Original))
                            .is_none()
                    {
                        let g = prewarm_gen.with(|c| {
                            *c = c.wrapping_add(1);
                            *c
                        });
                        let pm = prewarm_mime.clone();
                        tile_owner.run(|| {
                            drop(nsh_core::prelude::spawn(async move {
                                nsh_core::prelude::timer(std::time::Duration::from_millis(180)).await;
                                if prewarm_gen.try_with(|c| *c == g) == Some(true)
                                    && hov.try_get() == Some(true)
                                    && s.is_live_connected_untracked()
                                    && s.resolved_file_urls
                                        .get_untracked(&(fid, MediaVariant::Original))
                                        .is_none()
                                {
                                    crate::live_api::resolve_file_media_url_priority(
                                        s, fid, "original", &pm, false,
                                    );
                                }
                            }));
                        });
                    }
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                prewarm_gen.with(|c| *c = c.wrapping_add(1));
                hov.set(false);
            })
            .child(surf)
            .child(when(
                move || {
                    is_spoiler_img
                        && !s
                            .revealed_spoiler_ids
                            .with(|set| set.contains(&spoiler_key_veil))
                },
                move || {
                    view()
                        .test_id(&format!("att-img-spoiler-veil-{fid}"))
                        .absolute()
                        .inset_0()
                        .bg(P::media_scrim_top())
                        .backdrop_blur(px(22.0))
                        .items_center()
                        .justify_center()
                        .child(
                            view()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(R::FULL))
                                .bg(P::obsidian_sheet_bg())
                                .border_1()
                                .border_color(P::lightbox_border_strong())
                                .child(
                                    ui_row(6.0)
                                        .items_center()
                                        .child(tide_icon(I::EyeOff, 13.0, P::lightbox_ink()))
                                        .child(ui_txt(
                                            s.tr("mediaSpoilerRevealPill"),
                                            11.0,
                                            FontWeight::SEMIBOLD,
                                            P::lightbox_ink(),
                                        )),
                                ),
                        )
                },
            ));
        if !touch {
            static NEXT_IMG_CTX_INSTANCE_ID: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let ctx_open_key =
                NEXT_IMG_CTX_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let gallery_ctx_menu = gallery.clone();
            let nm_ctx = nm.clone();
            let mm_ctx = att.mime.clone();
            card = card
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    // Immediately high-priority pre-warm Original on right-click (strictly within
                    // the 16 MiB media fetch/cache cap) so by the time the user clicks "Copy image",
                    // it is already resident in RAM/disk cache.
                    const IMAGE_PREWARM_MAX_BYTES: u64 = 16 * 1024 * 1024;
                    if s.is_live_connected_untracked()
                        && att_size <= IMAGE_PREWARM_MAX_BYTES
                        && s.resolved_file_urls
                            .get_untracked(&(fid, MediaVariant::Original))
                            .is_none()
                    {
                        crate::live_api::resolve_file_media_url_priority(
                            s, fid, "original", &ctx_mime, true,
                        );
                    }
                    let pt = (ev.pointer_type.is_some()
                        && (ev.page_position.x.0 > 0.0 || ev.page_position.y.0 > 0.0))
                    .then_some(ev.page_position);
                    ctx_pos.set(pt);
                    batch(|| {
                        s.dismiss_anchored_reaction_picker();
                        s.dismiss_link_context_menu();
                        s.context_menu_message_id.set(None);
                        s.hover_menu_open.set(false);
                        s.image_context_menu_key.set(Some(ctx_open_key));
                    });
                })
                .child(when(
                    move || s.image_context_menu_key.get() == Some(ctx_open_key),
                    move || {
                        let close = move || {
                            if s.image_context_menu_key.get_untracked() == Some(ctx_open_key) {
                                s.image_context_menu_key.set(None);
                            }
                        };
                        let nm_sv = nm_ctx.clone();
                        let mm_sv = mm_ctx.clone();
                        let gal_vw = gallery_ctx_menu.clone();
                        let img_rows = vec![
                            ContextMenuRow::action(
                                "img-ctx-copy",
                                I::Copy,
                                s.tr("mediaCopyImageAction"),
                                move || {
                                    close();
                                    crate::live_api_ext::copy_image_to_clipboard(s, Some(fid), None);
                                },
                            ),
                            ContextMenuRow::action(
                                "img-ctx-save",
                                I::Download,
                                s.tr("mediaSaveImageDesktopAction"),
                                move || {
                                    close();
                                    crate::live_api_ext::save_file_to_device(
                                        s,
                                        fid,
                                        (!nm_sv.trim().is_empty()).then_some(nm_sv.clone()),
                                        (!mm_sv.trim().is_empty()).then_some(mm_sv.clone()),
                                    );
                                },
                            ),
                            ContextMenuRow::action(
                                "img-ctx-view",
                                I::Maximize2,
                                s.tr("mediaViewFullImageAction"),
                                move || {
                                    close();
                                    open_image_lightbox(s, gal_vw.clone(), gallery_index, origin);
                                },
                            ),
                        ];
                        let mut spec =
                            ContextMenuSpec::new(format!("image-context-menu-{fid}"), 224.0)
                                .group(ContextMenuGroup::unnamed(img_rows));

                        if let Some(orig) = origin {
                            let found_msg = resolve_origin_message(s, orig.message_id);
                            if let Some(msg) = found_msg
                                && !msg.pending_outbox
                            {
                                let mid = msg.id;
                                let is_sav = s.saved_ids.with_untracked(|ids| ids.contains(&mid));
                                let can_mod = crate::message_stream::can_modify_message(s, &msg);
                                let mut msg_rows = Vec::with_capacity(3);
                                if msg.parent_id.is_none() {
                                    let qm = msg.clone();
                                    msg_rows.push(ContextMenuRow::action(
                                        "img-ctx-quote",
                                        I::Reply,
                                        s.tr("nshCtxQuote"),
                                        move || {
                                            close();
                                            let _ = s.set_reply_target(&qm);
                                        },
                                    ));
                                }
                                let thread_target = orig
                                    .parent_id
                                    .map(|pid| resolve_origin_message_id(s, pid))
                                    .unwrap_or(mid);
                                msg_rows.push(ContextMenuRow::action(
                                    "img-ctx-thread",
                                    I::Threads,
                                    s.tr("nshCtxThread"),
                                    move || {
                                        close();
                                        s.open_thread(thread_target);
                                    },
                                ));
                                msg_rows.push(ContextMenuRow::action(
                                    "img-ctx-save-msg",
                                    I::Saved,
                                    s.tr(if is_sav { "nshCtxUnsave" } else { "nshCtxSave" }),
                                    move || {
                                        close();
                                        s.toggle_saved(mid);
                                    },
                                ));
                                spec = spec.group(ContextMenuGroup::unnamed(msg_rows));
                                if can_mod {
                                    spec = spec.group(ContextMenuGroup::unnamed(vec![
                                        ContextMenuRow::danger(
                                            "img-ctx-delete",
                                            I::Trash,
                                            s.tr("nshCtxDelete"),
                                            move || {
                                                close();
                                                s.overlay.set(Some(
                                                    ActiveOverlay::ConfirmDeleteMessage(mid),
                                                ));
                                            },
                                        ),
                                    ]));
                                }
                            }
                        }

                        let card = oarchat_context_menu_card(
                            spec,
                            s.viewport.get_untracked().reduce_motion,
                            false,
                        );
                        let ov = if let Some(pt) = ctx_pos.get_untracked() {
                            overlay()
                                .anchor_point(move || pt)
                                .placement(Placement::Bottom)
                                .align(Align::Start)
                                .offset(Points(2.0))
                        } else {
                            overlay()
                                .anchor(&tile_ref)
                                .placement(Placement::Bottom)
                                .align(Align::Start)
                                .offset(Points(4.0))
                        };
                        ov.margin(Points(8.0))
                            .on_press_outside(move |_: &Point<Points>| close())
                            .on_cancel(move |_: &()| {
                                s.mark_escape_consumed();
                                close();
                            })
                            .child(card)
                    },
                ));
        }
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            card = card.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        if !touch && !nm.is_empty() {
            let tip_nm = nm.clone();
            card = card.tooltip(oarchat_tooltip(move || SharedString::from(tip_nm.clone())));
        }
        card = if let Some(w) = tile_w {
            card.w(px(w)).max_w(relative(1.0))
        } else {
            card.flex_1().min_w(px(0.0))
        };
        if show_long {
            card = card.child(
                view()
                    .test_id(&format!("att-long-image-badge-{fid}"))
                    .absolute()
                    .right(px(7.0))
                    .bottom(px(7.0))
                    .px(px(6.5))
                    .py(px(2.5))
                    .rounded(px(5.5))
                    .bg(P::media_badge_bg())
                    .child(
                        ui_txt(s.t("mediaLongImageBadge"), 11.0, FontWeight::BOLD, P::lightbox_ink())
                            .line_height(px(11.5)),
                    ),
            );
        }
        if !touch && more == 0 {
            card = card.child(when(move || hov.get(), move || {
                ui_pressable(&format!("att-img-download-{fid}"), move || crate::live_api_ext::open_file_download(s, fid))
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .bg(P::media_badge_bg())
                    .hover(|st| st.bg(P::lightbox_chrome_hover()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("attachmentDownloadImageTooltip"))))
                    .child(tide_icon(I::Download, 13.5, P::lightbox_ink()))
            }));
        }
        if more > 0 {
            card = card.child(view().absolute().inset_0().bg(P::backdrop()).items_center().justify_center()
                .child(ui_txt(format!("+{more}"), 20.0, FontWeight::BOLD, P::lightbox_ink())));
        }
        card
    };
    fn render_image_gallery(s: ClientStore, imgs: &[&AttachmentItem], touch: bool, origin: Option<crate::state::PreviewOrigin>, enable_shared_bounds: bool) -> View => {
        let t = touch as usize;
        let full_gallery: Vec<AttachmentItem> = imgs.iter().map(|a| (*a).clone()).collect();
        if imgs.len() == 1 {
            return render_image_tile(s, imgs[0], (full_gallery, 0), origin, [196.0, 184.0][t], touch, true, 0, enable_shared_bounds);
        }
        let vis_n = if touch && imgs.len() > 4 { 4 } else { imgs.len() };
        let (more, cols) = (imgs.len().saturating_sub(vis_n), match vis_n { 2 | 4 => 2, 3 if touch => 2, _ => 3 });
        let th = if vis_n == 2 { [164.0, 138.0][t] } else { [136.0, 122.0][t] };
        let mut g = ui_col(5.0).test_id("att-image-gallery").w_full().max_w(px([440.0, 400.0][t]));
        if touch && vis_n == 3 {
            return g.child(render_image_tile(s, imgs[0], (full_gallery.clone(), 0), origin, 156.0, true, false, 0, enable_shared_bounds))
                .child(view().w_full().flex_row().gap(px(5.0))
                    .child(render_image_tile(s, imgs[1], (full_gallery.clone(), 1), origin, 118.0, true, false, 0, enable_shared_bounds))
                    .child(render_image_tile(s, imgs[2], (full_gallery, 2), origin, 118.0, true, false, 0, enable_shared_bounds)));
        }
        for (ri, ch) in imgs[..vis_n].chunks(cols).enumerate() {
            let row = ch.iter().enumerate().fold(view().w_full().flex_row().gap(px(5.0)), |r, (ci, att)| {
                let gidx = ri * cols + ci;
                r.child(render_image_tile(s, att, (full_gallery.clone(), gidx), origin, th, touch, false, if gidx + 1 == vis_n { more } else { 0 }, enable_shared_bounds))
            });
            g = g.child(row);
        }
        g
    };
    fn render_video_card(s: ClientStore, att: &AttachmentItem, touch: bool, origin: Option<crate::state::PreviewOrigin>) -> View => {
        let (t, fid, att_op, badge) = (touch as usize, att.id, att.clone(), file_badge_style(&att.name, &att.mime));
        let chip_txt = if att.size_bytes > 0 {
            format!("{} · {}", badge.short_label, format_file_size(att.size_bytes))
        } else {
            badge.short_label.clone()
        };
        let eff_mime = effective_video_mime(&att.name, &att.mime).to_string();
        let natural_static = att.natural_aspect_ratio();
        let frame_dims = computed(move || {
            let live_aspect = s
                .resolved_media_dimensions
                .watch(fid)
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| w as f32 / h as f32);
            let aspect = live_aspect
                .or(natural_static)
                .unwrap_or(16.0 / 9.0)
                .clamp(0.56, 1.95);
            let (max_w, max_h) = ([360.0_f32, 292.0][t], [300.0_f32, 280.0][t]);
            let (min_w, min_h) = ([156.0_f32, 150.0][t], [124.0_f32, 120.0][t]);
            let mut w = max_w;
            let mut h = w / aspect;
            if h > max_h {
                h = max_h;
                w = h * aspect;
            }
            (w.clamp(min_w, max_w), h.clamp(min_h, max_h))
        });
        let eff_mime_src = eff_mime.clone();
        let poster_src = computed(move || {
            let resolved = s.resolved_file_urls.watch((fid, MediaVariant::Thumbnail));
            if resolved.is_none() && s.is_live_connected_untracked() {
                crate::live_api::resolve_file_media_url(s, fid, "thumbnail", &eff_mime_src);
            }
            resolved
                .map(ImageSrc::from)
                .or_else(|| s.thumbhash_srcs.watch(fid))
        });
        let has_poster = computed(move || poster_src.with(Option::is_some));
        let poster_settled = computed(move || s.video_poster_settled.watch(fid).unwrap_or(false));
        let backdrop = dynamic(move || {
            let rm = s.viewport.get_untracked().reduce_motion;
            if has_poster.get() {
                let loaded = view()
                    .key("att-vid-poster-loaded")
                    .test_id(&format!("att-video-poster-{fid}"))
                    .size_full()
                    .child(
                        image(move || poster_src.get().unwrap_or_else(|| ImageSrc::from("")))
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Cover),
                    );
                enter_surface_fade(loaded, rm).into_element()
            } else if s.is_live_connected_untracked() && !poster_settled.get() {
                let ph = view()
                    .key("att-vid-poster-loading")
                    .size_full()
                    .bg(P::video_poster_bg());
                skeleton_pulse(ph, rm).into_element()
            } else {
                view()
                    .key("att-vid-poster-fallback")
                    .size_full()
                    .bg(P::video_poster_bg())
                    .child(
                        view()
                            .size_full()
                            .bg_radial()
                            .gradient_from(P::video_poster_fallback_glow())
                            .gradient_to(P::transparent()),
                    )
                    .into_element()
            }
        });
        let hov = signal(false);
        let dur = move || M::duration(M::MICRO_MS, s.reduce_motion_memo.get());
        let play_sz = [52.0_f32, 50.0][t];
        let play = view()
            .w(px(play_sz))
            .h(px(play_sz))
            .rounded(px(R::FULL))
            .bg(move || {
                if !touch && hov.get() {
                    P::media_play_circle_hover_bg()
                } else {
                    P::media_play_circle_bg()
                }
            })
            .backdrop_blur(px(12.0))
            .border(px(1.2))
            .border_color(P::media_play_circle_border())
            .scale(move || if !touch && hov.get() { 1.06_f32 } else { 1.0_f32 })
            .transition()
            .duration(dur)
            .ease_bezier(
                M::EASE_OUT_CUBIC[0],
                M::EASE_OUT_CUBIC[1],
                M::EASE_OUT_CUBIC[2],
                M::EASE_OUT_CUBIC[3],
            )
            .items_center()
            .justify_center()
            .pl(px(2.5))
            .child(tide_icon(I::Play, [21.0, 20.0][t], P::lightbox_ink()));
        let dl_btn = if touch {
            let visual = view()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::SM))
                .bg(P::media_badge_bg())
                .backdrop_blur(px(8.0))
                .border_1()
                .border_color(P::lightbox_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Download, 15.0, P::lightbox_ink()));
            ui_pressable(&format!("download-attachment-{fid}"), move || {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                crate::live_api_ext::open_file_download(s, fid);
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .items_center()
            .justify_center()
            .active(|st| st.opacity(0.78))
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("download"))))
            .child(visual)
        } else {
            ui_pressable(&format!("download-attachment-{fid}"), move || {
                crate::live_api_ext::open_file_download(s, fid);
            })
            .flex_shrink_0()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(R::SM))
            .bg(P::media_badge_bg())
            .backdrop_blur(px(8.0))
            .border_1()
            .border_color(P::lightbox_border())
            .hover(|st| st.bg(P::lightbox_chrome_hover()))
            .active(|st| st.opacity(0.82))
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("download"))))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Download, 13.5, P::lightbox_ink()))
        };
        let top_scrim = view()
            .pointer_events(PointerEvents::None)
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .h(px(50.0))
            .bg_linear_to_b()
            .gradient_from(P::media_scrim_top())
            .gradient_to(P::transparent());
        let bottom_scrim = view()
            .pointer_events(PointerEvents::None)
            .absolute()
            .bottom(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .h(px(42.0))
            .bg_linear_to_t()
            .gradient_from(P::media_scrim_bottom())
            .gradient_to(P::transparent());
        let display_vid_name = display_attachment_name(&att.name).to_string();
        let top_bar = ui_row(8.0)
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .right(px(0.0))
            .pl(px(10.0))
            .pr(px([7.0, 2.0][t]))
            .pt(px([7.0, 2.0][t]))
            .items_center()
            .justify_between()
            .child(
                ui_txt(display_vid_name.clone(), 12.0, FontWeight::MEDIUM, P::lightbox_ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(dl_btn);
        let pill = view()
            .pointer_events(PointerEvents::None)
            .absolute()
            .left(px(9.0))
            .bottom(px(9.0))
            .px(px(7.5))
            .py(px(3.0))
            .rounded(px(R::XS))
            .bg(P::media_badge_bg())
            .backdrop_blur(px(8.0))
            .border_1()
            .border_color(P::lightbox_border())
            .child(
                ui_txt(chip_txt, 11.0, FontWeight::MEDIUM, P::lightbox_ink_soft())
                    .tabular_nums()
                    .line_height(px(13.0)),
            );
        let is_spoiler_vid = is_spoiler_attachment_name(&att.name);
        let vid_spoiler_key = format!("att-spoiler:{fid}");
        let vid_spoiler_key_play = vid_spoiler_key.clone();
        let vid_spoiler_key_veil = vid_spoiler_key.clone();
        let vid_spoiler_key_tap = vid_spoiler_key.clone();
        let att_play = att_op.clone();
        let mut play_hit = ui_pressable("", move || {
            if is_spoiler_vid
                && !s
                    .revealed_spoiler_ids
                    .with_untracked(|set| set.contains(&vid_spoiler_key_play))
            {
                s.toggle_spoiler_revealed(vid_spoiler_key_play.clone());
                return;
            }
            open_media_overlay(s, &att_play, true, origin);
        })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(play);
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            play_hit = play_hit.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        let card_ref = element_ref();
        let ctx_pos: Signal<Option<Point<Points>>> = signal(None);
        let mut vid_card = view()
            .element_ref(&card_ref)
            .test_id(&format!("att-video-{fid}"))
            .relative()
            .w(move || px(frame_dims.get().0))
            .max_w(relative(1.0))
            .h(move || px(frame_dims.get().1))
            .rounded(px(R::MD))
            .bg(P::video_poster_bg())
            .border_1()
            .border_color(P::line())
            .hover(|st| st.border_color(P::line_strong()))
            .overflow_hidden()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !touch {
                    hov.set(true);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
            .child(backdrop)
            .child(top_scrim)
            .child(bottom_scrim)
            .child(play_hit)
            .child(top_bar)
            .child(pill)
            .child(when(
                move || {
                    is_spoiler_vid
                        && !s
                            .revealed_spoiler_ids
                            .with(|set| set.contains(&vid_spoiler_key_veil))
                },
                move || {
                    let reveal_k = vid_spoiler_key_tap.clone();
                    let mut veil = ui_pressable(&format!("att-video-spoiler-veil-{fid}"), move || {
                        s.toggle_spoiler_revealed(reveal_k.clone());
                    })
                    .absolute()
                    .inset_0()
                    .bg(P::media_scrim_top())
                    .backdrop_blur(px(22.0))
                    .items_center()
                    .justify_center()
                    .child(
                        view()
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::obsidian_sheet_bg())
                            .border_1()
                            .border_color(P::lightbox_border_strong())
                            .child(
                                ui_row(6.0)
                                    .items_center()
                                    .child(tide_icon(I::EyeOff, 13.0, P::lightbox_ink()))
                                    .child(ui_txt(
                                        s.tr("mediaSpoilerRevealPill"),
                                        11.0,
                                        FontWeight::SEMIBOLD,
                                        P::lightbox_ink(),
                                    )),
                            ),
                    );
                    if touch && let Some(orig) = origin {
                        let msg_id = orig.message_id;
                        veil = veil.on_long_press(move |_: &()| {
                            let resolved_id = resolve_origin_message_id(s, msg_id);
                            dismiss_keyboard();
                            s.trigger_haptic(nsh_core::Haptic::Impact(
                                nsh_core::HapticImpact::Medium,
                            ));
                            s.overlay
                                .set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
                        });
                    }
                    veil
                },
            ));
        if !touch {
            static NEXT_VID_CTX_INSTANCE_ID: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1u64 << 62);
            let ctx_open_key =
                NEXT_VID_CTX_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let att_ctx_play = att_op.clone();
            let nm_ctx = display_vid_name;
            let mm_ctx = eff_mime;
            if !nm_ctx.is_empty() {
                let tip_nm = nm_ctx.clone();
                vid_card = vid_card.tooltip(oarchat_tooltip(move || SharedString::from(tip_nm.clone())));
            }
            vid_card = vid_card
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    let pt = (ev.pointer_type.is_some()
                        && (ev.page_position.x.0 > 0.0 || ev.page_position.y.0 > 0.0))
                    .then_some(ev.page_position);
                    ctx_pos.set(pt);
                    batch(|| {
                        s.dismiss_anchored_reaction_picker();
                        s.dismiss_link_context_menu();
                        s.context_menu_message_id.set(None);
                        s.hover_menu_open.set(false);
                        s.image_context_menu_key.set(Some(ctx_open_key));
                    });
                })
                .child(when(
                    move || s.image_context_menu_key.get() == Some(ctx_open_key),
                    move || {
                        let close = move || {
                            if s.image_context_menu_key.get_untracked() == Some(ctx_open_key) {
                                s.image_context_menu_key.set(None);
                            }
                        };
                        let att_p = att_ctx_play.clone();
                        let nm_sv = nm_ctx.clone();
                        let mm_sv = mm_ctx.clone();
                        let vid_rows = vec![
                            ContextMenuRow::action(
                                "vid-ctx-play",
                                I::Play,
                                s.tr("mediaPlayVideoAction"),
                                move || {
                                    close();
                                    open_media_overlay(s, &att_p, true, origin);
                                },
                            ),
                            ContextMenuRow::action(
                                "vid-ctx-save",
                                I::Download,
                                s.tr("mediaSaveVideoDesktopAction"),
                                move || {
                                    close();
                                    crate::live_api_ext::save_file_to_device(
                                        s,
                                        fid,
                                        (!nm_sv.trim().is_empty()).then_some(nm_sv.clone()),
                                        (!mm_sv.trim().is_empty()).then_some(mm_sv.clone()),
                                    );
                                },
                            ),
                        ];
                        let mut spec =
                            ContextMenuSpec::new(format!("video-context-menu-{fid}"), 224.0)
                                .group(ContextMenuGroup::unnamed(vid_rows));
                        if let Some(orig) = origin {
                            let found_msg = resolve_origin_message(s, orig.message_id);
                            if let Some(msg) = found_msg
                                && !msg.pending_outbox
                            {
                                let mid = msg.id;
                                let is_sav = s.saved_ids.with_untracked(|ids| ids.contains(&mid));
                                let can_mod = crate::message_stream::can_modify_message(s, &msg);
                                let mut msg_rows = Vec::with_capacity(3);
                                if msg.parent_id.is_none() {
                                    let qm = msg.clone();
                                    msg_rows.push(ContextMenuRow::action(
                                        "vid-ctx-quote",
                                        I::Reply,
                                        s.tr("nshCtxQuote"),
                                        move || {
                                            close();
                                            let _ = s.set_reply_target(&qm);
                                        },
                                    ));
                                }
                                let thread_target = orig
                                    .parent_id
                                    .map(|pid| resolve_origin_message_id(s, pid))
                                    .unwrap_or(mid);
                                msg_rows.push(ContextMenuRow::action(
                                    "vid-ctx-thread",
                                    I::Threads,
                                    s.tr("nshCtxThread"),
                                    move || {
                                        close();
                                        s.open_thread(thread_target);
                                    },
                                ));
                                msg_rows.push(ContextMenuRow::action(
                                    "vid-ctx-save-msg",
                                    I::Saved,
                                    s.tr(if is_sav { "nshCtxUnsave" } else { "nshCtxSave" }),
                                    move || {
                                        close();
                                        s.toggle_saved(mid);
                                    },
                                ));
                                spec = spec.group(ContextMenuGroup::unnamed(msg_rows));
                                if can_mod {
                                    spec = spec.group(ContextMenuGroup::unnamed(vec![
                                        ContextMenuRow::danger(
                                            "vid-ctx-delete",
                                            I::Trash,
                                            s.tr("nshCtxDelete"),
                                            move || {
                                                close();
                                                s.overlay.set(Some(
                                                    ActiveOverlay::ConfirmDeleteMessage(mid),
                                                ));
                                            },
                                        ),
                                    ]));
                                }
                            }
                        }
                        let card = oarchat_context_menu_card(
                            spec,
                            s.viewport.get_untracked().reduce_motion,
                            false,
                        );
                        let ov = if let Some(pt) = ctx_pos.get_untracked() {
                            overlay()
                                .anchor_point(move || pt)
                                .placement(Placement::Bottom)
                                .align(Align::Start)
                                .offset(Points(2.0))
                        } else {
                            overlay()
                                .anchor(&card_ref)
                                .placement(Placement::Bottom)
                                .align(Align::Start)
                                .offset(Points(4.0))
                        };
                        ov.margin(Points(8.0))
                            .on_press_outside(move |_: &Point<Points>| close())
                            .on_cancel(move |_: &()| {
                                s.mark_escape_consumed();
                                close();
                            })
                            .child(card)
                    },
                ));
        }
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            vid_card = vid_card.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        vid_card
    };
    fn render_audio_card(s: ClientStore, att: &AttachmentItem, touch: bool, origin: Option<crate::state::PreviewOrigin>) -> View => {
        const WAVE: [f32; 16] = [6.0, 12.0, 9.0, 16.0, 11.0, 7.0, 15.0, 13.0, 8.0, 14.0, 10.0, 6.0, 11.0, 8.0, 13.0, 7.0];
        let (t, fid, att_op, badge) = (touch as usize, att.id, att.clone(), file_badge_style(&att.name, &att.mime));
        let meta = if att.size_bytes > 0 {
            format!("{} · {}", badge.short_label, format_file_size(att.size_bytes))
        } else {
            badge.short_label.clone()
        };
        let wf = WAVE.into_iter().enumerate().fold(ui_row(2.5).h(px(16.0)), |r, (i, h)| {
            r.child(view().w(px(2.5)).h(px(h)).rounded(px(R::FULL)).bg([P::line_strong(), P::quote_accent_bar()][(i < 5) as usize]))
        });
        let play_circle = view()
            .w(px(36.0)).h(px(36.0)).rounded(px(R::FULL)).bg(P::ink())
            .items_center().justify_center().pl(px(1.5)).child(tide_icon(I::Play, 15.0, P::on_ink()));
        let mut pbtn = ui_pressable(&format!("att-audio-play-{fid}"), move || open_media_overlay(s, &att_op, true, origin)).flex_shrink_0()
            .w(px([36.0, 44.0][t])).h(px([36.0, 44.0][t])).items_center().justify_center().child(play_circle);
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            pbtn = pbtn.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        let info = ui_col(3.5).flex_1().min_w(px(0.0))
            .child(extension_preserving_filename(display_attachment_name(&att.name), [12.5, 13.0][t]))
            .child(ui_row(8.0).child(wf).child(text(meta).truncate().text_size(px(11.0)).tabular_nums().text_color(P::ink3())));
        let mut row = ui_row([10.0, 6.0][t]).test_id(&format!("att-audio-{fid}")).w_full().max_w(px([400.0, 440.0][t])).rounded(px(12.0))
            .bg(P::subtle()).border_1().border_color(P::line()).hover(|st| st.bg(P::paper2()).border_color(P::line_strong()))
            .pl(px([10.0, 6.0][t])).pr(px([8.0, 4.0][t])).py(px([9.0, 5.0][t])).child(pbtn).child(info).child(ghost_download_button(s, fid, touch));
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            row = row.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        row
    };
    fn doc_meta(s: ClientStore, att: &AttachmentItem, badge: &FileBadgeStyle, show_preview_hint: bool) -> String => {
        let mut p = Vec::new();
        if !badge.short_label.is_empty() { p.push(badge.short_label.clone()); }
        if att.size_bytes > 0 { p.push(format_file_size(att.size_bytes)); }
        if show_preview_hint && is_inline_previewable(&att.name, &att.mime, att.size_bytes) { p.push(s.tr("fileTapToPreview")); }
        p.join(" · ")
    };
    fn doc_tap_area(s: ClientStore, att: &AttachmentItem, touch: bool, mini: bool, btn_id: &str, origin: Option<crate::state::PreviewOrigin>) -> View => {
        let (t, att_op, badge) = (touch as usize, att.clone(), file_badge_style(&att.name, &att.mime));
        let meta = doc_meta(s, att, &badge, !mini);
        let py = if mini { 8.0 } else { [9.5, 8.5][t] };
        let mut area = ui_pressable(btn_id, move || open_file_preview_modal(s, &att_op, origin)).flex_1().min_w(px(0.0))
            .pl(px(11.0)).pr(px(4.0)).py(px(py)).flex_row().items_center().gap(px([11.0, 10.0][mini as usize]))
            .child(file_emblem_box(&badge, touch, mini))
            .child(ui_col([3.0, 2.0][mini as usize]).flex_1().min_w(px(0.0))
                .child(extension_preserving_filename(display_attachment_name(&att.name), [13.0, 13.5][t]))
                .child(text(meta).truncate().text_size(px(11.0)).tabular_nums().text_color(P::ink3())));
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            area = area.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        area
    };
    pub fn is_inline_snippet_card_attachment(name: &str, mime: &str, size_bytes: u64) -> bool => {
        if size_bytes > crate::file_preview::MAX_TEXT_PREVIEW_BYTES as u64 {
            return false;
        }
        matches!(
            crate::file_preview::classify_preview_format(name, mime),
            crate::file_preview::PreviewFormat::StructuredData
                | crate::file_preview::PreviewFormat::UnifiedDiff
                | crate::file_preview::PreviewFormat::Markdown
                | crate::file_preview::PreviewFormat::CodeOrText
        )
    };
    fn render_inline_snippet_card(
        s: ClientStore,
        att: &AttachmentItem,
        preview_text: &str,
        touch: bool,
        origin: Option<crate::state::PreviewOrigin>,
    ) -> View => {
        let fid = att.id;
        let badge = file_badge_style(&att.name, &att.mime);
        let att_open_hdr = att.clone();
        let att_open_body = att.clone();
        let copy_text = preview_text.to_string();
        let btn_h = [24.0, 36.0][touch as usize];
        let ext_lbl = if badge.short_label.is_empty() {
            "TXT".to_string()
        } else {
            badge.short_label.clone()
        };
        let ext_pill = view()
            .flex_shrink_0()
            .px(px(5.5))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(badge.bg)
            .child(
                text(ext_lbl)
                    .font_family(TideFontFamilies::MONO)
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(badge.fg),
            );
        let sz_lbl = (att.size_bytes > 0).then(|| format_file_size(att.size_bytes));
        let mut hdr_left = ui_row(7.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(ext_pill)
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(extension_preserving_filename(
                        display_attachment_name(&att.name),
                        [12.5, 13.0][touch as usize],
                    )),
            );
        if let Some(sz) = sz_lbl {
            hdr_left = hdr_left.child(
                text(sz)
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(P::ink3()),
            );
        }
        let copy_btn = ui_pressable(&format!("att-snippet-copy-{fid}"), move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            crate::live_api_ext::copy_full_snippet_attachment(s, fid, copy_text.clone());
        })
        .flex_shrink_0()
        .min_h(px(btn_h))
        .px(px(6.5))
        .rounded(px(R::XS))
        .bg(P::transparent())
        .hover(|st| st.bg(P::well()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("nshCodeCopy"))))
        .child(tide_icon(I::Copy, 11.5, P::ink2()));
        let preview_btn = ui_pressable(&format!("att-snippet-preview-{fid}"), move || {
            open_file_preview_modal(s, &att_open_hdr, origin);
        })
        .flex_shrink_0()
        .min_h(px(btn_h))
        .px(px(7.5))
        .rounded(px(R::XS))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|st| st.bg(P::well()).border_color(P::line_strong()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::Maximize2, 11.0, P::accent()))
        .child(ui_txt(
            s.t("snippetCardPreview"),
            11.0,
            FontWeight::SEMIBOLD,
            P::accent(),
        ));
        let hdr = ui_row(6.0)
            .w_full()
            .px(px(10.0))
            .py(px([6.5, 5.5][touch as usize]))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .items_center()
            .child(hdr_left)
            .child(
                ui_row(4.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(copy_btn)
                    .child(preview_btn)
                    .child(ghost_download_button(s, fid, touch)),
            );

        let mut lines_col = ui_col(1.5).w_full();
        for (idx, line) in preview_text.lines().take(5).enumerate() {
            let ln = format!("{:>2}", idx + 1);
            lines_col = lines_col.child(
                ui_row(10.0)
                    .w_full()
                    .items_start()
                    .child(
                        text(ln)
                            .flex_shrink_0()
                            .w(px(18.0))
                            .font_family(TideFontFamilies::MONO)
                            .tabular_nums()
                            .text_size(px(11.0))
                            .line_height(px(17.5))
                            .text_color(P::ink4()),
                    )
                    .child(
                        text(line.to_string())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .font_family(TideFontFamilies::MONO)
                            .text_size(px(11.5))
                            .line_height(px(17.5))
                            .text_color(P::ink2()),
                    ),
            );
        }
        let body = ui_pressable(&format!("att-snippet-body-{fid}"), move || {
            open_file_preview_modal(s, &att_open_body, origin);
        })
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .bg(P::subtle())
        .hover(|st| st.bg(P::paper2()))
        .flex_col()
        .child(lines_col);

        let mut card = ui_col(0.0)
            .test_id(&format!("att-snippet-card-{fid}"))
            .w_full()
            .max_w(px([520.0, 560.0][touch as usize]))
            .rounded(px(12.0))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(hdr)
            .child(body);
        if touch && let Some(orig) = origin {
            let msg_id = orig.message_id;
            card = card.on_long_press(move |_: &()| {
                let resolved_id = resolve_origin_message_id(s, msg_id);
                dismiss_keyboard();
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.overlay.set(Some(ActiveOverlay::MessageActionSheet(resolved_id)));
            });
        }
        card
    };
    fn render_document_card(s: ClientStore, att: &AttachmentItem, touch: bool, origin: Option<crate::state::PreviewOrigin>) -> View => {
        let fid = att.id;
        if is_inline_snippet_card_attachment(&att.name, &att.mime, att.size_bytes) {
            if s.is_live_connected_untracked() {
                crate::live_api_ext::fetch_inline_snippet_head(
                    s,
                    fid,
                    att.name.clone(),
                    att.mime.clone(),
                );
            }
            let att_c = att.clone();
            let preview_sig = computed(move || s.inline_snippet_previews.with(|m| m.get(&fid).cloned()));
            return view()
                .test_id(&format!("att-{fid}"))
                .w_full()
                .child(dynamic(move || {
                    if let Some(ref preview_txt) = preview_sig.get() {
                        render_inline_snippet_card(s, &att_c, preview_txt, touch, origin)
                            .key("att-doc-snippet")
                    } else {
                        ui_row(0.0)
                            .key("att-doc-compact")
                            .w_full()
                            .max_w(px([420.0, 560.0][touch as usize]))
                            .rounded(px(12.0))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .hover(|st| st.bg(P::paper2()).border_color(P::line_strong()))
                            .pr(px([8.0, 4.0][touch as usize]))
                            .child(doc_tap_area(s, &att_c, touch, false, "", origin))
                            .child(ghost_download_button(s, fid, touch))
                    }
                }));
        }
        ui_row(0.0).test_id(&format!("att-{}", att.id)).w_full().max_w(px([420.0, 560.0][touch as usize]))
            .rounded(px(12.0)).bg(P::subtle()).border_1().border_color(P::line())
            .hover(|st| st.bg(P::paper2()).border_color(P::line_strong())).pr(px([8.0, 4.0][touch as usize]))
            .child(doc_tap_area(s, att, touch, false, "", origin)).child(ghost_download_button(s, att.id, touch))
    };
    fn render_grouped_document_card(s: ClientStore, docs: &[&AttachmentItem], touch: bool, origin: Option<crate::state::PreviewOrigin>) -> View => {
        let fid0 = docs.first().map_or_else(Uuid::nil, |a| a.id);
        let mut c = view().test_id(&format!("grouped-doc-attachments-{fid0}")).w_full().max_w(px([420.0, 560.0][touch as usize]))
            .rounded(px(12.0)).bg(P::subtle()).border_1().border_color(P::line()).overflow_hidden().flex_col();
        for (i, att) in docs.iter().enumerate() {
            if i > 0 { c = c.child(ui_divider()); }
            let row = ui_row(0.0).test_id(&format!("grouped-doc-row-{}", att.id)).w_full()
                .bg(P::transparent()).hover(|st| st.bg(P::paper2())).pr(px([8.0, 4.0][touch as usize]))
                .child(doc_tap_area(s, att, touch, true, &format!("att-{}", att.id), origin))
                .child(ghost_download_button(s, att.id, touch));
            c = c.child(row);
        }
        c
    };
    pub fn render_message_attachments(s: ClientStore, attachments: &[AttachmentItem], is_touch: bool) -> View => {
        render_message_attachments_with_origin(s, attachments, is_touch, None)
    };
    pub fn render_message_attachments_with_origin(
        s: ClientStore,
        attachments: &[AttachmentItem],
        is_touch: bool,
        origin: Option<crate::state::PreviewOrigin>,
    ) -> View => {
        render_message_attachments_inner(s, attachments, is_touch, origin, true)
    };
    /// Renders message attachments inside secondary side panels (e.g. Thread panel) without
    /// registering `shared_bounds("lightbox-img-{fid}")` so concurrent main-stream tiles never
    /// collide on the same shared-element ID.
    pub fn render_message_attachments_in_panel(
        s: ClientStore,
        attachments: &[AttachmentItem],
        is_touch: bool,
        origin: Option<crate::state::PreviewOrigin>,
    ) -> View => {
        render_message_attachments_inner(s, attachments, is_touch, origin, false)
    };
    fn render_message_attachments_inner(
        s: ClientStore,
        attachments: &[AttachmentItem],
        is_touch: bool,
        origin: Option<crate::state::PreviewOrigin>,
        enable_shared_bounds: bool,
    ) -> View => {
        if attachments.is_empty() { return view(); }
        let (mut imgs, mut vids, mut auds, mut docs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for a in attachments {
            if is_raster_image_attachment(&a.name, &a.mime) { imgs.push(a); }
            else if is_video_attachment(&a.name, &a.mime) { vids.push(a); }
            else if is_audio_attachment(&a.name, &a.mime) { auds.push(a); }
            else { docs.push(a); }
        }
        let mut col = ui_col(8.0).w_full().mt(px(6.0));
        if !imgs.is_empty() { col = col.child(render_image_gallery(s, &imgs, is_touch, origin, enable_shared_bounds)); }
        for v in vids { col = col.child(render_video_card(s, v, is_touch, origin)); }
        for a in auds { col = col.child(render_audio_card(s, a, is_touch, origin)); }
        if docs.len() == 1 { col = col.child(render_document_card(s, docs[0], is_touch, origin)); }
        else if docs.len() > 1 { col = col.child(render_grouped_document_card(s, &docs, is_touch, origin)); }
        col
    };
    pub fn open_staged_attachment_preview(s: ClientStore, att: &AttachmentItem) => {
        if is_raster_image_attachment(&att.name, &att.mime) {
            open_media_overlay(s, att, false, None);
        } else if is_video_attachment(&att.name, &att.mime) || is_audio_attachment(&att.name, &att.mime) {
            open_media_overlay(s, att, true, None);
        } else {
            open_file_preview_modal(s, att, None);
        }
    };
    pub fn render_composer_attachment_chip(s: ClientStore, att: &AttachmentItem, compact: bool, touch: bool) -> View => {
        render_staged_attachment_tile(s, ComposerScope::Main, att, compact, touch, !touch, true)
    };
}

fn tray_corner_remove_btn(
    id: &str,
    s: ClientStore,
    tip_key: &'static str,
    touch: bool,
    ring_bg: AdaptiveColor,
    on_press: impl Fn() + 'static,
) -> View {
    if touch {
        let badge = view()
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(R::FULL))
            .bg(P::surface())
            .border(px(1.5))
            .border_color(ring_bg)
            .shadow_sm()
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 11.0, P::ink2()));
        return ui_pressable(id, on_press)
            .w(px(44.0))
            .h(px(44.0))
            .flex_col()
            .items_end()
            .justify_start()
            .pt(px(2.0))
            .pr(px(2.0))
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
            .child(badge);
    }
    let hov = signal(false);
    ui_pressable(id, on_press)
        .w(px(20.0))
        .h(px(20.0))
        .rounded(px(R::FULL))
        .bg(move || [P::surface(), P::red()][hov.get() as usize])
        .border(px(1.5))
        .border_color(move || [P::line_strong(), P::red()][hov.get() as usize])
        .shadow_sm()
        .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
        .child(tide_icon(I::Close, 10.5, move || {
            [P::ink2(), P::on_brand()][hov.get() as usize]
        }))
}

fn tray_inline_remove_btn(
    id: &str,
    s: ClientStore,
    tip_key: &'static str,
    on_press: impl Fn() + 'static,
) -> View {
    let hov = signal(false);
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(6.0))
        .bg(move || [P::transparent(), P::red_soft()][hov.get() as usize])
        .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
        .child(tide_icon(I::Close, 13.0, move || {
            [P::ink3(), P::red()][hov.get() as usize]
        }))
}

fn tray_inline_retry_btn(
    id: &str,
    s: ClientStore,
    touch: bool,
    can_retry: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let icon = if can_retry { I::RefreshCw } else { I::Upload };
    let tip_key = if can_retry {
        "uploadRetryTooltip"
    } else {
        "uploadReselectTooltip"
    };
    if touch {
        let dot = view()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(R::FULL))
            .bg(P::surface())
            .border_1()
            .border_color(P::danger_border())
            .items_center()
            .justify_center()
            .child(tide_icon(icon, 14.0, P::red()));
        return ui_pressable(id, on_press)
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
            .child(dot);
    }
    let hov = signal(false);
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(6.0))
        .bg(move || [P::surface(), P::red()][hov.get() as usize])
        .border_1()
        .border_color(move || [P::danger_border(), P::red()][hov.get() as usize])
        .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
        .child(tide_icon(icon, 12.5, move || {
            [P::red(), P::on_brand()][hov.get() as usize]
        }))
}

fn staged_file_emblem(badge: &FileBadgeStyle, compact: bool, touch: bool, failed: bool) -> View {
    let (ew, eh, er) = if touch {
        (42.0, 44.0, 9.0)
    } else if compact {
        (32.0, 34.0, 7.0)
    } else {
        (40.0, 42.0, 9.0)
    };
    if failed {
        return view()
            .flex_shrink_0()
            .w(px(ew))
            .h(px(eh))
            .rounded(px(er))
            .bg(P::surface())
            .border_1()
            .border_color(P::danger_border())
            .items_center()
            .justify_center()
            .child(tide_icon(
                I::AlertCircle,
                if touch { 17.0 } else { 15.5 },
                P::red(),
            ));
    }
    let bg = if badge.is_code_glyph {
        P::code_surface()
    } else {
        badge.bg
    };
    let glyph = if badge.is_code_glyph {
        ui_txt("{ }", 11.0, FontWeight::BOLD, badge.fg)
            .font_family(TideFontFamilies::MONO)
            .line_height(px(13.0))
            .into_element()
    } else {
        tide_icon(
            badge.icon,
            if touch {
                15.5
            } else if compact {
                13.5
            } else {
                15.0
            },
            badge.fg,
        )
        .into_element()
    };
    let mut inner = ui_col(2.0).items_center().justify_center().child(glyph);
    if !badge.short_label.is_empty() && !compact {
        inner = inner.child(
            ui_txt(badge.short_label.clone(), 10.0, FontWeight::BOLD, badge.fg)
                .font_family(TideFontFamilies::MONO)
                .line_height(px(12.0))
                .letter_spacing(px(0.3)),
        );
    }
    view()
        .flex_shrink_0()
        .w(px(ew))
        .h(px(eh))
        .rounded(px(er))
        .bg(bg)
        .border_1()
        .border_color(badge.border)
        .items_center()
        .justify_center()
        .child(inner)
}

fn staged_media_micro_pill(label: String) -> View {
    view()
        .absolute()
        .left(px(5.0))
        .bottom(px(5.0))
        .px(px(5.0))
        .py(px(1.5))
        .rounded(px(4.5))
        .bg(P::media_badge_bg())
        .child(
            ui_txt(label, 11.0, FontWeight::BOLD, P::lightbox_ink())
                .tabular_nums()
                .line_height(px(11.5)),
        )
}

/// Formats uploaded vs total bytes using a shared unit (`16.8 / 34.5 MB`, `210 / 420 KB`)
/// so live upload progress text stays compact and never jumps units mid-transfer.
pub(crate) fn format_upload_bytes_progress(uploaded: u64, total: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let u = uploaded.min(total);
    if total >= 1024 * 1024 * 1024 {
        format!("{:.2} / {:.2}\u{00A0}GB", u as f64 / GB, total as f64 / GB)
    } else if total >= 1024 * 1024 {
        format!("{:.1} / {:.1}\u{00A0}MB", u as f64 / MB, total as f64 / MB)
    } else if total >= 1024 {
        let u_kb = (u as f64 / KB).round() as u64;
        let t_kb = ((total as f64 / KB).round() as u64).max(1);
        format!("{u_kb} / {t_kb}\u{00A0}KB")
    } else {
        format!("{u} / {total}\u{00A0}B")
    }
}

fn staged_video_emblem(
    s: ClientStore,
    fid: Uuid,
    name: &str,
    mime: &str,
    compact: bool,
    touch: bool,
) -> View {
    let (ew, eh, er) = if touch {
        (44.0, 44.0, 9.0)
    } else if compact {
        (34.0, 34.0, 7.0)
    } else {
        (42.0, 42.0, 8.5)
    };
    let eff_mime = effective_video_mime(name, mime).to_string();
    let m_src = computed(move || {
        let resolved = s.resolved_file_urls.watch((fid, MediaVariant::Thumbnail));
        if resolved.is_none() && s.is_live_connected_untracked() {
            crate::live_api::resolve_file_media_url(s, fid, "thumbnail", &eff_mime);
        }
        resolved
            .map(ImageSrc::from)
            .or_else(|| s.thumbhash_srcs.watch(fid))
    });
    let has_src = computed(move || m_src.with(Option::is_some));
    let play_badge = view()
        .w(px(if compact { 18.0 } else { 22.0 }))
        .h(px(if compact { 18.0 } else { 22.0 }))
        .rounded(px(R::FULL))
        .bg(P::media_play_circle_bg())
        .border_1()
        .border_color(P::media_play_circle_border())
        .items_center()
        .justify_center()
        .pl(px(1.5))
        .child(tide_icon(
            I::Play,
            if compact { 9.0 } else { 10.5 },
            P::lightbox_ink(),
        ));
    view()
        .relative()
        .flex_shrink_0()
        .w(px(ew))
        .h(px(eh))
        .rounded(px(er))
        .bg(P::video_poster_bg())
        .border_1()
        .border_color(P::lightbox_border())
        .overflow_hidden()
        .child(dynamic(move || {
            if has_src.get() {
                image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                    .size_full()
                    .object_fit(ResizeMode::Cover)
                    .into_element()
            } else {
                view().size_full().bg(P::video_poster_bg()).into_element()
            }
        }))
        .child(
            view()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(play_badge),
        )
}

fn live_upload_progress_memo(
    s: ClientStore,
    scope: ComposerScope,
    uid: Uuid,
    initial_phase: ComposerUploadPhase,
    initial_uploaded: u64,
    initial_pct: Option<u8>,
) -> Memo<(u64, Option<u8>)> {
    computed(move || {
        s.upload_items_signal(scope).with(|list| {
            list.iter()
                .find(|u| u.id == uid)
                .map(|u| (u.uploaded_bytes, u.progress_pct))
                .unwrap_or_else(|| {
                    (
                        initial_uploaded,
                        initial_pct.or(match initial_phase {
                            ComposerUploadPhase::Queued => Some(0),
                            ComposerUploadPhase::Preparing => Some(4),
                            ComposerUploadPhase::Uploading => Some(5),
                            ComposerUploadPhase::Finalizing => Some(96),
                            ComposerUploadPhase::Failed => None,
                        }),
                    )
                })
        })
    })
}

fn display_pct_for_phase(phase: ComposerUploadPhase, pct_opt: Option<u8>) -> Option<u8> {
    match phase {
        ComposerUploadPhase::Queued => Some(0),
        ComposerUploadPhase::Preparing => Some(pct_opt.unwrap_or(4)),
        ComposerUploadPhase::Uploading => Some(pct_opt.unwrap_or(5)),
        ComposerUploadPhase::Finalizing => Some(pct_opt.unwrap_or(96)),
        ComposerUploadPhase::Failed => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_card_emblem(
    is_vid: bool,
    preview_uri: Option<SharedString>,
    badge: &FileBadgeStyle,
    pct_memo: Memo<Option<u8>>,
    is_queued: bool,
    is_failed: bool,
    compact: bool,
    touch: bool,
) -> View {
    if is_failed {
        return staged_file_emblem(badge, compact, touch, true);
    }
    let (ew, eh, er) = if touch {
        (44.0, 44.0, 9.0)
    } else if compact {
        (34.0, 34.0, 7.0)
    } else {
        (42.0, 42.0, 8.5)
    };
    let ring_sz = if compact { 26.0 } else { 30.0 };
    let (bg, border, ring_fg, track_fg, txt_fg) = if is_vid {
        (
            P::video_poster_bg(),
            P::lightbox_border(),
            P::lightbox_ink(),
            P::lightbox_border(),
            P::lightbox_ink(),
        )
    } else {
        (
            badge.bg,
            badge.border,
            P::accent(),
            P::line_strong(),
            P::accent(),
        )
    };
    let center = if is_queued {
        tide_icon(I::Clock, if compact { 14.0 } else { 15.5 }, txt_fg)
    } else {
        view()
            .relative()
            .w(px(ring_sz))
            .h(px(ring_sz))
            .items_center()
            .justify_center()
            .child(dynamic(move || {
                let pct = pct_memo.get().unwrap_or(5);
                oarchat_progress_ring(pct, ring_sz, ring_fg, track_fg)
            }))
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .child(
                        text(move || format!("{}%", pct_memo.get().unwrap_or(5)))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(txt_fg)
                            .tabular_nums()
                            .line_height(px(12.0)),
                    ),
            )
    };
    if is_vid && let Some(uri) = preview_uri {
        return view()
            .relative()
            .flex_shrink_0()
            .w(px(ew))
            .h(px(eh))
            .rounded(px(er))
            .bg(bg)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(image(uri).size_full().object_fit(ResizeMode::Cover))
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .bg(P::backdrop())
                    .items_center()
                    .justify_center()
                    .child(center),
            );
    }
    view()
        .flex_shrink_0()
        .w(px(ew))
        .h(px(eh))
        .rounded(px(er))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .justify_center()
        .child(center)
}

fn compute_active_uploads_avg_pct(items: &[ComposerUploadItem], legacy_extra: usize) -> Option<u8> {
    let mut weighted_num: u128 = 0;
    let mut weighted_den: u128 = 0;
    let mut plain_sum: u64 = 0;
    let mut plain_cnt: u64 = 0;
    for item in items.iter().filter(|u| u.is_active()) {
        let pct = item.progress_pct.unwrap_or(match item.phase {
            ComposerUploadPhase::Queued => 0,
            ComposerUploadPhase::Preparing => 4,
            ComposerUploadPhase::Uploading => 5,
            ComposerUploadPhase::Finalizing => 96,
            ComposerUploadPhase::Failed => 0,
        });
        plain_sum += u64::from(pct);
        plain_cnt += 1;
        if item.size_bytes > 0 {
            weighted_num += u128::from(item.size_bytes) * u128::from(pct);
            weighted_den += u128::from(item.size_bytes);
        }
    }
    if legacy_extra > 0 {
        plain_sum += 5 * legacy_extra as u64;
        plain_cnt += legacy_extra as u64;
    }
    if plain_cnt == 0 {
        return None;
    }
    if weighted_den > 0 && legacy_extra == 0 {
        Some(((weighted_num / weighted_den) as u8).min(99))
    } else {
        Some(((plain_sum / plain_cnt) as u8).min(99))
    }
}

fn render_staged_attachment_tile(
    s: ClientStore,
    scope: ComposerScope,
    att: &AttachmentItem,
    compact: bool,
    touch: bool,
    embedded: bool,
    single_item: bool,
) -> View {
    let id = att.id;
    let badge = file_badge_style(&att.name, &att.mime);
    let ring_bg = if embedded {
        P::sheet_bg()
    } else {
        P::surface()
    };
    let is_img = is_raster_image_attachment(&att.name, &att.mime);
    let is_vid = !is_img && is_video_attachment(&att.name, &att.mime);
    let card_h = if touch {
        68.0
    } else if compact {
        52.0
    } else {
        64.0
    };
    let radius = if touch {
        12.0
    } else if compact {
        8.0
    } else {
        10.0
    };
    let pad_over = if touch { 12.0 } else { 6.0 };

    if is_img {
        let tile_w = card_h;
        let att_preview = att.clone();
        let m_src = computed(move || {
            s.resolved_file_urls
                .watch((id, MediaVariant::Original))
                .or_else(|| s.resolved_file_urls.watch((id, MediaVariant::Thumbnail)))
                .map(ImageSrc::from)
                .or_else(|| s.thumbhash_srcs.watch(id))
        });
        let bg_fallback = badge.bg;
        let fg_fallback = badge.fg;
        let has_src = computed(move || m_src.with(Option::is_some));
        let thumb = dynamic(move || {
            if has_src.get() {
                view().w(px(tile_w)).h(px(card_h)).child(
                    image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                        .w(px(tile_w))
                        .h(px(card_h))
                        .object_fit(ResizeMode::Cover),
                )
            } else {
                let mut ph = view()
                    .w(px(tile_w))
                    .h(px(card_h))
                    .bg(bg_fallback)
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Image, 20.0, fg_fallback));
                if s.is_live_connected_untracked() {
                    ph = skeleton_pulse(ph, s.viewport.get_untracked().reduce_motion);
                }
                ph
            }
        });
        let hov = signal(false);
        let tip_name = display_attachment_name(&att.name).to_string();
        let tip_sz = att.size_bytes;
        let mut tile = ui_pressable(&format!("composer-preview-att-{id}"), move || {
            open_staged_attachment_preview(s, &att_preview);
        })
        .relative()
        .w(px(tile_w))
        .h(px(card_h))
        .rounded(px(radius))
        .bg(bg_fallback)
        .border_1()
        .border_color(P::line_strong())
        .hover(|st| st.border_color(P::accent_border()))
        .overflow_hidden()
        .on_mouse_enter(move |_: &MouseEvent| {
            if !touch {
                hov.set(true);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
        .tooltip(oarchat_tooltip(move || {
            let base = s.tr_args("composerPreviewAttachmentTooltip", &[("name", &tip_name)]);
            let with_sz = if tip_sz > 0 {
                format!("{base} · {}", format_file_size(tip_sz))
            } else {
                base
            };
            if s.is_instant_reused_file(id) {
                SharedString::from(format!(
                    "{with_sz} · {}",
                    s.tr("composerAttachmentInstantReused")
                ))
            } else {
                SharedString::from(with_sz)
            }
        }))
        .child(thumb);

        let ext_low = file_extension_lower(&att.name);
        if ext_low == "gif" {
            tile = tile.child(staged_media_micro_pill("GIF".into()));
        } else if att.is_long_image() {
            tile = tile.child(staged_media_micro_pill(s.tr("mediaLongImageBadge")));
        } else if s.is_instant_reused_file(id) {
            tile = tile.child(
                staged_media_micro_pill(s.tr("composerAttachmentInstantReused"))
                    .test_id(&format!("composer-att-instant-badge-{id}")),
            );
        }
        if !touch {
            tile = tile.child(when(
                move || hov.get(),
                move || {
                    view()
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::None)
                        .bg(P::avatar_hover_scrim())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Eye, 16.0, P::lightbox_ink()))
                },
            ));
        }

        let rm_btn = tray_corner_remove_btn(
            &format!("composer-remove-att-{id}"),
            s,
            "composerRemoveAttachmentTooltip",
            touch,
            ring_bg,
            move || {
                if touch {
                    s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                }
                crate::live_api_ext::discard_staged_attachment(s, scope, id);
            },
        );

        let (ow, oh) = (tile_w + pad_over, card_h + pad_over);
        return view()
            .test_id(&format!("composer-att-chip-{id}"))
            .relative()
            .flex_shrink_0()
            .w(px(ow))
            .h(px(oh))
            .child(
                view()
                    .absolute()
                    .top(px(pad_over))
                    .left(px(0.0))
                    .child(tile),
            )
            .child(view().absolute().top(px(0.0)).right(px(0.0)).child(rm_btn));
    }

    let max_w = if touch {
        if single_item { 264.0 } else { 228.0 }
    } else if compact {
        208.0
    } else {
        244.0
    };
    let min_w = if touch {
        192.0
    } else if compact {
        168.0
    } else {
        196.0
    };
    let card_surface = if embedded { P::surface() } else { P::subtle() };
    let ext = file_extension_lower(&att.name);
    let meta = match (!ext.is_empty(), att.size_bytes > 0) {
        (true, true) => format!(
            "{} · {}",
            badge.short_label,
            format_file_size(att.size_bytes)
        ),
        (true, false) => badge.short_label.clone(),
        (false, true) => format_file_size(att.size_bytes),
        (false, false) => String::new(),
    };
    let emblem = if is_vid {
        staged_video_emblem(s, id, &att.name, &att.mime, compact, touch)
    } else {
        staged_file_emblem(&badge, compact, touch, false)
    };
    let mut info = ui_col(2.5)
        .flex_1()
        .min_w(px(0.0))
        .child(extension_preserving_filename(
            display_attachment_name(&att.name),
            if touch {
                13.0
            } else if compact {
                12.0
            } else {
                12.5
            },
        ));
    let is_instant_reused = s.is_instant_reused_file(id);
    if !meta.is_empty() || is_instant_reused {
        let mut meta_row = ui_row(4.0).items_center().min_w(px(0.0));
        if !meta.is_empty() {
            meta_row = meta_row.child(
                text(meta)
                    .truncate()
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(P::ink3()),
            );
        }
        if is_instant_reused {
            let instant_label = s.tr("composerAttachmentInstantReused");
            let mut pill = view()
                .test_id(&format!("composer-att-instant-badge-{id}"))
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(P::green_soft())
                .border_1()
                .border_color(P::green_border())
                .child(
                    ui_txt(instant_label, 11.0, FontWeight::MEDIUM, P::green_text())
                        .line_height(px(11.5)),
                );
            if !touch {
                pill = pill.tooltip(oarchat_tooltip(move || {
                    SharedString::from(s.tr("composerAttachmentInstantReusedTooltip"))
                }));
            }
            meta_row = meta_row.child(pill);
        }
        info = info.child(meta_row);
    }
    let att_preview = att.clone();
    let tip_name = display_attachment_name(&att.name).to_string();
    let tap_body = ui_pressable(&format!("composer-preview-att-{id}"), move || {
        open_staged_attachment_preview(s, &att_preview);
    })
    .flex_1()
    .min_w(px(0.0))
    .h_full()
    .pl(px(if touch {
        10.0
    } else if compact {
        8.0
    } else {
        10.0
    }))
    .pr(px(if touch { 14.0 } else { 4.0 }))
    .flex_row()
    .items_center()
    .gap(px(if compact { 8.0 } else { 10.0 }))
    .tooltip(oarchat_tooltip(move || {
        SharedString::from(s.tr_args("composerPreviewAttachmentTooltip", &[("name", &tip_name)]))
    }))
    .child(emblem)
    .child(info);

    let mut card = view()
        .h(px(card_h))
        .min_w(px(min_w))
        .max_w(px(max_w))
        .rounded(px(radius))
        .bg(card_surface)
        .border_1()
        .border_color(P::line_strong())
        .hover(|st| st.bg(P::sheet_bg()).border_color(P::accent_border()))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .child(tap_body);

    if touch {
        let rm_btn = tray_corner_remove_btn(
            &format!("composer-remove-att-{id}"),
            s,
            "composerRemoveAttachmentTooltip",
            true,
            ring_bg,
            move || {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                crate::live_api_ext::discard_staged_attachment(s, scope, id);
            },
        );
        return view()
            .test_id(&format!("composer-att-chip-{id}"))
            .relative()
            .flex_shrink_0()
            .h(px(card_h + pad_over))
            .pt(px(pad_over))
            .pr(px(pad_over))
            .child(card)
            .child(view().absolute().top(px(0.0)).right(px(0.0)).child(rm_btn));
    }

    let rm_inline = tray_inline_remove_btn(
        &format!("composer-remove-att-{id}"),
        s,
        "composerRemoveAttachmentTooltip",
        move || crate::live_api_ext::discard_staged_attachment(s, scope, id),
    );
    card = card.pr(px(7.0)).child(rm_inline);
    view()
        .test_id(&format!("composer-att-chip-{id}"))
        .flex_shrink_0()
        .h(px(card_h + pad_over))
        .pt(px(pad_over))
        .child(card)
}

fn render_upload_item_tile(
    s: ClientStore,
    scope: ComposerScope,
    item: &ComposerUploadItem,
    compact: bool,
    touch: bool,
    embedded: bool,
    single_item: bool,
) -> View {
    let uid = item.id;
    let is_failed = item.phase == ComposerUploadPhase::Failed;
    let can_retry = item.retry_bytes.is_some();
    let is_queued = item.phase == ComposerUploadPhase::Queued;
    let is_img = item.is_image_upload();
    let is_vid = !is_img && is_video_attachment(&item.name, &item.mime);
    let badge = file_badge_style(&item.name, &item.mime);
    let ring_bg = if embedded {
        P::sheet_bg()
    } else {
        P::surface()
    };
    let card_h = if touch {
        68.0
    } else if compact {
        52.0
    } else {
        64.0
    };
    let radius = if touch {
        12.0
    } else if compact {
        8.0
    } else {
        10.0
    };
    let pad_over = if touch { 12.0 } else { 6.0 };
    let phase = item.phase;
    let total_bytes = item.size_bytes;
    let live_prog =
        live_upload_progress_memo(s, scope, uid, phase, item.uploaded_bytes, item.progress_pct);
    let pct_memo = computed(move || display_pct_for_phase(phase, live_prog.get().1));

    if is_img {
        let tile_w = card_h;
        let bg_base = badge.bg;
        let bg_layer = if let Some(ref uri) = item.preview_uri {
            view().w(px(tile_w)).h(px(card_h)).child(
                image(uri.clone())
                    .w(px(tile_w))
                    .h(px(card_h))
                    .object_fit(ResizeMode::Cover),
            )
        } else {
            view().w(px(tile_w)).h(px(card_h)).bg(bg_base)
        };
        let scrim = view()
            .absolute()
            .inset_0()
            .bg(if is_failed {
                P::red_soft()
            } else {
                P::backdrop()
            })
            .items_center()
            .justify_center();
        let ring_sz = if compact { 30.0 } else { 36.0 };
        let center_el = if is_failed {
            ui_col(2.0)
                .items_center()
                .justify_center()
                .child(tide_icon(
                    if can_retry { I::RefreshCw } else { I::Upload },
                    15.0,
                    P::red(),
                ))
                .child(ui_txt(
                    s.tr(if can_retry {
                        "composerUploadRetryShort"
                    } else {
                        "composerUploadReselectShort"
                    }),
                    11.0,
                    FontWeight::BOLD,
                    P::red(),
                ))
                .into_element()
        } else if is_queued {
            tide_icon(I::Clock, 16.0, P::lightbox_ink()).into_element()
        } else {
            view()
                .relative()
                .w(px(ring_sz))
                .h(px(ring_sz))
                .items_center()
                .justify_center()
                .child(dynamic(move || {
                    let pct = pct_memo.get().unwrap_or(5);
                    oarchat_progress_ring(pct, ring_sz, P::lightbox_ink(), P::lightbox_border())
                }))
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .child(
                            text(move || format!("{}%", pct_memo.get().unwrap_or(5)))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(P::lightbox_ink())
                                .tabular_nums()
                                .line_height(px(12.0)),
                        ),
                )
                .into_element()
        };

        let mut tile = view()
            .relative()
            .w(px(tile_w))
            .h(px(card_h))
            .rounded(px(radius))
            .bg(bg_base)
            .border_1()
            .border_color(if is_failed {
                P::red()
            } else {
                P::line_strong()
            })
            .overflow_hidden()
            .child(bg_layer)
            .child(scrim.child(center_el));
        if !is_failed {
            tile = tile.child(
                view()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .h(px(2.5))
                    .bg(P::lightbox_border())
                    .child(
                        view()
                            .h(px(2.5))
                            .w(move || {
                                let p = pct_memo.get().unwrap_or(0);
                                let frac = if p == 0 {
                                    0.0
                                } else {
                                    f32::from(p).clamp(2.0, 100.0) / 100.0
                                };
                                relative(frac)
                            })
                            .bg(P::accent()),
                    ),
            );
        }
        if is_failed {
            tile = ui_pressable(&format!("composer-retry-upload-{uid}"), move || {
                if can_retry {
                    crate::live_api_ext::retry_composer_upload_item(s, scope, uid);
                } else {
                    crate::live_api_ext::cancel_composer_upload_item(s, scope, uid);
                    if touch {
                        s.overlay.set(Some(match scope {
                            ComposerScope::Main => ActiveOverlay::MobileComposerPlusTray,
                            ComposerScope::Thread => ActiveOverlay::MobileThreadPlusTray,
                        }));
                    } else {
                        crate::composer::trigger_composer_pick_files_for_scope(s, scope);
                    }
                }
            })
            .child(tile);
        }

        let cancel_btn = tray_corner_remove_btn(
            &format!("composer-cancel-upload-{uid}"),
            s,
            "uploadCancelTooltip",
            touch,
            ring_bg,
            move || crate::live_api_ext::cancel_composer_upload_item(s, scope, uid),
        );
        let (ow, oh) = (tile_w + pad_over, card_h + pad_over);
        return view()
            .test_id(&format!("composer-uploading-chip-{uid}"))
            .relative()
            .flex_shrink_0()
            .w(px(ow))
            .h(px(oh))
            .child(
                view()
                    .absolute()
                    .top(px(pad_over))
                    .left(px(0.0))
                    .child(tile),
            )
            .child(
                view()
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .child(cancel_btn),
            );
    }

    let max_w = if touch {
        if single_item {
            if is_failed { 276.0 } else { 264.0 }
        } else if is_failed {
            248.0
        } else {
            236.0
        }
    } else if compact {
        214.0
    } else {
        248.0
    };
    let min_w = if touch {
        if is_failed { 204.0 } else { 196.0 }
    } else if compact {
        172.0
    } else {
        200.0
    };
    let card_surface = if is_failed {
        P::red_soft()
    } else if embedded {
        P::surface()
    } else {
        P::subtle()
    };
    let size_part = (total_bytes > 0).then(|| format_file_size(total_bytes));
    let err_override = item.error_text.clone();
    let status_text_fn = move || match phase {
        ComposerUploadPhase::Failed => err_override.clone().unwrap_or_else(|| {
            if can_retry {
                s.tr("uploadFailedTapRetry")
            } else {
                s.tr("uploadSelectFailed")
            }
        }),
        ComposerUploadPhase::Queued => match size_part.as_deref() {
            Some(sz) => format!("{} · {sz}", s.tr("uploadQueued")),
            None => s.tr("uploadQueued"),
        },
        ComposerUploadPhase::Preparing => match size_part.as_deref() {
            Some(sz) => format!("{} · {sz}", s.tr("uploadPreparing")),
            None => s.tr("uploadPreparing"),
        },
        ComposerUploadPhase::Finalizing => match size_part.as_deref() {
            Some(sz) if !compact || touch => format!("{} · {sz}", s.tr("uploadFinalizing")),
            _ => s.tr("uploadFinalizing"),
        },
        ComposerUploadPhase::Uploading => {
            let (uploaded, raw_pct) = live_prog.get();
            let pct = display_pct_for_phase(phase, raw_pct).unwrap_or(5);
            if total_bytes > 0 && (!compact || touch) {
                let bytes_lbl = format_upload_bytes_progress(uploaded, total_bytes);
                format!("{bytes_lbl} · {pct}%")
            } else {
                let base = s.tr_args("uploadUploadingPercent", &[("percent", &pct.to_string())]);
                match size_part.as_deref() {
                    Some(sz) if !compact || touch => format!("{base} · {sz}"),
                    _ => base,
                }
            }
        }
    };

    let emblem = upload_card_emblem(
        is_vid,
        item.preview_uri.clone(),
        &badge,
        pct_memo,
        is_queued,
        is_failed,
        compact,
        touch,
    );
    let info = ui_col(2.5)
        .flex_1()
        .min_w(px(0.0))
        .child(extension_preserving_filename(
            display_attachment_name(&item.name),
            if touch {
                13.0
            } else if compact {
                12.0
            } else {
                12.5
            },
        ))
        .child(
            text(status_text_fn)
                .text_size(px(11.0))
                .font_weight(if is_failed {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_failed { P::red() } else { P::ink3() })
                .truncate()
                .tabular_nums(),
        );

    let mut inner_row = ui_row(if compact { 8.0 } else { 10.0 })
        .w_full()
        .h_full()
        .pl(px(if compact { 8.0 } else { 10.0 }))
        .pr(px(if touch {
            if is_failed { 12.0 } else { 14.0 }
        } else {
            7.0
        }))
        .child(emblem)
        .child(info);
    if is_failed {
        inner_row = inner_row.child(tray_inline_retry_btn(
            &format!("composer-retry-upload-{uid}"),
            s,
            touch,
            can_retry,
            move || {
                if can_retry {
                    crate::live_api_ext::retry_composer_upload_item(s, scope, uid);
                } else {
                    crate::live_api_ext::cancel_composer_upload_item(s, scope, uid);
                    if touch {
                        s.overlay.set(Some(match scope {
                            ComposerScope::Main => ActiveOverlay::MobileComposerPlusTray,
                            ComposerScope::Thread => ActiveOverlay::MobileThreadPlusTray,
                        }));
                    } else {
                        crate::composer::trigger_composer_pick_files_for_scope(s, scope);
                    }
                }
            },
        ));
    }
    if !touch {
        inner_row = inner_row.child(tray_inline_remove_btn(
            &format!("composer-cancel-upload-{uid}"),
            s,
            "uploadCancelTooltip",
            move || crate::live_api_ext::cancel_composer_upload_item(s, scope, uid),
        ));
    }

    let mut card = view()
        .relative()
        .h(px(card_h))
        .min_w(px(min_w))
        .max_w(px(max_w))
        .rounded(px(radius))
        .bg(card_surface)
        .border_1()
        .border_color(if is_failed {
            P::danger_border()
        } else {
            P::line_strong()
        })
        .overflow_hidden()
        .child(inner_row);
    if !is_failed {
        card = card.child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .h(px(2.5))
                .bg(P::line())
                .child(
                    view()
                        .h(px(2.5))
                        .w(move || {
                            let p = pct_memo.get().unwrap_or(0);
                            let frac = if p == 0 {
                                0.0
                            } else {
                                f32::from(p).clamp(2.0, 100.0) / 100.0
                            };
                            relative(frac)
                        })
                        .bg(P::accent()),
                ),
        );
    }

    if touch {
        let cancel_btn = tray_corner_remove_btn(
            &format!("composer-cancel-upload-{uid}"),
            s,
            "uploadCancelTooltip",
            true,
            ring_bg,
            move || crate::live_api_ext::cancel_composer_upload_item(s, scope, uid),
        );
        return view()
            .test_id(&format!("composer-uploading-chip-{uid}"))
            .relative()
            .flex_shrink_0()
            .h(px(card_h + pad_over))
            .pt(px(pad_over))
            .pr(px(pad_over))
            .child(card)
            .child(
                view()
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .child(cancel_btn),
            );
    }

    view()
        .test_id(&format!("composer-uploading-chip-{uid}"))
        .flex_shrink_0()
        .h(px(card_h + pad_over))
        .pt(px(pad_over))
        .child(card)
}

fn render_add_more_tail_tile(
    s: ClientStore,
    scope: ComposerScope,
    compact: bool,
    touch: bool,
) -> View {
    let card_h = if touch {
        68.0
    } else if compact {
        52.0
    } else {
        64.0
    };
    let radius = if touch {
        12.0
    } else if compact {
        8.0
    } else {
        10.0
    };
    let pad_over = if touch { 12.0 } else { 6.0 };
    let hov = signal(false);
    let mut inner = ui_col(2.5).items_center().justify_center().child(tide_icon(
        I::Plus,
        if compact { 15.0 } else { 16.5 },
        move || [P::ink2(), P::ink()][hov.get() as usize],
    ));
    if !compact {
        inner = inner.child(
            text(s.t("composerAddMoreShort"))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || [P::ink3(), P::ink2()][hov.get() as usize]),
        );
    }
    let btn = ui_pressable("composer-add-more-att", move || {
        if touch {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.overlay.set(Some(match scope {
                ComposerScope::Main => ActiveOverlay::MobileComposerPlusTray,
                ComposerScope::Thread => ActiveOverlay::MobileThreadPlusTray,
            }));
        } else {
            crate::composer::trigger_composer_pick_files_for_scope(s, scope);
        }
    })
    .w(px(card_h))
    .h(px(card_h))
    .rounded(px(radius))
    .border_1()
    .border_color(move || [P::line_strong(), P::ink4()][hov.get() as usize])
    .bg(move || [P::subtle(), P::well()][hov.get() as usize])
    .on_mouse_enter(move |_: &MouseEvent| {
        if !touch {
            hov.set(true);
        }
    })
    .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
    .tooltip(oarchat_tooltip(move || {
        SharedString::from(s.tr("addAttachment"))
    }))
    .items_center()
    .justify_center()
    .child(inner);

    view()
        .flex_shrink_0()
        .h(px(card_h + pad_over))
        .pt(px(pad_over))
        .child(btn)
}

fn active_upload_status_memo(
    s: ClientStore,
    scope: ComposerScope,
) -> Memo<(usize, bool, Option<u8>)> {
    computed(move || {
        s.upload_items_signal(scope).with(|items| {
            let legacy_extra = if scope == ComposerScope::Main {
                s.uploading_files.with(|u| {
                    u.iter()
                        .filter(|(id, _)| !items.iter().any(|x| x.id == *id))
                        .count()
                })
            } else {
                0
            };
            let active_count = items.iter().filter(|i| i.is_active()).count() + legacy_extra;
            let all_finalizing = active_count > 0
                && legacy_extra == 0
                && items
                    .iter()
                    .filter(|i| i.is_active())
                    .all(|i| i.phase == ComposerUploadPhase::Finalizing);
            let avg_pct = compute_active_uploads_avg_pct(items, legacy_extra);
            (active_count, all_finalizing, avg_pct)
        })
    })
}

/// Calm neutral inline upload status rendered in the desktop composer toolbar
/// while attachments are uploading (Quiet Precision v5.0: zero blue pill border,
/// reserving `brand_surface` exclusively for the ready Send CTA).
/// Uses fine-grained memos so byte progress ticks never tear down the parent toolbar.
pub fn render_composer_upload_status_badge(s: ClientStore, scope: ComposerScope) -> View {
    let st = active_upload_status_memo(s, scope);
    let pct_only = computed(move || st.get().2.unwrap_or(5));
    ui_row(5.5)
        .test_id("composer-upload-status")
        .flex_shrink_0()
        .items_center()
        .child(dynamic(move || {
            oarchat_progress_ring(pct_only.get(), 13.0, P::accent(), P::line_strong())
        }))
        .child(
            text(move || {
                let _loc = s.locale.get();
                let (active_count, all_finalizing, avg_pct) = st.get();
                if all_finalizing {
                    s.tr("composerUploadingFinalizing")
                } else if active_count > 0 {
                    if let Some(pct) = avg_pct {
                        s.tr_plural(
                            "composerUploadingSummary",
                            active_count as i64,
                            &[("percent", &pct.to_string())],
                        )
                    } else {
                        s.tr_plural("composerUploadingSimple", active_count as i64, &[])
                    }
                } else if crate::media_staging::is_stashed_media_preparing_for_scope(s, scope) {
                    s.tr("mediaStagingPreparingTitle")
                } else {
                    s.tr("uploading")
                }
            })
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(P::ink3())
            .tabular_nums()
            .truncate(),
        )
}

/// Shared Quiet Precision v5.0 circular composer send button across Desktop Main,
/// Mobile Main, Desktop Thread, and Mobile Thread composers (matching Flutter
/// `ComposerSendButton`).
pub fn render_composer_send_button(
    id: &str,
    s: ClientStore,
    can_send: impl Fn() -> bool + Copy + 'static,
    uploading: impl Fn() -> bool + Copy + 'static,
    is_mobile: bool,
    on_send: impl Fn() + 'static,
) -> View {
    render_composer_send_button_ext(id, s, can_send, uploading, || false, is_mobile, on_send)
}

pub fn render_composer_send_button_ext(
    id: &str,
    s: ClientStore,
    can_send: impl Fn() -> bool + Copy + 'static,
    uploading: impl Fn() -> bool + Copy + 'static,
    is_editing: impl Fn() -> bool + Copy + 'static,
    is_mobile: bool,
    on_send: impl Fn() + 'static,
) -> View {
    render_composer_send_button_toned(
        id,
        s,
        can_send,
        uploading,
        is_editing,
        || false,
        is_mobile,
        on_send,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_composer_send_button_toned(
    id: &str,
    s: ClientStore,
    can_send: impl Fn() -> bool + Copy + 'static,
    uploading: impl Fn() -> bool + Copy + 'static,
    is_editing: impl Fn() -> bool + Copy + 'static,
    amber_tone: impl Fn() -> bool + Copy + 'static,
    is_mobile: bool,
    on_send: impl Fn() + 'static,
) -> View {
    let active_send = move || can_send() && !uploading();
    let tip = move || {
        SharedString::from(if uploading() {
            s.tr("composerSendUploadingTooltip")
        } else if is_editing() {
            s.tr("editSaveTooltip")
        } else {
            s.tr("sendTooltip")
        })
    };
    let on_tap = move || {
        if uploading() {
            s.show_uploading_wait_toast();
        } else if can_send() {
            on_send();
        }
    };
    let dur = move || M::duration(M::CONTROL_MS, s.reduce_motion_memo.get());
    let active_bg = move || {
        if !active_send() {
            P::recessed_pill()
        } else if amber_tone() {
            P::amber()
        } else {
            P::brand_surface()
        }
    };
    let active_hover_bg = move || {
        if !active_send() {
            P::recessed_pill()
        } else if amber_tone() {
            P::amber_text()
        } else {
            P::brand_surface_deep()
        }
    };
    if is_mobile {
        let icon_el = dynamic(move || {
            let ic = if is_editing() { I::Check } else { I::ArrowUp };
            tide_icon(ic, 18.0, move || {
                [P::ink4(), P::on_brand()][active_send() as usize]
            })
        });
        let circle = view()
            .w(px(36.0))
            .h(px(36.0))
            .rounded(px(R::FULL))
            .bg(active_bg)
            .border_1()
            .border_color(move || [P::line(), P::transparent()][active_send() as usize])
            .scale(move || if active_send() { 1.0_f32 } else { 0.94_f32 })
            .transition()
            .duration(dur)
            .ease_bezier(
                M::EASE_OUT_CUBIC[0],
                M::EASE_OUT_CUBIC[1],
                M::EASE_OUT_CUBIC[2],
                M::EASE_OUT_CUBIC[3],
            )
            .items_center()
            .justify_center()
            .child(icon_el);
        return ui_pressable(id, on_tap)
            .cursor(move || {
                if active_send() || uploading() {
                    Cursor::Pointer
                } else {
                    Cursor::Default
                }
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .active(|st| st.opacity(0.90).scale(0.94))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(tip))
            .child(circle);
    }
    let icon_el = dynamic(move || {
        let ic = if is_editing() { I::Check } else { I::ArrowUp };
        tide_icon(ic, 15.0, move || {
            [P::ink4(), P::on_brand()][active_send() as usize]
        })
    });
    ui_pressable(id, on_tap)
        .cursor(move || {
            if active_send() || uploading() {
                Cursor::Pointer
            } else {
                Cursor::Default
            }
        })
        .flex_shrink_0()
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(R::FULL))
        .bg(active_bg)
        .border_1()
        .border_color(move || [P::line(), P::transparent()][active_send() as usize])
        .transition()
        .duration(dur)
        .ease_bezier(
            M::EASE_OUT_CUBIC[0],
            M::EASE_OUT_CUBIC[1],
            M::EASE_OUT_CUBIC[2],
            M::EASE_OUT_CUBIC[3],
        )
        .active(|st| st.opacity(0.90).scale(0.94))
        .hover(move |st| st.bg(active_hover_bg))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(tip))
        .child(icon_el)
}

#[derive(Clone, PartialEq, Eq)]
struct UploadItemStructKey {
    id: Uuid,
    name: String,
    mime: String,
    size_bytes: u64,
    phase: ComposerUploadPhase,
    preview_uri: Option<SharedString>,
    error_text: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct AttachmentTrayStructKey {
    locale: oarchat_i18n::Locale,
    editing: bool,
    pending_ids: Vec<Uuid>,
    uploads: Vec<UploadItemStructKey>,
    legacy_ids: Vec<Uuid>,
    stashed_media: Vec<(Uuid, u8, bool, u64, Option<SharedString>)>,
    stashed_original: bool,
    stashed_preparing: Option<(usize, usize, u8)>,
    stashed_sending: bool,
}

/// Structurally-memoized composer attachment tray: live byte-progress ticks
/// (`uploaded_bytes` / `progress_pct`) NEVER rebuild the horizontal scroll
/// container, staged image thumbnails, `+ Add` hover state, or `×` cancel buttons.
pub fn render_composer_attachment_tray(
    s: ClientStore,
    scope: ComposerScope,
    compact: bool,
    touch: bool,
    embedded: bool,
    show_upload_status_in_header: bool,
) -> View {
    let struct_key = computed(move || {
        let locale = s.locale.get();
        let editing = match scope {
            ComposerScope::Main => s.editing_message_id.get().is_some(),
            ComposerScope::Thread => s.thread_editing_message_id.get().is_some(),
        };
        if editing {
            return AttachmentTrayStructKey {
                locale,
                editing: true,
                pending_ids: Vec::new(),
                uploads: Vec::new(),
                legacy_ids: Vec::new(),
                stashed_media: Vec::new(),
                stashed_original: false,
                stashed_preparing: None,
                stashed_sending: false,
            };
        }
        let pending_ids = s
            .pending_attachments_signal(scope)
            .with(|list| list.iter().map(|a| a.id).collect());
        let uploads = s.upload_items_signal(scope).with(|list| {
            list.iter()
                .map(|u| UploadItemStructKey {
                    id: u.id,
                    name: u.name.clone(),
                    mime: u.mime.clone(),
                    size_bytes: u.size_bytes,
                    phase: u.phase,
                    preview_uri: u.preview_uri.clone(),
                    error_text: u.error_text.clone(),
                })
                .collect::<Vec<_>>()
        });
        let legacy_ids = if scope == ComposerScope::Main {
            s.uploading_files.with(|u| {
                u.iter()
                    .filter(|(id, _)| !uploads.iter().any(|x| x.id == *id))
                    .map(|(id, _)| *id)
                    .collect()
            })
        } else {
            Vec::new()
        };
        let (stashed_media, stashed_original, stashed_preparing, stashed_sending) =
            crate::media_staging::with_stashed_for_scope(s, scope, |opt| match opt {
                Some(st) => {
                    let prep = st.preparing.as_ref().map(|p| {
                        (
                            p.completed,
                            p.total,
                            (p.fraction.clamp(0.0, 1.0) * 100.0).round() as u8,
                        )
                    });
                    (
                        st.items
                            .iter()
                            .map(|it| {
                                (
                                    it.id,
                                    it.rotation_quarter_turns,
                                    it.is_spoiler,
                                    it.estimated_std_bytes,
                                    it.preview_uri.clone(),
                                )
                            })
                            .collect(),
                        st.original_quality,
                        prep,
                        st.sending,
                    )
                }
                None => (Vec::new(), false, None, false),
            });
        AttachmentTrayStructKey {
            locale,
            editing: false,
            pending_ids,
            uploads,
            legacy_ids,
            stashed_media,
            stashed_original,
            stashed_preparing,
            stashed_sending,
        }
    });

    view().w_full().child(dynamic(move || {
        let key = struct_key.get();
        if key.editing
            || (key.pending_ids.is_empty()
                && key.uploads.is_empty()
                && key.legacy_ids.is_empty()
                && key.stashed_media.is_empty()
                && key.stashed_preparing.is_none())
        {
            return view();
        }
        render_composer_attachment_tray_inner(
            s,
            scope,
            compact,
            touch,
            embedded,
            show_upload_status_in_header,
        )
    }))
}

#[allow(clippy::too_many_arguments)]
fn render_stashed_media_tile(
    s: ClientStore,
    scope: ComposerScope,
    idx: usize,
    draft: &crate::media_staging::StagedMediaDraft,
    original_quality: bool,
    sending: bool,
    compact: bool,
    touch: bool,
    embedded: bool,
) -> View {
    let ring_bg = if embedded {
        P::sheet_bg()
    } else {
        P::surface()
    };
    let card_h = if touch {
        68.0
    } else if compact {
        52.0
    } else {
        64.0
    };
    let tile_w = card_h;
    let radius = if touch {
        12.0
    } else if compact {
        8.0
    } else {
        10.0
    };
    let pad_over = if touch { 12.0 } else { 6.0 };
    let rot_deg = (draft.rotation_quarter_turns as f32) * 90.0;
    let is_spoiler = draft.is_spoiler;
    let can_rotate = crate::media_staging::can_rotate_staged_media(draft);
    let badge = file_badge_style(&draft.name, &draft.mime);
    let tile_hov = signal(false);

    let sz = if original_quality {
        draft.original_size_bytes
    } else {
        draft.estimated_std_bytes
    };
    let tip_name = display_attachment_name(&draft.name).to_string();
    let thumb_body = if let Some(ref uri) = draft.preview_uri {
        view()
            .w(px(tile_w))
            .h(px(card_h))
            .bg(if draft.is_video {
                P::video_stage_bg()
            } else {
                P::subtle()
            })
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(tile_w))
                    .h(px(card_h))
                    .rotate(deg(rot_deg))
                    .child(
                        image(uri.clone())
                            .w(px(tile_w))
                            .h(px(card_h))
                            .object_fit(ResizeMode::Cover),
                    ),
            )
    } else {
        view()
            .w(px(tile_w))
            .h(px(card_h))
            .bg(if draft.is_video {
                P::video_poster_bg()
            } else {
                badge.bg
            })
            .items_center()
            .justify_center()
            .child(tide_icon(
                if draft.is_video { I::Video } else { I::Image },
                if compact { 18.0 } else { 20.0 },
                if draft.is_video {
                    P::lightbox_ink_muted()
                } else {
                    badge.fg
                },
            ))
    };

    let open_idx = idx;
    let mut tile = ui_pressable(&format!("media-staging-stashed-chip-{idx}"), move || {
        if !sending {
            if touch {
                s.trigger_haptic(nsh_core::Haptic::Selection);
            }
            crate::media_staging::reopen_stashed_media_staging(s, scope, Some(open_idx));
        }
    })
    .relative()
    .w(px(tile_w))
    .h(px(card_h))
    .rounded(px(radius))
    .bg(P::subtle())
    .border_1()
    .border_color(if is_spoiler {
        P::accent_border()
    } else {
        P::line_strong()
    })
    .hover(|st| st.border_color(P::accent_border()))
    .overflow_hidden()
    .tooltip(oarchat_tooltip(move || {
        let base = s.tr_args("composerPreviewAttachmentTooltip", &[("name", &tip_name)]);
        let mode_lbl = s.tr(if original_quality {
            "mediaStagingOriginalToggle"
        } else {
            "mediaStagingStandardMode"
        });
        SharedString::from(format!("{base} · {} · {mode_lbl}", format_file_size(sz)))
    }))
    .child(thumb_body);

    if is_spoiler {
        tile = tile.child(
            view()
                .test_id(&format!("media-staging-stashed-spoiler-veil-{idx}"))
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .bg(P::media_scrim_top())
                .backdrop_blur(px(8.0))
                .items_center()
                .justify_center()
                .child(tide_icon(
                    I::EyeOff,
                    if compact { 14.0 } else { 16.0 },
                    P::lightbox_ink(),
                )),
        );
    } else if draft.is_video {
        let dur_lbl = draft
            .duration_secs
            .map(crate::media_staging::format_media_duration)
            .unwrap_or_else(|| s.tr("mediaStagingVideoBadge"));
        let show_pill = move || touch || compact || !tile_hov.get();
        tile = tile
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .items_center()
                    .justify_center()
                    .child(
                        view()
                            .w(px(if compact { 20.0 } else { 24.0 }))
                            .h(px(if compact { 20.0 } else { 24.0 }))
                            .rounded(px(R::FULL))
                            .bg(P::media_play_circle_bg())
                            .border_1()
                            .border_color(P::media_play_circle_border())
                            .pl(px(1.5))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Play,
                                if compact { 9.5 } else { 11.0 },
                                P::lightbox_ink(),
                            )),
                    ),
            )
            .child(when(show_pill, move || {
                staged_media_micro_pill(dur_lbl.clone())
            }));
    } else if file_extension_lower(&draft.name) == "gif" {
        let show_pill = move || touch || compact || !tile_hov.get();
        tile = tile.child(when(show_pill, || staged_media_micro_pill("GIF".into())));
    }

    if sending {
        tile = tile.child(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .bg(P::backdrop())
                .items_center()
                .justify_center()
                .child(oarchat_progress_ring(
                    35,
                    if compact { 22.0 } else { 26.0 },
                    P::lightbox_ink(),
                    P::lightbox_border(),
                )),
        );
    }

    let (ow, oh) = (tile_w + pad_over, card_h + pad_over);
    let mut outer = view()
        .key(format!("stashed-media-{}", draft.id))
        .relative()
        .flex_shrink_0()
        .w(px(ow))
        .h(px(oh))
        .on_mouse_enter(move |_: &MouseEvent| {
            if !touch {
                tile_hov.set(true);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| tile_hov.set(false))
        .child(
            view()
                .absolute()
                .top(px(pad_over))
                .left(px(0.0))
                .child(tile),
        );

    // Desktop hover micro-tools (Rotate + Spoiler) placed as sibling overlays outside the
    // thumbnail pressable so clicking them mutates in-place without opening the lightbox.
    if !touch && !compact && !sending {
        let rot_idx = idx;
        let sp_idx = idx;
        let micro_bar = when(
            move || tile_hov.get(),
            move || {
                let mut bar = ui_row(2.0)
                    .p(px(2.0))
                    .rounded(px(6.0))
                    .bg(P::media_badge_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .items_center();
                if can_rotate {
                    bar = bar.child(
                        ui_pressable(
                            &format!("media-staging-stashed-rotate-{rot_idx}"),
                            move || {
                                crate::media_staging::rotate_stashed_media_item(s, scope, rot_idx);
                            },
                        )
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(4.5))
                        .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
                        .items_center()
                        .justify_center()
                        .tooltip(oarchat_tooltip(move || {
                            SharedString::from(s.tr("mediaStagingRotateTooltip"))
                        }))
                        .child(tide_icon(
                            I::RotateCw,
                            11.5,
                            P::lightbox_ink(),
                        )),
                    );
                }
                bar = bar.child(
                    ui_pressable(
                        &format!("media-staging-stashed-spoiler-{sp_idx}"),
                        move || {
                            crate::media_staging::toggle_stashed_media_spoiler(s, scope, sp_idx);
                        },
                    )
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(4.5))
                    .bg(if is_spoiler {
                        P::obsidian_sheet_accent_bg()
                    } else {
                        P::transparent()
                    })
                    .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(move || {
                        SharedString::from(s.tr("mediaStagingSpoilerAction"))
                    }))
                    .child(tide_icon(
                        I::EyeOff,
                        11.5,
                        if is_spoiler {
                            P::obsidian_sheet_accent_fg()
                        } else {
                            P::lightbox_ink()
                        },
                    )),
                );
                view().absolute().left(px(4.0)).bottom(px(4.0)).child(bar)
            },
        );
        outer = outer.child(micro_bar);
    }

    if !sending {
        let rm_idx = idx;
        let rm_btn = tray_corner_remove_btn(
            &format!("media-staging-stashed-remove-{idx}"),
            s,
            "composerRemoveAttachmentTooltip",
            touch,
            ring_bg,
            move || {
                if touch {
                    s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                }
                crate::media_staging::remove_stashed_media_item(s, scope, rm_idx);
            },
        );
        outer = outer.child(view().absolute().top(px(0.0)).right(px(0.0)).child(rm_btn));
    }

    outer
}

fn render_stashed_preparing_tile(
    s: ClientStore,
    scope: ComposerScope,
    prog: &crate::media_staging::MediaPrepareProgress,
    compact: bool,
    touch: bool,
    embedded: bool,
) -> View {
    let ring_bg = if embedded {
        P::sheet_bg()
    } else {
        P::surface()
    };
    let card_h = if touch {
        68.0
    } else if compact {
        52.0
    } else {
        64.0
    };
    let radius = if touch {
        12.0
    } else if compact {
        8.0
    } else {
        10.0
    };
    let pad_over = if touch { 12.0 } else { 6.0 };
    let pct = (prog.fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
    let ring_sz = if compact { 26.0 } else { 32.0 };

    let tile = view()
        .test_id("composer-media-preparing-tile")
        .w(px(card_h))
        .h(px(card_h))
        .rounded(px(radius))
        .bg(P::subtle())
        .border_1()
        .border_color(P::accent_border())
        .items_center()
        .justify_center()
        .child(
            view()
                .relative()
                .w(px(ring_sz))
                .h(px(ring_sz))
                .items_center()
                .justify_center()
                .child(oarchat_progress_ring(
                    pct.max(8),
                    ring_sz,
                    P::accent(),
                    P::line_strong(),
                ))
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(format!("{pct}%"), 9.5, FontWeight::BOLD, P::ink2())
                                .tabular_nums(),
                        ),
                ),
        );

    let cancel_btn = tray_corner_remove_btn(
        "media-staging-cancel-preparing",
        s,
        "uploadCancelTooltip",
        touch,
        ring_bg,
        move || {
            if touch {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
            }
            crate::media_staging::cancel_stashed_media_preparing(s, scope);
        },
    );

    view()
        .key("stashed-media-preparing")
        .relative()
        .flex_shrink_0()
        .w(px(card_h + pad_over))
        .h(px(card_h + pad_over))
        .child(
            view()
                .absolute()
                .top(px(pad_over))
                .left(px(0.0))
                .child(tile),
        )
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .child(cancel_btn),
        )
}

fn render_composer_attachment_tray_inner(
    s: ClientStore,
    scope: ComposerScope,
    compact: bool,
    touch: bool,
    embedded: bool,
    show_upload_status_in_header: bool,
) -> View {
    let pending = s.pending_attachments_signal(scope).get_untracked();
    let mut uploads = s.upload_items_signal(scope).get_untracked();
    if scope == ComposerScope::Main {
        for (uid, fname) in s.uploading_files.get_untracked() {
            if !uploads.iter().any(|u| u.id == uid) {
                let mime = crate::media::normalize_upload_mime("", &fname, &[]);
                uploads.push(ComposerUploadItem {
                    id: uid,
                    name: fname,
                    mime,
                    size_bytes: 0,
                    uploaded_bytes: 0,
                    phase: ComposerUploadPhase::Uploading,
                    progress_pct: Some(5),
                    preview_uri: None,
                    error_text: None,
                    retry_bytes: None,
                });
            }
        }
    }
    let stashed_state = crate::media_staging::find_stashed_for_scope_cloned(s, scope)
        .filter(|st| !st.items.is_empty() || st.preparing.is_some());
    if pending.is_empty() && uploads.is_empty() && stashed_state.is_none() {
        return view();
    }

    let stashed_count = stashed_state.as_ref().map_or(0, |st| st.items.len());
    let stashed_preparing = stashed_state.as_ref().and_then(|st| st.preparing.clone());
    let active_count = uploads.iter().filter(|u| u.is_active()).count();
    let failed_count = uploads
        .iter()
        .filter(|u| u.phase == ComposerUploadPhase::Failed)
        .count();
    let total_slot_count = pending.len() + active_count + stashed_count;
    let total_visible = pending.len() + uploads.len() + stashed_count;
    let single_item = total_visible == 1 && stashed_preparing.is_none();
    let show_count = total_slot_count >= 2;
    let count_text = format!("{total_slot_count} / {MAX_ATTACHMENTS_PER_MSG}");
    let stashed_bytes: u64 = stashed_state.as_ref().map_or(0, |st| {
        st.items
            .iter()
            .map(|it| {
                if st.original_quality {
                    it.original_size_bytes
                } else {
                    it.estimated_std_bytes
                }
            })
            .sum()
    });
    let total_bytes: u64 = pending
        .iter()
        .map(|a| a.size_bytes)
        .chain(uploads.iter().map(|u| u.size_bytes))
        .sum::<u64>()
        + stashed_bytes;

    let show_hdr_upload = show_upload_status_in_header && active_count > 0;
    let show_hdr_failed = failed_count > 0;
    let show_hdr_preparing = !show_hdr_upload && stashed_preparing.is_some();
    let show_header_row =
        show_hdr_upload || show_hdr_failed || show_hdr_preparing || show_count || stashed_count > 0;

    let mut shelf_col = ui_col(if touch { 3.0 } else { 4.0 }).w_full();
    if show_header_row {
        let mut left = ui_row(8.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .flex_wrap();
        if show_hdr_upload {
            let hdr_st = active_upload_status_memo(s, scope);
            let hdr_pct = computed(move || hdr_st.get().2.unwrap_or(5));
            left = left.child(
                ui_row(5.5)
                    .test_id("composer-tray-upload-status")
                    .items_center()
                    .child(dynamic(move || {
                        oarchat_progress_ring(
                            hdr_pct.get(),
                            if touch { 13.5 } else { 12.5 },
                            P::accent(),
                            P::line_strong(),
                        )
                    }))
                    .child(
                        text(move || {
                            let _loc = s.locale.get();
                            let (cnt, all_fin, avg_pct) = hdr_st.get();
                            if all_fin {
                                s.tr("composerUploadingFinalizing")
                            } else if let Some(pct) = avg_pct {
                                s.tr_plural(
                                    "composerUploadingSummary",
                                    cnt.max(1) as i64,
                                    &[("percent", &pct.to_string())],
                                )
                            } else {
                                s.tr_plural("composerUploadingSimple", cnt.max(1) as i64, &[])
                            }
                        })
                        .text_size(px(if touch { 12.0 } else { 11.0 }))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(P::ink2())
                        .tabular_nums()
                        .truncate(),
                    ),
            );
        } else if let Some(ref prog) = stashed_preparing {
            let done_s = prog.completed.to_string();
            let total_s = prog.total.max(1).to_string();
            let pct = (prog.fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
            let prog_lbl = format!(
                "{} · {}",
                s.tr("mediaStagingPreparingTitle"),
                s.tr_args(
                    "mediaStagingPreparingProgress",
                    &[("done", &done_s), ("total", &total_s)],
                )
            );
            left = left.child(
                ui_row(5.5)
                    .test_id("composer-tray-preparing-status")
                    .items_center()
                    .child(oarchat_progress_ring(
                        pct.max(8),
                        if touch { 13.5 } else { 12.5 },
                        P::accent(),
                        P::line_strong(),
                    ))
                    .child(
                        ui_txt(
                            prog_lbl,
                            if touch { 12.0 } else { 11.0 },
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )
                        .tabular_nums()
                        .truncate(),
                    ),
            );
        }
        if show_hdr_failed {
            let retryable_failed = uploads
                .iter()
                .any(|u| u.phase == ComposerUploadPhase::Failed && u.retry_bytes.is_some());
            let fail_lbl = s.tr_plural("composerFailedCount", failed_count as i64, &[]);
            let mut fail_row = ui_row(5.0)
                .test_id("composer-tray-failed-status")
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::red()),
                )
                .child(
                    ui_txt(
                        fail_lbl,
                        if touch { 12.0 } else { 11.0 },
                        FontWeight::MEDIUM,
                        P::red(),
                    )
                    .tabular_nums()
                    .truncate(),
                );
            if retryable_failed {
                let retry_all = ui_pressable("composer-retry-all-uploads", move || {
                    if touch {
                        s.trigger_haptic(nsh_core::Haptic::Selection);
                    }
                    crate::live_api_ext::retry_all_failed_uploads(s, scope);
                })
                .min_h(px(if touch { 44.0 } else { 22.0 }))
                .px(px(if touch { 10.0 } else { 8.0 }))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border_1()
                .border_color(P::danger_border())
                .hover(|st| st.bg(P::red_soft()))
                .items_center()
                .justify_center()
                .child(ui_txt(
                    s.tr("composerRetryAllUploads"),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::red(),
                ));
                fail_row = fail_row.child(retry_all);
            }
            left = left.child(fail_row);
        }
        if !show_hdr_upload
            && !show_hdr_failed
            && !show_hdr_preparing
            && total_slot_count >= 1
            && total_bytes > 0
        {
            let sz = format_file_size(total_bytes);
            let sum_lbl = s.tr_plural(
                "composerAttachmentsSummary",
                total_slot_count as i64,
                &[("size", &sz)],
            );
            left = left.child(
                ui_txt(
                    sum_lbl,
                    if touch { 12.0 } else { 11.0 },
                    FontWeight::MEDIUM,
                    P::ink2(),
                )
                .tabular_nums()
                .truncate(),
            );
        }

        let mut right = ui_row(6.0).flex_shrink_0().items_center();
        if let Some(ref st) = stashed_state
            && !st.items.is_empty()
        {
            let is_orig = st.original_quality;
            let sending = st.sending;
            let has_video = st.items.iter().any(|it| it.is_video);
            let orig_total: u64 = st.items.iter().map(|it| it.original_size_bytes).sum();
            let std_total: u64 = st.items.iter().map(|it| it.estimated_std_bytes).sum();
            let savings_pct = (!is_orig)
                .then(|| crate::media_staging::format_savings_pct(orig_total, std_total))
                .flatten();

            let mut pill_row = ui_row(4.5).items_center();
            if is_orig {
                pill_row = pill_row
                    .child(tide_icon(I::Check, 11.0, P::accent()))
                    .child(ui_txt(
                        s.tr("mediaStagingOriginalToggle"),
                        if touch { 11.5 } else { 11.0 },
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    ));
            } else {
                pill_row = pill_row.child(ui_txt(
                    s.tr("mediaStagingStandardMode"),
                    if touch { 11.5 } else { 11.0 },
                    FontWeight::MEDIUM,
                    P::ink2(),
                ));
                if let Some(pct) = savings_pct
                    && !compact
                {
                    let pct_s = pct.to_string();
                    pill_row = pill_row.child(
                        ui_txt(
                            s.tr_args("mediaStagingSavedBadge", &[("pct", &pct_s)]),
                            10.5,
                            FontWeight::SEMIBOLD,
                            P::green_text(),
                        )
                        .tabular_nums(),
                    );
                }
            }

            let quality_capsule = view()
                .h(px(if touch { 28.0 } else { 22.0 }))
                .px(px(if touch { 9.0 } else { 8.0 }))
                .rounded(px(R::FULL))
                .bg(if is_orig {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_1()
                .border_color(if is_orig {
                    P::accent_border()
                } else {
                    P::line()
                })
                .items_center()
                .justify_center()
                .child(pill_row);

            let mut quality_btn = ui_pressable("composer-media-quality-toggle", move || {
                if !sending {
                    if touch {
                        s.trigger_haptic(nsh_core::Haptic::Selection);
                    }
                    crate::media_staging::toggle_stashed_media_quality(s, scope);
                }
            })
            .min_h(px(if touch { 44.0 } else { 22.0 }))
            .items_center()
            .justify_center()
            .child(quality_capsule);
            if !touch {
                quality_btn = quality_btn.tooltip(oarchat_tooltip(move || {
                    SharedString::from(s.tr(if is_orig {
                        "mediaStagingSpecOriginal"
                    } else if has_video {
                        "mediaStagingSpecMixed"
                    } else {
                        "mediaStagingSpecPhotos"
                    }))
                }));
            }
            right = right.child(quality_btn);
        }

        if total_visible >= 2 && !compact {
            let clr_hov = signal(false);
            let clr_btn = ui_pressable("composer-clear-attachments", move || {
                if touch {
                    s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                }
                let channel_id = s.active_channel_id.get_untracked();
                let thread_root_id = (scope == ComposerScope::Thread)
                    .then(|| s.active_thread_root_id.get_untracked())
                    .flatten();
                s.overlay
                    .set(Some(ActiveOverlay::ConfirmClearComposerAttachments {
                        scope,
                        channel_id,
                        thread_root_id,
                    }));
            })
            .min_h(px(if touch { 44.0 } else { 20.0 }))
            .px(px(if touch { 8.0 } else { 5.0 }))
            .rounded(px(5.0))
            .bg(move || [P::transparent(), P::red_soft()][clr_hov.get() as usize])
            .on_mouse_enter(move |_: &MouseEvent| {
                if !touch {
                    clr_hov.set(true);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| clr_hov.set(false))
            .items_center()
            .justify_center()
            .child(
                text(s.t("composerClearAttachments"))
                    .text_size(px(if touch { 12.0 } else { 11.0 }))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || [P::ink3(), P::red()][clr_hov.get() as usize]),
            );
            right = right.child(clr_btn);
        }
        if show_count {
            right = right.child(
                ui_txt(count_text, 11.0, FontWeight::MEDIUM, P::ink3())
                    .test_id("composer-attachment-count")
                    .flex_shrink_0()
                    .tabular_nums(),
            );
        }
        let hdr = ui_row(8.0)
            .w_full()
            .items_center()
            .justify_between()
            .px(px(if !embedded && touch { 2.0 } else { 0.0 }))
            .child(left)
            .child(right);
        shelf_col = shelf_col.child(hdr);
    }

    // Inline over-limit warning when Original quality exceeds workspace upload limit
    if let Some(ref st) = stashed_state
        && !st.items.is_empty()
    {
        let max_bytes = s.effective_max_upload_bytes_untracked();
        if let Some(over_msg) = crate::media_staging::over_limit_message(s, st, max_bytes) {
            let sending = st.sending;
            let warn_bar = ui_row(8.0)
                .test_id("composer-media-over-limit-bar")
                .w_full()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(R::SM))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .items_center()
                .justify_between()
                .child(
                    ui_txt(over_msg, 11.0, FontWeight::MEDIUM, P::amber_text())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
                .child(
                    ui_pressable("composer-media-switch-standard-btn", move || {
                        if !sending {
                            crate::media_staging::set_stashed_media_quality(s, scope, false);
                        }
                    })
                    .flex_shrink_0()
                    .min_h(px(if touch { 44.0 } else { 22.0 }))
                    .px(px(8.0))
                    .rounded(px(R::XS))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::amber_border())
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        s.tr("mediaStagingSwitchToStandard"),
                        11.0,
                        FontWeight::SEMIBOLD,
                        P::amber_text(),
                    )),
                );
            shelf_col = shelf_col.child(warn_bar);
        }
    }

    let item_gap = if touch { 0.0 } else { 8.0 };
    let mut strip = ui_row(item_gap).items_center();
    for att in &pending {
        strip = strip.child(render_staged_attachment_tile(
            s,
            scope,
            att,
            compact,
            touch,
            embedded,
            single_item,
        ));
    }
    for item in &uploads {
        strip = strip.child(render_upload_item_tile(
            s,
            scope,
            item,
            compact,
            touch,
            embedded,
            single_item,
        ));
    }
    if let Some(ref st) = stashed_state {
        for (idx, draft) in st.items.iter().enumerate() {
            strip = strip.child(render_stashed_media_tile(
                s,
                scope,
                idx,
                draft,
                st.original_quality,
                st.sending,
                compact,
                touch,
                embedded,
            ));
        }
        if let Some(ref prog) = st.preparing {
            strip = strip.child(render_stashed_preparing_tile(
                s, scope, prog, compact, touch, embedded,
            ));
        }
    }
    if total_slot_count < MAX_ATTACHMENTS_PER_MSG && stashed_preparing.is_none() {
        strip = strip.child(render_add_more_tail_tile(s, scope, compact, touch));
    }

    let sc = scroll()
        .horizontal()
        .bounces(false)
        .oarchat_horizontal_scroll()
        .test_id("composer-attachment-tray")
        .flex_1()
        .min_w(px(0.0))
        .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
        .child(strip);
    let strip_row = ui_row(0.0).w_full().items_center().child(sc);
    shelf_col = shelf_col.child(strip_row);

    let shelf = view().test_id("composer-attachment-shelf").w_full();
    if embedded {
        let (px_h, pt_v, pb_v) = if compact {
            (9.0, if show_header_row { 6.0 } else { 4.0 }, 7.0)
        } else {
            (12.0, if show_header_row { 8.0 } else { 5.0 }, 9.0)
        };
        shelf
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .px(px(px_h))
            .pt(px(pt_v))
            .pb(px(pb_v))
            .child(shelf_col)
    } else {
        shelf
            .pt(px(if show_header_row { 2.0 } else { 0.0 }))
            .pb(px(4.0))
            .child(shelf_col)
    }
}

/// Clears staged attachments & active uploads ONLY if the composer scope has NOT
/// switched to a different channel or thread root since the confirm dialog opened.
pub(crate) fn confirm_clear_composer_attachments_if_scoped_matches(
    s: ClientStore,
    scope: ComposerScope,
    expected_channel_id: Uuid,
    expected_thread_root_id: Option<Uuid>,
) -> bool {
    if s.active_channel_id.get_untracked() != expected_channel_id {
        return false;
    }
    if scope == ComposerScope::Thread
        && s.active_thread_root_id.get_untracked() != expected_thread_root_id
    {
        return false;
    }
    s.discard_composer_attachments_and_uploads(scope);
    true
}

/// Centered destructive confirmation dialog (Cancel autofocus per AGENTS.md) before
/// bulk-cancelling active uploads and clearing staged composer attachments.
pub(crate) fn overlay_confirm_clear_composer_attachments(
    s: ClientStore,
    scope: ComposerScope,
    expected_channel_id: Uuid,
    expected_thread_root_id: Option<Uuid>,
    vp: ViewportProfile,
) -> View {
    let close = move || s.overlay.set(None);
    oarchat_confirm_dialog(
        "confirm-clear-composer-attachments",
        &s.tr("composerClearAttachmentsConfirmTitle"),
        &s.tr("composerClearAttachmentsConfirmBody"),
        s.t("cancel"),
        s.t("composerClearAttachments"),
        true,
        vp,
        close,
        move || {
            s.overlay.set(None);
            let _ = confirm_clear_composer_attachments_if_scoped_matches(
                s,
                scope,
                expected_channel_id,
                expected_thread_root_id,
            );
        },
    )
}
