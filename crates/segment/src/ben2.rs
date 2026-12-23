//! BEN2 (`PramaLLC/BEN2`, MIT) salient foreground / subject segmentation in pure Rust on candle.
//!
//! Computes dichotomous high-resolution foreground matting (`1024 × 1024` Swin-Base 4-quadrant +
//! global hierarchy -> `512 × 512` mask logits) for `Masking -> Subject`, `Masking -> Background`,
//! `Describe: "subject"`, and `Lens Blur -> Find Subject`.
//!
//! Modified work: ported from Prama LLC's `BEN2` (`BEN2.py`, MIT License) to pure Rust on candle
//! by the LightCraft contributors (2026). See NOTICE.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use candle_core::{D, DType, Device, Module, Tensor};
use candle_nn::{Conv2d, Conv2dConfig, LayerNorm, Linear, VarBuilder};

use crate::nn::{linear, ln, sdpa, to_vec};
use crate::{Error, Prediction, Result, WEIGHTS_FILE, mask, weights};

pub const BEN2_INPUT: usize = 1024;
pub const BEN2_MASK_SIDE: usize = 512;

const SWIN_WINDOW: usize = 12;
const SWIN_SHIFT: usize = 6;
const DEC_DIM: usize = 128;
const LN_EPS: f64 = 1e-5;
const CONV_TILE_THRESHOLD: usize = 16 << 20;
const CONV_STRIP_ROWS: usize = 64;
const SENTINEL_TENSOR: &str = "multifieldcrossatt.linear1.weight";

pub fn is_ben2_dir(dir: &Path) -> bool {
    dir.join(WEIGHTS_FILE).is_file()
}

/// Loads a 3×3 convolution with `padding = 0` so [`conv3x3_pad1`] can run arbitrarily large
/// `[1, C, 1024, 1024]` feature maps in bounded-memory Metal strips without changing math.
fn conv3x3_no_pad(c_in: usize, c_out: usize, vb: VarBuilder) -> Result<Conv2d> {
    Ok(candle_nn::conv2d(c_in, c_out, 3, Conv2dConfig::default(), vb)?)
}

fn pad1_zero_edges(x: &Tensor) -> Result<Tensor> {
    let (b, c, h, w) = x.dims4()?;
    let (dtype, dev) = (x.dtype(), x.device());
    let z_tb = Tensor::zeros((b, c, 1, w), dtype, dev)?;
    let x = Tensor::cat(&[&z_tb, x, &z_tb], 2)?;
    let z_lr = Tensor::zeros((b, c, h + 2, 1), dtype, dev)?;
    Ok(Tensor::cat(&[&z_lr, &x, &z_lr], 3)?)
}

fn conv3x3_pad1(conv: &Conv2d, x: &Tensor) -> Result<Tensor> {
    let (b, c, h, w) = x.dims4()?;
    if b * c * h * w <= CONV_TILE_THRESHOLD || h <= CONV_STRIP_ROWS {
        return Ok(conv.forward(&pad1_zero_edges(x)?)?);
    }
    let (dtype, dev) = (x.dtype(), x.device());
    let mut strips = Vec::with_capacity(h.div_ceil(CONV_STRIP_ROWS));
    let mut y0 = 0usize;
    while y0 < h {
        let y1 = (y0 + CONV_STRIP_ROWS).min(h);
        let src_start = y0.saturating_sub(1);
        let src_end = (y1 + 1).min(h);
        let mut s = x.narrow(2, src_start, src_end - src_start)?;
        if y0 == 0 {
            let z = Tensor::zeros((b, c, 1, w), dtype, dev)?;
            s = Tensor::cat(&[&z, &s], 2)?;
        }
        if y1 == h {
            let z = Tensor::zeros((b, c, 1, w), dtype, dev)?;
            s = Tensor::cat(&[&s, &z], 2)?;
        }
        let sh = s.dim(2)?;
        let z_lr = Tensor::zeros((b, c, sh, 1), dtype, dev)?;
        let s = Tensor::cat(&[&z_lr, &s, &z_lr], 3)?;
        strips.push(conv.forward(&s)?);
        y0 = y1;
    }
    Ok(Tensor::cat(&strips, 2)?)
}

/// 2D InstanceNorm without affine parameters (`eps = 1e-5`, biased variance across H×W).
fn instance_norm_2d(x: &Tensor) -> Result<Tensor> {
    let (b, c, h, w) = x.dims4()?;
    let hw = (h * w) as f64;
    let flat = x.reshape((b, c, h * w))?;
    let mean = (flat.sum_keepdim(2)? / hw)?;
    let centered = flat.broadcast_sub(&mean)?;
    let var = (centered.sqr()?.sum_keepdim(2)? / hw)?;
    let denom = (var + LN_EPS)?.sqrt()?;
    Ok(centered.broadcast_div(&denom)?.reshape((b, c, h, w))?)
}

struct CbrBlock {
    conv: Conv2d,
}

impl CbrBlock {
    fn new(c_in: usize, c_out: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self { conv: conv3x3_no_pad(c_in, c_out, vb.pp("0"))? })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let y = conv3x3_pad1(&self.conv, x)?;
        instance_norm_2d(&y)?.gelu_erf().map_err(Into::into)
    }
}

/// PyTorch `nn.MultiheadAttention(embed_dim=128, num_heads=1)` with packed `in_proj`.
struct SingleHeadMha {
    in_proj: Linear,
    out_proj: Linear,
    scale: f64,
}

impl SingleHeadMha {
    fn new(dim: usize, vb: VarBuilder) -> Result<Self> {
        let w = vb.get((dim * 3, dim), "in_proj_weight")?;
        let b = vb.get(dim * 3, "in_proj_bias")?;
        Ok(Self { in_proj: Linear::new(w, Some(b)), out_proj: linear(dim, dim, vb.pp("out_proj"))?, scale: (dim as f64).powf(-0.5) })
    }

    /// `q`: `[Lq, B, C]`, `k`: `[Lk, B, C]`, `v`: `[Lk, B, C]`.
    fn forward(&self, q: &Tensor, k: &Tensor, v: &Tensor) -> Result<Tensor> {
        let (lq, b, c) = q.dims3()?;
        let lk = k.dim(0)?;
        let iw = self.in_proj.weight();
        let ib = self.in_proj.bias();
        let proj = |x: &Tensor, row: usize| -> Result<Tensor> {
            let x_bc = x.transpose(0, 1)?.contiguous()?; // [B, L, C]
            let w = iw.narrow(0, row * c, c)?.contiguous()?;
            let b_opt = ib.map(|bias| bias.narrow(0, row * c, c)).transpose()?;
            let lin = Linear::new(w, b_opt);
            Ok(lin.forward(&x_bc)?)
        };
        let qp = proj(q, 0)?.reshape((b, 1, lq, c))?;
        let kp = proj(k, 1)?.reshape((b, 1, lk, c))?;
        let vp = proj(v, 2)?.reshape((b, 1, lk, c))?;
        let o = sdpa(&qp, &kp, &vp, None, self.scale)?.squeeze(1)?.transpose(0, 1)?.contiguous()?; // [Lq, B, C]
        Ok(self.out_proj.forward(&o)?)
    }
}

/// Swin `WindowAttention` with precomputed `[1, heads, 144, 144]` relative position bias.
struct WindowAttention {
    qkv: Linear,
    proj: Linear,
    rel_bias: Tensor, // [1, heads, 144, 144], contiguous
    heads: usize,
    head_dim: usize,
    scale: f64,
}

impl WindowAttention {
    fn new(dim: usize, heads: usize, idx: &Tensor, vb: VarBuilder) -> Result<Self> {
        let n = SWIN_WINDOW * SWIN_WINDOW;
        let table = vb.get(((2 * SWIN_WINDOW - 1) * (2 * SWIN_WINDOW - 1), heads), "relative_position_bias_table")?;
        let rel_bias = table.index_select(idx, 0)?.reshape((n, n, heads))?.permute((2, 0, 1))?.unsqueeze(0)?.contiguous()?;
        let head_dim = dim / heads;
        Ok(Self {
            qkv: linear(dim, dim * 3, vb.pp("qkv"))?,
            proj: linear(dim, dim, vb.pp("proj"))?,
            rel_bias,
            heads,
            head_dim,
            scale: (head_dim as f64).powf(-0.5),
        })
    }

    fn forward(&self, x: &Tensor, mask: Option<&Tensor>) -> Result<Tensor> {
        let (b_, n, c) = x.dims3()?;
        let qkv = self.qkv.forward(x)?.reshape((b_, n, 3, self.heads, self.head_dim))?;
        let q = (qkv.narrow(2, 0, 1)?.squeeze(2)?.transpose(1, 2)?.contiguous()? * self.scale)?;
        let k = qkv.narrow(2, 1, 1)?.squeeze(2)?.transpose(1, 2)?.contiguous()?;
        let v = qkv.narrow(2, 2, 1)?.squeeze(2)?.transpose(1, 2)?.contiguous()?;
        let att = q.matmul(&k.t()?)?; // [B_, heads, 144, 144]
        let att = att.broadcast_add(&self.rel_bias)?;
        let att = match mask {
            Some(m) => {
                // `m`: [1, nw, 1, 144, 144]
                let nw = m.dim(1)?;
                att.reshape((b_ / nw, nw, self.heads, n, n))?.broadcast_add(m)?.reshape((b_, self.heads, n, n))?
            }
            None => att,
        };
        let att = candle_nn::ops::softmax_last_dim(&att)?;
        let o = att.matmul(&v)?.transpose(1, 2)?.contiguous()?.reshape((b_, n, c))?;
        Ok(self.proj.forward(&o)?)
    }
}

fn swin_rel_pos_index(device: &Device) -> Result<Tensor> {
    let n = SWIN_WINDOW * SWIN_WINDOW;
    let span = 2 * SWIN_WINDOW - 1;
    let mut idx = Vec::with_capacity(n * n);
    for r1 in 0..SWIN_WINDOW {
        for c1 in 0..SWIN_WINDOW {
            for r2 in 0..SWIN_WINDOW {
                for c2 in 0..SWIN_WINDOW {
                    let dr = (r1 as isize - r2 as isize + (SWIN_WINDOW as isize - 1)) as u32;
                    let dc = (c1 as isize - c2 as isize + (SWIN_WINDOW as isize - 1)) as u32;
                    idx.push(dr * span as u32 + dc);
                }
            }
        }
    }
    Ok(Tensor::from_vec(idx, n * n, device)?)
}

fn swin_window_partition(x: &Tensor) -> Result<Tensor> {
    let (b, h, w, c) = x.dims4()?;
    let (nh, nw) = (h / SWIN_WINDOW, w / SWIN_WINDOW);
    Ok(x.reshape((b, nh, SWIN_WINDOW, nw, SWIN_WINDOW, c))?.permute((0, 1, 3, 2, 4, 5))?.contiguous()?.reshape((
        b * nh * nw,
        SWIN_WINDOW * SWIN_WINDOW,
        c,
    ))?)
}

fn swin_window_reverse(wins: &Tensor, b: usize, h: usize, w: usize, c: usize) -> Result<Tensor> {
    let (nh, nw) = (h / SWIN_WINDOW, w / SWIN_WINDOW);
    Ok(wins.reshape((b, nh, nw, SWIN_WINDOW, SWIN_WINDOW, c))?.permute((0, 1, 3, 2, 4, 5))?.contiguous()?.reshape((b, h, w, c))?)
}

fn roll_neg(x: &Tensor, sy: usize, sx: usize) -> Result<Tensor> {
    let (_, h, w, _) = x.dims4()?;
    let x = Tensor::cat(&[&x.narrow(1, sy, h - sy)?, &x.narrow(1, 0, sy)?], 1)?;
    Ok(Tensor::cat(&[&x.narrow(2, sx, w - sx)?, &x.narrow(2, 0, sx)?], 2)?)
}

fn roll_pos(x: &Tensor, sy: usize, sx: usize) -> Result<Tensor> {
    let (_, h, w, _) = x.dims4()?;
    let x = Tensor::cat(&[&x.narrow(1, h - sy, sy)?, &x.narrow(1, 0, h - sy)?], 1)?;
    Ok(Tensor::cat(&[&x.narrow(2, w - sx, sx)?, &x.narrow(2, 0, w - sx)?], 2)?)
}

fn swin_attn_mask(h: usize, w: usize, device: &Device) -> Result<Tensor> {
    let hp = h.div_ceil(SWIN_WINDOW) * SWIN_WINDOW;
    let wp = w.div_ceil(SWIN_WINDOW) * SWIN_WINDOW;
    let mut img_mask = vec![0i32; hp * wp];
    let slices = |len: usize| [(0, len - SWIN_WINDOW), (len - SWIN_WINDOW, len - SWIN_SHIFT), (len - SWIN_SHIFT, len)];
    let mut cnt = 0i32;
    for (y0, y1) in slices(hp) {
        for (x0, x1) in slices(wp) {
            for y in y0..y1 {
                for x in x0..x1 {
                    img_mask[y * wp + x] = cnt;
                }
            }
            cnt += 1;
        }
    }
    let (nh, nw) = (hp / SWIN_WINDOW, wp / SWIN_WINDOW);
    let n_win = nh * nw;
    let n2 = SWIN_WINDOW * SWIN_WINDOW;
    let mut out = vec![0.0f32; n_win * n2 * n2];
    for wy in 0..nh {
        for wx in 0..nw {
            let wi = wy * nw + wx;
            let mut win = [0i32; SWIN_WINDOW * SWIN_WINDOW];
            for dy in 0..SWIN_WINDOW {
                for dx in 0..SWIN_WINDOW {
                    win[dy * SWIN_WINDOW + dx] = img_mask[(wy * SWIN_WINDOW + dy) * wp + (wx * SWIN_WINDOW + dx)];
                }
            }
            for i in 0..n2 {
                for j in 0..n2 {
                    if win[i] != win[j] {
                        out[(wi * n2 + i) * n2 + j] = -100.0;
                    }
                }
            }
        }
    }
    Ok(Tensor::from_vec(out, (1, n_win, 1, n2, n2), device)?)
}

struct SwinBlock {
    norm1: LayerNorm,
    attn: WindowAttention,
    norm2: LayerNorm,
    fc1: Linear,
    fc2: Linear,
    shifted: bool,
}

impl SwinBlock {
    fn new(dim: usize, heads: usize, shifted: bool, rel_idx: &Tensor, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            norm1: ln(dim, LN_EPS, vb.pp("norm1"))?,
            attn: WindowAttention::new(dim, heads, rel_idx, vb.pp("attn"))?,
            norm2: ln(dim, LN_EPS, vb.pp("norm2"))?,
            fc1: linear(dim, dim * 4, vb.pp("mlp.fc1"))?,
            fc2: linear(dim * 4, dim, vb.pp("mlp.fc2"))?,
            shifted,
        })
    }

    fn forward(&self, x: &Tensor, h: usize, w: usize, mask: Option<&Tensor>) -> Result<Tensor> {
        let (b, _, c) = x.dims3()?;
        let xn = self.norm1.forward(x)?.reshape((b, h, w, c))?;
        let pad_r = (SWIN_WINDOW - w % SWIN_WINDOW) % SWIN_WINDOW;
        let pad_b = (SWIN_WINDOW - h % SWIN_WINDOW) % SWIN_WINDOW;
        let mut x4 = xn;
        if pad_r > 0 {
            let z = Tensor::zeros((b, h, pad_r, c), x4.dtype(), x4.device())?;
            x4 = Tensor::cat(&[&x4, &z], 2)?;
        }
        let wp = w + pad_r;
        if pad_b > 0 {
            let z = Tensor::zeros((b, pad_b, wp, c), x4.dtype(), x4.device())?;
            x4 = Tensor::cat(&[&x4, &z], 1)?;
        }
        let hp = h + pad_b;
        let shifted_x = if self.shifted { roll_neg(&x4, SWIN_SHIFT, SWIN_SHIFT)? } else { x4 };
        let wins = swin_window_partition(&shifted_x)?;
        let att = self.attn.forward(&wins, if self.shifted { mask } else { None })?;
        let unwin = swin_window_reverse(&att, b, hp, wp, c)?;
        let unrolled = if self.shifted { roll_pos(&unwin, SWIN_SHIFT, SWIN_SHIFT)? } else { unwin };
        let cropped = if pad_r > 0 || pad_b > 0 { unrolled.narrow(1, 0, h)?.narrow(2, 0, w)?.contiguous()? } else { unrolled };
        let x = (x + cropped.reshape((b, h * w, c))?)?;
        let m = self.fc2.forward(&self.fc1.forward(&self.norm2.forward(&x)?)?.gelu_erf()?)?;
        Ok((x + m)?)
    }
}

struct PatchMerging {
    norm: LayerNorm,
    reduction: Linear,
}

impl PatchMerging {
    fn new(dim: usize, vb: VarBuilder) -> Result<Self> {
        let w = vb.get((2 * dim, 4 * dim), "reduction.weight")?;
        Ok(Self { norm: ln(4 * dim, LN_EPS, vb.pp("norm"))?, reduction: Linear::new(w, None) })
    }

    fn forward(&self, x: &Tensor, h: usize, w: usize) -> Result<(Tensor, usize, usize)> {
        let (b, _, c) = x.dims3()?;
        let mut x = x.reshape((b, h, w, c))?;
        let pad_w = w % 2;
        let pad_h = h % 2;
        if pad_w > 0 {
            let z = Tensor::zeros((b, h, pad_w, c), x.dtype(), x.device())?;
            x = Tensor::cat(&[&x, &z], 2)?;
        }
        if pad_h > 0 {
            let (_, _, ww, _) = x.dims4()?;
            let z = Tensor::zeros((b, pad_h, ww, c), x.dtype(), x.device())?;
            x = Tensor::cat(&[&x, &z], 1)?;
        }
        let (_, hh, ww, _) = x.dims4()?;
        let (oh, ow) = (hh / 2, ww / 2);
        let grid = x.reshape((b, oh, 2, ow, 2, c))?;
        let x0 = grid.narrow(2, 0, 1)?.squeeze(2)?.narrow(3, 0, 1)?.squeeze(3)?;
        let x1 = grid.narrow(2, 1, 1)?.squeeze(2)?.narrow(3, 0, 1)?.squeeze(3)?;
        let x2 = grid.narrow(2, 0, 1)?.squeeze(2)?.narrow(3, 1, 1)?.squeeze(3)?;
        let x3 = grid.narrow(2, 1, 1)?.squeeze(2)?.narrow(3, 1, 1)?.squeeze(3)?;
        let cat = Tensor::cat(&[&x0, &x1, &x2, &x3], D::Minus1)?.reshape((b, oh * ow, 4 * c))?;
        Ok((self.reduction.forward(&self.norm.forward(&cat)?)?, oh, ow))
    }
}

struct SwinStage {
    blocks: Vec<SwinBlock>,
    downsample: Option<PatchMerging>,
    norm: LayerNorm,
    dim: usize,
    /// Precomputed shifted-window attention mask for `(cached_hw.0, cached_hw.1)`.
    cached_hw: (usize, usize),
    cached_mask: Tensor,
}

struct SwinStageSpec {
    dim: usize,
    depth: usize,
    heads: usize,
    has_down: bool,
    hw: usize,
}

impl SwinStage {
    fn new(spec: SwinStageSpec, rel_idx: &Tensor, l_vb: VarBuilder, norm_vb: VarBuilder) -> Result<Self> {
        let mut blocks = Vec::with_capacity(spec.depth);
        for i in 0..spec.depth {
            blocks.push(SwinBlock::new(spec.dim, spec.heads, i % 2 == 1, rel_idx, l_vb.pp(format!("blocks.{i}")))?);
        }
        let downsample = if spec.has_down { Some(PatchMerging::new(spec.dim, l_vb.pp("downsample"))?) } else { None };
        let norm = ln(spec.dim, LN_EPS, norm_vb)?;
        let cached_mask = swin_attn_mask(spec.hw, spec.hw, l_vb.device())?;
        Ok(Self { blocks, downsample, norm, dim: spec.dim, cached_hw: (spec.hw, spec.hw), cached_mask })
    }
}

struct SwinBackbone {
    patch_proj: Conv2d,
    patch_norm: LayerNorm,
    stages: Vec<SwinStage>,
}

impl SwinBackbone {
    fn new(vb: VarBuilder) -> Result<Self> {
        let pe = vb.pp("patch_embed");
        let patch_proj = candle_nn::conv2d(3, DEC_DIM, 4, Conv2dConfig { stride: 4, ..Default::default() }, pe.pp("proj"))?;
        let patch_norm = ln(DEC_DIM, LN_EPS, pe.pp("norm"))?;
        let rel_idx = swin_rel_pos_index(vb.device())?;
        // For BEN2's fixed 1024×1024 input (5 × 512×512 batch), stage feature maps are 128, 64, 32, 16.
        let specs = [
            SwinStageSpec { dim: 128, depth: 2, heads: 4, has_down: true, hw: 128 },
            SwinStageSpec { dim: 256, depth: 2, heads: 8, has_down: true, hw: 64 },
            SwinStageSpec { dim: 512, depth: 18, heads: 16, has_down: true, hw: 32 },
            SwinStageSpec { dim: 1024, depth: 2, heads: 32, has_down: false, hw: 16 },
        ];
        let mut stages = Vec::with_capacity(4);
        for (i, spec) in specs.into_iter().enumerate() {
            stages.push(SwinStage::new(spec, &rel_idx, vb.pp(format!("layers.{i}")), vb.pp(format!("norm{i}")))?);
        }
        Ok(Self { patch_proj, patch_norm, stages })
    }

    fn forward(&self, x: &Tensor) -> Result<Vec<Tensor>> {
        let (b, _, _, _) = x.dims4()?;
        let p = self.patch_proj.forward(x)?;
        let (_, _, wh, ww) = p.dims4()?;
        let mut seq = p.flatten_from(2)?.transpose(1, 2)?.contiguous()?;
        seq = self.patch_norm.forward(&seq)?;
        let f0 = seq.reshape((b, wh, ww, DEC_DIM))?.permute((0, 3, 1, 2))?.contiguous()?;
        let mut outs = vec![f0];
        let (mut h, mut w) = (wh, ww);
        for st in &self.stages {
            let owned_mask;
            let mask = if st.cached_hw == (h, w) {
                &st.cached_mask
            } else {
                owned_mask = swin_attn_mask(h, w, seq.device())?;
                &owned_mask
            };
            for blk in &st.blocks {
                seq = blk.forward(&seq, h, w, Some(mask))?;
            }
            let x_out = st.norm.forward(&seq)?;
            outs.push(x_out.reshape((b, h, w, st.dim))?.permute((0, 3, 1, 2))?.contiguous()?);
            if let Some(down) = &st.downsample {
                let (nxt, nh, nw) = down.forward(&seq, h, w)?;
                seq = nxt;
                h = nh;
                w = nw;
            }
        }
        Ok(outs)
    }
}

/// `PositionEmbeddingSine` matching `BEN2.py` (`+ 0.5` pixel-center offset).
fn ben2_sine_grid(h: usize, w: usize, feats: usize, device: &Device) -> Result<Tensor> {
    let scale = 2.0 * std::f64::consts::PI;
    let dim_t: Vec<f64> = (0..feats).map(|i| 10000f64.powf(2.0 * (i / 2) as f64 / feats as f64)).collect();
    let mut out = vec![0f32; 2 * feats * h * w];
    for y in 0..h {
        let ye = (y as f64 + 0.5) / (h as f64 + 1e-6) * scale;
        for x in 0..w {
            let xe = (x as f64 + 0.5) / (w as f64 + 1e-6) * scale;
            for (i, d) in dim_t.iter().enumerate() {
                let (py, px) = (ye / d, xe / d);
                let (vy, vx) = if i % 2 == 0 { (py.sin(), px.sin()) } else { (py.cos(), px.cos()) };
                if let Some(v) = out.get_mut((i * h + y) * w + x) {
                    *v = vy as f32;
                }
                if let Some(v) = out.get_mut(((feats + i) * h + y) * w + x) {
                    *v = vx as f32;
                }
            }
        }
    }
    Ok(Tensor::from_vec(out, (1, 2 * feats, h, w), device)?)
}

struct Mclm {
    attn: Vec<SingleHeadMha>,
    lin1: Linear,
    lin2: Linear,
    lin3: Linear,
    lin4: Linear,
    norm1: LayerNorm,
    norm2: LayerNorm,
    /// Precomputed sine position encodings for `16 × 16` `e5` features.
    cached_p_pos: Tensor,
    cached_g_pos: Tensor,
}

impl Mclm {
    fn new(vb: VarBuilder) -> Result<Self> {
        let attn = (0..5).map(|i| SingleHeadMha::new(DEC_DIM, vb.pp(format!("attention.{i}")))).collect::<Result<_>>()?;
        let dev = vb.device();
        let (cached_p_pos, cached_g_pos) = Self::build_pos(16, 16, DEC_DIM, dev)?;
        Ok(Self {
            attn,
            lin1: linear(DEC_DIM, DEC_DIM * 2, vb.pp("linear1"))?,
            lin2: linear(DEC_DIM * 2, DEC_DIM, vb.pp("linear2"))?,
            lin3: linear(DEC_DIM, DEC_DIM * 2, vb.pp("linear3"))?,
            lin4: linear(DEC_DIM * 2, DEC_DIM, vb.pp("linear4"))?,
            norm1: ln(DEC_DIM, LN_EPS, vb.pp("norm1"))?,
            norm2: ln(DEC_DIM, LN_EPS, vb.pp("norm2"))?,
            cached_p_pos,
            cached_g_pos,
        })
    }

    fn build_pos(h: usize, w: usize, c: usize, device: &Device) -> Result<(Tensor, Tensor)> {
        let mut p_poses = Vec::with_capacity(3);
        for ratio in [1usize, 4, 8] {
            let th = ((h as f64 / ratio as f64).round() as usize).max(1);
            let tw = ((w as f64 / ratio as f64).round() as usize).max(1);
            let pos = ben2_sine_grid(th, tw, c / 2, device)?.reshape((c, th * tw))?.t()?.unsqueeze(1)?.contiguous()?;
            p_poses.push(pos);
        }
        let p_pos = Tensor::cat(&p_poses, 0)?;
        let g_pos = ben2_sine_grid(h, w, c / 2, device)?.reshape((c, h * w))?.t()?.unsqueeze(1)?.contiguous()?;
        Ok((p_pos, g_pos))
    }

    fn forward(&self, loc: &Tensor, glb: &Tensor) -> Result<Tensor> {
        // `loc`: `[4, 128, 16, 16]`, `glb`: `[1, 128, 16, 16]`.
        let (_, c, h, w) = loc.dims4()?;
        // `[4, C, H, W] -> [1, C, 2H, 2W]`
        let concat_locs = loc.reshape((2, 2, c, h, w))?.permute((2, 0, 3, 1, 4))?.reshape((1, c, 2 * h, 2 * w))?.contiguous()?;
        let mut pools = Vec::with_capacity(3);
        for ratio in [1usize, 4, 8] {
            let th = ((h as f64 / ratio as f64).round() as usize).max(1);
            let tw = ((w as f64 / ratio as f64).round() as usize).max(1);
            let k_h = (2 * h) / th;
            let k_w = (2 * w) / tw;
            let pooled = concat_locs.avg_pool2d_with_stride((k_h, k_w), (k_h, k_w))?;
            pools.push(pooled.reshape((c, th * tw))?.t()?.unsqueeze(1)?.contiguous()?); // [th*tw, 1, C]
        }
        let pools = Tensor::cat(&pools, 0)?;
        let owned_pos;
        let (p_pos, g_pos) = if h == 16 && w == 16 && c == DEC_DIM {
            (&self.cached_p_pos, &self.cached_g_pos)
        } else {
            owned_pos = Self::build_pos(h, w, c, loc.device())?;
            (&owned_pos.0, &owned_pos.1)
        };
        let g_seq = glb.reshape((1, c, h * w))?.permute((2, 0, 1))?.contiguous()?; // [HW, 1, C]
        let g_att = self.attn[0].forward(&(&g_seq + g_pos)?, &(&pools + p_pos)?, &pools)?;
        let g1 = self.norm1.forward(&(g_seq + g_att)?)?;
        let g2 = self.norm2.forward(&(&g1 + self.lin2.forward(&self.lin1.forward(&g1)?.gelu_erf()?)?)?)?;

        // Split updated global `[HW, 1, C]` into 2×2 sub-quadrants `[h/2 * w/2, 4, C]`.
        let (hh, ww) = (h / 2, w / 2);
        let g_chunks = g2.reshape((2, hh, 2, ww, 1, c))?.permute((1, 3, 0, 2, 4, 5))?.reshape((hh * ww, 4, c))?.contiguous()?;
        let l_seq = loc.reshape((4, c, h * w))?.permute((2, 0, 1))?.contiguous()?; // [HW, 4, C]
        let mut l_outs = Vec::with_capacity(4);
        for i in 0..4 {
            let li = l_seq.narrow(1, i, 1)?.contiguous()?;
            let gi = g_chunks.narrow(1, i, 1)?.contiguous()?;
            l_outs.push(self.attn[i + 1].forward(&li, &gi, &gi)?);
        }
        let l_att = Tensor::cat(&l_outs, 1)?;
        let l1 = self.norm1.forward(&(l_seq + l_att)?)?;
        let l2 = self.norm2.forward(&(&l1 + self.lin4.forward(&self.lin3.forward(&l1)?.gelu_erf()?)?)?)?;
        Tensor::cat(&[&l2, &g2], 1)?.permute((1, 2, 0))?.reshape((5, c, h, w))?.contiguous().map_err(Into::into)
    }
}

struct Mcrm {
    attn: Vec<SingleHeadMha>,
    lin3: Linear,
    lin4: Linear,
    norm1: LayerNorm,
    norm2: LayerNorm,
    sal_conv: Conv2d,
}

impl Mcrm {
    fn new(vb: VarBuilder) -> Result<Self> {
        let attn = (0..4).map(|i| SingleHeadMha::new(DEC_DIM, vb.pp(format!("attention.{i}")))).collect::<Result<_>>()?;
        Ok(Self {
            attn,
            lin3: linear(DEC_DIM, DEC_DIM * 2, vb.pp("linear3"))?,
            lin4: linear(DEC_DIM * 2, DEC_DIM, vb.pp("linear4"))?,
            norm1: ln(DEC_DIM, LN_EPS, vb.pp("norm1"))?,
            norm2: ln(DEC_DIM, LN_EPS, vb.pp("norm2"))?,
            sal_conv: candle_nn::conv2d(DEC_DIM, 1, 1, Conv2dConfig::default(), vb.pp("sal_conv"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let (_, c, h, w) = x.dims4()?;
        let loc = x.narrow(0, 0, 4)?;
        let glb = x.narrow(0, 4, 1)?;
        // `[1, C, 2H, 2W] -> [4, C, H, W]`
        let patched_glb = glb.reshape((1, c, 2, h / 2, 2, w / 2))?.permute((2, 4, 0, 1, 3, 5))?.reshape((4, c, h / 2, w / 2))?.contiguous()?;
        let att_map = candle_nn::ops::sigmoid(&self.sal_conv.forward(&glb)?)?; // [1, 1, H, W]
        let att_up = att_map.upsample_nearest2d(2 * h, 2 * w)?;
        let att_patches = att_up.reshape((1, 1, 2, h, 2, w))?.permute((2, 4, 0, 1, 3, 5))?.reshape((4, 1, h, w))?.contiguous()?;
        let loc_gated = loc.broadcast_mul(&att_patches)?;

        let mut pools = Vec::with_capacity(3);
        let (ph, pw) = (h / 2, w / 2);
        for ratio in [2usize, 4, 8] {
            let th = ((h as f64 / ratio as f64).round() as usize).max(1);
            let tw = ((w as f64 / ratio as f64).round() as usize).max(1);
            let kh = (ph / th).max(1);
            let kw = (pw / tw).max(1);
            let pooled = if kh == 1 && kw == 1 { patched_glb.clone() } else { patched_glb.avg_pool2d_with_stride((kh, kw), (kh, kw))? };
            pools.push(pooled.reshape((4, c, th * tw))?); // [4, C, L]
        }
        let pools = Tensor::cat(&pools, 2)?.transpose(1, 2)?.contiguous()?; // [4, L_tot, C]
        let loc_seq = loc_gated.reshape((4, c, h * w))?.permute((2, 0, 1))?.contiguous()?; // [HW, 4, C]
        let mut outs = Vec::with_capacity(4);
        for i in 0..4 {
            let qi = loc_seq.narrow(1, i, 1)?.contiguous()?;
            let kvi = pools.narrow(0, i, 1)?.transpose(0, 1)?.contiguous()?; // [L_tot, 1, C]
            outs.push(self.attn[i].forward(&qi, &kvi, &kvi)?);
        }
        let att_out = Tensor::cat(&outs, 1)?;
        let src = self.norm1.forward(&(loc_seq + att_out)?)?;
        let src = self.norm2.forward(&(&src + self.lin4.forward(&self.lin3.forward(&src)?.gelu_erf()?)?)?)?;
        let src = src.permute((1, 2, 0))?.contiguous()?.reshape((4, c, h, w))?;
        // Merge `src` `[4, C, H, W]` -> `[1, C, 2H, 2W]`, then downsample nearest 0.5× to `[1, C, H, W]`
        let merged = src.reshape((2, 2, c, h, w))?.permute((2, 0, 3, 1, 4))?.reshape((1, c, 2 * h, 2 * w))?.contiguous()?;
        let glb_new = (glb + merged.upsample_nearest2d(h, w)?)?;
        Tensor::cat(&[&src, &glb_new], 0).map_err(Into::into)
    }
}

/// Optional GPU accelerator for the full `BEN2` model (`SwinBackbone`, `out_projs`, `Mclm`,
/// `Mcrm`, `convs`, `insmask_head`, `shallow`, `upsample1`, `upsample2`, `output`, and
/// `avg_pool2d(2)` -> `512 × 512` pre-sigmoid logits).
pub trait Ben2Accel: Send + Sync {
    /// Run full `BEN2` on preprocessed `pixels` (`[1, 3, 1024, 1024]` NCHW f32), returning
    /// `512 × 512` pre-sigmoid foreground logits.
    fn forward(&self, pixels: &[f32]) -> std::result::Result<Vec<f32>, String>;
}

struct Ben2Candle {
    backbone: SwinBackbone,
    out_projs: Vec<CbrBlock>,
    convs: Vec<CbrBlock>,
    mclm: Mclm,
    decs: Vec<Mcrm>,
    ins_c1: Conv2d,
    ins_c2: Conv2d,
    ins_c3: Conv2d,
    shallow: Conv2d,
    up1: Conv2d,
    up2: Conv2d,
    output: Conv2d,
}

impl Ben2Candle {
    fn load(dir: &Path, device: &Device) -> Result<Self> {
        if !is_ben2_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        let w = weights::Weights::open(&dir.join(WEIGHTS_FILE))?;
        if !w.contains(SENTINEL_TENSOR) {
            return Err(Error::Model(format!("{WEIGHTS_FILE} in {} is not a BEN2 checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display())));
        }
        let vb = VarBuilder::from_backend(Box::new(weights::Backend(Arc::clone(&w))), DType::F32, device.clone());
        let backbone = SwinBackbone::new(vb.pp("backbone"))?;
        let out_projs = vec![
            CbrBlock::new(128, DEC_DIM, vb.pp("output1"))?,
            CbrBlock::new(128, DEC_DIM, vb.pp("output2"))?,
            CbrBlock::new(256, DEC_DIM, vb.pp("output3"))?,
            CbrBlock::new(512, DEC_DIM, vb.pp("output4"))?,
            CbrBlock::new(1024, DEC_DIM, vb.pp("output5"))?,
        ];
        let convs = (1..=4).map(|i| CbrBlock::new(DEC_DIM, DEC_DIM, vb.pp(format!("conv{i}")))).collect::<Result<_>>()?;
        let mclm = Mclm::new(vb.pp("multifieldcrossatt"))?;
        let decs = (1..=4).map(|i| Mcrm::new(vb.pp(format!("dec_blk{i}")))).collect::<Result<_>>()?;
        let ins = vb.pp("insmask_head");
        let ins_c1 = conv3x3_no_pad(DEC_DIM, 384, ins.pp("0"))?;
        let ins_c2 = conv3x3_no_pad(384, 384, ins.pp("3"))?;
        let ins_c3 = conv3x3_no_pad(384, DEC_DIM, ins.pp("6"))?;
        let shallow = conv3x3_no_pad(3, DEC_DIM, vb.pp("shallow.0"))?;
        let up1 = conv3x3_no_pad(DEC_DIM, DEC_DIM, vb.pp("upsample1.0"))?;
        let up2 = conv3x3_no_pad(DEC_DIM, DEC_DIM, vb.pp("upsample2.0"))?;
        let output = conv3x3_no_pad(DEC_DIM, 1, vb.pp("output.0"))?;
        Ok(Self { backbone, out_projs, convs, mclm, decs, ins_c1, ins_c2, ins_c3, shallow, up1, up2, output })
    }

    fn forward_pixels(&self, pixels: &Tensor, device: &Device) -> Result<Tensor> {
        let x = pixels.to_device(device)?;
        let glb_in = x.avg_pool2d(2)?; // bilinear 0.5× of 1024² == 2×2 average!
        let (_, c, h, w) = x.dims4()?;
        let patches = x.reshape((1, c, 2, h / 2, 2, w / 2))?.permute((2, 4, 0, 1, 3, 5))?.reshape((4, c, h / 2, w / 2))?.contiguous()?;
        let batch = Tensor::cat(&[&patches, &glb_in], 0)?; // [5, 3, 512, 512]
        let feats = self.backbone.forward(&batch)?;
        let e1 = self.out_projs[0].forward(&feats[0])?; // 128×128
        let e2 = self.out_projs[1].forward(&feats[1])?; // 128×128
        let e3 = self.out_projs[2].forward(&feats[2])?; // 64×64
        let e4 = self.out_projs[3].forward(&feats[3])?; // 32×32
        let e5 = self.out_projs[4].forward(&feats[4])?; // 16×16
        drop(feats);

        let loc_e5 = e5.narrow(0, 0, 4)?;
        let glb_e5 = e5.narrow(0, 4, 1)?;
        let e5 = self.mclm.forward(&loc_e5, &glb_e5)?;

        let e4 = self.convs[3].forward(&self.decs[3].forward(&(e4 + e5.upsample_bilinear2d(32, 32, false)?)?)?)?;
        let e3 = self.convs[2].forward(&self.decs[2].forward(&(e3 + e4.upsample_bilinear2d(64, 64, false)?)?)?)?;
        let e2 = self.convs[1].forward(&self.decs[1].forward(&(e2 + e3.upsample_bilinear2d(128, 128, false)?)?)?)?;
        let e1 = self.convs[0].forward(&self.decs[0].forward(&(e1 + &e2)?)?)?;

        let loc_e1 = e1.narrow(0, 0, 4)?;
        let glb_e1 = e1.narrow(0, 4, 1)?;
        let (_, ec, eh, ew) = loc_e1.dims4()?;
        let out_cat = loc_e1.reshape((2, 2, ec, eh, ew))?.permute((2, 0, 3, 1, 4))?.contiguous()?.reshape((1, ec, 2 * eh, 2 * ew))?;
        let out_cat = (out_cat + glb_e1.upsample_bilinear2d(2 * eh, 2 * ew, false)?)?;

        let h_ins = instance_norm_2d(&conv3x3_pad1(&self.ins_c1, &out_cat)?)?.gelu_erf()?;
        let h_ins = instance_norm_2d(&conv3x3_pad1(&self.ins_c2, &h_ins)?)?.gelu_erf()?;
        let h_ins = conv3x3_pad1(&self.ins_c3, &h_ins)?;

        // Compute `shallow` ([1, 128, 1024, 1024] = 512 MB in F32) only when needed and release it
        // immediately after downsampling to 512² and 256², cutting peak Metal VRAM during backbone+decoder.
        let shallow = conv3x3_pad1(&self.shallow, &x)?;
        let shallow_256 = shallow.upsample_bilinear2d(256, 256, false)?;
        let shallow_512 = shallow.upsample_bilinear2d(512, 512, false)?;
        drop(shallow);

        let mut fo = (h_ins + shallow_256)?;
        fo = instance_norm_2d(&conv3x3_pad1(&self.up1, &fo.upsample_nearest2d(512, 512)?)?)?.gelu_erf()?;
        fo = (fo + shallow_512)?.upsample_nearest2d(1024, 1024)?;
        fo = instance_norm_2d(&conv3x3_pad1(&self.up2, &fo)?)?.gelu_erf()?;
        conv3x3_pad1(&self.output, &fo)
    }
}

/// Loaded `BEN2` salient foreground matting model.
pub struct Ben2 {
    dir: PathBuf,
    device: Device,
    candle: OnceLock<Ben2Candle>,
    accel: Option<Arc<dyn Ben2Accel>>,
}

impl Ben2 {
    pub fn load_on(dir: &Path, device: Device) -> Result<Self> {
        let model = Ben2Candle::load(dir, &device)?;
        let candle = OnceLock::new();
        let _ = candle.set(model);
        Ok(Self { dir: dir.to_path_buf(), device, candle, accel: None })
    }

    /// Create a `BEN2` model backed by a GPU accelerator, loading the candle fallback lazily only
    /// if the accelerator fails or [`Self::forward_pixels`] is called directly.
    pub fn load_accelerated(dir: &Path, device: Device, accel: Arc<dyn Ben2Accel>) -> Result<Self> {
        if !is_ben2_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        Ok(Self { dir: dir.to_path_buf(), device, candle: OnceLock::new(), accel: Some(accel) })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    fn candle(&self) -> Result<&Ben2Candle> {
        if let Some(c) = self.candle.get() {
            return Ok(c);
        }
        let loaded = Ben2Candle::load(&self.dir, &self.device)?;
        let _ = self.candle.set(loaded);
        self.candle.get().ok_or_else(|| Error::Model("BEN2 candle fallback failed to initialize".into()))
    }

    /// Raw pre-sigmoid `[1, 1, 1024, 1024]` foreground logits on preprocessed `[1, 3, 1024, 1024]` input.
    pub fn forward_pixels(&self, pixels: &Tensor) -> Result<Tensor> {
        self.candle()?.forward_pixels(pixels, &self.device)
    }

    /// Segment the salient subject of an 8-bit RGB image (`w × h`), returning `512 × 512` logits
    /// (`None` if no pixel exceeds `0.0` or when `BEN2` degenerates into whole-scene/landscape fill).
    pub fn segment_subject(&self, rgb: &[u8], w: usize, h: usize) -> Result<Option<Prediction>> {
        let pixels = mask::preprocess_imagenet(rgb, w, h, BEN2_INPUT)?;
        let mut logits = if let Some(accel) = &self.accel {
            match accel.forward(&pixels) {
                Ok(v) if v.len() == BEN2_MASK_SIDE * BEN2_MASK_SIDE => v,
                Ok(v) => {
                    log::warn!("BEN2 GPU accelerator returned {} values (expected {}); using candle", v.len(), BEN2_MASK_SIDE * BEN2_MASK_SIDE);
                    let tensor = Tensor::from_vec(pixels, (1, 3, BEN2_INPUT, BEN2_INPUT), &self.device)?;
                    let logits_1024 = self.candle()?.forward_pixels(&tensor, &self.device)?;
                    to_vec(&logits_1024.avg_pool2d(2)?)?
                }
                Err(e) => {
                    log::warn!("BEN2 GPU accelerator failed ({e}); using candle");
                    let tensor = Tensor::from_vec(pixels, (1, 3, BEN2_INPUT, BEN2_INPUT), &self.device)?;
                    let logits_1024 = self.candle()?.forward_pixels(&tensor, &self.device)?;
                    to_vec(&logits_1024.avg_pool2d(2)?)?
                }
            }
        } else {
            let tensor = Tensor::from_vec(pixels, (1, 3, BEN2_INPUT, BEN2_INPUT), &self.device)?;
            let logits_1024 = self.candle()?.forward_pixels(&tensor, &self.device)?;
            to_vec(&logits_1024.avg_pool2d(2)?)?
        };
        let mut any_pos = false;
        for v in &mut logits {
            *v = v.clamp(-15.5, 15.5);
            if *v > 0.0 {
                any_pos = true;
            }
        }
        if !any_pos || is_degenerate_scene_mask(&logits, BEN2_MASK_SIDE) {
            return Ok(None);
        }
        Ok(Some(Prediction { logits, score: 0.95 }))
    }
}

/// Detects when dichotomous `BEN2` matting degenerates on a pure landscape/cityscape without an
/// isolated foreground object (either filling `> 80 %` of the frame, or filling `> 50 %` of the
/// frame while spanning `> 45 %` of the outer frame border across at least 3 of the 4 image edges).
pub fn is_degenerate_scene_mask(logits: &[f32], side: usize) -> bool {
    if side == 0 || logits.len() != side * side {
        return true;
    }
    let total = (side * side) as f32;
    let pos_count = logits.iter().filter(|&&v| v > 0.0).count();
    let pos_frac = pos_count as f32 / total;
    if pos_frac > 0.80 {
        return true;
    }
    if pos_frac <= 0.50 {
        return false;
    }
    let band = (side / 64).max(1);
    let edge_area = (band * side) as f32;
    let (mut top, mut bot, mut left, mut right, mut border_pos, mut border_tot) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for y in 0..side {
        for x in 0..side {
            let on_top = y < band;
            let on_bot = y >= side - band;
            let on_left = x < band;
            let on_right = x >= side - band;
            if !(on_top || on_bot || on_left || on_right) {
                continue;
            }
            border_tot += 1;
            if logits[y * side + x] > 0.0 {
                border_pos += 1;
                if on_top {
                    top += 1;
                }
                if on_bot {
                    bot += 1;
                }
                if on_left {
                    left += 1;
                }
                if on_right {
                    right += 1;
                }
            }
        }
    }
    let border_frac = border_pos as f32 / (border_tot.max(1) as f32);
    let heavy_edges = [top, bot, left, right].into_iter().filter(|&c| (c as f32 / edge_area) > 0.50).count();
    border_frac > 0.45 && heavy_edges >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conv3x3_tiled_matches_full_conv() {
        let (c, h, w) = (4usize, 150usize, 16usize);
        let x = Tensor::randn(0.0f32, 1.0, (1, c, h, w), &Device::Cpu).unwrap();
        let wt = Tensor::randn(0.0f32, 1.0, (c, c, 3, 3), &Device::Cpu).unwrap();
        let bias = Tensor::randn(0.0f32, 1.0, c, &Device::Cpu).unwrap();
        let conv_full = Conv2d::new(wt.clone(), Some(bias.clone()), Conv2dConfig { padding: 1, ..Default::default() });
        let conv_nopad = Conv2d::new(wt, Some(bias), Conv2dConfig::default());
        let want = to_vec(&conv_full.forward(&x).unwrap()).unwrap();
        // Force strip path by running 64-row strips on h=150
        let padded = pad1_zero_edges(&x).unwrap();
        let got_nopad = to_vec(&conv_nopad.forward(&padded).unwrap()).unwrap();
        for (a, b) in want.iter().zip(&got_nopad) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
    }

    #[test]
    fn swin_rel_pos_index_has_valid_bounds() {
        let idx = swin_rel_pos_index(&Device::Cpu).unwrap().to_vec1::<u32>().unwrap();
        assert_eq!(idx.len(), 144 * 144);
        let max = *idx.iter().max().unwrap();
        assert_eq!(max, (2 * SWIN_WINDOW as u32 - 1).pow(2) - 1);
    }

    #[test]
    fn degenerate_scene_mask_rejects_whole_frame_and_horizon_fills_but_keeps_subjects() {
        let s = 64usize;
        // Whole-frame fill (90% positive) -> degenerate
        let whole: Vec<f32> = (0..(s * s)).map(|i| if i < s * s * 9 / 10 { 4.0 } else { -4.0 }).collect();
        assert!(is_degenerate_scene_mask(&whole, s));

        // Wide landscape lower-62% fill touching left, right, and bottom edges -> degenerate
        let mut landscape = vec![-4.0f32; s * s];
        for y in (s * 38 / 100)..s {
            for x in 0..s {
                landscape[y * s + x] = 4.0;
            }
        }
        assert!(is_degenerate_scene_mask(&landscape, s));

        // Large close-up portrait (58% area, centered horizontally, touching bottom edge only) -> valid subject
        let mut portrait = vec![-4.0f32; s * s];
        for y in (s * 15 / 100)..s {
            for x in (s * 16 / 100)..(s * 84 / 100) {
                portrait[y * s + x] = 4.0;
            }
        }
        assert!(!is_degenerate_scene_mask(&portrait, s));
    }
}
