#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomViewportState {
    pub scale: f32,
    pub min_scale: f32,
    pub max_scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl Default for ZoomViewportState {
    fn default() -> Self {
        Self {
            scale: 1.0,
            min_scale: 1.0,
            max_scale: 5.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }
}

fn fin_pos(v: f32, d: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { d }
}
fn fin_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

impl ZoomViewportState {
    fn bounds(&self) -> (f32, f32) {
        let (a, b) = (fin_pos(self.min_scale, 1.0), fin_pos(self.max_scale, 5.0));
        (a.min(b), a.max(b))
    }
    pub fn zoom_by(&mut self, f: f32, vw: f32, vh: f32) {
        if f.is_finite() && f > 0.0 {
            let (lo, _) = self.bounds();
            self.set_scale(fin_pos(self.scale, lo) * f, vw, vh);
        }
    }
    pub fn set_scale(&mut self, next_scale: f32, vw: f32, vh: f32) {
        if next_scale.is_finite() && next_scale > 0.0 {
            let (lo, hi) = self.bounds();
            self.scale = next_scale.clamp(lo, hi);
            self.clamp_pan(vw, vh);
        }
    }
    pub fn apply_pinch_scale(&mut self, start_scale: f32, gesture_scale: f32, vw: f32, vh: f32) {
        if start_scale.is_finite()
            && start_scale > 0.0
            && gesture_scale.is_finite()
            && gesture_scale > 0.0
        {
            self.set_scale(start_scale * gesture_scale, vw, vh);
        }
    }
    pub fn pan_by(&mut self, dx: f32, dy: f32, vw: f32, vh: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        if !self.scale.is_finite() || self.scale <= self.bounds().0.max(1.0) + f32::EPSILON {
            (self.offset_x, self.offset_y) = (0.0, 0.0);
        } else {
            (self.offset_x, self.offset_y) = (
                fin_or(self.offset_x, 0.0) + dx,
                fin_or(self.offset_y, 0.0) + dy,
            );
            self.clamp_pan(vw, vh);
        }
    }
    pub fn toggle_double_tap(&mut self, vw: f32, vh: f32) {
        let (lo, hi) = self.bounds();
        let rest = lo.max(1.0).min(hi);
        if self.scale.is_finite() && self.scale > rest + 0.05 {
            self.scale = rest;
            (self.offset_x, self.offset_y) = (0.0, 0.0);
        } else {
            self.scale = 2.5_f32.clamp(lo, hi);
            self.clamp_pan(vw, vh);
        }
    }
    pub fn toggle_double_tap_at(&mut self, tap_x: f32, tap_y: f32, vw: f32, vh: f32) {
        let (lo, hi) = self.bounds();
        let rest = lo.max(1.0).min(hi);
        if self.scale.is_finite() && self.scale > rest + 0.05 {
            self.scale = rest;
            (self.offset_x, self.offset_y) = (0.0, 0.0);
            return;
        }
        let target = 2.5_f32.clamp(lo, hi);
        self.scale = target;
        if tap_x.is_finite() && tap_y.is_finite() && vw > 1.0 && vh > 1.0 {
            self.offset_x = (vw * 0.5 - tap_x) * target;
            self.offset_y = (vh * 0.5 - tap_y) * target;
        } else {
            (self.offset_x, self.offset_y) = (0.0, 0.0);
        }
        self.clamp_pan(vw, vh);
    }
    pub fn reset(&mut self) {
        let (lo, hi) = self.bounds();
        (self.scale, self.offset_x, self.offset_y) = (lo.max(1.0).min(hi), 0.0, 0.0);
    }
    fn clamp_pan(&mut self, vw: f32, vh: f32) {
        let ((lo, hi), vw, vh) = (self.bounds(), fin_pos(vw, 0.0), fin_pos(vh, 0.0));
        self.scale = fin_or(self.scale, lo).clamp(lo, hi);
        let (mx, my) = (
            ((vw * (self.scale - 1.0)) * 0.5).max(0.0),
            ((vh * (self.scale - 1.0)) * 0.5).max(0.0),
        );
        (self.offset_x, self.offset_y) = (
            fin_or(self.offset_x, 0.0).clamp(-mx, mx),
            fin_or(self.offset_y, 0.0).clamp(-my, my),
        );
    }
}

/// Visual gap between adjacent full-screen gallery slides during horizontal swipe paging.
pub const GALLERY_SLIDE_GAP: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GallerySwipeAxis {
    #[default]
    Undecided,
    Horizontal,
    VerticalDismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GallerySwipeRelease {
    None,
    Step(isize),
    Dismiss,
}

/// Axis-locked horizontal paging + vertical pull-to-dismiss state machine shared across
/// touch media galleries (`ImageLightbox`, `MediaStaging`, `NotebookImageLightbox`).
///
/// Guarantees:
/// - Once locked to `Horizontal` or `VerticalDismiss`, slight thumb drift never flips axes
///   mid-gesture or snaps horizontal drag back to `0`.
/// - Horizontal swipes track 1:1 with smooth UIScrollView-style rubber-band resistance at
///   gallery edges (`cur_idx == 0` dragging right, or last item dragging left).
/// - Release evaluates only the locked axis, so downward wrist velocity during a horizontal
///   swipe never dismisses the viewer and cancelling a vertical pull never switches images.
/// - Reversing direction with a fast flick cancels a deep drag instead of stepping backwards.
#[derive(Debug, Clone, Copy, Default)]
pub struct GallerySwipeState {
    pub axis: GallerySwipeAxis,
    pub drag_x: f32,
    pub drag_y: f32,
    pub raw_dx: f32,
    pub raw_dy: f32,
    pub moved: bool,
}

impl GallerySwipeState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn update(
        &mut self,
        dx: f32,
        dy: f32,
        cur_idx: usize,
        gallery_len: usize,
        stage_w: f32,
        allow_vertical_dismiss: bool,
    ) -> (f32, f32) {
        if !dx.is_finite() || !dy.is_finite() {
            return (self.drag_x, self.drag_y);
        }
        self.raw_dx = dx;
        self.raw_dy = dy;
        if dx.abs() > 1.5 || dy.abs() > 1.5 {
            self.moved = true;
        }
        let allow_horiz = gallery_len > 1;
        if self.axis == GallerySwipeAxis::Undecided && dx.hypot(dy) >= 4.0 {
            if allow_horiz && allow_vertical_dismiss {
                if dy > 0.0 && dy > dx.abs() * 1.15 {
                    self.axis = GallerySwipeAxis::VerticalDismiss;
                } else if dx.abs() >= dy.abs() * 0.85 || (dy <= 0.0 && dx.abs() >= 4.0) {
                    self.axis = GallerySwipeAxis::Horizontal;
                }
            } else if allow_horiz {
                if dx.abs() >= dy.abs() * 0.85 {
                    self.axis = GallerySwipeAxis::Horizontal;
                }
            } else if allow_vertical_dismiss && dy > 0.0 && dy >= dx.abs() {
                self.axis = GallerySwipeAxis::VerticalDismiss;
            }
        }

        match self.axis {
            GallerySwipeAxis::Horizontal => {
                let w = fin_pos(stage_w, 360.0).max(200.0);
                let at_leading = cur_idx == 0 && dx > 0.0;
                let at_trailing = cur_idx + 1 >= gallery_len && dx < 0.0;
                self.drag_x = if at_leading || at_trailing {
                    let max_pull = (w * 0.24).clamp(48.0, 96.0);
                    let d = dx.abs();
                    dx.signum() * ((d * 0.28 * max_pull) / (max_pull + d * 0.28))
                } else {
                    dx.clamp(-w, w)
                };
                self.drag_y = 0.0;
            }
            GallerySwipeAxis::VerticalDismiss => {
                self.drag_x = 0.0;
                self.drag_y = dy.clamp(0.0, 320.0);
            }
            GallerySwipeAxis::Undecided => {
                self.drag_x = 0.0;
                self.drag_y = 0.0;
            }
        }
        (self.drag_x, self.drag_y)
    }

    pub fn finish(
        &mut self,
        vx: f32,
        vy: f32,
        cur_idx: usize,
        gallery_len: usize,
        stage_w: f32,
        allow_vertical_dismiss: bool,
    ) -> (GallerySwipeRelease, f32) {
        const FLICK_VX: f32 = 340.0;
        const FLICK_VY: f32 = 520.0;
        let final_drag_x = self.drag_x;
        let (vx, vy) = (fin_or(vx, 0.0), fin_or(vy, 0.0));
        let eff_axis = match self.axis {
            GallerySwipeAxis::Undecided => {
                if gallery_len > 1 && vx.abs() >= FLICK_VX && vx.abs() >= vy.abs() * 1.2 {
                    GallerySwipeAxis::Horizontal
                } else if allow_vertical_dismiss
                    && vy >= FLICK_VY
                    && vy > vx.abs() * 1.2
                    && self.raw_dy > 0.0
                {
                    GallerySwipeAxis::VerticalDismiss
                } else {
                    GallerySwipeAxis::Undecided
                }
            }
            locked => locked,
        };

        let decision = match eff_axis {
            GallerySwipeAxis::Horizontal if gallery_len > 1 => {
                let w = fin_pos(stage_w, 360.0).max(200.0);
                let commit_dist = (w * 0.16).clamp(42.0, 72.0);
                let delta = if vx.abs() >= FLICK_VX {
                    if self.raw_dx.abs() >= commit_dist && self.raw_dx.signum() != vx.signum() {
                        0
                    } else if vx < 0.0 {
                        1
                    } else {
                        -1
                    }
                } else if self.raw_dx.abs() >= commit_dist {
                    if self.raw_dx < 0.0 { 1 } else { -1 }
                } else {
                    0
                };
                if delta == 0
                    || (delta < 0 && cur_idx == 0)
                    || (delta > 0 && cur_idx + 1 >= gallery_len)
                {
                    GallerySwipeRelease::None
                } else {
                    GallerySwipeRelease::Step(delta)
                }
            }
            GallerySwipeAxis::VerticalDismiss if allow_vertical_dismiss => {
                let eff_drag_y = if self.axis == GallerySwipeAxis::Undecided {
                    self.raw_dy.max(0.0)
                } else {
                    self.drag_y
                };
                if eff_drag_y >= 96.0
                    || (eff_drag_y >= 24.0 && vy >= FLICK_VY)
                    || (self.axis == GallerySwipeAxis::Undecided
                        && self.raw_dy > 0.0
                        && vy >= FLICK_VY)
                {
                    GallerySwipeRelease::Dismiss
                } else {
                    GallerySwipeRelease::None
                }
            }
            _ => GallerySwipeRelease::None,
        };
        self.reset();
        (decision, final_drag_x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_swipe_locks_horizontal_axis_and_ignores_downward_lift_velocity() {
        let mut sw = GallerySwipeState::default();
        // Slight initial thumb arc while swiping left on item 0 of 3.
        let (dx, dy) = sw.update(-14.0, 6.0, 0, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::Horizontal);
        assert!((dx - (-14.0)).abs() < 1e-4);
        assert_eq!(dy, 0.0);

        // Even if thumb later curves downward so |dy| > |dx|, axis stays locked to Horizontal.
        let (dx2, dy2) = sw.update(-72.0, 90.0, 0, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::Horizontal);
        assert!((dx2 - (-72.0)).abs() < 1e-4);
        assert_eq!(dy2, 0.0);

        // Large downward wrist velocity on lift-off must step next, NEVER dismiss!
        let (rel, final_x) = sw.finish(-200.0, 950.0, 0, 3, 390.0, true);
        assert_eq!(rel, GallerySwipeRelease::Step(1));
        assert!((final_x - (-72.0)).abs() < 1e-4);
        assert_eq!(sw.axis, GallerySwipeAxis::Undecided);
    }

    #[test]
    fn gallery_swipe_applies_edge_rubber_band_and_never_steps_out_of_bounds() {
        let mut sw = GallerySwipeState::default();
        // First image (0/3) dragged right by +200pt gets damped rubber-band feedback.
        let (dx, dy) = sw.update(200.0, 4.0, 0, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::Horizontal);
        assert!(
            dx > 0.0 && dx < 60.0,
            "expected damped rubber-band, got {dx}"
        );
        assert_eq!(dy, 0.0);
        let (rel, _) = sw.finish(600.0, 0.0, 0, 3, 390.0, true);
        assert_eq!(rel, GallerySwipeRelease::None);

        // Last image (2/3) dragged left by -200pt also rubber-bands and stays put.
        let (dx_end, _) = sw.update(-200.0, -3.0, 2, 3, 390.0, true);
        assert!(dx_end < 0.0 && dx_end > -60.0, "got {dx_end}");
        let (rel_end, _) = sw.finish(-700.0, 0.0, 2, 3, 390.0, true);
        assert_eq!(rel_end, GallerySwipeRelease::None);
    }

    #[test]
    fn gallery_swipe_handles_reverse_flick_and_vertical_cancel_cleanly() {
        // 1. Small accidental left move (-10) followed by fast right flick (+500) -> steps prev (-1).
        let mut sw = GallerySwipeState::default();
        let _ = sw.update(-10.0, 0.0, 1, 3, 390.0, true);
        let (rel, _) = sw.finish(500.0, 0.0, 1, 3, 390.0, true);
        assert_eq!(rel, GallerySwipeRelease::Step(-1));

        // 2. Deep left drag (-90) cancelled by fast right flick (+500) -> snaps back (None).
        let _ = sw.update(-90.0, 0.0, 1, 3, 390.0, true);
        let (rel_cancel, _) = sw.finish(500.0, 0.0, 1, 3, 390.0, true);
        assert_eq!(rel_cancel, GallerySwipeRelease::None);

        // 3. Cancelled vertical pull-down with sideways lift velocity -> must NOT switch images.
        let (_, dy) = sw.update(4.0, 50.0, 1, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::VerticalDismiss);
        assert_eq!(dy, 50.0);
        let (rel_vert, _) = sw.finish(-800.0, 100.0, 1, 3, 390.0, true);
        assert_eq!(rel_vert, GallerySwipeRelease::None);
    }

    #[test]
    fn gallery_swipe_undecided_quick_downward_flick_dismisses_and_guards_non_downward_lifts() {
        let mut sw = GallerySwipeState::default();

        // 1. Sub-threshold quick downward flick (axis stays Undecided, drag_y == 0) dismisses.
        let (dx, dy) = sw.update(0.5, 3.0, 1, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::Undecided);
        assert_eq!((dx, dy), (0.0, 0.0));
        let (rel, _) = sw.finish(40.0, 650.0, 1, 3, 390.0, true);
        assert_eq!(rel, GallerySwipeRelease::Dismiss);

        // 2. Zero downward displacement or upward pull must never dismiss even with downward vy.
        let _ = sw.update(0.0, 0.0, 1, 3, 390.0, true);
        assert_eq!(
            sw.finish(0.0, 700.0, 1, 3, 390.0, true).0,
            GallerySwipeRelease::None
        );
        let _ = sw.update(0.0, -10.0, 1, 3, 390.0, true);
        assert_eq!(
            sw.finish(0.0, 700.0, 1, 3, 390.0, true).0,
            GallerySwipeRelease::None
        );

        // 3. Quick downward flick respects `allow_vertical_dismiss = false`.
        let _ = sw.update(0.5, 3.0, 1, 3, 390.0, false);
        assert_eq!(
            sw.finish(40.0, 700.0, 1, 3, 390.0, false).0,
            GallerySwipeRelease::None
        );

        // 4. Locked vertical drag dismisses on deep drag or short drag + flick.
        let _ = sw.update(0.0, 100.0, 1, 3, 390.0, true);
        assert_eq!(sw.axis, GallerySwipeAxis::VerticalDismiss);
        assert_eq!(
            sw.finish(0.0, 0.0, 1, 3, 390.0, true).0,
            GallerySwipeRelease::Dismiss
        );
        let _ = sw.update(0.0, 28.0, 1, 3, 390.0, true);
        assert_eq!(
            sw.finish(0.0, 600.0, 1, 3, 390.0, true).0,
            GallerySwipeRelease::Dismiss
        );
    }

    #[test]
    fn zoom_clamps_scale_and_pan_bounds_deterministically() {
        let mut z = ZoomViewportState::default();
        z.pan_by(50.0, 50.0, 400.0, 300.0);
        assert_eq!((z.offset_x, z.offset_y), (0.0, 0.0));

        z.toggle_double_tap(400.0, 300.0);
        assert_eq!(z.scale, 2.5);
        z.pan_by(999.0, -999.0, 400.0, 300.0);
        assert_eq!(z.offset_x, 300.0);
        assert_eq!(z.offset_y, -225.0);

        z.toggle_double_tap(400.0, 300.0);
        assert_eq!(z.scale, 1.0);
        assert_eq!((z.offset_x, z.offset_y), (0.0, 0.0));
    }

    #[test]
    fn ignores_non_finite_inputs_and_inverted_scale_bounds() {
        let mut z = ZoomViewportState {
            scale: 1.0,
            min_scale: 4.0,
            max_scale: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
        z.zoom_by(f32::NAN, 400.0, 300.0);
        z.zoom_by(-2.0, f32::INFINITY, 300.0);
        z.zoom_by(2.0, 400.0, 300.0);
        assert_eq!(z.scale, 2.0);
        z.pan_by(f32::NAN, f32::INFINITY, 400.0, 300.0);
        assert_eq!((z.offset_x, z.offset_y), (0.0, 0.0));
    }

    #[test]
    fn pinch_scale_and_focal_double_tap_clamp_deterministically() {
        let mut z = ZoomViewportState::default();
        z.apply_pinch_scale(1.0, 2.4, 400.0, 300.0);
        assert!((z.scale - 2.4).abs() < 1e-4);
        // Overshoot above max clamps to 5.0; below min clamps to 1.0 and zeroes pan.
        z.apply_pinch_scale(2.4, 4.0, 400.0, 300.0);
        assert_eq!(z.scale, 5.0);
        z.pan_by(100.0, -50.0, 400.0, 300.0);
        assert_ne!((z.offset_x, z.offset_y), (0.0, 0.0));
        z.apply_pinch_scale(5.0, 0.1, 400.0, 300.0);
        assert_eq!(z.scale, 1.0);
        assert_eq!((z.offset_x, z.offset_y), (0.0, 0.0));

        // Double-tap near right edge shifts offset negatively (clamped to -mx = -300).
        z.toggle_double_tap_at(400.0, 150.0, 400.0, 300.0);
        assert_eq!(z.scale, 2.5);
        assert_eq!(z.offset_x, -300.0);
        assert_eq!(z.offset_y, 0.0);
        // Second double-tap restores 1.0 centered.
        z.toggle_double_tap_at(400.0, 150.0, 400.0, 300.0);
        assert_eq!(z.scale, 1.0);
        assert_eq!((z.offset_x, z.offset_y), (0.0, 0.0));
    }
}
