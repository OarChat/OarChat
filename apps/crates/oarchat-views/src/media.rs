use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STD};
use nsh_core::element::ImageSrc;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

const MAX_DIM: u32 = 8192;
const MAX_PX: usize = 33_554_432;
const WASM_SYNC_FALLBACK_MAX_BYTES: usize = 4 * 1024 * 1024;
const WASM_SYNC_FALLBACK_MAX_DIM: u32 = 2048;
const WASM_SYNC_FALLBACK_MAX_PX: usize = 4_194_304;

/// Enforces tight byte and dimension bounds on the `wasm32` synchronous non-PNG fallback
/// decode path (when `createImageBitmap` is unavailable) so large JPEG/WebP images cannot
/// stall the single-threaded Web main loop or exhaust WASM linear memory.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn check_wasm_sync_fallback_bounds(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.is_empty() || bytes.len() > WASM_SYNC_FALLBACK_MAX_BYTES {
        return None;
    }
    let (w, h) = probe_image_dimensions(bytes)?;
    let (wu, hu) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let px = (wu as usize).checked_mul(hu as usize)?;
    (wu > 0
        && hu > 0
        && wu <= WASM_SYNC_FALLBACK_MAX_DIM
        && hu <= WASM_SYNC_FALLBACK_MAX_DIM
        && px <= WASM_SYNC_FALLBACK_MAX_PX)
        .then_some((wu, hu))
}

macro_rules! media_fns {
    ($($(#[$m:meta])* $vis:vis fn $n:ident($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($(#[$m])* $vis fn $n($($a)*) -> $r { $b })* };
}

media_fns! {
    pub fn sha256_hex(bytes: &[u8]) -> String => {
        let mut s = String::with_capacity(64);
        for b in Sha256::digest(bytes) { let _ = write!(s, "{b:02x}"); }
        s
    };
    pub fn probe_image_dimensions(bytes: &[u8]) -> Option<(i32, i32)> => {
        let sz = imagesize::blob_size(bytes).ok()?;
        let (mut w, mut h) = (i32::try_from(sz.width).ok()?, i32::try_from(sz.height).ok()?);
        if matches!(read_jpeg_exif_orientation(bytes), Some(5..=8)) {
            std::mem::swap(&mut w, &mut h);
        }
        (w > 0 && h > 0).then_some((w, h))
    };
    pub fn bytes_to_data_uri(mime: &str, bytes: &[u8]) -> String => {
        let mut out = String::with_capacity(13 + mime.len() + bytes.len().div_ceil(3) * 4);
        let _ = write!(out, "data:{mime};base64,");
        BASE64_STD.encode_string(bytes, &mut out);
        out
    };
    pub fn decode_image_data_uri(uri: &str) -> Option<(Vec<u8>, String)> => {
        let (hdr, b64) = uri.split_once(',')?;
        let hdr_lower = hdr.trim().to_ascii_lowercase();
        if !hdr_lower.ends_with(";base64") {
            return None;
        }
        let mime = hdr_lower
            .strip_prefix("data:")
            .and_then(|s| s.split(';').next())?
            .trim();
        if !matches!(
            mime,
            "image/png"
                | "image/jpeg"
                | "image/jpg"
                | "image/gif"
                | "image/webp"
                | "image/bmp"
                | "image/tiff"
        ) {
            return None;
        }
        let bytes = BASE64_STD.decode(b64.trim()).ok()?;
        let verified = oarchat_ui::detect_safe_raster_image_mime(&bytes)?;
        Some((bytes, verified.to_string()))
    };
    // Prepares raw image bytes for system clipboard pasting: strictly verifies raster
    // magic bytes (never trusting caller-provided MIME) and, on native targets, transcodes
    // WebP payloads to universal PNG off-thread. On `wasm32`, NSH's `writeClipboardImage`
    // converts WebP/JPEG via async browser `createImageBitmap` + `OffscreenCanvas`, keeping
    // the single-threaded Web frame budget <= 4ms.
    pub fn normalize_clipboard_image_bytes(
        bytes: Vec<u8>,
        _fallback_mime: &str,
    ) -> Option<(Vec<u8>, &'static str)> => {
        if bytes.is_empty() {
            return None;
        }
        let detected = oarchat_ui::detect_safe_raster_image_mime(&bytes)?;
        #[cfg(not(target_arch = "wasm32"))]
        if detected == "image/webp"
            && let Some((w, h, rgba)) = decode_webp_rgba(&bytes)
            && let Some(png) = encode_png(w, h, &rgba, (w as usize).saturating_mul(h as usize) * 2)
        {
            return Some((png, "image/png"));
        }
        Some((bytes, detected))
    };
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn bytes_to_data_uri_budgeted_wasm(mime: &str, bytes: &[u8]) -> String {
    // 36 KiB is an exact multiple of 3 bytes so chunked Base64 emits zero intermediate `=` padding
    // and yields cooperatively within the <= 4ms single-threaded Web frame budget.
    const CHUNK_BYTES: usize = 36 * 1024;
    let mut out = String::with_capacity(13 + mime.len() + bytes.len().div_ceil(3) * 4);
    let _ = write!(out, "data:{mime};base64,");
    if bytes.len() <= CHUNK_BYTES {
        BASE64_STD.encode_string(bytes, &mut out);
        return out;
    }
    let perf = web_sys::window().and_then(|w| w.performance());
    let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
    for chunk in bytes.chunks(CHUNK_BYTES) {
        BASE64_STD.encode_string(chunk, &mut out);
        if let Some(ref p) = perf
            && p.now() - t0 >= 3.5
        {
            nsh_core::prelude::next_frame().await;
            t0 = p.now();
        }
    }
    out
}

media_fns! {
    fn check_bounds(w: u32, h: u32) -> Option<usize> => {
        (w > 0 && h > 0 && w <= MAX_DIM && h <= MAX_DIM)
            .then(|| (w as usize).checked_mul(h as usize)).flatten().filter(|&p| p <= MAX_PX)
    };
    fn encode_png(w: u32, h: u32, rgba: &[u8], cap: usize) -> Option<Vec<u8>> => {
        let mut out = Vec::with_capacity(cap);
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header().ok()?.write_image_data(rgba).ok()?;
        Some(out)
    };
    pub fn rgba_to_png_data_uri(width: u32, height: u32, rgba: &[u8]) -> Option<String> => {
        let len = check_bounds(width, height)?.checked_mul(4)?;
        let out = (rgba.len() == len).then(|| encode_png(width, height, rgba, len / 2 + 128)).flatten()?;
        Some(bytes_to_data_uri("image/png", &out))
    };
    fn cos_table(n: usize, max_c: usize) -> [[f32; 7]; 32] => {
        let (mut tbl, inv) = ([[0.0f32; 7]; 32], std::f32::consts::PI / n as f32);
        for (k, row) in tbl.iter_mut().enumerate().take(n) {
            for (c, slot) in row.iter_mut().enumerate().take(max_c) {
                *slot = (inv * (k as f32 + 0.5) * c as f32).cos();
            }
        }
        tbl
    };
    pub fn decode_thumbhash_to_rgba(thumbhash_b64: &str) -> Option<(u32, u32, Vec<u8>)> => {
        let hash = BASE64_STD.decode(thumbhash_b64.trim()).ok()?;
        (hash.len() >= 5).then_some(())?;
        let h24 = (hash[0] as u32) | ((hash[1] as u32) << 8) | ((hash[2] as u32) << 16);
        let h16 = (hash[3] as u16) | ((hash[4] as u16) << 8);
        let (l_dc, l_sc, has_a) = ((h24 & 63) as f32 / 63.0, ((h24 >> 18) & 31) as f32 / 31.0, (h24 >> 23) != 0);
        let (p_dc, q_dc) = (((h24 >> 6) & 63) as f32 / 31.5 - 1.0, ((h24 >> 12) & 63) as f32 / 31.5 - 1.0);
        let (p_sc, q_sc) = (((h16 >> 3) & 63) as f32 / 63.0, ((h16 >> 9) & 63) as f32 / 63.0);
        let (maj, min) = ([7usize, 5][has_a as usize], ((h16 & 7) as usize).max(3));
        let (lx, ly) = [(min, maj), (maj, min)][((h16 >> 15) != 0) as usize];
        let b5 = if has_a { *hash.get(5)? } else { 0xFF };
        let (a_dc, a_sc) = ((b5 & 15) as f32 / 15.0, (b5 >> 4) as f32 / 15.0);
        let (ac_start, mut ac_idx) = ([5usize, 6][has_a as usize], 0usize);
        let mut dec_ac = |nx: usize, ny: usize, sc: f32| -> Vec<f32> {
            let mut ac = Vec::new();
            for cy in 0..ny {
                for _ in usize::from(cy == 0)..nx.saturating_mul(ny - cy).div_ceil(ny) {
                    let nib = hash.get(ac_start + (ac_idx >> 1)).map_or(7.5, |&v| ((v >> ((ac_idx & 1) << 2)) & 15) as f32);
                    ac.push((nib / 7.5 - 1.0) * sc);
                    ac_idx += 1;
                }
            }
            ac
        };
        let (l_ac, p_ac, q_ac) = (dec_ac(lx, ly, l_sc), dec_ac(3, 3, p_sc * 1.25), dec_ac(3, 3, q_sc * 1.25));
        let a_ac = if has_a { dec_ac(5, 5, a_sc) } else { Vec::new() };
        let r = lx as f32 / ly as f32;
        let w = [(32.0 * r).round(), 32.0][(r > 1.0) as usize].max(1.0) as usize;
        let h = [32.0, (32.0 / r).round()][(r > 1.0) as usize].max(1.0) as usize;
        let (fx_t, fy_t) = (cos_table(w, lx.max(5)), cos_table(h, ly.max(5)));
        let sum_ac = |mut v: f32, nx: usize, ny: usize, ac: &[f32], fx: &[f32; 7], fy: &[f32; 7]| {
            let mut j = 0;
            for (cy, &fy_v) in fy.iter().enumerate().take(ny) {
                for &fx_v in fx.iter().take((nx * (ny - cy)).div_ceil(ny)).skip(usize::from(cy == 0)) {
                    v += ac[j] * fx_v * (fy_v * 2.0);
                    j += 1;
                }
            }
            v
        };
        let mut rgba = vec![0u8; w * h * 4];
        for (y, fy) in fy_t.iter().enumerate().take(h) {
            for (x, fx) in fx_t.iter().enumerate().take(w) {
                let (l, p, q) = (sum_ac(l_dc, lx, ly, &l_ac, fx, fy), sum_ac(p_dc, 3, 3, &p_ac, fx, fy), sum_ac(q_dc, 3, 3, &q_ac, fx, fy));
                let a = if has_a { sum_ac(a_dc, 5, 5, &a_ac, fx, fy) } else { a_dc };
                let b = l - (2.0 / 3.0) * p;
                let rc = (3.0 * l - b + q) * 0.5;
                for (k, v) in [rc, rc - q, b, a].into_iter().enumerate() {
                    rgba[(y * w + x) * 4 + k] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
        Some((w as u32, h as u32, rgba))
    };
    pub fn thumbhash_aspect_ratio(thumbhash_b64: &str) -> Option<f32> => {
        let hash = BASE64_STD.decode(thumbhash_b64.trim()).ok()?;
        (hash.len() >= 5).then_some(())?;
        let h24 = (hash[0] as u32) | ((hash[1] as u32) << 8) | ((hash[2] as u32) << 16);
        let h16 = (hash[3] as u16) | ((hash[4] as u16) << 8);
        let has_a = (h24 >> 23) != 0;
        let min = (h16 & 7) as usize;
        if min == 0 {
            return None;
        }
        let maj = [7usize, 5][has_a as usize];
        let (lx, ly) = [(min, maj), (maj, min)][((h16 >> 15) != 0) as usize];
        Some(lx as f32 / ly as f32)
    };
    pub fn thumbhash_to_image_src(thumbhash_b64: &str) -> Option<ImageSrc> => {
        let (w, h, rgba) = decode_thumbhash_to_rgba(thumbhash_b64)?;
        (w > 0 && h > 0 && rgba.len() == (w as usize) * (h as usize) * 4).then(|| ImageSrc::rgba(w, h, rgba))
    };
    pub fn thumbhash_to_png_data_uri(thumbhash_b64: &str) -> Option<String> => {
        let (w, h, rgba) = decode_thumbhash_to_rgba(thumbhash_b64)?;
        rgba_to_png_data_uri(w, h, &rgba)
    };
    pub fn crop_png_avatar(bytes: &[u8], zoom: f32, pan_x: f32, pan_y: f32, out_size: u32) -> Option<Vec<u8>> => {
        crop_avatar_to_png(bytes, zoom, pan_x, pan_y, 0, out_size)
    };
    pub fn decode_avatar_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> => {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            return decode_png_rgba(bytes);
        }
        if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
            return decode_jpeg_rgba(bytes);
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return decode_webp_rgba(bytes);
        }
        if bytes.len() >= 54 && &bytes[0..2] == b"BM" {
            return decode_bmp_rgba(bytes);
        }
        decode_png_rgba(bytes)
            .or_else(|| decode_jpeg_rgba(bytes))
            .or_else(|| decode_webp_rgba(bytes))
            .or_else(|| decode_bmp_rgba(bytes))
    };
    #[cfg_attr(
        any(target_os = "macos", target_os = "ios", target_os = "android"),
        allow(dead_code)
    )]
    pub(crate) fn is_decodable_bmp_header(bytes: &[u8]) -> bool => {
        if bytes.len() < 54 || &bytes[0..2] != b"BM" {
            return false;
        }
        let pixel_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
        let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
        if dib_size < 40 || 14usize.saturating_add(dib_size) > pixel_offset {
            return false;
        }
        let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
        let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
        let planes = u16::from_le_bytes([bytes[26], bytes[27]]);
        let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
        let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);
        if raw_w <= 0 || raw_h == 0 || raw_h == i32::MIN || planes != 1 || compression != 0 {
            return false;
        }
        if bpp != 24 && bpp != 32 {
            return false;
        }
        let (w, h) = (raw_w as u32, raw_h.unsigned_abs());
        if check_bounds(w, h).is_none() {
            return false;
        }
        let bpp_bytes = (bpp / 8) as usize;
        let Some(row_bytes) = (w as usize).checked_mul(bpp_bytes) else {
            return false;
        };
        let Some(stride) = row_bytes.checked_add(3).map(|n| n & !3) else {
            return false;
        };
        let Some(total) = stride.checked_mul(h as usize).and_then(|n| pixel_offset.checked_add(n)) else {
            return false;
        };
        total <= bytes.len()
    };
    fn decode_bmp_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> => {
        if bytes.len() < 54 || &bytes[0..2] != b"BM" {
            return None;
        }
        let pixel_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
        let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]) as usize;
        if dib_size < 40 || 14usize.checked_add(dib_size)? > pixel_offset {
            return None;
        }
        let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
        let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
        let planes = u16::from_le_bytes([bytes[26], bytes[27]]);
        let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
        let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);
        if raw_w <= 0 || raw_h == 0 || raw_h == i32::MIN || planes != 1 || compression != 0 {
            return None;
        }
        if bpp != 24 && bpp != 32 {
            return None;
        }
        let w = raw_w as u32;
        let h = raw_h.unsigned_abs();
        let top_down = raw_h < 0;
        let px_n = check_bounds(w, h)?;
        let bpp_bytes = (bpp / 8) as usize;
        let row_bytes = (w as usize).checked_mul(bpp_bytes)?;
        let stride = row_bytes.checked_add(3)? & !3;
        let data_end = pixel_offset.checked_add(stride.checked_mul(h as usize)?)?;
        if data_end > bytes.len() {
            return None;
        }
        let mut rgba = vec![255u8; px_n.checked_mul(4)?];
        let mut any_nonzero_alpha = false;
        let uw = w as usize;
        let uh = h as usize;
        for y in 0..uh {
            let src_y = if top_down { y } else { uh - 1 - y };
            let src_row_off = pixel_offset + src_y * stride;
            let dst_row_off = y * uw * 4;
            if bpp == 24 {
                for x in 0..uw {
                    let s = src_row_off + x * 3;
                    let d = dst_row_off + x * 4;
                    rgba[d] = bytes[s + 2];
                    rgba[d + 1] = bytes[s + 1];
                    rgba[d + 2] = bytes[s];
                    rgba[d + 3] = 255;
                }
            } else {
                for x in 0..uw {
                    let s = src_row_off + x * 4;
                    let d = dst_row_off + x * 4;
                    let a = bytes[s + 3];
                    if a != 0 {
                        any_nonzero_alpha = true;
                    }
                    rgba[d] = bytes[s + 2];
                    rgba[d + 1] = bytes[s + 1];
                    rgba[d + 2] = bytes[s];
                    rgba[d + 3] = a;
                }
            }
        }
        if bpp == 32 && !any_nonzero_alpha {
            for px in rgba.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Some((w, h, rgba))
    };
    fn decode_png_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> => {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().ok()?;
        let hdr_px = check_bounds(reader.info().width, reader.info().height)?;
        let buf_len = reader.output_buffer_size().filter(|&n| Some(n) <= hdr_px.checked_mul(4))?;
        let mut buf = vec![0u8; buf_len];
        let info = reader.next_frame(&mut buf).ok()?;
        let px_n = check_bounds(info.width, info.height)?;
        let (rgba_len, raw) = (px_n.checked_mul(4)?, &buf[..info.buffer_size()]);
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba if raw.len() >= rgba_len => raw[..rgba_len].to_vec(),
            png::ColorType::Indexed => return None,
            ct => {
                let mut v = vec![255u8; rgba_len];
                if ct == png::ColorType::Rgba {
                    v[..raw.len()].copy_from_slice(raw);
                } else {
                    for i in 0..px_n {
                        let d = &mut v[i * 4..i * 4 + 4];
                        match ct {
                            png::ColorType::Rgb if i * 3 + 2 < raw.len() => d[..3].copy_from_slice(&raw[i * 3..i * 3 + 3]),
                            png::ColorType::GrayscaleAlpha if i * 2 + 1 < raw.len() => (d[0], d[1], d[2], d[3]) = (raw[i * 2], raw[i * 2], raw[i * 2], raw[i * 2 + 1]),
                            png::ColorType::Grayscale if i < raw.len() => d[..3].fill(raw[i]),
                            _ => {}
                        }
                    }
                }
                v
            }
        };
        Some((info.width, info.height, rgba))
    };
    fn decode_jpeg_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> => {
        let mut dec = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(bytes));
        dec.decode_headers().ok()?;
        let (w, h) = dec.dimensions()?;
        let px_n = check_bounds(w as u32, h as u32)?;
        let raw = dec.decode().ok()?;
        let mut rgba = vec![255u8; px_n.checked_mul(4)?];
        match raw.len() / px_n {
            3 => {
                for i in 0..px_n {
                    rgba[i * 4..i * 4 + 3].copy_from_slice(&raw[i * 3..i * 3 + 3]);
                }
            }
            1 => {
                for i in 0..px_n {
                    rgba[i * 4..i * 4 + 3].fill(raw[i]);
                }
            }
            4 => rgba.copy_from_slice(&raw[..px_n * 4]),
            _ => return None,
        }
        let (w, h) = (w as u32, h as u32);
        if let Some(orient) = read_jpeg_exif_orientation(bytes)
            && orient != 1
        {
            return Some(apply_exif_orientation(w, h, &rgba, orient));
        }
        Some((w, h, rgba))
    };
    fn decode_webp_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> => {
        let mut dec = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let (w, h) = dec.dimensions();
        let px_n = check_bounds(w, h)?;
        let has_alpha = dec.has_alpha();
        let ch = if has_alpha { 4usize } else { 3usize };
        let mut raw = vec![0u8; px_n.checked_mul(ch)?];
        dec.read_image(&mut raw).ok()?;
        if has_alpha {
            Some((w, h, raw))
        } else {
            let mut rgba = vec![255u8; px_n.checked_mul(4)?];
            for i in 0..px_n {
                rgba[i * 4..i * 4 + 3].copy_from_slice(&raw[i * 3..i * 3 + 3]);
            }
            Some((w, h, rgba))
        }
    };
    pub fn crop_avatar_to_png(bytes: &[u8], zoom: f32, pan_x: f32, pan_y: f32, quarter_turns: i32, out_size: u32) -> Option<Vec<u8>> => {
        (zoom.is_finite() && pan_x.is_finite() && pan_y.is_finite()).then_some(())?;
        let (w, h, raw) = decode_avatar_rgba(bytes)?;
        let crop = compute_rotated_crop_box(w, h, zoom, pan_x, pan_y, quarter_turns)?;
        let (iw, ih) = (w as usize, h as usize);
        let encode_at = |od: usize| -> Option<Vec<u8>> {
            let mut dst = vec![0u8; od * od * 4];
            for dy in 0..od {
                let row = &mut dst[dy * od * 4..(dy + 1) * od * 4];
                resample_rotated_avatar_row(&raw, iw, ih, crop.turns, crop.x0, crop.y0, crop.side, od, dy, row);
            }
            encode_png(od as u32, od as u32, &dst, od * od * 2)
        };
        let target = out_size.clamp(64, 512) as usize;
        let out = encode_at(target)?;
        if out.len() <= 2 * 1024 * 1024 || target <= 256 {
            Some(out)
        } else {
            encode_at(256)
        }
    };
    pub fn rasterize_svg_to_png(svg_markup: &str, size: u32) -> Option<Vec<u8>> => {
        let dim = size.clamp(64, 512);
        let opt = resvg::usvg::Options::default();
        let resolvers = resvg::usvg::Resolvers::default();
        let tree = resvg::usvg::Tree::from_str(svg_markup, &opt, &resolvers).ok()?;
        let sz = tree.size();
        if sz.width() <= 0.0 || sz.height() <= 0.0 {
            return None;
        }
        let mut pixmap = tiny_skia::Pixmap::new(dim, dim)?;
        let tf = tiny_skia::Transform::from_scale(dim as f32 / sz.width(), dim as f32 / sz.height());
        resvg::render(&tree, tf, &mut pixmap.as_mut());
        let mut rgba = pixmap.take();
        unpremultiply_rgba_slice(&mut rgba);
        encode_png(dim, dim, &rgba, (dim as usize) * (dim as usize) * 2)
    };
    pub fn try_encode_qr_svg(payload: &str) -> Option<String> => {
        let mat = try_encode_qr_matrix(payload.as_bytes())?;
        let (n, mut out) = (mat.len(), String::with_capacity(mat.len() * mat.len() * 4 + 160));
        let _ = write!(out, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {t} {t}" shape-rendering="crispEdges"><path fill="currentColor" d=""#, t = n + 4);
        for (r, row) in mat.iter().enumerate() {
            let mut c = 0usize;
            while c < n {
                let s = c;
                while c < n && row[c] { c += 1; }
                if c > s { let _ = write!(out, "M{} {}h{w}v1h-{w}z", s + 2, r + 2, w = c - s); } else { c += 1; }
            }
        }
        out.push_str(r#""/></svg>"#);
        Some(out)
    };
    pub fn encode_qr_svg(payload: &str) -> String => try_encode_qr_svg(payload).unwrap_or_default();
    pub fn try_encode_qr_matrix(data: &[u8]) -> Option<Vec<Vec<bool>>> => {
        const DCW: [usize; 9] = [19, 34, 55, 80, 108, 136, 156, 194, 232];
        const ECW: [usize; 9] = [7, 10, 15, 20, 26, 18, 20, 24, 30];
        const VBITS: [u32; 3] = [0x07C94, 0x085BC, 0x09A99];
        let vi = DCW.iter().position(|&d| Some(d) >= data.len().checked_add(2))?;
        let (size, data_cw, ec_cw, blocks) = (21 + vi * 4, DCW[vi], ECW[vi], 1 + usize::from(vi >= 5));
        let align: Vec<usize> = match vi {
            0 => vec![],
            1..=5 => vec![6, 14 + vi * 4],
            _ => vec![6, 22 + (vi - 6) * 2, 38 + (vi - 6) * 4],
        };
        let raw = [&[data.len() as u8], data, &[0u8]].concat();
        let mut cws: Vec<u8> = (0..raw.len()).map(|i| [0x40, raw[i.saturating_sub(1)] << 4][(i > 0) as usize] | (raw[i] >> 4)).collect();
        cws.extend((0..data_cw.saturating_sub(cws.len())).map(|i| [0xEC, 0x11][i & 1]));
        let bl = data_cw / blocks;
        let d_blks: Vec<&[u8]> = (0..blocks).map(|b| &cws[b * bl..(b + 1) * bl]).collect();
        let ec_blks: Vec<Vec<u8>> = d_blks.iter().map(|s| qr_rs_rem(s, ec_cw)).collect();
        let mut fcw = Vec::with_capacity(data_cw + ec_cw * blocks);
        for i in 0..bl { fcw.extend(d_blks.iter().map(|b| b[i])); }
        for i in 0..ec_cw { fcw.extend(ec_blks.iter().map(|b| b[i])); }
        let (mut grid, mut res, s7) = (vec![vec![false; size]; size], vec![vec![false; size]; size], (size - 7) as isize);
        let set_f = |g: &mut [Vec<bool>], rs: &mut [Vec<bool>], r: usize, c: usize, d: bool| (g[r][c], rs[r][c]) = (d, true);
        for (fr, fc) in [(0, 0), (0, s7), (s7, 0)] {
            for idx in 0..81isize {
                let (dr, dc) = (idx / 9 - 1, idx % 9 - 1);
                let (r, c) = (fr + dr, fc + dc);
                if (0..size as isize).contains(&r) && (0..size as isize).contains(&c) {
                    let d = (0..=6).contains(&dr) && (0..=6).contains(&dc) && (matches!(dr, 0 | 6) || matches!(dc, 0 | 6) || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                    set_f(&mut grid, &mut res, r as usize, c as usize, d);
                }
            }
        }
        for &ar in &align {
            for &ac in &align {
                if !((ar <= 8 && ac <= 8) || (ar <= 8 && ac >= size - 8) || (ar >= size - 8 && ac <= 8)) {
                    for idx in 0..25isize {
                        let (dr, dc) = (idx / 5 - 2, idx % 5 - 2);
                        set_f(&mut grid, &mut res, (ar as isize + dr) as usize, (ac as isize + dc) as usize, dr.abs().max(dc.abs()) != 1);
                    }
                }
            }
        }
        for i in 8..(size - 8) {
            if !res[6][i] { set_f(&mut grid, &mut res, 6, i, i & 1 == 0); }
            if !res[i][6] { set_f(&mut grid, &mut res, i, 6, i & 1 == 0); }
        }
        set_f(&mut grid, &mut res, size - 8, 8, true);
        for i in (0..9).filter(|&i| i != 6) { (res[i][8], res[8][i]) = (true, true); }
        for i in 0..8 { (res[8][size - 1 - i], res[size - 1 - i][8]) = (true, true); }
        if vi >= 6 {
            for i in 0..18 {
                let (d, a, b) = (((VBITS[vi - 6] >> i) & 1) != 0, i / 3, size - 11 + i % 3);
                set_f(&mut grid, &mut res, a, b, d);
                set_f(&mut grid, &mut res, b, a, d);
            }
        }
        let (mut bi, tot_b, mut col, mut up) = (0usize, fcw.len() * 8, size as isize - 1, true);
        while col > 0 {
            col -= isize::from(col == 6);
            for step in 0..size {
                let r = [step, size - 1 - step][up as usize];
                for dx in 0..2 {
                    let c = (col - dx) as usize;
                    if !res[r][c] {
                        let bit = bi < tot_b && ((fcw[bi / 8] >> (7 - (bi & 7))) & 1) != 0;
                        bi += 1;
                        grid[r][c] = bit ^ (r + c).is_multiple_of(2);
                    }
                }
            }
            (up, col) = (!up, col - 2);
        }
        const TLR: [usize; 15] = [8, 8, 8, 8, 8, 8, 8, 8, 7, 5, 4, 3, 2, 1, 0];
        const TLC: [usize; 15] = [0, 1, 2, 3, 4, 5, 7, 8, 8, 8, 8, 8, 8, 8, 8];
        let fb = |i: usize| ((0x77C4u16 >> i) & 1) != 0;
        for i in 0..15 { grid[TLR[i]][TLC[i]] = fb(14 - i); }
        for i in 0..7 { grid[size - 1 - i][8] = fb(14 - i); }
        for i in 0..8 { grid[8][size - 8 + i] = fb(7 - i); }
        Some(grid)
    };
    pub fn encode_qr_matrix(data: &[u8]) -> Vec<Vec<bool>> => try_encode_qr_matrix(data).unwrap_or_default();
    fn qr_gf_mul(a: u8, b: u8) -> u8 => (0..8).fold((0u8, a, b), |(r, a, b), _| (r ^ (a * (b & 1)), (a << 1) ^ (0x1D * (a >> 7)), b >> 1)).0;
    fn qr_rs_rem(data: &[u8], ec_len: usize) -> Vec<u8> => {
        let (mut poly, mut root, mut rem) = (vec![1u8], 1u8, vec![0u8; ec_len]);
        for _ in 0..ec_len {
            let mut next = vec![0u8; poly.len() + 1];
            for (i, &c) in poly.iter().enumerate() {
                next[i] ^= c;
                next[i + 1] ^= qr_gf_mul(c, root);
            }
            (poly, root) = (next, qr_gf_mul(root, 2));
        }
        for &byte in data {
            let f = byte ^ rem[0];
            rem.rotate_left(1);
            rem[ec_len - 1] = 0;
            for (s, &g) in rem.iter_mut().zip(poly.iter().skip(1)) { *s ^= qr_gf_mul(g, f); }
        }
        rem
    };
}

pub fn detect_mime_from_magic_bytes(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" {
        return match &bytes[8..12] {
            b"WEBP" => Some("image/webp"),
            b"WAVE" => Some("audio/wav"),
            b"AVI " => Some("video/x-msvideo"),
            _ => None,
        };
    }
    if bytes.len() >= 18
        && bytes[0] == b'B'
        && bytes[1] == b'M'
        && matches!(
            u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]),
            12 | 40 | 52 | 56 | 64 | 108 | 124
        )
    {
        return Some("image/bmp");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        return match brand {
            b"heic" | b"heix" | b"hevc" | b"hevx" => Some("image/heic"),
            b"mif1" | b"msf1" | b"heif" => Some("image/heif"),
            b"avif" | b"avis" => Some("image/avif"),
            b"qt  " => Some("video/quicktime"),
            b"M4A " | b"M4B " => Some("audio/mp4"),
            b"3g2a" | b"3g2b" | b"3g2c" => Some("video/3gpp2"),
            b"isom" | b"iso2" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"mp71" | b"M4V "
            | b"M4VH" | b"M4VP" | b"f4v " | b"avc1" | b"hev1" | b"hvc1" | b"dash" | b"msdh"
            | b"msix" | b"3gp4" | b"3gp5" | b"3gp6" => Some("video/mp4"),
            _ => None,
        };
    }
    if bytes.len() >= 4 && bytes.starts_with(b"FLV\x01") {
        return Some("video/x-flv");
    }
    if bytes.len() >= 16
        && bytes.starts_with(&[
            0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62,
            0xCE, 0x6C,
        ])
    {
        return Some("video/x-ms-wmv");
    }
    if bytes.len() >= 4 && bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        let head = &bytes[..bytes.len().min(64)];
        if head.windows(4).any(|w| w == b"webm") {
            return Some("video/webm");
        }
        return Some("video/x-matroska");
    }
    if bytes.len() >= 5 && bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.len() >= 4 && bytes.starts_with(b"OggS") {
        return Some("audio/ogg");
    }
    if bytes.len() >= 4 && bytes.starts_with(b"fLaC") {
        return Some("audio/flac");
    }
    if bytes.len() >= 3 && bytes.starts_with(b"ID3") {
        return Some("audio/mpeg");
    }
    if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        return Some("application/gzip");
    }
    if bytes.len() >= 4
        && (bytes.starts_with(&[b'P', b'K', 0x03, 0x04])
            || bytes.starts_with(&[b'P', b'K', 0x05, 0x06]))
    {
        return Some("application/zip");
    }
    None
}

pub fn mime_for_extension(ext_raw: &str) -> Option<&'static str> {
    let ext = ext_raw.trim().trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "tif" | "tiff" => Some("image/tiff"),
        "heic" => Some("image/heic"),
        "heif" => Some("image/heif"),
        "avif" => Some("image/avif"),
        "svg" => Some("image/svg+xml"),
        "ico" => Some("image/x-icon"),
        "psd" => Some("image/vnd.adobe.photoshop"),
        "mp4" | "m4v" => Some("video/mp4"),
        "mov" => Some("video/quicktime"),
        "webm" => Some("video/webm"),
        "mkv" => Some("video/x-matroska"),
        "avi" => Some("video/x-msvideo"),
        "wmv" => Some("video/x-ms-wmv"),
        "mpg" | "mpeg" => Some("video/mpeg"),
        "flv" => Some("video/x-flv"),
        "3gp" => Some("video/3gpp"),
        "3g2" => Some("video/3gpp2"),
        "mts" | "m2ts" => Some("video/mp2t"),
        "ogv" => Some("video/ogg"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "m4a" | "m4r" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "flac" => Some("audio/flac"),
        "wma" => Some("audio/x-ms-wma"),
        "aiff" | "aif" => Some("audio/aiff"),
        "amr" => Some("audio/amr"),
        "pdf" => Some("application/pdf"),
        "rtf" => Some("application/rtf"),
        "epub" => Some("application/epub+zip"),
        "doc" => Some("application/msword"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xls" => Some("application/vnd.ms-excel"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "ppt" => Some("application/vnd.ms-powerpoint"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "md" | "markdown" | "mkd" | "mkdown" => Some("text/markdown"),
        "csv" => Some("text/csv"),
        "tsv" => Some("text/tab-separated-values"),
        "html" | "htm" | "xhtml" => Some("text/html"),
        "css" | "scss" | "sass" | "less" => Some("text/css"),
        "xml" | "xsl" | "plist" | "rss" => Some("application/xml"),
        "json" | "jsonc" | "json5" | "jsonl" | "ndjson" => Some("application/json"),
        "yaml" | "yml" => Some("application/yaml"),
        "toml" => Some("application/toml"),
        "js" | "jsx" | "mjs" | "cjs" => Some("text/javascript"),
        "ts" | "tsx" => Some("text/typescript"),
        "sql" => Some("application/sql"),
        "sh" | "bash" | "zsh" | "fish" | "ps1" => Some("application/x-sh"),
        "zip" => Some("application/zip"),
        "gz" | "tgz" => Some("application/gzip"),
        "tar" => Some("application/x-tar"),
        "7z" => Some("application/x-7z-compressed"),
        "rar" => Some("application/vnd.rar"),
        "bz2" => Some("application/x-bzip2"),
        "xz" => Some("application/x-xz"),
        "zst" => Some("application/zstd"),
        "dmg" => Some("application/x-apple-diskimage"),
        "apk" => Some("application/vnd.android.package-archive"),
        "txt" | "log" | "diff" | "patch" | "ini" | "cfg" | "conf" | "env" | "rs" | "go" | "py"
        | "dart" | "java" | "kt" | "kts" | "swift" | "c" | "cc" | "cpp" | "h" | "hpp" | "cs"
        | "rb" | "php" | "lua" | "r" | "scala" | "zig" | "vue" | "svelte" | "astro" | "proto"
        | "graphql" | "gql" | "prisma" => Some("text/plain"),
        _ => None,
    }
}

pub fn extension_for_mime(mime: &str) -> Option<&'static str> {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match m.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/heic" => Some("heic"),
        "image/heif" => Some("heif"),
        "image/avif" => Some("avif"),
        "video/mp4" => Some("mp4"),
        "video/quicktime" => Some("mov"),
        "video/webm" => Some("webm"),
        "video/x-matroska" => Some("mkv"),
        "video/x-msvideo" => Some("avi"),
        "video/x-ms-wmv" => Some("wmv"),
        "video/mpeg" => Some("mpg"),
        "video/x-flv" => Some("flv"),
        "video/3gpp" => Some("3gp"),
        "video/3gpp2" => Some("3g2"),
        "video/mp2t" => Some("mts"),
        "video/ogg" => Some("ogv"),
        "audio/mpeg" => Some("mp3"),
        "audio/wav" => Some("wav"),
        "audio/mp4" => Some("m4a"),
        "audio/ogg" => Some("ogg"),
        "audio/flac" => Some("flac"),
        "application/pdf" => Some("pdf"),
        "application/zip" => Some("zip"),
        "application/gzip" => Some("gz"),
        "application/json" => Some("json"),
        "text/markdown" => Some("md"),
        "text/plain" => Some("txt"),
        _ => None,
    }
}

fn is_valid_upload_mime(mime: &str) -> bool {
    let tok = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    mime.len() <= 128
        && mime
            .split_once('/')
            .is_some_and(|(k, s)| !s.contains('/') && tok(k) && tok(s))
}

pub fn normalize_upload_mime(declared: &str, filename: &str, bytes: &[u8]) -> String {
    let decl_raw = declared
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let decl = match decl_raw.as_str() {
        "image/jpg" | "image/pjpeg" => "image/jpeg".to_string(),
        "video/x-m4v" => "video/mp4".to_string(),
        "audio/x-m4a" => "audio/mp4".to_string(),
        "audio/x-wav" => "audio/wav".to_string(),
        "audio/mp3" => "audio/mpeg".to_string(),
        "application/x-zip-compressed" => "application/zip".to_string(),
        _ => decl_raw,
    };
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let by_ext = mime_for_extension(&ext);
    let sniffed = detect_mime_from_magic_bytes(bytes);

    // Keep Office OOXML/EPUB/APK ZIP-based containers typed by extension instead of generic zip.
    if sniffed == Some("application/zip")
        && let Some(ext_m) = by_ext
    {
        return ext_m.to_string();
    }
    // Preserve `.ogv` video extension when OggS magic header is detected.
    if sniffed == Some("audio/ogg") && by_ext == Some("video/ogg") {
        return "video/ogg".to_string();
    }
    if let Some(m) = sniffed {
        return m.to_string();
    }
    if !decl.is_empty()
        && decl != "application/octet-stream"
        && decl != "binary/octet-stream"
        && is_valid_upload_mime(&decl)
    {
        return decl;
    }
    if let Some(m) = by_ext {
        return m.to_string();
    }
    "application/octet-stream".to_string()
}

/// Default Retina preview bounding dimension matching 3x mobile (`300x240pt` hero)
/// and 2x desktop (`360x270pt` hero) chat cards (same target as backend thumbnails).
pub const RETINA_PREVIEW_MAX_DIM: u32 = 960;

/// Compute aspect-aware Retina thumbnail dimensions that never upscale.
///
/// For normal photos, fits inside `max_dim x max_dim`. For Retina previews (`max_dim >= 560`)
/// of tall/wide screenshots (e.g. iPhone 9:19.5 or 1:4 long screenshots), preserves a short-side
/// floor of `max_dim / 2` (capped at `max_dim * 2` on the long edge) so UI text stays sharp
/// inside `Cover`-cropped chat preview frames.
pub fn compute_retina_thumbnail_dims(w: u32, h: u32, max_dim: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (w.max(1), h.max(1));
    }
    let target_long = max_dim.clamp(64, 2160);
    let longer = w.max(h);
    if longer <= target_long {
        return (w, h);
    }
    let mut scale = target_long as f64 / longer as f64;
    if target_long >= 560 {
        let shorter = w.min(h);
        let short_floor = (target_long / 2).min(shorter);
        if (shorter as f64 * scale) < short_floor as f64 {
            let long_cap = target_long.saturating_mul(2).min(longer);
            let boosted = short_floor as f64 / shorter as f64;
            let max_scale = long_cap as f64 / longer as f64;
            scale = boosted.min(max_scale).min(1.0);
        }
    }
    let tw = ((w as f64 * scale).round() as u32).clamp(1, w);
    let th = ((h as f64 * scale).round() as u32).clamp(1, h);
    (tw, th)
}

/// Reads EXIF Orientation tag (`0x0112`) from a JPEG APP1 segment (returns `1..=8`).
pub(crate) fn read_jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 12 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if matches!(marker, 0xD0..=0xD8 | 0x01) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        let seg = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;
        if marker == 0xE1 && seg.len() >= 14 && &seg[..6] == b"Exif\0\0" {
            let tiff = &seg[6..];
            let le = match &tiff[..2] {
                b"II" => true,
                b"MM" => false,
                _ => return None,
            };
            let r16 = |o: usize| -> Option<u16> {
                let b = tiff.get(o..o + 2)?;
                Some(if le {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                })
            };
            let r32 = |o: usize| -> Option<u32> {
                let b = tiff.get(o..o + 4)?;
                Some(if le {
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
                } else {
                    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
                })
            };
            if r16(2)? != 42 {
                return None;
            }
            let ifd0 = r32(4)? as usize;
            let count = r16(ifd0)? as usize;
            for i in 0..count.min(128) {
                let entry = ifd0.checked_add(2)?.checked_add(i * 12)?;
                if r16(entry)? == 0x0112 {
                    let val = r16(entry + 8)?;
                    return (1..=8).contains(&val).then_some(val);
                }
            }
            return None;
        }
    }
    None
}

fn apply_exif_orientation(w: u32, h: u32, rgba: &[u8], orient: u16) -> (u32, u32, Vec<u8>) {
    let (uw, uh) = (w as usize, h as usize);
    let (dw, dh) = if matches!(orient, 5..=8) {
        (uh, uw)
    } else {
        (uw, uh)
    };
    let mut out = vec![0u8; dw * dh * 4];
    for sy in 0..uh {
        for sx in 0..uw {
            let (dx, dy) = match orient {
                2 => (uw - 1 - sx, sy),
                3 => (uw - 1 - sx, uh - 1 - sy),
                4 => (sx, uh - 1 - sy),
                5 => (sy, sx),
                6 => (uh - 1 - sy, sx),
                7 => (uh - 1 - sy, uw - 1 - sx),
                8 => (sy, uw - 1 - sx),
                _ => (sx, sy),
            };
            let si = (sy * uw + sx) * 4;
            let di = (dy * dw + dx) * 4;
            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
        }
    }
    (dw as u32, dh as u32, out)
}

/// Exact premultiplied-alpha box/area-average downscaler (O(W*H), zero aliasing/jaggies).
pub(crate) fn downscale_rgba_area(src: &[u8], sw: u32, sh: u32, tw: u32, th: u32) -> Vec<u8> {
    let (sw_u, sh_u, tw_u, th_u) = (sw as usize, sh as usize, tw as usize, th as usize);
    let mut out = vec![0u8; tw_u * th_u * 4];
    let scale_x = sw as f64 / tw as f64;
    let scale_y = sh as f64 / th as f64;
    for dy in 0..th_u {
        let sy0 = dy as f64 * scale_y;
        let sy1 = ((dy + 1) as f64 * scale_y).min(sh as f64);
        let y_start = sy0.floor() as usize;
        let y_end = (sy1.ceil() as usize).min(sh_u);
        for dx in 0..tw_u {
            let sx0 = dx as f64 * scale_x;
            let sx1 = ((dx + 1) as f64 * scale_x).min(sw as f64);
            let x_start = sx0.floor() as usize;
            let x_end = (sx1.ceil() as usize).min(sw_u);
            let (mut r_sum, mut g_sum, mut b_sum, mut a_sum, mut w_sum) =
                (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
            for sy in y_start..y_end {
                let wy = ((sy + 1) as f64).min(sy1) - (sy as f64).max(sy0);
                if wy <= 0.0 {
                    continue;
                }
                let row_off = sy * sw_u;
                for sx in x_start..x_end {
                    let wx = ((sx + 1) as f64).min(sx1) - (sx as f64).max(sx0);
                    let wt = wx * wy;
                    if wt <= 0.0 {
                        continue;
                    }
                    let si = (row_off + sx) * 4;
                    let a = src[si + 3] as f64 / 255.0;
                    let aw = wt * a;
                    r_sum += src[si] as f64 * aw;
                    g_sum += src[si + 1] as f64 * aw;
                    b_sum += src[si + 2] as f64 * aw;
                    a_sum += aw;
                    w_sum += wt;
                }
            }
            let di = (dy * tw_u + dx) * 4;
            if w_sum > 0.0 && a_sum > 1e-6 {
                out[di] = (r_sum / a_sum).clamp(0.0, 255.0).round() as u8;
                out[di + 1] = (g_sum / a_sum).clamp(0.0, 255.0).round() as u8;
                out[di + 2] = (b_sum / a_sum).clamp(0.0, 255.0).round() as u8;
                out[di + 3] = ((a_sum / w_sum) * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    out
}

pub fn make_thumbnail_data_uri(mime: &str, bytes: &[u8], max_dim: u32) -> Option<String> {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        m.as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
    ) {
        return None;
    }
    if bytes.is_empty() {
        return None;
    }
    // Passthrough already-compact images directly without lossy/CPU re-encoding
    // (OS native image decoders honor EXIF orientation and preserve 100% Retina sharpness).
    if bytes.len() <= 1_536 * 1024 {
        return Some(bytes_to_data_uri(&m, bytes));
    }
    let (w, h, rgba) = decode_avatar_rgba(bytes)?;
    let (tw, th) = compute_retina_thumbnail_dims(w, h, max_dim);
    if tw >= w && th >= h {
        return Some(bytes_to_data_uri(&m, bytes));
    }
    let out = downscale_rgba_area(&rgba, w, h, tw, th);
    rgba_to_png_data_uri(tw, th, &out)
}

/// Self-contained Pure Rust Baseline DCT JPEG encoder (4:4:4 YCbCr, ISO/IEC 10918-1 Annex K).
/// Used as a single-pass compact JPEG fallback on Windows, Linux, and Web so Standard-mode
/// compression and rotated JPEGs never bloat into multi-megabyte PNGs.
pub(crate) fn encode_jpeg_baseline(
    w: u32,
    h: u32,
    rgba: &[u8],
    quality_f32: f32,
) -> Option<Vec<u8>> {
    let (uw, uh) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?);
    if uw == 0 || uh == 0 || uw > 65535 || uh > 65535 {
        return None;
    }
    if rgba.len() < uw.checked_mul(uh)?.checked_mul(4)? {
        return None;
    }
    let q = (quality_f32.clamp(0.45, 0.96) * 100.0).round() as i32;
    let scale = if q < 50 { 5000 / q } else { 200 - q * 2 };

    #[rustfmt::skip]
    const BASE_QY: [u8; 64] = [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55,
        14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
        18, 22, 37, 56, 68,109,103, 77, 24, 35, 55, 64, 81,104,113, 92,
        49, 64, 78, 87,103,121,120,101, 72, 92, 95, 98,112,100,103, 99,
    ];
    #[rustfmt::skip]
    const BASE_QC: [u8; 64] = [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99,
        24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ];
    #[rustfmt::skip]
    const ZIGZAG: [usize; 64] = [
         0,  1,  8, 16,  9,  2,  3, 10, 17, 24, 32, 25, 18, 11,  4,  5,
        12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13,  6,  7, 14, 21, 28,
        35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
        58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
    ];
    const STD_DC_Y_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    const STD_DC_Y_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const STD_DC_C_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
    const STD_DC_C_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const STD_AC_Y_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
    #[rustfmt::skip]
    const STD_AC_Y_VALS: [u8; 162] = [
        0x01,0x02,0x03,0x00,0x04,0x11,0x05,0x12,0x21,0x31,0x41,0x06,0x13,0x51,0x61,0x07,
        0x22,0x71,0x14,0x32,0x81,0x91,0xa1,0x08,0x23,0x42,0xb1,0xc1,0x15,0x52,0xd1,0xf0,
        0x24,0x33,0x62,0x72,0x82,0x09,0x0a,0x16,0x17,0x18,0x19,0x1a,0x25,0x26,0x27,0x28,
        0x29,0x2a,0x34,0x35,0x36,0x37,0x38,0x39,0x3a,0x43,0x44,0x45,0x46,0x47,0x48,0x49,
        0x4a,0x53,0x54,0x55,0x56,0x57,0x58,0x59,0x5a,0x63,0x64,0x65,0x66,0x67,0x68,0x69,
        0x6a,0x73,0x74,0x75,0x76,0x77,0x78,0x79,0x7a,0x83,0x84,0x85,0x86,0x87,0x88,0x89,
        0x8a,0x92,0x93,0x94,0x95,0x96,0x97,0x98,0x99,0x9a,0xa2,0xa3,0xa4,0xa5,0xa6,0xa7,
        0xa8,0xa9,0xaa,0xb2,0xb3,0xb4,0xb5,0xb6,0xb7,0xb8,0xb9,0xba,0xc2,0xc3,0xc4,0xc5,
        0xc6,0xc7,0xc8,0xc9,0xca,0xd2,0xd3,0xd4,0xd5,0xd6,0xd7,0xd8,0xd9,0xda,0xe1,0xe2,
        0xe3,0xe4,0xe5,0xe6,0xe7,0xe8,0xe9,0xea,0xf1,0xf2,0xf3,0xf4,0xf5,0xf6,0xf7,0xf8,
        0xf9,0xfa,
    ];
    const STD_AC_C_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
    #[rustfmt::skip]
    const STD_AC_C_VALS: [u8; 162] = [
        0x00,0x01,0x02,0x03,0x11,0x04,0x05,0x21,0x31,0x06,0x12,0x41,0x51,0x07,0x61,0x71,
        0x13,0x22,0x32,0x81,0x08,0x14,0x42,0x91,0xa1,0xb1,0xc1,0x09,0x23,0x33,0x52,0xf0,
        0x15,0x62,0x72,0xd1,0x0a,0x16,0x24,0x34,0xe1,0x25,0xf1,0x17,0x18,0x19,0x1a,0x26,
        0x27,0x28,0x29,0x2a,0x35,0x36,0x37,0x38,0x39,0x3a,0x43,0x44,0x45,0x46,0x47,0x48,
        0x49,0x4a,0x53,0x54,0x55,0x56,0x57,0x58,0x59,0x5a,0x63,0x64,0x65,0x66,0x67,0x68,
        0x69,0x6a,0x73,0x74,0x75,0x76,0x77,0x78,0x79,0x7a,0x82,0x83,0x84,0x85,0x86,0x87,
        0x88,0x89,0x8a,0x92,0x93,0x94,0x95,0x96,0x97,0x98,0x99,0x9a,0xa2,0xa3,0xa4,0xa5,
        0xa6,0xa7,0xa8,0xa9,0xaa,0xb2,0xb3,0xb4,0xb5,0xb6,0xb7,0xb8,0xb9,0xba,0xc2,0xc3,
        0xc4,0xc5,0xc6,0xc7,0xc8,0xc9,0xca,0xd2,0xd3,0xd4,0xd5,0xd6,0xd7,0xd8,0xd9,0xda,
        0xe2,0xe3,0xe4,0xe5,0xe6,0xe7,0xe8,0xe9,0xea,0xf2,0xf3,0xf4,0xf5,0xf6,0xf7,0xf8,
        0xf9,0xfa,
    ];

    fn build_huff(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
        let mut tbl = [(0u16, 0u8); 256];
        let mut code: u16 = 0;
        let mut idx = 0usize;
        for len in 1..=16u8 {
            for _ in 0..bits[(len - 1) as usize] {
                if idx < vals.len() {
                    tbl[vals[idx] as usize] = (code, len);
                    idx += 1;
                }
                code = code.wrapping_add(1);
            }
            code <<= 1;
        }
        tbl
    }

    let mut qy = [1u8; 64];
    let mut qc = [1u8; 64];
    for i in 0..64 {
        qy[i] = ((i32::from(BASE_QY[i]) * scale + 50) / 100).clamp(1, 255) as u8;
        qc[i] = ((i32::from(BASE_QC[i]) * scale + 50) / 100).clamp(1, 255) as u8;
    }
    let dc_y = build_huff(&STD_DC_Y_BITS, &STD_DC_Y_VALS);
    let dc_c = build_huff(&STD_DC_C_BITS, &STD_DC_C_VALS);
    let ac_y = build_huff(&STD_AC_Y_BITS, &STD_AC_Y_VALS);
    let ac_c = build_huff(&STD_AC_C_BITS, &STD_AC_C_VALS);

    // Precompute cosine table for exact 2D separable 8x8 FDCT
    let mut cos_tbl = [[0.0_f32; 8]; 8];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        let alpha = if u == 0 {
            std::f32::consts::FRAC_1_SQRT_2 * 0.5
        } else {
            0.5
        };
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = alpha * (((2 * x + 1) * u) as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }

    struct BitWriter {
        buf: Vec<u8>,
        acc: u32,
        bits: u8,
    }
    impl BitWriter {
        #[inline]
        fn put_bits(&mut self, code: u16, len: u8) {
            self.acc = (self.acc << len) | u32::from(code);
            self.bits += len;
            while self.bits >= 8 {
                self.bits -= 8;
                let b = ((self.acc >> self.bits) & 0xFF) as u8;
                self.buf.push(b);
                if b == 0xFF {
                    self.buf.push(0x00);
                }
            }
        }
        #[inline]
        fn flush(&mut self) {
            if self.bits > 0 {
                let pad = 8 - self.bits;
                self.put_bits((1u16 << pad) - 1, pad);
            }
        }
    }

    let mut bw = BitWriter {
        buf: Vec::with_capacity((uw * uh / 4).max(4096)),
        acc: 0,
        bits: 0,
    };
    // SOI + APP0 (JFIF 1.1)
    bw.buf.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00,
    ]);
    // DQT (Y=0, C=1)
    for (tid, qt) in [(0u8, &qy), (1u8, &qc)] {
        bw.buf.extend_from_slice(&[0xFF, 0xDB, 0x00, 67, tid]);
        for &z in &ZIGZAG {
            bw.buf.push(qt[z]);
        }
    }
    // SOF0 (Baseline DCT, 3 components, 4:4:4 sampling)
    bw.buf.extend_from_slice(&[
        0xFF,
        0xC0,
        0x00,
        17,
        8,
        (uh >> 8) as u8,
        uh as u8,
        (uw >> 8) as u8,
        uw as u8,
        3,
        1,
        0x11,
        0,
        2,
        0x11,
        1,
        3,
        0x11,
        1,
    ]);
    // DHT (DC Y, AC Y, DC C, AC C)
    let write_dht = |buf: &mut Vec<u8>, tc_th: u8, bits: &[u8; 16], vals: &[u8]| {
        let len = (2 + 1 + 16 + vals.len()) as u16;
        buf.extend_from_slice(&[0xFF, 0xC4, (len >> 8) as u8, len as u8, tc_th]);
        buf.extend_from_slice(bits);
        buf.extend_from_slice(vals);
    };
    write_dht(&mut bw.buf, 0x00, &STD_DC_Y_BITS, &STD_DC_Y_VALS);
    write_dht(&mut bw.buf, 0x10, &STD_AC_Y_BITS, &STD_AC_Y_VALS);
    write_dht(&mut bw.buf, 0x01, &STD_DC_C_BITS, &STD_DC_C_VALS);
    write_dht(&mut bw.buf, 0x11, &STD_AC_C_BITS, &STD_AC_C_VALS);
    // SOS
    bw.buf.extend_from_slice(&[
        0xFF, 0xDA, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0x00, 0x3F, 0x00,
    ]);

    #[inline]
    fn vli(val: i32) -> (u8, u16) {
        if val == 0 {
            return (0, 0);
        }
        let abs = val.unsigned_abs();
        let cat = (32 - abs.leading_zeros()) as u8;
        let bits = if val > 0 {
            val as u16
        } else {
            ((val - 1) & ((1 << cat) - 1)) as u16
        };
        (cat, bits)
    }

    let encode_block = |bw: &mut BitWriter,
                        block: &[f32; 64],
                        qt: &[u8; 64],
                        dc_tbl: &[(u16, u8); 256],
                        ac_tbl: &[(u16, u8); 256],
                        prev_dc: &mut i32| {
        let mut tmp = [0.0_f32; 64];
        for r in 0..8 {
            let row = r * 8;
            for u in 0..8 {
                let mut sum = 0.0_f32;
                for x in 0..8 {
                    sum += block[row + x] * cos_tbl[u][x];
                }
                tmp[row + u] = sum;
            }
        }
        let mut zz = [0i32; 64];
        for (zi, &pos) in ZIGZAG.iter().enumerate() {
            let v = pos / 8;
            let u = pos % 8;
            let mut sum = 0.0_f32;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * cos_tbl[v][y];
            }
            let qv = f32::from(qt[pos]);
            zz[zi] = (sum / qv).round() as i32;
        }
        let diff = zz[0] - *prev_dc;
        *prev_dc = zz[0];
        let (dc_cat, dc_bits) = vli(diff);
        let (hc, hl) = dc_tbl[dc_cat as usize];
        bw.put_bits(hc, hl);
        if dc_cat > 0 {
            bw.put_bits(dc_bits, dc_cat);
        }
        let mut last_nz = 63usize;
        while last_nz > 0 && zz[last_nz] == 0 {
            last_nz -= 1;
        }
        if last_nz == 0 {
            let (eob_c, eob_l) = ac_tbl[0x00];
            bw.put_bits(eob_c, eob_l);
            return;
        }
        let mut zeros = 0u8;
        for &val in &zz[1..=last_nz] {
            if val == 0 {
                zeros += 1;
                if zeros == 16 {
                    let (zrl_c, zrl_l) = ac_tbl[0xF0];
                    bw.put_bits(zrl_c, zrl_l);
                    zeros = 0;
                }
            } else {
                let (cat, bits) = vli(val);
                let sym = ((zeros << 4) | cat) as usize;
                let (hc, hl) = ac_tbl[sym];
                bw.put_bits(hc, hl);
                bw.put_bits(bits, cat);
                zeros = 0;
            }
        }
        if last_nz < 63 {
            let (eob_c, eob_l) = ac_tbl[0x00];
            bw.put_bits(eob_c, eob_l);
        }
    };

    let (mut prev_y, mut prev_cb, mut prev_cr) = (0i32, 0i32, 0i32);
    let (mut by, mut bcb, mut bcr) = ([0.0_f32; 64], [0.0_f32; 64], [0.0_f32; 64]);

    let mcu_rows = uh.div_ceil(8);
    let mcu_cols = uw.div_ceil(8);
    for my in 0..mcu_rows {
        for mx in 0..mcu_cols {
            for dy in 0..8 {
                let sy = (my * 8 + dy).min(uh - 1);
                let row_off = sy * uw;
                for dx in 0..8 {
                    let sx = (mx * 8 + dx).min(uw - 1);
                    let pi = (row_off + sx) * 4;
                    let a = f32::from(rgba[pi + 3]) / 255.0;
                    let inv = 255.0 * (1.0 - a);
                    let r = f32::from(rgba[pi]) * a + inv;
                    let g = f32::from(rgba[pi + 1]) * a + inv;
                    let b = f32::from(rgba[pi + 2]) * a + inv;
                    let bi = dy * 8 + dx;
                    by[bi] = (0.299 * r + 0.587 * g + 0.114 * b) - 128.0;
                    bcb[bi] = -0.168736 * r - 0.331264 * g + 0.5 * b;
                    bcr[bi] = 0.5 * r - 0.418688 * g - 0.081312 * b;
                }
            }
            encode_block(&mut bw, &by, &qy, &dc_y, &ac_y, &mut prev_y);
            encode_block(&mut bw, &bcb, &qc, &dc_c, &ac_c, &mut prev_cb);
            encode_block(&mut bw, &bcr, &qc, &dc_c, &ac_c, &mut prev_cr);
        }
    }

    bw.flush();
    bw.buf.extend_from_slice(&[0xFF, 0xD9]); // EOI
    Some(bw.buf)
}

/// Applies optional clockwise 90° quarter-turns (`0..=3`), optional area downscaling, and
/// single-pass JPEG (`jpeg_quality = Some(...)`) or lossless PNG (`None`) encoding in Pure Rust
/// (PNG/JPEG/WebP, honoring source JPEG EXIF orientation).
///
/// - Skips animated GIFs so animation frames remain intact.
/// - When `quarter_turns_cw % 4 == 0` and no size savings are achieved, returns `None` so
///   callers keep the original encoded file untouched.
pub fn transform_staged_image_bytes(
    bytes: &[u8],
    name: &str,
    mime: &str,
    max_dim: Option<u32>,
    quarter_turns_cw: u8,
    jpeg_quality: Option<f32>,
) -> Option<(String, String, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let low_name = name.trim().to_ascii_lowercase();
    if m == "image/gif" || low_name.ends_with(".gif") {
        return None;
    }
    let turns = quarter_turns_cw % 4;
    if turns == 0 && max_dim.is_none() && jpeg_quality.is_none() {
        return None;
    }
    let (mut w, mut h, mut rgba) = decode_avatar_rgba(bytes)?;
    if turns != 0 {
        // EXIF orientations: 6 = 90° CW, 3 = 180°, 8 = 270° CW
        let orient = match turns {
            1 => 6,
            2 => 3,
            3 => 8,
            _ => 1,
        };
        let (rw, rh, rot_rgba) = apply_exif_orientation(w, h, &rgba, orient);
        w = rw;
        h = rh;
        rgba = rot_rgba;
    }
    let mut resized = false;
    if let Some(limit) = max_dim {
        let (tw, th) = compute_retina_thumbnail_dims(w, h, limit.clamp(640, 4096));
        if tw < w || th < h {
            rgba = downscale_rgba_area(&rgba, w, h, tw, th);
            w = tw;
            h = th;
            resized = true;
        }
    }
    if turns == 0 && !resized && jpeg_quality.is_none() {
        return None;
    }
    let (stem, _) = crate::attachments::split_filename_and_extension(name);
    let base_stem = if stem.is_empty() { "image" } else { stem };
    if let Some(jq) = jpeg_quality {
        let encoded = encode_jpeg_baseline(w, h, &rgba, jq)?;
        if turns == 0 && encoded.len() >= bytes.len() {
            return None;
        }
        return Some((
            format!("{base_stem}.jpg"),
            "image/jpeg".to_string(),
            encoded,
        ));
    }
    let cap = (w as usize).saturating_mul(h as usize).saturating_mul(2) + 256;
    let encoded = encode_png(w, h, &rgba, cap)?;
    if turns == 0 && encoded.len() >= bytes.len() {
        return None;
    }
    Some((format!("{base_stem}.png"), "image/png".to_string(), encoded))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotatedCropBox {
    pub turns: i32,
    pub sw: f32,
    pub sh: f32,
    pub side: f32,
    pub x0: f32,
    pub y0: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvatarCropPreviewLayout {
    pub img_w: f32,
    pub img_h: f32,
    pub left: f32,
    pub top: f32,
    pub rotate_deg: f32,
}

/// Shared single-source-of-truth coordinate math used by native crop, Web canvas/cooperative crop,
/// and the interactive crop preview stage.
pub fn compute_rotated_crop_box(
    iw: u32,
    ih: u32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    quarter_turns: i32,
) -> Option<RotatedCropBox> {
    if iw == 0 || ih == 0 || !zoom.is_finite() || !pan_x.is_finite() || !pan_y.is_finite() {
        return None;
    }
    let turns = quarter_turns.rem_euclid(4);
    let (sw, sh) = if turns % 2 == 1 {
        (ih as f32, iw as f32)
    } else {
        (iw as f32, ih as f32)
    };
    let side = (sw.min(sh) / zoom.clamp(1.0, 4.0)).max(1.0);
    let c0 = |d: f32, p: f32| {
        (d * 0.5 + p.clamp(-1.0, 1.0) * ((d - side) * 0.5).max(0.0) - side * 0.5)
            .clamp(0.0, (d - side).max(0.0))
    };
    Some(RotatedCropBox {
        turns,
        sw,
        sh,
        side,
        x0: c0(sw, pan_x),
        y0: c0(sh, pan_y),
    })
}

/// Computes the exact unrotated image size, `(left, top)` offset inside a `frame_sz × frame_sz`
/// `overflow_hidden` viewport, and center-pivot rotation angle so the preview matches
/// `crop_avatar_to_png` 1:1 for both square and non-square images across all rotations and zooms.
pub fn compute_avatar_crop_preview_layout(
    src_dims: Option<(u32, u32)>,
    frame_sz: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    quarter_turns: i32,
) -> AvatarCropPreviewLayout {
    let (iw, ih) = src_dims
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1024, 1024));
    let crop = compute_rotated_crop_box(iw, ih, zoom, pan_x, pan_y, quarter_turns).unwrap_or(
        RotatedCropBox {
            turns: quarter_turns.rem_euclid(4),
            sw: iw as f32,
            sh: ih as f32,
            side: iw.min(ih) as f32,
            x0: 0.0,
            y0: 0.0,
        },
    );
    let scale = frame_sz / crop.side;
    let img_w = (iw as f32) * scale;
    let img_h = (ih as f32) * scale;
    let cx = (crop.sw * 0.5 - crop.x0) * scale;
    let cy = (crop.sh * 0.5 - crop.y0) * scale;
    AvatarCropPreviewLayout {
        img_w,
        img_h,
        left: cx - img_w * 0.5,
        top: cy - img_h * 0.5,
        rotate_deg: (crop.turns * -90) as f32,
    }
}

/// Converts a direct-manipulation screen drag delta `(dx, dy)` (in points on the
/// `frame_sz × frame_sz` crop stage) into updated normalized `(pan_x, pan_y)` in `[-1.0, 1.0]`
/// so the image tracks the user's finger or pointer 1:1 across all aspect ratios, zoom levels,
/// and 90° rotations while staying consistent with `crop_avatar_to_png`.
#[allow(clippy::too_many_arguments)]
pub fn apply_avatar_crop_screen_pan(
    src_dims: Option<(u32, u32)>,
    frame_sz: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    quarter_turns: i32,
    dx: f32,
    dy: f32,
) -> (f32, f32) {
    let cur_x = if pan_x.is_finite() {
        pan_x.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let cur_y = if pan_y.is_finite() {
        pan_y.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if !dx.is_finite() || !dy.is_finite() || !frame_sz.is_finite() || frame_sz <= 1.0 {
        return (cur_x, cur_y);
    }
    let (iw, ih) = src_dims
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1024, 1024));
    let Some(crop) = compute_rotated_crop_box(iw, ih, zoom, cur_x, cur_y, quarter_turns) else {
        return (cur_x, cur_y);
    };
    let scale = frame_sz / crop.side;
    let max_pan_px_x = ((crop.sw - crop.side) * 0.5 * scale).max(0.0);
    let max_pan_px_y = ((crop.sh - crop.side) * 0.5 * scale).max(0.0);
    let next_x = if max_pan_px_x > 0.5 {
        (cur_x - dx / max_pan_px_x).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let next_y = if max_pan_px_y > 0.5 {
        (cur_y - dy / max_pan_px_y).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (next_x, next_y)
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn compute_rotated_crop_source_rect(
    iw: u32,
    ih: u32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    quarter_turns: i32,
) -> Option<(f64, f64, f64, i32)> {
    let crop = compute_rotated_crop_box(iw, ih, zoom, pan_x, pan_y, quarter_turns)?;
    let (turns, x0, y0, s) = (crop.turns, crop.x0 as f64, crop.y0 as f64, crop.side as f64);
    let (w, h) = (iw as f64, ih as f64);
    let (sx, sy) = match turns {
        0 => (x0, y0),
        1 => (
            (w - y0 - s).clamp(0.0, (w - s).max(0.0)),
            x0.clamp(0.0, (h - s).max(0.0)),
        ),
        2 => (
            (w - x0 - s).clamp(0.0, (w - s).max(0.0)),
            (h - y0 - s).clamp(0.0, (h - s).max(0.0)),
        ),
        _ => (
            y0.clamp(0.0, (w - s).max(0.0)),
            (h - x0 - s).clamp(0.0, (h - s).max(0.0)),
        ),
    };
    Some((sx, sy, s, turns))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resample_rotated_avatar_row(
    src: &[u8],
    iw: usize,
    ih: usize,
    turns: i32,
    x0: f32,
    y0: f32,
    side: f32,
    od: usize,
    dy: usize,
    dst_row: &mut [u8],
) {
    let (rw, rh) = if turns % 2 == 1 { (ih, iw) } else { (iw, ih) };
    let map_src = |ry: usize, rx: usize| -> usize {
        let (sx, sy) = match turns {
            0 => (rx, ry),
            1 => (iw - 1 - ry, rx),
            2 => (iw - 1 - rx, ih - 1 - ry),
            _ => (ry, ih - 1 - rx),
        };
        (sy * iw + sx) * 4
    };
    let sample_bilinear = |px_x: f32, px_y: f32| -> [f32; 4] {
        let cx = px_x.clamp(0.0, (rw - 1) as f32);
        let cy = px_y.clamp(0.0, (rh - 1) as f32);
        let rx0 = cx.floor() as usize;
        let rx1 = (rx0 + 1).min(rw - 1);
        let fx = cx - rx0 as f32;
        let ry0 = cy.floor() as usize;
        let ry1 = (ry0 + 1).min(rh - 1);
        let fy = cy - ry0 as f32;
        let (i00, i01, i10, i11) = (
            map_src(ry0, rx0),
            map_src(ry0, rx1),
            map_src(ry1, rx0),
            map_src(ry1, rx1),
        );
        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let p00 = src[i00 + c] as f32;
            let p01 = src[i01 + c] as f32;
            let p10 = src[i10 + c] as f32;
            let p11 = src[i11 + c] as f32;
            let t = p00 + (p01 - p00) * fx;
            let b = p10 + (p11 - p10) * fx;
            out[c] = t + (b - t) * fy;
        }
        out
    };
    // Super-sample when downscaling high-res photos into avatars to prevent aliasing.
    let step = side / od as f32;
    let ss = (step.ceil() as usize).clamp(1, 4);
    let inv_ss = 1.0 / ss as f32;
    let inv_n = 1.0 / (ss * ss) as f32;
    for dx in 0..od {
        let mut acc = [0.0f32; 4];
        for sy_sub in 0..ss {
            let py = y0 + (dy as f32 + (sy_sub as f32 + 0.5) * inv_ss) * step;
            for sx_sub in 0..ss {
                let px = x0 + (dx as f32 + (sx_sub as f32 + 0.5) * inv_ss) * step;
                let s = sample_bilinear(px, py);
                for c in 0..4 {
                    acc[c] += s[c];
                }
            }
        }
        for c in 0..4 {
            dst_row[dx * 4 + c] = (acc[c] * inv_n).clamp(0.0, 255.0).round() as u8;
        }
    }
}

pub(crate) fn unpremultiply_rgba_slice(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            px[0] = ((px[0] as f32 / af).min(255.0)).round() as u8;
            px[1] = ((px[1] as f32 / af).min(255.0)).round() as u8;
            px[2] = ((px[2] as f32 / af).min(255.0)).round() as u8;
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn render_svg_child_node(
    node: &resvg::usvg::Node,
    base_tf: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    if let Some(bbox) = node.abs_layer_bounding_box() {
        let _ = resvg::render_node(node, base_tf.pre_translate(bbox.x(), bbox.y()), pixmap);
    }
}

pub async fn rasterize_svg_to_png_async(svg_markup: &'static str, size: u32) -> Option<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::prelude::blocking(move || rasterize_svg_to_png(svg_markup, size))
            .await
            .ok()
            .flatten()
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(png) = web_avatar::rasterize_svg_to_png_web_canvas(svg_markup, size).await {
            return Some(png);
        }
        web_avatar::rasterize_svg_to_png_cooperative(svg_markup, size).await
    }
}

pub async fn crop_avatar_to_png_async(
    bytes: Vec<u8>,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    quarter_turns: i32,
    out_size: u32,
) -> Option<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::prelude::blocking(move || {
            crop_avatar_to_png(&bytes, zoom, pan_x, pan_y, quarter_turns, out_size)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(target_arch = "wasm32")]
    {
        if !zoom.is_finite() || !pan_x.is_finite() || !pan_y.is_finite() || bytes.is_empty() {
            return None;
        }
        if let Some((w, h)) = probe_image_dimensions(&bytes) {
            check_bounds(w as u32, h as u32)?;
        }
        if let Some(png) = web_avatar::crop_avatar_to_png_web_canvas(
            &bytes,
            zoom,
            pan_x,
            pan_y,
            quarter_turns,
            out_size,
        )
        .await
        {
            return Some(png);
        }
        web_avatar::crop_avatar_to_png_cooperative(
            &bytes,
            zoom,
            pan_x,
            pan_y,
            quarter_turns,
            out_size,
        )
        .await
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web_avatar::await_js_promise;

#[cfg(target_arch = "wasm32")]
mod web_avatar {
    use super::*;
    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};
    use wasm_bindgen::{JsCast, JsValue, prelude::Closure};

    const FRAME_BUDGET_MS: f64 = 3.5;

    async fn yield_if_over_budget(perf: &Option<web_sys::Performance>, t0: &mut f64) {
        if let Some(p) = perf
            && p.now() - *t0 >= FRAME_BUDGET_MS
        {
            nsh_core::prelude::next_frame().await;
            *t0 = p.now();
        }
    }

    type JsPromiseCbs = (Closure<dyn FnMut(JsValue)>, Closure<dyn FnMut(JsValue)>);

    pub(crate) async fn await_js_promise(promise: js_sys::Promise) -> Result<JsValue, JsValue> {
        struct State {
            result: Option<Result<JsValue, JsValue>>,
            waker: Option<Waker>,
            cbs: Option<JsPromiseCbs>,
        }
        struct PromiseFut(Rc<RefCell<State>>);
        impl Future for PromiseFut {
            type Output = Result<JsValue, JsValue>;
            fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                let mut st = self.0.borrow_mut();
                if let Some(res) = st.result.take() {
                    st.cbs = None;
                    Poll::Ready(res)
                } else {
                    st.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        }
        impl Drop for PromiseFut {
            fn drop(&mut self) {
                let mut st = self.0.borrow_mut();
                if st.result.is_none()
                    && let Some((a, b)) = st.cbs.take()
                {
                    a.forget();
                    b.forget();
                }
            }
        }
        let state = Rc::new(RefCell::new(State {
            result: None,
            waker: None,
            cbs: None,
        }));
        let s_ok = Rc::clone(&state);
        let on_ok = Closure::<dyn FnMut(JsValue)>::new(move |val: JsValue| {
            let w = {
                let mut st = s_ok.borrow_mut();
                st.result = Some(Ok(val));
                st.waker.take()
            };
            if let Some(w) = w {
                w.wake();
            }
        });
        let s_err = Rc::clone(&state);
        let on_err = Closure::<dyn FnMut(JsValue)>::new(move |err: JsValue| {
            let w = {
                let mut st = s_err.borrow_mut();
                st.result = Some(Err(err));
                st.waker.take()
            };
            if let Some(w) = w {
                w.wake();
            }
        });
        let _ = promise.then2(&on_ok, &on_err);
        state.borrow_mut().cbs = Some((on_ok, on_err));
        PromiseFut(state).await
    }

    struct BitmapGuard(web_sys::ImageBitmap);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            self.0.close();
        }
    }

    struct ObjectUrlGuard(String);
    impl Drop for ObjectUrlGuard {
        fn drop(&mut self) {
            let _ = web_sys::Url::revoke_object_url(&self.0);
        }
    }

    fn make_blob(bytes: &[u8], mime: &str) -> Option<web_sys::Blob> {
        let arr = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::new();
        parts.push(&arr.buffer());
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type(mime);
        web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag).ok()
    }

    async fn canvas_to_png_bytes(canvas: &web_sys::HtmlCanvasElement) -> Option<Vec<u8>> {
        let blob_promise = js_sys::Promise::new(&mut |resolve, reject| {
            let resolve_fn = resolve;
            let reject_fn = reject.clone();
            let cb = Closure::once_into_js(move |blob_val: JsValue| {
                if blob_val.is_null() || blob_val.is_undefined() {
                    let _ =
                        reject_fn.call1(&JsValue::NULL, &JsValue::from_str("toBlob returned null"));
                } else {
                    let _ = resolve_fn.call1(&JsValue::NULL, &blob_val);
                }
            });
            if canvas
                .to_blob_with_type(cb.unchecked_ref::<js_sys::Function>(), "image/png")
                .is_err()
            {
                let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("toBlob failed"));
            }
        });
        let blob = await_js_promise(blob_promise)
            .await
            .ok()?
            .dyn_into::<web_sys::Blob>()
            .ok()?;
        let ab = await_js_promise(blob.array_buffer()).await.ok()?;
        let out = js_sys::Uint8Array::new(&ab).to_vec();
        (!out.is_empty()).then_some(out)
    }

    async fn canvas_to_jpeg_bytes(
        canvas: &web_sys::HtmlCanvasElement,
        quality: f64,
    ) -> Option<Vec<u8>> {
        let blob_promise = js_sys::Promise::new(&mut |resolve, reject| {
            let resolve_fn = resolve;
            let reject_fn = reject.clone();
            let cb = Closure::once_into_js(move |blob_val: JsValue| {
                if blob_val.is_null() || blob_val.is_undefined() {
                    let _ =
                        reject_fn.call1(&JsValue::NULL, &JsValue::from_str("toBlob returned null"));
                } else {
                    let _ = resolve_fn.call1(&JsValue::NULL, &blob_val);
                }
            });
            if canvas
                .to_blob_with_type_and_encoder_options(
                    cb.unchecked_ref::<js_sys::Function>(),
                    "image/jpeg",
                    &JsValue::from_f64(quality),
                )
                .is_err()
            {
                let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("toBlob failed"));
            }
        });
        let blob = await_js_promise(blob_promise)
            .await
            .ok()?
            .dyn_into::<web_sys::Blob>()
            .ok()?;
        let ab = await_js_promise(blob.array_buffer()).await.ok()?;
        let out = js_sys::Uint8Array::new(&ab).to_vec();
        (!out.is_empty()).then_some(out)
    }

    async fn wait_video_event(
        video: &web_sys::HtmlVideoElement,
        ok_event: &str,
        timeout_ms: i32,
        trigger: impl FnOnce(),
    ) -> bool {
        let win = match web_sys::window() {
            Some(w) => w,
            None => return false,
        };
        let mut ok_cb_slot: Option<Closure<dyn FnMut(web_sys::Event)>> = None;
        let mut err_cb_slot: Option<Closure<dyn FnMut(web_sys::Event)>> = None;
        let mut to_cb_slot: Option<Closure<dyn FnMut()>> = None;
        let mut timer_id_slot: Option<i32> = None;

        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            let done = Rc::new(RefCell::new(false));
            let res_ok = resolve;
            let done_ok = Rc::clone(&done);
            let on_ok = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
                if !*done_ok.borrow() {
                    *done_ok.borrow_mut() = true;
                    let _ = res_ok.call0(&JsValue::NULL);
                }
            }) as Box<dyn FnMut(web_sys::Event)>);

            let rej_err = reject.clone();
            let done_err = Rc::clone(&done);
            let on_err = Closure::wrap(Box::new(move |_ev: web_sys::Event| {
                if !*done_err.borrow() {
                    *done_err.borrow_mut() = true;
                    let _ = rej_err.call1(&JsValue::NULL, &JsValue::from_str("video_error"));
                }
            }) as Box<dyn FnMut(web_sys::Event)>);

            let rej_to = reject;
            let done_to = Rc::clone(&done);
            let on_to = Closure::wrap(Box::new(move || {
                if !*done_to.borrow() {
                    *done_to.borrow_mut() = true;
                    let _ = rej_to.call1(&JsValue::NULL, &JsValue::from_str("video_timeout"));
                }
            }) as Box<dyn FnMut()>);

            let _ =
                video.add_event_listener_with_callback(ok_event, on_ok.as_ref().unchecked_ref());
            let _ =
                video.add_event_listener_with_callback("error", on_err.as_ref().unchecked_ref());
            timer_id_slot = win
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    on_to.as_ref().unchecked_ref(),
                    timeout_ms,
                )
                .ok();
            ok_cb_slot = Some(on_ok);
            err_cb_slot = Some(on_err);
            to_cb_slot = Some(on_to);
        });

        struct EventCleanupGuard {
            win: web_sys::Window,
            video: web_sys::HtmlVideoElement,
            ok_event: String,
            ok_cb: Option<Closure<dyn FnMut(web_sys::Event)>>,
            err_cb: Option<Closure<dyn FnMut(web_sys::Event)>>,
            _to_cb: Option<Closure<dyn FnMut()>>,
            timer_id: Option<i32>,
        }
        impl Drop for EventCleanupGuard {
            fn drop(&mut self) {
                if let Some(tid) = self.timer_id.take() {
                    self.win.clear_timeout_with_handle(tid);
                }
                if let Some(cb) = self.ok_cb.take() {
                    let _ = self.video.remove_event_listener_with_callback(
                        &self.ok_event,
                        cb.as_ref().unchecked_ref(),
                    );
                }
                if let Some(cb) = self.err_cb.take() {
                    let _ = self
                        .video
                        .remove_event_listener_with_callback("error", cb.as_ref().unchecked_ref());
                }
            }
        }
        let _cleanup = EventCleanupGuard {
            win,
            video: video.clone(),
            ok_event: ok_event.to_string(),
            ok_cb: ok_cb_slot,
            err_cb: err_cb_slot,
            _to_cb: to_cb_slot,
            timer_id: timer_id_slot,
        };
        trigger();
        await_js_promise(promise).await.is_ok()
    }

    pub(super) async fn extract_video_poster_from_url_web(
        url: &str,
        set_cors_anonymous: bool,
        max_dim: u32,
    ) -> Option<super::VideoPosterResult> {
        let win = web_sys::window()?;
        let doc = win.document()?;
        let video = doc
            .create_element("video")
            .ok()?
            .dyn_into::<web_sys::HtmlVideoElement>()
            .ok()?;

        struct VideoCleanupGuard(web_sys::HtmlVideoElement);
        impl Drop for VideoCleanupGuard {
            fn drop(&mut self) {
                self.0.set_src("");
                let _ = self.0.remove_attribute("src");
                self.0.load();
            }
        }
        let guard = VideoCleanupGuard(video);
        let v = &guard.0;
        v.set_muted(true);
        let _ = v.set_attribute("playsinline", "");
        let _ = v.set_attribute("webkit-playsinline", "");
        let is_blob = url.starts_with("blob:");
        v.set_preload(if is_blob { "auto" } else { "metadata" });
        if set_cors_anonymous {
            v.set_cross_origin(Some("anonymous"));
        }

        // Wait for `loadedmetadata` first (Safari/iOS WebKit & Firefox under `preload="metadata"`
        // do not fire `loadeddata` until a seek or play request decodes a frame).
        let meta_ok = wait_video_event(v, "loadedmetadata", 5000, || {
            v.set_src(url);
            v.load();
        })
        .await;
        if !meta_ok {
            return None;
        }
        let (vw, vh) = (v.video_width(), v.video_height());
        if vw == 0 || vh == 0 {
            return None;
        }
        let dur = v.duration();
        let target_t = if dur.is_finite() && dur > 0.4 {
            (dur * 0.12).clamp(0.25, 1.0).min((dur - 0.1).max(0.001))
        } else {
            0.001
        };
        // Register `seeked` listener BEFORE calling `set_current_time` so fast local/cached
        // seeks never fire before the listener is attached.
        if target_t > 0.0 || v.ready_state() < 2 {
            let seek_ok = wait_video_event(v, "seeked", 3500, || {
                v.set_current_time(target_t);
            })
            .await;
            if !seek_ok && v.ready_state() < 2 {
                let _ = wait_video_event(v, "loadeddata", 2500, || {}).await;
            }
        }
        // Require `HAVE_CURRENT_DATA` (`readyState >= 2`) before painting to canvas so we
        // never export an all-black un-decoded frame.
        if v.ready_state() < 2 {
            return None;
        }

        let (tw, th) = compute_retina_thumbnail_dims(vw, vh, max_dim.clamp(128, 1280));
        let canvas = doc
            .create_element("canvas")
            .ok()?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .ok()?;
        canvas.set_width(tw);
        canvas.set_height(th);
        let ctx = canvas
            .get_context("2d")
            .ok()??
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .ok()?;
        ctx.draw_image_with_html_video_element_and_dw_and_dh(
            v,
            0.0,
            0.0,
            f64::from(tw),
            f64::from(th),
        )
        .ok()?;
        let bytes = canvas_to_jpeg_bytes(&canvas, 0.82).await?;
        Some(super::VideoPosterResult {
            bytes,
            mime: "image/jpeg",
            width: tw,
            height: th,
        })
    }

    pub(super) async fn extract_video_poster_from_bytes_web(
        bytes: &[u8],
        mime: &str,
        max_dim: u32,
    ) -> Option<super::VideoPosterResult> {
        if bytes.is_empty() {
            return None;
        }
        let eff_mime = if mime.trim().to_ascii_lowercase().starts_with("video/") {
            mime
        } else {
            "video/mp4"
        };
        let blob = make_blob(bytes, eff_mime)?;
        let url = ObjectUrlGuard(web_sys::Url::create_object_url_with_blob(&blob).ok()?);
        extract_video_poster_from_url_web(&url.0, false, max_dim).await
    }

    pub(super) async fn crop_avatar_to_png_web_canvas(
        bytes: &[u8],
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        quarter_turns: i32,
        out_size: u32,
    ) -> Option<Vec<u8>> {
        let win = web_sys::window()?;
        let doc = win.document()?;
        let mime = detect_mime_from_magic_bytes(bytes).unwrap_or("application/octet-stream");
        let blob = make_blob(bytes, mime)?;
        let bitmap_promise = win.create_image_bitmap_with_blob(&blob).ok()?;
        let bitmap = BitmapGuard(
            await_js_promise(bitmap_promise)
                .await
                .ok()?
                .dyn_into::<web_sys::ImageBitmap>()
                .ok()?,
        );
        let (iw, ih) = (bitmap.0.width(), bitmap.0.height());
        check_bounds(iw, ih)?;
        let (sx, sy, side, turns) =
            compute_rotated_crop_source_rect(iw, ih, zoom, pan_x, pan_y, quarter_turns)?;
        let render_at = |od: u32| -> Option<web_sys::HtmlCanvasElement> {
            let canvas = doc
                .create_element("canvas")
                .ok()?
                .dyn_into::<web_sys::HtmlCanvasElement>()
                .ok()?;
            canvas.set_width(od);
            canvas.set_height(od);
            let ctx = canvas
                .get_context("2d")
                .ok()??
                .dyn_into::<web_sys::CanvasRenderingContext2d>()
                .ok()?;
            let dim = od as f64;
            ctx.save();
            if turns != 0 {
                let half = dim * 0.5;
                let _ = ctx.translate(half, half);
                let _ = ctx.rotate(-(turns as f64) * std::f64::consts::FRAC_PI_2);
                let _ = ctx.translate(-half, -half);
            }
            ctx.draw_image_with_image_bitmap_and_sw_and_sh_and_dx_and_dy_and_dw_and_dh(
                &bitmap.0, sx, sy, side, side, 0.0, 0.0, dim, dim,
            )
            .ok()?;
            ctx.restore();
            Some(canvas)
        };
        let target = out_size.clamp(64, 512);
        let canvas = render_at(target)?;
        let out = canvas_to_png_bytes(&canvas).await?;
        if out.len() <= 2 * 1024 * 1024 || target <= 256 {
            Some(out)
        } else {
            let smaller = render_at(256)?;
            canvas_to_png_bytes(&smaller).await
        }
    }

    pub(super) async fn rasterize_svg_to_png_web_canvas(
        svg_markup: &str,
        size: u32,
    ) -> Option<Vec<u8>> {
        let win = web_sys::window()?;
        let doc = win.document()?;
        let dim = size.clamp(64, 512);
        let blob = make_blob(svg_markup.as_bytes(), "image/svg+xml;charset=utf-8")?;
        let url = ObjectUrlGuard(web_sys::Url::create_object_url_with_blob(&blob).ok()?);
        let img = web_sys::HtmlImageElement::new().ok()?;
        img.set_width(dim);
        img.set_height(dim);
        img.set_src(&url.0);
        await_js_promise(img.decode()).await.ok()?;
        let canvas = doc
            .create_element("canvas")
            .ok()?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .ok()?;
        canvas.set_width(dim);
        canvas.set_height(dim);
        let ctx = canvas
            .get_context("2d")
            .ok()??
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .ok()?;
        ctx.draw_image_with_html_image_element_and_dw_and_dh(
            &img, 0.0, 0.0, dim as f64, dim as f64,
        )
        .ok()?;
        canvas_to_png_bytes(&canvas).await
    }

    async fn decode_png_rgba_cooperative(
        bytes: &[u8],
        perf: &Option<web_sys::Performance>,
        t0: &mut f64,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().ok()?;
        let (w, h) = (reader.info().width, reader.info().height);
        let px_n = check_bounds(w, h)?;
        let (ct, _) = reader.output_color_type();
        if ct == png::ColorType::Indexed {
            return None;
        }
        if reader.info().interlaced {
            yield_if_over_budget(perf, t0).await;
            return decode_png_rgba(bytes);
        }
        let mut rgba = vec![255u8; px_n.checked_mul(4)?];
        let row_px = w as usize;
        for y in 0..(h as usize) {
            let row = reader.next_row().ok()??;
            let raw = row.data();
            let dst = &mut rgba[y * row_px * 4..(y + 1) * row_px * 4];
            match ct {
                png::ColorType::Rgba => {
                    let n = raw.len().min(dst.len());
                    dst[..n].copy_from_slice(&raw[..n]);
                }
                png::ColorType::Rgb => {
                    for x in 0..row_px {
                        if x * 3 + 2 < raw.len() {
                            dst[x * 4..x * 4 + 3].copy_from_slice(&raw[x * 3..x * 3 + 3]);
                        }
                    }
                }
                png::ColorType::GrayscaleAlpha => {
                    for x in 0..row_px {
                        if x * 2 + 1 < raw.len() {
                            let g = raw[x * 2];
                            dst[x * 4..x * 4 + 4].copy_from_slice(&[g, g, g, raw[x * 2 + 1]]);
                        }
                    }
                }
                png::ColorType::Grayscale => {
                    for x in 0..row_px {
                        if x < raw.len() {
                            dst[x * 4..x * 4 + 3].fill(raw[x]);
                        }
                    }
                }
                png::ColorType::Indexed => return None,
            }
            if y % 16 == 15 {
                yield_if_over_budget(perf, t0).await;
            }
        }
        Some((w, h, rgba))
    }

    pub(super) async fn crop_avatar_to_png_cooperative(
        bytes: &[u8],
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        quarter_turns: i32,
        out_size: u32,
    ) -> Option<Vec<u8>> {
        use std::io::Write as _;
        let perf = web_sys::window().and_then(|w| w.performance());
        nsh_core::prelude::next_frame().await;
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let (w, h, raw) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            decode_png_rgba_cooperative(bytes, &perf, &mut t0).await?
        } else {
            check_wasm_sync_fallback_bounds(bytes)?;
            let (dw, dh, drgba) = decode_avatar_rgba(bytes)?;
            if dw > WASM_SYNC_FALLBACK_MAX_DIM
                || dh > WASM_SYNC_FALLBACK_MAX_DIM
                || (dw as usize).saturating_mul(dh as usize) > WASM_SYNC_FALLBACK_MAX_PX
            {
                return None;
            }
            (dw, dh, drgba)
        };
        yield_if_over_budget(&perf, &mut t0).await;
        let crop = compute_rotated_crop_box(w, h, zoom, pan_x, pan_y, quarter_turns)?;
        let (iw, ih) = (w as usize, h as usize);
        let (turns, x0, y0, side) = (crop.turns, crop.x0, crop.y0, crop.side);
        let encode_at = async |od: usize, t0: &mut f64| -> Option<Vec<u8>> {
            let mut out = Vec::with_capacity(od * od * 2);
            {
                let mut enc = png::Encoder::new(&mut out, od as u32, od as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.set_compression(png::Compression::Fast);
                let mut writer = enc.write_header().ok()?;
                let mut stream = writer.stream_writer().ok()?;
                let mut row_buf = vec![0u8; od * 4];
                for dy in 0..od {
                    resample_rotated_avatar_row(
                        &raw,
                        iw,
                        ih,
                        turns,
                        x0,
                        y0,
                        side,
                        od,
                        dy,
                        &mut row_buf,
                    );
                    stream.write_all(&row_buf).ok()?;
                    if dy % 8 == 7 {
                        yield_if_over_budget(&perf, t0).await;
                    }
                }
                stream.finish().ok()?;
            }
            Some(out)
        };
        let target = out_size.clamp(64, 512) as usize;
        let out = encode_at(target, &mut t0).await?;
        if out.len() <= 2 * 1024 * 1024 || target <= 256 {
            Some(out)
        } else {
            encode_at(256, &mut t0).await
        }
    }

    pub(super) async fn rasterize_svg_to_png_cooperative(
        svg_markup: &str,
        size: u32,
    ) -> Option<Vec<u8>> {
        use std::io::Write as _;
        let perf = web_sys::window().and_then(|w| w.performance());
        nsh_core::prelude::next_frame().await;
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let dim = size.clamp(64, 512);
        let opt = resvg::usvg::Options::default();
        let resolvers = resvg::usvg::Resolvers::default();
        let tree = resvg::usvg::Tree::from_str(svg_markup, &opt, &resolvers).ok()?;
        let sz = tree.size();
        if sz.width() <= 0.0 || sz.height() <= 0.0 {
            return None;
        }
        yield_if_over_budget(&perf, &mut t0).await;
        let mut pixmap = tiny_skia::Pixmap::new(dim, dim)?;
        let tf =
            tiny_skia::Transform::from_scale(dim as f32 / sz.width(), dim as f32 / sz.height());
        let root = tree.root();
        if root.clip_path().is_none()
            && root.mask().is_none()
            && root.filters().is_empty()
            && (root.opacity().get() - 1.0).abs() < f32::EPSILON
        {
            for node in root.children() {
                render_svg_child_node(node, tf, &mut pixmap.as_mut());
                yield_if_over_budget(&perf, &mut t0).await;
            }
        } else {
            resvg::render(&tree, tf, &mut pixmap.as_mut());
            yield_if_over_budget(&perf, &mut t0).await;
        }
        let mut rgba = pixmap.take();
        let mut out = Vec::with_capacity((dim as usize) * (dim as usize) * 2);
        {
            let mut enc = png::Encoder::new(&mut out, dim, dim);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            let mut writer = enc.write_header().ok()?;
            let mut stream = writer.stream_writer().ok()?;
            let row_bytes = (dim as usize) * 4;
            for row_idx in 0..(dim as usize) {
                let row = &mut rgba[row_idx * row_bytes..(row_idx + 1) * row_bytes];
                unpremultiply_rgba_slice(row);
                stream.write_all(row).ok()?;
                if row_idx % 16 == 15 {
                    yield_if_over_budget(&perf, &mut t0).await;
                }
            }
            stream.finish().ok()?;
        }
        Some(out)
    }

    async fn downscale_and_encode_png_cooperative(
        raw: &[u8],
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
        perf: &Option<web_sys::Performance>,
        t0: &mut f64,
    ) -> Option<Vec<u8>> {
        use std::io::Write as _;
        let (sw, sh, dw, dh) = (
            src_w as usize,
            src_h as usize,
            dst_w as usize,
            dst_h as usize,
        );
        if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return None;
        }
        let mut out = Vec::with_capacity((dw * dh * 2).min(4 * 1024 * 1024));
        {
            let mut enc = png::Encoder::new(&mut out, dst_w, dst_h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            let mut writer = enc.write_header().ok()?;
            let mut stream = writer.stream_writer().ok()?;
            if sw == dw && sh == dh {
                let row_bytes = dw * 4;
                for y in 0..dh {
                    stream
                        .write_all(&raw[y * row_bytes..(y + 1) * row_bytes])
                        .ok()?;
                    if y % 8 == 7 {
                        yield_if_over_budget(perf, t0).await;
                    }
                }
            } else {
                let mut row_buf = vec![0u8; dw * 4];
                for dy in 0..dh {
                    let y0 = (dy * sh) / dh;
                    let y1 = (((dy + 1) * sh) / dh).max(y0 + 1).min(sh);
                    for dx in 0..dw {
                        let x0 = (dx * sw) / dw;
                        let x1 = (((dx + 1) * sw) / dw).max(x0 + 1).min(sw);
                        let mut acc = [0u64; 4];
                        let mut cnt = 0u64;
                        for sy in y0..y1 {
                            let row_off = sy * sw * 4;
                            for sx in x0..x1 {
                                let p = row_off + sx * 4;
                                acc[0] += raw[p] as u64;
                                acc[1] += raw[p + 1] as u64;
                                acc[2] += raw[p + 2] as u64;
                                acc[3] += raw[p + 3] as u64;
                                cnt += 1;
                            }
                        }
                        let half = cnt / 2;
                        let d = dx * 4;
                        row_buf[d] = ((acc[0] + half) / cnt) as u8;
                        row_buf[d + 1] = ((acc[1] + half) / cnt) as u8;
                        row_buf[d + 2] = ((acc[2] + half) / cnt) as u8;
                        row_buf[d + 3] = ((acc[3] + half) / cnt) as u8;
                    }
                    stream.write_all(&row_buf).ok()?;
                    if dy % 8 == 7 {
                        yield_if_over_budget(perf, t0).await;
                    }
                }
            }
            stream.finish().ok()?;
        }
        Some(out)
    }

    pub(super) async fn transcode_notebook_image_web_canvas(
        bytes: &[u8],
        max_orig_edge: u32,
        max_thumb_edge: u32,
    ) -> Option<(Vec<u8>, u32, u32, Vec<u8>, u32, u32)> {
        let win = web_sys::window()?;
        let doc = win.document()?;
        let mime = detect_mime_from_magic_bytes(bytes).unwrap_or("application/octet-stream");
        let blob = make_blob(bytes, mime)?;
        // Browser `createImageBitmap` decodes & applies EXIF orientation off the main thread.
        let bitmap_promise = win.create_image_bitmap_with_blob(&blob).ok()?;
        let bitmap = BitmapGuard(
            await_js_promise(bitmap_promise)
                .await
                .ok()?
                .dyn_into::<web_sys::ImageBitmap>()
                .ok()?,
        );
        let (iw, ih) = (bitmap.0.width(), bitmap.0.height());
        check_bounds(iw, ih)?;

        let (ow, oh) = compute_retina_thumbnail_dims(iw, ih, max_orig_edge);
        let render_png = async |w: u32, h: u32| -> Option<Vec<u8>> {
            let canvas = doc
                .create_element("canvas")
                .ok()?
                .dyn_into::<web_sys::HtmlCanvasElement>()
                .ok()?;
            canvas.set_width(w);
            canvas.set_height(h);
            let ctx = canvas
                .get_context("2d")
                .ok()??
                .dyn_into::<web_sys::CanvasRenderingContext2d>()
                .ok()?;
            ctx.draw_image_with_image_bitmap_and_dw_and_dh(&bitmap.0, 0.0, 0.0, w as f64, h as f64)
                .ok()?;
            // `canvas.toBlob("image/png")` encodes off the main thread and strips 100% of EXIF/GPS.
            canvas_to_png_bytes(&canvas).await
        };

        let orig_png = render_png(ow, oh).await?;
        let (tw, th) = compute_retina_thumbnail_dims(ow, oh, max_thumb_edge);
        let (thumb_png, actual_tw, actual_th) = if tw < ow || th < oh {
            match render_png(tw, th).await {
                Some(tb) => (tb, tw, th),
                None => (orig_png.clone(), ow, oh),
            }
        } else {
            (orig_png.clone(), ow, oh)
        };
        Some((orig_png, ow, oh, thumb_png, actual_tw, actual_th))
    }

    pub(super) async fn transcode_notebook_image_cooperative(
        bytes: &[u8],
        max_orig_edge: u32,
        max_thumb_edge: u32,
    ) -> Option<(Vec<u8>, u32, u32, Vec<u8>, u32, u32)> {
        let perf = web_sys::window().and_then(|w| w.performance());
        nsh_core::prelude::next_frame().await;
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let (w, h, raw) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            decode_png_rgba_cooperative(bytes, &perf, &mut t0).await?
        } else {
            check_wasm_sync_fallback_bounds(bytes)?;
            let (dw, dh, drgba) = decode_avatar_rgba(bytes)?;
            if dw > WASM_SYNC_FALLBACK_MAX_DIM
                || dh > WASM_SYNC_FALLBACK_MAX_DIM
                || (dw as usize).saturating_mul(dh as usize) > WASM_SYNC_FALLBACK_MAX_PX
            {
                return None;
            }
            (dw, dh, drgba)
        };
        yield_if_over_budget(&perf, &mut t0).await;

        let (ow, oh) = compute_retina_thumbnail_dims(w, h, max_orig_edge);
        let orig_png =
            downscale_and_encode_png_cooperative(&raw, w, h, ow, oh, &perf, &mut t0).await?;
        let (tw, th) = compute_retina_thumbnail_dims(ow, oh, max_thumb_edge);
        let (thumb_png, actual_tw, actual_th) = if tw < ow || th < oh {
            match downscale_and_encode_png_cooperative(&raw, w, h, tw, th, &perf, &mut t0).await {
                Some(tb) => (tb, tw, th),
                None => (orig_png.clone(), ow, oh),
            }
        } else {
            (orig_png.clone(), ow, oh)
        };
        Some((orig_png, ow, oh, thumb_png, actual_tw, actual_th))
    }

    pub(super) async fn make_thumbnail_web_canvas(
        bytes: &[u8],
        mime: &str,
        max_dim: u32,
    ) -> Result<Option<(String, Vec<u8>)>, ()> {
        let win = web_sys::window().ok_or(())?;
        let doc = win.document().ok_or(())?;
        let eff_mime = detect_mime_from_magic_bytes(bytes).unwrap_or(mime);
        let blob = make_blob(bytes, eff_mime).ok_or(())?;
        let bitmap_promise = win.create_image_bitmap_with_blob(&blob).map_err(|_| ())?;
        let bitmap = BitmapGuard(
            await_js_promise(bitmap_promise)
                .await
                .map_err(|_| ())?
                .dyn_into::<web_sys::ImageBitmap>()
                .map_err(|_| ())?,
        );
        let (iw, ih) = (bitmap.0.width(), bitmap.0.height());
        check_bounds(iw, ih).ok_or(())?;
        let (tw, th) = compute_retina_thumbnail_dims(iw, ih, max_dim);
        if tw >= iw && th >= ih {
            return Ok(None);
        }
        let canvas = doc
            .create_element("canvas")
            .map_err(|_| ())?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| ())?;
        canvas.set_width(tw);
        canvas.set_height(th);
        let ctx = canvas
            .get_context("2d")
            .map_err(|_| ())?
            .ok_or(())?
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .map_err(|_| ())?;
        ctx.draw_image_with_image_bitmap_and_dw_and_dh(
            &bitmap.0,
            0.0,
            0.0,
            f64::from(tw),
            f64::from(th),
        )
        .map_err(|_| ())?;
        if eff_mime == "image/png" || eff_mime == "image/webp" {
            let png = canvas_to_png_bytes(&canvas).await.ok_or(())?;
            Ok(Some(("image/png".to_string(), png)))
        } else {
            let jpg = canvas_to_jpeg_bytes(&canvas, 0.82).await.ok_or(())?;
            Ok(Some(("image/jpeg".to_string(), jpg)))
        }
    }

    pub(super) async fn make_thumbnail_cooperative(
        mime: &str,
        bytes: &[u8],
        max_dim: u32,
    ) -> Option<String> {
        let perf = web_sys::window().and_then(|w| w.performance());
        nsh_core::prelude::next_frame().await;
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let (w, h, raw) = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            decode_png_rgba_cooperative(bytes, &perf, &mut t0).await?
        } else {
            check_wasm_sync_fallback_bounds(bytes)?;
            let (dw, dh, drgba) = decode_avatar_rgba(bytes)?;
            if dw > WASM_SYNC_FALLBACK_MAX_DIM
                || dh > WASM_SYNC_FALLBACK_MAX_DIM
                || (dw as usize).saturating_mul(dh as usize) > WASM_SYNC_FALLBACK_MAX_PX
            {
                return None;
            }
            (dw, dh, drgba)
        };
        yield_if_over_budget(&perf, &mut t0).await;
        let (tw, th) = compute_retina_thumbnail_dims(w, h, max_dim);
        if tw >= w && th >= h {
            return Some(bytes_to_data_uri_budgeted_wasm(mime, bytes).await);
        }
        let png = downscale_and_encode_png_cooperative(&raw, w, h, tw, th, &perf, &mut t0).await?;
        Some(bytes_to_data_uri_budgeted_wasm("image/png", &png).await)
    }

    pub(super) async fn transform_staged_image_web_canvas(
        bytes: &[u8],
        name: &str,
        mime: &str,
        max_dim: Option<u32>,
        quarter_turns_cw: u8,
        jpeg_quality: Option<f32>,
    ) -> Result<Option<(String, String, Vec<u8>)>, ()> {
        let win = web_sys::window().ok_or(())?;
        let doc = win.document().ok_or(())?;
        let eff_mime = detect_mime_from_magic_bytes(bytes).unwrap_or(mime);
        let blob = make_blob(bytes, eff_mime).ok_or(())?;
        // Browser `createImageBitmap` decodes & applies EXIF orientation off the main thread.
        let bitmap_promise = win.create_image_bitmap_with_blob(&blob).map_err(|_| ())?;
        let bitmap = BitmapGuard(
            await_js_promise(bitmap_promise)
                .await
                .map_err(|_| ())?
                .dyn_into::<web_sys::ImageBitmap>()
                .map_err(|_| ())?,
        );
        let (iw, ih) = (bitmap.0.width(), bitmap.0.height());
        check_bounds(iw, ih).ok_or(())?;
        let turns = quarter_turns_cw % 4;
        let (rw, rh) = if turns % 2 == 1 { (ih, iw) } else { (iw, ih) };
        let (tw, th, resized) = if let Some(limit) = max_dim {
            let (cw, ch) = compute_retina_thumbnail_dims(rw, rh, limit.clamp(640, 4096));
            (cw, ch, cw < rw || ch < rh)
        } else {
            (rw, rh, false)
        };
        if turns == 0 && !resized && jpeg_quality.is_none() {
            return Ok(None);
        }
        let canvas = doc
            .create_element("canvas")
            .map_err(|_| ())?
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .map_err(|_| ())?;
        canvas.set_width(tw);
        canvas.set_height(th);
        let ctx = canvas
            .get_context("2d")
            .map_err(|_| ())?
            .ok_or(())?
            .dyn_into::<web_sys::CanvasRenderingContext2d>()
            .map_err(|_| ())?;
        if jpeg_quality.is_some() {
            // Matte semi-transparent pixels over opaque white before JPEG encoding.
            ctx.set_fill_style_str("white");
            ctx.fill_rect(0.0, 0.0, f64::from(tw), f64::from(th));
        }
        ctx.save();
        let _ = ctx.translate(f64::from(tw) * 0.5, f64::from(th) * 0.5);
        if turns != 0 {
            let _ = ctx.rotate(f64::from(turns) * std::f64::consts::FRAC_PI_2);
        }
        let (dw, dh) = if turns % 2 == 1 {
            (f64::from(th), f64::from(tw))
        } else {
            (f64::from(tw), f64::from(th))
        };
        ctx.draw_image_with_image_bitmap_and_dw_and_dh(&bitmap.0, -dw * 0.5, -dh * 0.5, dw, dh)
            .map_err(|_| ())?;
        ctx.restore();

        let (stem, _) = crate::attachments::split_filename_and_extension(name);
        let base_stem = if stem.is_empty() { "image" } else { stem };
        if let Some(jq) = jpeg_quality {
            let encoded = canvas_to_jpeg_bytes(&canvas, f64::from(jq.clamp(0.45, 0.96)))
                .await
                .ok_or(())?;
            if turns == 0 && encoded.len() >= bytes.len() {
                return Ok(None);
            }
            Ok(Some((
                format!("{base_stem}.jpg"),
                "image/jpeg".to_string(),
                encoded,
            )))
        } else {
            let encoded = canvas_to_png_bytes(&canvas).await.ok_or(())?;
            if turns == 0 && encoded.len() >= bytes.len() {
                return Ok(None);
            }
            Ok(Some((
                format!("{base_stem}.png"),
                "image/png".to_string(),
                encoded,
            )))
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn make_thumbnail_data_uri_wasm_async(
    mime: &str,
    bytes: &[u8],
    max_dim: u32,
) -> Option<String> {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        m.as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
    ) || bytes.is_empty()
    {
        return None;
    }
    nsh_core::prelude::next_frame().await;
    if bytes.len() <= 1_536 * 1024 {
        return Some(bytes_to_data_uri_budgeted_wasm(&m, bytes).await);
    }
    match web_avatar::make_thumbnail_web_canvas(bytes, &m, max_dim).await {
        Ok(Some((out_mime, out_bytes))) => {
            return Some(bytes_to_data_uri_budgeted_wasm(&out_mime, &out_bytes).await);
        }
        Ok(None) => {
            // Browser Canvas succeeded and confirmed no downscale is needed; keep original bytes.
            return Some(bytes_to_data_uri_budgeted_wasm(&m, bytes).await);
        }
        Err(()) => {}
    }
    web_avatar::make_thumbnail_cooperative(&m, bytes, max_dim).await
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn transform_staged_image_bytes_wasm_async(
    bytes: &[u8],
    name: &str,
    mime: &str,
    max_dim: Option<u32>,
    quarter_turns_cw: u8,
    jpeg_quality: Option<f32>,
) -> Option<(String, String, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let low_name = name.trim().to_ascii_lowercase();
    if m == "image/gif" || low_name.ends_with(".gif") {
        return None;
    }
    let turns = quarter_turns_cw % 4;
    if turns == 0 && max_dim.is_none() && jpeg_quality.is_none() {
        return None;
    }
    if let Ok(res) =
        web_avatar::transform_staged_image_web_canvas(bytes, name, &m, max_dim, turns, jpeg_quality)
            .await
    {
        // `Ok(Some(..))` = encoded via Canvas; `Ok(None)` = Canvas confirmed original bytes are
        // already optimal (do NOT fall through to synchronous software re-encode!).
        return res;
    }
    // Software fallback strictly bounded by `check_wasm_sync_fallback_bounds` + frame yield.
    nsh_core::prelude::next_frame().await;
    check_wasm_sync_fallback_bounds(bytes)?;
    transform_staged_image_bytes(bytes, name, &m, max_dim, turns, jpeg_quality)
}

#[derive(Debug, Clone)]
pub struct VideoPosterResult {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

#[cfg(not(target_arch = "wasm32"))]
fn finalize_native_video_poster(
    raw: oarchat_nshm::ExtractedVideoPoster,
    max_dim: u32,
) -> Option<VideoPosterResult> {
    match raw {
        oarchat_nshm::ExtractedVideoPoster::Encoded {
            bytes,
            mime,
            width,
            height,
        } => {
            if bytes.is_empty() || width == 0 || height == 0 {
                return None;
            }
            Some(VideoPosterResult {
                bytes,
                mime,
                width,
                height,
            })
        }
        oarchat_nshm::ExtractedVideoPoster::Rgba {
            rgba,
            width,
            height,
        } => {
            let (tw, th) = compute_retina_thumbnail_dims(width, height, max_dim.clamp(128, 1280));
            let scaled = if tw < width || th < height {
                downscale_rgba_area(&rgba, width, height, tw, th)
            } else {
                rgba
            };
            let png_bytes = encode_png(tw, th, &scaled, (tw as usize) * (th as usize) * 2)?;
            Some(VideoPosterResult {
                bytes: png_bytes,
                mime: "image/png",
                width: tw,
                height: th,
            })
        }
    }
}

/// Extracts an oriented, non-black cover frame from in-memory video bytes off the UI thread.
pub async fn extract_video_poster_from_bytes_async(
    bytes: std::sync::Arc<Vec<u8>>,
    filename: String,
    mime: String,
    max_dim: u32,
) -> Option<VideoPosterResult> {
    if bytes.is_empty() {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = mime;
        nsh_core::prelude::blocking(move || {
            let raw = oarchat_nshm::extract_video_poster_from_bytes(&bytes, &filename, max_dim)?;
            finalize_native_video_poster(raw, max_dim)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = filename;
        web_avatar::extract_video_poster_from_bytes_web(&bytes, &mime, max_dim).await
    }
}

/// Extracts an oriented, non-black cover frame from a local video file on disk off the UI thread.
#[cfg(not(target_arch = "wasm32"))]
pub async fn extract_video_poster_from_path_async(
    path: std::path::PathBuf,
    max_dim: u32,
) -> Option<VideoPosterResult> {
    nsh_core::prelude::blocking(move || {
        let raw = oarchat_nshm::extract_video_poster_from_path(&path, max_dim)?;
        finalize_native_video_poster(raw, max_dim)
    })
    .await
    .ok()
    .flatten()
}

/// Extracts an oriented, non-black cover frame from a remote HTTP/HTTPS video URL via
/// platform-native HTTP Range requests (never downloading the full video file).
pub async fn extract_video_poster_from_url_async(
    url: String,
    bearer_token: Option<String>,
    max_dim: u32,
) -> Option<VideoPosterResult> {
    if url.trim().is_empty() {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::prelude::blocking(move || {
            let raw = oarchat_nshm::extract_video_poster_from_url(
                &url,
                bearer_token.as_deref(),
                max_dim,
            )?;
            finalize_native_video_poster(raw, max_dim)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(target_arch = "wasm32")]
    {
        if bearer_token.is_some() {
            // HTML `<video>` cannot attach custom `Authorization` headers; only presigned
            // direct URLs can be probed directly in the browser.
            return None;
        }
        web_avatar::extract_video_poster_from_url_web(&url, true, max_dim).await
    }
}

/// Decodes, EXIF-orients/strips, downscales, and re-encodes a notebook image
/// (original `<= max_orig_edge` + thumbnail `<= max_thumb_edge`) on WebAssembly
/// without blocking the main thread: uses async off-main-thread browser
/// `createImageBitmap` + `canvas.toBlob("image/png")` first, falling back to
/// row-sliced `<= 3.5ms` cooperative PNG transcoding.
#[cfg(target_arch = "wasm32")]
pub async fn transcode_notebook_image_web_async(
    bytes: &[u8],
    max_orig_edge: u32,
    max_thumb_edge: u32,
) -> Option<(Vec<u8>, u32, u32, Vec<u8>, u32, u32)> {
    if bytes.is_empty() {
        return None;
    }
    // Fail-closed pre-check of compressed header dimensions BEFORE calling browser
    // `createImageBitmap` so a decompression-bomb or malformed/oversized header
    // cannot bypass dimension bounds and OOM the WebAssembly tab.
    let sz = imagesize::blob_size(bytes).ok()?;
    let (w, h) = (
        u32::try_from(sz.width).ok()?,
        u32::try_from(sz.height).ok()?,
    );
    check_bounds(w, h)?;
    if let Some(res) =
        web_avatar::transcode_notebook_image_web_canvas(bytes, max_orig_edge, max_thumb_edge).await
    {
        return Some(res);
    }
    web_avatar::transcode_notebook_image_cooperative(bytes, max_orig_edge, max_thumb_edge).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_encoder_emits_iso18004_finder_timing_and_svg() {
        let mat = encode_qr_matrix(b"https://oarchat.com/invite/#code=F5D2PUGT");
        assert!(mat.len() >= 29);
        // Top-left 7x7 finder perimeter is dark
        assert!(mat[0][0] && mat[0][6] && mat[6][0] && mat[6][6] && mat[3][3]);
        // Separator around finder is light
        assert!(!mat[7][0] && !mat[0][7]);
        // Timing pattern alternates
        assert!(mat[6][8] && !mat[6][9] && mat[6][10]);
        let svg = encode_qr_svg("https://oarchat.com/invite/#code=F5D2PUGT");
        assert!(
            svg.starts_with("<svg") && svg.contains("<path") && svg.contains("h7v1h-7z"),
            "QR SVG must emit a single merged crispEdges path including 7-module finder runs"
        );

        // Version 7–9 supports longer self-hosted invite URLs (> 134 bytes) without truncation,
        // and oversized payloads (> 230 bytes) fail closed instead of silently truncating.
        let long_url = format!(
            "https://chat.enterprise-internal.example.com/invite/#code={}",
            "A".repeat(120)
        );
        assert!(long_url.len() > 134 && long_url.len() <= 230);
        let long_mat = try_encode_qr_matrix(long_url.as_bytes()).expect("version 7-9 matrix");
        assert!(long_mat.len() >= 45);
        assert!(try_encode_qr_svg(&"X".repeat(260)).is_none());
    }

    #[test]
    fn sha256_matches_standard_vector() {
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn thumbhash_decodes_into_valid_png_data_uri() {
        // Known valid ThumbHash sample (12 bytes base64)
        let uri = thumbhash_to_png_data_uri("1QcSHQRnh493V4dIh4eXh1h4kJUI")
            .expect("valid thumbhash png uri");
        assert!(uri.starts_with("data:image/png;base64,"));
        let b64 = uri.strip_prefix("data:image/png;base64,").unwrap();
        let raw = BASE64_STD.decode(b64).unwrap();
        assert!(probe_image_dimensions(&raw).is_some());
    }

    #[test]
    fn avatar_cropper_produces_square_png() {
        let rgba = vec![120u8; 16 * 12 * 4];
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 16, 12);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        let cropped = crop_png_avatar(&png_bytes, 1.5, 0.25, -0.25, 128).expect("cropped png");
        assert_eq!(probe_image_dimensions(&cropped), Some((128, 128)));
        let rotated = crop_avatar_to_png(&png_bytes, 1.0, 0.0, 0.0, 1, 128).expect("rotated png");
        assert_eq!(probe_image_dimensions(&rotated), Some((128, 128)));

        // JPEG decode + crop + rotation support
        let jpg = include_bytes!("../../oarchat-ui/assets/ui/avatar-su.jpg");
        let jpg_cropped = crop_avatar_to_png(jpg, 1.25, 0.1, -0.1, 1, 256).expect("cropped jpeg");
        assert_eq!(probe_image_dimensions(&jpg_cropped), Some((256, 256)));
        assert!(jpg_cropped.len() <= 2 * 1024 * 1024);

        // Built-in warm ceramic portrait SVG -> 512x512 PNG rasterization
        let preset_png = rasterize_svg_to_png(oarchat_theme::PRESET_AVATARS[0].svg_markup(), 512)
            .expect("rasterize preset svg");
        assert_eq!(probe_image_dimensions(&preset_png), Some((512, 512)));
        assert!(preset_png.len() <= 2 * 1024 * 1024);
        let v7_payload =
            "https://chat.selfhosted.example/invite/#code=".to_string() + &"A".repeat(100);
        let v7 = try_encode_qr_matrix(v7_payload.as_bytes()).expect("V7 QR matrix");
        assert_eq!(v7.len(), 45, "Version 7 QR must be 45x45");
        // Verify edge alignment patterns centered on timing row 6 / col 6: (6, 22) and (22, 6)
        for (ar, ac) in [(6usize, 22usize), (22usize, 6usize), (22usize, 22usize)] {
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let r = (ar as isize + dr) as usize;
                    let c = (ac as isize + dc) as usize;
                    let expected = dr.abs() == 2 || dc.abs() == 2 || (dr == 0 && dc == 0);
                    assert_eq!(
                        v7[r][c], expected,
                        "V7 alignment pattern mismatch at ({r}, {c}) for center ({ar}, {ac})"
                    );
                }
            }
        }
    }

    #[test]
    fn upload_mime_magic_bytes_extension_and_thumbnail_parity() {
        assert_eq!(
            detect_mime_from_magic_bytes(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some("image/png")
        );
        assert_eq!(
            detect_mime_from_magic_bytes(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_mime_from_magic_bytes(b"GIF89a..."),
            Some("image/gif")
        );
        assert_eq!(
            detect_mime_from_magic_bytes(b"RIFF\x00\x00\x00\x00WEBP"),
            Some("image/webp")
        );
        assert_eq!(
            detect_mime_from_magic_bytes(b"\x00\x00\x00\x18ftypisom"),
            Some("video/mp4")
        );
        assert_eq!(
            detect_mime_from_magic_bytes(b"\x00\x00\x00\x14ftypqt  "),
            Some("video/quicktime")
        );
        for (hdr, expected) in [
            (&b"\x00\x00\x00\x18ftypiso5"[..], "video/mp4"),
            (&b"\x00\x00\x00\x18ftyphvc1"[..], "video/mp4"),
            (&b"\x00\x00\x00\x18ftyphev1"[..], "video/mp4"),
            (&b"\x00\x00\x00\x18ftyp3gp6"[..], "video/mp4"),
            (&b"\x00\x00\x00\x18ftyp3g2a"[..], "video/3gpp2"),
            (&b"FLV\x01\x05\x00\x00\x00\x09"[..], "video/x-flv"),
            (
                &[
                    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00,
                    0x62, 0xCE, 0x6C,
                ][..],
                "video/x-ms-wmv",
            ),
        ] {
            assert_eq!(detect_mime_from_magic_bytes(hdr), Some(expected));
        }
        assert_eq!(
            detect_mime_from_magic_bytes(b"%PDF-1.7\n"),
            Some("application/pdf")
        );
        assert_eq!(
            normalize_upload_mime("application/octet-stream", "clip.mp4", b""),
            "video/mp4"
        );
        assert_eq!(
            normalize_upload_mime("binary/octet-stream", "cam.mts", b""),
            "video/mp2t"
        );
        assert_eq!(
            normalize_upload_mime("application/octet-stream", "app.ts", b""),
            "text/typescript"
        );
        assert_eq!(
            normalize_upload_mime("video/x-m4v", "movie.m4v", b""),
            "video/mp4"
        );
        assert_eq!(
            normalize_upload_mime("image/pjpeg", "photo.jpg", b""),
            "image/jpeg"
        );
        assert_eq!(
            normalize_upload_mime("audio/x-m4a", "voice.m4a", b""),
            "audio/mp4"
        );
        assert_eq!(
            normalize_upload_mime("application/octet-stream", "clip.ogv", b"OggS\x00\x02"),
            "video/ogg"
        );
        assert_eq!(
            normalize_upload_mime("invalid mime\r\n", "clip.webm", b""),
            "video/webm"
        );
        assert_eq!(
            normalize_upload_mime("not-a-mime", "unknown.xyz", b""),
            "application/octet-stream"
        );
        assert_eq!(
            normalize_upload_mime("", "deck.mov", b""),
            "video/quicktime"
        );
        assert_eq!(
            normalize_upload_mime(
                "application/octet-stream",
                "proposal.docx",
                &[b'P', b'K', 0x03, 0x04, 0x14, 0x00]
            ),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert_eq!(extension_for_mime("video/mp4"), Some("mp4"));
        assert_eq!(extension_for_mime("image/jpeg"), Some("jpg"));

        let jpg = include_bytes!("../../oarchat-ui/assets/ui/avatar-su.jpg");
        let uri = make_thumbnail_data_uri("image/jpeg", jpg, 160).expect("thumbnail data uri");
        assert!(uri.starts_with("data:image/"));
    }

    #[test]
    fn rotated_crop_source_rect_and_svg_strip_match_full_render() {
        // 1. Source-rect mapping for 90° CCW, 180°, 270° CCW on non-square image (100x60)
        // Top-left crop in rotated space (pan_x = -1, pan_y = -1, zoom = 3 => side = 20)
        assert_eq!(
            compute_rotated_crop_source_rect(100, 60, 3.0, -1.0, -1.0, 0),
            Some((0.0, 0.0, 20.0, 0))
        );
        // 90° CCW: rotated top-left corresponds to source top-right (sx=80, sy=0)
        assert_eq!(
            compute_rotated_crop_source_rect(100, 60, 3.0, -1.0, -1.0, 1),
            Some((80.0, 0.0, 20.0, 1))
        );
        // 180°: rotated top-left corresponds to source bottom-right (sx=80, sy=40)
        assert_eq!(
            compute_rotated_crop_source_rect(100, 60, 3.0, -1.0, -1.0, 2),
            Some((80.0, 40.0, 20.0, 2))
        );
        // 270° CCW: rotated top-left corresponds to source bottom-left (sx=0, sy=40)
        assert_eq!(
            compute_rotated_crop_source_rect(100, 60, 3.0, -1.0, -1.0, 3),
            Some((0.0, 40.0, 20.0, 3))
        );

        // 2. Direct rotated resampling matches 90° CCW orientation (top-right red -> top-left red)
        let (w, h) = (8u32, 4u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                rgba[i..i + 4].copy_from_slice(if x >= 4 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let src_png = encode_png(w, h, &rgba, 512).expect("encode test png");
        let rotated_png = crop_avatar_to_png(&src_png, 1.0, 0.0, -1.0, 1, 64).expect("crop 90ccw");
        let (rw, rh, rrgba) = decode_png_rgba(&rotated_png).expect("decode rotated png");
        assert_eq!((rw, rh), (64, 64));
        // Top half of 90° CCW rotated output must come from the red right half of source.
        assert!(
            rrgba[0] > 200 && rrgba[2] < 50,
            "top-left pixel should be red"
        );

        // 3. Cooperative node-by-node SVG rendering matches full-frame render byte-for-byte
        let svg = oarchat_theme::PRESET_AVATARS[0].svg_markup();
        let full_png = rasterize_svg_to_png(svg, 128).expect("full svg render");
        let (_, _, full_rgba) = decode_png_rgba(&full_png).expect("decode full svg png");
        let tree = resvg::usvg::Tree::from_str(
            svg,
            &resvg::usvg::Options::default(),
            &resvg::usvg::Resolvers::default(),
        )
        .unwrap();
        let sz = tree.size();
        let tf = tiny_skia::Transform::from_scale(128.0 / sz.width(), 128.0 / sz.height());
        let mut pm = tiny_skia::Pixmap::new(128, 128).unwrap();
        for node in tree.root().children() {
            render_svg_child_node(node, tf, &mut pm.as_mut());
        }
        let mut node_rgba = pm.take();
        unpremultiply_rgba_slice(&mut node_rgba);
        assert_eq!(
            node_rgba, full_rgba,
            "cooperative node-by-node SVG render must match full-frame RGBA byte-for-byte"
        );
    }

    #[test]
    fn retina_thumbnail_dims_area_downscale_and_exif_orientation() {
        // 1. Retina bounding dims + short-side floor for tall/long screenshots
        assert_eq!(
            compute_retina_thumbnail_dims(4000, 3000, RETINA_PREVIEW_MAX_DIM),
            (960, 720)
        );
        assert_eq!(
            compute_retina_thumbnail_dims(1290, 2796, RETINA_PREVIEW_MAX_DIM),
            (480, 1040)
        );
        assert_eq!(
            compute_retina_thumbnail_dims(1200, 4800, RETINA_PREVIEW_MAX_DIM),
            (480, 1920)
        );
        assert_eq!(
            compute_retina_thumbnail_dims(512, 512, RETINA_PREVIEW_MAX_DIM),
            (512, 512)
        );
        assert_eq!(compute_retina_thumbnail_dims(1200, 800, 200), (200, 133));

        // 2. Area-average downscale averages alternating black/white columns cleanly (~128),
        //    proving zero nearest-neighbor aliasing.
        let (sw, sh) = (16u32, 16u32);
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        for y in 0..sh as usize {
            for x in 0..sw as usize {
                let v = if x % 2 == 0 { 0u8 } else { 255u8 };
                let i = (y * sw as usize + x) * 4;
                src[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let dst = downscale_rgba_area(&src, sw, sh, 4, 4);
        for px in dst.as_chunks::<4>().0 {
            assert!(
                (120..=135).contains(&px[0]) && px[3] == 255,
                "area downscale must average alternating stripes to mid-gray, got {:?}",
                px
            );
        }

        // 3. EXIF Orientation=6 (90 deg CW) parser swaps dimensions in `probe_image_dimensions`
        //    and rotates pixels in `apply_exif_orientation`.
        let exif_payload: &[u8] = &[
            b'E', b'x', b'i', b'f', 0x00, 0x00, // Exif header
            b'M', b'M', 0x00, 0x2A, // Big-endian TIFF
            0x00, 0x00, 0x00, 0x08, // IFD0 offset
            0x00, 0x01, // 1 entry
            0x01, 0x12, // Orientation tag
            0x00, 0x03, // SHORT
            0x00, 0x00, 0x00, 0x01, // count = 1
            0x00, 0x06, 0x00, 0x00, // value = 6 (90 CW)
            0x00, 0x00, 0x00, 0x00,
        ];
        let seg_len = (exif_payload.len() + 2) as u16;
        let mut fake_jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        fake_jpg.extend_from_slice(&seg_len.to_be_bytes());
        fake_jpg.extend_from_slice(exif_payload);
        fake_jpg.extend_from_slice(&[0xFF, 0xD9]);
        assert_eq!(read_jpeg_exif_orientation(&fake_jpg), Some(6));

        let mut raw = vec![0u8; 4 * 2 * 4]; // 4x2: top row red, bottom row blue
        for x in 0..4 {
            raw[x * 4..x * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);
            raw[(4 + x) * 4..(4 + x) * 4 + 4].copy_from_slice(&[0, 0, 255, 255]);
        }
        let (ow, oh, rot) = apply_exif_orientation(4, 2, &raw, 6);
        assert_eq!((ow, oh), (2, 4));
        // 90 deg CW: top row (red) becomes right column (x=1), bottom row (blue) becomes left column (x=0).
        assert_eq!(&rot[0..4], &[0, 0, 255, 255]);
        assert_eq!(&rot[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn u15_wasm_sync_fallback_bounds_rejects_oversized_bytes_and_dims() {
        let jpg = include_bytes!("../../oarchat-ui/assets/ui/avatar-su.jpg");
        assert!(
            check_wasm_sync_fallback_bounds(jpg).is_some(),
            "small valid JPEG must pass wasm sync fallback bounds"
        );
        assert!(check_wasm_sync_fallback_bounds(&[]).is_none());

        // Minimal PNG header (IHDR) helper for boundary dimension checks.
        let fake_png_hdr = |w: u32, h: u32| -> Vec<u8> {
            let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            b.extend_from_slice(&13u32.to_be_bytes());
            b.extend_from_slice(b"IHDR");
            b.extend_from_slice(&w.to_be_bytes());
            b.extend_from_slice(&h.to_be_bytes());
            b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
            b
        };
        assert_eq!(
            check_wasm_sync_fallback_bounds(&fake_png_hdr(2048, 2048)),
            Some((2048, 2048))
        );
        assert_eq!(
            check_wasm_sync_fallback_bounds(&fake_png_hdr(2049, 100)),
            None,
            "width > 2048 must be rejected on wasm sync fallback path"
        );
        assert_eq!(
            check_wasm_sync_fallback_bounds(&fake_png_hdr(100, 2049)),
            None,
            "height > 2048 must be rejected on wasm sync fallback path"
        );
        let mut oversized = fake_png_hdr(64, 64);
        oversized.resize(WASM_SYNC_FALLBACK_MAX_BYTES + 1, 0);
        assert_eq!(
            check_wasm_sync_fallback_bounds(&oversized),
            None,
            "payload > 4 MiB must be rejected on wasm sync fallback path"
        );
    }

    #[test]
    fn avatar_crop_screen_pan_matches_preview_layout_pixels_one_to_one() {
        let frame_sz = 160.0f32;
        for (dims, zoom, turns) in [
            ((1000u32, 1000u32), 2.0f32, 0i32),
            ((1600u32, 800u32), 1.5f32, 0i32),
            ((1600u32, 800u32), 1.5f32, 1i32),
            ((800u32, 1600u32), 2.5f32, 3i32),
        ] {
            let before =
                compute_avatar_crop_preview_layout(Some(dims), frame_sz, zoom, 0.0, 0.0, turns);
            let (nx, ny) = apply_avatar_crop_screen_pan(
                Some(dims),
                frame_sz,
                zoom,
                0.0,
                0.0,
                turns,
                24.0,
                -18.0,
            );
            let after =
                compute_avatar_crop_preview_layout(Some(dims), frame_sz, zoom, nx, ny, turns);
            assert!(
                ((after.left - before.left) - 24.0).abs() < 0.05,
                "horizontal drag must track finger 1:1 for dims={dims:?} zoom={zoom} turns={turns}: before={} after={}",
                before.left,
                after.left
            );
            assert!(
                ((after.top - before.top) - (-18.0)).abs() < 0.05,
                "vertical drag must track finger 1:1 for dims={dims:?} zoom={zoom} turns={turns}: before={} after={}",
                before.top,
                after.top
            );
        }
        // Square at zoom=1.0 has no pan slack and must remain centered; non-finite input is ignored.
        assert_eq!(
            apply_avatar_crop_screen_pan(Some((800, 800)), frame_sz, 1.0, 0.0, 0.0, 0, 40.0, -40.0),
            (0.0, 0.0)
        );
        assert_eq!(
            apply_avatar_crop_screen_pan(
                Some((1000, 1000)),
                frame_sz,
                2.0,
                0.2,
                -0.3,
                0,
                f32::NAN,
                f32::INFINITY
            ),
            (0.2, -0.3)
        );
    }
}
