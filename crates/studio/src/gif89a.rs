//! Dependency-free, photographic-quality GIF89a encoder:
//! - Per-frame 256-color Median-Cut adaptive palette quantization
//! - Floyd-Steinberg error-diffusion dithering (zero harsh banding!)
//! - Variable-width LZW compression with automatic 12-bit dictionary reset
//! - `NETSCAPE2.0` infinite-loop extension for crisp, smooth animated previews.

use std::fs;
use std::path::Path;

/// Encodes a sequence of opaque RGBA8 frames (`width × height`) into a standard looping GIF89a file.
/// `delay_cs` is frame delay in centiseconds (e.g., `8` = 80 ms ≈ 12.5 FPS).
pub fn encode_gif89a_to_file(
    path: &Path,
    width: u16,
    height: u16,
    frames_rgba: &[Vec<u8>],
    delay_cs: u16,
) -> Result<(), String> {
    let bytes = encode_gif89a_bytes(width, height, frames_rgba, delay_cs)?;
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("Create GIF dir failed: {e}"))?;
    }
    fs::write(path, bytes).map_err(|e| format!("Write GIF failed: {e}"))
}

pub fn encode_gif89a_bytes(
    width: u16,
    height: u16,
    frames_rgba: &[Vec<u8>],
    delay_cs: u16,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || frames_rgba.is_empty() {
        return Err("Empty GIF input".into());
    }
    let expected = (width as usize) * (height as usize) * 4;
    for f in frames_rgba {
        if f.len() != expected {
            return Err("GIF frame RGBA size mismatch".into());
        }
    }

    let mut out = Vec::with_capacity(frames_rgba.len() * (width as usize * height as usize / 2));

    // GIF89a Header
    out.extend_from_slice(b"GIF89a");
    // Logical Screen Descriptor (no global color table — each frame gets its own optimal 256-color table!)
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0x70); // Color Resolution = 8-bit, no global color table
    out.push(0x00); // Background Color Index
    out.push(0x00); // Pixel Aspect Ratio

    // NETSCAPE2.0 Application Extension (infinite loop)
    out.extend_from_slice(&[
        0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03,
        0x01, 0x00, 0x00, 0x00,
    ]);

    let delay = delay_cs.max(4);
    for frame in frames_rgba {
        let palette = build_median_cut_palette(frame);
        let indices = quantize_floyd_steinberg(frame, width as usize, height as usize, &palette);

        // Graphic Control Extension
        out.push(0x21);
        out.push(0xF9);
        out.push(0x04);
        out.push(0x04); // Disposal = 1 (do not dispose), no transparency
        out.extend_from_slice(&delay.to_le_bytes());
        out.push(0x00);
        out.push(0x00);

        // Image Descriptor (with 256-entry Local Color Table: 0x87 = LCT flag | size=7 => 2^(7+1)=256)
        out.push(0x2C);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.push(0x87);

        // Local Color Table (256 × RGB)
        for rgb in &palette {
            out.extend_from_slice(rgb);
        }

        // LZW Minimum Code Size = 8
        out.push(8);
        let lzw = lzw_encode_8bit(&indices);
        for chunk in lzw.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
        out.push(0x00); // Block terminator
    }

    // GIF Trailer
    out.push(0x3B);
    Ok(out)
}

/// Computes an optimal 256-color RGB palette using Median-Cut on sampled pixels.
fn build_median_cut_palette(rgba: &[u8]) -> [[u8; 3]; 256] {
    let pixel_count = rgba.len() / 4;
    let step = (pixel_count / 16_384).max(1);
    let mut samples: Vec<[u8; 3]> = Vec::with_capacity((pixel_count / step).min(20_000));
    let mut i = 0;
    while i < pixel_count {
        let off = i * 4;
        samples.push([rgba[off], rgba[off + 1], rgba[off + 2]]);
        i += step;
    }
    if samples.is_empty() {
        return [[0, 0, 0]; 256];
    }

    let mut boxes: Vec<Vec<[u8; 3]>> = Vec::with_capacity(256);
    boxes.push(samples);

    while boxes.len() < 256 {
        // Split box with largest channel range (weighted by count > 1)
        let mut best_idx = None;
        let mut best_score: u32 = 0;
        let mut best_ch = 0usize;

        for (bi, b) in boxes.iter().enumerate() {
            if b.len() < 2 {
                continue;
            }
            let (mut min_r, mut max_r) = (255u8, 0u8);
            let (mut min_g, mut max_g) = (255u8, 0u8);
            let (mut min_b, mut max_b) = (255u8, 0u8);
            for &[r, g, bl] in b {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_g = min_g.min(g);
                max_g = max_g.max(g);
                min_b = min_b.min(bl);
                max_b = max_b.max(bl);
            }
            let rr = (max_r - min_r) as u32;
            let rg = (max_g - min_g) as u32;
            let rb = (max_b - min_b) as u32;
            let (ch, range) = if rg >= rr && rg >= rb {
                (1, rg)
            } else if rr >= rb {
                (0, rr)
            } else {
                (2, rb)
            };
            if range == 0 {
                continue;
            }
            let score = range * (b.len() as u32).min(4096);
            if score > best_score {
                best_score = score;
                best_idx = Some(bi);
                best_ch = ch;
            }
        }

        let Some(idx) = best_idx else {
            break;
        };
        let mut b = boxes.swap_remove(idx);
        b.sort_unstable_by_key(|p| p[best_ch]);
        let mid = b.len() / 2;
        let right = b.split_off(mid);
        boxes.push(b);
        boxes.push(right);
    }

    let mut pal = [[0u8; 3]; 256];
    for (pi, b) in boxes.iter().take(256).enumerate() {
        if b.is_empty() {
            continue;
        }
        let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
        for &[r, g, bl] in b {
            sr += r as u64;
            sg += g as u64;
            sb += bl as u64;
        }
        let n = b.len() as u64;
        pal[pi] = [(sr / n) as u8, (sg / n) as u8, (sb / n) as u8];
    }
    pal
}

/// Maps RGBA8 frame to palette indices using a fast 5-bit RGB LUT + Floyd-Steinberg dithering.
fn quantize_floyd_steinberg(
    rgba: &[u8],
    width: usize,
    height: usize,
    palette: &[[u8; 3]; 256],
) -> Vec<u8> {
    // Precompute 32×32×32 (32 KB) nearest-palette lookup table for instant O(1) color matching!
    let mut lut = vec![0u8; 32 * 32 * 32];
    for r5 in 0..32usize {
        let r = ((r5 << 3) | (r5 >> 2)) as i32;
        for g5 in 0..32usize {
            let g = ((g5 << 3) | (g5 >> 2)) as i32;
            for b5 in 0..32usize {
                let b = ((b5 << 3) | (b5 >> 2)) as i32;
                let mut best_i = 0u8;
                let mut best_d = i32::MAX;
                for (pi, &[pr, pg, pb]) in palette.iter().enumerate() {
                    let dr = r - pr as i32;
                    let dg = g - pg as i32;
                    let db = b - pb as i32;
                    // Perceptual luma-weighted squared distance
                    let d = dr * dr * 2 + dg * dg * 4 + db * db;
                    if d < best_d {
                        best_d = d;
                        best_i = pi as u8;
                    }
                }
                lut[(r5 << 10) | (g5 << 5) | b5] = best_i;
            }
        }
    }

    let mut out = vec![0u8; width * height];
    let mut err_cur = vec![[0i16; 3]; width + 2];
    let mut err_nxt = vec![[0i16; 3]; width + 2];

    for y in 0..height {
        err_nxt.fill([0; 3]);
        for x in 0..width {
            let off = (y * width + x) * 4;
            let r = (rgba[off] as i16 + err_cur[x + 1][0]).clamp(0, 255);
            let g = (rgba[off + 1] as i16 + err_cur[x + 1][1]).clamp(0, 255);
            let b = (rgba[off + 2] as i16 + err_cur[x + 1][2]).clamp(0, 255);

            let idx = lut[((r as usize >> 3) << 10) | ((g as usize >> 3) << 5) | (b as usize >> 3)];
            out[y * width + x] = idx;

            let [pr, pg, pb] = palette[idx as usize];
            // Clamp error slightly to prevent noisy ringing on smooth gradients
            let er = (r - pr as i16).clamp(-48, 48);
            let eg = (g - pg as i16).clamp(-48, 48);
            let eb = (b - pb as i16).clamp(-48, 48);

            // Floyd-Steinberg diffusion (7/16 right, 3/16 bl, 5/16 b, 1/16 br)
            err_cur[x + 2][0] += (er * 7) >> 4;
            err_cur[x + 2][1] += (eg * 7) >> 4;
            err_cur[x + 2][2] += (eb * 7) >> 4;

            err_nxt[x][0] += (er * 3) >> 4;
            err_nxt[x][1] += (eg * 3) >> 4;
            err_nxt[x][2] += (eb * 3) >> 4;

            err_nxt[x + 1][0] += (er * 5) >> 4;
            err_nxt[x + 1][1] += (eg * 5) >> 4;
            err_nxt[x + 1][2] += (eb * 5) >> 4;

            err_nxt[x + 2][0] += er >> 4;
            err_nxt[x + 2][1] += eg >> 4;
            err_nxt[x + 2][2] += eb >> 4;
        }
        std::mem::swap(&mut err_cur, &mut err_nxt);
    }
    out
}

/// Fast, spec-compliant GIF variable-width LZW encoder (min_code_size = 8, hash-table backed).
fn lzw_encode_8bit(indices: &[u8]) -> Vec<u8> {
    const CLEAR: u16 = 256;
    const EOI: u16 = 257;
    const MAX_CODE: u16 = 4095;
    const HASH_SIZE: usize = 8192;
    const HASH_MASK: usize = HASH_SIZE - 1;

    let mut out = Vec::with_capacity(indices.len() / 2 + 16);
    let mut bit_buf: u32 = 0;
    let mut bit_cnt: u32 = 0;

    let mut emit = |code: u16, size: u32, out: &mut Vec<u8>| {
        bit_buf |= (code as u32) << bit_cnt;
        bit_cnt += size;
        while bit_cnt >= 8 {
            out.push((bit_buf & 0xFF) as u8);
            bit_buf >>= 8;
            bit_cnt -= 8;
        }
    };

    // Open-addressing hash table: key = (prefix << 8) | suffix, val = assigned code
    let mut keys = vec![u32::MAX; HASH_SIZE];
    let mut vals = vec![0u16; HASH_SIZE];

    let mut code_size: u32 = 9;
    let mut next_code: u16 = 258;
    emit(CLEAR, code_size, &mut out);

    if indices.is_empty() {
        emit(EOI, code_size, &mut out);
        if bit_cnt > 0 {
            out.push((bit_buf & 0xFF) as u8);
        }
        return out;
    }

    let mut prefix: u16 = indices[0] as u16;
    for &byte in &indices[1..] {
        let key = ((prefix as u32) << 8) | (byte as u32);
        let mut h = ((key.wrapping_mul(2654435761)) >> 19) as usize & HASH_MASK;
        let mut found = None;
        loop {
            let k = keys[h];
            if k == key {
                found = Some(vals[h]);
                break;
            }
            if k == u32::MAX {
                break;
            }
            h = (h + 1) & HASH_MASK;
        }

        if let Some(c) = found {
            prefix = c;
        } else {
            emit(prefix, code_size, &mut out);
            if next_code <= MAX_CODE {
                keys[h] = key;
                vals[h] = next_code;
                if next_code == (1u16 << code_size) && code_size < 12 {
                    code_size += 1;
                }
                next_code += 1;
            } else {
                emit(CLEAR, code_size, &mut out);
                keys.fill(u32::MAX);
                code_size = 9;
                next_code = 258;
            }
            prefix = byte as u16;
        }
    }

    emit(prefix, code_size, &mut out);
    emit(EOI, code_size, &mut out);
    if bit_cnt > 0 {
        out.push((bit_buf & 0xFF) as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_looping_gif89a() {
        let w = 32u16;
        let h = 18u16;
        let mut f1 = vec![0u8; (w as usize) * (h as usize) * 4];
        let mut f2 = vec![0u8; (w as usize) * (h as usize) * 4];
        for i in 0..(w as usize * h as usize) {
            f1[i * 4] = (i % 256) as u8;
            f1[i * 4 + 1] = 120;
            f1[i * 4 + 2] = 220;
            f1[i * 4 + 3] = 255;
            f2[i * 4] = 220;
            f2[i * 4 + 1] = (i % 256) as u8;
            f2[i * 4 + 2] = 90;
            f2[i * 4 + 3] = 255;
        }
        let bytes = encode_gif89a_bytes(w, h, &[f1, f2], 8).expect("encode gif");
        assert_eq!(&bytes[0..6], b"GIF89a");
        assert_eq!(*bytes.last().unwrap(), 0x3B);
        assert!(bytes.windows(11).any(|w| w == b"NETSCAPE2.0"));
    }
}
