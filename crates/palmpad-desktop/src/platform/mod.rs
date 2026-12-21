//! Platform integration: display backend selection and tray icon decoding.
//!
//! On Linux the HUD needs X11 features (keep-above honoured, XShape
//! click-through) that plain Wayland toplevels cannot offer, so a `DISPLAY`
//! (XWayland) is preferred. A pure-Wayland session still works: the shell and
//! server are unaffected, and the HUD degrades (no keep-above / no
//! click-through until a layer-shell surface lands).

pub mod hud_window;
pub mod window_ctl;

use std::sync::OnceLock;

/// Which display backend GPUI should connect to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    X11,
    Wayland,
    #[cfg(target_os = "windows")]
    Windows,
}

/// Resolve `PALMPAD_BACKEND=x11|wayland|auto`. `auto` picks X11 when a
/// (usually XWayland) `DISPLAY` exists, else Wayland.
pub fn selected_backend() -> Backend {
    #[cfg(target_os = "windows")]
    {
        Backend::Windows
    }
    #[cfg(not(target_os = "windows"))]
    {
        match std::env::var("PALMPAD_BACKEND").as_deref() {
            Ok("x11") => Backend::X11,
            Ok("wayland") => Backend::Wayland,
            _ => {
                if std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty()) {
                    Backend::X11
                } else {
                    Backend::Wayland
                }
            }
        }
    }
}

/// Whether the HUD can use real click-through and keep-above. True on X11
/// (including XWayland); false on bare Wayland until the layer-shell path
/// lands — the UI surfaces this limitation in the settings page.
pub fn hud_capabilities() -> hud_window::HudCapabilities {
    hud_window::HudCapabilities::detect()
}

static TRAY_ICON: OnceLock<Option<ksni::Icon>> = OnceLock::new();

/// The 32×32 tray pixmap as ARGB32 (network byte order, what SNI expects),
/// decoded once from the embedded icon PNG.
pub fn tray_icon_rgba() -> Option<ksni::Icon> {
    TRAY_ICON
        .get_or_init(|| {
            let bytes = include_bytes!("../../assets/icons/32x32.png");
            let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                .ok()?
                .to_rgba8();
            let (width, height) = image.dimensions();
            // RGBA bytes -> ARGB32 words (SNI pixmap format).
            let mut data = Vec::with_capacity(image.pixels().len() * 4);
            for pixel in image.pixels() {
                data.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
            }
            Some(ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            })
        })
        .clone()
}
