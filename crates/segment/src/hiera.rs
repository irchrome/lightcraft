//! SAM 2.1 Hiera vision backbone and FPN neck (`Sam2HieraDetModel` + `Sam2VisionNeck`).
//! Supports both `Hiera-Large` and `Hiera-Base+` checkpoints (auto-detected from tensor shapes).
//!
//! Modified work (Apache License 2.0, §4(b)): ported by the LightCraft contributors in 2026 from
//! the Python/PyTorch SAM 2 code of Hugging Face Transformers (`models/sam2/modeling_sam2.py`),
//! Copyright The HuggingFace Team and Meta Platforms, Inc.; translated to Rust on candle and
//! restructured. See NOTICE.

use candle_core::{DType, Device, Module, Tensor};
use candle_nn::{Conv2d, Conv2dConfig, LayerNorm, Linear, VarBuilder};

use crate::Result;
use crate::nn::{FeedForward, bicubic_resize_nchw, linear, ln, sdpa, to_vec};

pub const IMAGE: usize = 1024;
pub const GRID: usize = 64;
const PATCH_GRID: usize = 256;
const FPN: usize = 256;
const LN_EPS: f64 = 1e-6;

struct HieraSpec {
    blocks_per_stage: [usize; 4],
    embed_dim: [usize; 4],
    num_heads: [usize; 4],
    window_size: [usize; 4],
    global_attn_blocks: &'static [usize],
    stage_ends: [usize; 4],
    pos_bg: (usize, usize),
    pos_win: (usize, usize),
    large: bool,
}

impl HieraSpec {
    const BASE_PLUS: Self = Self {
        blocks_per_stage: [2, 3, 16, 3],
        embed_dim: [112, 224, 448, 896],
        num_heads: [2, 4, 8, 16],
        window_size: [8, 4, 14, 7],
        global_attn_blocks: &[12, 16, 20],
        stage_ends: [1, 4, 20, 23],
        pos_bg: (14, 14),
        pos_win: (8, 8),
        large: false,
    };

    const LARGE: Self = Self {
        blocks_per_stage: [2, 6, 36, 4],
        embed_dim: [144, 288, 576, 1152],
        num_heads: [2, 4, 8, 16],
        window_size: [8, 4, 16, 8],
        global_attn_blocks: &[23, 33, 43],
        stage_ends: [1, 7, 43, 47],
        pos_bg: (7, 7),
        pos_win: (8, 8),
        large: true,
    };
}

/// 2 × 2 max pooling over spatial dims of `[B, H, W, C]`.
fn pool_2x2(x: &Tensor) -> Result<Tensor> {
    let (b, h, w, c) = x.dims4()?;
    let (oh, ow) = (h / 2, w / 2);
    Ok(x.narrow(1, 0, oh * 2)?.narrow(2, 0, ow * 2)?.reshape((b, oh, 2, ow, 2, c))?.max(4)?.max(2)?)
}

/// Pad `[B, H, W, C]` on bottom/right so `H` and `W` are multiples of `win`, then split into
/// `[B * n_h * n_w, win, win, C]`.
pub fn window_partition(x: &Tensor, win: usize) -> Result<(Tensor, (usize, usize))> {
    let (b, h, w, c) = x.dims4()?;
    let pad_h = (win - h % win) % win;
    let pad_w = (win - w % win) % win;
    let mut padded = x.clone();
    if pad_h > 0 {
        let z = Tensor::zeros((b, pad_h, w, c), x.dtype(), x.device())?;
        padded = Tensor::cat(&[&padded, &z], 1)?;
    }
    let ph = h + pad_h;
    if pad_w > 0 {
        let z = Tensor::zeros((b, ph, pad_w, c), x.dtype(), x.device())?;
        padded = Tensor::cat(&[&padded, &z], 2)?;
    }
    let pw = w + pad_w;
    let (nh, nw) = (ph / win, pw / win);
    let windows = padded.reshape((b, nh, win, nw, win, c))?.permute((0, 1, 3, 2, 4, 5))?.reshape((b * nh * nw, win, win, c))?;
    Ok((windows, (ph, pw)))
}

/// Reverse [`window_partition`] and crop back to `(h, w)`.
pub fn window_unpartition(windows: &Tensor, win: usize, pad_hw: (usize, usize), hw: (usize, usize)) -> Result<Tensor> {
    let (ph, pw) = pad_hw;
    let (h, w) = hw;
    let (nh, nw) = (ph / win, pw / win);
    let (bw, _, _, c) = windows.dims4()?;
    let b = bw / (nh * nw);
    let x = windows.reshape((b, nh, nw, win, win, c))?.permute((0, 1, 3, 2, 4, 5))?.reshape((b, ph, pw, c))?;
    Ok(x.narrow(1, 0, h)?.narrow(2, 0, w)?.contiguous()?)
}

struct MultiScaleAttention {
    qkv: Linear,
    proj: Linear,
    heads: usize,
    head_dim: usize,
    dim_out: usize,
    q_pool: bool,
}

impl MultiScaleAttention {
    fn new(dim_in: usize, dim_out: usize, heads: usize, q_pool: bool, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            qkv: linear(dim_in, dim_out * 3, vb.pp("qkv"))?,
            proj: linear(dim_out, dim_out, vb.pp("proj"))?,
            heads,
            head_dim: dim_out / heads,
            dim_out,
            q_pool,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let (b, mut h, mut w, _) = x.dims4()?;
        let qkv = self.qkv.forward(x)?.reshape((b, h * w, 3, self.heads, self.head_dim))?;
        let q = qkv.narrow(2, 0, 1)?.squeeze(2)?;
        let k = qkv.narrow(2, 1, 1)?.squeeze(2)?;
        let v = qkv.narrow(2, 2, 1)?.squeeze(2)?;
        let q = if self.q_pool {
            let qp = pool_2x2(&q.reshape((b, h, w, self.dim_out))?)?;
            (h, w) = (qp.dim(1)?, qp.dim(2)?);
            qp.reshape((b, h * w, self.heads, self.head_dim))?
        } else {
            q
        };
        let q = q.transpose(1, 2)?.contiguous()?;
        let k = k.transpose(1, 2)?.contiguous()?;
        let v = v.transpose(1, 2)?.contiguous()?;
        let o = sdpa(&q, &k, &v, None, (self.head_dim as f64).powf(-0.5))?;
        let o = o.transpose(1, 2)?.reshape((b, h, w, self.dim_out))?;
        Ok(self.proj.forward(&o)?)
    }
}

struct Block {
    ln1: LayerNorm,
    proj: Option<Linear>,
    attn: MultiScaleAttention,
    ln2: LayerNorm,
    mlp: FeedForward,
    window: usize,
    q_pool: bool,
}

impl Block {
    fn new(spec: &HieraSpec, stage: usize, block: usize, total: usize, vb: VarBuilder) -> Result<Self> {
        let dim_in = if stage > 0 && block == 0 { spec.embed_dim[stage - 1] } else { spec.embed_dim[stage] };
        let dim_out = spec.embed_dim[stage];
        let q_pool = stage > 0 && block == 0;
        let window = if spec.global_attn_blocks.contains(&total) {
            0
        } else if stage > 0 && block == 0 {
            spec.window_size[stage - 1]
        } else {
            spec.window_size[stage]
        };
        let proj = if dim_in != dim_out { Some(linear(dim_in, dim_out, vb.pp("proj"))?) } else { None };
        Ok(Self {
            ln1: ln(dim_in, LN_EPS, vb.pp("layer_norm1"))?,
            proj,
            attn: MultiScaleAttention::new(dim_in, dim_out, spec.num_heads[stage], q_pool, vb.pp("attn"))?,
            ln2: ln(dim_out, LN_EPS, vb.pp("layer_norm2"))?,
            mlp: FeedForward::new_gelu(dim_out, dim_out * 4, dim_out, 2, false, vb.pp("mlp"))?,
            window,
            q_pool,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let normed = self.ln1.forward(x)?;
        let residual = match &self.proj {
            Some(p) => pool_2x2(&p.forward(&normed)?)?,
            None => x.clone(),
        };
        let (_, mut h, mut w, _) = normed.dims4()?;
        let (attn_in, mut pad_hw) = if self.window > 0 { window_partition(&normed, self.window)? } else { (normed, (h, w)) };
        let mut attn_out = self.attn.forward(&attn_in)?;
        let mut win = self.window;
        if self.q_pool {
            win /= 2;
            (h, w) = (residual.dim(1)?, residual.dim(2)?);
            if win > 0 {
                let pad_h = (win - h % win) % win;
                let pad_w = (win - w % win) % win;
                pad_hw = (h + pad_h, w + pad_w);
            }
        }
        if win > 0 {
            attn_out = window_unpartition(&attn_out, win, pad_hw, (h, w))?;
        }
        let x = (residual + attn_out)?;
        let m = self.mlp.forward(&self.ln2.forward(&x)?)?;
        Ok((x + m)?)
    }
}

/// SAM 2.1 Hiera backbone + FPN neck (`vision_encoder` + `no_memory_embedding`).
pub struct Hiera {
    patch: Conv2d,
    pos: Tensor,
    blocks: Vec<Block>,
    convs: Vec<Conv2d>,
    no_memory: Tensor,
    stage_ends: [usize; 4],
    large: bool,
}

impl Hiera {
    /// Load from root `VarBuilder` (`vision_encoder.*` and `no_memory_embedding`).
    pub fn new(vb: VarBuilder) -> Result<Self> {
        let device = vb.device().clone();
        let ve = vb.pp("vision_encoder");
        let bb = ve.pp("backbone");
        let spec = if bb.contains_tensor("blocks.24.layer_norm1.weight") { HieraSpec::LARGE } else { HieraSpec::BASE_PLUS };
        let patch_cfg = Conv2dConfig { padding: 3, stride: 4, ..Default::default() };
        let c0 = spec.embed_dim[0];
        let patch = candle_nn::conv2d(3, c0, 7, patch_cfg, bb.pp("patch_embed.projection"))?;

        // Windowed positional embedding: bicubic(pos_embed, 256×256) + tiled pos_embed_window (8×8)
        let bg = to_vec(&bb.get((1, c0, spec.pos_bg.0, spec.pos_bg.1), "pos_embed")?.to_device(&Device::Cpu)?)?;
        let win = to_vec(&bb.get((1, c0, spec.pos_win.0, spec.pos_win.1), "pos_embed_window")?.to_device(&Device::Cpu)?)?;
        let bg_up = bicubic_resize_nchw(&bg, c0, spec.pos_bg.0, spec.pos_bg.1, PATCH_GRID, PATCH_GRID);
        let mut pos_nhwc = vec![0f32; PATCH_GRID * PATCH_GRID * c0];
        for ch in 0..c0 {
            for y in 0..PATCH_GRID {
                for x in 0..PATCH_GRID {
                    let b_v = bg_up[(ch * PATCH_GRID + y) * PATCH_GRID + x];
                    let w_v = win[(ch * spec.pos_win.0 + (y % spec.pos_win.0)) * spec.pos_win.1 + (x % spec.pos_win.1)];
                    pos_nhwc[(y * PATCH_GRID + x) * c0 + ch] = b_v + w_v;
                }
            }
        }
        let pos = Tensor::from_vec(pos_nhwc, (1, PATCH_GRID, PATCH_GRID, c0), &device)?;

        let mut blocks = Vec::with_capacity(spec.blocks_per_stage.iter().sum());
        let mut total = 0;
        for (stage, &count) in spec.blocks_per_stage.iter().enumerate() {
            for block in 0..count {
                blocks.push(Block::new(&spec, stage, block, total, bb.pp(format!("blocks.{total}")))?);
                total += 1;
            }
        }

        // `vision_encoder.neck.convs.{0..3}` map [stage3, stage2, stage1, stage0] -> 256.
        let nk = ve.pp("neck");
        let convs = [spec.embed_dim[3], spec.embed_dim[2], spec.embed_dim[1], spec.embed_dim[0]]
            .into_iter()
            .enumerate()
            .map(|(i, in_ch)| Ok(candle_nn::conv2d(in_ch, FPN, 1, Conv2dConfig::default(), nk.pp(format!("convs.{i}")))?))
            .collect::<Result<Vec<_>>>()?;

        let no_memory = vb.get((1, 1, FPN), "no_memory_embedding")?.reshape((1, FPN, 1, 1))?;
        Ok(Self { patch, pos, blocks, convs, no_memory, stage_ends: spec.stage_ends, large: spec.large })
    }

    pub fn is_large(&self) -> bool {
        self.large
    }

    /// `pixels`: `[1, 3, 1024, 1024]` ImageNet-normalized. Returns `[256×256, 128×128, 64×64]`
    /// pyramid levels (`[1, 256, S, S]`), with `no_memory_embedding` added to the `64×64` level.
    pub fn forward(&self, pixels: &Tensor) -> Result<Vec<Tensor>> {
        let mut x = self.patch.forward(pixels)?.permute((0, 2, 3, 1))?.broadcast_add(&self.pos)?;
        let mut stages: Vec<Tensor> = Vec::with_capacity(4);
        for (i, blk) in self.blocks.iter().enumerate() {
            x = blk.forward(&x)?;
            if self.stage_ends.contains(&i) {
                stages.push(x.clone());
            }
        }
        // Top-down FPN: `fpn_top_down_levels = [2, 3]` -> only stage 2 adds upsampled stage 3;
        // stages 1 and 0 are lateral 1×1 convolutions only.
        let n = self.convs.len() - 1;
        let mut prev: Option<Tensor> = None;
        let mut fpn = Vec::with_capacity(4);
        for i in (0..=n).rev() {
            let lat = self.convs[n - i].forward(&stages[i].permute((0, 3, 1, 2))?)?;
            let feat = match (i, &prev) {
                (2, Some(p)) => {
                    let (b, c, h, w) = p.dims4()?;
                    let up = p.reshape((b, c, h, 1, w, 1))?.broadcast_as((b, c, h, 2, w, 2))?.reshape((b, c, h * 2, w * 2))?.contiguous()?;
                    (lat + up)?
                }
                _ => lat,
            };
            prev = Some(feat.clone());
            fpn.push(feat);
        }
        // `fpn` holds [32×32, 64×64, 128×128, 256×256]; take last 3 and reverse -> [256, 128, 64]
        let mut levels = vec![fpn[3].clone(), fpn[2].clone(), fpn[1].broadcast_add(&self.no_memory)?];
        // Ensure F32 for downstream tracker consistency
        for l in &mut levels {
            if l.dtype() != DType::F32 {
                *l = l.to_dtype(DType::F32)?;
            }
        }
        Ok(levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_partition_and_q_pool_unpartition_preserve_stage3_shape() {
        // Stage 3 transition (block 21): 64×64 input with window 14 -> 70×70 (25 windows),
        // pooled 2×2 to 7×7 -> unpartitioned with win=7 and cropped back to 32×32.
        let x = Tensor::randn(0f32, 1.0, (1, 64, 64, 16), &Device::Cpu).unwrap();
        let (wins, pad_hw) = window_partition(&x, 14).unwrap();
        assert_eq!(wins.dims(), [25, 14, 14, 16]);
        assert_eq!(pad_hw, (70, 70));
        let pooled = pool_2x2(&wins).unwrap();
        assert_eq!(pooled.dims(), [25, 7, 7, 16]);
        let un = window_unpartition(&pooled, 7, (35, 35), (32, 32)).unwrap();
        assert_eq!(un.dims(), [1, 32, 32, 16]);
    }
}
