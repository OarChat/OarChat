use std::sync::Arc;

use crate::color::TideAdaptivePalette as P;
use crate::controls::{ui_col, ui_pressable, ui_row, ui_txt};
use crate::icons::{TideIcon, tide_icon};
use crate::motion::{enter_modal_sheet, enter_popover, fade_backdrop};
use crate::viewport_profile::{FoldGeometry, ViewportProfile};
use nsh_core::ScrollbarSetting;
use nsh_core::geometry::relative;
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};

/// Visual surface tone for unified Quiet Precision v5.0 bottom sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetSurfaceTone {
    /// Warm ceramic docked sheet (`sheet_canvas` + `sheet_card` inset groups).
    /// Automatically adapts between Quiet Precision light and dark themes.
    #[default]
    Ceramic,
    /// Quiet Obsidian dark frosted sheet for full-screen media (photo/video)
    /// long-press menus — prevents blinding white flash over dark imagery.
    Obsidian,
}

/// Semantic accent tone for 30px / 40px sheet icon badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetBadgeTone {
    #[default]
    Neutral,
    Accent,
    Amber,
    Danger,
}

/// Optional object header rendered at the top of a bottom sheet.
pub struct SheetHeader {
    pub thumb: Option<AnyElement>,
    pub icon: Option<(TideIcon, SheetBadgeTone)>,
    pub title: String,
    pub subtitle: Option<String>,
    pub close_id: Option<String>,
    pub close_label: String,
}

impl SheetHeader {
    pub fn with_icon(
        icon: TideIcon,
        tone: SheetBadgeTone,
        title: impl Into<String>,
        subtitle: Option<String>,
        close_id: Option<String>,
        close_label: impl Into<String>,
    ) -> Self {
        Self {
            thumb: None,
            icon: Some((icon, tone)),
            title: title.into(),
            subtitle,
            close_id,
            close_label: close_label.into(),
        }
    }

    pub fn with_thumb(
        thumb: impl IntoElement,
        title: impl Into<String>,
        subtitle: Option<String>,
        close_id: Option<String>,
        close_label: impl Into<String>,
    ) -> Self {
        Self {
            thumb: Some(thumb.into_element()),
            icon: None,
            title: title.into(),
            subtitle,
            close_id,
            close_label: close_label.into(),
        }
    }

    pub fn title_only(
        title: impl Into<String>,
        subtitle: Option<String>,
        close_id: Option<String>,
        close_label: impl Into<String>,
    ) -> Self {
        Self {
            thumb: None,
            icon: None,
            title: title.into(),
            subtitle,
            close_id,
            close_label: close_label.into(),
        }
    }
}

/// High-frequency top squircle tile in a mobile bottom sheet (typically 3–4 across).
pub struct SheetQuickTile {
    pub id: String,
    pub icon: TideIcon,
    pub label: String,
    pub accent: bool,
    pub on_press: Box<dyn Fn()>,
}

impl SheetQuickTile {
    pub fn new(
        id: impl Into<String>,
        icon: TideIcon,
        label: impl Into<String>,
        accent: bool,
        on_press: impl Fn() + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            accent,
            on_press: Box::new(on_press),
        }
    }
}

/// Single action or selectable row inside a grouped inset card.
pub struct SheetRow {
    pub id: String,
    pub icon: Option<TideIcon>,
    pub badge_tone: Option<SheetBadgeTone>,
    pub label: String,
    pub subtitle: Option<String>,
    pub trailing: Option<String>,
    pub selected: bool,
    pub danger: bool,
    pub muted: bool,
    pub on_press: Box<dyn Fn()>,
}

impl SheetRow {
    pub fn action(
        id: impl Into<String>,
        icon: TideIcon,
        label: impl Into<String>,
        on_press: impl Fn() + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon: Some(icon),
            badge_tone: None,
            label: label.into(),
            subtitle: None,
            trailing: None,
            selected: false,
            danger: false,
            muted: false,
            on_press: Box::new(on_press),
        }
    }

    pub fn danger(
        id: impl Into<String>,
        icon: TideIcon,
        label: impl Into<String>,
        on_press: impl Fn() + 'static,
    ) -> Self {
        Self {
            danger: true,
            ..Self::action(id, icon, label, on_press)
        }
    }

    pub fn with_subtitle(mut self, sub: impl Into<String>) -> Self {
        let s = sub.into();
        if !s.is_empty() {
            self.subtitle = Some(s);
        }
        self
    }

    pub fn with_trailing(mut self, trailing: impl Into<String>) -> Self {
        let s = trailing.into();
        if !s.is_empty() {
            self.trailing = Some(s);
        }
        self
    }

    pub fn with_selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn with_muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    pub fn with_badge_tone(mut self, tone: SheetBadgeTone) -> Self {
        self.badge_tone = Some(tone);
        self
    }
}

/// Declarative specification for [`oarchat_bottom_sheet_panel`] and
/// [`oarchat_bottom_sheet_overlay`].
pub struct BottomSheetSpec {
    pub id: String,
    pub tone: SheetSurfaceTone,
    pub header: Option<SheetHeader>,
    pub top_slot: Option<AnyElement>,
    pub quick_tiles: Vec<SheetQuickTile>,
    pub groups: Vec<Vec<SheetRow>>,
    pub custom_card: Option<AnyElement>,
    pub footnote: Option<String>,
}

impl BottomSheetSpec {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            tone: SheetSurfaceTone::Ceramic,
            header: None,
            top_slot: None,
            quick_tiles: Vec::new(),
            groups: Vec::new(),
            custom_card: None,
            footnote: None,
        }
    }

    pub fn obsidian(id: impl Into<String>) -> Self {
        Self {
            tone: SheetSurfaceTone::Obsidian,
            ..Self::new(id)
        }
    }

    pub fn header(mut self, h: SheetHeader) -> Self {
        self.header = Some(h);
        self
    }

    pub fn top_slot(mut self, el: impl IntoElement) -> Self {
        self.top_slot = Some(el.into_element());
        self
    }

    pub fn quick_tiles(mut self, tiles: Vec<SheetQuickTile>) -> Self {
        self.quick_tiles = tiles;
        self
    }

    pub fn group(mut self, rows: Vec<SheetRow>) -> Self {
        if !rows.is_empty() {
            self.groups.push(rows);
        }
        self
    }

    pub fn custom_card(mut self, el: impl IntoElement) -> Self {
        self.custom_card = Some(el.into_element());
        self
    }

    pub fn footnote(mut self, note: impl Into<String>) -> Self {
        let s = note.into();
        if !s.is_empty() {
            self.footnote = Some(s);
        }
        self
    }
}

/// Renders an inset grouped card matching the Quiet Precision v5.0 sheet surface.
/// Useful for callers that embed reactive (`dynamic`) row lists inside a sheet
/// without remounting the outer sheet shell.
pub fn oarchat_sheet_inset_card(tone: SheetSurfaceTone, content: impl IntoElement) -> View {
    let (bg, border) = match tone {
        SheetSurfaceTone::Ceramic => (P::sheet_card(), P::sheet_card_border()),
        SheetSurfaceTone::Obsidian => (P::obsidian_sheet_card(), P::obsidian_sheet_border()),
    };
    view()
        .w_full()
        .rounded(px(15.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .flex_col()
        .child(content)
}

/// Renders an indented hairline divider inside a grouped sheet card (starts
/// aligned with row text, never cutting under the leading icon badge).
pub fn oarchat_sheet_inset_divider(tone: SheetSurfaceTone, inset_left: f32) -> View {
    let col = match tone {
        SheetSurfaceTone::Ceramic => P::sheet_divider(),
        SheetSurfaceTone::Obsidian => P::obsidian_sheet_line(),
    };
    view()
        .w_full()
        .pl(px(inset_left))
        .pr(px(14.0))
        .child(view().w_full().h(px(1.0)).bg(col))
}

/// Renders a single Quiet Precision v5.0 sheet row (used both internally by
/// `BottomSheetSpec` and directly inside reactive `dynamic(...)` sheet groups).
pub fn oarchat_sheet_row_view(row: SheetRow, tone: SheetSurfaceTone, p: ViewportProfile) -> View {
    let is_obs = tone == SheetSurfaceTone::Obsidian;
    let has_icon = row.icon.is_some();

    let (fg, sub_fg, ic_bg, ic_fg, base_bg, hover_bg, press_bg) = if row.danger {
        if is_obs {
            (
                P::obsidian_sheet_danger_fg(),
                P::lightbox_ink_muted(),
                P::obsidian_sheet_danger_bg(),
                P::obsidian_sheet_danger_fg(),
                P::transparent(),
                P::obsidian_sheet_danger_bg(),
                P::obsidian_sheet_danger_bg(),
            )
        } else {
            (
                P::red(),
                P::ink3(),
                P::red_soft(),
                P::red(),
                P::transparent(),
                P::red_soft(),
                P::red_soft(),
            )
        }
    } else if row.muted {
        (
            if is_obs {
                P::lightbox_ink_disabled()
            } else {
                P::ink4()
            },
            if is_obs {
                P::lightbox_ink_disabled()
            } else {
                P::ink4()
            },
            if is_obs {
                P::obsidian_sheet_icon_bg()
            } else {
                P::sheet_icon_bg()
            },
            if is_obs {
                P::lightbox_ink_disabled()
            } else {
                P::ink4()
            },
            P::transparent(),
            P::transparent(),
            P::transparent(),
        )
    } else if row.selected {
        (
            if is_obs {
                P::obsidian_sheet_accent_fg()
            } else {
                P::accent()
            },
            if is_obs {
                P::lightbox_ink_muted()
            } else {
                P::ink3()
            },
            if is_obs {
                P::obsidian_sheet_accent_bg()
            } else {
                P::accent_soft()
            },
            if is_obs {
                P::obsidian_sheet_accent_fg()
            } else {
                P::accent()
            },
            if is_obs {
                P::obsidian_sheet_accent_bg()
            } else {
                P::accent_soft()
            },
            if is_obs {
                P::obsidian_sheet_accent_bg()
            } else {
                P::accent_soft_hover()
            },
            if is_obs {
                P::obsidian_sheet_accent_bg()
            } else {
                P::accent_soft_hover()
            },
        )
    } else {
        let (custom_bg, custom_fg) = match row.badge_tone.unwrap_or(SheetBadgeTone::Neutral) {
            SheetBadgeTone::Neutral => (
                if is_obs {
                    P::obsidian_sheet_icon_bg()
                } else {
                    P::sheet_icon_bg()
                },
                if is_obs {
                    P::lightbox_ink_soft()
                } else {
                    P::ink2()
                },
            ),
            SheetBadgeTone::Accent => (
                if is_obs {
                    P::obsidian_sheet_accent_bg()
                } else {
                    P::accent_soft()
                },
                if is_obs {
                    P::obsidian_sheet_accent_fg()
                } else {
                    P::accent()
                },
            ),
            SheetBadgeTone::Amber => (P::amber_soft(), P::amber_text()),
            SheetBadgeTone::Danger => (P::red_soft(), P::red()),
        };
        (
            if is_obs { P::lightbox_ink() } else { P::ink() },
            if is_obs {
                P::lightbox_ink_muted()
            } else {
                P::ink3()
            },
            custom_bg,
            custom_fg,
            P::transparent(),
            if is_obs {
                P::obsidian_sheet_card_hover()
            } else {
                P::subtle()
            },
            if is_obs {
                P::obsidian_sheet_card_hover()
            } else {
                P::well()
            },
        )
    };

    let lbl_sz = T::scaled(14.5, p.text_scale);
    let lbl_lh = T::scaled_line_height(20.0, p.text_scale);
    let fw = if row.selected || row.danger {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::MEDIUM
    };

    let mut text_col = ui_col(1.5).flex_1().min_w(px(0.0)).child(
        ui_txt(row.label, lbl_sz, fw, fg)
            .line_height(px(lbl_lh))
            .truncate(),
    );
    if let Some(sub) = row.subtitle {
        text_col = text_col.child(
            ui_txt(
                sub,
                T::scaled(11.5, p.text_scale),
                FontWeight::NORMAL,
                sub_fg,
            )
            .line_height(px(16.0))
            .truncate(),
        );
    }

    let mut left = ui_row(12.0).flex_1().min_w(px(0.0));
    if let Some(ic) = row.icon {
        let badge = view()
            .flex_shrink_0()
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(8.0))
            .bg(ic_bg)
            .items_center()
            .justify_center()
            .child(tide_icon(ic, 15.5, ic_fg));
        left = left.child(badge);
    }
    left = left.child(text_col);

    let mut btn = ui_pressable(&row.id, row.on_press)
        .w_full()
        .min_h(px(48.0))
        .px(px(14.0))
        .py(px(if has_icon { 9.0 } else { 11.0 }))
        .bg(base_bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .active(move |s| s.opacity(1.0).bg(press_bg));
    if !p.is_touch {
        btn = btn.hover(move |s| s.bg(hover_bg));
    }
    btn = btn.child(left);

    if let Some(tr) = row.trailing {
        let (pill_bg, pill_fg) = if is_obs {
            (P::obsidian_sheet_icon_bg(), P::lightbox_ink_soft())
        } else {
            (P::sheet_icon_bg(), P::ink3())
        };
        let pill = view()
            .flex_shrink_0()
            .max_w(px(136.0))
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(R::FULL))
            .bg(pill_bg)
            .child(
                ui_txt(
                    tr,
                    T::scaled(11.5, p.text_scale),
                    FontWeight::MEDIUM,
                    pill_fg,
                )
                .tabular_nums()
                .truncate(),
            );
        btn = btn.child(pill);
    }

    if row.selected {
        let check_circle = view()
            .flex_shrink_0()
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(R::FULL))
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(tide_icon(TideIcon::Check, 11.5, P::on_brand()));
        btn = btn.child(check_circle);
    }

    btn
}

/// Renders the docked Quiet Precision v5.0 bottom sheet panel (without backdrop).
pub fn oarchat_bottom_sheet_panel(
    spec: BottomSheetSpec,
    p: ViewportProfile,
    safe_insets: impl Fn() -> (f32, f32, f32) + Copy + 'static,
    on_close: Arc<dyn Fn()>,
) -> View {
    let tone = spec.tone;
    let is_obs = tone == SheetSurfaceTone::Obsidian;

    let (canvas_bg, top_border, grab_col, title_fg, sub_fg, close_bg, close_hover, close_fg) =
        if is_obs {
            (
                P::obsidian_sheet_bg(),
                P::obsidian_sheet_border(),
                P::obsidian_sheet_grab(),
                P::lightbox_ink(),
                P::lightbox_ink_muted(),
                P::obsidian_sheet_close_bg(),
                P::obsidian_sheet_close_hover(),
                P::lightbox_ink_soft(),
            )
        } else {
            (
                P::sheet_canvas(),
                P::sheet_card_border(),
                P::line_strong(),
                P::ink(),
                P::ink3(),
                P::sheet_close_bg(),
                P::sheet_close_hover(),
                P::ink2(),
            )
        };

    let grabber = view()
        .flex_shrink_0()
        .w_full()
        .pt(px(8.0))
        .pb(px(6.0))
        .items_center()
        .justify_center()
        .child(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded(px(R::FULL))
                .bg(grab_col),
        );

    let mut sections = ui_col(10.0).w_full();

    if let Some(hdr) = spec.header {
        let mut hrow = ui_row(10.0).w_full().px(px(2.0)).pb(px(2.0));
        if let Some(thumb) = hdr.thumb {
            hrow = hrow.child(view().flex_shrink_0().child(thumb));
        } else if let Some((ic, bt)) = hdr.icon {
            let (ibg, ifg) = match bt {
                SheetBadgeTone::Neutral => (
                    if is_obs {
                        P::obsidian_sheet_icon_bg()
                    } else {
                        P::sheet_icon_bg()
                    },
                    if is_obs { P::lightbox_ink() } else { P::ink2() },
                ),
                SheetBadgeTone::Accent => (
                    if is_obs {
                        P::obsidian_sheet_accent_bg()
                    } else {
                        P::accent_soft()
                    },
                    if is_obs {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::accent()
                    },
                ),
                SheetBadgeTone::Amber => (P::amber_soft(), P::amber_text()),
                SheetBadgeTone::Danger => (P::red_soft(), P::red()),
            };
            let badge = view()
                .flex_shrink_0()
                .w(px(38.0))
                .h(px(38.0))
                .rounded(px(10.0))
                .bg(ibg)
                .items_center()
                .justify_center()
                .child(tide_icon(ic, 18.0, ifg));
            hrow = hrow.child(badge);
        }

        let mut meta = ui_col(1.5).flex_1().min_w(px(0.0)).child(
            ui_txt(
                hdr.title,
                T::scaled(14.5, p.text_scale),
                FontWeight::SEMIBOLD,
                title_fg,
            )
            .line_height(px(19.0))
            .truncate(),
        );
        if let Some(sub) = hdr.subtitle.filter(|s| !s.is_empty()) {
            meta = meta.child(
                ui_txt(
                    sub,
                    T::scaled(12.0, p.text_scale),
                    FontWeight::NORMAL,
                    sub_fg,
                )
                .line_height(px(16.0))
                .tabular_nums()
                .truncate(),
            );
        }
        hrow = hrow.child(meta);

        let close_tid = hdr.close_id.unwrap_or_else(|| format!("{}-close", spec.id));
        let on_x = on_close;
        // 44×44pt accessible touch target wrapping the 30×30px circular visual button
        let mut close_btn = ui_pressable(&close_tid, move || on_x())
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .mr(px(-7.0))
            .items_center()
            .justify_center()
            .accessible(true)
            .active(|s| s.scale(0.92))
            .child(
                view()
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(R::FULL))
                    .bg(close_bg)
                    .hover(move |s| s.bg(close_hover))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(TideIcon::Close, 14.0, close_fg)),
            );
        if !hdr.close_label.trim().is_empty() {
            close_btn = close_btn.label(SharedString::from(hdr.close_label));
        }
        hrow = hrow.child(close_btn);
        sections = sections.child(hrow);
    }

    if let Some(top_el) = spec.top_slot {
        sections = sections.child(top_el);
    }

    if !spec.quick_tiles.is_empty() {
        let (tile_bg, tile_border, tile_hover, tile_lbl_fg) = if is_obs {
            (
                P::obsidian_sheet_card(),
                P::obsidian_sheet_border(),
                P::obsidian_sheet_card_hover(),
                P::lightbox_ink_soft(),
            )
        } else {
            (
                P::sheet_card(),
                P::sheet_card_border(),
                P::subtle(),
                P::ink2(),
            )
        };
        let mut qrow = view().w_full().flex_row().items_stretch().gap(px(8.0));
        for tile in spec.quick_tiles {
            let (ic_bg, ic_fg) = if tile.accent {
                if is_obs {
                    (P::obsidian_sheet_accent_bg(), P::obsidian_sheet_accent_fg())
                } else {
                    (P::accent_soft(), P::accent())
                }
            } else if is_obs {
                (P::obsidian_sheet_icon_bg(), P::lightbox_ink())
            } else {
                (P::sheet_icon_bg(), P::ink())
            };
            let mut btn = ui_pressable(&tile.id, tile.on_press)
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(70.0))
                .px(px(6.0))
                .py(px(11.0))
                .rounded(px(14.0))
                .bg(tile_bg)
                .border_1()
                .border_color(tile_border)
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .active(move |s| s.scale(0.95).bg(tile_hover));
            if !p.is_touch {
                btn = btn.hover(move |s| s.bg(tile_hover));
            }
            let ic_box = view()
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(10.0))
                .bg(ic_bg)
                .items_center()
                .justify_center()
                .child(tide_icon(tile.icon, 16.5, ic_fg));
            let lbl = ui_txt(
                tile.label,
                T::scaled(11.5, p.text_scale),
                FontWeight::MEDIUM,
                tile_lbl_fg,
            )
            .line_height(px(14.0))
            .truncate();
            qrow = qrow.child(btn.child(ic_box).child(lbl));
        }
        sections = sections.child(qrow);
    }

    if let Some(custom) = spec.custom_card {
        sections = sections.child(custom);
    }

    for group in spec.groups {
        let mut gcol = ui_col(0.0).w_full();
        for (idx, row) in group.into_iter().enumerate() {
            let inset_left = if row.icon.is_some() { 56.0 } else { 14.0 };
            if idx > 0 {
                gcol = gcol.child(oarchat_sheet_inset_divider(tone, inset_left));
            }
            gcol = gcol.child(oarchat_sheet_row_view(row, tone, p));
        }
        sections = sections.child(oarchat_sheet_inset_card(tone, gcol));
    }

    if let Some(note) = spec.footnote {
        sections = sections.child(
            view().w_full().px(px(6.0)).child(
                ui_txt(
                    note,
                    T::scaled(11.5, p.text_scale),
                    FontWeight::NORMAL,
                    sub_fg,
                )
                .line_height(px(16.5)),
            ),
        );
    }

    let body_scroll = scroll()
        .w_full()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .bounces(false)
        .scrollbar(ScrollbarSetting::Hidden)
        .child(sections);

    let panel = view()
        .test_id(&spec.id)
        .relative()
        .w_full()
        .max_w(px(460.0))
        .max_h(relative(0.88))
        .rounded_t(px(24.0))
        .bg(canvas_bg)
        .border_t_1()
        .border_color(top_border)
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .pl(move || px(14.0 + safe_insets().0.max(0.0)))
        .pr(move || px(14.0 + safe_insets().1.max(0.0)))
        .pb(move || px(14.0 + safe_insets().2.max(0.0)))
        .on_press(|_: &()| {})
        .child(grabber)
        .child(body_scroll);

    enter_modal_sheet(panel, p.reduce_motion)
}

/// Full-screen overlay container + animated scrim + docked Quiet Precision v5.0
/// bottom sheet.
pub fn oarchat_bottom_sheet_overlay(
    backdrop_id: Option<&str>,
    scrim_id: Option<&str>,
    spec: BottomSheetSpec,
    p: ViewportProfile,
    safe_insets: impl Fn() -> (f32, f32, f32) + Copy + 'static,
    on_close: impl Fn() + 'static,
) -> View {
    let close_arc: Arc<dyn Fn()> = Arc::new(on_close);
    let close_scrim = Arc::clone(&close_arc);
    let close_wrap = Arc::clone(&close_arc);
    let scrim_bg = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        p.reduce_motion,
    );
    let mut dismiss_zone = view()
        .relative()
        .flex_1()
        .w_full()
        .on_press(move |_: &()| close_scrim());
    if let Some(tid) = scrim_id.or(backdrop_id) {
        dismiss_zone = dismiss_zone.test_id(tid);
    }
    let fold_insets = computed(move || {
        let win = window();
        let w = if win.width.0.is_finite() && win.width.0 > 0.0 {
            win.width.0
        } else {
            p.width
        };
        let h = win.height.0;
        let fg = FoldGeometry::resolve(reserved_regions(), w, h);
        let (sl, sr, _) = safe_insets();
        let mut eff_p = p;
        eff_p.width = w;
        eff_p.chrome.safe_left = eff_p.chrome.safe_left.max(sl.max(0.0));
        eff_p.chrome.safe_right = eff_p.chrome.safe_right.max(sr.max(0.0));
        fg.modal_horizontal_insets(&eff_p, 0.0)
    });
    let panel = oarchat_bottom_sheet_panel(
        spec,
        p,
        move || {
            let (sl, sr, sb) = safe_insets();
            // Outer wrapper already clears asymmetric side safe areas & Book Mode vertical hinge,
            // so avoid double-padding horizontally inside the sheet panel when wrapper insets apply.
            let (wl, wr, _) = fold_insets.get();
            ((sl - wl).max(0.0), (sr - wr).max(0.0), sb)
        },
        close_arc,
    );

    let mut wrap = view()
        .absolute()
        .inset_0()
        .flex_col()
        .items_center()
        .pl(move || px(fold_insets.get().0))
        .pr(move || px(fold_insets.get().1))
        .on_press(move |_: &()| close_wrap())
        .child(scrim_bg)
        .child(dismiss_zone)
        .child(panel);
    if scrim_id.is_some()
        && let Some(bid) = backdrop_id
    {
        wrap = wrap.test_id(bid);
    }
    wrap
}

// =========================================================================
// Unified Desktop Context Menu (`OarChatContextMenu`)
// =========================================================================

/// Surface variant for desktop context / popover menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContextMenuSurface {
    #[default]
    Adaptive,
    Obsidian,
}

/// Compact object header inside a desktop context menu.
pub struct ContextMenuHeader {
    pub thumb: Option<AnyElement>,
    pub icon: Option<(TideIcon, SheetBadgeTone)>,
    pub title: String,
    pub subtitle: Option<String>,
}

/// Compact icon button in a desktop Obsidian quick-bar (e.g., Lightbox More menu).
pub struct ContextMenuQuickBtn {
    pub id: String,
    pub icon: TideIcon,
    pub label: String,
    pub on_press: Box<dyn Fn()>,
}

/// Single row in a desktop context menu.
pub struct ContextMenuRow {
    pub id: String,
    pub icon: Option<TideIcon>,
    pub label: String,
    pub shortcut: Option<String>,
    pub trailing: Option<String>,
    pub selected: bool,
    pub danger: bool,
    pub muted: bool,
    pub on_press: Arc<dyn Fn()>,
}

impl ContextMenuRow {
    pub fn action(
        id: impl Into<String>,
        icon: TideIcon,
        label: impl Into<String>,
        on_press: impl Fn() + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon: Some(icon),
            label: label.into(),
            shortcut: None,
            trailing: None,
            selected: false,
            danger: false,
            muted: false,
            on_press: Arc::new(on_press),
        }
    }

    pub fn danger(
        id: impl Into<String>,
        icon: TideIcon,
        label: impl Into<String>,
        on_press: impl Fn() + 'static,
    ) -> Self {
        Self {
            danger: true,
            ..Self::action(id, icon, label, on_press)
        }
    }

    pub fn with_shortcut(mut self, kbd: impl Into<String>) -> Self {
        let s = kbd.into();
        if !s.is_empty() {
            self.shortcut = Some(s);
        }
        self
    }

    pub fn with_trailing(mut self, tr: impl Into<String>) -> Self {
        let s = tr.into();
        if !s.is_empty() {
            self.trailing = Some(s);
        }
        self
    }

    pub fn with_selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn with_muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }
}

/// Group of rows in a desktop context menu with an optional micro-heading.
pub struct ContextMenuGroup {
    pub heading: Option<String>,
    pub rows: Vec<ContextMenuRow>,
}

impl ContextMenuGroup {
    pub fn unnamed(rows: Vec<ContextMenuRow>) -> Self {
        Self {
            heading: None,
            rows,
        }
    }

    pub fn titled(heading: impl Into<String>, rows: Vec<ContextMenuRow>) -> Self {
        Self {
            heading: Some(heading.into()),
            rows,
        }
    }
}

/// Specification for [`oarchat_context_menu_card`].
pub struct ContextMenuSpec {
    pub id: String,
    pub width: f32,
    pub surface: ContextMenuSurface,
    pub header: Option<ContextMenuHeader>,
    pub top_slot: Option<AnyElement>,
    pub quick_bar: Vec<ContextMenuQuickBtn>,
    pub groups: Vec<ContextMenuGroup>,
    pub bounded_height: bool,
}

impl ContextMenuSpec {
    pub fn new(id: impl Into<String>, width: f32) -> Self {
        Self {
            id: id.into(),
            width,
            surface: ContextMenuSurface::Adaptive,
            header: None,
            top_slot: None,
            quick_bar: Vec::new(),
            groups: Vec::new(),
            bounded_height: false,
        }
    }

    /// Constrains the menu card to its parent's available height (`max_h(100%)`) and wraps
    /// menu items in a vertical `scroll().bounces(false)` container so tall dynamic menus
    /// (e.g., many channel categories) never overflow outside the desktop window.
    pub fn bounded_height(mut self) -> Self {
        self.bounded_height = true;
        self
    }

    pub fn obsidian(id: impl Into<String>, width: f32) -> Self {
        Self {
            surface: ContextMenuSurface::Obsidian,
            ..Self::new(id, width)
        }
    }

    pub fn header(mut self, h: ContextMenuHeader) -> Self {
        self.header = Some(h);
        self
    }

    pub fn top_slot(mut self, el: impl IntoElement) -> Self {
        self.top_slot = Some(el.into_element());
        self
    }

    pub fn quick_bar(mut self, btns: Vec<ContextMenuQuickBtn>) -> Self {
        self.quick_bar = btns;
        self
    }

    pub fn group(mut self, g: ContextMenuGroup) -> Self {
        if !g.rows.is_empty() {
            self.groups.push(g);
        }
        self
    }
}

/// Formats a canonical shortcut badge (e.g. `"⌘C"`, `"⇧⌘C"`, `"⌘S"`, `"⌫"`, `"⇧⎋"`)
/// for the active desktop platform: preserves Apple symbols on macOS and renders
/// familiar Windows/Linux labels (`Ctrl+C`, `Ctrl+Shift+C`, `Bksp`, `Shift+Esc`)
/// on non-Apple desktops.
pub fn format_shortcut_badge(label: &str, apple_keys: bool) -> String {
    let raw = label.trim();
    if raw.is_empty() || apple_keys {
        return raw.to_string();
    }
    match raw {
        "Space" | "space" => return "Space".to_string(),
        "\u{232B}" | "Backspace" | "backspace" => return "Bksp".to_string(),
        "\u{21E7}\u{238B}" | "Shift+Esc" | "shift+escape" => return "Shift+Esc".to_string(),
        "\u{238B}" | "Esc" | "escape" => return "Esc".to_string(),
        _ => {}
    }
    let mut rest = raw;
    let mut has_mod = false;
    let mut has_shift = false;
    let mut has_alt = false;
    loop {
        if let Some(r) = rest.strip_prefix('\u{2318}') {
            has_mod = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('\u{21E7}') {
            has_shift = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('\u{2325}') {
            has_alt = true;
            rest = r;
        } else {
            break;
        }
    }
    if !has_mod && !has_shift && !has_alt {
        return raw.to_string();
    }
    let key = match rest {
        "\u{238B}" => "Esc".to_string(),
        "\u{232B}" => "Bksp".to_string(),
        s if s.len() == 1 && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) => {
            s.to_ascii_uppercase()
        }
        other => other.to_string(),
    };
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if has_mod {
        parts.push("Ctrl");
    }
    if has_shift {
        parts.push("Shift");
    }
    if has_alt {
        parts.push("Alt");
    }
    if !key.is_empty() {
        parts.push(&key);
    }
    parts.join("+")
}

/// Translates a menu shortcut badge (e.g. `"P"`, `"⌘C"`, `"⇧⌘C"`, `"Space"`, `"⌫"`, `"⇧⎋"`)
/// into a canonical NSH keystroke chord for `on_key_with`. Returns `None` for unrecognized
/// strings so menu cards never display unbound shortcut hints.
fn shortcut_label_to_nsh_chord(label: &str) -> Option<String> {
    let raw = label.trim();
    if raw.is_empty() {
        return None;
    }
    match raw {
        "Space" | "space" => return Some("space".to_string()),
        "\u{232B}" | "Backspace" | "backspace" => return Some("backspace".to_string()),
        "\u{21E7}\u{238B}" | "Shift+Esc" | "shift+escape" => {
            return Some("shift+escape".to_string());
        }
        _ => {}
    }
    let mut rest = raw;
    let mut has_mod = false;
    let mut has_shift = false;
    let mut has_alt = false;
    loop {
        if let Some(r) = rest.strip_prefix('\u{2318}') {
            has_mod = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('\u{21E7}') {
            has_shift = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('\u{2325}') {
            has_alt = true;
            rest = r;
        } else {
            break;
        }
    }
    let key = match rest {
        "\u{238B}" => "escape".to_string(),
        "\u{232B}" => "backspace".to_string(),
        s if s.len() == 1 && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) => {
            s.to_ascii_lowercase()
        }
        _ => return None,
    };
    let mut parts: Vec<&str> = Vec::with_capacity(4);
    if has_mod {
        parts.push("mod");
    }
    if has_shift {
        parts.push("shift");
    }
    if has_alt {
        parts.push("alt");
    }
    parts.push(&key);
    Some(parts.join("+"))
}

/// Renders a unified Quiet Precision v5.0 desktop floating context menu card
/// with optional popover entry animation and live owner-scoped shortcut bindings.
pub fn oarchat_context_menu_card(
    spec: ContextMenuSpec,
    reduce_motion: bool,
    skip_enter: bool,
) -> View {
    let apple_keys = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
    let is_obs = spec.surface == ContextMenuSurface::Obsidian;
    let (bg, border, sep_col, title_fg, sub_fg, kbd_bg, kbd_border, kbd_fg) = if is_obs {
        (
            P::obsidian_sheet_bg(),
            P::obsidian_sheet_border(),
            P::obsidian_sheet_line(),
            P::lightbox_ink(),
            P::lightbox_ink_muted(),
            P::obsidian_sheet_icon_bg(),
            P::obsidian_sheet_border(),
            P::lightbox_ink_muted(),
        )
    } else {
        (
            P::menu_surface(),
            P::menu_border(),
            P::sheet_divider(),
            P::ink(),
            P::ink3(),
            P::sheet_icon_bg(),
            P::sheet_card_border(),
            P::ink3(),
        )
    };

    let mut col = ui_col(1.5).w_full();

    if let Some(hdr) = spec.header {
        let mut hrow = ui_row(9.0)
            .w_full()
            .px(px(9.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .mb(px(3.0))
            .border_b_1()
            .border_color(sep_col);
        if let Some(thumb) = hdr.thumb {
            hrow = hrow.child(view().flex_shrink_0().child(thumb));
        } else if let Some((ic, bt)) = hdr.icon {
            let (ibg, ifg) = match bt {
                SheetBadgeTone::Neutral => (
                    if is_obs {
                        P::obsidian_sheet_icon_bg()
                    } else {
                        P::sheet_icon_bg()
                    },
                    if is_obs {
                        P::lightbox_ink_soft()
                    } else {
                        P::ink2()
                    },
                ),
                SheetBadgeTone::Accent => (P::accent_soft(), P::accent()),
                SheetBadgeTone::Amber => (P::amber_soft(), P::amber_text()),
                SheetBadgeTone::Danger => (P::red_soft(), P::red()),
            };
            hrow = hrow.child(
                view()
                    .flex_shrink_0()
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .bg(ibg)
                    .items_center()
                    .justify_center()
                    .child(tide_icon(ic, 14.0, ifg)),
            );
        }
        let mut meta = ui_col(1.0).flex_1().min_w(px(0.0)).child(
            ui_txt(hdr.title, 12.5, FontWeight::SEMIBOLD, title_fg)
                .line_height(px(16.0))
                .truncate(),
        );
        if let Some(sub) = hdr.subtitle.filter(|s| !s.is_empty()) {
            meta = meta.child(
                ui_txt(sub, 11.0, FontWeight::NORMAL, sub_fg)
                    .line_height(px(14.5))
                    .tabular_nums()
                    .truncate(),
            );
        }
        col = col.child(hrow.child(meta));
    }

    if let Some(top_el) = spec.top_slot {
        col = col.child(top_el);
    }

    if !spec.quick_bar.is_empty() {
        let (qbg, qhbg, qfg) = if is_obs {
            (
                P::obsidian_sheet_card(),
                P::obsidian_sheet_card_hover(),
                P::lightbox_ink_soft(),
            )
        } else {
            (P::subtle(), P::well(), P::ink2())
        };
        let mut qrow = view()
            .w_full()
            .px(px(3.0))
            .pt(px(2.0))
            .pb(px(6.0))
            .mb(px(3.0))
            .border_b_1()
            .border_color(sep_col)
            .flex_row()
            .gap(px(4.0));
        for qb in spec.quick_bar {
            qrow = qrow.child(
                ui_pressable(&qb.id, qb.on_press)
                    .flex_1()
                    .min_w(px(0.0))
                    .py(px(6.5))
                    .px(px(3.0))
                    .rounded(px(8.0))
                    .bg(qbg)
                    .hover(move |s| s.bg(qhbg))
                    .active(|s| s.scale(0.95))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .child(tide_icon(qb.icon, 14.5, qfg))
                    .child(
                        ui_txt(qb.label, 10.5, FontWeight::MEDIUM, qfg)
                            .line_height(px(13.0))
                            .truncate(),
                    ),
            );
        }
        col = col.child(qrow);
    }

    for (gidx, group) in spec.groups.into_iter().enumerate() {
        if gidx > 0 {
            col = col.child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .py(px(4.0))
                    .child(view().w_full().h(px(1.0)).bg(sep_col)),
            );
        }
        if let Some(heading) = group.heading.filter(|s| !s.is_empty()) {
            col = col.child(
                view().w_full().px(px(9.0)).pt(px(3.0)).pb(px(2.0)).child(
                    ui_txt(heading, 10.5, FontWeight::SEMIBOLD, sub_fg)
                        .line_height(px(14.0))
                        .truncate(),
                ),
            );
        }
        for row in group.rows {
            let (fg, ic_fg, base_bg, hbg) = if row.danger {
                if is_obs {
                    (
                        P::obsidian_sheet_danger_fg(),
                        P::obsidian_sheet_danger_fg(),
                        P::transparent(),
                        P::obsidian_sheet_danger_bg(),
                    )
                } else {
                    (P::red(), P::red(), P::transparent(), P::red_soft())
                }
            } else if row.muted {
                (
                    if is_obs {
                        P::lightbox_ink_disabled()
                    } else {
                        P::ink4()
                    },
                    if is_obs {
                        P::lightbox_ink_disabled()
                    } else {
                        P::ink4()
                    },
                    P::transparent(),
                    P::transparent(),
                )
            } else if row.selected {
                (
                    if is_obs {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::accent()
                    },
                    if is_obs {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::accent()
                    },
                    if is_obs {
                        P::obsidian_sheet_accent_bg()
                    } else {
                        P::accent_soft()
                    },
                    if is_obs {
                        P::obsidian_sheet_accent_bg()
                    } else {
                        P::accent_soft_hover()
                    },
                )
            } else if is_obs {
                (
                    P::lightbox_ink(),
                    P::lightbox_ink_soft(),
                    P::transparent(),
                    P::obsidian_sheet_card_hover(),
                )
            } else {
                (P::ink(), P::ink2(), P::transparent(), P::subtle())
            };

            let mut left = ui_row(9.0).flex_1().min_w(px(0.0));
            if let Some(ic) = row.icon {
                left = left.child(tide_icon(ic, 14.5, ic_fg));
            }
            left = left.child(
                ui_txt(
                    row.label,
                    13.0,
                    if row.selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    fg,
                )
                .line_height(px(18.0))
                .truncate(),
            );

            let press_cb = Arc::clone(&row.on_press);
            let mut btn = ui_pressable(&row.id, move || press_cb())
                .w_full()
                .min_h(px(32.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(base_bg)
                .hover(move |s| s.bg(hbg))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(left);

            if let Some(tr) = row.trailing {
                btn = btn.child(
                    ui_txt(tr, 11.5, FontWeight::NORMAL, sub_fg)
                        .flex_shrink_0()
                        .truncate(),
                );
            }
            if let Some(kbd) = row.shortcut
                && let Some(chord) = shortcut_label_to_nsh_chord(&kbd)
            {
                if !row.muted {
                    let key_cb = Arc::clone(&row.on_press);
                    let opts = KeyOptions {
                        when: When::Always,
                        ..Default::default()
                    };
                    on_key_with(&chord, opts, move |_| key_cb());
                }
                let display_kbd = format_shortcut_badge(&kbd, apple_keys);
                let cap = view()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(kbd_bg)
                    .border_1()
                    .border_color(kbd_border)
                    .child(
                        ui_txt(display_kbd, 10.0, FontWeight::MEDIUM, kbd_fg)
                            .font_family(F::MONO)
                            .line_height(px(12.0)),
                    );
                btn = btn.child(cap);
            }
            if row.selected {
                btn = btn.child(tide_icon(TideIcon::Check, 13.5, ic_fg));
            }
            col = col.child(btn);
        }
    }

    let mut card = view()
        .test_id(&spec.id)
        .w(px(spec.width))
        .p(px(5.0))
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow_lg()
        .flex_col()
        .on_press(|_: &()| {});
    if spec.bounded_height {
        let scroll_tid = format!("{}-scroll", spec.id);
        card = card.max_h(relative(1.0)).overflow_hidden().child(
            scroll()
                .test_id(&scroll_tid)
                .bounces(false)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(col),
        );
    } else {
        card = card.child(col);
    }

    if skip_enter {
        card
    } else {
        enter_popover(card, reduce_motion)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_shortcut_badge, shortcut_label_to_nsh_chord};

    #[test]
    fn shortcut_badges_adapt_for_apple_vs_non_apple_desktops() {
        // macOS preserves Apple glyphs verbatim
        assert_eq!(format_shortcut_badge("\u{2318}C", true), "\u{2318}C");
        assert_eq!(
            format_shortcut_badge("\u{21E7}\u{2318}C", true),
            "\u{21E7}\u{2318}C"
        );
        assert_eq!(format_shortcut_badge("\u{232B}", true), "\u{232B}");
        assert_eq!(
            format_shortcut_badge("\u{21E7}\u{238B}", true),
            "\u{21E7}\u{238B}"
        );

        // Windows / Linux render familiar Ctrl / Shift / Alt / Bksp / Esc labels
        assert_eq!(format_shortcut_badge("\u{2318}C", false), "Ctrl+C");
        assert_eq!(
            format_shortcut_badge("\u{21E7}\u{2318}C", false),
            "Ctrl+Shift+C"
        );
        assert_eq!(format_shortcut_badge("\u{2318}S", false), "Ctrl+S");
        assert_eq!(
            format_shortcut_badge("\u{2325}\u{2318}I", false),
            "Ctrl+Alt+I"
        );
        assert_eq!(format_shortcut_badge("\u{232B}", false), "Bksp");
        assert_eq!(
            format_shortcut_badge("\u{2318}\u{232B}", false),
            "Ctrl+Bksp"
        );
        assert_eq!(
            format_shortcut_badge("\u{21E7}\u{238B}", false),
            "Shift+Esc"
        );
        assert_eq!(format_shortcut_badge("Space", false), "Space");
        assert_eq!(format_shortcut_badge("R", false), "R");

        // Underlying NSH keystroke chords always map ⌘ to cross-platform "mod"
        assert_eq!(
            shortcut_label_to_nsh_chord("\u{2318}C").as_deref(),
            Some("mod+c")
        );
        assert_eq!(
            shortcut_label_to_nsh_chord("\u{21E7}\u{2318}C").as_deref(),
            Some("mod+shift+c")
        );
        assert_eq!(
            shortcut_label_to_nsh_chord("\u{232B}").as_deref(),
            Some("backspace")
        );
        assert_eq!(
            shortcut_label_to_nsh_chord("\u{21E7}\u{238B}").as_deref(),
            Some("shift+escape")
        );
    }
}
