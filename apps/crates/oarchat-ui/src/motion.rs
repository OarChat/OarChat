//! Native UI-thread Quiet Precision v5.0 motion primitives for NSH `0.11.0`.
//!
//! Every entrance helper binds directly to NSH's platform UI-thread animation
//! graph (`animated_value` -> `interpolate` -> `bind_opacity` / `bind_scale` /
//! `bind_translate_*`), producing zero per-frame engine work, preserving layout
//! `bounds` for geometry tests, and short-circuiting completely when
//! `reduce_motion` is active.

use nsh_core::prelude::*;
use oarchat_theme::TideMotion as M;

/// Standard Quiet Precision `easeOutCubic` curve (`[0.33, 1.0, 0.68, 1.0]`).
#[inline]
pub const fn ease_out_cubic() -> Easing {
    Easing::Bezier(
        M::EASE_OUT_CUBIC[0],
        M::EASE_OUT_CUBIC[1],
        M::EASE_OUT_CUBIC[2],
        M::EASE_OUT_CUBIC[3],
    )
}

/// Calm arrival `easeOutQuint` curve (`[0.22, 1.0, 0.36, 1.0]`).
#[inline]
pub const fn ease_out_quint() -> Easing {
    Easing::Bezier(
        M::EASE_OUT_QUINT[0],
        M::EASE_OUT_QUINT[1],
        M::EASE_OUT_QUINT[2],
        M::EASE_OUT_QUINT[3],
    )
}

/// Snappy nearly-critically-damped spring for swipe-to-reply snap-back & controls.
#[inline]
pub fn spring_control() -> Spring {
    Spring::new(M::SPRING_CONTROL.0).damping_ratio(M::SPRING_CONTROL.1)
}

/// Calm nearly-critically-damped spring for mobile bottom sheet arrival.
#[inline]
pub fn spring_sheet() -> Spring {
    Spring::new(M::SPRING_SHEET.0).damping_ratio(M::SPRING_SHEET.1)
}

/// Effective reduced-motion preference combining `ViewportProfile::reduce_motion`
/// and the OS accessibility setting (read untracked so mount helpers never cause
/// enclosing `dynamic` blocks to re-mount spuriously).
#[inline]
pub fn motion_reduced(vp_reduce: bool) -> bool {
    vp_reduce || untracked(reduce_motion)
}

#[inline]
fn timing_progress(ms: f32, easing: Easing) -> AnimatedValue {
    let p = animated_value(0.0);
    let _ = p.timing(1.0, ms, easing);
    p
}

#[inline]
fn spring_progress(spring: Spring) -> AnimatedValue {
    let p = animated_value(0.0);
    let _ = p.spring(1.0, spring);
    p
}

/// Smooth scrim/backdrop fade (`0 -> 1`, `150ms` `easeOutCubic`).
pub fn fade_backdrop(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::BACKDROP_MS, ease_out_cubic());
    v.bind_opacity(&p)
}

/// Centered dialog entrance (`160ms` `easeOutCubic`, opacity `0 -> 1` + scale `0.97 -> 1.0`).
///
/// Intentionally uses zero vertical slide so opening the mobile keyboard never
/// causes a bottom-up slide jump (Quiet Precision v5.0 & legacy Flutter parity).
pub fn enter_dialog(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::DIALOG_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::DIALOG_SCALE_FROM, 1.0]);
    v.bind_opacity(&p).bind_scale(&sc)
}

/// Mobile bottom modal/action/emoji/status sheet entrance (calm spring slide-up
/// `36pt -> 0` + subtle opacity `0.88 -> 1.0`).
pub fn enter_modal_sheet(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = spring_progress(spring_sheet());
    let op = p.interpolate(&[0.0, 1.0], &[M::SHEET_OPACITY_FROM, 1.0]);
    let ty = p.interpolate(&[0.0, 1.0], &[M::SHEET_OFFSET_Y, 0.0]);
    v.bind_opacity(&op).bind_translate_y(&ty)
}

/// Anchored popover / context menu / filter dropdown / desktop emoji picker entrance
/// (`130ms` `easeOutCubic`, opacity `0 -> 1`, scale `0.96 -> 1.0`, translateY `-4 -> 0`).
pub fn enter_popover(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::POPOVER_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::POPOVER_SCALE_FROM, 1.0]);
    let ty = p.interpolate(&[0.0, 1.0], &[M::POPOVER_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_scale(&sc).bind_translate_y(&ty)
}

/// Floating `TideToast` entrance (`180ms` `easeOutCubic`, opacity `0 -> 1`,
/// scale `0.96 -> 1.0`, translateY `6 -> 0` — matches legacy Flutter `TideToast`).
pub fn enter_toast(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::TOAST_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::TOAST_SCALE_FROM, 1.0]);
    let ty = p.interpolate(&[0.0, 1.0], &[M::TOAST_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_scale(&sc).bind_translate_y(&ty)
}

/// Desktop `Cmd+K` command palette entrance (`150ms` `easeOutCubic`,
/// opacity `0 -> 1`, scale `0.97 -> 1.0`, translateY `-8 -> 0`).
pub fn enter_command_palette(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::PALETTE_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::PALETTE_SCALE_FROM, 1.0]);
    let ty = p.interpolate(&[0.0, 1.0], &[M::PALETTE_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_scale(&sc).bind_translate_y(&ty)
}

/// Desktop/Pad right inspector drawer entrance (`180ms` `easeOutQuint`,
/// translateX `24 -> 0` + opacity `0.40 -> 1.0` — matches legacy Flutter `_AnimatedSideDrawer`).
pub fn enter_right_drawer(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::DRAWER_MS, ease_out_quint());
    let op = p.interpolate(&[0.0, 1.0], &[M::DRAWER_OPACITY_FROM, 1.0]);
    let tx = p.interpolate(&[0.0, 1.0], &[M::DRAWER_OFFSET_X, 0.0]);
    v.bind_opacity(&op).bind_translate_x(&tx)
}

/// Medium Pad left slide-over channel drawer entrance (`180ms` `easeOutQuint`,
/// translateX `-24 -> 0` + opacity `0.40 -> 1.0`).
pub fn enter_left_drawer(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::DRAWER_MS, ease_out_quint());
    let op = p.interpolate(&[0.0, 1.0], &[M::DRAWER_OPACITY_FROM, 1.0]);
    let tx = p.interpolate(&[0.0, 1.0], &[-M::DRAWER_OFFSET_X, 0.0]);
    v.bind_opacity(&op).bind_translate_x(&tx)
}

/// Floating scroll-to-bottom / unread pill entrance (`160ms` `easeOutCubic`,
/// opacity `0 -> 1`, scale `0.92 -> 1.0`, translateY `8 -> 0` — matches legacy Flutter).
pub fn enter_floating_pill(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::CONTROL_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::PILL_SCALE_FROM, 1.0]);
    let ty = p.interpolate(&[0.0, 1.0], &[M::PILL_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_scale(&sc).bind_translate_y(&ty)
}

/// Desktop message/card floating hover action bar entrance (`110ms` `easeOutCubic`,
/// opacity `0 -> 1`, translateY `2 -> 0`).
pub fn enter_hover_bar(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::HOVER_BAR_MS, ease_out_cubic());
    let ty = p.interpolate(&[0.0, 1.0], &[M::HOVER_BAR_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_translate_y(&ty)
}

/// Composer reply banner / multi-select action bar gentle rise (`160ms` `easeOutCubic`,
/// opacity `0 -> 1`, translateY `10 -> 0`).
pub fn enter_bar_up(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::CONTROL_MS, ease_out_cubic());
    let ty = p.interpolate(&[0.0, 1.0], &[M::BAR_UP_OFFSET_Y, 0.0]);
    v.bind_opacity(&p).bind_translate_y(&ty)
}

/// Subtle crossfade for switching mobile root tabs or desktop rail/settings surfaces
/// (`140ms` `easeOutCubic`, opacity `0 -> 1`).
pub fn enter_surface_fade(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::SURFACE_MS, ease_out_cubic());
    v.bind_opacity(&p)
}

/// Fullscreen media lightbox / video preview entrance (`160ms` `easeOutCubic`,
/// opacity `0 -> 1` + scale `0.97 -> 1.0`).
pub fn enter_lightbox_content(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    let p = timing_progress(M::DIALOG_MS, ease_out_cubic());
    let sc = p.interpolate(&[0.0, 1.0], &[M::LIGHTBOX_SCALE_FROM, 1.0]);
    v.bind_opacity(&p).bind_scale(&sc)
}

/// Gentle breathing pulse for loading skeleton containers (no-op under `reduce_motion`).
///
/// Uses NSH's infinite native pulse keyframe so it never blocks `Headless::settle()`.
pub fn skeleton_pulse(v: View, reduce_motion: bool) -> View {
    if motion_reduced(reduce_motion) {
        return v;
    }
    v.animate_pulse()
}

/// Tracks the key of an already-open anchored popover across outer list/toolbar
/// `dynamic(...)` rebuilds so `enter_popover` plays once on open and is skipped
/// (mounting immediately at full opacity with zero flash) if the enclosing list
/// refreshes while the same popover remains open.
#[derive(Clone, Copy)]
pub struct PopoverAnimGuard<K: Copy + PartialEq + 'static> {
    animated_key: Stored<Option<K>>,
}

impl<K: Copy + PartialEq + 'static> PopoverAnimGuard<K> {
    pub fn new(open: Signal<Option<K>>) -> Self {
        let animated_key: Stored<Option<K>> = stored(None);
        effect(move || {
            let cur = open.get();
            animated_key.with(|prev| {
                if *prev != cur {
                    *prev = None;
                }
            });
        });
        Self { animated_key }
    }

    pub fn from_bool(open: Signal<bool>) -> PopoverAnimGuard<()> {
        let animated_key: Stored<Option<()>> = stored(None);
        effect(move || {
            if !open.get() {
                animated_key.with(|prev| *prev = None);
            }
        });
        PopoverAnimGuard { animated_key }
    }

    /// Returns `true` when this popover `key` already played its entrance
    /// animation while remaining open, so callers should suppress `enter_popover`.
    pub fn skip_enter(self, key: K) -> bool {
        self.animated_key.with(|prev| {
            if *prev == Some(key) {
                true
            } else {
                *prev = Some(key);
                false
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_presets_settle_quickly_without_visible_bounce() {
        let ctrl = spring_control();
        let sheet = spring_sheet();
        assert!(
            ctrl.settle_ms() > 120.0 && ctrl.settle_ms() <= 260.0,
            "control spring settle_ms should be crisp (got {})",
            ctrl.settle_ms()
        );
        assert!(
            sheet.settle_ms() > 160.0 && sheet.settle_ms() <= 300.0,
            "sheet spring settle_ms should settle under 300ms (got {})",
            sheet.settle_ms()
        );
    }

    #[test]
    fn bezier_curves_match_quiet_precision_tokens() {
        assert_eq!(ease_out_cubic(), Easing::Bezier(0.33, 1.0, 0.68, 1.0));
        assert_eq!(ease_out_quint(), Easing::Bezier(0.22, 1.0, 0.36, 1.0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn popover_anim_guard_skips_reenter_only_while_same_key_remains_open() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        struct GuardProbe;
        impl Component for GuardProbe {
            type Props = ();
            type Event = NoEvent;
            fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                let open: Signal<Option<u32>> = signal(None);
                let guard = PopoverAnimGuard::new(open);

                // First open for key 1 -> must animate (skip_enter = false).
                open.set(Some(1));
                assert!(!guard.skip_enter(1));
                // Subsequent list rebuild while key 1 stays open -> skip_enter = true (no flash).
                assert!(guard.skip_enter(1));
                assert!(guard.skip_enter(1));

                // Switching directly to key 2 -> must animate for key 2, then skip on rebuilds.
                open.set(Some(2));
                assert!(!guard.skip_enter(2));
                assert!(guard.skip_enter(2));

                // Bool variant behaves identically across open -> rebuild.
                let bool_open = signal(false);
                let bool_guard = PopoverAnimGuard::<()>::from_bool(bool_open);
                bool_open.set(true);
                assert!(!bool_guard.skip_enter(()));
                assert!(bool_guard.skip_enter(()));

                // Verify effect clears animated_key after close -> reopen across reactive flushes.
                let close_open: Signal<Option<u32>> = signal(Some(7));
                let close_guard = PopoverAnimGuard::new(close_open);
                assert!(!close_guard.skip_enter(7));
                assert!(close_guard.skip_enter(7));

                let step_out = signal(String::new());
                let close_btn = view()
                    .test_id("guard-close")
                    .role(AccessibilityRole::Button)
                    .w(px(20.0))
                    .h(px(20.0))
                    .on_press(move |_: &()| close_open.set(None));
                let reopen_btn = view()
                    .test_id("guard-reopen")
                    .role(AccessibilityRole::Button)
                    .w(px(20.0))
                    .h(px(20.0))
                    .on_press(move |_: &()| {
                        close_open.set(Some(7));
                        let first = close_guard.skip_enter(7);
                        let second = close_guard.skip_enter(7);
                        step_out.set(format!("reopen={first},{second}"));
                    });
                view()
                    .size_full()
                    .flex_row()
                    .child(close_btn)
                    .child(reopen_btn)
                    .child(text(move || step_out.get()))
            }
        }

        let mut cfg = EngineConfig::new(windowed_root::<GuardProbe>());
        cfg.viewport = Size::new(Points(200.0), Points(100.0));
        let mut app = Headless::start(cfg).expect("start GuardProbe");
        app.wait_for("id:guard-close")
            .expect("guard buttons mounted");
        app.press("id:guard-close").expect("close popover");
        app.settle();
        app.press("id:guard-reopen").expect("reopen popover");
        app.wait_for("text:reopen=false,true")
            .expect("reopening after close must animate once then skip");
    }
}
