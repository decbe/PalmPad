//! Console layout breakpoints, kept as pure functions so a window resize can
//! never produce a *narrower* content column than a smaller window.
//!
//! The sidebar costs 232px plus the page's 56px horizontal padding. Showing it
//! only when the remaining column still fits `MIN_CONTENT` avoids the old bug:
//! at 820px the sidebar appeared and squeezed the content from ~763px to
//! ~532px, clipping every fixed-width row.

/// Width of the fixed sidebar when it is shown.
pub const SIDEBAR_WIDTH: f32 = 232.;
/// Horizontal padding of the page container (2 × 28).
pub const PAGE_PAD: f32 = 56.;
/// Narrowest content column the five pages are designed for.
pub const MIN_CONTENT: f32 = 720.;
/// Content columns below this use the narrow (single-column) variants.
pub const NARROW_CONTENT: f32 = 640.;
/// Comfortable reading width on very wide monitors.
pub const MAX_CONTENT: f32 = 1100.;

/// Resolved console layout for one viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Sidebar is hidden and the tab bar moves to the top.
    pub compact: bool,
    /// Width available to page content (viewport minus sidebar and padding).
    pub content_width: f32,
    /// Content column is narrow: stack cards instead of side-by-side grids.
    pub narrow: bool,
}

impl Layout {
    pub fn from_viewport(viewport_width: f32) -> Self {
        let width = if viewport_width.is_finite() {
            viewport_width.max(0.)
        } else {
            0.
        };
        // The sidebar is only worth its width when what is left still fits the
        // minimum content column. This makes the content width monotonic in the
        // viewport width: growing the window never shrinks the page.
        let compact = width - SIDEBAR_WIDTH - PAGE_PAD < MIN_CONTENT;
        let sidebar = if compact { 0. } else { SIDEBAR_WIDTH };
        let content_width = (width - sidebar - PAGE_PAD).max(0.);
        Self {
            compact,
            content_width,
            narrow: content_width < NARROW_CONTENT,
        }
    }

    /// Width of the sidebar in this layout.
    pub fn sidebar_width(self) -> f32 {
        if self.compact {
            0.
        } else {
            SIDEBAR_WIDTH
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_only_appears_when_the_content_still_fits() {
        // 1007px: 1007 - 232 - 56 = 719 < 720 -> compact.
        let just_below = Layout::from_viewport(1007.);
        assert!(just_below.compact);
        assert_eq!(just_below.sidebar_width(), 0.);
        assert_eq!(just_below.content_width, 951.);

        // 1008px: exactly 720 -> sidebar fits.
        let threshold = Layout::from_viewport(1008.);
        assert!(!threshold.compact);
        assert_eq!(threshold.sidebar_width(), SIDEBAR_WIDTH);
        assert!((threshold.content_width - 720.).abs() < 0.01);
    }

    #[test]
    fn content_never_falls_below_the_design_minimum() {
        // Once the sidebar is shown, the page always keeps its 720px column;
        // this is the regression the old 820px breakpoint caused (532px).
        for width in (1008..2400).step_by(8) {
            let layout = Layout::from_viewport(width as f32);
            assert!(
                layout.content_width >= MIN_CONTENT - 0.01,
                "content below minimum at {width}px: {}",
                layout.content_width
            );
        }
    }

    #[test]
    fn content_grows_monotonically_before_the_sidebar_appears() {
        let mut previous = 0.;
        for width in (560..1008).step_by(8) {
            let layout = Layout::from_viewport(width as f32);
            assert!(
                layout.content_width >= previous - 0.01,
                "content shrank at {width}px: {} -> {}",
                previous,
                layout.content_width
            );
            previous = layout.content_width;
        }
    }

    #[test]
    fn narrow_tracks_the_content_column_not_the_viewport() {
        assert!(Layout::from_viewport(600.).narrow);
        // 1120 - 232 - 56 = 832 -> wide content, sidebar visible.
        assert!(!Layout::from_viewport(1120.).narrow);
        // 980 has no sidebar and 924px content: not narrow.
        assert!(!Layout::from_viewport(980.).narrow);
    }

    #[test]
    fn absurd_viewports_do_not_panic() {
        assert_eq!(Layout::from_viewport(f32::NAN).content_width, 0.);
        assert!(Layout::from_viewport(f32::NAN).compact);
        assert_eq!(Layout::from_viewport(-10.).content_width, 0.);
    }
}
