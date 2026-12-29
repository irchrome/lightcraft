//! Research module (`IR-19`): uncalibrated broadband IR/visible foliage ratio heuristic.
//!
//! IMPORTANT: This heuristic is **NOT** a calibrated NDVI metric because consumer RGB/IR cameras
//! lack narrow calibrated red/NIR spectral bands. It exists solely to compare pre-mix vs post-mix
//! masking invariance, semi-transparent branch border behavior, highlight clipping ambiguity,
//! and per-region false-positive rates (foliage vs sky vs skin) before deciding whether any
//! spectral mask should be exposed in the UI.

use lightcraft_color::Mat3;
use lightcraft_develop::DevelopSettings;
use lightcraft_raster::{Plane, Rgb32f};
use serde::{Deserialize, Serialize};

use crate::HighlightClipMap;

/// Explicit non-NDVI identifier surfaced in every report (`IR-19`).
pub const HEURISTIC_NAME: &str = "uncalibrated_broadband_foliage_ratio";

/// Whether the ratio mask runs on pre-mix linear RGB or post-mix/post-hue RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FoliageMaskStage {
    PreMix,
    PostMix,
}

/// Optional ground-truth ROI label for evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoliageRoi {
    pub name: String,
    /// One of `"foliage"`, `"sky"`, `"skin"`, `"branchBorder"`, `"highlightClip"`.
    pub kind: String,
    /// Normalized `[x0, y0, x1, y1]` in `0.0..=1.0`.
    pub rect: [f64; 4],
}

/// Metrics computed over one annotated ROI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FoliageRegionStats {
    pub name: String,
    pub kind: String,
    pub pixel_count: usize,
    pub mean_alpha: f32,
    pub positive_rate: f32,
    pub soft_border_fraction: f32,
    pub clipped_fraction: f32,
}

/// Full output of one foliage mask evaluation pass.
#[derive(Clone, Debug, PartialEq)]
pub struct FoliageMaskResult {
    pub stage: FoliageMaskStage,
    pub alpha: Plane,
    pub clipped_mask: Plane,
    pub threshold: f32,
    pub regions: Vec<FoliageRegionStats>,
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn apply_mat3(m: &Mat3, c: [f32; 3]) -> [f32; 3] {
    let r = m.0;
    [
        (r[0][0] * f64::from(c[0]) + r[0][1] * f64::from(c[1]) + r[0][2] * f64::from(c[2])) as f32,
        (r[1][0] * f64::from(c[0]) + r[1][1] * f64::from(c[1]) + r[1][2] * f64::from(c[2])) as f32,
        (r[2][0] * f64::from(c[0]) + r[2][1] * f64::from(c[1]) + r[2][2] * f64::from(c[2])) as f32,
    ]
}

fn post_mix_matrix(d: &DevelopSettings) -> Mat3 {
    if !d.section_enabled("channelMixer") || d.channel_mixer.is_identity() {
        return Mat3::IDENTITY;
    }
    Mat3(d.channel_mixer.rows().map(|r| r.map(|v| v.clamp(-200.0, 200.0) / 100.0)))
}

/// Evaluate the uncalibrated broadband IR/visible foliage heuristic on linear white-balanced RGB.
///
/// - `PreMix` reads `wb_linear` before `channel_mixer` / `ir_mix` / HSL shifts so changing styles
///   or channel permutations cannot move the mask.
/// - `PostMix` applies the active global `channel_mixer` (and optional `strength` interpolation)
///   first, exposing why post-swap masking shifts across recipes.
pub fn evaluate_foliage_mask(
    wb_linear: &Rgb32f,
    settings: &DevelopSettings,
    highlight_clip: Option<&HighlightClipMap>,
    stage: FoliageMaskStage,
    threshold: f32,
    refine_edges: bool,
    rois: &[FoliageRoi],
) -> FoliageMaskResult {
    let (w, h) = (wb_linear.width, wb_linear.height);
    let mix_m = post_mix_matrix(settings);
    let mix_strength = settings.ir_mix.as_ref().map_or(1.0_f32, |st| (st.strength.clamp(0.0, 100.0) / 100.0) as f32);
    let mut alpha = Plane::new(w, h);
    let mut clipped_mask = Plane::new(w, h);
    let mut guide = Plane::new(w, h);

    let thr = threshold.clamp(-0.5, 0.9);
    let eps = 1e-4_f32;
    for y in 0..h {
        let v = if h > 0 { (y as f64 + 0.5) / h as f64 } else { 0.0 };
        for x in 0..w {
            let idx = y * w + x;
            let u = if w > 0 { (x as f64 + 0.5) / w as f64 } else { 0.0 };
            let raw = wb_linear.data.get(idx).copied().unwrap_or([0.0; 3]);
            let clip_w = highlight_clip.map_or(0.0, |hc| hc.sample(u, v));
            let is_clipped = clip_w >= 0.25 || raw[0].max(raw[1]).max(raw[2]) >= 0.98;
            if let Some(slot) = clipped_mask.data.get_mut(idx) {
                *slot = if is_clipped { 1.0 } else { 0.0 };
            }

            let c = match stage {
                FoliageMaskStage::PreMix => raw,
                FoliageMaskStage::PostMix => {
                    let mixed = apply_mat3(&mix_m, raw);
                    let blended = [
                        raw[0] + (mixed[0] - raw[0]) * mix_strength,
                        raw[1] + (mixed[1] - raw[1]) * mix_strength,
                        raw[2] + (mixed[2] - raw[2]) * mix_strength,
                    ];
                    blended.map(|ch| ch.max(0.0))
                }
            };

            let r = c[0].max(0.0);
            let b = c[2].max(0.0);
            let g = c[1].max(0.0);
            let y_lum = (0.2627 * r + 0.6780 * g + 0.0593 * b).max(eps);
            if let Some(slot) = guide.data.get_mut(idx) {
                *slot = y_lum.log2();
            }

            // Uncalibrated broadband contrast: red/NIR excess relative to blue channel.
            let ratio = (r - b) / (r + b + eps);
            let energy_gate = smoothstep(0.015, 0.08, r.max(g).max(b));
            let mut a = smoothstep(thr - 0.12, thr + 0.12, ratio) * energy_gate;
            if is_clipped {
                // Highlight-clipped pixels lose true R/B ratio and cannot be reliably classified.
                a = 0.0;
            }
            if let Some(slot) = alpha.data.get_mut(idx) {
                *slot = a.clamp(0.0, 1.0);
            }
        }
    }

    if refine_edges && w >= 4 && h >= 4 {
        let mut refined = alpha.clone();
        // Lightweight joint edge-aware smoothing on log-luminance guide for semi-transparent branch borders.
        let radius = 1_isize;
        let sigma_l = 0.35_f32;
        let inv_2s2 = 0.5 / (sigma_l * sigma_l);
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                let g0 = guide.data[idx];
                let mut num = 0.0_f32;
                let mut den = 0.0_f32;
                for dy in -radius..=radius {
                    let ny = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                    for dx in -radius..=radius {
                        let nx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                        let nidx = ny * w + nx;
                        let dl = guide.data[nidx] - g0;
                        let wt = (-(dl * dl) * inv_2s2).exp();
                        num += wt * alpha.data[nidx];
                        den += wt;
                    }
                }
                if den > 0.0 {
                    let orig = alpha.data[idx];
                    let val = (num / den).clamp(0.0, 1.0);
                    refined.data[idx] = if clipped_mask.data[idx] > 0.5 { 0.0 } else { orig + (val - orig) * 0.65 };
                }
            }
        }
        alpha = refined;
    }

    let mut regions = Vec::with_capacity(rois.len());
    for roi in rois {
        let x0 = (roi.rect[0].min(roi.rect[2]).clamp(0.0, 1.0) * w as f64).floor() as usize;
        let y0 = (roi.rect[1].min(roi.rect[3]).clamp(0.0, 1.0) * h as f64).floor() as usize;
        let x1 = (roi.rect[0].max(roi.rect[2]).clamp(0.0, 1.0) * w as f64).ceil() as usize;
        let y1 = (roi.rect[1].max(roi.rect[3]).clamp(0.0, 1.0) * h as f64).ceil() as usize;
        let (x1, y1) = (x1.min(w), y1.min(h));
        let mut count = 0usize;
        let mut sum_a = 0.0_f64;
        let mut pos = 0usize;
        let mut soft = 0usize;
        let mut clipped = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = y * w + x;
                let a = alpha.data[idx];
                sum_a += f64::from(a);
                if a >= 0.5 {
                    pos += 1;
                }
                if (0.1..=0.9).contains(&a) {
                    soft += 1;
                }
                if clipped_mask.data[idx] > 0.5 {
                    clipped += 1;
                }
                count += 1;
            }
        }
        let inv = if count > 0 { 1.0 / count as f32 } else { 0.0 };
        regions.push(FoliageRegionStats {
            name: roi.name.clone(),
            kind: roi.kind.clone(),
            pixel_count: count,
            mean_alpha: if count > 0 { (sum_a / count as f64) as f32 } else { 0.0 },
            positive_rate: pos as f32 * inv,
            soft_border_fraction: soft as f32 * inv,
            clipped_fraction: clipped as f32 * inv,
        });
    }

    FoliageMaskResult { stage, alpha, clipped_mask, threshold: thr, regions }
}

/// Compare two alpha planes and report mean/max absolute shift and fraction differing by > 0.02.
pub fn compare_alpha_planes(a: &Plane, b: &Plane) -> (f32, f32, f32) {
    let n = a.data.len().min(b.data.len());
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }
    let mut sum = 0.0_f64;
    let mut max_d = 0.0_f32;
    let mut changed = 0usize;
    for i in 0..n {
        let d = (a.data[i] - b.data[i]).abs();
        sum += f64::from(d);
        if d > max_d {
            max_d = d;
        }
        if d > 0.02 {
            changed += 1;
        }
    }
    ((sum / n as f64) as f32, max_d, changed as f32 / n as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::MixRow;

    #[test]
    fn pre_mix_is_invariant_to_channel_swap_while_post_mix_shifts() {
        let img = Rgb32f::from_fn(24, 16, |x, y| {
            if y < 8 {
                [0.10, 0.16, 0.45] // sky
            } else if x < 16 {
                [0.62, 0.25, 0.14] // sunlit IR foliage
            } else {
                [1.0, 1.0, 1.0] // clipped highlight
            }
        });
        let rois = vec![
            FoliageRoi { name: "sky".into(), kind: "sky".into(), rect: [0.0, 0.0, 1.0, 0.45] },
            FoliageRoi { name: "foliage".into(), kind: "foliage".into(), rect: [0.0, 0.55, 0.6, 1.0] },
            FoliageRoi { name: "clip".into(), kind: "highlightClip".into(), rect: [0.7, 0.55, 1.0, 1.0] },
        ];
        let base = DevelopSettings::default();
        let mut swapped = base.clone();
        swapped.channel_mixer.red = MixRow { red: 0.0, green: 0.0, blue: 100.0 };
        swapped.channel_mixer.blue = MixRow { red: 100.0, green: 0.0, blue: 0.0 };

        let pre_a = evaluate_foliage_mask(&img, &base, None, FoliageMaskStage::PreMix, 0.20, true, &rois);
        let pre_b = evaluate_foliage_mask(&img, &swapped, None, FoliageMaskStage::PreMix, 0.20, true, &rois);
        let (mean_d, max_d, _) = compare_alpha_planes(&pre_a.alpha, &pre_b.alpha);
        assert_eq!(mean_d, 0.0);
        assert_eq!(max_d, 0.0);
        assert!(pre_a.regions[1].positive_rate > 0.9);
        assert_eq!(pre_a.regions[0].positive_rate, 0.0);
        assert_eq!(pre_a.regions[2].positive_rate, 0.0);
        assert_eq!(pre_a.regions[2].clipped_fraction, 1.0);

        let post_b = evaluate_foliage_mask(&img, &swapped, None, FoliageMaskStage::PostMix, 0.20, false, &rois);
        let (post_mean_d, _, _) = compare_alpha_planes(&pre_a.alpha, &post_b.alpha);
        assert!(post_mean_d > 0.4, "post-mix swap must dramatically shift mask: {post_mean_d}");
        assert!(post_b.regions[0].positive_rate > 0.9, "sky turns false-positive after R<->B swap");
    }
}
