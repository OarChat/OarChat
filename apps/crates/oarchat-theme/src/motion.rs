//! Quiet Precision v5.0 Motion Tokens (`TideMotion`).
//!
//! Calibrated against legacy Flutter OarChat (`commit f3934ec`) and
//! high-craft desktop/mobile apps (Apple HIG, Linear, Slack, Raycast, Telegram):
//! crisp, calm, responsive deceleration (`110–240ms`), critically damped springs
//! with zero cartoonish overshoot, and strict `0ms` bypass under `reduce_motion`.

/// Motion durations, Bézier curves, distances, scales, and spring parameters.
pub struct TideMotion;

impl TideMotion {
    // ── Durations (milliseconds) ───────────────────────────────────────────
    /// Desktop message/card hover action bar entrance.
    pub const HOVER_BAR_MS: f32 = 110.0;
    /// Micro hover/press transitions on buttons, chips, and icon controls.
    pub const MICRO_MS: f32 = 120.0;
    /// Anchored popovers, context menus, filter dropdowns, and desktop emoji picker.
    pub const POPOVER_MS: f32 = 130.0;
    /// Subtle surface/tab/view crossfade.
    pub const SURFACE_MS: f32 = 140.0;
    /// Modal and sheet dimmed scrim backdrop fade.
    pub const BACKDROP_MS: f32 = 150.0;
    /// Desktop `Cmd+K` command palette entrance.
    pub const PALETTE_MS: f32 = 150.0;
    /// Centered `OarChatDialog` / confirm / rich form dialogs (matches legacy Flutter 160ms).
    pub const DIALOG_MS: f32 = 160.0;
    /// Switches, chevrons, floating scroll-to-bottom pill, and composer bars (legacy Flutter 160ms).
    pub const CONTROL_MS: f32 = 160.0;
    /// Desktop right inspector drawer entrance (matches legacy Flutter `_AnimatedSideDrawer` 180ms).
    pub const DRAWER_MS: f32 = 180.0;
    /// Floating `TideToast` entrance (matches legacy Flutter `TideToast` 180ms).
    pub const TOAST_MS: f32 = 180.0;
    /// Mobile Liquid Glass bottom dock sliding lens (matches legacy Flutter 220ms).
    pub const DOCK_MS: f32 = 220.0;
    /// Mobile bottom modal/action/emoji/status sheet slide-up.
    pub const SHEET_MS: f32 = 240.0;
    /// Message jump-highlight background bloom & decay.
    pub const HIGHLIGHT_MS: f32 = 240.0;

    // ── Cubic Bézier curves `[x1, y1, x2, y2]` ─────────────────────────────
    /// Standard Quiet Precision entrance & glide curve (`Curves.easeOutCubic`).
    pub const EASE_OUT_CUBIC: [f32; 4] = [0.33, 1.0, 0.68, 1.0];
    /// Standard exit curve (`Curves.easeInCubic`).
    pub const EASE_IN_CUBIC: [f32; 4] = [0.32, 0.0, 0.67, 0.0];
    /// Sleek, calm arrival deceleration for drawers and sheets (`easeOutQuint`).
    pub const EASE_OUT_QUINT: [f32; 4] = [0.22, 1.0, 0.36, 1.0];

    // ── Entry scales, opacities & travel offsets (points) ──────────────────
    pub const DIALOG_SCALE_FROM: f32 = 0.97;
    pub const LIGHTBOX_SCALE_FROM: f32 = 0.97;
    pub const TOAST_SCALE_FROM: f32 = 0.96;
    pub const TOAST_OFFSET_Y: f32 = 6.0;
    pub const POPOVER_SCALE_FROM: f32 = 0.96;
    pub const POPOVER_OFFSET_Y: f32 = -4.0;
    pub const PALETTE_SCALE_FROM: f32 = 0.97;
    pub const PALETTE_OFFSET_Y: f32 = -8.0;
    pub const DRAWER_OFFSET_X: f32 = 24.0;
    pub const DRAWER_OPACITY_FROM: f32 = 0.40;
    pub const SHEET_OFFSET_Y: f32 = 36.0;
    pub const SHEET_OPACITY_FROM: f32 = 0.88;
    pub const PILL_SCALE_FROM: f32 = 0.92;
    pub const PILL_OFFSET_Y: f32 = 8.0;
    pub const HOVER_BAR_OFFSET_Y: f32 = 2.0;
    pub const BAR_UP_OFFSET_Y: f32 = 10.0;

    // ── Spring parameters `(response_ms, damping_ratio)` ───────────────────
    /// Ultra-crisp spring for swipe-to-reply snap-back & switch thumbs (<0.1% overshoot).
    pub const SPRING_CONTROL: (f32, f32) = (190.0, 0.94);
    /// Calm critically-damped spring for mobile bottom sheet arrival.
    pub const SPRING_SHEET: (f32, f32) = (230.0, 0.94);

    /// Returns `0.0` when `reduce_motion` is active, otherwise `ms`.
    #[inline]
    pub const fn duration(ms: f32, reduce_motion: bool) -> f32 {
        if reduce_motion { 0.0 } else { ms }
    }
}

#[cfg(test)]
mod tests {
    use super::TideMotion;

    #[test]
    fn motion_durations_are_ordered_and_restrained() {
        let seq = [
            TideMotion::HOVER_BAR_MS,
            TideMotion::MICRO_MS,
            TideMotion::POPOVER_MS,
            TideMotion::SURFACE_MS,
            TideMotion::DIALOG_MS,
            TideMotion::DRAWER_MS,
            TideMotion::DOCK_MS,
            TideMotion::SHEET_MS,
        ];
        for pair in seq.windows(2) {
            assert!(pair[0] <= pair[1]);
        }
        assert!(seq[seq.len() - 1] <= 260.0);
    }

    #[test]
    fn reduce_motion_zeroes_duration() {
        assert_eq!(TideMotion::duration(TideMotion::DIALOG_MS, true), 0.0);
        assert_eq!(
            TideMotion::duration(TideMotion::DIALOG_MS, false),
            TideMotion::DIALOG_MS
        );
    }

    #[test]
    fn springs_are_calm_and_nearly_critically_damped() {
        let springs = [TideMotion::SPRING_CONTROL, TideMotion::SPRING_SHEET];
        for (_, ratio) in springs {
            assert!(ratio >= 0.90);
        }
    }
}
