//! Quiet Precision v5.0 Desktop & Mobile UI for multi-format file previews.

use super::{
    ArchiveKind, DiffLineKind, DocBlock, FilePreviewDecodeError, ParsedArchive, ParsedDiff,
    ParsedFilePreview, ParsedPdfDoc, ParsedSlideDeck, ParsedSpreadsheet, ParsedStructuredData,
    ParsedSvg, ParsedWordDoc, PreviewFormat, RenderedPageBitmap, StructuredNode, StructuredValue,
    classify_preview_format, decode_text_preview, friendly_format_label_key, parsers,
    spreadsheet_col_letter,
};
use crate::state::{ActiveOverlay, ClientStore, FileOriginInfo, PreviewOrigin};
use crate::{attachments as att, live_api, live_api_ext as ext, message_stream as ms};
use nsh_base::data_table::ColumnFixed;
use nsh_base::text_view::{Block, CodeBlock, Document, text_view};
use nsh_core::element::{ImageSrc, input};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies as F, TideRadius as R};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as Ic,
    ViewportProfile, enter_dialog, enter_surface_fade, fade_backdrop, oarchat_button,
    oarchat_tooltip, skeleton_pulse, tide_icon as ico, ui_col, ui_pressable, ui_row, ui_txt,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

const SB: FontWeight = FontWeight::SEMIBOLD;
const MED: FontWeight = FontWeight::MEDIUM;
const MAX_PREVIEW_SEARCH_RESULTS: usize = 400;

/// Zero-copy `AsRef<[u8]>` wrapper around `Arc<Vec<u8>>` so PDF/SVG/DOCX/PPTX zoom &
/// re-renders pass pixel buffers to `ImageSrc::rgba` without cloning multi-MB RGBA vecs.
#[derive(Clone)]
struct SharedRgba(Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedRgba {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

trait ViewCenterExt {
    fn center(self) -> Self;
}
impl ViewCenterExt for View {
    fn center(self) -> Self {
        self.items_center().justify_center()
    }
}

fn abs0() -> View {
    view().absolute().inset(px(0.0))
}

fn txt(t: impl Into<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(t.into()).text_size(px(sz)).text_color(c)
}

fn grow_col(gap: f32) -> View {
    ui_col(gap).flex_1().min_w(px(0.0))
}

fn copy_text_checked(s: ClientStore, payload: String, ok_msg: String) {
    s.copy_text_with_toast(payload, ok_msg);
}

fn tool_btn(
    id: &str,
    icon: Ic,
    tip: impl Fn() -> SharedString + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    touch_sized: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let (ext_sz, isz, rad) = if touch_sized {
        (44.0, 18.0, R::MD)
    } else {
        (30.0, 15.0, R::SM)
    };
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(ext_sz))
        .h(px(ext_sz))
        .rounded(px(rad))
        .bg(move || [P::transparent(), P::accent_soft()][active() as usize])
        .hover(move |st| st.bg(move || [P::subtle(), P::accent_soft()][active() as usize]))
        .tooltip(oarchat_tooltip(tip))
        .center()
        .child(ico(icon, isz, move || {
            [P::ink2(), P::accent()][active() as usize]
        }))
}

fn mini_pill_btn(
    id: &str,
    icon: Ic,
    tip: impl Fn() -> SharedString + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .hover(|st| st.bg(P::well()))
        .tooltip(oarchat_tooltip(tip))
        .center()
        .child(ico(icon, 13.0, P::ink2()))
}

fn segmented_toggle(
    s: ClientStore,
    selected: Signal<usize>,
    left_key: &'static str,
    right_key: &'static str,
    touch_sized: bool,
) -> View {
    let tab = |id: &str, idx: usize, key: &'static str| {
        let mut b = ui_pressable(id, move || selected.set(idx))
            .px(px([9.0, 12.0][touch_sized as usize]))
            .py(px([4.0, 0.0][touch_sized as usize]))
            .rounded(px(6.0))
            .bg(move || [P::transparent(), P::surface()][(selected.get() == idx) as usize])
            .border_1()
            .border_color(move || [P::transparent(), P::line()][(selected.get() == idx) as usize])
            .hover(move |st| {
                st.bg(move || [P::subtle(), P::surface()][(selected.get() == idx) as usize])
            })
            .center();
        if touch_sized {
            b = b.min_h(px(44.0));
        }
        b.child(
            ui_txt(s.t(key), [11.0, 13.0][touch_sized as usize], SB, P::ink3())
                .text_color(move || [P::ink3(), P::ink()][(selected.get() == idx) as usize]),
        )
    };
    ui_row(2.0)
        .test_id("file-preview-mode-toggle")
        .flex_shrink_0()
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tab("file-preview-tab-preview", 0, left_key))
        .child(tab("file-preview-tab-source", 1, right_key))
}

fn privacy_badge(s: ClientStore) -> View {
    view()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(R::FULL))
        .bg(P::green_soft())
        .child(ui_txt(
            s.t("nshFilePreviewLocalDecodeBadge"),
            10.0,
            MED,
            P::green_text(),
        ))
}

fn loading_skeleton_view(s: ClientStore, full_bleed_mobile: bool) -> View {
    let rm = s.viewport.get_untracked().reduce_motion;
    let line = |indent: f32, width_pct: f32, h: f32| {
        view().w_full().pl(px(indent)).child(
            view()
                .w(relative(width_pct))
                .h(px(h))
                .rounded(px(4.5))
                .bg(P::well()),
        )
    };
    let doc_skel = ui_col(10.0)
        .w_full()
        .max_w(px(680.0))
        .child(
            ui_row(10.0)
                .w_full()
                .pb(px(6.0))
                .child(
                    view()
                        .w(relative(0.42))
                        .h(px(16.0))
                        .rounded(px(5.0))
                        .bg(P::well()),
                )
                .child(
                    view()
                        .w(px(56.0))
                        .h(px(14.0))
                        .rounded(px(R::FULL))
                        .bg(P::subtle()),
                ),
        )
        .child(line(0.0, 0.92, 11.0))
        .child(line(0.0, 0.84, 11.0))
        .child(line(0.0, 0.62, 11.0))
        .child(
            ui_col(8.0)
                .w_full()
                .my(px(4.0))
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(line(0.0, 0.56, 10.5))
                .child(line(16.0, 0.78, 10.5))
                .child(line(16.0, 0.66, 10.5))
                .child(line(0.0, 0.34, 10.5)),
        )
        .child(line(0.0, 0.88, 11.0))
        .child(line(0.0, 0.72, 11.0));
    view()
        .test_id("file-preview-loading")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .items_center()
        .px(px([36.0, 16.0][full_bleed_mobile as usize]))
        .py(px([24.0, 16.0][full_bleed_mobile as usize]))
        .gap(px(16.0))
        .child(skeleton_pulse(doc_skel, rm))
        .child(txt(s.t("mediaLoadingPreview"), 12.0, P::ink3()))
}

fn status_footer(
    s: ClientStore,
    full_bleed_mobile: bool,
    left_txt: impl Into<SharedString>,
    right_txt: impl Into<SharedString>,
) -> View {
    ui_row(10.0)
        .w_full()
        .min_h(px(30.0))
        .px(px(14.0))
        .pt(px(5.0))
        .pb(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_bottom
            } else {
                5.0
            })
        })
        .bg(P::paper2())
        .border_t_1()
        .border_color(P::line())
        .justify_between()
        .child(
            txt(left_txt, 11.0, P::ink3())
                .tabular_nums()
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(
            txt(right_txt, 11.0, P::ink3())
                .tabular_nums()
                .flex_shrink_0(),
        )
}

#[derive(Clone, Copy)]
struct ArchiveSubSignals {
    sheet_idx: Signal<usize>,
    sheet_sort: Signal<Option<nsh_base::DataTableSort>>,
    sheet_cell: Signal<Option<(usize, usize)>>,
    doc_toc_open: Signal<bool>,
    doc_active_toc: Signal<Option<usize>>,
    slide_idx: Signal<usize>,
    slide_notes_open: Signal<bool>,
    pdf_page_idx: Signal<usize>,
    pdf_zoom_pct: Signal<u32>,
    pdf_thumbs_open: Signal<bool>,
    pdf_page_cache: Signal<HashMap<(usize, u32), Option<RenderedPageBitmap>>>,
    pdf_rendering_key: Signal<Option<(usize, u32)>>,
    svg_bg_mode: Signal<u8>,
    svg_zoom_pct: Signal<u32>,
    collapsed_json_paths: Signal<HashSet<String>>,
    sub_search_query: Signal<String>,
}

impl ArchiveSubSignals {
    fn new() -> Self {
        Self {
            sheet_idx: signal(0usize),
            sheet_sort: signal(None),
            sheet_cell: signal(None),
            doc_toc_open: signal(false),
            doc_active_toc: signal(None),
            slide_idx: signal(0usize),
            slide_notes_open: signal(true),
            pdf_page_idx: signal(0usize),
            pdf_zoom_pct: signal(100u32),
            pdf_thumbs_open: signal(false),
            pdf_page_cache: signal(HashMap::new()),
            pdf_rendering_key: signal(None),
            svg_bg_mode: signal(0u8),
            svg_zoom_pct: signal(100u32),
            collapsed_json_paths: signal(HashSet::new()),
            sub_search_query: signal(String::new()),
        }
    }

    fn reset(self) {
        self.sheet_idx.set(0);
        self.sheet_sort.set(None);
        self.sheet_cell.set(None);
        self.doc_toc_open.set(false);
        self.doc_active_toc.set(None);
        self.slide_idx.set(0);
        self.slide_notes_open.set(true);
        self.pdf_page_idx.set(0);
        self.pdf_zoom_pct.set(100);
        self.pdf_thumbs_open.set(false);
        self.pdf_page_cache.set(HashMap::new());
        self.pdf_rendering_key.set(None);
        self.svg_bg_mode.set(0);
        self.svg_zoom_pct.set(100);
        self.collapsed_json_paths.set(HashSet::new());
        self.sub_search_query.set(String::new());
    }
}

/// Renders the upgraded multi-format FilePreview overlay for both Desktop and Mobile.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_file_preview_overlay(
    s: ClientStore,
    p: ViewportProfile,
    fid: Option<Uuid>,
    name: String,
    mime: String,
    sz_b: u64,
    snip: String,
    origin: Option<PreviewOrigin>,
    on_jump_origin: impl Fn(FileOriginInfo) + Clone + 'static,
) -> View {
    let badge = att::file_badge_style(&name, &mime);
    let full_bleed_mobile = p.is_compact_overlay();
    let fmt = classify_preview_format(&name, &mime);
    let is_md = fmt == PreviewFormat::Markdown;
    let is_structured_or_table_or_svg = matches!(
        fmt,
        PreviewFormat::DelimitedTable | PreviewFormat::VectorSvg | PreviewFormat::StructuredData
    );
    let supports_source_toggle = is_md || is_structured_or_table_or_svg;
    let supports_search = matches!(
        fmt,
        PreviewFormat::Spreadsheet
            | PreviewFormat::DelimitedTable
            | PreviewFormat::WordDocument
            | PreviewFormat::ArchiveTree
            | PreviewFormat::StructuredData
            | PreviewFormat::UnifiedDiff
            | PreviewFormat::Markdown
            | PreviewFormat::CodeOrText
    );
    let clang = att::code_language_for_filename(&name);
    let friendly_type = s.tr(friendly_format_label_key(&name, &mime));

    let view_mode = signal(0usize);
    let wrap_lines = signal(true);
    let copied_ok = signal(false);
    let search_query = signal(String::new());
    let search_ref = element_ref();
    let mobile_search_open = signal(false);

    // Format-specific interactive signals
    let active_sheet_idx = signal(0usize);
    let sheet_sort: Signal<Option<nsh_base::DataTableSort>> = signal(None);
    let selected_cell: Signal<Option<(usize, usize)>> = signal(None);
    let doc_toc_open = signal(!full_bleed_mobile);
    let doc_active_toc: Signal<Option<usize>> = signal(None);
    let slide_idx = signal(0usize);
    let slide_notes_open = signal(true);
    let pdf_page_idx = signal(0usize);
    let pdf_zoom_pct = signal(100u32);
    let pdf_thumbs_open = signal(!full_bleed_mobile);
    let pdf_page_cache: Signal<HashMap<(usize, u32), Option<RenderedPageBitmap>>> =
        signal(HashMap::new());
    let pdf_rendering_key: Signal<Option<(usize, u32)>> = signal(None);
    let svg_bg_mode = signal(0u8); // 0 = neutral, 1 = light, 2 = dark
    let svg_zoom_pct = signal(100u32);
    let collapsed_json_paths: Signal<HashSet<String>> = signal(HashSet::new());
    let archive_selected_path: Signal<Option<String>> = signal(None);
    let archive_sub_preview: ArchiveSubPreviewSignal = signal(None);
    let archive_sub_loading = signal(false);
    let archive_sub_signals = ArchiveSubSignals::new();

    let sub = if sz_b > 0 {
        format!("{} \u{00B7} {}", friendly_type, att::format_file_size(sz_b))
    } else {
        friendly_type.clone()
    };

    let close_cb = move || s.overlay.set(None);
    let resolved_origin = s.resolve_file_origin(fid, origin);
    let has_origin = resolved_origin.is_some();
    let origin_channel_name = resolved_origin
        .as_ref()
        .map(|o| o.channel_name.clone())
        .unwrap_or_default();
    let jump_cb = {
        let on_jump = on_jump_origin.clone();
        move || {
            if let Some(orig) = s.resolve_file_origin(fid, origin) {
                on_jump(orig);
            }
        }
    };
    let (n_dl, m_dl) = (name.clone(), mime.clone());
    let dl_cb = move || {
        if let Some(id) = fid {
            ext::save_file_to_device(s, id, Some(n_dl.clone()), Some(m_dl.clone()));
        }
    };
    let (n_sh, m_sh) = (name.clone(), mime.clone());
    let share_cb = move || {
        if let Some(id) = fid {
            ext::share_file_native(s, id, Some(n_sh.clone()), Some(m_sh.clone()));
        }
    };
    let allow_open_ext = if cfg!(target_arch = "wasm32") {
        ext::is_web_tab_previewable(&name, &mime)
    } else {
        ext::is_safe_system_open_file(&name, &mime)
    };
    let (n_ex, m_ex) = (name.clone(), mime.clone());
    let ext_cb = move || {
        if let Some(id) = fid {
            ext::open_file_with_system_app(s, id, Some(n_ex.clone()), Some(m_ex.clone()));
        }
    };
    let (n_fw, m_fw) = (name.clone(), mime.clone());
    let fwd_cb = move || {
        if let Some(id) = fid {
            s.overlay.set(Some(ActiveOverlay::ForwardAttachment {
                file_id: id,
                name: n_fw.clone(),
                mime: m_fw.clone(),
                size_bytes: sz_b,
                width: None,
                height: None,
                thumbhash: None,
            }));
        }
    };

    let modal_owner = nsh_core::prelude::Owner::current();
    let modal_alive: Stored<bool> = stored(true);
    let copy_gen: Stored<u64> = stored(0);
    let snip_cp = snip.clone();
    let copy_cb = move || {
        let content = if let Some(parsed) = fid.and_then(|id| {
            s.file_preview_parsed
                .get_untracked()
                .and_then(|(k, v)| (k == id).then_some(v))
        }) {
            extract_copyable_text(
                &parsed,
                active_sheet_idx.get_untracked(),
                selected_cell.get_untracked(),
            )
        } else {
            fid.and_then(|id| {
                s.file_preview_content
                    .get_untracked()
                    .and_then(|(k, b)| (k == id).then_some(b))
            })
            .unwrap_or_else(|| snip_cp.clone())
        };
        if content.is_empty() {
            return;
        }
        copy_text_checked(s, content, s.tr("nshToastCopiedFileDetail"));
        let g = copy_gen.with(|c| {
            *c = c.wrapping_add(1);
            *c
        });
        copied_ok.set(true);
        modal_owner.run(|| {
            drop(nsh_core::prelude::spawn(async move {
                nsh_core::prelude::timer(std::time::Duration::from_secs(2)).await;
                if copy_gen.try_with(|c| *c == g) == Some(true) {
                    copied_ok.try_set(false);
                }
            }));
        });
    };

    // Keyboard shortcuts: Cmd/Ctrl+F search, Left/Right for PPTX slides & PDF pages
    if !full_bleed_mobile {
        let key_opts = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        if supports_search {
            on_key_with("cmd+f", key_opts, move |_| search_ref.focus());
            on_key_with("ctrl+f", key_opts, move |_| search_ref.focus());
        }
        if matches!(fmt, PreviewFormat::SlideDeck | PreviewFormat::PdfDocument) {
            on_key_with("left", key_opts, move |_| {
                if fmt == PreviewFormat::SlideDeck {
                    slide_idx.update(|i| *i = i.saturating_sub(1));
                } else {
                    pdf_page_idx.update(|i| *i = i.saturating_sub(1));
                }
            });
            on_key_with("right", key_opts, move |_| {
                let parsed = fid.and_then(|id| {
                    s.file_preview_parsed
                        .get_untracked()
                        .and_then(|(k, v)| (k == id).then_some(v))
                });
                if let Some(p_doc) = parsed {
                    match p_doc.as_ref() {
                        ParsedFilePreview::SlideDeck(deck) if !deck.slides.is_empty() => {
                            slide_idx.update(|i| *i = (*i + 1).min(deck.slides.len() - 1));
                        }
                        ParsedFilePreview::Pdf(pdf) if pdf.page_count > 0 => {
                            pdf_page_idx.update(|i| *i = (*i + 1).min(pdf.page_count - 1));
                        }
                        _ => {}
                    }
                }
            });
        }
    }

    // Reactive helper: resolves effective ParsedFilePreview (from store or off-thread fallback).
    // Never blocks the UI/Engine thread with heavy `resvg` / large CSV / JSON parsing.
    let name_for_parse = name.clone();
    let mime_for_parse = mime.clone();
    let snip_for_parse = snip.clone();
    let async_fallback_parsed: Signal<Option<(usize, Arc<ParsedFilePreview>)>> = signal(None);
    let async_fallback_gen: Stored<u64> = stored(0);
    const INLINE_FALLBACK_PARSE_MAX_BYTES: usize = 4096;

    {
        let n_eff = name.clone();
        let m_eff = mime.clone();
        let sn_eff = snip.clone();
        effect(move || {
            if let Some(id) = fid {
                if s.file_preview_parsed.get().is_some_and(|(k, _)| k == id)
                    || s.file_preview_loading_id.get() == Some(id)
                {
                    return;
                }
            }
            if !fmt.is_text_based()
                || fmt == PreviewFormat::Markdown
                || fmt == PreviewFormat::CodeOrText
            {
                return;
            }
            let text_src = fid
                .and_then(|id| {
                    s.file_preview_content
                        .get()
                        .and_then(|(k, b)| (k == id).then_some(b))
                })
                .unwrap_or_else(|| sn_eff.clone());
            let needs_async_fallback =
                fmt == PreviewFormat::VectorSvg || text_src.len() > INLINE_FALLBACK_PARSE_MAX_BYTES;
            if text_src.trim().is_empty() || !needs_async_fallback {
                return;
            }
            let text_len = text_src.len();
            if async_fallback_parsed
                .with_untracked(|cur| cur.as_ref().is_some_and(|(l, _)| *l == text_len))
            {
                return;
            }
            let req_gen = async_fallback_gen.with(|g| {
                *g = g.wrapping_add(1);
                *g
            });
            let (n_bg, m_bg) = (n_eff.clone(), m_eff.clone());
            modal_owner.run(|| {
                live_api::spawn_app(async move {
                    #[cfg(not(target_arch = "wasm32"))]
                    let parsed = nsh_core::prelude::blocking(move || {
                        decode_text_preview(&n_bg, &m_bg, &text_src).map(Arc::new)
                    })
                    .await
                    .ok()
                    .flatten();
                    #[cfg(target_arch = "wasm32")]
                    let parsed = decode_text_preview(&n_bg, &m_bg, &text_src).map(Arc::new);
                    if modal_alive.try_with(|v| *v) == Some(true)
                        && async_fallback_gen.try_with(|g| *g == req_gen) == Some(true)
                    {
                        let _ = async_fallback_parsed.try_set(parsed.map(|p| (text_len, p)));
                    }
                });
            });
        });
    }

    let resolved_parsed = computed(move || -> Option<Arc<ParsedFilePreview>> {
        if let Some(id) = fid
            && let Some((k, v)) = s.file_preview_parsed.get()
            && k == id
        {
            return Some(v);
        }
        if let Some(id) = fid
            && s.file_preview_loading_id.get() == Some(id)
        {
            return None;
        }
        if fmt.is_text_based() && fmt != PreviewFormat::Markdown && fmt != PreviewFormat::CodeOrText
        {
            let text_src = fid
                .and_then(|id| {
                    s.file_preview_content
                        .get()
                        .and_then(|(k, b)| (k == id).then_some(b))
                })
                .unwrap_or_else(|| snip_for_parse.clone());
            if text_src.trim().is_empty() {
                return None;
            }
            let needs_async_fallback =
                fmt == PreviewFormat::VectorSvg || text_src.len() > INLINE_FALLBACK_PARSE_MAX_BYTES;
            if needs_async_fallback {
                return async_fallback_parsed
                    .get()
                    .and_then(|(l, v)| (l == text_src.len()).then_some(v));
            }
            if let Some(parsed) = decode_text_preview(&name_for_parse, &mime_for_parse, &text_src) {
                return Some(Arc::new(parsed));
            }
        }
        None
    });

    let has_loaded_rich = computed(move || resolved_parsed.get().is_some());
    let snip_is_empty = snip.is_empty();
    let is_currently_loading = computed(move || {
        let Some(id) = fid else {
            return false;
        };
        if s.file_preview_loading_id.get() == Some(id) {
            return true;
        }
        if fmt.is_text_based() && s.is_live_connected() {
            let loaded = s.file_preview_content.get().is_some_and(|(k, _)| k == id);
            !loaded && snip_is_empty && !has_loaded_rich.get()
        } else {
            false
        }
    });

    let decode_err_memo = computed(move || {
        fid.and_then(|id| {
            s.file_preview_error
                .get()
                .and_then(|(k, e)| (k == id).then_some(e))
        })
    });

    // Whether the file actually renders an inline preview body vs fallback info card
    let inline_active = computed(move || {
        if !fmt.is_supported() {
            return false;
        }
        if decode_err_memo.get().is_some() {
            return false;
        }
        if fmt.is_binary_rich() {
            has_loaded_rich.get() || is_currently_loading.get()
        } else {
            sz_b <= fmt.max_download_bytes() as u64
        }
    });

    // ── Header Bar ───────────────────────────────────────────────────────────
    let emblem = att::file_emblem_box(&badge, full_bleed_mobile, true);
    let title_col = grow_col(2.0)
        .overflow_hidden()
        .child(
            ui_txt(
                if name.trim().is_empty() {
                    s.tr("attachment")
                } else {
                    name.clone()
                },
                14.0,
                SB,
                P::ink(),
            )
            .truncate(),
        )
        .child(
            ui_row(6.0)
                .items_center()
                .child(txt(sub.clone(), 11.0, P::ink3()).tabular_nums().truncate())
                .child(when(
                    move || !full_bleed_mobile && has_loaded_rich.get(),
                    move || privacy_badge(s),
                )),
        );

    let mut hdr = ui_row(0.0)
        .test_id("file-preview-header")
        .w_full()
        .min_h(px([50.0, 52.0][full_bleed_mobile as usize]))
        .pl(move || {
            px(if full_bleed_mobile {
                12.0 + s.viewport_chrome_memo.get().safe_left
            } else {
                16.0
            })
        })
        .pr(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_right
            } else {
                16.0
            })
        })
        .pt(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_top
            } else {
                10.0
            })
        })
        .pb(px([10.0, 6.0][full_bleed_mobile as usize]))
        .bg(P::paper2())
        .border_b_1()
        .border_color(P::line())
        .child(emblem)
        .child(view().w(px(11.0)).flex_shrink_0())
        .child(title_col)
        .child(view().w(px(8.0)).flex_shrink_0());

    if !full_bleed_mobile {
        // Format-specific header tools (segmented toggle, TOC, PPT/PDF pager, wrap, copy)
        if supports_source_toggle {
            let left_key = match fmt {
                PreviewFormat::DelimitedTable => "nshFilePreviewTabTable",
                PreviewFormat::StructuredData => "nshFilePreviewTabTree",
                _ => "nshFilePreviewTabPreview",
            };
            hdr = hdr.child(when(
                move || inline_active.get(),
                move || {
                    view().flex_shrink_0().mr(px(6.0)).child(segmented_toggle(
                        s,
                        view_mode,
                        left_key,
                        "nshFilePreviewTabSource",
                        false,
                    ))
                },
            ));
        }

        // Word TOC toggle
        if fmt == PreviewFormat::WordDocument {
            hdr = hdr.child(when(
                move || has_loaded_rich.get(),
                move || {
                    view().flex_shrink_0().mr(px(4.0)).child(tool_btn(
                        "file-preview-toc-toggle",
                        Ic::PanelLeft,
                        move || SharedString::from(s.tr("nshFilePreviewOutlineToggle")),
                        move || doc_toc_open.get(),
                        false,
                        move || doc_toc_open.set(!doc_toc_open.get_untracked()),
                    ))
                },
            ));
        }

        // PowerPoint slide counter & notes toggle
        if fmt == PreviewFormat::SlideDeck {
            hdr = hdr.child(when(
                move || has_loaded_rich.get(),
                move || {
                    ui_row(4.0)
                        .flex_shrink_0()
                        .mr(px(6.0))
                        .child(
                            ui_row(2.0)
                                .flex_shrink_0()
                                .px(px(3.0))
                                .py(px(2.0))
                                .rounded(px(8.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(mini_pill_btn(
                                    "file-preview-slide-prev",
                                    Ic::ChevronLeft,
                                    move || SharedString::from(s.tr("nshFilePreviewPrevSlide")),
                                    move || slide_idx.update(|i| *i = i.saturating_sub(1)),
                                ))
                                .child(dynamic(move || {
                                    let total = resolved_parsed
                                        .get()
                                        .and_then(|p| match p.as_ref() {
                                            ParsedFilePreview::SlideDeck(d) => Some(d.slides.len()),
                                            _ => None,
                                        })
                                        .unwrap_or(1);
                                    let cur = (slide_idx.get() + 1).min(total.max(1));
                                    ui_txt(format!("{cur} / {total}"), 11.0, SB, P::ink2())
                                        .tabular_nums()
                                        .px(px(4.0))
                                }))
                                .child(mini_pill_btn(
                                    "file-preview-slide-next",
                                    Ic::ChevronRight,
                                    move || SharedString::from(s.tr("nshFilePreviewNextSlide")),
                                    move || {
                                        let total = resolved_parsed
                                            .get_untracked()
                                            .and_then(|p| match p.as_ref() {
                                                ParsedFilePreview::SlideDeck(d) => {
                                                    Some(d.slides.len())
                                                }
                                                _ => None,
                                            })
                                            .unwrap_or(1);
                                        if total > 0 {
                                            slide_idx.update(|i| *i = (*i + 1).min(total - 1));
                                        }
                                    },
                                )),
                        )
                        .child(tool_btn(
                            "file-preview-notes-toggle",
                            Ic::FileText,
                            move || SharedString::from(s.tr("nshFilePreviewSpeakerNotes")),
                            move || slide_notes_open.get(),
                            false,
                            move || slide_notes_open.set(!slide_notes_open.get_untracked()),
                        ))
                },
            ));
        }

        // PDF sidebar, page nav, zoom controls
        if fmt == PreviewFormat::PdfDocument {
            hdr = hdr.child(when(
                move || has_loaded_rich.get(),
                move || {
                    ui_row(4.0)
                        .flex_shrink_0()
                        .mr(px(6.0))
                        .child(tool_btn(
                            "file-preview-pdf-thumbs-toggle",
                            Ic::PanelLeft,
                            move || SharedString::from(s.tr("nshFilePreviewPagesSidebar")),
                            move || pdf_thumbs_open.get(),
                            false,
                            move || pdf_thumbs_open.set(!pdf_thumbs_open.get_untracked()),
                        ))
                        .child(
                            ui_row(2.0)
                                .flex_shrink_0()
                                .px(px(3.0))
                                .py(px(2.0))
                                .rounded(px(8.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(mini_pill_btn(
                                    "file-preview-pdf-prev",
                                    Ic::ChevronLeft,
                                    move || SharedString::from(s.tr("nshFilePreviewPrevPage")),
                                    move || pdf_page_idx.update(|i| *i = i.saturating_sub(1)),
                                ))
                                .child(dynamic(move || {
                                    let total = resolved_parsed
                                        .get()
                                        .and_then(|p| match p.as_ref() {
                                            ParsedFilePreview::Pdf(d) => Some(d.page_count),
                                            _ => None,
                                        })
                                        .unwrap_or(1);
                                    let cur = (pdf_page_idx.get() + 1).min(total.max(1));
                                    ui_txt(format!("{cur} / {total}"), 11.0, SB, P::ink2())
                                        .tabular_nums()
                                        .px(px(4.0))
                                }))
                                .child(mini_pill_btn(
                                    "file-preview-pdf-next",
                                    Ic::ChevronRight,
                                    move || SharedString::from(s.tr("nshFilePreviewNextPage")),
                                    move || {
                                        let total = resolved_parsed
                                            .get_untracked()
                                            .and_then(|p| match p.as_ref() {
                                                ParsedFilePreview::Pdf(d) => Some(d.page_count),
                                                _ => None,
                                            })
                                            .unwrap_or(1);
                                        if total > 0 {
                                            pdf_page_idx.update(|i| *i = (*i + 1).min(total - 1));
                                        }
                                    },
                                )),
                        )
                        .child(
                            ui_row(2.0)
                                .flex_shrink_0()
                                .px(px(3.0))
                                .py(px(2.0))
                                .rounded(px(8.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(mini_pill_btn(
                                    "file-preview-pdf-zoom-out",
                                    Ic::Minus,
                                    move || SharedString::from(s.tr("nshFilePreviewZoomOut")),
                                    move || {
                                        pdf_zoom_pct.update(|z| *z = z.saturating_sub(25).max(75));
                                    },
                                ))
                                .child(dynamic(move || {
                                    ui_txt(format!("{}%", pdf_zoom_pct.get()), 11.0, SB, P::ink2())
                                        .tabular_nums()
                                        .px(px(4.0))
                                }))
                                .child(mini_pill_btn(
                                    "file-preview-pdf-zoom-in",
                                    Ic::Plus,
                                    move || SharedString::from(s.tr("nshFilePreviewZoomIn")),
                                    move || {
                                        pdf_zoom_pct.update(|z| *z = (*z + 25).min(200));
                                    },
                                )),
                        )
                },
            ));
        }

        // Wrap toggle (shown in Source / PlainText / Code modes)
        hdr = hdr.child(when(
            move || {
                inline_active.get()
                    && (fmt == PreviewFormat::CodeOrText
                        || (supports_source_toggle && view_mode.get() == 1))
            },
            move || {
                view().flex_shrink_0().mr(px(4.0)).child(tool_btn(
                    "file-preview-wrap-toggle",
                    Ic::WrapText,
                    move || SharedString::from(s.tr("nshFilePreviewWrapLines")),
                    move || wrap_lines.get(),
                    false,
                    move || wrap_lines.set(!wrap_lines.get_untracked()),
                ))
            },
        ));

        // Copy content button (for text, spreadsheet cell, word doc, svg, json, diff)
        let cp_d = copy_cb.clone();
        hdr = hdr.child(when(
            move || {
                inline_active.get()
                    && !matches!(fmt, PreviewFormat::PdfDocument | PreviewFormat::ArchiveTree)
            },
            move || {
                let cp_inner = cp_d.clone();
                view().flex_shrink_0().mr(px(4.0)).child(dynamic(move || {
                    let ok = copied_ok.get();
                    tool_btn(
                        "file-preview-copy",
                        if ok { Ic::Check } else { Ic::Copy },
                        move || {
                            SharedString::from(s.tr(if copied_ok.get() {
                                "copiedShortLabel"
                            } else {
                                "nshCopyContent"
                            }))
                        },
                        move || copied_ok.get(),
                        false,
                        cp_inner.clone(),
                    )
                }))
            },
        ));

        // Universal actions
        if has_origin {
            hdr = hdr
                .child(tool_btn(
                    "file-preview-jump-origin",
                    Ic::Chat,
                    move || SharedString::from(s.tr("mediaJumpToMessageAction")),
                    || false,
                    false,
                    jump_cb.clone(),
                ))
                .child(view().w(px(4.0)).flex_shrink_0());
        }
        if fid.is_some() {
            let (dl_d, ex_d) = (dl_cb.clone(), ext_cb.clone());
            hdr = hdr.child(tool_btn(
                "file-preview-download",
                Ic::Download,
                move || SharedString::from(s.tr("downloadFile")),
                || false,
                false,
                dl_d,
            ));
            if allow_open_ext {
                hdr = hdr.child(view().w(px(4.0)).flex_shrink_0()).child(tool_btn(
                    "file-preview-open-external",
                    Ic::ExternalLink,
                    move || SharedString::from(s.tr("mediaOpenWithSystemApp")),
                    || false,
                    false,
                    ex_d,
                ));
            }
            hdr = hdr.child(view().w(px(6.0)).flex_shrink_0());
        }
    } else if supports_search {
        // Mobile header search toggle (44pt)
        hdr = hdr.child(when(
            move || inline_active.get(),
            move || {
                tool_btn(
                    "file-preview-mobile-search-toggle",
                    Ic::Search,
                    move || SharedString::from(s.tr("mediaFileSearchPlaceholder")),
                    move || mobile_search_open.get(),
                    true,
                    move || {
                        let next = !mobile_search_open.get_untracked();
                        mobile_search_open.set(next);
                        if !next {
                            search_query.set(String::new());
                        }
                    },
                )
            },
        ));
    }

    hdr = hdr.child(tool_btn(
        "file-preview-close",
        Ic::Close,
        move || SharedString::from(s.tr("close")),
        || false,
        full_bleed_mobile,
        close_cb,
    ));

    // ── Search Bar (Desktop always when applicable; Mobile on toggle) ────────
    let snip_s = snip.clone();
    let search_bar = when(
        move || {
            if !supports_search || !inline_active.get() {
                return false;
            }
            if full_bleed_mobile && !mobile_search_open.get() {
                return false;
            }
            match fmt {
                PreviewFormat::Markdown => view_mode.get() == 1,
                PreviewFormat::VectorSvg => view_mode.get() == 1,
                _ => true,
            }
        },
        move || {
            let snip_c = snip_s.clone();
            let match_count = computed(move || {
                let q = search_query.get();
                let qt = q.trim().to_ascii_lowercase();
                if qt.is_empty() {
                    return 0usize;
                }
                if let Some(parsed) = resolved_parsed.get() {
                    return count_parsed_matches(parsed.as_ref(), active_sheet_idx.get(), &qt);
                }
                let txt_src = fid
                    .and_then(|id| {
                        s.file_preview_content
                            .get()
                            .and_then(|(k, b)| (k == id).then_some(b))
                    })
                    .unwrap_or_else(|| snip_c.clone());
                txt_src
                    .lines()
                    .filter(|l| l.to_ascii_lowercase().contains(&qt))
                    .take(MAX_PREVIEW_SEARCH_RESULTS)
                    .count()
            });
            ui_row(8.0)
                .test_id("file-preview-search-bar")
                .w_full()
                .px(px(14.0))
                .py(px(6.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .child(ico(Ic::Search, 14.0, P::ink3()))
                .child(
                    input()
                        .test_id("file-preview-search-input")
                        .element_ref(&search_ref)
                        .auto_correct(false)
                        .flex_1()
                        .h(px(28.0))
                        .text_size(px(12.0))
                        .text_color(P::ink())
                        .placeholder(s.tr("mediaFileSearchPlaceholder"))
                        .value(move || search_query.get())
                        .on_change(move |v: &str| search_query.set(v.to_string())),
                )
                .child(dynamic(move || {
                    let q = search_query.get();
                    if q.trim().is_empty() {
                        view()
                    } else {
                        let c = match_count.get();
                        ui_row(6.0)
                            .child(
                                txt(
                                    s.tr_args("mediaFileSearchCount", &[("count", &c.to_string())]),
                                    11.0,
                                    if c > 0 { P::accent() } else { P::ink3() },
                                )
                                .tabular_nums(),
                            )
                            .child(
                                ui_pressable("file-preview-search-clear", move || {
                                    search_query.set(String::new())
                                })
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(R::SM))
                                .hover(|st| st.bg(P::well()))
                                .center()
                                .child(ico(
                                    Ic::Close,
                                    12.0,
                                    P::ink3(),
                                )),
                            )
                    }
                }))
        },
    );

    // ── Truncation Banner (text > 256 KB OR spreadsheet/archive/doc row cap) ─
    let dl_trunc = dl_cb.clone();
    let trunc_banner = when(
        move || {
            let text_trunc = s.file_preview_truncated.get()
                && (resolved_parsed.get().is_none() || view_mode.get() == 1)
                && s.file_preview_content
                    .with(|c| c.as_ref().is_some_and(|(id, _)| Some(*id) == fid));
            let rich_trunc = resolved_parsed.get().is_some_and(|p| match p.as_ref() {
                ParsedFilePreview::Spreadsheet(sp) => sp.truncated,
                ParsedFilePreview::WordDoc(d) => d.truncated,
                ParsedFilePreview::SlideDeck(d) => d.truncated,
                ParsedFilePreview::Pdf(d) => d.truncated,
                ParsedFilePreview::Archive(a) => a.truncated,
                ParsedFilePreview::PlainText { truncated, .. } => *truncated,
                _ => false,
            });
            inline_active.get() && (text_trunc || rich_trunc)
        },
        move || {
            let dl_b = dl_trunc.clone();
            ui_row(10.0)
                .test_id("file-preview-truncated-banner")
                .w_full()
                .px(px(14.0))
                .py(px(7.0))
                .bg(P::amber_soft())
                .border_b_1()
                .border_color(P::amber_border())
                .justify_between()
                .child(
                    txt(s.tr("mediaFileTruncatedBanner"), 12.0, P::amber_text())
                        .flex_1()
                        .min_w(px(0.0)),
                )
                .child(oarchat_button(
                    "file-preview-download-full",
                    s.tr("mediaFileDownloadFullAction"),
                    V::Secondary,
                    p,
                    dl_b,
                ))
        },
    );

    // ── Mobile 44pt Action Strip (preserves all 44pt touch action targets) ───
    let mobile_strip = if full_bleed_mobile && (fmt.is_supported() || fid.is_some() || has_origin) {
        let mut strip = ui_row(4.0);
        if supports_source_toggle {
            let left_key = match fmt {
                PreviewFormat::DelimitedTable => "nshFilePreviewTabTable",
                PreviewFormat::StructuredData => "nshFilePreviewTabTree",
                _ => "nshFilePreviewTabPreview",
            };
            strip = strip.child(when(
                move || inline_active.get(),
                move || {
                    view().mr(px(4.0)).child(segmented_toggle(
                        s,
                        view_mode,
                        left_key,
                        "nshFilePreviewTabSource",
                        true,
                    ))
                },
            ));
        }
        strip = strip.child(when(
            move || {
                inline_active.get()
                    && (fmt == PreviewFormat::CodeOrText
                        || (supports_source_toggle && view_mode.get() == 1))
            },
            move || {
                tool_btn(
                    "file-preview-wrap-toggle",
                    Ic::WrapText,
                    move || SharedString::from(s.tr("nshFilePreviewWrapLines")),
                    move || wrap_lines.get(),
                    true,
                    move || wrap_lines.set(!wrap_lines.get_untracked()),
                )
            },
        ));
        let cp_m = copy_cb.clone();
        strip = strip.child(when(
            move || {
                inline_active.get()
                    && !matches!(fmt, PreviewFormat::PdfDocument | PreviewFormat::ArchiveTree)
            },
            move || {
                let cp_in = cp_m.clone();
                dynamic(move || {
                    let ok = copied_ok.get();
                    tool_btn(
                        "file-preview-copy",
                        if ok { Ic::Check } else { Ic::Copy },
                        move || {
                            SharedString::from(s.tr(if copied_ok.get() {
                                "copiedShortLabel"
                            } else {
                                "nshCopyContent"
                            }))
                        },
                        move || copied_ok.get(),
                        true,
                        cp_in.clone(),
                    )
                })
            },
        ));
        if has_origin {
            strip = strip.child(tool_btn(
                "file-preview-jump-origin",
                Ic::Chat,
                move || SharedString::from(s.tr("mediaJumpToMessageAction")),
                || false,
                true,
                jump_cb.clone(),
            ));
        }
        if fid.is_some() {
            let (fw_m, sh_m, ex_m, dl_m) = (
                fwd_cb.clone(),
                share_cb.clone(),
                ext_cb.clone(),
                dl_cb.clone(),
            );
            strip = strip
                .child(tool_btn(
                    "file-preview-forward",
                    Ic::ArrowUpRight,
                    move || SharedString::from(s.tr("mediaForwardAction")),
                    || false,
                    true,
                    fw_m,
                ))
                .child(tool_btn(
                    "file-preview-share",
                    Ic::Share,
                    move || SharedString::from(s.tr("mediaSystemShareAction")),
                    || false,
                    true,
                    sh_m,
                ));
            if allow_open_ext {
                strip = strip.child(tool_btn(
                    "file-preview-open-external",
                    Ic::ExternalLink,
                    move || SharedString::from(s.tr("mediaOpenWithSystemApp")),
                    || false,
                    true,
                    ex_m,
                ));
            }
            strip = strip.child(tool_btn(
                "file-preview-download",
                Ic::Download,
                move || SharedString::from(s.tr("downloadFile")),
                || false,
                true,
                dl_m,
            ));
        }
        view()
            .test_id("file-preview-mobile-actions")
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .child(strip),
            )
    } else {
        view()
    };

    // ── Main Content Body (Dispatches to Rich Viewers or Refined Fallback) ───
    let name_body = name.clone();
    let name_retry = name.clone();
    let mime_retry = mime.clone();
    let retry_cb = move || {
        if let Some(id) = fid {
            ext::fetch_file_preview(s, id, name_retry.clone(), mime_retry.clone(), sz_b);
        }
    };
    let friendly_body = friendly_type.clone();
    let origin_ch_body = origin_channel_name.clone();
    let badge_body = badge.clone();
    let dl_body = dl_cb.clone();
    let ex_body = ext_cb.clone();
    let sh_body = share_cb.clone();
    let fw_body = fwd_cb.clone();
    let jump_body = jump_cb.clone();
    let snip_body = snip.clone();

    let body_view = dynamic(move || {
        // 1. Loading skeleton while fetching / decoding off-thread
        if is_currently_loading.get() {
            return view()
                .key("fp-loading")
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .flex_col()
                .child(loading_skeleton_view(s, full_bleed_mobile));
        }

        // 2. Fallback Info Card (unsupported binary, decode error, or offline binary without bytes)
        if !inline_active.get() {
            return render_refined_fallback_card(
                s,
                p,
                &name_body,
                &friendly_body,
                sz_b,
                &origin_ch_body,
                &badge_body,
                decode_err_memo.get().as_ref(),
                fid.is_some(),
                allow_open_ext,
                has_origin,
                full_bleed_mobile,
                retry_cb.clone(),
                ex_body.clone(),
                dl_body.clone(),
                sh_body.clone(),
                fw_body.clone(),
                jump_body.clone(),
            );
        }

        // 3. Rich Parsed Formats (Spreadsheet, Word, SlideDeck, PDF, Archive, SVG, JSON/TOML/YAML, Diff)
        if let Some(parsed) = resolved_parsed.get() {
            let mode = view_mode.get();
            match parsed.as_ref() {
                ParsedFilePreview::Spreadsheet(sp) => {
                    if mode == 1
                        && let Some(ref raw) = sp.raw_source
                    {
                        return render_text_or_code_body(
                            s,
                            full_bleed_mobile,
                            fid,
                            raw.clone(),
                            false,
                            clang,
                            0,
                            wrap_lines.get(),
                            &search_query.get(),
                        );
                    }
                    return render_spreadsheet_view(
                        s,
                        sp.clone(),
                        active_sheet_idx,
                        sheet_sort,
                        selected_cell,
                        search_query,
                        full_bleed_mobile,
                    );
                }
                ParsedFilePreview::WordDoc(doc) => {
                    return render_word_doc_view(
                        s,
                        doc.clone(),
                        doc_toc_open,
                        doc_active_toc,
                        search_query,
                        full_bleed_mobile,
                    );
                }
                ParsedFilePreview::SlideDeck(deck) => {
                    return render_slide_deck_view(
                        s,
                        deck.clone(),
                        slide_idx,
                        slide_notes_open,
                        full_bleed_mobile,
                    );
                }
                ParsedFilePreview::Pdf(pdf) => {
                    return render_pdf_view(
                        s,
                        pdf.clone(),
                        pdf_page_idx,
                        pdf_zoom_pct,
                        pdf_thumbs_open,
                        pdf_page_cache,
                        pdf_rendering_key,
                        full_bleed_mobile,
                        modal_owner,
                        modal_alive,
                    );
                }
                ParsedFilePreview::Archive(arch) => {
                    return render_archive_view(
                        s,
                        arch.clone(),
                        archive_selected_path,
                        archive_sub_preview,
                        archive_sub_loading,
                        archive_sub_signals,
                        search_query,
                        full_bleed_mobile,
                        modal_owner,
                        modal_alive,
                    );
                }
                ParsedFilePreview::Svg(svg_doc) => {
                    if mode == 1 {
                        return render_text_or_code_body(
                            s,
                            full_bleed_mobile,
                            fid,
                            svg_doc.raw_source.clone(),
                            false,
                            Some("xml"),
                            1,
                            wrap_lines.get(),
                            &search_query.get(),
                        );
                    }
                    return render_svg_view(
                        s,
                        svg_doc,
                        svg_bg_mode,
                        svg_zoom_pct,
                        full_bleed_mobile,
                    );
                }
                ParsedFilePreview::Structured(sd) => {
                    if mode == 1 || !sd.valid {
                        return render_text_or_code_body(
                            s,
                            full_bleed_mobile,
                            fid,
                            sd.raw_source.clone(),
                            false,
                            clang,
                            1,
                            wrap_lines.get(),
                            &search_query.get(),
                        );
                    }
                    return render_structured_tree_view(
                        s,
                        sd.clone(),
                        collapsed_json_paths,
                        search_query,
                        full_bleed_mobile,
                    );
                }
                ParsedFilePreview::Diff(diff) => {
                    return render_diff_view(s, diff.clone(), search_query, full_bleed_mobile);
                }
                ParsedFilePreview::RasterImage(bmp) => {
                    return render_raster_bitmap_view(s, bmp.clone(), full_bleed_mobile);
                }
                ParsedFilePreview::PlainText { text, language, .. } => {
                    return render_text_or_code_body(
                        s,
                        full_bleed_mobile,
                        fid,
                        text.clone(),
                        false,
                        *language,
                        1,
                        wrap_lines.get(),
                        &search_query.get(),
                    );
                }
            }
        }

        // 4. Existing Markdown & Plain Text / Code Viewer
        let btxt = fid
            .and_then(|id| {
                s.file_preview_content
                    .get()
                    .and_then(|(k, b)| (k == id).then_some(b))
            })
            .unwrap_or_else(|| snip_body.clone());
        render_text_or_code_body(
            s,
            full_bleed_mobile,
            fid,
            btxt,
            is_md,
            clang,
            view_mode.get(),
            wrap_lines.get(),
            &search_query.get(),
        )
    });

    let body_container = view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .flex_col()
        .child(body_view);

    if full_bleed_mobile {
        let card = view()
            .test_id("dialog-file-preview")
            .relative()
            .w_full()
            .h_full()
            .bg(P::surface())
            .overflow_hidden()
            .flex_col()
            .child(hdr)
            .child(mobile_strip)
            .child(search_bar)
            .child(trunc_banner)
            .child(body_container);
        return abs0().child(enter_surface_fade(card, p.reduce_motion));
    }

    let card = view()
        .test_id("dialog-file-preview")
        .relative()
        .w_full()
        .h_full()
        .max_w(px(1040.0))
        .max_h(px(740.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {})
        .child(hdr)
        .child(search_bar)
        .child(trunc_banner)
        .child(body_container);

    let card = enter_dialog(card, p.reduce_motion);
    let mut backdrop = abs0()
        .test_id("dialog-file-preview-backdrop")
        .bg(P::backdrop())
        .on_press(move |_: &()| close_cb());
    if !p.is_touch {
        backdrop = backdrop.backdrop_blur(px(6.0));
    }
    let backdrop = fade_backdrop(backdrop, p.reduce_motion);

    let c = p.chrome;
    let side = if p.width < 760.0 { 24.0 } else { 44.0 };
    abs0()
        .center()
        .pl(px(side))
        .pr(px(side))
        .pt(px(c.dialog_top_inset(32.0)))
        .pb(px(32.0))
        .child(backdrop)
        .child(card)
}

// ── 1. Spreadsheet Viewer (Virtualized nsh_base::DataTable + Sheet Tabs) ─────

fn render_spreadsheet_view(
    s: ClientStore,
    sp: ParsedSpreadsheet,
    active_sheet_idx: Signal<usize>,
    sheet_sort: Signal<Option<nsh_base::DataTableSort>>,
    selected_cell: Signal<Option<(usize, usize)>>,
    search_query: Signal<String>,
    full_bleed_mobile: bool,
) -> View {
    let sheet_count = sp.sheets.len();
    let cur_idx = active_sheet_idx.get().min(sheet_count.saturating_sub(1));
    let Some(sheet) = sp.sheets.get(cur_idx).cloned() else {
        return view().flex_1().center().child(txt(
            s.t("nshFilePreviewEmptySheet"),
            13.0,
            P::ink3(),
        ));
    };

    let q_lower = search_query.get().trim().to_ascii_lowercase();
    let cur_sort = sheet_sort.get();

    // Build filtered + sorted row indices
    let mut visible_indices: Vec<usize> = sheet
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            q_lower.is_empty()
                || r.iter()
                    .any(|cell| cell.to_ascii_lowercase().contains(&q_lower))
        })
        .map(|(idx, _)| idx)
        .collect();

    if let Some(ref sort_spec) = cur_sort
        && let Some(col_idx) = sort_spec
            .key
            .strip_prefix("c")
            .and_then(|n| n.parse::<usize>().ok())
    {
        let desc = matches!(
            sort_spec.direction,
            nsh_base::DataTableSortDirection::Descending
        );
        let is_num = sheet.numeric_cols.get(col_idx).copied().unwrap_or(false);
        visible_indices.sort_by(|&a, &b| {
            let av = sheet.rows[a].get(col_idx).map(String::as_str).unwrap_or("");
            let bv = sheet.rows[b].get(col_idx).map(String::as_str).unwrap_or("");
            let ord = if is_num {
                let an = parsers::parse_cell_f64(av).unwrap_or(f64::NEG_INFINITY);
                let bn = parsers::parse_cell_f64(bv).unwrap_or(f64::NEG_INFINITY);
                an.total_cmp(&bn)
            } else {
                av.cmp(bv)
            };
            if desc { ord.reverse() } else { ord }
        });
    }

    let col_count = sheet.headers.len();
    let row_count = visible_indices.len();

    // Build virtualized DataTable columns: fixed row-number gutter + data columns
    let mut columns = Vec::with_capacity(col_count + 1);
    let mut col_rn = nsh_base::DataTableColumn::default();
    col_rn.key = SharedString::from("__rn");
    col_rn.title = Some(SharedString::from("#"));
    col_rn.width = Some(px(44.0));
    col_rn.min_width = Some(px(38.0));
    col_rn.align = nsh_base::DataTableAlign::Center;
    col_rn.fixed = ColumnFixed::Left;
    col_rn.selectable = Some(false);
    col_rn.resizable = Some(false);
    columns.push(col_rn);

    let first_row_num = sheet.first_data_row_num.max(2);
    let mut rows_data = nsh_base::DataTableRows::new(row_count).texts(
        "__rn",
        visible_indices
            .iter()
            .map(|&orig_r| (orig_r + first_row_num).to_string()),
    );

    for c_idx in 0..col_count {
        let key = format!("c{c_idx}");
        let letter = spreadsheet_col_letter(c_idx);
        let raw_hdr = sheet.headers.get(c_idx).map(String::as_str).unwrap_or("");
        let title = if raw_hdr.trim().is_empty() {
            letter
        } else {
            format!("{letter} · {raw_hdr}")
        };
        let is_num = sheet.numeric_cols.get(c_idx).copied().unwrap_or(false);

        let max_len = visible_indices
            .iter()
            .take(60)
            .filter_map(|&ri| sheet.rows[ri].get(c_idx))
            .map(|v| v.chars().count())
            .max()
            .unwrap_or(6)
            .max(title.chars().count());
        let est_w = (max_len as f32 * 9.5 + 34.0).clamp(84.0, 280.0);

        let mut col = nsh_base::DataTableColumn::default();
        col.key = SharedString::from(key.clone());
        col.title = Some(SharedString::from(title));
        col.width = Some(px(est_w));
        col.min_width = Some(px(64.0));
        col.sortable = true;
        col.resizable = Some(true);
        if is_num {
            col.align = nsh_base::DataTableAlign::End;
        }
        // On compact mobile screens, freeze Column A next to row numbers so student/item names stay visible while swiping!
        if c_idx == 0 && full_bleed_mobile {
            col.fixed = ColumnFixed::Left;
        }
        columns.push(col);

        let vals: Vec<String> = visible_indices
            .iter()
            .map(|&ri| sheet.rows[ri].get(c_idx).cloned().unwrap_or_default())
            .collect();
        rows_data = rows_data.texts(&key, vals);
    }

    let ps = |r: nsh_core::element::StyleRefinement| {
        Some(nsh_base::text_view::PartStyle::from(
            nsh_core::element::Style::from(r),
        ))
    };
    let sr = nsh_core::element::StyleRefinement::default;
    let mut dt_styles = nsh_base::DataTableStyles::default();
    dt_styles.root = ps(sr().bg(P::surface()));
    dt_styles.header = ps(sr()
        .bg(P::paper2())
        .border_b_1()
        .border_color(P::line_strong()));
    dt_styles.header_cell = ps(sr()
        .px(px(10.0))
        .text_size(px(11.5))
        .font_weight(SB)
        .text_color(P::ink()));
    dt_styles.row = ps(sr().bg(P::surface()).border_b_1().border_color(P::line()));
    dt_styles.row_odd = ps(sr().bg(P::subtle()));
    dt_styles.row_hover = ps(sr().bg(P::accent_soft()));
    dt_styles.row_selected = ps(sr().bg(P::accent_soft()));
    dt_styles.cell = ps(sr()
        .px(px(10.0))
        .text_size(px([12.5, 13.0][full_bleed_mobile as usize]))
        .text_color(P::ink()));

    let sheet_for_press = Arc::new(sheet.clone());
    let vis_for_press = Arc::new(visible_indices.clone());
    let sheet_for_agg = Arc::clone(&sheet_for_press);
    let vis_for_agg = Arc::clone(&vis_for_press);
    let table_body = if col_count == 0 {
        view()
            .flex_1()
            .center()
            .child(txt(s.t("nshFilePreviewEmptySheet"), 13.0, P::ink3()))
            .into_element()
    } else if row_count == 0 && !q_lower.is_empty() {
        view()
            .flex_1()
            .center()
            .child(txt(s.t("nshFilePreviewNoMatches"), 13.0, P::ink3()))
            .into_element()
    } else {
        nsh_base::data_table()
            .test_id("file-preview-spreadsheet-table")
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .columns(columns)
            .data(rows_data)
            .row_height(px([34.0, 40.0][full_bleed_mobile as usize]))
            .header_height(Some(px(36.0)))
            .font_size(px([12.5, 13.0][full_bleed_mobile as usize]))
            .stripe(true)
            .bounces(false)
            .movable_columns(false)
            .sort(cur_sort)
            .styles(dt_styles)
            .on_sort_change(move |next: &Option<nsh_base::DataTableSort>| {
                sheet_sort.set(next.clone());
            })
            .on_row_press(move |ev: &nsh_base::DataTablePress| {
                let Some(&orig_r) = vis_for_press.get(ev.row as usize) else {
                    return;
                };
                let data_col = ev.column.and_then(|c| c.checked_sub(1)).unwrap_or(0) as usize;
                selected_cell.set(Some((orig_r, data_col)));
                if ev.clicks >= 2
                    && let Some(val) = sheet_for_press
                        .rows
                        .get(orig_r)
                        .and_then(|r| r.get(data_col))
                    && !val.is_empty()
                {
                    copy_text_checked(s, val.clone(), s.tr("nshToastCopiedFileDetail"));
                }
            })
            .into_element()
    };

    // Selection + Column Sum/Avg Summary Bar (fine-grained dynamic so clicking a cell NEVER tears down DataTable!)
    let agg_summary_view = dynamic(move || {
        let agg_summary = if let Some((sr_idx, sc_idx)) = selected_cell.get()
            && let Some(cell_val) = sheet_for_agg.rows.get(sr_idx).and_then(|r| r.get(sc_idx))
        {
            let cell_ref = format!(
                "{}{}",
                spreadsheet_col_letter(sc_idx),
                sr_idx + first_row_num
            );
            let is_num = sheet_for_agg
                .numeric_cols
                .get(sc_idx)
                .copied()
                .unwrap_or(false);
            if is_num {
                let mut sum = 0.0_f64;
                let mut cnt = 0usize;
                for &ri in vis_for_agg.iter() {
                    if let Some(v) = sheet_for_agg
                        .rows
                        .get(ri)
                        .and_then(|r| r.get(sc_idx))
                        .and_then(|t| parsers::parse_cell_f64(t))
                    {
                        sum += v;
                        cnt += 1;
                    }
                }
                if cnt > 0 {
                    let avg = sum / cnt as f64;
                    s.tr_args(
                        "nshFilePreviewSheetAggStats",
                        &[
                            ("cell", &cell_ref),
                            ("val", cell_val),
                            ("sum", &format!("{sum:.2}")),
                            ("avg", &format!("{avg:.2}")),
                        ],
                    )
                } else {
                    format!("{cell_ref} = {cell_val}")
                }
            } else {
                format!("{cell_ref} = {cell_val}")
            }
        } else {
            s.tr_args(
                "nshFilePreviewSheetDims",
                &[
                    ("rows", &row_count.to_string()),
                    ("cols", &col_count.to_string()),
                ],
            )
        };
        txt(agg_summary, 11.0, P::ink3())
            .tabular_nums()
            .flex_shrink_0()
    });

    // Bottom Workbook Sheet Tabs
    let mut tabs_row = ui_row(4.0).items_center();
    for (idx, sh) in sp.sheets.iter().enumerate() {
        let is_active = idx == cur_idx;
        let tab_label = sh.name.clone();
        tabs_row = tabs_row.child(
            ui_pressable(&format!("file-preview-sheet-tab-{idx}"), move || {
                active_sheet_idx.set(idx);
                sheet_sort.set(None);
                selected_cell.set(None);
            })
            .px(px(10.0))
            .py(px([4.0, 7.0][full_bleed_mobile as usize]))
            .rounded(px(6.0))
            .bg(if is_active {
                P::surface()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if is_active {
                P::line_strong()
            } else {
                P::transparent()
            })
            .hover(move |st| st.bg(if is_active { P::surface() } else { P::well() }))
            .child(
                ui_row(5.0)
                    .items_center()
                    .child(when(
                        move || is_active,
                        || {
                            view()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(R::FULL))
                                .bg(P::green())
                        },
                    ))
                    .child(ui_txt(
                        tab_label,
                        [11.5, 12.5][full_bleed_mobile as usize],
                        if is_active { SB } else { MED },
                        if is_active {
                            P::green_text()
                        } else {
                            P::ink2()
                        },
                    )),
            ),
        );
    }

    let bottom_bar = ui_row(10.0)
        .test_id("file-preview-sheet-tabs")
        .w_full()
        .min_h(px([36.0, 44.0][full_bleed_mobile as usize]))
        .px(px(12.0))
        .pt(px(5.0))
        .pb(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_bottom
            } else {
                5.0
            })
        })
        .bg(P::paper2())
        .border_t_1()
        .border_color(P::line_strong())
        .justify_between()
        .child(
            view().flex_1().min_w(px(0.0)).child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .child(tabs_row),
            ),
        )
        .child(agg_summary_view);

    let mut root = view()
        .key("fp-spreadsheet")
        .test_id("file-preview-spreadsheet")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col();
    if let Some(ref banner) = sheet.title_banner {
        root = root.child(
            ui_row(8.0)
                .test_id("file-preview-sheet-banner")
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .child(
                    ui_txt(banner.clone(), 13.0, SB, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .select_text(),
                ),
        );
    }
    root.child(table_body).child(bottom_bar)
}

// ── 2. Word Document Reader (Paper Sheet + Collapsible TOC + Tables/Images) ──

fn render_word_doc_view(
    s: ClientStore,
    doc: ParsedWordDoc,
    toc_open: Signal<bool>,
    active_toc: Signal<Option<usize>>,
    search_query: Signal<String>,
    full_bleed_mobile: bool,
) -> View {
    let q_lower = search_query.get().trim().to_ascii_lowercase();
    let has_toc = !doc.toc.is_empty();
    let body_font_sz = [13.5, 14.5][full_bleed_mobile as usize];
    let mut heading_refs: HashMap<usize, ElementRef> = HashMap::new();

    let mut page_col = ui_col(10.0)
        .w_full()
        .max_w(px(740.0))
        .p(px([32.0, 16.0][full_bleed_mobile as usize]))
        .rounded(px([R::MD, 0.0][full_bleed_mobile as usize]))
        .bg(P::surface())
        .border_1()
        .border_color(if full_bleed_mobile {
            P::transparent()
        } else {
            P::line_strong()
        });

    for (block_idx, block) in doc.blocks.iter().enumerate() {
        let block_matches =
            |text: &str| !q_lower.is_empty() && text.to_ascii_lowercase().contains(&q_lower);
        match block {
            DocBlock::Heading { level, text } => {
                let (sz, mt) = match level {
                    1 => (19.0, 10.0),
                    2 => (15.5, 14.0),
                    3 => (14.0, 10.0),
                    _ => (13.0, 8.0),
                };
                let href = element_ref();
                heading_refs.insert(block_idx, href);
                let matched = block_matches(text);
                let row = view()
                    .test_id(&format!("file-preview-doc-heading-{block_idx}"))
                    .element_ref(&href)
                    .w_full()
                    .mt(px(mt))
                    .pl(px(8.0))
                    .pr(px(6.0))
                    .py(px(3.0))
                    .rounded(px(R::SM))
                    .border_l(px(2.0))
                    .border_color(move || {
                        if active_toc.get() == Some(block_idx) {
                            P::accent()
                        } else {
                            P::transparent()
                        }
                    })
                    .bg(move || {
                        if active_toc.get() == Some(block_idx) {
                            P::accent_soft()
                        } else if matched {
                            P::amber_soft()
                        } else {
                            P::transparent()
                        }
                    });
                page_col = page_col.child(
                    row.child(
                        ui_txt(text.clone(), sz, FontWeight::BOLD, P::ink())
                            .text_color(move || {
                                if active_toc.get() == Some(block_idx) {
                                    P::accent()
                                } else {
                                    P::ink()
                                }
                            })
                            .line_height(px(sz * 1.4))
                            .select_text(),
                    ),
                );
            }
            DocBlock::Paragraph { runs } => {
                let combined: String = runs.iter().map(|r| r.text.as_str()).collect();
                let is_all_code = !runs.is_empty() && runs.iter().all(|r| r.code);
                let mut box_v = view().w_full().rounded(px(R::SM));
                if block_matches(&combined) {
                    box_v = box_v.px(px(6.0)).py(px(3.0)).bg(P::amber_soft());
                } else if is_all_code {
                    box_v = box_v
                        .px(px(10.0))
                        .py(px(6.0))
                        .bg(P::code_surface())
                        .border_1()
                        .border_color(P::line());
                }
                let tx = if runs.len() == 1 && !runs[0].bold && !runs[0].italic && !runs[0].code {
                    txt(runs[0].text.clone(), body_font_sz, P::ink2())
                        .line_height(px(23.5))
                        .select_text()
                } else if is_all_code {
                    txt(combined, body_font_sz - 0.5, P::ink())
                        .font_family(F::MONO)
                        .line_height(px(22.0))
                        .select_text()
                } else {
                    let mut rich = text("")
                        .text_size(px(body_font_sz))
                        .text_color(P::ink2())
                        .line_height(px(23.5))
                        .select_text();
                    for run in runs {
                        let mut sp = text(run.text.clone())
                            .text_size(px(if run.code {
                                body_font_sz - 0.5
                            } else {
                                body_font_sz
                            }))
                            .text_color(if run.bold || run.code {
                                P::ink()
                            } else {
                                P::ink2()
                            });
                        if run.bold {
                            sp = sp.font_weight(SB);
                        }
                        if run.italic {
                            sp = sp.italic();
                        }
                        if run.code {
                            sp = sp.font_family(F::MONO);
                        }
                        rich = rich.child(sp);
                    }
                    rich
                };
                page_col = page_col.child(box_v.child(tx));
            }
            DocBlock::ListItem {
                ordered,
                index,
                text,
            } => {
                let bullet = if *ordered {
                    format!("{index}.")
                } else {
                    "\u{2022}".to_string()
                };
                let mut row = ui_row(8.0)
                    .w_full()
                    .pl(px(8.0))
                    .items_start()
                    .rounded(px(R::SM));
                if block_matches(text) {
                    row = row.px(px(6.0)).py(px(3.0)).bg(P::amber_soft());
                }
                page_col = page_col.child(
                    row.child(ui_txt(bullet, 13.5, SB, P::accent()).flex_shrink_0())
                        .child(
                            txt(text.clone(), 13.5, P::ink2())
                                .line_height(px(22.5))
                                .flex_1()
                                .min_w(px(0.0))
                                .select_text(),
                        ),
                );
            }
            DocBlock::Callout { text } => {
                page_col = page_col.child(
                    view()
                        .w_full()
                        .my(px(4.0))
                        .pl(px(12.0))
                        .pr(px(12.0))
                        .py(px(9.0))
                        .rounded(px(R::SM))
                        .bg(P::accent_soft())
                        .border_l(px(2.0))
                        .border_color(P::quote_accent_bar())
                        .child(
                            txt(text.clone(), 13.0, P::ink())
                                .line_height(px(21.5))
                                .select_text(),
                        ),
                );
            }
            DocBlock::Table { headers, rows } => {
                page_col = page_col.child(render_static_doc_table(headers, rows));
            }
            DocBlock::Image {
                width,
                height,
                rgba,
                ..
            } => {
                let max_w = if full_bleed_mobile { 320.0_f32 } else { 620.0 };
                let aspect = (*width as f32 / (*height).max(1) as f32).clamp(0.25, 4.0);
                let disp_w = (*width as f32).min(max_w);
                let disp_h = (disp_w / aspect).clamp(60.0, 420.0);
                page_col = page_col.child(
                    view().w_full().my(px(6.0)).items_center().child(
                        image(ImageSrc::rgba(
                            *width,
                            *height,
                            SharedRgba(Arc::clone(rgba)),
                        ))
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .rounded(px(R::SM)),
                    ),
                );
            }
        }
    }

    if doc.blocks.is_empty() {
        page_col = page_col.child(txt(s.t("nshFilePreviewEmptyDoc"), 13.0, P::ink3()));
    }

    let doc_scroll = scroll()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .bg(if full_bleed_mobile {
            P::surface()
        } else {
            P::subtle()
        })
        .child(
            view()
                .w_full()
                .items_center()
                .px(px([24.0, 0.0][full_bleed_mobile as usize]))
                .py(px([20.0, 0.0][full_bleed_mobile as usize]))
                .child(page_col),
        );

    let toc_items = Arc::new(doc.toc.clone());
    let heading_refs = Arc::new(heading_refs);
    let build_toc_list = move |close_on_pick: bool| {
        let mut toc_col = ui_col(3.0).w_full().p(px(10.0)).child(
            ui_txt(s.t("nshFilePreviewOutlineHeading"), 10.5, SB, P::ink3())
                .px(px(8.0))
                .pb(px(6.0)),
        );
        for (idx, item) in toc_items.iter().enumerate() {
            let indent = (item.level.saturating_sub(1) as f32) * 10.0;
            let block_target = item.block_index;
            let target_ref = heading_refs.get(&block_target).cloned();
            toc_col = toc_col.child(
                ui_pressable(&format!("file-preview-toc-item-{idx}"), move || {
                    active_toc.set(Some(block_target));
                    if close_on_pick {
                        toc_open.set(false);
                    }
                    if let Some(ref href) = target_ref {
                        let mut opts = nsh_core::RevealOptions::default();
                        opts.animated = !s.viewport.get_untracked().reduce_motion;
                        href.reveal(opts);
                    }
                })
                .w_full()
                .min_h(px([28.0, 38.0][close_on_pick as usize]))
                .pl(px(8.0 + indent))
                .pr(px(8.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(move || {
                    if active_toc.get() == Some(block_target) {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    }
                })
                .hover(move |st| {
                    st.bg(move || {
                        if active_toc.get() == Some(block_target) {
                            P::accent_soft()
                        } else {
                            P::well()
                        }
                    })
                })
                .child(
                    ui_txt(
                        item.title.clone(),
                        [12.0, 13.0][close_on_pick as usize],
                        MED,
                        P::ink2(),
                    )
                    .text_color(move || {
                        if active_toc.get() == Some(block_target) {
                            P::accent()
                        } else {
                            P::ink2()
                        }
                    })
                    .truncate(),
                ),
            );
        }
        toc_col
    };

    let main_area = if !full_bleed_mobile && has_toc {
        let build_d = build_toc_list.clone();
        let desktop_toc = when(
            move || toc_open.get(),
            move || {
                view()
                    .test_id("file-preview-word-toc")
                    .w(px(210.0))
                    .flex_shrink_0()
                    .h_full()
                    .bg(P::sheet_bg())
                    .border_r_1()
                    .border_color(P::line())
                    .child(
                        scroll()
                            .flex_1()
                            .w_full()
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(build_d(false)),
                    )
            },
        );
        view()
            .flex_row()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(desktop_toc)
            .child(doc_scroll)
            .into_element()
    } else if full_bleed_mobile && has_toc {
        let build_m = build_toc_list;
        let mobile_toc = when(
            move || toc_open.get(),
            move || {
                view()
                    .test_id("file-preview-word-toc")
                    .w_full()
                    .max_h(px(200.0))
                    .bg(P::sheet_bg())
                    .border_b_1()
                    .border_color(P::line_strong())
                    .child(
                        scroll()
                            .w_full()
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(build_m(true)),
                    )
            },
        );
        view()
            .flex_col()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(mobile_toc)
            .child(doc_scroll)
            .into_element()
    } else {
        doc_scroll.into_element()
    };

    let stats_left = s.tr_args(
        "nshFilePreviewDocStats",
        &[
            ("words", &doc.word_count.to_string()),
            ("pages", &doc.est_pages.to_string()),
            ("tables", &doc.table_count.to_string()),
        ],
    );
    let footer = if full_bleed_mobile && has_toc {
        ui_row(8.0)
            .w_full()
            .px(px(14.0))
            .pt(px(6.0))
            .pb(move || px(6.0 + s.viewport_chrome_memo.get().safe_bottom))
            .bg(P::paper2())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .child(
                txt(stats_left, 11.0, P::ink3())
                    .tabular_nums()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(
                ui_pressable("file-preview-mobile-toc-toggle", move || {
                    toc_open.set(!toc_open.get_untracked());
                })
                .flex_shrink_0()
                .min_h(px(36.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(move || {
                    if toc_open.get() {
                        P::accent_soft()
                    } else {
                        P::surface()
                    }
                })
                .border_1()
                .border_color(move || {
                    if toc_open.get() {
                        P::accent()
                    } else {
                        P::line_strong()
                    }
                })
                .center()
                .child(
                    ui_row(5.0)
                        .child(ico(Ic::PanelLeft, 14.0, move || {
                            if toc_open.get() {
                                P::accent()
                            } else {
                                P::ink2()
                            }
                        }))
                        .child(
                            ui_txt(s.t("nshFilePreviewOutlineHeading"), 12.0, SB, P::ink())
                                .text_color(move || {
                                    if toc_open.get() {
                                        P::accent()
                                    } else {
                                        P::ink()
                                    }
                                }),
                        ),
                ),
            )
    } else {
        status_footer(
            s,
            full_bleed_mobile,
            stats_left,
            s.tr("nshFilePreviewLocalDecodeBadge"),
        )
    };
    view()
        .key("fp-word-doc")
        .test_id("file-preview-word-doc")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(main_area)
        .child(footer)
}

fn render_static_doc_table(headers: &[String], rows: &[Vec<String>]) -> View {
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return view();
    }
    let cell_w = (620.0 / col_count.max(1) as f32).clamp(110.0, 220.0);
    let mut tbl = ui_col(0.0)
        .rounded(px(R::SM))
        .overflow_hidden()
        .border_1()
        .border_color(P::line_strong());

    let mut hdr_row = ui_row(0.0)
        .bg(P::paper2())
        .border_b_1()
        .border_color(P::line_strong());
    for c in 0..col_count {
        let label = headers.get(c).cloned().unwrap_or_default();
        hdr_row = hdr_row.child(
            view()
                .w(px(cell_w))
                .px(px(10.0))
                .py(px(7.0))
                .border_r_1()
                .border_color(P::line())
                .child(ui_txt(label, 12.0, SB, P::ink()).select_text()),
        );
    }
    tbl = tbl.child(hdr_row);

    for (ri, r) in rows.iter().take(120).enumerate() {
        let mut r_view = ui_row(0.0)
            .bg(if ri % 2 == 0 {
                P::surface()
            } else {
                P::subtle()
            })
            .border_b_1()
            .border_color(P::line());
        for c in 0..col_count {
            let val = r.get(c).cloned().unwrap_or_default();
            r_view = r_view.child(
                view()
                    .w(px(cell_w))
                    .px(px(10.0))
                    .py(px(6.5))
                    .border_r_1()
                    .border_color(P::line())
                    .child(txt(val, 12.0, P::ink2()).select_text()),
            );
        }
        tbl = tbl.child(r_view);
    }

    view().w_full().my(px(6.0)).child(
        scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .child(tbl),
    )
}

// ── 3. PowerPoint Slide Deck Viewer ──────────────────────────────────────────

fn render_slide_deck_view(
    s: ClientStore,
    deck: ParsedSlideDeck,
    slide_idx: Signal<usize>,
    notes_open: Signal<bool>,
    full_bleed_mobile: bool,
) -> View {
    let total = deck.slides.len();
    let cur_i = slide_idx.get().min(total.saturating_sub(1));
    let Some(sl) = deck.slides.get(cur_i).cloned() else {
        return view()
            .flex_1()
            .center()
            .child(txt(s.t("nshFilePreviewEmptyDoc"), 13.0, P::ink3()));
    };

    // Main 16:9 Slide Card
    let mut slide_body = ui_col(10.0)
        .w_full()
        .p(px([28.0, 18.0][full_bleed_mobile as usize]));
    if !sl.title.is_empty() {
        slide_body = slide_body.child(
            ui_txt(
                sl.title.clone(),
                [21.0, 17.0][full_bleed_mobile as usize],
                FontWeight::BOLD,
                P::ink(),
            )
            .line_height(px([29.0, 24.0][full_bleed_mobile as usize]))
            .select_text(),
        );
    }
    for item in &sl.body_items {
        slide_body = slide_body.child(
            ui_row(8.0)
                .w_full()
                .items_start()
                .child(
                    view()
                        .mt(px(7.0))
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent())
                        .flex_shrink_0(),
                )
                .child(
                    txt(
                        item.clone(),
                        [13.5, 13.0][full_bleed_mobile as usize],
                        P::ink2(),
                    )
                    .line_height(px(21.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .select_text(),
                ),
        );
    }
    for (headers, rows) in &sl.tables {
        slide_body = slide_body.child(render_static_doc_table(headers, rows));
    }
    if let Some(ref bmp) = sl.image {
        let aspect = (bmp.width as f32 / bmp.height.max(1) as f32).clamp(0.4, 3.0);
        let disp_w = if full_bleed_mobile { 300.0_f32 } else { 420.0 }.min(bmp.width as f32);
        let disp_h = (disp_w / aspect).clamp(60.0, 260.0);
        slide_body = slide_body.child(
            view().w_full().pt(px(4.0)).items_center().child(
                image(ImageSrc::rgba(
                    bmp.width,
                    bmp.height,
                    SharedRgba(Arc::clone(&bmp.rgba)),
                ))
                .w(px(disp_w))
                .h(px(disp_h))
                .rounded(px(R::SM)),
            ),
        );
    }

    let slide_card = view()
        .w_full()
        .max_w(px(740.0))
        .min_h(px([360.0, 220.0][full_bleed_mobile as usize]))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_sm()
        .overflow_hidden()
        .flex_col()
        .child(view().w_full().h(px(4.0)).bg(P::accent()))
        .child(slide_body);

    let stage_scroll = scroll()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .bg(P::subtle())
        .child(
            view()
                .w_full()
                .items_center()
                .px(px([24.0, 14.0][full_bleed_mobile as usize]))
                .py(px([20.0, 14.0][full_bleed_mobile as usize]))
                .child(slide_card),
        );

    let notes_drawer = if notes_open.get() && !sl.notes.trim().is_empty() {
        view()
            .test_id("file-preview-slide-notes")
            .w_full()
            .max_h(px(110.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line_strong())
            .child(
                scroll()
                    .w_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(
                        ui_col(4.0)
                            .w_full()
                            .px(px(16.0))
                            .py(px(10.0))
                            .child(ui_txt(
                                s.tr_args(
                                    "nshFilePreviewSlideNotesTitle",
                                    &[("num", &sl.number.to_string())],
                                ),
                                11.0,
                                SB,
                                P::ink3(),
                            ))
                            .child(
                                txt(sl.notes.clone(), 12.0, P::ink2())
                                    .line_height(px(19.0))
                                    .select_text(),
                            ),
                    ),
            )
    } else {
        view()
    };

    let right_col = ui_col(0.0)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .child(stage_scroll)
        .child(notes_drawer);

    let main_area = if !full_bleed_mobile {
        let mut rail_col = ui_col(8.0).w_full().p(px(10.0));
        for (idx, item) in deck.slides.iter().enumerate() {
            let active = idx == cur_i;
            let preview_title = if item.title.is_empty() {
                s.tr_args(
                    "nshFilePreviewSlideNumber",
                    &[("num", &(idx + 1).to_string())],
                )
            } else {
                item.title.clone()
            };
            rail_col = rail_col.child(
                ui_pressable(&format!("file-preview-slide-thumb-{idx}"), move || {
                    slide_idx.set(idx);
                })
                .w_full()
                .p(px(4.0))
                .rounded(px(8.0))
                .hover(|st| st.bg(P::well()))
                .child(
                    ui_row(6.0)
                        .w_full()
                        .items_start()
                        .child(
                            ui_txt(
                                (idx + 1).to_string(),
                                10.5,
                                if active { SB } else { MED },
                                if active { P::accent() } else { P::ink3() },
                            )
                            .font_family(F::MONO)
                            .w(px(18.0)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .min_h(px(68.0))
                                .p(px(8.0))
                                .rounded(px(6.0))
                                .bg(P::surface())
                                .border_1()
                                .border_color(if active {
                                    P::accent()
                                } else {
                                    P::line_strong()
                                })
                                .child(
                                    ui_txt(preview_title, 10.5, SB, P::ink())
                                        .line_height(px(14.5))
                                        .truncate(),
                                ),
                        ),
                ),
            );
        }
        let rail = view()
            .w(px(176.0))
            .flex_shrink_0()
            .h_full()
            .bg(P::sheet_bg())
            .border_r_1()
            .border_color(P::line())
            .child(
                scroll()
                    .flex_1()
                    .w_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(rail_col),
            );
        view()
            .flex_row()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(rail)
            .child(right_col)
            .into_element()
    } else {
        right_col.into_element()
    };

    let footer = if full_bleed_mobile {
        ui_row(8.0)
            .w_full()
            .px(px(14.0))
            .pt(px(8.0))
            .pb(move || px(8.0 + s.viewport_chrome_memo.get().safe_bottom))
            .bg(P::paper2())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .child(
                ui_pressable("file-preview-slide-prev", move || {
                    slide_idx.update(|i| *i = i.saturating_sub(1));
                })
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .child(ui_txt(s.t("nshFilePreviewPrevSlide"), 12.0, SB, P::ink())),
            )
            .child(ui_txt(format!("{} / {total}", cur_i + 1), 12.5, SB, P::ink2()).tabular_nums())
            .child(
                ui_pressable("file-preview-slide-next", move || {
                    if total > 0 {
                        slide_idx.update(|i| *i = (*i + 1).min(total - 1));
                    }
                })
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .child(ui_txt(s.t("nshFilePreviewNextSlide"), 12.0, SB, P::ink())),
            )
    } else {
        status_footer(
            s,
            false,
            s.tr("nshFilePreviewSlideKeyboardHint"),
            format!("{} / {total}", cur_i + 1),
        )
    };

    view()
        .key("fp-slide-deck")
        .test_id("file-preview-slide-deck")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(main_area)
        .child(footer)
}

// ── 4. PDF Multi-Page Viewer (On-Demand Off-Thread Pure Rust Rasterization) ──

#[allow(clippy::too_many_arguments)]
fn render_pdf_view(
    s: ClientStore,
    pdf: ParsedPdfDoc,
    page_idx: Signal<usize>,
    zoom_pct: Signal<u32>,
    thumbs_open: Signal<bool>,
    page_cache: Signal<HashMap<(usize, u32), Option<RenderedPageBitmap>>>,
    rendering_key: Signal<Option<(usize, u32)>>,
    full_bleed_mobile: bool,
    modal_owner: nsh_core::prelude::Owner,
    modal_alive: Stored<bool>,
) -> View {
    enum PdfPageState {
        Pending,
        Ready(RenderedPageBitmap),
        Failed,
    }

    let total = pdf.page_count.max(1);
    let pdf_arc = Arc::new(pdf);

    // Fine-grained page stage so flipping pages or background rasterization NEVER resets thumbnail rail scroll!
    let pdf_for_stage = Arc::clone(&pdf_arc);
    let stage_card = dynamic(move || {
        let cur_p = page_idx.get().min(total - 1);
        let cur_zoom = zoom_pct.get();
        let cache_key = (cur_p, cur_zoom);

        let page_state = if cur_p == 0 && cur_zoom == 100 && pdf_for_stage.first_page.is_some() {
            PdfPageState::Ready(pdf_for_stage.first_page.clone().unwrap())
        } else {
            match page_cache.with(|m| m.get(&cache_key).cloned()) {
                Some(Some(bmp)) => PdfPageState::Ready(bmp),
                Some(None) => PdfPageState::Failed,
                None => PdfPageState::Pending,
            }
        };

        if matches!(page_state, PdfPageState::Pending)
            && rendering_key.get_untracked() != Some(cache_key)
        {
            rendering_key.set(Some(cache_key));
            let raw_bytes = Arc::clone(&pdf_for_stage.raw_bytes);
            let scale = (1.5 * (cur_zoom as f32 / 100.0)).clamp(0.75, 2.5);
            modal_owner.run(|| {
                live_api::spawn_app(async move {
                    #[cfg(not(target_arch = "wasm32"))]
                    let rendered = nsh_core::prelude::blocking(move || {
                        parsers::render_pdf_page_bytes(raw_bytes, cur_p, scale)
                    })
                    .await
                    .ok()
                    .flatten();
                    #[cfg(target_arch = "wasm32")]
                    let rendered = parsers::render_pdf_page_bytes(raw_bytes, cur_p, scale);

                    if modal_alive.try_with(|v| *v) != Some(true) {
                        return;
                    }
                    page_cache.update(|m| {
                        if m.len() >= 6 {
                            m.clear();
                        }
                        m.insert(cache_key, rendered);
                    });
                    if rendering_key.get_untracked() == Some(cache_key) {
                        let _ = rendering_key.try_set(None);
                    }
                });
            });
        }

        let (page_w, page_h) = pdf_for_stage
            .page_sizes
            .get(cur_p)
            .copied()
            .unwrap_or((595.0, 842.0));
        let aspect = (page_w / page_h.max(1.0)).clamp(0.35, 3.0);
        let base_w = if full_bleed_mobile {
            356.0_f32
        } else {
            620.0 * (cur_zoom as f32 / 100.0)
        };
        let disp_w = base_w.clamp(240.0, 1100.0);
        let disp_h = (disp_w / aspect).clamp(180.0, 1600.0);

        match page_state {
            PdfPageState::Ready(bmp) => view()
                .w(px(disp_w))
                .h(px(disp_h))
                .rounded(px(6.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .shadow_sm()
                .overflow_hidden()
                .child(
                    image(ImageSrc::rgba(
                        bmp.width,
                        bmp.height,
                        SharedRgba(Arc::clone(&bmp.rgba)),
                    ))
                    .w(px(disp_w))
                    .h(px(disp_h)),
                ),
            PdfPageState::Failed => view()
                .test_id("file-preview-pdf-page-error")
                .w(px(disp_w))
                .h(px(disp_h.min(420.0)))
                .rounded(px(6.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .p(px(24.0))
                .child(
                    ui_col(8.0)
                        .items_center()
                        .child(ico(Ic::FileText, 24.0, P::ink3()))
                        .child(
                            txt(s.t("nshFilePreviewErrMalformed"), 12.5, P::ink3()).text_center(),
                        ),
                ),
            PdfPageState::Pending => view()
                .w(px(disp_w))
                .h(px(disp_h.min(540.0)))
                .rounded(px(6.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .child(txt(s.t("mediaLoadingPreview"), 12.5, P::ink3())),
        }
    });

    let stage = scroll()
        .flex_1()
        .w_full()
        .h_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .bg(P::subtle())
        .child(
            view()
                .w_full()
                .items_center()
                .px(px([24.0, 12.0][full_bleed_mobile as usize]))
                .py(px([20.0, 12.0][full_bleed_mobile as usize]))
                .child(stage_card),
        );

    let main_area = if !full_bleed_mobile {
        let rail = when(
            move || thumbs_open.get(),
            move || {
                let mut pages_col = ui_col(8.0).w_full().p(px(10.0)).items_center();
                for idx in 0..total {
                    pages_col = pages_col.child(
                        ui_pressable(&format!("file-preview-pdf-page-{idx}"), move || {
                            page_idx.set(idx);
                        })
                        .w(px(96.0))
                        .p(px(6.0))
                        .rounded(px(7.0))
                        .bg(move || {
                            if page_idx.get().min(total - 1) == idx {
                                P::accent_soft()
                            } else {
                                P::transparent()
                            }
                        })
                        .hover(move |st| {
                            st.bg(move || {
                                if page_idx.get().min(total - 1) == idx {
                                    P::accent_soft()
                                } else {
                                    P::well()
                                }
                            })
                        })
                        .child(
                            ui_col(5.0)
                                .items_center()
                                .child(
                                    view()
                                        .w(px(72.0))
                                        .h(px(96.0))
                                        .rounded(px(4.0))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(move || {
                                            if page_idx.get().min(total - 1) == idx {
                                                P::accent()
                                            } else {
                                                P::line_strong()
                                            }
                                        })
                                        .p(px(8.0))
                                        .flex_col()
                                        .gap(px(5.0))
                                        .child(
                                            view()
                                                .w(relative(0.65))
                                                .h(px(4.0))
                                                .rounded(px(2.0))
                                                .bg(P::ink4()),
                                        )
                                        .child(
                                            view()
                                                .w(relative(0.9))
                                                .h(px(3.5))
                                                .rounded(px(2.0))
                                                .bg(P::well()),
                                        )
                                        .child(
                                            view()
                                                .w(relative(0.75))
                                                .h(px(3.5))
                                                .rounded(px(2.0))
                                                .bg(P::well()),
                                        ),
                                )
                                .child(
                                    ui_txt((idx + 1).to_string(), 11.0, SB, P::ink3())
                                        .text_color(move || {
                                            if page_idx.get().min(total - 1) == idx {
                                                P::accent()
                                            } else {
                                                P::ink3()
                                            }
                                        })
                                        .font_family(F::MONO),
                                ),
                        ),
                    );
                }
                view()
                    .w(px(126.0))
                    .flex_shrink_0()
                    .h_full()
                    .bg(P::sheet_bg())
                    .border_r_1()
                    .border_color(P::line())
                    .child(
                        scroll()
                            .flex_1()
                            .w_full()
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(pages_col),
                    )
            },
        );
        view()
            .flex_row()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(rail)
            .child(stage)
            .into_element()
    } else {
        stage.into_element()
    };

    let footer = if full_bleed_mobile {
        ui_row(8.0)
            .w_full()
            .px(px(14.0))
            .pt(px(8.0))
            .pb(move || px(8.0 + s.viewport_chrome_memo.get().safe_bottom))
            .bg(P::paper2())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .child(
                ui_pressable("file-preview-pdf-prev", move || {
                    page_idx.update(|i| *i = i.saturating_sub(1));
                })
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .child(ui_txt(s.t("nshFilePreviewPrevPage"), 12.0, SB, P::ink())),
            )
            .child(dynamic(move || {
                let cur_p = page_idx.get().min(total - 1);
                ui_txt(format!("{} / {total}", cur_p + 1), 12.5, SB, P::ink2()).tabular_nums()
            }))
            .child(
                ui_pressable("file-preview-pdf-next", move || {
                    page_idx.update(|i| *i = (*i + 1).min(total - 1));
                })
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .center()
                .child(ui_txt(s.t("nshFilePreviewNextPage"), 12.0, SB, P::ink())),
            )
            .into_element()
    } else {
        dynamic(move || {
            let cur_p = page_idx.get().min(total - 1);
            let cur_zoom = zoom_pct.get();
            let stats = s.tr_args(
                "nshFilePreviewPdfStats",
                &[
                    ("page", &(cur_p + 1).to_string()),
                    ("total", &total.to_string()),
                    ("zoom", &cur_zoom.to_string()),
                ],
            );
            status_footer(s, false, stats, s.tr("nshFilePreviewLocalDecodeBadge"))
        })
        .into_element()
    };

    view()
        .key("fp-pdf")
        .test_id("file-preview-pdf")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(main_area)
        .child(footer)
}

// ── 5. Archive Explorer (Split Pane + Inline In-Memory Sub-File Preview) ─────

type ArchiveSubPreviewSignal = Signal<
    Option<(
        String,
        Result<Arc<ParsedFilePreview>, FilePreviewDecodeError>,
    )>,
>;

#[allow(clippy::too_many_arguments)]
fn render_archive_view(
    s: ClientStore,
    arch: ParsedArchive,
    selected_path: Signal<Option<String>>,
    sub_preview: ArchiveSubPreviewSignal,
    sub_loading: Signal<bool>,
    sub_signals: ArchiveSubSignals,
    search_query: Signal<String>,
    full_bleed_mobile: bool,
    modal_owner: nsh_core::prelude::Owner,
    modal_alive: Stored<bool>,
) -> View {
    let arch_arc = Arc::new(arch);

    // Auto-select first previewable entry on Desktop once (untracked so selecting never tears down left tree scroll!)
    if !full_bleed_mobile
        && selected_path.get_untracked().is_none()
        && let Some(first) = arch_arc.entries.iter().find(|e| e.previewable)
    {
        let p_str = first.path.clone();
        trigger_archive_subpreview(
            Arc::clone(&arch_arc.raw_bytes),
            arch_arc.kind,
            p_str,
            selected_path,
            sub_preview,
            sub_loading,
            sub_signals,
            modal_owner,
            modal_alive,
        );
    }

    let arch_for_list = Arc::clone(&arch_arc);
    let build_tree_pane = move || {
        let arch_l = Arc::clone(&arch_for_list);
        let entry_count = arch_l.entries.len();
        let list_dynamic = dynamic(move || {
            let q_lower = search_query.get().trim().to_ascii_lowercase();
            let mut list_col = ui_col(2.0).w_full().p(px(8.0));
            let mut last_folder = String::new();
            let mut visible_count = 0usize;

            for (idx, entry) in arch_l.entries.iter().enumerate() {
                if !q_lower.is_empty() && !entry.path.to_ascii_lowercase().contains(&q_lower) {
                    continue;
                }
                visible_count += 1;
                if !entry.folder.is_empty() && entry.folder != last_folder {
                    last_folder = entry.folder.clone();
                    list_col = list_col.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(8.0))
                            .pt(px(8.0))
                            .pb(px(3.0))
                            .child(ico(Ic::Folder, 13.0, P::ink3()))
                            .child(ui_txt(entry.folder.clone(), 11.5, SB, P::ink3()).truncate()),
                    );
                }

                let badge = att::file_badge_style(&entry.file_name, "");
                let raw_bytes = Arc::clone(&arch_l.raw_bytes);
                let kind = arch_l.kind;
                let path_for_click = entry.path.clone();
                let path_for_bg = entry.path.clone();
                let path_for_hover = entry.path.clone();
                let path_for_fg = entry.path.clone();
                let can_preview = entry.previewable;
                let size_lbl = att::format_file_size(entry.raw_size);

                list_col = list_col.child(
                    ui_pressable(&format!("file-preview-archive-entry-{idx}"), move || {
                        if selected_path.get_untracked().as_deref() == Some(path_for_click.as_str())
                        {
                            return;
                        }
                        if can_preview {
                            trigger_archive_subpreview(
                                Arc::clone(&raw_bytes),
                                kind,
                                path_for_click.clone(),
                                selected_path,
                                sub_preview,
                                sub_loading,
                                sub_signals,
                                modal_owner,
                                modal_alive,
                            );
                        } else {
                            sub_signals.reset();
                            selected_path.set(Some(path_for_click.clone()));
                            sub_preview.set(Some((
                                path_for_click.clone(),
                                Err(FilePreviewDecodeError::Unsupported),
                            )));
                        }
                    })
                    .w_full()
                    .min_h(px([34.0, 46.0][full_bleed_mobile as usize]))
                    .pl(px(if entry.folder.is_empty() { 8.0 } else { 20.0 }))
                    .pr(px(10.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .bg(move || {
                        if selected_path.get().as_deref() == Some(path_for_bg.as_str()) {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        }
                    })
                    .hover(move |st| {
                        let p_h = path_for_hover.clone();
                        st.bg(move || {
                            if selected_path.get().as_deref() == Some(p_h.as_str()) {
                                P::accent_soft()
                            } else {
                                P::well()
                            }
                        })
                    })
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .items_center()
                            .child(
                                view()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(5.0))
                                    .bg(badge.bg)
                                    .border_1()
                                    .border_color(badge.border)
                                    .center()
                                    .flex_shrink_0()
                                    .child(
                                        ui_txt(badge.short_label, 8.5, FontWeight::BOLD, badge.fg)
                                            .font_family(F::MONO),
                                    ),
                            )
                            .child(
                                ui_txt(entry.file_name.clone(), 12.5, MED, P::ink())
                                    .text_color(move || {
                                        if selected_path.get().as_deref()
                                            == Some(path_for_fg.as_str())
                                        {
                                            P::accent()
                                        } else {
                                            P::ink()
                                        }
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            )
                            .child(
                                txt(size_lbl, 11.0, P::ink3())
                                    .font_family(F::MONO)
                                    .tabular_nums()
                                    .flex_shrink_0(),
                            ),
                    ),
                );
            }

            if visible_count == 0 {
                list_col = list_col.child(view().w_full().py(px(28.0)).center().child(txt(
                    s.t("nshFilePreviewNoMatches"),
                    12.5,
                    P::ink3(),
                )));
            }
            list_col
        });

        ui_col(0.0)
            .w(if full_bleed_mobile {
                relative(1.0)
            } else {
                px(320.0).into()
            })
            .flex_shrink_0()
            .h_full()
            .bg(P::sheet_bg())
            .border_r_1()
            .border_color(if full_bleed_mobile {
                P::transparent()
            } else {
                P::line_strong()
            })
            .child(
                ui_row(8.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(P::paper2())
                    .border_b_1()
                    .border_color(P::line())
                    .justify_between()
                    .child(txt(s.t("nshFilePreviewArchiveTreeTitle"), 11.5, P::ink3()))
                    .child(
                        txt(
                            s.tr_args(
                                "nshFilePreviewArchiveEntryCount",
                                &[("count", &entry_count.to_string())],
                            ),
                            11.0,
                            P::ink3(),
                        )
                        .tabular_nums(),
                    ),
            )
            .child(
                scroll()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(list_dynamic),
            )
    };

    // Sub-file preview pane (isolated dynamic so sub-preview state changes never reset tree scroll!)
    let build_sub_pane = move || {
        ui_col(0.0)
            .test_id("file-preview-archive-subpreview")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(P::surface())
            .child(dynamic(move || {
                let mut inner = ui_col(0.0).flex_1().w_full().min_h(px(0.0));
                if let Some(ref sel_p) = selected_path.get() {
                    let mut sub_hdr = ui_row(8.0)
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .bg(P::subtle())
                        .border_b_1()
                        .border_color(P::line());
                    if full_bleed_mobile {
                        sub_hdr = sub_hdr.child(
                            ui_pressable("file-preview-archive-back", move || {
                                selected_path.set(None);
                                sub_preview.set(None);
                            })
                            .min_h(px(36.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .center()
                            .child(
                                ui_row(4.0)
                                    .child(ico(Ic::ChevronLeft, 14.0, P::ink()))
                                    .child(ui_txt(s.t("back"), 12.0, SB, P::ink())),
                            ),
                        );
                    }
                    sub_hdr = sub_hdr.child(
                        ui_txt(sel_p.clone(), 12.0, SB, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    );
                    inner = inner.child(sub_hdr);

                    if sub_loading.get() {
                        inner = inner.child(loading_skeleton_view(s, full_bleed_mobile));
                    } else if let Some((_, res)) = sub_preview.get() {
                        match res {
                            Ok(sub_parsed) => {
                                inner = inner.child(render_archive_sub_content(
                                    s,
                                    sub_parsed,
                                    sub_signals,
                                    full_bleed_mobile,
                                    modal_owner,
                                    modal_alive,
                                ));
                            }
                            Err(err) => {
                                inner = inner.child(view().flex_1().center().p(px(24.0)).child(
                                    txt(s.t(err.i18n_key()), 12.5, P::ink3()).text_center(),
                                ));
                            }
                        }
                    }
                } else {
                    inner = inner.child(view().flex_1().center().p(px(24.0)).child(
                        txt(s.t("nshFilePreviewArchiveSelectHint"), 12.5, P::ink3()).text_center(),
                    ));
                }
                inner
            }))
    };

    let main_area = if full_bleed_mobile {
        let has_sel_memo = computed(move || selected_path.get().is_some());
        dynamic(move || {
            if has_sel_memo.get() {
                build_sub_pane()
            } else {
                build_tree_pane()
            }
        })
        .into_element()
    } else {
        view()
            .flex_row()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(build_tree_pane())
            .child(build_sub_pane())
            .into_element()
    };

    let savings_pct = if arch_arc.total_raw_bytes > 0
        && arch_arc.total_raw_bytes > arch_arc.total_compressed_bytes
    {
        (((arch_arc.total_raw_bytes - arch_arc.total_compressed_bytes) as f64
            / arch_arc.total_raw_bytes as f64)
            * 100.0)
            .round() as u32
    } else {
        0
    };
    let footer_left = s.tr_args(
        "nshFilePreviewArchiveStats",
        &[
            ("count", &arch_arc.entries.len().to_string()),
            ("raw", &att::format_file_size(arch_arc.total_raw_bytes)),
            ("saved", &savings_pct.to_string()),
        ],
    );

    view()
        .key("fp-archive")
        .test_id("file-preview-archive")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(main_area)
        .child(status_footer(
            s,
            full_bleed_mobile,
            footer_left,
            s.tr("nshFilePreviewLocalDecodeBadge"),
        ))
}

#[allow(clippy::too_many_arguments)]
fn trigger_archive_subpreview(
    raw_bytes: Arc<Vec<u8>>,
    kind: ArchiveKind,
    path: String,
    selected_path: Signal<Option<String>>,
    sub_preview: ArchiveSubPreviewSignal,
    sub_loading: Signal<bool>,
    sub_signals: ArchiveSubSignals,
    modal_owner: nsh_core::prelude::Owner,
    modal_alive: Stored<bool>,
) {
    sub_signals.reset();
    selected_path.set(Some(path.clone()));
    sub_loading.set(true);
    let path_bg = path.clone();
    modal_owner.run(|| {
        live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let res = nsh_core::prelude::blocking(move || {
                parsers::decode_archive_subfile(raw_bytes, kind, &path_bg).map(Arc::new)
            })
            .await
            .unwrap_or(Err(FilePreviewDecodeError::Malformed));
            #[cfg(target_arch = "wasm32")]
            let res = parsers::decode_archive_subfile(raw_bytes, kind, &path_bg).map(Arc::new);

            if modal_alive.try_with(|v| *v) == Some(true)
                && selected_path.get_untracked().as_deref() == Some(path.as_str())
            {
                let _ = sub_preview.try_set(Some((path, res)));
                let _ = sub_loading.try_set(false);
            }
        });
    });
}

fn render_archive_sub_content(
    s: ClientStore,
    parsed: Arc<ParsedFilePreview>,
    sub_signals: ArchiveSubSignals,
    full_bleed_mobile: bool,
    modal_owner: nsh_core::prelude::Owner,
    modal_alive: Stored<bool>,
) -> View {
    match parsed.as_ref() {
        ParsedFilePreview::Spreadsheet(sp) => render_spreadsheet_view(
            s,
            sp.clone(),
            sub_signals.sheet_idx,
            sub_signals.sheet_sort,
            sub_signals.sheet_cell,
            sub_signals.sub_search_query,
            full_bleed_mobile,
        ),
        ParsedFilePreview::WordDoc(doc) => render_word_doc_view(
            s,
            doc.clone(),
            sub_signals.doc_toc_open,
            sub_signals.doc_active_toc,
            sub_signals.sub_search_query,
            full_bleed_mobile,
        ),
        ParsedFilePreview::SlideDeck(deck) => {
            let body = render_slide_deck_view(
                s,
                deck.clone(),
                sub_signals.slide_idx,
                sub_signals.slide_notes_open,
                full_bleed_mobile,
            );
            if full_bleed_mobile {
                return body;
            }
            let total = deck.slides.len().max(1);
            let bar = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(6.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    ui_row(4.0)
                        .child(mini_pill_btn(
                            "file-preview-sub-slide-prev",
                            Ic::ChevronLeft,
                            move || SharedString::from(s.tr("nshFilePreviewPrevSlide")),
                            move || sub_signals.slide_idx.update(|i| *i = i.saturating_sub(1)),
                        ))
                        .child(dynamic(move || {
                            let cur = (sub_signals.slide_idx.get() + 1).min(total);
                            ui_txt(format!("{cur} / {total}"), 11.0, SB, P::ink2()).tabular_nums()
                        }))
                        .child(mini_pill_btn(
                            "file-preview-sub-slide-next",
                            Ic::ChevronRight,
                            move || SharedString::from(s.tr("nshFilePreviewNextSlide")),
                            move || {
                                sub_signals
                                    .slide_idx
                                    .update(|i| *i = (*i + 1).min(total - 1))
                            },
                        )),
                )
                .child(tool_btn(
                    "file-preview-sub-notes-toggle",
                    Ic::FileText,
                    move || SharedString::from(s.tr("nshFilePreviewSpeakerNotes")),
                    move || sub_signals.slide_notes_open.get(),
                    false,
                    move || {
                        sub_signals
                            .slide_notes_open
                            .set(!sub_signals.slide_notes_open.get_untracked())
                    },
                ));
            ui_col(0.0)
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(bar)
                .child(body)
        }
        ParsedFilePreview::Pdf(pdf) => {
            let body = render_pdf_view(
                s,
                pdf.clone(),
                sub_signals.pdf_page_idx,
                sub_signals.pdf_zoom_pct,
                sub_signals.pdf_thumbs_open,
                sub_signals.pdf_page_cache,
                sub_signals.pdf_rendering_key,
                full_bleed_mobile,
                modal_owner,
                modal_alive,
            );
            if full_bleed_mobile {
                return body;
            }
            let total = pdf.page_count.max(1);
            let bar = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(6.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    ui_row(4.0)
                        .child(mini_pill_btn(
                            "file-preview-sub-pdf-prev",
                            Ic::ChevronLeft,
                            move || SharedString::from(s.tr("nshFilePreviewPrevPage")),
                            move || {
                                sub_signals
                                    .pdf_page_idx
                                    .update(|i| *i = i.saturating_sub(1))
                            },
                        ))
                        .child(dynamic(move || {
                            let cur = (sub_signals.pdf_page_idx.get() + 1).min(total);
                            ui_txt(format!("{cur} / {total}"), 11.0, SB, P::ink2()).tabular_nums()
                        }))
                        .child(mini_pill_btn(
                            "file-preview-sub-pdf-next",
                            Ic::ChevronRight,
                            move || SharedString::from(s.tr("nshFilePreviewNextPage")),
                            move || {
                                sub_signals
                                    .pdf_page_idx
                                    .update(|i| *i = (*i + 1).min(total - 1))
                            },
                        )),
                )
                .child(
                    ui_row(4.0)
                        .child(mini_pill_btn(
                            "file-preview-sub-pdf-zoom-out",
                            Ic::Minus,
                            move || SharedString::from(s.tr("nshFilePreviewZoomOut")),
                            move || {
                                sub_signals
                                    .pdf_zoom_pct
                                    .update(|z| *z = z.saturating_sub(25).max(75));
                            },
                        ))
                        .child(dynamic(move || {
                            let zoom = sub_signals.pdf_zoom_pct.get();
                            ui_txt(format!("{zoom}%"), 11.0, SB, P::ink2()).tabular_nums()
                        }))
                        .child(mini_pill_btn(
                            "file-preview-sub-pdf-zoom-in",
                            Ic::Plus,
                            move || SharedString::from(s.tr("nshFilePreviewZoomIn")),
                            move || {
                                sub_signals.pdf_zoom_pct.update(|z| *z = (*z + 25).min(200));
                            },
                        )),
                );
            ui_col(0.0)
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(bar)
                .child(body)
        }
        ParsedFilePreview::Svg(svg_doc) => render_svg_view(
            s,
            svg_doc,
            sub_signals.svg_bg_mode,
            sub_signals.svg_zoom_pct,
            full_bleed_mobile,
        ),
        ParsedFilePreview::Structured(sd) => render_structured_tree_view(
            s,
            sd.clone(),
            sub_signals.collapsed_json_paths,
            sub_signals.sub_search_query,
            full_bleed_mobile,
        ),
        ParsedFilePreview::Diff(diff) => render_diff_view(
            s,
            diff.clone(),
            sub_signals.sub_search_query,
            full_bleed_mobile,
        ),
        ParsedFilePreview::RasterImage(bmp) => {
            render_raster_bitmap_view(s, bmp.clone(), full_bleed_mobile)
        }
        ParsedFilePreview::PlainText { text, language, .. } => {
            let is_md = *language == Some("markdown");
            render_text_or_code_body(
                s,
                full_bleed_mobile,
                None,
                text.clone(),
                is_md,
                *language,
                if is_md { 0 } else { 1 },
                true,
                "",
            )
        }
        ParsedFilePreview::Archive(_) => view().flex_1().center().child(txt(
            s.t("nshFilePreviewUnsupportedHint"),
            12.5,
            P::ink3(),
        )),
    }
}

// ── 6. Vector SVG Previewer (resvg RGBA + Background Switcher + Zoom) ────────

fn render_svg_view(
    s: ClientStore,
    svg_doc: &ParsedSvg,
    bg_mode: Signal<u8>,
    zoom_pct: Signal<u32>,
    full_bleed_mobile: bool,
) -> View {
    let cur_bg = bg_mode.get();
    let cur_zoom = zoom_pct.get();
    let stage_bg = match cur_bg {
        1 => P::surface(),
        2 => P::video_stage_bg(),
        _ => P::subtle(),
    };

    let aspect = (svg_doc.viewbox_w / svg_doc.viewbox_h.max(1.0)).clamp(0.2, 5.0);
    let base_max = if full_bleed_mobile { 240.0_f32 } else { 360.0 };
    let scaled = (base_max * (cur_zoom as f32 / 100.0)).clamp(64.0, 960.0);
    let (disp_w, disp_h) = if aspect >= 1.0 {
        (scaled, scaled / aspect)
    } else {
        (scaled * aspect, scaled)
    };

    let bg_tab = |id: &str, mode: u8, key: &'static str| {
        let active = cur_bg == mode;
        ui_pressable(id, move || bg_mode.set(mode))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(if active {
                P::surface()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if active { P::line() } else { P::transparent() })
            .child(ui_txt(
                s.t(key),
                11.0,
                SB,
                if active { P::ink() } else { P::ink3() },
            ))
    };

    let toolbar = ui_row(8.0)
        .w_full()
        .px(px(14.0))
        .py(px(7.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .justify_between()
        .child(
            ui_row(2.0)
                .p(px(2.0))
                .rounded(px(8.0))
                .bg(P::paper2())
                .border_1()
                .border_color(P::line())
                .child(bg_tab(
                    "file-preview-svg-bg-neutral",
                    0,
                    "nshFilePreviewSvgBgNeutral",
                ))
                .child(bg_tab(
                    "file-preview-svg-bg-light",
                    1,
                    "nshFilePreviewSvgBgLight",
                ))
                .child(bg_tab(
                    "file-preview-svg-bg-dark",
                    2,
                    "nshFilePreviewSvgBgDark",
                )),
        )
        .child(
            ui_row(2.0)
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(8.0))
                .bg(P::paper2())
                .border_1()
                .border_color(P::line())
                .child(tool_btn(
                    "file-preview-svg-zoom-out",
                    Ic::Minus,
                    move || SharedString::from(s.tr("nshFilePreviewZoomOut")),
                    || false,
                    false,
                    move || zoom_pct.update(|z| *z = z.saturating_sub(25).max(50)),
                ))
                .child(
                    ui_txt(format!("{cur_zoom}%"), 11.0, SB, P::ink2())
                        .tabular_nums()
                        .px(px(4.0)),
                )
                .child(tool_btn(
                    "file-preview-svg-zoom-in",
                    Ic::Plus,
                    move || SharedString::from(s.tr("nshFilePreviewZoomIn")),
                    || false,
                    false,
                    move || zoom_pct.update(|z| *z = (*z + 25).min(300)),
                )),
        );

    let canvas = scroll()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .bg(stage_bg)
        .child(
            view().w_full().min_h(px(320.0)).p(px(28.0)).center().child(
                view()
                    .p(px(16.0))
                    .rounded(px(R::MD))
                    .border_1()
                    .border_color(P::line_strong())
                    .child(
                        image(ImageSrc::rgba(
                            svg_doc.bitmap.width,
                            svg_doc.bitmap.height,
                            SharedRgba(Arc::clone(&svg_doc.bitmap.rgba)),
                        ))
                        .w(px(disp_w))
                        .h(px(disp_h)),
                    ),
            ),
        );

    let dims_str = s.tr_args(
        "nshFilePreviewSvgStats",
        &[
            ("w", &format!("{}", svg_doc.viewbox_w.round() as u32)),
            ("h", &format!("{}", svg_doc.viewbox_h.round() as u32)),
            ("paths", &svg_doc.path_count.to_string()),
        ],
    );

    view()
        .key("fp-svg")
        .test_id("file-preview-svg")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(toolbar)
        .child(canvas)
        .child(status_footer(
            s,
            full_bleed_mobile,
            dims_str,
            s.tr("nshFilePreviewLocalDecodeBadge"),
        ))
}

fn render_raster_bitmap_view(
    s: ClientStore,
    bmp: RenderedPageBitmap,
    full_bleed_mobile: bool,
) -> View {
    let aspect = (bmp.width as f32 / bmp.height.max(1) as f32).clamp(0.2, 5.0);
    let max_w = if full_bleed_mobile { 330.0_f32 } else { 540.0 };
    let disp_w = (bmp.width as f32).min(max_w);
    let disp_h = (disp_w / aspect).clamp(60.0, 480.0);
    view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(
            scroll()
                .flex_1()
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::subtle())
                .child(
                    view().w_full().p(px(20.0)).center().child(
                        image(ImageSrc::rgba(
                            bmp.width,
                            bmp.height,
                            SharedRgba(Arc::clone(&bmp.rgba)),
                        ))
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .rounded(px(R::SM)),
                    ),
                ),
        )
        .child(status_footer(
            s,
            full_bleed_mobile,
            format!("{} \u{00D7} {} px", bmp.width, bmp.height),
            s.tr("nshFilePreviewLocalDecodeBadge"),
        ))
}

// ── 7. Structured Tree Viewer (JSON / TOML / YAML) ───────────────────────────

fn render_structured_tree_view(
    s: ClientStore,
    sd: ParsedStructuredData,
    collapsed_paths: Signal<HashSet<String>>,
    search_query: Signal<String>,
    full_bleed_mobile: bool,
) -> View {
    let left_stats = s.tr_args(
        "nshFilePreviewStructuredStats",
        &[
            ("fmt", sd.format_label),
            ("keys", &sd.key_count.to_string()),
        ],
    );
    let root_arc = Arc::new(sd.root);

    // Keep scroll() persistent outside the dynamic rows so expanding/collapsing nodes never resets scroll!
    let rows_dynamic = dynamic(move || {
        let collapsed = collapsed_paths.get();
        let q_lower = search_query.get().trim().to_ascii_lowercase();
        let mut rows_col = ui_col(1.0).w_full().p(px(14.0));
        let mut counter = 0usize;

        render_structured_node_rows(
            s,
            root_arc.as_ref(),
            0,
            &collapsed,
            collapsed_paths,
            &q_lower,
            &mut rows_col,
            &mut counter,
        );
        rows_col
    });

    view()
        .key("fp-structured")
        .test_id("file-preview-structured")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::code_surface())
                .child(rows_dynamic),
        )
        .child(status_footer(
            s,
            full_bleed_mobile,
            left_stats,
            s.tr("nshFilePreviewClickCopyPathHint"),
        ))
}

#[allow(clippy::too_many_arguments)]
fn render_structured_node_rows(
    s: ClientStore,
    node: &StructuredNode,
    depth: usize,
    collapsed: &HashSet<String>,
    collapsed_sig: Signal<HashSet<String>>,
    q_lower: &str,
    out: &mut View,
    counter: &mut usize,
) {
    if *counter >= 600 {
        return;
    }
    let idx = *counter;
    *counter += 1;
    let indent = (depth as f32) * 16.0;
    let is_coll = collapsed.contains(&node.path);

    let is_match = !q_lower.is_empty()
        && (node.key.to_ascii_lowercase().contains(q_lower)
            || match &node.value {
                StructuredValue::String(v) | StructuredValue::Number(v) => {
                    v.to_ascii_lowercase().contains(q_lower)
                }
                StructuredValue::Bool(b) => b.to_string().contains(q_lower),
                _ => false,
            });

    let path_copy = node.path.clone();
    let path_toggle = node.path.clone();

    match &node.value {
        StructuredValue::Object(children) | StructuredValue::Array(children) => {
            let is_arr = matches!(&node.value, StructuredValue::Array(_));
            let badge_txt = if is_arr {
                format!("Array \u{00B7} {}", children.len())
            } else {
                format!("Object \u{00B7} {}", children.len())
            };
            let chevron = if is_coll { "\u{25B8}" } else { "\u{25BE}" };
            let mut row = ui_pressable(&format!("file-preview-json-node-{idx}"), move || {
                collapsed_sig.update(|set| {
                    if !set.remove(&path_toggle) {
                        set.insert(path_toggle.clone());
                    }
                });
            })
            .w_full()
            .pl(px(indent + 4.0))
            .pr(px(8.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .hover(|st| st.bg(P::well()));
            if is_match {
                row = row.bg(P::amber_soft());
            }
            *out = std::mem::replace(out, view()).child(
                row.child(
                    ui_row(6.0)
                        .items_center()
                        .child(txt(chevron, 11.0, P::ink3()).w(px(12.0)))
                        .child(ui_txt(node.key.clone(), 12.0, SB, P::accent()).font_family(F::MONO))
                        .child(
                            view()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(P::paper2())
                                .border_1()
                                .border_color(P::line())
                                .child(txt(badge_txt, 10.0, P::ink3()).font_family(F::MONO)),
                        ),
                ),
            );
            if !is_coll {
                for child in children {
                    render_structured_node_rows(
                        s,
                        child,
                        depth + 1,
                        collapsed,
                        collapsed_sig,
                        q_lower,
                        out,
                        counter,
                    );
                }
            }
        }
        scalar => {
            let (val_txt, val_col) = match scalar {
                StructuredValue::Null => ("null".to_string(), P::ink3()),
                StructuredValue::Bool(b) => (b.to_string(), P::purple()),
                StructuredValue::Number(n) => (n.clone(), P::amber_text()),
                StructuredValue::String(st) => (format!("\"{st}\""), P::green_text()),
                _ => (String::new(), P::ink2()),
            };
            let mut row = ui_pressable(&format!("file-preview-json-node-{idx}"), move || {
                copy_text_checked(s, path_copy.clone(), s.tr("nshToastCopiedFileDetail"));
            })
            .w_full()
            .pl(px(indent + 22.0))
            .pr(px(8.0))
            .py(px(2.5))
            .rounded(px(5.0))
            .hover(|st| st.bg(P::well()));
            if is_match {
                row = row.bg(P::amber_soft());
            }
            *out = std::mem::replace(out, view()).child(
                row.child(
                    ui_row(6.0)
                        .items_center()
                        .child(
                            ui_txt(format!("{}:", node.key), 12.0, SB, P::accent())
                                .font_family(F::MONO)
                                .flex_shrink_0(),
                        )
                        .child(
                            txt(val_txt, 12.0, val_col)
                                .font_family(F::MONO)
                                .flex_1()
                                .min_w(px(0.0))
                                .select_text(),
                        ),
                ),
            );
        }
    }
}

// ── 8. Unified Diff / Patch Viewer ───────────────────────────────────────────

fn render_diff_view(
    s: ClientStore,
    diff: ParsedDiff,
    search_query: Signal<String>,
    full_bleed_mobile: bool,
) -> View {
    let q_lower = search_query.get().trim().to_ascii_lowercase();
    let mut rows_col = ui_col(0.0).w_full().py(px(8.0));

    for line in &diff.lines {
        if !q_lower.is_empty() && !line.content.to_ascii_lowercase().contains(&q_lower) {
            continue;
        }
        let row = match line.kind {
            DiffLineKind::FileHeader => view()
                .w_full()
                .px(px(14.0))
                .py(px(4.0))
                .bg(P::paper2())
                .border_t_1()
                .border_b_1()
                .border_color(P::line())
                .child(
                    ui_txt(line.content.clone(), 11.5, SB, P::ink())
                        .font_family(F::MONO)
                        .select_text(),
                ),
            DiffLineKind::Hunk => view()
                .w_full()
                .px(px(14.0))
                .py(px(4.0))
                .bg(P::diff_hunk_bg())
                .child(
                    ui_txt(line.content.clone(), 11.5, SB, P::diff_hunk_text())
                        .font_family(F::MONO)
                        .select_text(),
                ),
            DiffLineKind::Addition | DiffLineKind::Deletion | DiffLineKind::Context => {
                let (bg, fg, sign) = match line.kind {
                    DiffLineKind::Addition => (P::diff_add_bg(), P::diff_add_text(), "+"),
                    DiffLineKind::Deletion => (P::diff_del_bg(), P::diff_del_text(), "-"),
                    _ => (P::transparent(), P::ink2(), " "),
                };
                let old_s = line
                    .old_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                let new_s = line
                    .new_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                ui_row(8.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(1.5))
                    .bg(bg)
                    .child(
                        txt(old_s, 11.0, P::ink4())
                            .font_family(F::MONO)
                            .tabular_nums()
                            .flex_shrink_0(),
                    )
                    .child(
                        txt(new_s, 11.0, P::ink4())
                            .font_family(F::MONO)
                            .tabular_nums()
                            .flex_shrink_0(),
                    )
                    .child(
                        ui_txt(sign, 12.0, FontWeight::BOLD, fg)
                            .font_family(F::MONO)
                            .w(px(12.0))
                            .flex_shrink_0(),
                    )
                    .child(
                        txt(line.content.clone(), 12.0, fg)
                            .font_family(F::MONO)
                            .line_height(px(19.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .select_text(),
                    )
            }
        };
        rows_col = rows_col.child(row);
    }

    let stats_left = s.tr_args(
        "nshFilePreviewDiffStats",
        &[
            ("files", &diff.files_changed.to_string()),
            ("add", &diff.additions.to_string()),
            ("del", &diff.deletions.to_string()),
        ],
    );

    view()
        .key("fp-diff")
        .test_id("file-preview-diff")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::code_surface())
                .child(rows_col),
        )
        .child(status_footer(s, full_bleed_mobile, stats_left, "UTF-8"))
}

// ── 9. Markdown / Syntax-Highlighted Code / Plain Text Body ──────────────────

#[allow(clippy::too_many_arguments)]
fn render_text_or_code_body(
    s: ClientStore,
    full_bleed_mobile: bool,
    fid: Option<Uuid>,
    btxt: String,
    is_md: bool,
    clang: Option<&'static str>,
    view_mode: usize,
    should_wrap: bool,
    search_raw: &str,
) -> View {
    let q_filter = search_raw.trim().to_ascii_lowercase();
    let line_count = if btxt.is_empty() {
        0
    } else {
        btxt.lines().count().max(1)
    };
    let char_count = btxt.chars().count();
    let stats = s.tr_args(
        "nshFilePreviewStats",
        &[
            ("lines", &line_count.to_string()),
            ("chars", &char_count.to_string()),
        ],
    );
    let status_txt = if is_md && view_mode == 0 {
        format!("Markdown \u{00B7} {stats}")
    } else if let Some(l) = clang {
        format!("{stats} \u{00B7} {} \u{00B7} UTF-8", l.to_ascii_uppercase())
    } else {
        format!("{stats} \u{00B7} UTF-8")
    };

    let (pane_key, main_pane) = if is_md && view_mode == 0 && !btxt.trim().is_empty() {
        let md_key = ClientStore::markdown_content_key(&btxt);
        if !s.parsed_markdown_cache.contains_key_untracked(&md_key) {
            ms::schedule_markdown_parse(s, vec![(md_key, btxt.clone())]);
        }
        let body_sz = [14.0, 15.0][full_bleed_mobile as usize];
        let body_lh = [23.5, 24.5][full_bleed_mobile as usize];
        let fallback_txt = btxt.clone();
        let rendered = dynamic(move || {
            if let Some(entry) = s.parsed_markdown_cache.watch(md_key) {
                view()
                    .key("fp-md-ready")
                    .w_full()
                    .child(ms::render_markdown_blocks(
                        s,
                        fid.unwrap_or_else(Uuid::nil),
                        &entry.content.blocks,
                        body_sz,
                        body_lh,
                        false,
                    ))
            } else {
                view().key("fp-md-loading").w_full().child(
                    txt(fallback_txt.clone(), body_sz, P::ink2())
                        .line_height(px(body_lh))
                        .select_text(),
                )
            }
        });
        (
            "fp-md",
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(
                    view()
                        .w_full()
                        .items_center()
                        .px(px([36.0, 16.0][full_bleed_mobile as usize]))
                        .py(px([24.0, 14.0][full_bleed_mobile as usize]))
                        .child(
                            view()
                                .w_full()
                                .max_w(px(760.0))
                                .selectable(true)
                                .child(rendered),
                        ),
                )
                .into_element(),
        )
    } else if !q_filter.is_empty() {
        let mut rows_col = ui_col(0.0).w_full();
        for (idx, line) in btxt
            .lines()
            .enumerate()
            .filter(|(_, line)| line.to_ascii_lowercase().contains(&q_filter))
            .take(MAX_PREVIEW_SEARCH_RESULTS)
        {
            let row = ui_row(10.0)
                .w_full()
                .px(px(14.0))
                .py(px(3.0))
                .bg(P::accent_soft())
                .child(
                    txt(format!("{:>4}", idx + 1), 11.0, P::ink3())
                        .font_family(F::MONO)
                        .tabular_nums()
                        .flex_shrink_0(),
                )
                .child(
                    txt(line.to_string(), 12.0, P::ink())
                        .font_family(F::MONO)
                        .line_height(px(20.0))
                        .select_text(),
                );
            rows_col = rows_col.child(row);
        }
        (
            "fp-search",
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::code_surface())
                .child(view().w_full().py(px(10.0)).child(rows_col))
                .into_element(),
        )
    } else if !btxt.trim().is_empty()
        && let Some(l) = clang
    {
        let mut blk = CodeBlock::new(Some(l.to_string()), btxt);
        blk.wrap = should_wrap;
        let tv = text_view()
            .document(Some(Document::new(vec![Block::CodeBlock(blk)])))
            .styles(ms::oarchat_code_text_view_styles())
            .selectable(true)
            .code_block_language_label(false)
            .code_block_scrollbar(!should_wrap);
        let inner = if should_wrap {
            view()
                .w_full()
                .p(px([14.0, 10.0][full_bleed_mobile as usize]))
                .child(tv)
                .into_element()
        } else {
            scroll()
                .horizontal()
                .w_full()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .child(
                    view()
                        .p(px([14.0, 10.0][full_bleed_mobile as usize]))
                        .child(tv),
                )
                .into_element()
        };
        (
            "fp-code",
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::code_surface())
                .child(inner)
                .into_element(),
        )
    } else {
        let mono = txt(btxt, 12.0, P::ink2())
            .font_family(F::MONO)
            .line_height(px(20.0))
            .select_text();
        let inner = if should_wrap {
            view()
                .w_full()
                .p(px([16.0, 12.0][full_bleed_mobile as usize]))
                .child(mono)
                .into_element()
        } else {
            scroll()
                .horizontal()
                .w_full()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .child(
                    view()
                        .p(px([16.0, 12.0][full_bleed_mobile as usize]))
                        .child(mono),
                )
                .into_element()
        };
        (
            "fp-plain",
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .bg(P::code_surface())
                .child(inner)
                .into_element(),
        )
    };

    view()
        .key(pane_key)
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_col()
        .child(main_pane)
        .child(status_footer(s, full_bleed_mobile, status_txt, ""))
}

// ── 10. Refined Fallback Info Card (Zero Raw Machine MIME Noise) ─────────────

#[allow(clippy::too_many_arguments)]
fn render_refined_fallback_card(
    s: ClientStore,
    p: ViewportProfile,
    name: &str,
    friendly_type: &str,
    sz_b: u64,
    origin_channel: &str,
    badge: &att::FileBadgeStyle,
    decode_err: Option<&FilePreviewDecodeError>,
    has_fid: bool,
    allow_open_ext: bool,
    has_origin: bool,
    full_bleed_mobile: bool,
    retry_cb: impl Fn() + 'static,
    ext_cb: impl Fn() + 'static,
    dl_cb: impl Fn() + 'static,
    share_cb: impl Fn() + 'static,
    fwd_cb: impl Fn() + 'static,
    jump_cb: impl Fn() + 'static,
) -> View {
    let hint_text = match decode_err {
        Some(FilePreviewDecodeError::TooLarge { max_bytes }) => s.tr_args(
            "nshFilePreviewErrTooLarge",
            &[("limit", &att::format_file_size(*max_bytes))],
        ),
        Some(err) => s.tr(err.i18n_key()),
        None => s.tr("nshFilePreviewUnsupportedHint"),
    };

    let info_icon = view()
        .w(px(68.0))
        .h(px(68.0))
        .rounded(px(18.0))
        .bg(badge.bg)
        .border_1()
        .border_color(badge.border)
        .center()
        .child(ico(badge.icon, 30.0, badge.fg));

    let meta_cell = |label_key: &'static str, val: String, with_border_r: bool| {
        let mut cell = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .px(px(10.0))
            .py(px(9.0))
            .items_center();
        if with_border_r {
            cell = cell.border_r_1().border_color(P::line());
        }
        cell.child(txt(s.t(label_key), 10.5, P::ink3()))
            .child(ui_txt(val, 12.0, SB, P::ink()).tabular_nums().truncate())
    };

    let size_val = if sz_b > 0 {
        att::format_file_size(sz_b)
    } else {
        "\u{2014}".to_string()
    };
    let mut meta_grid = ui_row(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(meta_cell(
            "nshFilePreviewMetaType",
            friendly_type.to_string(),
            true,
        ))
        .child(meta_cell(
            "nshFilePreviewMetaSize",
            size_val,
            !origin_channel.is_empty(),
        ));
    if !origin_channel.is_empty() {
        meta_grid = meta_grid.child(meta_cell(
            "nshFilePreviewMetaSource",
            origin_channel.to_string(),
            false,
        ));
    }

    let is_fetch_failed = matches!(decode_err, Some(FilePreviewDecodeError::FetchFailed));
    let ctas = if has_fid {
        let mut row = ui_row(8.0).flex_wrap().justify_center();
        if is_fetch_failed {
            row = row.child(oarchat_button(
                "file-preview-retry-cta",
                s.tr("nshFilePreviewRetryAction"),
                V::Primary,
                p,
                retry_cb,
            ));
            if allow_open_ext {
                row = row.child(oarchat_button(
                    "file-preview-open-external-cta",
                    s.tr("mediaOpenWithSystemApp"),
                    V::Secondary,
                    p,
                    ext_cb,
                ));
            }
            row = row.child(oarchat_button(
                "file-preview-download-cta",
                s.tr("download"),
                V::Secondary,
                p,
                dl_cb,
            ));
        } else if allow_open_ext {
            row = row
                .child(oarchat_button(
                    "file-preview-open-external-cta",
                    s.tr("mediaOpenWithSystemApp"),
                    V::Primary,
                    p,
                    ext_cb,
                ))
                .child(oarchat_button(
                    "file-preview-download-cta",
                    s.tr("download"),
                    V::Secondary,
                    p,
                    dl_cb,
                ));
        } else {
            row = row.child(oarchat_button(
                "file-preview-download-cta",
                s.tr("download"),
                V::Primary,
                p,
                dl_cb,
            ));
        }
        if full_bleed_mobile {
            row = row
                .child(oarchat_button(
                    "file-preview-share-cta",
                    s.tr("mediaShareAction"),
                    V::Secondary,
                    p,
                    share_cb,
                ))
                .child(oarchat_button(
                    "file-preview-forward-cta",
                    s.tr("mediaForwardShortLabel"),
                    V::Ghost,
                    p,
                    fwd_cb,
                ));
        }
        if has_origin {
            row = row.child(oarchat_button(
                "file-preview-jump-origin-cta",
                s.tr("mediaJumpToMessageAction"),
                V::Ghost,
                p,
                jump_cb,
            ));
        }
        row
    } else if has_origin {
        ui_row(8.0)
            .flex_wrap()
            .justify_center()
            .child(oarchat_button(
                "file-preview-jump-origin-cta",
                s.tr("mediaJumpToMessageAction"),
                V::Ghost,
                p,
                jump_cb,
            ))
    } else {
        view()
    };

    view()
        .key("fp-fallback")
        .test_id("file-preview-info-card")
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .center()
        .p(px(24.0))
        .child(
            ui_col(12.0)
                .w_full()
                .max_w(px(440.0))
                .items_center()
                .child(info_icon)
                .child(ui_txt(name.to_string(), 16.0, SB, P::ink()).text_center())
                .child(
                    txt(hint_text, 12.0, P::ink3())
                        .line_height(px(19.0))
                        .text_center(),
                )
                .child(meta_grid)
                .child(view().mt(px(6.0)).child(ctas)),
        )
}

// ── Helper: Search Match Counting & Copy Extraction ──────────────────────────

fn count_parsed_matches(parsed: &ParsedFilePreview, active_sheet: usize, q_lower: &str) -> usize {
    match parsed {
        ParsedFilePreview::Spreadsheet(sp) => sp
            .sheets
            .get(active_sheet.min(sp.sheets.len().saturating_sub(1)))
            .map(|sh| {
                sh.rows
                    .iter()
                    .filter(|r| r.iter().any(|c| c.to_ascii_lowercase().contains(q_lower)))
                    .take(MAX_PREVIEW_SEARCH_RESULTS)
                    .count()
            })
            .unwrap_or(0),
        ParsedFilePreview::WordDoc(doc) => doc
            .blocks
            .iter()
            .filter(|b| match b {
                DocBlock::Heading { text, .. }
                | DocBlock::ListItem { text, .. }
                | DocBlock::Callout { text } => text.to_ascii_lowercase().contains(q_lower),
                DocBlock::Paragraph { runs } => runs
                    .iter()
                    .any(|r| r.text.to_ascii_lowercase().contains(q_lower)),
                DocBlock::Table { headers, rows } => {
                    headers
                        .iter()
                        .any(|h| h.to_ascii_lowercase().contains(q_lower))
                        || rows
                            .iter()
                            .any(|r| r.iter().any(|c| c.to_ascii_lowercase().contains(q_lower)))
                }
                DocBlock::Image { .. } => false,
            })
            .count(),
        ParsedFilePreview::Archive(arch) => arch
            .entries
            .iter()
            .filter(|e| e.path.to_ascii_lowercase().contains(q_lower))
            .count(),
        ParsedFilePreview::Structured(sd) => sd
            .raw_source
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(q_lower))
            .take(MAX_PREVIEW_SEARCH_RESULTS)
            .count(),
        ParsedFilePreview::Diff(diff) => diff
            .lines
            .iter()
            .filter(|l| l.content.to_ascii_lowercase().contains(q_lower))
            .count(),
        ParsedFilePreview::PlainText { text, .. } => text
            .lines()
            .filter(|l| l.to_ascii_lowercase().contains(q_lower))
            .take(MAX_PREVIEW_SEARCH_RESULTS)
            .count(),
        _ => 0,
    }
}

fn extract_copyable_text(
    parsed: &ParsedFilePreview,
    active_sheet: usize,
    selected_cell: Option<(usize, usize)>,
) -> String {
    match parsed {
        ParsedFilePreview::Spreadsheet(sp) => {
            if let Some(sh) = sp
                .sheets
                .get(active_sheet.min(sp.sheets.len().saturating_sub(1)))
            {
                if let Some((r, c)) = selected_cell
                    && let Some(val) = sh.rows.get(r).and_then(|row| row.get(c))
                    && !val.is_empty()
                {
                    return val.clone();
                }
                let mut lines = Vec::new();
                if !sh.headers.is_empty() {
                    lines.push(sh.headers.join("\t"));
                }
                for r in sh.rows.iter().take(200) {
                    lines.push(r.join("\t"));
                }
                return lines.join("\n");
            }
            String::new()
        }
        ParsedFilePreview::WordDoc(doc) => doc.plain_text.clone(),
        ParsedFilePreview::SlideDeck(deck) => deck
            .slides
            .iter()
            .map(|s| format!("# {}\n{}", s.title, s.body_items.join("\n")))
            .collect::<Vec<_>>()
            .join("\n\n"),
        ParsedFilePreview::Svg(svg_doc) => svg_doc.raw_source.clone(),
        ParsedFilePreview::Structured(sd) => sd.raw_source.clone(),
        ParsedFilePreview::Diff(diff) => diff.raw_source.clone(),
        ParsedFilePreview::PlainText { text, .. } => text.clone(),
        _ => String::new(),
    }
}
