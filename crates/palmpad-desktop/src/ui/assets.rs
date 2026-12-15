//! Raster-free UI assets: the pairing QR as vector quads and data-URI app
//! icons decoded into cached GPUI render images.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use gpui::prelude::*;
use gpui::{canvas, fill, px, Bounds, RenderImage, SharedString};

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
}
