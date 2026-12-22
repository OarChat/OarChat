use std::f32::consts::PI;

macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) -> $r { $b })+
    };
}

fns! {
    pub fn rgba_to_thumb_hash(w: usize, h: usize, rgba: &[u8]) -> Option<Vec<u8>> => {
        if w == 0 || h == 0 || w > 100 || h > 100 || rgba.len() != w * h * 4 { return None; }
        let (mut ar, mut ag, mut ab, mut aa) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
        let (pixels, _) = rgba.as_chunks::<4>();
        for px in pixels {
            let al = px[3] as f32 / 255.0;
            ar += al / 255.0 * px[0] as f32;
            ag += al / 255.0 * px[1] as f32;
            ab += al / 255.0 * px[2] as f32;
            aa += al;
        }
        if aa > 0.0 { (ar, ag, ab) = (ar / aa, ag / aa, ab / aa); }
        let (n, has_a) = (w * h, aa < (w * h) as f32);
        let (lim, mwh) = (if has_a { 5 } else { 7 }, w.max(h) as f32);
        let (lx, ly) = (((lim * w) as f32 / mwh).round().max(1.0) as usize, ((lim * h) as f32 / mwh).round().max(1.0) as usize);
        let (mut l, mut p, mut q, mut a) = (vec![0.0_f32; n], vec![0.0_f32; n], vec![0.0_f32; n], vec![0.0_f32; n]);
        for (i, px) in pixels.iter().enumerate() {
            let al = px[3] as f32 / 255.0;
            let (r, g, b) = (ar * (1.0 - al) + al / 255.0 * px[0] as f32, ag * (1.0 - al) + al / 255.0 * px[1] as f32, ab * (1.0 - al) + al / 255.0 * px[2] as f32);
            (l[i], p[i], q[i], a[i]) = ((r + g + b) / 3.0, (r + g) / 2.0 - b, r - g, al);
        }
        let enc = |ch: &[f32], nx: usize, ny: usize| -> (f32, Vec<f32>, f32) {
            let (mut dc, mut ac, mut sc, mut fx) = (0.0_f32, Vec::new(), 0.0_f32, vec![0.0_f32; w]);
            for cy in 0..ny {
                for cx in (0..).take_while(|&cx| cx * ny < nx * (ny - cy)) {
                    let mut f = 0.0_f32;
                    for (x, s) in fx.iter_mut().enumerate() { *s = (PI / w as f32 * cx as f32 * (x as f32 + 0.5)).cos(); }
                    for y in 0..h {
                        let (fy, row) = ((PI / h as f32 * cy as f32 * (y as f32 + 0.5)).cos(), &ch[y * w..(y + 1) * w]);
                        for x in 0..w { f += row[x] * fx[x] * fy; }
                    }
                    f /= n as f32;
                    if cx > 0 || cy > 0 { ac.push(f); sc = sc.max(f.abs()); } else { dc = f; }
                }
            }
            if sc > 0.0 { for v in &mut ac { *v = 0.5 + 0.5 / sc * *v; } }
            (dc, ac, sc)
        };
        let ((l_dc, l_ac, l_sc), (p_dc, p_ac, p_sc), (q_dc, q_ac, q_sc)) = (enc(&l, lx.max(3), ly.max(3)), enc(&p, 3, 3), enc(&q, 3, 3));
        let (a_dc, a_ac, a_sc) = if has_a { enc(&a, 5, 5) } else { (1.0, Vec::new(), 1.0) };
        let (qu, land) = (|v: f32, m: f32| v.round().clamp(0.0, m) as u32, w > h);
        let h24 = qu(63.0 * l_dc, 63.0) | (qu(31.5 + 31.5 * p_dc, 63.0) << 6) | (qu(31.5 + 31.5 * q_dc, 63.0) << 12) | (qu(31.0 * l_sc, 31.0) << 18) | if has_a { 1 << 23 } else { 0 };
        let h16 = ((if land { ly } else { lx }) as u16 & 7) | ((qu(63.0 * p_sc, 63.0) as u16) << 3) | ((qu(63.0 * q_sc, 63.0) as u16) << 9) | if land { 1 << 15 } else { 0 };
        let mut hash = vec![h24 as u8, (h24 >> 8) as u8, (h24 >> 16) as u8, h16 as u8, (h16 >> 8) as u8];
        if has_a { hash.push(qu(15.0 * a_dc, 15.0) as u8 | ((qu(15.0 * a_sc, 15.0) as u8) << 4)); }
        for (idx, &v) in l_ac.iter().chain(&p_ac).chain(&q_ac).chain(if has_a { &a_ac[..] } else { &[] }).enumerate() {
            let nib = qu(15.0 * v, 15.0) as u8;
            if idx % 2 == 1 { if let Some(last) = hash.last_mut() { *last |= nib << 4; } } else { hash.push(nib); }
        }
        Some(hash)
    };
}
#[cfg(test)]
pub fn thumb_hash_to_rgba(hash: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if hash.len() < 5 {
        return None;
    }
    let header24 = (hash[0] as u32) | ((hash[1] as u32) << 8) | ((hash[2] as u32) << 16);
    let header16 = (hash[3] as u16) | ((hash[4] as u16) << 8);
    let l_dc = (header24 & 63) as f32 / 63.0;
    let p_dc = ((header24 >> 6) & 63) as f32 / 31.5 - 1.0;
    let q_dc = ((header24 >> 12) & 63) as f32 / 31.5 - 1.0;
    let l_scale = ((header24 >> 18) & 31) as f32 / 31.0;
    let has_alpha = (header24 >> 23) != 0;
    let p_scale = ((header16 >> 3) & 63) as f32 / 63.0;
    let q_scale = ((header16 >> 9) & 63) as f32 / 63.0;
    let is_landscape = (header16 >> 15) != 0;
    let lx_raw = if is_landscape {
        if has_alpha { 5 } else { 7 }
    } else {
        (header16 & 7) as usize
    };
    let ly_raw = if is_landscape {
        (header16 & 7) as usize
    } else if has_alpha {
        5
    } else {
        7
    };
    if lx_raw == 0 || ly_raw == 0 {
        return None;
    }
    let lx = lx_raw.max(3);
    let ly = ly_raw.max(3);
    if has_alpha && hash.len() < 6 {
        return None;
    }
    let a_dc = if has_alpha {
        (hash[5] & 15) as f32 / 15.0
    } else {
        1.0
    };
    let a_scale = if has_alpha {
        (hash[5] >> 4) as f32 / 15.0
    } else {
        1.0
    };

    let ac_start = if has_alpha { 6 } else { 5 };
    let mut ac_index = 0usize;
    let mut decode_channel = |nx: usize, ny: usize, scale: f32| -> Option<Vec<f32>> {
        let mut ac = Vec::new();
        for cy in 0..ny {
            let mut cx = if cy > 0 { 0 } else { 1 };
            while cx * ny < nx * (ny - cy) {
                let byte_idx = ac_start + (ac_index >> 1);
                let byte = *hash.get(byte_idx)?;
                let nibble = (byte >> ((ac_index & 1) << 2)) & 15;
                ac.push((nibble as f32 / 7.5 - 1.0) * scale);
                ac_index += 1;
                cx += 1;
            }
        }
        Some(ac)
    };

    let l_ac = decode_channel(lx, ly, l_scale)?;
    let p_ac = decode_channel(3, 3, p_scale)?;
    let q_ac = decode_channel(3, 3, q_scale)?;
    let a_ac = if has_alpha {
        decode_channel(5, 5, a_scale)?
    } else {
        Vec::new()
    };

    let ratio = lx_raw as f32 / ly_raw as f32;
    let w = if ratio > 1.0 {
        32
    } else {
        (32.0 * ratio).round().clamp(1.0, 32.0) as usize
    };
    let h = if ratio > 1.0 {
        (32.0 / ratio).round().clamp(1.0, 32.0) as usize
    } else {
        32
    };

    let mut rgba = vec![0u8; w * h * 4];
    let mut fx = vec![0.0_f32; lx.max(5)];
    let mut fy = vec![0.0_f32; ly.max(5)];
    for y in 0..h {
        for x in 0..w {
            let mut l = l_dc;
            let mut p = p_dc;
            let mut q = q_dc;
            let mut a = a_dc;

            for (cx, slot) in fx.iter_mut().enumerate().take(lx.max(5)) {
                *slot = (PI / w as f32 * (x as f32 + 0.5) * cx as f32).cos();
            }
            for (cy, slot) in fy.iter_mut().enumerate().take(ly.max(5)) {
                *slot = (PI / h as f32 * (y as f32 + 0.5) * cy as f32).cos();
            }

            let mut j = 0;
            for (cy, &fy_val) in fy.iter().enumerate().take(ly) {
                let fy2 = fy_val * 2.0;
                let mut cx = if cy > 0 { 0 } else { 1 };
                while cx * ly < lx * (ly - cy) {
                    l += l_ac[j] * fx[cx] * fy2;
                    j += 1;
                    cx += 1;
                }
            }

            let mut jp = 0;
            let mut jq = 0;
            for (cy, &fy_val) in fy.iter().enumerate().take(3) {
                let fy2 = fy_val * 2.0;
                let mut cx = if cy > 0 { 0 } else { 1 };
                while cx < 3 - cy {
                    let f = fx[cx] * fy2;
                    p += p_ac[jp] * f;
                    q += q_ac[jq] * f;
                    jp += 1;
                    jq += 1;
                    cx += 1;
                }
            }

            if has_alpha {
                let mut ja = 0;
                for (cy, &fy_val) in fy.iter().enumerate().take(5) {
                    let fy2 = fy_val * 2.0;
                    let mut cx = if cy > 0 { 0 } else { 1 };
                    while cx < 5 - cy {
                        a += a_ac[ja] * fx[cx] * fy2;
                        ja += 1;
                        cx += 1;
                    }
                }
            }

            let b = l - 2.0 / 3.0 * p;
            let r = (3.0 * l - b + q) / 2.0;
            let g = r - q;
            let base = (x + y * w) * 4;
            rgba[base] = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[base + 1] = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[base + 2] = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[base + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Some((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_dominant_color_and_aspect_ratio() {
        // 32x16 solid Signal Cobalt (#2563EB) landscape image
        let w = 32;
        let h = 16;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for _ in 0..(w * h) {
            rgba.extend_from_slice(&[0x25, 0x63, 0xEB, 0xFF]);
        }
        let hash = rgba_to_thumb_hash(w, h, &rgba).expect("encode");
        assert!(hash.len() >= 15 && hash.len() <= 30, "len={}", hash.len());
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &hash);
        assert_eq!(b64, "34IBBICXmGeIh4h3iIB4h7BweA==");

        let (dw, dh, decoded) = thumb_hash_to_rgba(&hash).expect("decode");
        assert!(dw > dh, "landscape preserved: {dw}x{dh}");
        let center = ((dh / 2) * dw + (dw / 2)) * 4;
        let (r, g, b, a) = (
            decoded[center] as i32,
            decoded[center + 1] as i32,
            decoded[center + 2] as i32,
            decoded[center + 3] as i32,
        );
        assert!((r - 0x25).abs() <= 14, "r={r}");
        assert!((g - 0x63).abs() <= 14, "g={g}");
        assert!((b - 0xEB).abs() <= 14, "b={b}");
        assert_eq!(a, 255);
    }

    #[test]
    fn handles_transparent_portrait_image() {
        let w = 16;
        let h = 32;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for _ in 0..w {
                let alpha = if y < h / 2 { 255 } else { 0 };
                rgba.extend_from_slice(&[220, 60, 40, alpha]);
            }
        }
        let hash = rgba_to_thumb_hash(w, h, &rgba).expect("encode alpha");
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &hash);
        assert_eq!(b64, "GjuDAwBYhoCIl4eHgHcIh4eHj4iIWIg=");
        let (dw, dh, decoded) = thumb_hash_to_rgba(&hash).expect("decode alpha");
        assert!(dh > dw, "portrait preserved: {dw}x{dh}");
        assert!(decoded[3] > 180, "top opaque: {}", decoded[3]);
        assert!(
            decoded[(dh - 1) * dw * 4 + 3] < 80,
            "bottom transparent: {}",
            decoded[(dh - 1) * dw * 4 + 3]
        );
    }

    #[test]
    fn preserves_tall_long_screenshot_aspect_ratio() {
        // 5x32 tall screenshot (1:6.4) with warm amber top and deep navy bottom
        let w = 5;
        let h = 32;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for _ in 0..w {
                if y < h / 2 {
                    rgba.extend_from_slice(&[240, 170, 50, 255]);
                } else {
                    rgba.extend_from_slice(&[25, 45, 95, 255]);
                }
            }
        }
        let hash = rgba_to_thumb_hash(w, h, &rgba).expect("encode tall");
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &hash);
        assert_eq!(b64, "WjkSiQ6Ij4iIhYh5iI+H+Hg=");
        let (dw, dh, decoded) = thumb_hash_to_rgba(&hash).expect("decode tall");
        assert_eq!(dh, 32);
        assert!(dw <= 10, "tall aspect preserved: {dw}x{dh}");
        let top = (dw / 2) * 4;
        let bot = ((dh - 1) * dw + (dw / 2)) * 4;
        assert!(decoded[top] > decoded[bot], "top warmer than bottom");
        assert!(decoded[bot + 2] > decoded[top + 2], "bottom bluer than top");
    }
}
