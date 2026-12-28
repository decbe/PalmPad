//! Raster-free UI assets: the pairing QR as vector quads and data-URI app
//! icons decoded into cached GPUI render images.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::prelude::*;
use gpui::{canvas, fill, px, AssetSource, Bounds, RenderImage, SharedString};

// Lucide icons used by the console beyond gpui-kit's default component set,
// taken verbatim from the bundled catalog (ISC/MIT). Selecting only the icons
// we reference keeps the binary small while guaranteeing identical monochrome
// SVG icons on every platform.
gpui_kit::assets::icon_assets!(
    UiIcons,
    [
        LayoutDashboard,
        MonitorSmartphone,
        Settings,
        LayoutGrid,
        Keyboard,
        ClipboardList,
        Monitor,
        CircleAlert,
        Copy,
        Ellipsis,
        ExternalLink,
        Info,
        Lock,
        RotateCw,
        Trash,
        Palette,
        Plus,
        Pencil,
        Search,
        Volume2,
        VolumeX,
        Video,
        Maximize,
        Minimize,
        ChevronLeft,
        ChevronRight,
        ChevronDown,
        ChevronUp,
        ArrowUp,
        ArrowDown,
        GripVertical,
        CircleX,
        CircleCheck,
        Eye,
        Play,
        Square,
        AppWindow,
        FolderOpen,
        AudioLines,
        Mic,
    ]
);

/// Application asset source: gpui-kit's default component icons plus the
/// extra console icons above.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(data) = UiIcons.load(path)? {
            return Ok(Some(data));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(UiIcons.list(path)?);
        Ok(paths)
    }
}

/// Pairing URLs are short and stable, so cache the matrices per URL.
fn qr_matrix(text: &str) -> Arc<Vec<bool>> {
    static CACHE: LazyLock<Mutex<HashMap<String, Arc<Vec<bool>>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut cache = CACHE.lock().unwrap();
    if let Some(hit) = cache.get(text) {
        return hit.clone();
    }
    let matrix = qrcode::QrCode::new(text.as_bytes())
        .map(|code| {
            code.to_colors()
                .into_iter()
                .map(|c| c != qrcode::Color::Light)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let matrix = Arc::new(matrix);
    // Tokens rotate every pairing refresh, so the cache never grows past a
    // handful of entries in practice; still, bound it defensively.
    if cache.len() > 16 {
        cache.clear();
    }
    cache.insert(text.to_owned(), matrix.clone());
    matrix
}

/// Render `text` as a QR code on a white rounded card. Vector quads: crisp
/// at any zoom, no SVG parsing, no cache invalidation issues.
pub fn qr_canvas(text: SharedString, box_size: f32, radius: f32) -> impl IntoElement {
    let matrix = qr_matrix(&text);
    canvas(
        move |bounds, _window, _app| (bounds, matrix),
        move |bounds, (_card_bounds, matrix), window, _app| {
            window.paint_quad(fill(bounds, gpui::white()));
            let dim = matrix.len().max(1);
            let side = (dim as f32).sqrt().ceil() as usize;
            let cell = bounds.size.width.min(bounds.size.height) / side as f32;
            let offset_x = (bounds.size.width - cell * side as f32) / 2.;
            let offset_y = (bounds.size.height - cell * side as f32) / 2.;
            for (index, dark) in matrix.iter().enumerate() {
                if !dark {
                    continue;
                }
                let x = bounds.origin.x + offset_x + (index % side) as f32 * cell;
                let y = bounds.origin.y + offset_y + (index / side) as f32 * cell;
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: gpui::point(x, y),
                            size: gpui::size(cell, cell),
                        },
                        gpui::black(),
                    )
                    .corner_radii(cell * 0.15),
                );
            }
        },
    )
    .size(px(box_size))
    .rounded(px(radius))
}

/// Maximum size for a decoded data-URI icon (the PWA contract).
pub const MAX_ICON_BYTES: usize = 512 * 1024;

/// The sanitizer the old shell shipped: only raster image data URIs within
/// the size cap. Returns the (mime, base64 payload) when acceptable.
pub fn validate_icon_uri(icon: &str) -> Option<(&str, &str)> {
    const ALLOWED_MIME: [&str; 3] = ["png", "webp", "jpeg"];
    let (mime, payload) = icon.split_once(";base64,")?;
    let mime = mime.strip_prefix("data:image/")?;
    if !ALLOWED_MIME.contains(&mime) {
        return None;
    }
    // Base64 length upper-bounds decoded size; check before decoding so a
    // huge URI never allocates.
    if payload.len() > MAX_ICON_BYTES * 4 / 3 + 4 {
        return None;
    }
    Some((mime, payload))
}
#[derive(Default)]
struct IconCache {
    images: HashMap<String, Arc<RenderImage>>,
    failed: HashMap<String, ()>,
}

static ICON_CACHE: LazyLock<Mutex<IconCache>> = LazyLock::new(|| Mutex::new(IconCache::default()));

/// Accepts only `data:image/(png|jpeg|webp);base64,...` within the size cap,
/// mirroring the old shell's sanitizer. Returns the decoded image once ready;
/// `None` while decoding or when the icon is unsupported — the caller renders
/// the letter badge in those cases and a refresh picks the image up later.
pub fn app_icon(app_id: &str, icon: Option<&String>) -> Option<Arc<RenderImage>> {
    let (mime, payload) = validate_icon_uri(icon.map(String::as_str)?)?;

    let key = app_id.to_owned();
    {
        let cache = ICON_CACHE.lock().unwrap();
        if let Some(image) = cache.images.get(&key) {
            return Some(Arc::clone(image));
        }
        if cache.failed.contains_key(&key) {
            return None;
        }
    }

    use base64::Engine as _;
    let payload = payload.to_owned();
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload) else {
        ICON_CACHE.lock().unwrap().failed.insert(key, ());
        return None;
    };
    if bytes.len() > MAX_ICON_BYTES {
        ICON_CACHE.lock().unwrap().failed.insert(key, ());
        return None;
    }

    // Decode off the UI thread; the apps page renders the letter badge until
    // the result lands in the cache.
    let mime = mime.to_owned();
    let key_for_task = key.clone();
    std::thread::Builder::new()
        .name("palmpad-icon".into())
        .spawn(move || {
            let decoded = decode_icon_bytes(&bytes, &mime);
            let mut cache = ICON_CACHE.lock().unwrap();
            match decoded {
                Some(image) => {
                    cache.images.insert(
                        key_for_task,
                        Arc::new(RenderImage::new([image::Frame::new(image)])),
                    );
                }
                None => {
                    cache.failed.insert(key_for_task, ());
                }
            }
        })
        .ok();
    None
}

fn decode_icon_bytes(bytes: &[u8], mime: &str) -> Option<image::RgbaImage> {
    match mime {
        // Resvg would be a heavy dependency for a rare case; SVG icons fall
        // back to the letter badge like undecodable ones do.
        "svg+xml" => None,
        _ => image::load_from_memory(bytes)
            .ok()
            .map(|img| img.to_rgba8()),
    }
}

/// First-letter badge used whenever an icon is missing or undecodable.
pub fn letter_badge(name: &str, bg: gpui::Hsla, fg: gpui::Hsla) -> impl IntoElement {
    let letter: SharedString = name
        .chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "?".to_string())
        .into();
    gpui::div()
        .size(px(28.))
        .rounded(px(8.))
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .child(letter)
}

#[cfg(test)]
mod tests {
    use super::{validate_icon_uri, MAX_ICON_BYTES};

    #[test]
    fn raster_data_uris_are_accepted() {
        let uri = "data:image/png;base64,iVBORw0KGgo=";
        let (mime, payload) = validate_icon_uri(uri).expect("png accepted");
        assert_eq!(mime, "png");
        assert_eq!(payload, "iVBORw0KGgo=");
        assert!(validate_icon_uri("data:image/jpeg;base64,AA").is_some());
        assert!(validate_icon_uri("data:image/webp;base64,AA").is_some());
    }

    #[test]
    fn svg_and_other_mimes_are_rejected() {
        // The old shell allowed svg+xml but this shell falls back to letter
        // badges for it; anything non-raster is rejected outright.
        assert!(validate_icon_uri("data:image/svg+xml;base64,AA").is_none());
        assert!(validate_icon_uri("data:text/html;base64,AA").is_none());
        assert!(validate_icon_uri("http://example.com/icon.png").is_none());
        assert!(validate_icon_uri("data:image/png").is_none());
    }

    #[test]
    fn oversized_icons_are_rejected_before_decoding() {
        let payload = "A".repeat(MAX_ICON_BYTES * 2);
        let uri = format!("data:image/png;base64,{payload}");
        assert!(validate_icon_uri(&uri).is_none());
    }

    #[test]
    fn console_icons_are_served_by_the_app_asset_source() {
        use super::{AppAssets, UiIcons};
        use gpui::AssetSource as _;
        let bundled = [
            gpui_kit::assets::IconName::LayoutDashboard,
            gpui_kit::assets::IconName::MonitorSmartphone,
            gpui_kit::assets::IconName::Settings,
            gpui_kit::assets::IconName::LayoutGrid,
            gpui_kit::assets::IconName::Keyboard,
            gpui_kit::assets::IconName::ClipboardList,
            gpui_kit::assets::IconName::Monitor,
            gpui_kit::assets::IconName::CircleAlert,
            gpui_kit::assets::IconName::Copy,
            gpui_kit::assets::IconName::Ellipsis,
            gpui_kit::assets::IconName::ExternalLink,
            gpui_kit::assets::IconName::Info,
            gpui_kit::assets::IconName::Lock,
            gpui_kit::assets::IconName::RotateCw,
            gpui_kit::assets::IconName::Trash,
            gpui_kit::assets::IconName::Palette,
            gpui_kit::assets::IconName::Plus,
            gpui_kit::assets::IconName::Pencil,
            gpui_kit::assets::IconName::Search,
            gpui_kit::assets::IconName::Volume2,
            gpui_kit::assets::IconName::VolumeX,
            gpui_kit::assets::IconName::Video,
            gpui_kit::assets::IconName::Maximize,
            gpui_kit::assets::IconName::Minimize,
            gpui_kit::assets::IconName::ChevronLeft,
            gpui_kit::assets::IconName::ChevronRight,
            gpui_kit::assets::IconName::ChevronDown,
            gpui_kit::assets::IconName::ChevronUp,
            gpui_kit::assets::IconName::ArrowUp,
            gpui_kit::assets::IconName::ArrowDown,
            gpui_kit::assets::IconName::GripVertical,
            gpui_kit::assets::IconName::CircleX,
            gpui_kit::assets::IconName::CircleCheck,
            gpui_kit::assets::IconName::Eye,
            gpui_kit::assets::IconName::Play,
            gpui_kit::assets::IconName::Square,
            gpui_kit::assets::IconName::AppWindow,
            gpui_kit::assets::IconName::FolderOpen,
            gpui_kit::assets::IconName::AudioLines,
            gpui_kit::assets::IconName::Mic,
        ];
        for icon in bundled {
            let path = icon.path();
            assert!(
                UiIcons.load(&path).unwrap().is_some(),
                "bundled icon missing: {path}"
            );
            assert!(
                AppAssets.load(&path).unwrap().is_some(),
                "app asset source missing icon: {path}"
            );
        }
        let defaults = [
            gpui_kit::assets::IconName::Menu,
            gpui_kit::assets::IconName::Sun,
            gpui_kit::assets::IconName::Moon,
            gpui_kit::assets::IconName::Check,
            gpui_kit::assets::IconName::Delete,
            gpui_kit::assets::IconName::ArrowUp,
            gpui_kit::assets::IconName::ArrowDown,
            gpui_kit::assets::IconName::ArrowLeft,
            gpui_kit::assets::IconName::ArrowRight,
        ];
        for icon in defaults {
            let path = icon.path();
            assert!(
                AppAssets.load(&path).unwrap().is_some(),
                "app asset source missing default icon: {path}"
            );
        }
    }
}
