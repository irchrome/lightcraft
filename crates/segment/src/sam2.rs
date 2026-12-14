//! SAM 2.1 (`facebook/sam2.1-hiera-large`, Apache-2.0) inference in pure Rust on candle.
//!
//! Point- and box-prompt object segmentation and detail refinement reusing [`tracker::Tracker`]
//! with the `1024 × 1024` Hiera-Large (or Base+) backbone (`256 × 256` low-res mask logits).

use std::path::Path;
use std::sync::Arc;

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;

use crate::tracker::{self, Click, PickMode};
use crate::{Error, MAX_CLICKS, Prediction, Result, WEIGHTS_FILE, hiera, mask, weights};

pub const SAM2_INPUT: usize = hiera::IMAGE;
pub const SAM2_MASK_SIDE: usize = 256;

const SENTINEL_TENSOR: &str = "vision_encoder.backbone.pos_embed_window";

/// An instance segmentation prior (e.g. a person/object detected by EoMT) used to steer
/// interactive clicks toward the whole object and separate adjacent clicked objects.
#[derive(Clone, Debug)]
pub struct InstancePrior {
    pub id: usize,
    /// Normalized `[x0, y0, x1, y1]` bounding box.
    pub box_xyxy: [f32; 4],
    /// Side length of the square binary instance map.
    pub side: usize,
    /// `side × side` `0`/`1` mask (`1` where this instance owns the cell).
    pub mask: Vec<u8>,
}

impl InstancePrior {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        if self.side == 0 || self.mask.len() < self.side * self.side {
            return false;
        }
        let ix = ((x * self.side as f32).floor() as isize).clamp(0, self.side as isize - 1) as usize;
        let iy = ((y * self.side as f32).floor() as isize).clamp(0, self.side as isize - 1) as usize;
        self.mask[iy * self.side + ix] != 0
    }
}

/// Whether `dir` holds a SAM 2.1 checkpoint (`model.safetensors`).
pub fn is_sam2_dir(dir: &Path) -> bool {
    dir.join(WEIGHTS_FILE).is_file()
}

/// Encoded SAM 2.1 image features (cached per photo).
pub struct Sam2Encoded {
    features: tracker::Features,
}

/// Loaded SAM 2.1 model (Hiera-Base+ backbone + SAM 2 tracker decoder).
pub struct Sam2 {
    device: Device,
    backbone: hiera::Hiera,
    tracker: tracker::Tracker,
}

impl Sam2 {
    /// Load `facebook/sam2.1-hiera-base-plus` from `dir` on `device`.
    pub fn load_on(dir: &Path, device: Device) -> Result<Self> {
        if !is_sam2_dir(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        let weights = weights::Weights::open(&dir.join(WEIGHTS_FILE))?;
        if !weights.contains(SENTINEL_TENSOR) {
            return Err(Error::Model(format!("{WEIGHTS_FILE} in {} is not a SAM 2.1 checkpoint (missing `{SENTINEL_TENSOR}`)", dir.display())));
        }
        let vb = VarBuilder::from_backend(Box::new(weights::Backend(Arc::clone(&weights))), DType::F32, device.clone());
        let backbone = hiera::Hiera::new(vb.clone())?;
        let tracker = tracker::Tracker::with_dims(vb, hiera::IMAGE, hiera::GRID)?;
        Ok(Self { device, backbone, tracker })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn is_large(&self) -> bool {
        self.backbone.is_large()
    }

    /// Encode an 8-bit RGB image (`w × h`, row-major), stretched to `1024 × 1024`.
    pub fn encode(&self, rgb: &[u8], w: usize, h: usize) -> Result<Sam2Encoded> {
        let pixels = mask::preprocess_imagenet(rgb, w, h, SAM2_INPUT)?;
        let pixels = Tensor::from_vec(pixels, (1, 3, SAM2_INPUT, SAM2_INPUT), &self.device)?;
        self.encode_pixels(&pixels)
    }

    /// Encode preprocessed `[1, 3, 1024, 1024]` ImageNet-normalized pixels.
    pub fn encode_pixels(&self, pixels: &Tensor) -> Result<Sam2Encoded> {
        let levels = self.backbone.forward(&pixels.to_device(&self.device)?)?;
        let features = self.tracker.features(&levels)?;
        Ok(Sam2Encoded { features })
    }

    /// Segment one object from normalized clicks (`0..1`), matching raw SAM 2 semantics.
    pub fn segment_clicks(&self, enc: &Sam2Encoded, clicks: &[Click]) -> Result<Prediction> {
        if clicks.is_empty() {
            return Err(Error::Model("no clicks".into()));
        }
        if clicks.len() > MAX_CLICKS {
            return Err(Error::Model(format!("at most {MAX_CLICKS} clicks, not {}", clicks.len())));
        }
        let p = self.tracker.predict(&enc.features, clicks, clicks.len() == 1)?;
        let score = p.iou * (1.0 / (1.0 + (-p.object_score).exp()));
        Ok(Prediction { logits: p.logits, score })
    }

    /// Segment an object specified by a normalized `[x0, y0, x1, y1]` box (plus optional refinement clicks).
    pub fn segment_box(&self, enc: &Sam2Encoded, box_xyxy: [f32; 4], clicks: &[Click]) -> Result<Prediction> {
        if clicks.len() > MAX_CLICKS {
            return Err(Error::Model(format!("at most {MAX_CLICKS} clicks, not {}", clicks.len())));
        }
        let p = self.tracker.predict_prompt(&enc.features, clicks, Some(box_xyxy), PickMode::Single)?;
        let score = p.iou * (1.0 / (1.0 + (-p.object_score).exp()));
        Ok(Prediction { logits: p.logits, score })
    }

    /// Segment one or more objects from user `clicks`, using panoptic `instances` (e.g. people from EoMT)
    /// when available so a click on clothing selects the entire person, and spatially separated positive
    /// clicks segment each clicked object cleanly instead of bridging across the background.
    pub fn segment_clicks_guided(&self, enc: &Sam2Encoded, clicks: &[Click], instances: &[InstancePrior]) -> Result<Prediction> {
        if clicks.is_empty() {
            return Err(Error::Model("no clicks".into()));
        }
        if clicks.len() > MAX_CLICKS {
            return Err(Error::Model(format!("at most {MAX_CLICKS} clicks, not {}", clicks.len())));
        }
        let pos: Vec<Click> = clicks.iter().copied().filter(|c| c.positive).collect();
        let neg: Vec<Click> = clicks.iter().copied().filter(|c| !c.positive).collect();
        if pos.is_empty() {
            return self.segment_clicks(enc, clicks);
        }

        let match_inst = |c: Click| instances.iter().position(|inst| inst.contains(c.x, c.y));
        if pos.len() == 1 {
            if let Some(idx) = match_inst(pos[0]) {
                return self.segment_box(enc, instances[idx].box_xyxy, clicks);
            }
            let mode = if neg.is_empty() { PickMode::WholeObject } else { PickMode::Single };
            let p = self.tracker.predict_prompt(&enc.features, clicks, None, mode)?;
            let score = p.iou * (1.0 / (1.0 + (-p.object_score).exp()));
            return Ok(Prediction { logits: p.logits, score });
        }

        // Group positive clicks by instance ownership or spatial/mask overlap (up to 8 positive clicks).
        let inst_hits: Vec<Option<usize>> = pos.iter().map(|&c| match_inst(c)).collect();
        let solo_masks: Option<Vec<Vec<f32>>> = if pos.len() <= 8 {
            let mut v = Vec::with_capacity(pos.len());
            for (i, &c) in pos.iter().enumerate() {
                if let Some(idx) = inst_hits[i] {
                    v.push(self.segment_box(enc, instances[idx].box_xyxy, &[c])?.logits);
                } else {
                    v.push(self.tracker.predict_prompt(&enc.features, &[c], None, PickMode::WholeObject)?.logits);
                }
            }
            Some(v)
        } else {
            None
        };

        let sample_logit = |logits: &[f32], c: Click| -> f32 {
            let ix = ((c.x * SAM2_MASK_SIDE as f32).floor() as isize).clamp(0, SAM2_MASK_SIDE as isize - 1) as usize;
            let iy = ((c.y * SAM2_MASK_SIDE as f32).floor() as isize).clamp(0, SAM2_MASK_SIDE as isize - 1) as usize;
            logits.get(iy * SAM2_MASK_SIDE + ix).copied().unwrap_or(-16.0)
        };

        let n = pos.len();
        let mut parent: Vec<usize> = (0..n).collect();
        let find = |parent: &mut [usize], mut x: usize| {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        };
        for i in 0..n {
            for j in (i + 1)..n {
                let merge = match (inst_hits[i], inst_hits[j]) {
                    (Some(a), Some(b)) => a == b,
                    _ => {
                        let d2 = (pos[i].x - pos[j].x).powi(2) + (pos[i].y - pos[j].y).powi(2);
                        let close = d2 <= 0.14f32.powi(2);
                        let overlap = solo_masks.as_ref().is_some_and(|m| sample_logit(&m[i], pos[j]) > -0.5 || sample_logit(&m[j], pos[i]) > -0.5);
                        close || overlap
                    }
                };
                if merge {
                    let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                    if ri != rj {
                        parent[rj] = ri;
                    }
                }
            }
        }

        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut root_to_group = vec![usize::MAX; n];
        for i in 0..n {
            let r = find(&mut parent, i);
            if root_to_group[r] == usize::MAX {
                root_to_group[r] = groups.len();
                groups.push(Vec::new());
            }
            groups[root_to_group[r]].push(i);
        }

        let run_group = |idxs: &[usize]| -> Result<Prediction> {
            let mut g_clicks: Vec<Click> = idxs.iter().map(|&i| pos[i]).collect();
            g_clicks.extend_from_slice(&neg);
            let box_hit = idxs.iter().find_map(|&i| inst_hits[i]);
            if let Some(inst_idx) = box_hit {
                return self.segment_box(enc, instances[inst_idx].box_xyxy, &g_clicks);
            }
            let mode = if idxs.len() == 1 && neg.is_empty() { PickMode::WholeObject } else { PickMode::Single };
            let p = self.tracker.predict_prompt(&enc.features, &g_clicks, None, mode)?;
            let score = p.iou * (1.0 / (1.0 + (-p.object_score).exp()));
            Ok(Prediction { logits: p.logits, score })
        };

        if groups.len() == 1 {
            return run_group(&groups[0]);
        }

        let mut combined = vec![-16.0f32; SAM2_MASK_SIDE * SAM2_MASK_SIDE];
        let mut best_score = 0.0f32;
        for g in &groups {
            let pred = run_group(g)?;
            best_score = best_score.max(pred.score);
            for (dst, src) in combined.iter_mut().zip(&pred.logits) {
                *dst = dst.max(*src);
            }
        }
        Ok(Prediction { logits: combined, score: best_score })
    }

    /// Segment the subject at the camera's `focus` point (or image centre when `None`).
    pub fn segment_subject(&self, enc: &Sam2Encoded, focus: Option<(f32, f32)>, instances: &[InstancePrior]) -> Result<Option<Prediction>> {
        let (x, y) = focus.unwrap_or((0.5, 0.5));
        let pred = self.segment_clicks_guided(enc, &[Click { x, y, positive: true }], instances)?;
        if pred.logits.iter().any(|&v| v > 0.0) { Ok(Some(pred)) } else { Ok(None) }
    }
}
