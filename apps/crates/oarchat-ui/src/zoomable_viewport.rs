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

#[cfg(test)]
mod tests {
    use super::*;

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
