//! Quiet Precision v5.0 cross-platform vertical & horizontal scroll ergonomics.
//!
//! Centralizes native scrolling defaults across all 6 NSH platforms so discrete
//! desktop mouse wheels glide smoothly (respecting `reduce_motion`), trackpads
//! and touch screens preserve native 1:1 physics, and iOS status-bar
//! `scrollsToTop` unambiguously targets only the primary vertical viewport.

use nsh_core::{
    EdgeInsets, FadingEdge,
    element::{IntoReactive, Scrollable},
    geometry::{Points, px},
};

/// Calibrated desktop mouse-wheel line height in logical points (`~1.2x` the
/// `23px` desktop chat line height). On macOS NSH falls back to AppKit's
/// `10pt` line step when unset (`0`), which makes notched mouse wheels crawl
/// at less than half a chat line per step. `28pt` keeps single-notch precision
/// while gliding ~84pt per 3-line tick — matching Slack, Discord, and Linear.
pub const K_DESKTOP_WHEEL_LINE_HEIGHT: f32 = 28.0;

/// Subtle top/bottom fade distance for primary vertical feeds (`14pt`).
pub const K_VERTICAL_FEED_FADE_PT: f32 = 14.0;

/// Compact top/bottom fade distance for sidebars and auxiliary drawers (`12pt`).
pub const K_COMPACT_VERTICAL_FADE_PT: f32 = 12.0;

/// Extension helpers applying Quiet Precision v5.0 scroll ergonomics on top of
/// any NSH [`Scrollable`] (`scroll()` or `list()`).
///
/// Callers still explicitly chain `.bounces(false)` (or `.on_refresh(...)`) at
/// the `scroll()`/`list()` call site so `oarchat-design-guard` statically
/// verifies iOS bounce hygiene.
pub trait OarChatScrollExt: Scrollable {
    /// Configures a vertical scroll surface with smooth discrete mouse-wheel
    /// gliding (automatically disabled by NSH when `reduce_motion` is active,
    /// and ignored for trackpad/touch gestures), calibrated desktop wheel line
    /// step, and explicit iOS `scrollsToTop` ownership.
    ///
    /// Pass `primary = true` ONLY for the single primary vertical feed/content
    /// pane on screen; pass `primary = false` for sidebars, drawers, popovers,
    /// modals, and auxiliary panes so iOS status-bar tap-to-top never breaks
    /// due to multiple competing `UIScrollView.scrollsToTop == YES` views.
    fn oarchat_vertical_scroll(self, primary: bool) -> Self {
        self.smooth_wheel(true)
            .wheel_line_height(px(K_DESKTOP_WHEEL_LINE_HEIGHT))
            .scrolls_to_top(primary)
    }

    /// Reactive variant of [`Self::oarchat_vertical_scroll`] for surfaces whose
    /// iOS status-bar `scrollsToTop` ownership depends on viewport or tab state.
    fn oarchat_vertical_scroll_reactive(self, primary: impl IntoReactive<bool>) -> Self {
        self.smooth_wheel(true)
            .wheel_line_height(px(K_DESKTOP_WHEEL_LINE_HEIGHT))
            .scrolls_to_top(primary)
    }

    /// Configures a horizontal scroll strip (chip rails, attachment trays,
    /// Kanban boards, wide code/math/table blocks) with smooth desktop mouse-wheel
    /// gliding (NSH automatically maps vertical mouse wheels onto horizontal scroll
    /// views), calibrated 28pt wheel line step, and `scrollsToTop = false` so it
    /// never steals iOS status-bar tap-to-top from the surrounding vertical feed.
    ///
    /// Callers MUST also chain `.horizontal()` on the `scroll()` builder (enforced
    /// statically by `oarchat-design-guard`).
    fn oarchat_horizontal_scroll(self) -> Self {
        self.smooth_wheel(true)
            .wheel_line_height(px(K_DESKTOP_WHEEL_LINE_HEIGHT))
            .scrolls_to_top(false)
    }
}

impl<T: Scrollable> OarChatScrollExt for T {}

/// Builds a bottom-only `EdgeInsets` for `.scrollbar_inset(...)` so vertical
/// scroll indicators terminate cleanly above floating bottom chrome (such as
/// the Mobile Liquid Glass 4-Tab Capsule Dock).
#[inline]
pub fn bottom_scrollbar_inset(bottom_pt: f32) -> EdgeInsets {
    EdgeInsets {
        top: Points::ZERO,
        right: Points::ZERO,
        bottom: px(bottom_pt.max(0.0)),
        left: Points::ZERO,
    }
}

/// Symmetrical top/bottom fading edge helper for vertical feeds.
#[inline]
pub fn vertical_feed_fade(length_pt: f32) -> FadingEdge {
    FadingEdge::both(px(length_pt.max(0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_wheel_line_height_matches_chat_reading_cadence() {
        assert!(
            (24.0..=36.0).contains(&K_DESKTOP_WHEEL_LINE_HEIGHT),
            "desktop wheel line height must align with 23-24px body line height (got {})",
            K_DESKTOP_WHEEL_LINE_HEIGHT
        );
    }

    #[test]
    fn bottom_scrollbar_inset_clamps_negative_values() {
        let zero = bottom_scrollbar_inset(-12.0);
        assert_eq!(zero.top.0, 0.0);
        assert_eq!(zero.right.0, 0.0);
        assert_eq!(zero.bottom.0, 0.0);
        assert_eq!(zero.left.0, 0.0);

        let dock = bottom_scrollbar_inset(84.0);
        assert_eq!(dock.bottom.0, 84.0);
        assert_eq!(dock.top.0, 0.0);
    }

    #[test]
    fn vertical_feed_fade_is_symmetrical_and_non_negative() {
        let f = vertical_feed_fade(K_VERTICAL_FEED_FADE_PT);
        assert_eq!(f.start.0, K_VERTICAL_FEED_FADE_PT);
        assert_eq!(f.end.0, K_VERTICAL_FEED_FADE_PT);

        let clamped = vertical_feed_fade(-5.0);
        assert_eq!(clamped.start.0, 0.0);
        assert_eq!(clamped.end.0, 0.0);
    }
}
