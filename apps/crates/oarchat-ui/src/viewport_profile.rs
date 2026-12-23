use nsh_core::platform::{ReservedRegionKind, ReservedRegions};
use oarchat_theme::TideTypography as T;

/// `< 600pt` on touch devices: Phone, iPhone Duo 5.4" outer (`466×678`), Z Fold cover (`344×832`),
/// iPad 1/3 Split / Slide Over -> `mobile_hub_shell`.
/// `>= 600pt`: iPhone Duo 7.6" portrait (`669×951`), Android foldables, iPad Portrait -> floating island shell.
pub const K_COMPACT_SHELL_BREAKPOINT: f32 = 600.0;
/// Alias retained for call sites referencing the compact-shell threshold.
pub const K_MOBILE_SHELL_BREAKPOINT: f32 = K_COMPACT_SHELL_BREAKPOINT;
/// Native desktop minimum window dimensions (points) on macOS / Windows / Linux.
pub const K_DESKTOP_MIN_WINDOW_WIDTH: f32 = 520.0;
pub const K_DESKTOP_MIN_WINDOW_HEIGHT: f32 = 520.0;
/// Desktop (`!is_touch`) auto-collapses the channel sidebar into the seamless slide-over
/// canvas sidebar below `900pt`, while keeping it docked at `900..1023pt`.
pub const K_DESKTOP_SIDEBAR_DRAWER_BREAKPOINT: f32 = 900.0;
/// Frameless web pointer viewports (`!is_touch && controls_side == None`) stay on
/// `desktop_island_shell` down to `500pt` and only fall back to `Compact` below that.
/// Native desktop windows (`controls_side != None`) never drop into `mobile_hub_shell`.
pub const K_DESKTOP_COMPACT_FALLBACK_WIDTH: f32 = 500.0;
/// `>= 716pt` on square/landscape unfolded foldables (`height <= 900pt`, `w/h >= 0.82`, e.g.
/// Android Z Fold / Mate X `736×820` & iPhone Duo landscape `951×669`): defaults to compact 2-pane
/// floating island (docked collapsible sidebar + main island) while tall iPad Portrait (`834×1194`)
/// remains in Medium slide-over drawer mode.
pub const K_FOLDABLE_DUAL_PANE_BREAKPOINT: f32 = 716.0;
/// `>= 1024pt`: Pad Landscape, tri-fold full-open (`1060×740`), & Desktop -> 3-pane floating island shell (`Expanded`).
pub const K_EXPANDED_SHELL_BREAKPOINT: f32 = 1024.0;
/// `>= 1180pt`: Wide Pad Landscape & Desktop where Sidebar + Main + Right Inspector fit side-by-side.
pub const K_THREE_PANE_BREAKPOINT: f32 = 1180.0;
/// Touch devices rotated into short phone landscape (`<= 500pt` tall, e.g. iPhone Pro Max `932×430`,
/// iPhone Duo outer landscape `678×466`) stay in `Compact` shell rather than switching into multi-pane mode.
pub const K_PHONE_LANDSCAPE_MAX_HEIGHT: f32 = 500.0;
pub const K_COMPACT_OVERLAY_BREAKPOINT: f32 = 600.0;
pub const K_DESKTOP_TOP_BAR_HEIGHT: f32 = 48.0;
pub const K_MOBILE_TOP_BAR_HEIGHT: f32 = 52.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellSizeClass {
    /// `< 600pt` (or short touch phone landscape): single-stack `mobile_hub_shell`.
    Compact,
    /// `600..1023pt`: iPhone Duo unfolded, Android foldables, Pad Portrait, 1/2 Split View.
    Medium,
    /// `>= 1024pt`: Pad Landscape, tri-fold full-open, & Desktop — Rail + Collapsible Sidebar + Floating Island + Docked Right Panel.
    #[default]
    Expanded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoldPostureKind {
    #[default]
    Flat,
    BookVertical,
    TabletopHorizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum FoldPosture {
    /// Flat display (unfolded, cover screen, or non-foldable).
    #[default]
    Flat,
    /// Vertical hinge (`Book Mode`): left pane `[0..hinge_left]`, right pane `[hinge_right..width]`.
    BookVertical { hinge_left: f32, hinge_right: f32 },
    /// Horizontal hinge (`Tabletop / Flex Mode`): top pane `[0..hinge_top]`, bottom pane `[hinge_bottom..height]`.
    TabletopHorizontal { hinge_top: f32, hinge_bottom: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FoldGeometry {
    pub posture: FoldPosture,
    /// Extra trailing top-bar clearance (pt) for inner top-right punch-hole / active UDC `Occlusion`.
    pub top_right_occlusion_inset: f32,
    /// Extra leading top-bar clearance (pt) for inner top-left camera `Occlusion`.
    pub top_left_occlusion_inset: f32,
}

/// Side edge holding iPhone Duo's asymmetric iOS 27 vertical bar (outer display),
/// where one edge carries the vertical status/camera/controls column (`>= 48pt`)
/// while the opposite titanium hinge edge remains flush (`~0pt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerticalBarSide {
    #[default]
    None,
    Left,
    Right,
}

impl FoldGeometry {
    /// Resolves foldable posture (`BookVertical` / `TabletopHorizontal`) and top-bar
    /// camera `Occlusion` insets from NSH's native `reserved_regions()` signal
    /// (unified across Apple `UIView.ReservedRegion` and Android Jetpack `FoldingFeature`).
    pub fn resolve(regions: ReservedRegions, win_w: f32, win_h: f32) -> Self {
        let mut posture = FoldPosture::Flat;
        let mut top_right_occlusion_inset = 0.0_f32;
        let mut top_left_occlusion_inset = 0.0_f32;

        if !win_w.is_finite() || win_w <= 0.0 {
            return Self::default();
        }
        for region in regions.iter() {
            let b = region.bounds;
            let (x0, y0) = (b.origin.x.0, b.origin.y.0);
            let (bw, bh) = (b.size.width.0, b.size.height.0);
            if !x0.is_finite() || !y0.is_finite() || !bw.is_finite() || !bh.is_finite() {
                continue;
            }
            match region.kind {
                ReservedRegionKind::Division => {
                    let vertical_split = bh >= bw
                        && x0 >= 220.0
                        && (win_w - (x0 + bw)) >= 220.0
                        && (win_h <= 0.0 || bh >= win_h * 0.5);
                    let horizontal_split = bw > bh
                        && win_h > 0.0
                        && y0 >= 180.0
                        && (win_h - (y0 + bh)) >= 180.0
                        && bw >= win_w * 0.5;
                    if vertical_split {
                        posture = FoldPosture::BookVertical {
                            hinge_left: x0.max(0.0),
                            hinge_right: (x0 + bw).min(win_w),
                        };
                    } else if horizontal_split {
                        posture = FoldPosture::TabletopHorizontal {
                            hinge_top: y0.max(0.0),
                            hinge_bottom: (y0 + bh).min(win_h),
                        };
                    }
                }
                ReservedRegionKind::Occlusion
                    if y0 < 56.0 && bw > 0.0 && bw < 120.0 && bh > 0.0 && bh < 96.0 =>
                {
                    if x0 > win_w * 0.65 {
                        let needed = (win_w - x0 + 8.0).clamp(0.0, 88.0);
                        top_right_occlusion_inset = top_right_occlusion_inset.max(needed);
                    } else if (x0 + bw) < win_w * 0.35 {
                        let needed = (x0 + bw + 8.0).clamp(0.0, 88.0);
                        top_left_occlusion_inset = top_left_occlusion_inset.max(needed);
                    }
                }
                _ => {}
            }
        }
        Self {
            posture,
            top_right_occlusion_inset,
            top_left_occlusion_inset,
        }
    }

    pub fn kind(self) -> FoldPostureKind {
        match self.posture {
            FoldPosture::Flat => FoldPostureKind::Flat,
            FoldPosture::BookVertical { .. } => FoldPostureKind::BookVertical,
            FoldPosture::TabletopHorizontal { .. } => FoldPostureKind::TabletopHorizontal,
        }
    }

    pub fn is_book(self) -> bool {
        matches!(self.posture, FoldPosture::BookVertical { .. })
    }

    pub fn is_tabletop(self) -> bool {
        matches!(self.posture, FoldPosture::TabletopHorizontal { .. })
    }

    /// Computes `(left_inset, right_inset, optional_max_width_cap)` for centered
    /// dialogs, command palettes, and toasts so they NEVER straddle a vertical fold
    /// crease in Book Mode and always honor asymmetric left/right safe areas
    /// (e.g., iPhone Duo outer display's 72pt trailing vertical bar).
    pub fn modal_horizontal_insets(
        self,
        vp: &ViewportProfile,
        base_pad: f32,
    ) -> (f32, f32, Option<f32>) {
        let sl = vp.chrome.safe_left.max(0.0);
        let sr = vp.chrome.safe_right.max(0.0);
        match self.posture {
            FoldPosture::BookVertical {
                hinge_left,
                hinge_right,
            } if vp.width > hinge_right + 160.0 => {
                let left_avail = (hinge_left - sl).max(0.0);
                let right_avail = (vp.width - hinge_right - sr).max(0.0);
                let pane_pad = base_pad.min(16.0);
                if right_avail >= left_avail {
                    let l = hinge_right + pane_pad;
                    let r = pane_pad + sr;
                    let cap = (right_avail - pane_pad * 2.0).max(260.0);
                    (l, r, Some(cap))
                } else {
                    let l = pane_pad + sl;
                    let r = (vp.width - hinge_left) + pane_pad;
                    let cap = (left_avail - pane_pad * 2.0).max(260.0);
                    (l, r, Some(cap))
                }
            }
            _ => {
                let l = base_pad + sl;
                let r = base_pad + sr;
                let avail = (vp.width - l - r).max(260.0);
                let cap = if (sl - sr).abs() >= 32.0 {
                    Some(avail)
                } else {
                    None
                };
                (l, r, cap)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowControlsSide {
    #[default]
    None,
    Leading,
    Trailing,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowChromeInsets {
    pub titlebar_height: f32,
    pub top_leading_inset: f32,
    pub top_trailing_inset: f32,
    pub controls_side: WindowControlsSide,
    pub top_band_intercepts_clicks: bool,
    pub safe_top: f32,
    pub safe_bottom: f32,
    pub safe_left: f32,
    pub safe_right: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportProfile {
    pub width: f32,
    pub is_touch: bool,
    pub text_scale: f32,
    pub reduce_motion: bool,
    pub chrome: WindowChromeInsets,
}

macro_rules! vp_impls {
    (const_wc { $(fn $cn:ident($($ca:tt)*) -> $cr:ty => $cb:expr;)+ } wc { $(fn $wn:ident($($wa:tt)*) -> $wr:ty => $wb:expr;)+ } vp { $($( #[$va:meta] )* fn $vn:ident(&$vs:ident $(, $pa:ident : $pt:ty)*) -> $vr:ty => $vb:expr;)+ }) => {
        impl WindowChromeInsets {
            $(pub const fn $cn($($ca)*) -> $cr { $cb })+
            $(pub fn $wn($($wa)*) -> $wr { $wb })+
        }
        impl Default for ViewportProfile {
            fn default() -> Self { Self { width: 1280.0, is_touch: false, text_scale: 1.0, reduce_motion: false, chrome: WindowChromeInsets::linux_ssd() } }
        }
        impl ViewportProfile { $($( #[$va] )* pub fn $vn(&$vs $(, $pa : $pt)*) -> $vr { $vb })+ }
    };
}

vp_impls!(
    const_wc {
        fn linux_ssd() -> Self => Self { titlebar_height: 0.0, top_leading_inset: 0.0, top_trailing_inset: 0.0, controls_side: WindowControlsSide::None, top_band_intercepts_clicks: false, safe_top: 0.0, safe_bottom: 0.0, safe_left: 0.0, safe_right: 0.0 };
        fn macos_windowed(r: f32) -> Self => Self { titlebar_height: 28.0, top_leading_inset: r + 16.0, controls_side: WindowControlsSide::Leading, ..Self::linux_ssd() };
        fn windows_app_controls() -> Self => Self { titlebar_height: 32.0, top_trailing_inset: 150.0, controls_side: WindowControlsSide::Trailing, top_band_intercepts_clicks: true, ..Self::linux_ssd() };
    }
    wc {
        fn full_bleed_top_inset(&self) -> f32 => self.titlebar_height.max(self.safe_top);
        fn dialog_top_inset(&self, base: f32) -> f32 => { let t = self.full_bleed_top_inset(); if t > 0.0 { base.max(t + 8.0) } else { base } };
    }
    vp {
        fn size_class(&self) -> ShellSizeClass => {
            if !self.is_touch {
                // Desktop stays on `desktop_island_shell` continuously across all usable
                // desktop widths (never switching to mobile bottom tabs or push-stack nav);
                // native desktop windows with OS window controls never fall back to `Compact`,
                // and frameless desktop web stays on desktop down to `500pt`.
                if self.chrome.controls_side == WindowControlsSide::None
                    && self.width < K_DESKTOP_COMPACT_FALLBACK_WIDTH
                {
                    return ShellSizeClass::Compact;
                }
                return if self.width < K_EXPANDED_SHELL_BREAKPOINT {
                    ShellSizeClass::Medium
                } else {
                    ShellSizeClass::Expanded
                };
            }
            // Symmetric horizontal safe areas (>= 24pt on BOTH sides) identify a notched/Dynamic Island
            // phone rotated into landscape even when height wasn't provided, while allowing iPhone Duo's
            // asymmetric single-side vertical bar (`safe_left = 0, safe_right = 72`) on inner landscape
            // (`951×669`) to remain in Medium/Foldable mode.
            let symmetric_phone_landscape_insets = self.width < K_EXPANDED_SHELL_BREAKPOINT
                && self.chrome.safe_left >= 24.0
                && self.chrome.safe_right >= 24.0;
            if self.width < K_COMPACT_SHELL_BREAKPOINT || symmetric_phone_landscape_insets {
                ShellSizeClass::Compact
            } else if self.width < K_EXPANDED_SHELL_BREAKPOINT {
                ShellSizeClass::Medium
            } else {
                ShellSizeClass::Expanded
            }
        };
        fn size_class_with_height(&self, height: f32) -> ShellSizeClass => {
            if self.is_touch && height > 0.0 && height <= K_PHONE_LANDSCAPE_MAX_HEIGHT {
                ShellSizeClass::Compact
            } else {
                self.size_class()
            }
        };
        /// Prioritizes an active foldable hinge (`TabletopHorizontal` / `BookVertical`)
        /// over narrow width/height compact thresholds so narrow clamshell/fold devices
        /// (e.g. `390×840pt` with a horizontal crease) enter the hinge-aware shell
        /// instead of falling back to the single-pane mobile hub.
        fn size_class_with_fold(&self, height: f32, fold: FoldGeometry) -> ShellSizeClass => {
            let base = self.size_class_with_height(height);
            if base == ShellSizeClass::Compact && (fold.is_tabletop() || fold.is_book()) {
                ShellSizeClass::Medium
            } else {
                base
            }
        };
        /// Width- and safe-area-only compact shell check (does not inspect window height
        /// or foldable hinge posture). Prefer `store.viewport_flags_memo` (`ViewportFlags`)
        /// in app/view logic so short landscape phones and foldables stay in sync with the shell.
        fn is_compact_shell(&self) -> bool => self.size_class() == ShellSizeClass::Compact;
        fn is_medium_shell(&self) -> bool => self.size_class() == ShellSizeClass::Medium;
        fn is_expanded_shell(&self) -> bool => self.size_class() == ShellSizeClass::Expanded;
        fn is_pad_shell(&self) -> bool => self.is_touch && !self.is_compact_shell();
        fn is_pad_shell_with_height(&self, height: f32) -> bool => self.is_touch && self.size_class_with_height(height) != ShellSizeClass::Compact;
        /// Unfolded book-style foldables (Android Z Fold / Mate X `736×820`, iPhone Duo landscape
        /// `951×669`) open directly into a 2-pane floating island (collapsible sidebar + main island),
        /// while tall iPad Portrait (`834×1194`) and iPhone Duo Portrait (`669×951`) use a slide-over drawer.
        fn is_foldable_dual_pane(&self, height: f32, fold: FoldGeometry) -> bool => {
            if !self.is_touch || self.size_class_with_fold(height, fold) != ShellSizeClass::Medium {
                return false;
            }
            if fold.is_book() {
                return true;
            }
            if fold.is_tabletop() {
                return false;
            }
            self.width >= K_FOLDABLE_DUAL_PANE_BREAKPOINT
                && height > K_PHONE_LANDSCAPE_MAX_HEIGHT
                && height <= 900.0
                && (self.width / height) >= 0.82
        };
        /// Detects iPhone Duo's asymmetric side vertical bar on the 5.4" outer display
        /// (`466×678` portrait / `678×466` landscape), where iOS 27 places the camera,
        /// status stack, navigation controls, and vertical tab bar along one edge.
        fn duo_vertical_bar_side(&self) -> VerticalBarSide => self.duo_vertical_bar_side_with_height(0.0);
        fn duo_vertical_bar_side_with_height(&self, height: f32) -> VerticalBarSide => {
            if !self.is_touch || self.size_class_with_height(height) != ShellSizeClass::Compact {
                return VerticalBarSide::None;
            }
            let l = self.chrome.safe_left.max(0.0);
            let r = self.chrome.safe_right.max(0.0);
            if r >= 48.0 && (r - l) >= 32.0 {
                VerticalBarSide::Right
            } else if l >= 48.0 && (l - r) >= 32.0 {
                VerticalBarSide::Left
            } else {
                VerticalBarSide::None
            }
        };
        fn is_compact_overlay(&self) -> bool => self.width < K_COMPACT_OVERLAY_BREAKPOINT || (self.is_touch && self.is_compact_shell());
        fn is_compact_overlay_with_height(&self, height: f32) -> bool => self.width < K_COMPACT_OVERLAY_BREAKPOINT || (self.is_touch && self.size_class_with_height(height) == ShellSizeClass::Compact);
        fn right_panel_as_overlay(&self) -> bool => self.size_class() == ShellSizeClass::Medium;
        fn should_tuck_sidebar_for_right(&self) -> bool => self.size_class() == ShellSizeClass::Expanded && self.width < K_THREE_PANE_BREAKPOINT;
        fn control_height(&self) -> f32 => [32.0, 44.0][self.is_touch as usize];
        fn chat_body_size(&self) -> f32 => {
            let base = if self.is_pad_shell() {
                15.5
            } else if self.is_touch {
                T::CHAT_BODY_MOBILE
            } else {
                T::CHAT_BODY_DESKTOP
            };
            T::scaled(base, self.text_scale)
        };
        fn chat_line_height_px(&self) -> f32 => T::scaled_line_height([T::CHAT_LINE_HEIGHT_DESKTOP_PX, T::CHAT_LINE_HEIGHT_MOBILE_PX][self.is_touch as usize], self.text_scale);
        fn ui_body_size(&self) -> f32 => T::scaled([T::BODY_DESKTOP, T::BODY_MOBILE][self.is_touch as usize], self.text_scale);
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::geometry::{Bounds, Point, Points, Size};
    use nsh_core::platform::ReservedRegion;

    fn vp(width: f32, is_touch: bool) -> ViewportProfile {
        ViewportProfile {
            width,
            is_touch,
            ..Default::default()
        }
    }

    #[test]
    fn decouples_pad_size_class_from_touch_modality() {
        // Phone & iPad 1/3 Split / Slide Over -> Compact
        let phone = vp(390.0, true);
        assert_eq!(phone.size_class(), ShellSizeClass::Compact);
        assert!(phone.is_compact_shell());
        assert!(phone.is_compact_overlay());
        assert!(!phone.is_pad_shell());
        assert_eq!(phone.control_height(), 44.0);
        assert_eq!(phone.chat_body_size(), 16.0);

        // iPhone Pro Max Landscape (932x430) -> stays Compact via height guard
        let phone_land = vp(932.0, true);
        assert_eq!(
            phone_land.size_class_with_height(430.0),
            ShellSizeClass::Compact
        );
        assert!(phone_land.is_compact_overlay_with_height(430.0));
        assert!(!phone_land.is_pad_shell_with_height(430.0));
        // iPad Landscape (932x768) -> stays Pad / non-compact overlay
        assert!(!phone_land.is_compact_overlay_with_height(768.0));
        assert!(phone_land.is_pad_shell_with_height(768.0));

        // Notched / Dynamic Island phone landscape (844pt, safe_left=59pt, safe_right=59pt) -> stays Compact
        let notched_phone_land = ViewportProfile {
            width: 844.0,
            is_touch: true,
            chrome: WindowChromeInsets {
                safe_left: 59.0,
                safe_right: 59.0,
                safe_bottom: 21.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(notched_phone_land.size_class(), ShellSizeClass::Compact);
        assert!(notched_phone_land.is_compact_shell());
        assert_eq!(
            notched_phone_land.duo_vertical_bar_side(),
            VerticalBarSide::None
        );

        // iPad Portrait (834x1194) & 1/2 Split (700x834) -> Medium Pad (slide-over drawer, not foldable dual-pane)
        for (w, h) in [(700.0, 834.0), (820.0, 1180.0), (834.0, 1194.0)] {
            let pad_m = vp(w, true);
            assert_eq!(pad_m.size_class_with_height(h), ShellSizeClass::Medium);
            assert!(!pad_m.is_compact_shell());
            assert!(!pad_m.is_compact_overlay());
            assert!(pad_m.is_pad_shell());
            assert!(!pad_m.is_foldable_dual_pane(h, FoldGeometry::default()));
            assert!(pad_m.right_panel_as_overlay());
            assert_eq!(pad_m.control_height(), 44.0);
            assert_eq!(pad_m.chat_body_size(), 15.5);
        }

        // iPad Mini / Air Landscape (1133pt) -> Expanded + auto-tuck sidebar when right panel opens
        let pad_air = vp(1133.0, true);
        assert_eq!(pad_air.size_class(), ShellSizeClass::Expanded);
        assert!(pad_air.is_pad_shell());
        assert!(!pad_air.right_panel_as_overlay());
        assert!(pad_air.should_tuck_sidebar_for_right());

        // iPad Pro 11"/13" Landscape (1194 / 1366pt) -> Expanded 3-pane without forced tuck
        let pad_pro = vp(1194.0, true);
        assert_eq!(pad_pro.size_class(), ShellSizeClass::Expanded);
        assert!(!pad_pro.should_tuck_sidebar_for_right());
        assert_eq!(pad_pro.control_height(), 44.0);

        // Desktop (1280pt) -> Expanded pointer modality unchanged
        let desk = vp(1280.0, false);
        assert_eq!(desk.size_class(), ShellSizeClass::Expanded);
        assert!(!desk.is_pad_shell());
        assert_eq!(desk.control_height(), 32.0);
        assert_eq!(desk.chat_body_size(), 15.0);
    }

    #[test]
    fn resolves_iphone_duo_and_android_foldable_postures_and_hinge_avoidance() {
        // 1. iPhone Duo 5.4" D-Shape outer portrait (466x678, asymmetric safe_right=72pt)
        let duo_outer = ViewportProfile {
            width: 466.0,
            is_touch: true,
            chrome: WindowChromeInsets {
                safe_left: 0.0,
                safe_right: 72.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            duo_outer.size_class_with_height(678.0),
            ShellSizeClass::Compact
        );
        assert_eq!(duo_outer.duo_vertical_bar_side(), VerticalBarSide::Right);
        // 1b. iPhone Duo 5.4" Closed Landscape (678x466, asymmetric safe_right=72pt)
        let duo_outer_land = ViewportProfile {
            width: 678.0,
            is_touch: true,
            chrome: WindowChromeInsets {
                safe_left: 0.0,
                safe_right: 72.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            duo_outer_land.size_class_with_height(466.0),
            ShellSizeClass::Compact
        );
        assert_eq!(
            duo_outer_land.duo_vertical_bar_side_with_height(466.0),
            VerticalBarSide::Right
        );
        let (dl, dr, dcap) = FoldGeometry::default().modal_horizontal_insets(&duo_outer, 16.0);
        assert_eq!((dl, dr), (16.0, 88.0));
        assert!(dcap.is_some_and(|c| (c - 362.0).abs() < 0.5));

        // 2. iPhone Duo 7.6" Portrait unfolded (669x951) -> Medium (unlocked by 600pt breakpoint!)
        let duo_port = vp(669.0, true);
        assert_eq!(
            duo_port.size_class_with_height(951.0),
            ShellSizeClass::Medium
        );
        assert!(duo_port.is_pad_shell());
        assert!(!duo_port.is_foldable_dual_pane(951.0, FoldGeometry::default()));

        // 3. iPhone Duo 7.6" Landscape unfolded (951x669, asymmetric right safe bar) -> Foldable Dual-Pane
        let duo_land = ViewportProfile {
            width: 951.0,
            is_touch: true,
            chrome: WindowChromeInsets {
                safe_left: 0.0,
                safe_right: 72.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            duo_land.size_class_with_height(669.0),
            ShellSizeClass::Medium
        );
        assert!(duo_land.is_foldable_dual_pane(669.0, FoldGeometry::default()));

        // 4. Android Z Fold / Mate X flat unfolded (736x820) -> Foldable Dual-Pane
        let android_flat = vp(736.0, true);
        assert!(android_flat.is_foldable_dual_pane(820.0, FoldGeometry::default()));

        // 5. Book Mode vertical Division (820x680, hinge x=396..424) + top-right camera Occlusion
        let book_regions = ReservedRegions::new([
            ReservedRegion::new(
                ReservedRegionKind::Division,
                Bounds::new(
                    Point::new(Points(396.0), Points(0.0)),
                    Size::new(Points(28.0), Points(680.0)),
                ),
            ),
            ReservedRegion::new(
                ReservedRegionKind::Occlusion,
                Bounds::new(
                    Point::new(Points(788.0), Points(8.0)),
                    Size::new(Points(18.0), Points(18.0)),
                ),
            ),
        ]);
        let book_geo = FoldGeometry::resolve(book_regions, 820.0, 680.0);
        assert_eq!(
            book_geo.posture,
            FoldPosture::BookVertical {
                hinge_left: 396.0,
                hinge_right: 424.0
            }
        );
        assert!(book_geo.top_right_occlusion_inset >= 36.0);
        let book_vp = vp(820.0, true);
        let (bl, br, bcap) = book_geo.modal_horizontal_insets(&book_vp, 20.0);
        assert!(
            bl >= 424.0,
            "Book Mode modal left inset must clear vertical hinge (got {bl})"
        );
        assert_eq!(br, 16.0);
        assert!(bcap.is_some_and(|c| c <= 820.0 - 424.0));

        // 6. Tabletop horizontal Division (820x680, hinge y=326..354)
        let tabletop_regions = ReservedRegions::new([ReservedRegion::new(
            ReservedRegionKind::Division,
            Bounds::new(
                Point::new(Points(0.0), Points(326.0)),
                Size::new(Points(820.0), Points(28.0)),
            ),
        )]);
        let tt_geo = FoldGeometry::resolve(tabletop_regions, 820.0, 680.0);
        assert_eq!(
            tt_geo.posture,
            FoldPosture::TabletopHorizontal {
                hinge_top: 326.0,
                hinge_bottom: 354.0
            }
        );
        assert!(tt_geo.is_tabletop());

        // 7. Narrow clamshell foldable (390x840) with horizontal hinge y=406..434:
        //    flat stays Compact, while active horizontal fold elevates to Medium so Tabletop layout runs.
        let narrow_tt_regions = ReservedRegions::new([ReservedRegion::new(
            ReservedRegionKind::Division,
            Bounds::new(
                Point::new(Points(0.0), Points(406.0)),
                Size::new(Points(390.0), Points(28.0)),
            ),
        )]);
        let narrow_tt_geo = FoldGeometry::resolve(narrow_tt_regions, 390.0, 840.0);
        assert_eq!(
            narrow_tt_geo.posture,
            FoldPosture::TabletopHorizontal {
                hinge_top: 406.0,
                hinge_bottom: 434.0
            }
        );
        let narrow_phone = vp(390.0, true);
        assert_eq!(
            narrow_phone.size_class_with_fold(840.0, FoldGeometry::default()),
            ShellSizeClass::Compact
        );
        assert_eq!(
            narrow_phone.size_class_with_fold(840.0, narrow_tt_geo),
            ShellSizeClass::Medium
        );
        assert!(!narrow_phone.is_foldable_dual_pane(840.0, narrow_tt_geo));

        // 8. Narrow book foldable (480x720) with vertical hinge x=230..250 elevates to Book dual-pane.
        let narrow_book_regions = ReservedRegions::new([ReservedRegion::new(
            ReservedRegionKind::Division,
            Bounds::new(
                Point::new(Points(230.0), Points(0.0)),
                Size::new(Points(20.0), Points(720.0)),
            ),
        )]);
        let narrow_book_geo = FoldGeometry::resolve(narrow_book_regions, 480.0, 720.0);
        assert!(narrow_book_geo.is_book());
        let narrow_book_vp = vp(480.0, true);
        assert_eq!(
            narrow_book_vp.size_class_with_fold(720.0, narrow_book_geo),
            ShellSizeClass::Medium
        );
        assert!(narrow_book_vp.is_foldable_dual_pane(720.0, narrow_book_geo));
    }

    #[test]
    fn desktop_narrow_stays_on_desktop_island_and_decouples_from_mobile_hub() {
        // macOS companion narrow windows (520pt, 560pt) must stay Medium (desktop_island_shell),
        // never dropping into Compact (mobile_hub_shell) where traffic lights collide.
        for w in [520.0, 560.0, 760.0, 960.0] {
            let mac = ViewportProfile {
                width: w,
                is_touch: false,
                chrome: WindowChromeInsets::macos_windowed(69.0),
                ..Default::default()
            };
            assert_eq!(mac.size_class(), ShellSizeClass::Medium);
            assert!(!mac.is_compact_shell());
            assert!(!mac.is_pad_shell());
            assert_eq!(mac.control_height(), 32.0);
        }

        // Windows/Linux companion narrow windows (520pt, 560pt) also stay Medium.
        for w in [520.0, 560.0] {
            let win = ViewportProfile {
                width: w,
                is_touch: false,
                chrome: WindowChromeInsets::windows_app_controls(),
                ..Default::default()
            };
            assert_eq!(win.size_class(), ShellSizeClass::Medium);
            assert!(!win.is_compact_shell());
        }

        // Frameless desktop web stays Medium down to 500pt, and falls back to Compact below 500pt.
        let web_520 = vp(520.0, false);
        assert_eq!(web_520.size_class(), ShellSizeClass::Medium);
        let web_390 = vp(390.0, false);
        assert_eq!(web_390.size_class(), ShellSizeClass::Compact);

        // Touch mobile (< 600pt) remains Compact.
        let ios_390 = vp(390.0, true);
        assert_eq!(ios_390.size_class(), ShellSizeClass::Compact);
    }
}
