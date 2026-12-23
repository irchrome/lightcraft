//! EoMT (`tue-mps/coco_panoptic_eomt_base_640_2x`, MIT) inference in pure Rust on candle.
//!
//! Computes 133-class COCO panoptic segmentation (sky, trees, people, buildings, water, grass,
//! road, animals, vehicles, furniture) at `640 × 640` in a single ViT pass, providing:
//! 1. Semantic/panoptic masks (`320 × 320` logits) for `Sky` and scene/stuff `Describe` prompts.
//! 2. Instance priors (`person`, animals, vehicles, …) used to steer `SAM 2.1 Large` clicks toward
//!    whole objects and separate multiple clicked objects cleanly.
//!
//! Modified work (Apache License 2.0, §4(b)): ported by the LightCraft contributors in 2026 from
//! the Python/PyTorch EoMT implementation in Hugging Face Transformers
//! (`models/eomt/modeling_eomt.py`), Copyright The HuggingFace Team and Eindhoven University of
//! Technology (TU/e), licensed under Apache License 2.0 / MIT; translated to Rust on candle. See NOTICE.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use candle_core::{DType, Device, IndexOp, Module, Tensor};
use candle_nn::{Conv2d, Conv2dConfig, ConvTranspose2d, ConvTranspose2dConfig, LayerNorm, VarBuilder};

use crate::nn::{Attention, Mlp, linear, ln, ln_channels, to_vec};
use crate::sam2::InstancePrior;
use crate::{Error, Prediction, Result, WEIGHTS_FILE, mask, weights};

pub const EOMT_INPUT: usize = 640;
pub const EOMT_MASK_SIDE: usize = 320;
const PATCH: usize = 16;
const GRID: usize = EOMT_INPUT / PATCH; // 40
const PATCH_TOKENS: usize = GRID * GRID; // 1600
const HIDDEN: usize = 768;
const INTERMEDIATE: usize = 3072;
const HEADS: usize = 12;
const LAYERS: usize = 12;
const QUERY_START: usize = 9; // LAYERS - num_blocks(3)
const QUERIES: usize = 200;
const REGISTERS: usize = 4;
const NUM_LABELS: usize = 133;
const LN_EPS: f64 = 1e-6;
const LOGIT_GRID: usize = 160;
const SENTINEL_TENSOR: &str = "class_predictor.weight";

const THING_LIMIT: usize = 80;

pub fn is_eomt_dir(dir: &Path) -> bool {
    dir.join(WEIGHTS_FILE).is_file()
}

/// Depthwise 3 × 3 conv (`padding = 1`, `groups = C`) implemented with 9 shifted slices so Metal
/// runs 9 vectorized elementwise kernels instead of `C` separate single-channel conv dispatches.
fn depthwise_conv3x3_pad1(x: &Tensor, weight: &Tensor) -> Result<Tensor> {
    let (b, c, h, w) = x.dims4()?;
    let dev = x.device();
    let dtype = x.dtype();
    let z_tb = Tensor::zeros((b, c, 1, w), dtype, dev)?;
    let pad_h = Tensor::cat(&[&z_tb, x, &z_tb], 2)?;
    let z_lr = Tensor::zeros((b, c, h + 2, 1), dtype, dev)?;
    let padded = Tensor::cat(&[&z_lr, &pad_h, &z_lr], 3)?;
    let mut acc: Option<Tensor> = None;
    for dy in 0..3 {
        for dx in 0..3 {
            let patch = padded.narrow(2, dy, h)?.narrow(3, dx, w)?;
            let wt = weight.i((.., 0, dy, dx))?.reshape((1, c, 1, 1))?;
            let term = patch.broadcast_mul(&wt)?;
            acc = Some(match acc {
                Some(prev) => (prev + term)?,
                None => term,
            });
        }
    }
    acc.ok_or_else(|| Error::Model("empty kernel".into()))
}

struct EomtLayer {
    norm1: LayerNorm,
    attn: Attention,
    ls1: Tensor,
    norm2: LayerNorm,
    mlp: Mlp,
    ls2: Tensor,
}

impl EomtLayer {
    fn new(vb: VarBuilder) -> Result<Self> {
        Ok(Self {
            norm1: ln(HIDDEN, LN_EPS, vb.pp("norm1"))?,
            attn: Attention::named(HIDDEN, HIDDEN, HEADS, "out_proj", vb.pp("attention"))?,
            ls1: vb.get(HIDDEN, "layer_scale1.lambda1")?.reshape((1, 1, HIDDEN))?,
            norm2: ln(HIDDEN, LN_EPS, vb.pp("norm2"))?,
            mlp: Mlp::new(HIDDEN, INTERMEDIATE, true, vb.pp("mlp"))?,
            ls2: vb.get(HIDDEN, "layer_scale2.lambda1")?.reshape((1, 1, HIDDEN))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let h = self.norm1.forward(x)?;
        let a = self.attn.forward(&h, &h, &h, None)?.broadcast_mul(&self.ls1)?;
        let x = (x + a)?;
        let h2 = self.norm2.forward(&x)?;
        let m = self.mlp.forward(&h2)?.broadcast_mul(&self.ls2)?;
        Ok((x + m)?)
    }
}

struct ScaleLayer {
    conv1: ConvTranspose2d,
    conv2_w: Tensor,
    ln2d: LayerNorm,
}

impl ScaleLayer {
    fn new(vb: VarBuilder) -> Result<Self> {
        let cfg = ConvTranspose2dConfig { stride: 2, ..Default::default() };
        Ok(Self {
            conv1: candle_nn::conv_transpose2d(HIDDEN, HIDDEN, 2, cfg, vb.pp("conv1"))?,
            conv2_w: vb.get((HIDDEN, 1, 3, 3), "conv2.weight")?,
            ln2d: ln(HIDDEN, LN_EPS, vb.pp("layernorm2d"))?,
        })
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let y = self.conv1.forward(x)?.gelu_erf()?;
        let y = depthwise_conv3x3_pad1(&y, &self.conv2_w)?;
        ln_channels(&y, &self.ln2d)
    }
}

/// One confident query from EoMT, stored as `320 × 320` unpadded mask logits over normalized `0..1`.
#[derive(Clone, Debug)]
struct QueryMask {
    label: usize,
    prob: f32,
    logits: Vec<f32>,
}

/// Cached per-photo EoMT panoptic segmentation.
pub struct EomtEncoded {
    queries: Vec<QueryMask>,
    instances: Vec<InstancePrior>,
    instance_labels: Vec<usize>,
}

impl EomtEncoded {
    /// Thing instances (`person`, animals, vehicles, …) detected in the photo, usable by SAM 2.
    pub fn instances(&self) -> &[InstancePrior] {
        &self.instances
    }

    /// Panoptic margin mask for a slice of COCO panoptic label ids (`0..133`), `None` if nothing matches.
    pub fn logits_for_labels(&self, labels: &[usize]) -> Option<Vec<f32>> {
        let n = EOMT_MASK_SIDE * EOMT_MASK_SIDE;
        let matched: Vec<&QueryMask> = self.queries.iter().filter(|q| q.prob >= 0.45 && labels.contains(&q.label)).collect();
        if matched.is_empty() {
            return None;
        }
        let others: Vec<&QueryMask> = self.queries.iter().filter(|q| q.prob >= 0.45 && !labels.contains(&q.label)).collect();
        let mut out = Vec::with_capacity(n);
        let mut any_pos = false;
        for i in 0..n {
            let mut pos = -16.0f32;
            for q in &matched {
                let s = q.logits[i] + q.prob.max(1e-4).ln();
                pos = pos.max(s);
            }
            let mut neg = 0.0f32;
            for q in &others {
                let s = q.logits[i] + q.prob.max(1e-4).ln();
                neg = neg.max(s);
            }
            let v = (pos - neg).clamp(-15.5, 15.5);
            if v > 0.0 {
                any_pos = true;
            }
            out.push(v);
        }
        any_pos.then_some(out)
    }

    /// Thing-instance bounding boxes matching `labels` (for SAM 2 box refinement).
    pub fn boxes_for_labels(&self, labels: &[usize]) -> Vec<[f32; 4]> {
        self.instances.iter().zip(&self.instance_labels).filter_map(|(inst, &lbl)| labels.contains(&lbl).then_some(inst.box_xyxy)).collect()
    }
}

/// Optional GPU accelerator for the full `EoMT` panoptic model (`640 × 640` NCHW f32 ->
/// `(masks_queries_logits [200*160*160], class_queries_logits [200*134])`).
pub trait EomtAccel: Send + Sync {
    /// Run `EoMT` on preprocessed `[1, 3, 640, 640]` NCHW f32 pixels, returning
    /// `(masks_raw [200 * 160 * 160], classes_raw [200 * 134])`.
    fn forward_raw(&self, pixels: &[f32]) -> std::result::Result<(Vec<f32>, Vec<f32>), String>;
}

struct EomtCandle {
    patch: Conv2d,
    cls_token: Tensor,
    register_tokens: Tensor,
    pos_embed: Tensor,
    layers: Vec<EomtLayer>,
    query: Tensor,
    layernorm: LayerNorm,
    class_predictor: candle_nn::Linear,
    mask_fc1: candle_nn::Linear,
    mask_fc2: candle_nn::Linear,
    mask_fc3: candle_nn::Linear,
    upscale: Vec<ScaleLayer>,
}

impl EomtCandle {
    fn load(dir: &Path, device: &Device) -> Result<Self> {
        if !is_eomt_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        let w = weights::Weights::open(&dir.join(WEIGHTS_FILE))?;
        if !w.contains(SENTINEL_TENSOR) {
            return Err(Error::Model(format!("{WEIGHTS_FILE} in {} is not an EoMT checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display())));
        }
        let vb = VarBuilder::from_backend(Box::new(weights::Backend(Arc::clone(&w))), DType::F32, device.clone());
        let emb = vb.pp("embeddings");
        let p_cfg = Conv2dConfig { stride: PATCH, ..Default::default() };
        let patch = candle_nn::conv2d(3, HIDDEN, PATCH, p_cfg, emb.pp("patch_embeddings.projection"))?;
        let cls_token = emb.get((1, 1, HIDDEN), "cls_token")?;
        let register_tokens = emb.get((1, REGISTERS, HIDDEN), "register_tokens")?;
        let pos_embed = emb.get((PATCH_TOKENS, HIDDEN), "position_embeddings.weight")?.unsqueeze(0)?;
        let mut layers = Vec::with_capacity(LAYERS);
        for i in 0..LAYERS {
            layers.push(EomtLayer::new(vb.pp(format!("layers.{i}")))?);
        }
        let query = vb.get((QUERIES, HIDDEN), "query.weight")?.unsqueeze(0)?;
        let layernorm = ln(HIDDEN, LN_EPS, vb.pp("layernorm"))?;
        let class_predictor = linear(HIDDEN, NUM_LABELS + 1, vb.pp("class_predictor"))?;
        let mh = vb.pp("mask_head");
        let mask_fc1 = linear(HIDDEN, HIDDEN, mh.pp("fc1"))?;
        let mask_fc2 = linear(HIDDEN, HIDDEN, mh.pp("fc2"))?;
        let mask_fc3 = linear(HIDDEN, HIDDEN, mh.pp("fc3"))?;
        let up_vb = vb.pp("upscale_block.block");
        let upscale = vec![ScaleLayer::new(up_vb.pp("0"))?, ScaleLayer::new(up_vb.pp("1"))?];
        Ok(Self { patch, cls_token, register_tokens, pos_embed, layers, query, layernorm, class_predictor, mask_fc1, mask_fc2, mask_fc3, upscale })
    }

    fn forward_raw(&self, pixels: &Tensor, device: &Device) -> Result<(Vec<f32>, Vec<f32>)> {
        let patches = self.patch.forward(&pixels.to_device(device)?)?.flatten_from(2)?.transpose(1, 2)?.contiguous()?;
        let patches = patches.broadcast_add(&self.pos_embed)?;
        let mut hidden = Tensor::cat(&[&self.cls_token, &self.register_tokens, &patches], 1)?;
        for (i, layer) in self.layers.iter().enumerate() {
            if i == QUERY_START {
                hidden = Tensor::cat(&[&self.query, &hidden], 1)?;
            }
            hidden = layer.forward(&hidden)?;
        }
        let seq = self.layernorm.forward(&hidden)?;
        let q_tok = seq.narrow(1, 0, QUERIES)?.contiguous()?;
        let class_logits = self.class_predictor.forward(&q_tok)?;
        let spatial = seq.narrow(1, QUERIES + 1 + REGISTERS, PATCH_TOKENS)?.transpose(1, 2)?.reshape((1, HIDDEN, GRID, GRID))?.contiguous()?;
        let mut up = spatial;
        for blk in &self.upscale {
            up = blk.forward(&up)?;
        }
        let q_mask = self.mask_fc1.forward(&q_tok)?.gelu_erf()?;
        let q_mask = self.mask_fc2.forward(&q_mask)?.gelu_erf()?;
        let q_mask = self.mask_fc3.forward(&q_mask)?.contiguous()?;
        let up_flat = up.contiguous()?.reshape((1, HIDDEN, LOGIT_GRID * LOGIT_GRID))?;
        let mask_logits = q_mask.matmul(&up_flat)?.reshape((QUERIES, LOGIT_GRID, LOGIT_GRID))?;
        Ok((to_vec(&mask_logits)?, to_vec(&class_logits)?))
    }
}

/// Loaded EoMT panoptic model.
pub struct Eomt {
    dir: PathBuf,
    device: Device,
    candle: OnceLock<EomtCandle>,
    accel: Option<Arc<dyn EomtAccel>>,
}

impl Eomt {
    pub fn load_on(dir: &Path, device: Device) -> Result<Self> {
        let model = EomtCandle::load(dir, &device)?;
        let candle = OnceLock::new();
        let _ = candle.set(model);
        Ok(Self { dir: dir.to_path_buf(), device, candle, accel: None })
    }

    /// Create an `EoMT` model backed by a GPU accelerator, loading the candle fallback lazily only
    /// if the accelerator fails or [`Self::forward_raw`] is called directly.
    pub fn load_accelerated(dir: &Path, device: Device, accel: Arc<dyn EomtAccel>) -> Result<Self> {
        if !is_eomt_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        Ok(Self { dir: dir.to_path_buf(), device, candle: OnceLock::new(), accel: Some(accel) })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    fn candle(&self) -> Result<&EomtCandle> {
        if let Some(c) = self.candle.get() {
            return Ok(c);
        }
        let loaded = EomtCandle::load(&self.dir, &self.device)?;
        let _ = self.candle.set(loaded);
        self.candle.get().ok_or_else(|| Error::Model("EoMT candle fallback failed to initialize".into()))
    }

    /// Run raw EoMT forward pass on `[1, 3, 640, 640]` normalized pixels, returning
    /// `(masks_queries_logits [200*160*160], class_queries_logits [200*134])` for parity tests.
    pub fn forward_raw(&self, pixels: &Tensor) -> Result<(Vec<f32>, Vec<f32>)> {
        self.candle()?.forward_raw(pixels, &self.device)
    }

    /// Encode an 8-bit RGB photo (`w × h`), preserving aspect ratio in `640 × 640`.
    pub fn encode(&self, rgb: &[u8], w: usize, h: usize) -> Result<EomtEncoded> {
        let (pixels, sw, sh) = mask::preprocess_padded(rgb, w, h, EOMT_INPUT, [0.0; 3], [0.485, 0.456, 0.406], [0.229, 0.224, 0.225])?;
        let (masks_raw, classes_raw) = if let Some(accel) = &self.accel {
            match accel.forward_raw(&pixels) {
                Ok((m, c)) if m.len() == QUERIES * LOGIT_GRID * LOGIT_GRID && c.len() == QUERIES * (NUM_LABELS + 1) => (m, c),
                Ok((m, c)) => {
                    log::warn!("EoMT GPU accelerator returned unexpected lengths ({}, {}); using candle", m.len(), c.len());
                    let tensor = Tensor::from_vec(pixels, (1, 3, EOMT_INPUT, EOMT_INPUT), &self.device)?;
                    self.candle()?.forward_raw(&tensor, &self.device)?
                }
                Err(e) => {
                    log::warn!("EoMT GPU accelerator failed ({e}); using candle");
                    let tensor = Tensor::from_vec(pixels, (1, 3, EOMT_INPUT, EOMT_INPUT), &self.device)?;
                    self.candle()?.forward_raw(&tensor, &self.device)?
                }
            }
        } else {
            let tensor = Tensor::from_vec(pixels, (1, 3, EOMT_INPUT, EOMT_INPUT), &self.device)?;
            self.candle()?.forward_raw(&tensor, &self.device)?
        };
        Ok(decode_queries(&masks_raw, &classes_raw, sw, sh))
    }

    /// Segment a semantic / panoptic concept matching EoMT's 133 COCO classes (`sky`, `trees`, …).
    pub fn segment_labels(&self, enc: &EomtEncoded, labels: &[usize]) -> Option<Prediction> {
        let logits = enc.logits_for_labels(labels)?;
        Some(Prediction { logits, score: 0.9 })
    }
}

fn decode_queries(masks_raw: &[f32], classes_raw: &[f32], sw: usize, sh: usize) -> EomtEncoded {
    let mut queries = Vec::new();
    let stride = NUM_LABELS + 1;
    let plane = LOGIT_GRID * LOGIT_GRID;
    let valid_w = (LOGIT_GRID as f32 * sw as f32 / EOMT_INPUT as f32).clamp(1.0, LOGIT_GRID as f32);
    let valid_h = (LOGIT_GRID as f32 * sh as f32 / EOMT_INPUT as f32).clamp(1.0, LOGIT_GRID as f32);

    for q in 0..QUERIES {
        let row = &classes_raw[q * stride..(q + 1) * stride];
        let max_v = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut sum_e = 0.0f32;
        let mut best_l = 0usize;
        let mut best_v = f32::NEG_INFINITY;
        for (l, &v) in row.iter().enumerate() {
            sum_e += (v - max_v).exp();
            if v > best_v {
                best_v = v;
                best_l = l;
            }
        }
        let prob = (best_v - max_v).exp() / sum_e.max(1e-12);
        if best_l >= NUM_LABELS || prob < 0.35 {
            continue;
        }
        let src = &masks_raw[q * plane..(q + 1) * plane];
        let logits = unpad_and_resize(src, LOGIT_GRID, valid_w, valid_h, EOMT_MASK_SIDE);
        queries.push(QueryMask { label: best_l, prob, logits });
    }

    let (instances, instance_labels) = build_instances(&queries);
    EomtEncoded { queries, instances, instance_labels }
}

fn unpad_and_resize(src: &[f32], src_side: usize, valid_w: f32, valid_h: f32, dst_side: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dst_side * dst_side];
    let at = |x: usize, y: usize| src[y.min(src_side - 1) * src_side + x.min(src_side - 1)];
    let (mw, mh) = ((valid_w - 1.0).max(0.0), (valid_h - 1.0).max(0.0));
    for y in 0..dst_side {
        let fy = (((y as f32 + 0.5) / dst_side as f32) * valid_h - 0.5).clamp(0.0, mh);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        for x in 0..dst_side {
            let fx = (((x as f32 + 0.5) / dst_side as f32) * valid_w - 0.5).clamp(0.0, mw);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
            let bot = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
            out[y * dst_side + x] = top * (1.0 - ty) + bot * ty;
        }
    }
    out
}

fn build_instances(queries: &[QueryMask]) -> (Vec<InstancePrior>, Vec<usize>) {
    let side = EOMT_MASK_SIDE;
    let n = side * side;
    let candidates: Vec<(usize, &QueryMask)> = queries.iter().enumerate().filter(|(_, q)| q.prob >= 0.75).collect();
    if candidates.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut winner = vec![usize::MAX; n];
    for (i, w) in winner.iter_mut().enumerate() {
        let mut best_score = 0.0f32;
        let mut best_q = usize::MAX;
        for &(qi, q) in &candidates {
            let l = q.logits[i];
            if l <= 0.0 {
                continue;
            }
            let sig = 1.0 / (1.0 + (-l).exp());
            let s = q.prob * sig;
            if s > best_score {
                best_score = s;
                best_q = qi;
            }
        }
        *w = best_q;
    }

    let mut out = Vec::new();
    let mut labels = Vec::new();
    for &(qi, q) in &candidates {
        if q.label >= THING_LIMIT {
            continue;
        }
        let mut mask = vec![0u8; n];
        let (mut x0, mut y0, mut x1, mut y1, mut count) = (usize::MAX, usize::MAX, 0usize, 0usize, 0usize);
        for i in 0..n {
            if winner[i] == qi {
                mask[i] = 1;
                let (x, y) = (i % side, i / side);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
                count += 1;
            }
        }
        if count >= 12 && x0 < x1 && y0 < y1 {
            let box_xyxy = [x0 as f32 / side as f32, y0 as f32 / side as f32, x1 as f32 / side as f32, y1 as f32 / side as f32];
            out.push(InstancePrior { id: out.len(), box_xyxy, side, mask });
            labels.push(q.label);
        }
    }
    (out, labels)
}

/// What backend should answer a `Describe` text prompt when EoMT / OWLv2 / BEN2 are available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptMatch {
    /// Salient subject (`BEN2`).
    Subject,
    /// Inverted salient subject (`BEN2` negated).
    Background,
    /// COCO Panoptic class ids (`EoMT`, plus whether all matched classes are discrete "things").
    Panoptic { labels: Vec<usize>, things_only: bool },
    /// Arbitrary open-vocabulary concept (`OWLv2` + `SAM 2.1`).
    OpenVocab,
}

/// Classify a `Describe` text prompt (supports comma-separated lists like `"sky, clouds"` or `"car, road"`).
pub fn classify_prompt(prompt: &str) -> PromptMatch {
    let clean = prompt.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return PromptMatch::OpenVocab;
    }
    if matches!(clean.as_str(), "subject" | "main subject" | "foreground" | "hero") {
        return PromptMatch::Subject;
    }
    if matches!(clean.as_str(), "background" | "bg" | "backdrop") {
        return PromptMatch::Background;
    }

    let mut labels = Vec::new();
    for raw_part in clean.split(',') {
        let part = strip_articles(raw_part);
        if part.is_empty() {
            continue;
        }
        let Some(part_labels) = match_single_concept(&part) else {
            // Any unknown or adjective-qualified phrase (e.g. "the red car", "praying mantis")
            // must go through OWLv2 open-vocab detection rather than returning all COCO objects.
            return PromptMatch::OpenVocab;
        };
        for l in part_labels {
            if !labels.contains(&l) {
                labels.push(l);
            }
        }
    }
    if labels.is_empty() {
        return PromptMatch::OpenVocab;
    }
    let things_only = labels.iter().all(|&l| l < THING_LIMIT);
    PromptMatch::Panoptic { labels, things_only }
}

fn strip_articles(s: &str) -> String {
    let mut words: Vec<&str> = s.split_whitespace().collect();
    while words.first().is_some_and(|w| matches!(*w, "the" | "a" | "an" | "all")) {
        words.remove(0);
    }
    words.join(" ")
}

fn match_single_concept(s: &str) -> Option<Vec<usize>> {
    let exact: &[usize] = match s {
        "sky" | "clouds" | "cloud" | "skies" | "horizon" => &[119],
        "person" | "people" | "human" | "humans" | "man" | "woman" | "men" | "women" | "child" | "children" | "pedestrian" | "pedestrians"
        | "crowd" | "someone" | "portrait" => &[0],
        "tree" | "trees" | "foliage" | "leaves" | "leaf" | "bush" | "bushes" | "forest" | "woods" | "vegetation" | "shrub" | "shrubs" => &[116],
        "plant" | "plants" => &[116, 58],
        "grass" | "lawn" | "meadow" | "turf" | "field" => &[125, 97],
        "water" | "sea" | "ocean" | "lake" | "pond" => &[113, 99, 103],
        "river" | "stream" => &[99, 113],
        "building" | "buildings" | "architecture" | "skyscraper" | "skyscrapers" | "tower" | "city" | "cityscape" => &[129, 91, 101],
        "house" | "houses" => &[91, 129],
        "roof" | "roofs" | "rooftop" => &[101],
        "road" | "roads" | "street" | "streets" | "highway" | "asphalt" => &[100],
        "pavement" | "sidewalk" | "sidewalks" | "path" | "walkway" | "footpath" => &[123, 100],
        "ground" | "floor" => &[123, 100, 126, 90, 87, 122],
        "mountain" | "mountains" | "hill" | "hills" | "peak" | "peaks" => &[124],
        "rock" | "rocks" | "stone" | "stones" | "cliff" | "boulder" => &[130],
        "sand" | "beach" | "desert" => &[102],
        "snow" | "ice" => &[105],
        "wall" | "walls" => &[109, 110, 111, 112, 131],
        "window" | "windows" => &[114, 115],
        "fence" | "fences" | "railing" => &[117],
        "flower" | "flowers" | "blossom" => &[88],
        "fruit" | "fruits" => &[89],
        "bridge" | "bridges" => &[82],
        "dirt" | "soil" | "mud" => &[126],
        "gravel" => &[90],
        "animal" | "animals" => &[14, 15, 16, 17, 18, 19, 20, 21, 22, 23],
        "vehicle" | "vehicles" | "traffic" => &[1, 2, 3, 5, 6, 7],
        "car" | "cars" | "automobile" => &[2],
        "bicycle" | "bicycles" | "bike" | "bikes" => &[1],
        "motorcycle" | "motorcycles" | "motorbike" => &[3],
        "airplane" | "airplanes" | "plane" | "aircraft" => &[4],
        "bus" | "buses" => &[5],
        "train" | "trains" => &[6],
        "truck" | "trucks" => &[7],
        "boat" | "boats" | "ship" | "ships" => &[8],
        "bench" | "benches" => &[13],
        "bird" | "birds" => &[14],
        "cat" | "cats" => &[15],
        "dog" | "dogs" => &[16],
        "horse" | "horses" => &[17],
        "sheep" => &[18],
        "cow" | "cows" => &[19],
        "backpack" | "backpacks" | "bag" => &[24, 26],
        "umbrella" | "umbrellas" => &[25],
        "chair" | "chairs" => &[56],
        "couch" | "sofa" => &[57],
        "table" | "tables" => &[60, 121],
        "stairs" | "steps" => &[106],
        "light" | "lights" | "lamp" => &[92],
        "door" | "doors" => &[86],
        _ => return None,
    };
    Some(exact.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_classification_routes_common_concepts_and_open_vocab() {
        assert_eq!(classify_prompt("sky"), PromptMatch::Panoptic { labels: vec![119], things_only: false });
        assert_eq!(classify_prompt("the trees"), PromptMatch::Panoptic { labels: vec![116], things_only: false });
        assert_eq!(classify_prompt("people"), PromptMatch::Panoptic { labels: vec![0], things_only: true });
        assert_eq!(classify_prompt("car, road"), PromptMatch::Panoptic { labels: vec![2, 100], things_only: false });
        assert_eq!(classify_prompt("subject"), PromptMatch::Subject);
        assert_eq!(classify_prompt("Background"), PromptMatch::Background);
        // Adjective-qualified or non-COCO objects route to OWLv2
        assert_eq!(classify_prompt("the red car"), PromptMatch::OpenVocab);
        assert_eq!(classify_prompt("praying mantis"), PromptMatch::OpenVocab);
        assert_eq!(classify_prompt("construction crane"), PromptMatch::OpenVocab);
    }

    #[test]
    fn depthwise_conv3x3_matches_scalar_reference() {
        let (c, h, w) = (3usize, 4usize, 5usize);
        let x_data: Vec<f32> = (0..(c * h * w)).map(|i| (i as f32) * 0.1 - 1.0).collect();
        let w_data: Vec<f32> = (0..(c * 9)).map(|i| ((i % 7) as f32 - 3.0) * 0.25).collect();
        let x = Tensor::from_vec(x_data.clone(), (1, c, h, w), &Device::Cpu).unwrap();
        let wt = Tensor::from_vec(w_data.clone(), (c, 1, 3, 3), &Device::Cpu).unwrap();
        let got = to_vec(&depthwise_conv3x3_pad1(&x, &wt).unwrap()).unwrap();
        for ch in 0..c {
            for y in 0..h {
                for xx in 0..w {
                    let mut sum = 0.0f32;
                    for ky in 0..3 {
                        for kx in 0..3 {
                            let sy = y as isize + ky as isize - 1;
                            let sx = xx as isize + kx as isize - 1;
                            if (0..h as isize).contains(&sy) && (0..w as isize).contains(&sx) {
                                let xv = x_data[(ch * h + sy as usize) * w + sx as usize];
                                let wv = w_data[(ch * 3 + ky) * 3 + kx];
                                sum += xv * wv;
                            }
                        }
                    }
                    let idx = (ch * h + y) * w + xx;
                    assert!((got[idx] - sum).abs() < 1e-5, "mismatch at {idx}: {} vs {sum}", got[idx]);
                }
            }
        }
    }
}
