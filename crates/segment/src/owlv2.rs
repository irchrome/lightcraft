//! OWLv2 (`google/owlv2-base-patch16-ensemble`, Apache-2.0) open-vocabulary object detector in
//! pure Rust on candle.
//!
//! Detects arbitrary free-text concepts (e.g. `"praying mantis"`, `"the red car"`,
//! `"construction crane"`) as normalized `[x0, y0, x1, y1]` bounding boxes fed into `SAM 2.1 Large`
//! for crisp pixel segmentation.
//!
//! Modified work (Apache License 2.0, §4(b)): ported by the LightCraft contributors in 2026 from
//! the Python/PyTorch OWLv2 implementation in Hugging Face Transformers
//! (`models/owlv2/modeling_owlv2.py`), Copyright The HuggingFace Team and Google Research,
//! licensed under Apache License 2.0; translated to Rust on candle. See NOTICE.

use std::path::Path;
use std::sync::Arc;

use candle_core::{D, DType, Device, IndexOp, Module, Tensor};
use candle_nn::{Conv2d, Conv2dConfig, Embedding, LayerNorm, Linear, VarBuilder};

use crate::nn::{Attention, linear, ln, quick_gelu, to_vec};
use crate::sam2::{Sam2, Sam2Encoded};
use crate::tokenizer::Tokenizer;
use crate::{Error, Prediction, Result, WEIGHTS_FILE, mask, weights};

pub const OWLV2_INPUT: usize = 960;
const PATCH: usize = 16;
const GRID: usize = OWLV2_INPUT / PATCH; // 60
const PATCHES: usize = GRID * GRID; // 3600

const V_HIDDEN: usize = 768;
const V_INTER: usize = 3072;
const V_HEADS: usize = 12;
const V_LAYERS: usize = 12;

const T_HIDDEN: usize = 512;
const T_INTER: usize = 2048;
const T_HEADS: usize = 8;
const T_LAYERS: usize = 12;
const T_MAX_LEN: usize = 16;
const VOCAB_SIZE: usize = 49_408;

const PROJ_DIM: usize = 512;
const LN_EPS: f64 = 1e-5;
const CLIP_MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
const CLIP_STD: [f32; 3] = [0.26862954, 0.26130258, 0.27577711];
const SENTINEL_TENSOR: &str = "class_head.logit_scale.weight";

pub fn is_owlv2_dir(dir: &Path) -> bool {
    dir.join(WEIGHTS_FILE).is_file() && dir.join("vocab.json").is_file() && dir.join("merges.txt").is_file()
}

struct QuickMlp {
    fc1: Linear,
    fc2: Linear,
}

impl QuickMlp {
    fn new(hidden: usize, inter: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self { fc1: linear(hidden, inter, vb.pp("fc1"))?, fc2: linear(inter, hidden, vb.pp("fc2"))? })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let h = quick_gelu(&self.fc1.forward(x)?)?;
        Ok(self.fc2.forward(&h)?)
    }
}

struct ClipLayer {
    ln1: LayerNorm,
    attn: Attention,
    ln2: LayerNorm,
    mlp: QuickMlp,
}

impl ClipLayer {
    fn new(hidden: usize, inter: usize, heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            ln1: ln(hidden, LN_EPS, vb.pp("layer_norm1"))?,
            attn: Attention::named(hidden, hidden, heads, "out_proj", vb.pp("self_attn"))?,
            ln2: ln(hidden, LN_EPS, vb.pp("layer_norm2"))?,
            mlp: QuickMlp::new(hidden, inter, vb.pp("mlp"))?,
        })
    }

    fn forward(&self, x: &Tensor, bias: Option<&Tensor>) -> Result<Tensor> {
        let h = self.ln1.forward(x)?;
        let x = (x + self.attn.forward(&h, &h, &h, bias)?)?;
        let h2 = self.ln2.forward(&x)?;
        Ok((x + self.mlp.forward(&h2)?)?)
    }
}

struct BoxHead {
    d0: Linear,
    d1: Linear,
    d2: Linear,
}

impl BoxHead {
    fn new(vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            d0: linear(V_HIDDEN, V_HIDDEN, vb.pp("dense0"))?,
            d1: linear(V_HIDDEN, V_HIDDEN, vb.pp("dense1"))?,
            d2: linear(V_HIDDEN, 4, vb.pp("dense2"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let h = self.d0.forward(x)?.gelu_erf()?;
        let h = self.d1.forward(&h)?.gelu_erf()?;
        Ok(self.d2.forward(&h)?)
    }
}

fn l2_normalize_last(x: &Tensor) -> Result<Tensor> {
    let norm = (x.sqr()?.sum_keepdim(D::Minus1)?.sqrt()? + 1e-6)?;
    Ok(x.broadcast_div(&norm)?)
}

fn compute_box_bias(device: &Device) -> Result<Tensor> {
    let g = GRID as f32;
    let size_v = 1.0f32 / g;
    let sb = (size_v + 1e-4).ln() - (1.0 - size_v + 1e-4).ln();
    let mut data = Vec::with_capacity(PATCHES * 4);
    for y in 1..=GRID {
        let cy = (y as f32 / g).clamp(0.0, 1.0);
        let yb = (cy + 1e-4).ln() - (1.0 - cy + 1e-4).ln();
        for x in 1..=GRID {
            let cx = (x as f32 / g).clamp(0.0, 1.0);
            let xb = (cx + 1e-4).ln() - (1.0 - cx + 1e-4).ln();
            data.extend_from_slice(&[xb, yb, sb, sb]);
        }
    }
    Ok(Tensor::from_vec(data, (PATCHES, 4), device)?)
}

fn text_causal_padding_bias(valid: &[bool], device: &Device) -> Result<Tensor> {
    let len = valid.len();
    let mut b = vec![0.0f32; len * len];
    for i in 0..len {
        for j in 0..len {
            if j > i || !valid[j] {
                b[i * len + j] = f32::MIN;
            }
        }
    }
    Ok(Tensor::from_vec(b, (1, 1, len, len), device)?)
}

/// Cached per-photo OWLv2 image detections features (invariant to text prompts).
pub struct OwlEncoded {
    /// Original photo aspect scale factors to convert `[0..1]` padded-square boxes into
    /// normalized unpadded photo coordinates `[0..1]`: `(max_wh / w, max_wh / h)`.
    scale_x: f32,
    scale_y: f32,
    /// `[PATCHES, PROJ_DIM]` L2-normalized projected patch embeddings.
    class_embeds: Tensor,
    /// `[PATCHES]` additive logit shift.
    logit_shift: Vec<f32>,
    /// `[PATCHES]` multiplicative logit scale (`elu(s) + 1`).
    logit_scale: Vec<f32>,
    /// `[PATCHES, 4]` predicted boxes in `(x0, y0, x1, y1)` normalized to padded square `0..1`.
    boxes_xyxy: Vec<f32>,
}

/// Loaded OWLv2 open-vocabulary detector.
pub struct Owlv2 {
    device: Device,
    tokenizer: Tokenizer,
    v_patch: Conv2d,
    v_cls: Tensor,
    v_pos: Tensor,
    v_pre_ln: LayerNorm,
    v_layers: Vec<ClipLayer>,
    v_post_ln: LayerNorm,
    root_ln: LayerNorm,
    class_dense0: Linear,
    class_shift: Linear,
    class_scale: Linear,
    box_head: BoxHead,
    box_bias: Tensor,
    t_tok: Embedding,
    t_pos: Tensor,
    t_layers: Vec<ClipLayer>,
    t_final_ln: LayerNorm,
    t_proj: Linear,
}

impl Owlv2 {
    pub fn load_on(dir: &Path, device: Device) -> Result<Self> {
        if !is_owlv2_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        let w = weights::Weights::open(&dir.join(WEIGHTS_FILE))?;
        if !w.contains(SENTINEL_TENSOR) {
            return Err(Error::Model(format!("{WEIGHTS_FILE} in {} is not an OWLv2 checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display())));
        }
        let tokenizer = Tokenizer::load(dir)?;
        let vb = VarBuilder::from_backend(Box::new(weights::Backend(Arc::clone(&w))), DType::F32, device.clone());
        let owl = vb.pp("owlv2");
        let vm = owl.pp("vision_model");
        let v_emb = vm.pp("embeddings");
        let v_patch =
            candle_nn::conv2d_no_bias(3, V_HIDDEN, PATCH, Conv2dConfig { stride: PATCH, ..Default::default() }, v_emb.pp("patch_embedding"))?;
        let v_cls = v_emb.get(V_HIDDEN, "class_embedding")?.reshape((1, 1, V_HIDDEN))?;
        let v_pos = v_emb.get((PATCHES + 1, V_HIDDEN), "position_embedding.weight")?.unsqueeze(0)?;
        let v_pre_ln = ln(V_HIDDEN, LN_EPS, vm.pp("pre_layernorm"))?;
        let v_layers =
            (0..V_LAYERS).map(|i| ClipLayer::new(V_HIDDEN, V_INTER, V_HEADS, vm.pp(format!("encoder.layers.{i}")))).collect::<Result<_>>()?;
        let v_post_ln = ln(V_HIDDEN, LN_EPS, vm.pp("post_layernorm"))?;

        let root_ln = ln(V_HIDDEN, LN_EPS, vb.pp("layer_norm"))?;
        let ch = vb.pp("class_head");
        let class_dense0 = linear(V_HIDDEN, PROJ_DIM, ch.pp("dense0"))?;
        let class_shift = linear(V_HIDDEN, 1, ch.pp("logit_shift"))?;
        let class_scale = linear(V_HIDDEN, 1, ch.pp("logit_scale"))?;
        let box_head = BoxHead::new(vb.pp("box_head"))?;
        let box_bias = compute_box_bias(&device)?;

        let tm = owl.pp("text_model");
        let t_tok = candle_nn::embedding(VOCAB_SIZE, T_HIDDEN, tm.pp("embeddings.token_embedding"))?;
        let t_pos = tm.get((T_MAX_LEN, T_HIDDEN), "embeddings.position_embedding.weight")?.unsqueeze(0)?;
        let t_layers =
            (0..T_LAYERS).map(|i| ClipLayer::new(T_HIDDEN, T_INTER, T_HEADS, tm.pp(format!("encoder.layers.{i}")))).collect::<Result<_>>()?;
        let t_final_ln = ln(T_HIDDEN, LN_EPS, tm.pp("final_layer_norm"))?;
        let t_proj_w = owl.get((PROJ_DIM, T_HIDDEN), "text_projection.weight")?;
        let t_proj = Linear::new(t_proj_w, None);

        Ok(Self {
            device,
            tokenizer,
            v_patch,
            v_cls,
            v_pos,
            v_pre_ln,
            v_layers,
            v_post_ln,
            root_ln,
            class_dense0,
            class_shift,
            class_scale,
            box_head,
            box_bias,
            t_tok,
            t_pos,
            t_layers,
            t_final_ln,
            t_proj,
        })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Encode an 8-bit RGB photo (`w × h`), preserving aspect ratio in `960 × 960` gray-padded square.
    pub fn encode(&self, rgb: &[u8], w: usize, h: usize) -> Result<OwlEncoded> {
        let (pixels, _, _) = mask::preprocess_padded(rgb, w, h, OWLV2_INPUT, [0.5; 3], CLIP_MEAN, CLIP_STD)?;
        let tensor = Tensor::from_vec(pixels, (1, 3, OWLV2_INPUT, OWLV2_INPUT), &self.device)?;
        self.encode_pixels(&tensor, w, h)
    }

    /// Encode preprocessed `[1, 3, 960, 960]` pixels (`src_w × src_h` sets the target aspect box scaling).
    pub fn encode_pixels(&self, pixels: &Tensor, src_w: usize, src_h: usize) -> Result<OwlEncoded> {
        let mut x = self.v_patch.forward(&pixels.to_device(&self.device)?)?.flatten_from(2)?.transpose(1, 2)?.contiguous()?;
        x = Tensor::cat(&[&self.v_cls, &x], 1)?.broadcast_add(&self.v_pos)?;
        x = self.v_pre_ln.forward(&x)?;
        for l in &self.v_layers {
            x = l.forward(&x, None)?;
        }
        let post = self.v_post_ln.forward(&x)?;
        let cls_out = post.narrow(1, 0, 1)?.contiguous()?;
        let patches = post.narrow(1, 1, PATCHES)?.contiguous()?;
        let image_feats = self.root_ln.forward(&patches.broadcast_mul(&cls_out)?)?.squeeze(0)?; // [3600, 768]

        let class_embeds = l2_normalize_last(&self.class_dense0.forward(&image_feats)?)?;
        let logit_shift = to_vec(&self.class_shift.forward(&image_feats)?)?;
        let raw_scale = to_vec(&self.class_scale.forward(&image_feats)?)?;
        let logit_scale = raw_scale.into_iter().map(|s| (if s >= 0.0 { s } else { s.exp() - 1.0 }) + 1.0).collect();

        let cxcywh = candle_nn::ops::sigmoid(&(self.box_head.forward(&image_feats)? + &self.box_bias)?)?;
        let raw_boxes = to_vec(&cxcywh)?;
        let mut boxes_xyxy = Vec::with_capacity(PATCHES * 4);
        for chunk in raw_boxes.as_chunks::<4>().0 {
            let (cx, cy, bw, bh) = (chunk[0], chunk[1], chunk[2], chunk[3]);
            boxes_xyxy.extend_from_slice(&[cx - 0.5 * bw, cy - 0.5 * bh, cx + 0.5 * bw, cy + 0.5 * bh]);
        }

        let long = src_w.max(src_h).max(1) as f32;
        Ok(OwlEncoded {
            scale_x: long / src_w.max(1) as f32,
            scale_y: long / src_h.max(1) as f32,
            class_embeds,
            logit_shift,
            logit_scale,
            boxes_xyxy,
        })
    }

    fn encode_text(&self, query: &str) -> Result<Tensor> {
        let (ids, valid, eos_pos) = self.tokenizer.encode_padded(query, T_MAX_LEN, 0);
        let ids_t = Tensor::from_vec(ids, (1, T_MAX_LEN), &self.device)?;
        let mut x = (self.t_tok.forward(&ids_t)? + &self.t_pos)?;
        let bias = text_causal_padding_bias(&valid, &self.device)?;
        for l in &self.t_layers {
            x = l.forward(&x, Some(&bias))?;
        }
        let x = self.t_final_ln.forward(&x)?;
        let pooled = x.i((0, eos_pos))?.unsqueeze(0)?; // [1, 512]
        let proj = self.t_proj.forward(&pooled)?;
        l2_normalize_last(&proj)
    }

    /// Detect bounding boxes in normalized unpadded photo coords `[x0, y0, x1, y1]` for comma-separated
    /// queries (returns `Vec<(box_xyxy, score)>`, NMS-filtered).
    pub fn detect(&self, enc: &OwlEncoded, text: &str, threshold: f32) -> Result<Vec<([f32; 4], f32)>> {
        let phrases: Vec<&str> = text.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        if phrases.is_empty() {
            return Ok(Vec::new());
        }
        let mut best_scores = vec![0.0f32; PATCHES];
        for phrase in phrases {
            let te = self.encode_text(phrase)?; // [1, 512]
            let dots = to_vec(&enc.class_embeds.contiguous()?.matmul(&te.t()?.contiguous()?)?.squeeze(1)?)?;
            for (i, d) in dots.into_iter().enumerate() {
                let logit = (d + enc.logit_shift[i]) * enc.logit_scale[i];
                let score = 1.0 / (1.0 + (-logit).exp());
                if score > best_scores[i] {
                    best_scores[i] = score;
                }
            }
        }
        let mut cands: Vec<([f32; 4], f32)> = Vec::new();
        for (i, &score) in best_scores.iter().enumerate() {
            if score < threshold {
                continue;
            }
            let b = &enc.boxes_xyxy[i * 4..i * 4 + 4];
            let x0 = (b[0] * enc.scale_x).clamp(0.0, 1.0);
            let y0 = (b[1] * enc.scale_y).clamp(0.0, 1.0);
            let x1 = (b[2] * enc.scale_x).clamp(0.0, 1.0);
            let y1 = (b[3] * enc.scale_y).clamp(0.0, 1.0);
            if x1 > x0 + 1e-3 && y1 > y0 + 1e-3 {
                cands.push(([x0, y0, x1, y1], score));
            }
        }
        cands.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut kept: Vec<([f32; 4], f32)> = Vec::with_capacity(12);
        for (bx, sc) in cands {
            if kept.iter().all(|(k, _)| box_iou(bx, *k) < 0.45) {
                kept.push((bx, sc));
                if kept.len() >= 12 {
                    break;
                }
            }
        }
        Ok(kept)
    }

    /// Detect boxes for `text` and segment each with `SAM 2.1`, unioning into one mask.
    pub fn segment_text(&self, enc: &OwlEncoded, sam2: &Sam2, sam2_enc: &Sam2Encoded, text: &str) -> Result<Option<Prediction>> {
        let mut dets = self.detect(enc, text, 0.16)?;
        if dets.is_empty() {
            dets = self.detect(enc, text, 0.12)?;
        }
        if dets.is_empty() {
            return Ok(None);
        }
        let mut combined = vec![-16.0f32; crate::sam2::SAM2_MASK_SIDE * crate::sam2::SAM2_MASK_SIDE];
        let mut best_score = 0.0f32;
        for (bx, sc) in dets {
            let p = sam2.segment_box(sam2_enc, bx, &[])?;
            best_score = best_score.max(sc);
            for (dst, src) in combined.iter_mut().zip(&p.logits) {
                *dst = dst.max(*src);
            }
        }
        if !combined.iter().any(|&v| v > 0.0) {
            return Ok(None);
        }
        Ok(Some(Prediction { logits: combined, score: best_score }))
    }
}

fn box_iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let ix0 = a[0].max(b[0]);
    let iy0 = a[1].max(b[1]);
    let ix1 = a[2].min(b[2]);
    let iy1 = a[3].min(b[3]);
    let inter = (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0);
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    inter / (area_a + area_b - inter).max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_bias_and_iou_behave_reasonably() {
        let bb = compute_box_bias(&Device::Cpu).unwrap();
        assert_eq!(bb.dims(), [PATCHES, 4]);
        let iou = box_iou([0.1, 0.1, 0.5, 0.5], [0.3, 0.3, 0.7, 0.7]);
        assert!((iou - 0.04 / (0.16 + 0.16 - 0.04)).abs() < 1e-5);
        assert_eq!(box_iou([0.0, 0.0, 0.2, 0.2], [0.5, 0.5, 0.8, 0.8]), 0.0);
    }
}
