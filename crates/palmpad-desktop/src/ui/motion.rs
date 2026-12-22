//! The app's whole motion vocabulary: one entrance fade, one exit spring.
//!
//! GPUI has no CSS-style hover transitions (state changes are instant), so
//! motion is reserved for things that *appear*: modals, banners and inline
//! feedback fade in; a transient confirmation fades out on a spring before
//! being unmounted. Every helper here respects the system reduce-motion
//! setting through GPUI's animation element.
//!
//! Durations follow gpui-component's MotionTokens (fast 120 ms / normal
//! 180 ms) so app-level motion and library popovers stay in step.

use std::time::Duration;

use gpui::{
    px, Animation, AnimationElement, AnimationExt, ElementId, IntoElement, SpringAnimation,
    SpringConfig, Styled,
};

/// Icon-level feedback (a ✓ replacing a button label).
pub const DUR_FAST: Duration = Duration::from_millis(120);
/// Entrances: modals, banners, inline feedback.
pub const DUR_NORMAL: Duration = Duration::from_millis(180);

/// Critically damped spring (ω≈19/s), the same tuning the HUD uses for
/// opacity so fade-outs feel like the rest of the app.
pub const FADE_SPRING: SpringConfig = SpringConfig::new(360.0, 38.0, 1.0);

/// One-shot entrance: fade in over `DUR_NORMAL`, decelerating, with a subtle
/// 6 px upward settle. The id must be stable across frames so a re-render
/// (e.g. a countdown ticking inside a modal) never replays the animation.
pub fn fade_in<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    el: E,
) -> AnimationElement<E> {
    el.with_animation(
        id,
        Animation::new(DUR_NORMAL).with_easing(gpui::ease_out_quint()),
        |el, delta| {
            let el = el.opacity(delta);
            el.top(px(6.0 * (1.0 - delta)))
        },
    )
}

/// A spring easing toward `target` (use 0.0 to fade an element out) for
/// `with_spring`. Mount it with `.from(1.0)` so an already-visible element
/// starts at full opacity and only animates when the target changes.
pub fn fade_spring(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(FADE_SPRING)
        .to(target)
        .from(1.0)
        .with_epsilon(0.001)
}
