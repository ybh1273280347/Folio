//! HunyuanOCR image preprocessing, 2D position embedding interpolation, and BPE decoding.
//!
//! Matches `llama.cpp` `PROJECTOR_TYPE_HUNYUANVL` (`mtmd-image.cpp` + `mtmd-subcontext.cpp`).

use super::BgraView;
use std::collections::HashMap;

pub(crate) const PATCH_SIZE: usize = 16;
pub(crate) const SPATIAL_MERGE: usize = 2;
pub(crate) const ALIGN_SIZE: usize = PATCH_SIZE * SPATIAL_MERGE; // 32
pub(crate) const MIN_PIXELS: usize = 262_144;
// Resize to the actual ViT workspace budget before packing patches.
pub(crate) const MAX_VIS_PATCHES: usize = 6144;
const MAX_PIXELS: usize = MAX_VIS_PATCHES * PATCH_SIZE * PATCH_SIZE;
pub(crate) const VIS_HIDDEN: usize = 1152;
pub(crate) const VIS_POS_GRID: usize = 128; // 128 * 128 = 16384

const IMG_MEAN: [f32; 3] = [0.48145467, 0.45782751, 0.40821072];
const IMG_STD: [f32; 3] = [0.26862955, 0.26130259, 0.27577710];

// Fixed prompt token IDs verified against `HunyuanOCR-Q8_0.gguf` (`llama-tokenize`):
// Prefix: `<｜hy_begin▁of▁sentence｜>`, `<｜hy_place▁holder▁no▁100｜>`
pub(crate) const PREFIX_TOKENS: &[u32] = &[120000, 120118];
// Suffix: `<｜hy_place▁holder▁no▁101｜>` +
// "提取文档图片中正文的所有信息用markdown格式表示，其中页眉、页脚部分忽略，表格用html格式表达，文档中公式用latex格式表示，按照阅读顺序组织进行解析。" +
// `<｜hy_User｜>`
pub(crate) const SUFFIX_TOKENS: &[u32] = &[
    120119, 12161, 19177, 12858, 409, 49827, 16317, 1940, 474, 78338, 11971, 2598, 270, 2627,
    6319, 19684, 332, 6319, 5705, 2218, 19664, 270, 24784, 474, 13110, 11971, 4088, 270, 19177,
    409, 4605, 474, 36078, 11971, 2598, 270, 3802, 6169, 10264, 2297, 1170, 4134, 292, 120006,
];

pub(crate) const STOP_TOKENS: &[u32] = &[120001, 120007, 120008, 120020];

/// Compute resized `(width, height)` aligned to 32 while respecting `[MIN_PIXELS, MAX_PIXELS]`.
/// Exact port of `llama.cpp`'s `img_tool::calc_size_preserved_ratio` + `limit_long_edge`.
pub(crate) fn calc_target_size(width: usize, height: usize) -> (usize, usize) {
    let f = ALIGN_SIZE as f32;
    let round_by = |x: f32| -> usize { ((x / f).round().max(1.0) as usize) * ALIGN_SIZE };
    let ceil_by = |x: f32| -> usize { ((x / f).ceil().max(1.0) as usize) * ALIGN_SIZE };
    let floor_by = |x: f32| -> usize { ((x / f).floor().max(1.0) as usize) * ALIGN_SIZE };

    let mut w_bar = round_by(width as f32).max(ALIGN_SIZE);
    let mut h_bar = round_by(height as f32).max(ALIGN_SIZE);

    let wf = width as f32;
    let hf = height as f32;
    if h_bar * w_bar > MAX_PIXELS {
        let beta = (hf * wf / MAX_PIXELS as f32).sqrt();
        h_bar = floor_by(hf / beta).max(ALIGN_SIZE);
        w_bar = floor_by(wf / beta).max(ALIGN_SIZE);
    } else if h_bar * w_bar < MIN_PIXELS {
        let beta = (MIN_PIXELS as f32 / (hf * wf)).sqrt();
        h_bar = ceil_by(hf * beta);
        w_bar = ceil_by(wf * beta);
    }

    // limit_long_edge equivalent: ensure neither side exceeds MAX_PIXELS / ALIGN_SIZE and total <= MAX_PIXELS
    let max_side = (VIS_POS_GRID * PATCH_SIZE).min(MAX_PIXELS / ALIGN_SIZE);
    if w_bar > max_side || h_bar > max_side {
        let scale = (max_side as f32 / w_bar as f32).min(max_side as f32 / h_bar as f32);
        w_bar = floor_by(w_bar as f32 * scale).max(ALIGN_SIZE);
        h_bar = floor_by(h_bar as f32 * scale).max(ALIGN_SIZE);
    }
    (w_bar, h_bar)
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-8 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

#[inline]
fn lanczos3(x: f64) -> f64 {
    let ax = x.abs();
    if ax < 3.0 {
        sinc(ax) * sinc(ax / 3.0)
    } else {
        0.0
    }
}

struct AxisWeights {
    starts: Vec<usize>,
    lens: Vec<usize>,
    offsets: Vec<usize>,
    weights: Vec<f32>,
}

fn build_lanczos3_weights(src_len: usize, dst_len: usize) -> AxisWeights {
    let scale = src_len as f64 / dst_len as f64;
    let filter_scale = scale.max(1.0);
    let support = 3.0 * filter_scale;

    let mut starts = Vec::with_capacity(dst_len);
    let mut lens = Vec::with_capacity(dst_len);
    let mut offsets = Vec::with_capacity(dst_len);
    let mut weights = Vec::new();

    for dst_i in 0..dst_len {
        let center = (dst_i as f64 + 0.5) * scale;
        let left = (center - support).floor().max(0.0) as usize;
        let right = (center + support).ceil().min(src_len as f64) as usize;
        let off = weights.len();
        let mut sum = 0.0f64;
        for src_i in left..right {
            let x = (src_i as f64 + 0.5 - center) / filter_scale;
            let w = lanczos3(x);
            weights.push(w as f32);
            sum += w;
        }
        if sum.abs() > 1e-8 {
            let inv = (1.0 / sum) as f32;
            for w in &mut weights[off..] {
                *w *= inv;
            }
        }
        starts.push(left);
        lens.push(right - left);
        offsets.push(off);
    }

    AxisWeights {
        starts,
        lens,
        offsets,
        weights,
    }
}

/// Resize BGRA crop with Lanczos-3 (matching `RESIZE_ALGO_LANCZOS`), normalize with CLIP mean/std,
/// and pack directly into `[n_patches, 768]` patch vectors in `[c, ky, kx]` order (matching
/// `v.patch_embd.weight [16, 16, 3, 1152]` F32 GGML layout).
pub(crate) fn preprocess_patches(image: BgraView<'_>) -> Result<(usize, usize, Vec<f32>), String> {
    if image.width == 0 || image.height == 0 {
        return Err("图像尺寸无效".to_owned());
    }
    let row_bytes = image.width.checked_mul(4).ok_or("图像宽度溢出")?;
    if image.stride < row_bytes {
        return Err("图像步幅不足".to_owned());
    }
    let min_bytes = (image.height - 1)
        .checked_mul(image.stride)
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| "图像步幅溢出".to_owned())?;
    if image.data.len() < min_bytes {
        return Err("图像缓冲区不足".to_owned());
    }

    let (dst_w, dst_h) = calc_target_size(image.width, image.height);
    // Horizontal pass: BGRA -> RGB f32 [src_h, dst_w, 3]
    let wx = build_lanczos3_weights(image.width, dst_w);
    let mut tmp = vec![0.0f32; image.height * dst_w * 3];
    for y in 0..image.height {
        let row_src = &image.data[y * image.stride..];
        let row_dst = &mut tmp[y * dst_w * 3..(y + 1) * dst_w * 3];
        for x in 0..dst_w {
            let s0 = wx.starts[x];
            let len = wx.lens[x];
            let ws = &wx.weights[wx.offsets[x]..wx.offsets[x] + len];
            let (mut r, mut g, mut b) = (0.0f32, 0.0f32, 0.0f32);
            for (k, &w) in ws.iter().enumerate() {
                let p = (s0 + k) * 4;
                b += row_src[p] as f32 * w;
                g += row_src[p + 1] as f32 * w;
                r += row_src[p + 2] as f32 * w;
            }
            let d = x * 3;
            row_dst[d] = r;
            row_dst[d + 1] = g;
            row_dst[d + 2] = b;
        }
    }

    // Vertical pass: [dst_h, dst_w, 3] rounded/clamped to u8 then normalized like llama.cpp
    let wy = build_lanczos3_weights(image.height, dst_h);
    let mut rgb_norm = vec![0.0f32; dst_h * dst_w * 3];
    for y in 0..dst_h {
        let s0 = wy.starts[y];
        let len = wy.lens[y];
        let ws = &wy.weights[wy.offsets[y]..wy.offsets[y] + len];
        let row_dst = &mut rgb_norm[y * dst_w * 3..(y + 1) * dst_w * 3];
        for (k, &w) in ws.iter().enumerate() {
            let row_src = &tmp[(s0 + k) * dst_w * 3..(s0 + k + 1) * dst_w * 3];
            for (d, &s) in row_dst.iter_mut().zip(row_src.iter()) {
                *d += s * w;
            }
        }
        for px in row_dst.chunks_exact_mut(3) {
            for c in 0..3 {
                let u = px[c].clamp(0.0, 255.0).round() / 255.0;
                px[c] = (u - IMG_MEAN[c]) / IMG_STD[c];
            }
        }
    }

    // Pack into [ph * pw, 3 * 16 * 16] with each patch laid out in [c, ky, kx] order.
    let pw = dst_w / PATCH_SIZE;
    let ph = dst_h / PATCH_SIZE;
    let mut patches = vec![0.0f32; pw * ph * 3 * PATCH_SIZE * PATCH_SIZE];
    for py in 0..ph {
        for px in 0..pw {
            let dst = &mut patches[(py * pw + px) * 768..(py * pw + px + 1) * 768];
            for ky in 0..PATCH_SIZE {
                let y = py * PATCH_SIZE + ky;
                let row = &rgb_norm[(y * dst_w + px * PATCH_SIZE) * 3..];
                for kx in 0..PATCH_SIZE {
                    let base = kx * 3;
                    dst[ky * PATCH_SIZE + kx] = row[base];
                    dst[256 + ky * PATCH_SIZE + kx] = row[base + 1];
                    dst[512 + ky * PATCH_SIZE + kx] = row[base + 2];
                }
            }
        }
    }

    Ok((pw, ph, patches))
}

/// Bilinear 2D interpolation of `v.position_embd.weight` (`[128 * 128, 1152]`) -> `[ph * pw, 1152]`.
/// Exact port of `llama.cpp`'s `PROJECTOR_TYPE_HUNYUANVL` branch in `mtmd-subcontext.cpp`.
pub(crate) fn interpolate_pos_embd(src: &[f32], pw: usize, ph: usize) -> Vec<f32> {
    let n_grid = VIS_POS_GRID;
    let n_embd = VIS_HIDDEN;
    debug_assert_eq!(src.len(), n_grid * n_grid * n_embd);

    let mut dst = vec![0.0f32; pw * ph * n_embd];
    let sx = (pw as f32 + 0.1) / n_grid as f32;
    let sy = (ph as f32 + 0.1) / n_grid as f32;

    for y in 0..ph {
        let fy = (y as f32 + 0.5) / sy - 0.5;
        let y0 = (fy.floor() as isize).clamp(0, (n_grid - 1) as isize) as usize;
        let y1 = (y0 as isize + 1).clamp(0, (n_grid - 1) as isize) as usize;
        let wy1 = (fy - y0 as f32).clamp(0.0, 1.0);
        let wy0 = 1.0 - wy1;
        for x in 0..pw {
            let fx = (x as f32 + 0.5) / sx - 0.5;
            let x0 = (fx.floor() as isize).clamp(0, (n_grid - 1) as isize) as usize;
            let x1 = (x0 as isize + 1).clamp(0, (n_grid - 1) as isize) as usize;
            let wx1 = (fx - x0 as f32).clamp(0.0, 1.0);
            let wx0 = 1.0 - wx1;

            let w00 = wy0 * wx0;
            let w01 = wy0 * wx1;
            let w10 = wy1 * wx0;
            let w11 = wy1 * wx1;

            let s00 = &src[(y0 * n_grid + x0) * n_embd..(y0 * n_grid + x0 + 1) * n_embd];
            let s01 = &src[(y0 * n_grid + x1) * n_embd..(y0 * n_grid + x1 + 1) * n_embd];
            let s10 = &src[(y1 * n_grid + x0) * n_embd..(y1 * n_grid + x0 + 1) * n_embd];
            let s11 = &src[(y1 * n_grid + x1) * n_embd..(y1 * n_grid + x1 + 1) * n_embd];
            let out = &mut dst[(y * pw + x) * n_embd..(y * pw + x + 1) * n_embd];
            for c in 0..n_embd {
                out[c] = w00 * s00[c] + w01 * s01[c] + w10 * s10[c] + w11 * s11[c];
            }
        }
    }
    dst
}

/// GPT-2 byte-level BPE decoder directly backed by `tokenizer.ggml.tokens` from GGUF.
pub(crate) struct Gpt2ByteDecoder {
    tokens: Vec<String>,
    char_to_byte: HashMap<char, u8>,
}

impl Gpt2ByteDecoder {
    pub(crate) fn new(tokens: Vec<String>) -> Self {
        let mut bs: Vec<u32> = Vec::with_capacity(256);
        bs.extend(b'!' as u32..=b'~' as u32);
        bs.extend(0xA1u32..=0xACu32);
        bs.extend(0xAEu32..=0xFFu32);
        let mut cs = bs.clone();
        let mut n = 0u32;
        for b in 0..256u32 {
            if !bs.contains(&b) {
                bs.push(b);
                cs.push(256 + n);
                n += 1;
            }
        }
        let mut char_to_byte = HashMap::with_capacity(256);
        for (b, c) in bs.into_iter().zip(cs.into_iter()) {
            if let Some(ch) = char::from_u32(c) {
                char_to_byte.insert(ch, b as u8);
            }
        }
        Self {
            tokens,
            char_to_byte,
        }
    }

    pub(crate) fn decode(&self, ids: &[u32]) -> String {
        let mut bytes = Vec::with_capacity(ids.len() * 4);
        for &id in ids {
            let Some(piece) = self.tokens.get(id as usize) else {
                continue;
            };
            // Skip special/control tokens (`<｜hy_...｜>`)
            if id >= 120_000 {
                continue;
            }
            for ch in piece.chars() {
                if let Some(&b) = self.char_to_byte.get(&ch) {
                    bytes.push(b);
                } else {
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_full_hd_crop_in_vit_workspace() {
        assert_eq!(calc_target_size(1920, 1080), (1664, 928));
    }

    #[test]
    fn target_sizes_match_llama_server_benchmark() {
        assert_eq!(calc_target_size(956, 252), (1024, 288)); // 01: 299 img tokens
        assert_eq!(calc_target_size(956, 379), (960, 384)); // 02: 374 img tokens
        assert_eq!(calc_target_size(1024, 270), (1024, 256)); // 03: 266 img tokens
        assert_eq!(calc_target_size(824, 331), (832, 320)); // 04: 272 img tokens
        assert_eq!(calc_target_size(991, 457), (992, 448)); // 05: 450 img tokens
    }

    #[test]
    fn gpt2_byte_decoder_handles_ascii_and_utf8() {
        let dec = Gpt2ByteDecoder::new(vec![
            "Hello".to_owned(),
            "Ġworld".to_owned(),
            "Ċ".to_owned(),
            "ä¸Ńæĸĩ".to_owned(),
        ]);
        assert_eq!(dec.decode(&[0, 1, 2, 3]), "Hello world\n中文");
    }
}
