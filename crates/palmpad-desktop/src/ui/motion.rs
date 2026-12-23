//! Lightweight, shared motion tokens matching docs/copywriting-zh.md.
//!
//! Only *appearance* states animate (page switches, overlays, banners): a
//! 160 ms ease-out fade with a 4 px upward settle. Hover states stay instant,
//! and `App::reduce_motion` disables animation entirely.

use std::time::Duration;

use gpui::{
    px, Animation, AnimationExt as _, AnyElement, App, Div, ElementId, IntoElement, Styled,
};

pub const ENTER_DURATION: Duration = Duration::from_millis(160);
pub const ENTER_OFFSET: f32 = 4.;

/// Decelerating cubic curve — no overshoot, no bounce.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1. - (1. - t).powi(3)
}

/// Fade + 4 px upward settle for an appearing element. Returns the element
/// unchanged when the user asked for reduced motion.
pub fn reveal(id: impl Into<ElementId>, element: Div, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    let animation = Animation::new(ENTER_DURATION).with_easing(ease_out);
    element
        .with_animation(id, animation, |element, progress| {
            element
                .opacity(progress)
                .mt(px(ENTER_OFFSET * (1. - progress)))
        })
        .into_any_element()
}
