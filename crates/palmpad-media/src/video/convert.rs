#![allow(dead_code)]
//! Platform-neutral packed-frame conversion and scaling.
//!
//! Capture backends hand us packed 32-bit pixels (BGRx/RGBx/RGBA/BGRA) with an
//! arbitrary row stride. The media lane needs I420 for OpenH264 and NV12 for
//! hardware encoders; both must use the same BT.709 limited-range matrices so
//! colour is identical across platforms.

/// Packed 32-bit pixel order seen in capture buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelFormat {
    Bgrx,
    Rgbx,
    Rgba,
    Bgra,
}

impl PixelFormat {
    pub(crate) fn channel_offsets(self) -> (usize, usize, usize) {
        match self {
            Self::Bgrx | Self::Bgra => (2, 1, 0),
            Self::Rgbx | Self::Rgba => (0, 1, 2),
        }
    }
}

/// A tightly described packed frame. Capture code copies into an owned buffer
/// before handing it to the encoder thread so driver buffers can be released.
#[derive(Clone)]
pub(crate) struct RawFrame {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: PixelFormat,
    pub(crate) stride: usize,
    pub(crate) data: Vec<u8>,
}

/// Fit `width x height` inside `max_width x max_height`, preserving aspect and
/// rounding to even dimensions (H.264 4:2:0 requirement). Never upscales.
pub(crate) fn fit_dimensions(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32) {
    let width = width.max(2);
    let height = height.max(2);
    let max_width = max_width.max(2);
    let max_height = max_height.max(2);
    let scale_w = max_width as f64 / width as f64;
    let scale_h = max_height as f64 / height as f64;
    let scale = scale_w.min(scale_h).min(1.0);
    let mut out_w = ((width as f64 * scale).round() as u32).max(2) & !1;
    let mut out_h = ((height as f64 * scale).round() as u32).max(2) & !1;
    if out_w > max_width {
        out_w = max_width & !1;
    }
    if out_h > max_height {
        out_h = max_height & !1;
    }
    (out_w.max(2), out_h.max(2))
}

/// Convert a packed BGRx/RGBx/RGBA/BGRA frame to I420 without resampling.
pub(crate) fn convert_packed_to_i420(
    frame: &RawFrame,
    src_stride: usize,
    r_off: usize,
    g_off: usize,
    b_off: usize,
) -> Option<(Vec<u8>, u32, u32)> {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let y_size = w * h;
    let uv_w = w / 2;
    let uv_h = h / 2;
    let mut y_plane = vec![0u8; y_size];
    let mut u_plane = vec![0u8; uv_w * uv_h];
    let mut v_plane = vec![0u8; uv_w * uv_h];
    let mut u_acc = vec![0u32; uv_w * uv_h];
    let mut v_acc = vec![0u32; uv_w * uv_h];
    for y in 0..h {
        let row = y * src_stride;
        for x in 0..w {
            let base = row + x * 4;
            let r = frame.data[base + r_off] as i32;
            let g = frame.data[base + g_off] as i32;
            let b = frame.data[base + b_off] as i32;
            let luma = ((2992 * r + 10_066 * g + 1016 * b + 8192) >> 14) + 16;
            y_plane[y * w + x] = luma.clamp(16, 235) as u8;
            let u = ((-1649 * r - 5546 * g + 7193 * b + 8192) >> 14) + 128;
            let v = ((7193 * r - 6534 * g - 659 * b + 8192) >> 14) + 128;
            let ci = (y / 2) * uv_w + x / 2;
            u_acc[ci] += u.clamp(0, 255) as u32;
            v_acc[ci] += v.clamp(0, 255) as u32;
        }
    }
    for ci in 0..uv_w * uv_h {
        u_plane[ci] = (u_acc[ci] / 4) as u8;
        v_plane[ci] = (v_acc[ci] / 4) as u8;
    }
    let mut out = Vec::with_capacity(y_size + uv_w * uv_h * 2);
    out.extend_from_slice(&y_plane);
    out.extend_from_slice(&u_plane);
    out.extend_from_slice(&v_plane);
    Some((out, frame.width, frame.height))
}

/// Bilinear conversion path used when the source must be scaled to the cap.
pub(crate) fn scale_convert_bilinear(
    frame: &RawFrame,
    src_stride: usize,
    r_off: usize,
    g_off: usize,
    b_off: usize,
    dst_w_u: usize,
    dst_h_u: usize,
) -> Option<(Vec<u8>, u32, u32)> {
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let dst_w = dst_w_u as u64;
    let dst_h = dst_h_u as u64;
    let y_size = dst_w_u * dst_h_u;
    let uv_w = dst_w_u / 2;
    let uv_h = dst_h_u / 2;
    let mut y_plane = vec![0u8; y_size];
    let mut u_plane = vec![0u8; uv_w * uv_h];
    let mut v_plane = vec![0u8; uv_w * uv_h];

    let map_x: Vec<(usize, usize, u32)> = (0..dst_w_u)
        .map(|x| {
            let sx = (((2 * x as u64 + 1) * src_w as u64) << 15) / dst_w;
            let sx = sx.saturating_sub(32768);
            let max = ((src_w.saturating_sub(1)) as u64) << 16;
            let sx = sx.min(max);
            let x0 = (sx >> 16) as usize;
            let x1 = (x0 + 1).min(src_w.saturating_sub(1));
            let frac = (sx & 0xFFFF) as u32;
            (x0, x1, frac)
        })
        .collect();
    let map_y: Vec<(usize, usize, u32)> = (0..dst_h_u)
        .map(|y| {
            let sy = (((2 * y as u64 + 1) * src_h as u64) << 15) / dst_h;
            let sy = sy.saturating_sub(32768);
            let max = ((src_h.saturating_sub(1)) as u64) << 16;
            let sy = sy.min(max);
            let y0 = (sy >> 16) as usize;
            let y1 = (y0 + 1).min(src_h.saturating_sub(1));
            let frac = (sy & 0xFFFF) as u32;
            (y0, y1, frac)
        })
        .collect();

    let sample = |x: usize, y: usize| -> (u32, u32, u32) {
        let base = y * src_stride + x * 4;
        let r = frame.data[base + r_off] as u32;
        let g = frame.data[base + g_off] as u32;
        let b = frame.data[base + b_off] as u32;
        (r, g, b)
    };

    let mut u_row = vec![0u32; uv_w];
    let mut v_row = vec![0u32; uv_w];
    for (dy, &(y0, y1, fy)) in map_y.iter().enumerate() {
        let row_off = dy * dst_w_u;
        let uv_row = dy / 2;
        if dy % 2 == 0 {
            u_row.fill(0);
            v_row.fill(0);
        }
        for dx in 0..dst_w_u {
            let (x0, x1, fx) = map_x[dx];
            let p00 = sample(x0, y0);
            let p10 = sample(x1, y0);
            let p01 = sample(x0, y1);
            let p11 = sample(x1, y1);
            let inv_fx = 65_536u64 - fx as u64;
            let inv_fy = 65_536u64 - fy as u64;
            let w00 = ((inv_fx * inv_fy) >> 16) as u32;
            let w10 = ((fx as u64 * inv_fy) >> 16) as u32;
            let w01 = ((inv_fx * fy as u64) >> 16) as u32;
            let w11 = ((fx as u64 * fy as u64) >> 16) as u32;
            let weight_sum = w00 + w10 + w01 + w11;
            let r = (p00.0 * w00 + p10.0 * w10 + p01.0 * w01 + p11.0 * w11) / weight_sum;
            let g = (p00.1 * w00 + p10.1 * w10 + p01.1 * w01 + p11.1 * w11) / weight_sum;
            let b = (p00.2 * w00 + p10.2 * w10 + p01.2 * w01 + p11.2 * w11) / weight_sum;
            let y = ((2992 * r + 10_066 * g + 1016 * b + 8192) >> 14) + 16;
            y_plane[row_off + dx] = y.clamp(16, 235) as u8;
            let u = ((-1649i32 * r as i32 - 5546 * g as i32 + 7193 * b as i32 + 8192) >> 14) + 128;
            let v = ((7193 * r as i32 - 6534 * g as i32 - 659 * b as i32 + 8192) >> 14) + 128;
            let ci = dx / 2;
            u_row[ci] += u.clamp(0, 255) as u32;
            v_row[ci] += v.clamp(0, 255) as u32;
        }
        if dy % 2 == 1 {
            let uv_off = uv_row * uv_w;
            for cx in 0..uv_w {
                u_plane[uv_off + cx] = (u_row[cx] / 4) as u8;
                v_plane[uv_off + cx] = (v_row[cx] / 4) as u8;
            }
        }
    }

    let mut out = Vec::with_capacity(y_size + uv_w * uv_h * 2);
    out.extend_from_slice(&y_plane);
    out.extend_from_slice(&u_plane);
    out.extend_from_slice(&v_plane);
    Some((out, dst_w_u as u32, dst_h_u as u32))
}

pub(crate) fn scale_convert_to_i420(
    frame: &RawFrame,
    max_width: u32,
    max_height: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if frame.width < 2 || frame.height < 2 {
        return None;
    }
    let (dst_w, dst_h) = fit_dimensions(frame.width, frame.height, max_width, max_height);
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let src_stride = frame.stride.max(src_w * 4);
    if frame.data.len() < src_stride * src_h {
        return None;
    }
    let (r_off, g_off, b_off) = frame.format.channel_offsets();
    let dst_w_u = dst_w as usize;
    let dst_h_u = dst_h as usize;
    if dst_w_u == src_w && dst_h_u == src_h {
        return convert_packed_to_i420(frame, src_stride, r_off, g_off, b_off);
    }
    scale_convert_bilinear(frame, src_stride, r_off, g_off, b_off, dst_w_u, dst_h_u)
}

/// Interleave the two chroma planes of an I420 image into NV12
/// (`Y` followed by interleaved `U,V` pairs), padding the chroma width to
/// `padded_width` when a hardware encoder requires a 16-byte aligned stride.
pub(crate) fn i420_to_nv12_padded(
    i420: &[u8],
    width: usize,
    height: usize,
    padded_width: usize,
) -> Option<Vec<u8>> {
    if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return None;
    }
    let uv_w = width / 2;
    let uv_h = height / 2;
    let padded = padded_width.max(width);
    if !padded.is_multiple_of(2) {
        return None;
    }
    let padded_uv_w = padded / 2;
    let y_plane_len = width * height;
    let i420_len = y_plane_len + uv_w * uv_h * 2;
    if i420.len() < i420_len {
        return None;
    }
    let y_out_len = padded * height;
    let uv_out_len = padded_uv_w * uv_h * 2;
    let mut out = vec![0u8; y_out_len + uv_out_len];
    for row in 0..height {
        let src = &i420[row * width..(row + 1) * width];
        let dst_start = row * padded;
        out[dst_start..dst_start + width].copy_from_slice(src);
    }
    let u_base = y_plane_len;
    let v_base = y_plane_len + uv_w * uv_h;
    let dst_uv_base = y_out_len;
    for row in 0..uv_h {
        for col in 0..uv_w {
            let u = i420[u_base + row * uv_w + col];
            let v = i420[v_base + row * uv_w + col];
            let dst = dst_uv_base + row * padded_uv_w * 2 + col * 2;
            out[dst] = u;
            out[dst + 1] = v;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, r: u8, g: u8, b: u8) -> RawFrame {
        let stride = width as usize * 4;
        let mut data = vec![0u8; stride * height as usize];
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel[0] = b;
            pixel[1] = g;
            pixel[2] = r;
            pixel[3] = 255;
        }
        RawFrame {
            width,
            height,
            format: PixelFormat::Bgrx,
            stride,
            data,
        }
    }

    #[test]
    fn fit_dimensions_preserves_aspect_and_evenness() {
        assert_eq!(fit_dimensions(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(1366, 768, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(800, 600, 1280, 720), (800, 600));
        assert_eq!(fit_dimensions(641, 481, 1280, 720), (640, 480));
        assert_eq!(fit_dimensions(3840, 2160, 2560, 1440), (2560, 1440));
        assert_eq!(fit_dimensions(1920, 1080, 2560, 1440), (1920, 1080));
        assert_eq!(fit_dimensions(2560, 1440, 1920, 1080), (1920, 1080));
    }

    #[test]
    fn converts_bgrx_to_i420_limited_range() {
        let white = solid(4, 2, 255, 255, 255);
        let (yuv, w, h) = scale_convert_to_i420(&white, 4, 2).unwrap();
        assert_eq!((w, h), (4, 2));
        assert!(yuv[..8].iter().all(|&y| y == 235));
        let red = solid(4, 2, 255, 0, 0);
        let (yuv, _, _) = scale_convert_to_i420(&red, 4, 2).unwrap();
        assert!(yuv[8] < 128, "U should drop for red: {}", yuv[8]);
        assert!(yuv[10] > 128, "V should rise for red: {}", yuv[10]);
    }

    #[test]
    fn scales_down_with_bilinear() {
        let mut frame = solid(8, 4, 10, 20, 30);
        // Change half the bottom row so the scaling is exercised.
        for x in 0..4 {
            let base = 3 * 8 * 4 + x * 4;
            frame.data[base] = 200;
            frame.data[base + 1] = 100;
            frame.data[base + 2] = 50;
        }
        let (yuv, w, h) = scale_convert_to_i420(&frame, 4, 2).unwrap();
        assert_eq!((w, h), (4, 2));
        let y_plane = &yuv[..8];
        let u_plane = &yuv[8..10];
        let v_plane = &yuv[10..12];
        assert!(u_plane.iter().all(|&v| v > 0));
        assert!(v_plane.iter().all(|&v| v > 0));
        assert!(y_plane.iter().any(|&v| v > 40));
    }

    #[test]
    fn one_to_one_fast_path_matches_bilinear_conversion() {
        let frame = solid(16, 8, 60, 130, 200);
        let fast = convert_packed_to_i420(&frame, frame.stride, 2, 1, 0).unwrap();
        let slow = scale_convert_to_i420(&frame, 16, 8).unwrap();
        assert_eq!(fast.0, slow.0);
    }

    #[test]
    fn nv12_interleaves_chroma_and_pads_stride() {
        // 4x2 I420: Y[8], U[2], V[2]
        let i420 = vec![10, 11, 12, 13, 14, 15, 16, 17, 90, 91, 190, 191];
        let nv12 = i420_to_nv12_padded(&i420, 4, 2, 8).unwrap();
        assert_eq!(nv12.len(), 8 * 2 + 8);
        assert_eq!(&nv12[0..4], &[10, 11, 12, 13]);
        assert_eq!(&nv12[8..12], &[14, 15, 16, 17]);
        // Chroma rows: U0,V0,U1,V1 then padding to the 4-byte chunk.
        assert_eq!(&nv12[16..20], &[90, 190, 91, 191]);
        assert_eq!(&nv12[20..24], &[0, 0, 0, 0]);
    }
}
