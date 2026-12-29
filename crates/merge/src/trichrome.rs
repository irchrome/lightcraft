//! Research module (`IR-20`): 3-frame monochrome trichromy alignment, overlap crop,
//! motion/halo diagnostics, and full-resolution 16-bit output assembly.
//!
//! Aligns channel 0 (`R`) and channel 2 (`B`) to reference channel 1 (`G`) using
//! contrast-polarity-invariant log-luminance gradient magnitudes (`|∇ log(Y + 1e-4)|`) so
//! matching succeeds even when foliage/sky invert brightness across IR/visible filters.

use lightcraft_geom::Homography;
use lightcraft_raster::resample::{Filter, fit};
use lightcraft_raster::{Plane, Rgb32f};
use serde::{Deserialize, Serialize};

use crate::align::{self, Alignment};
use crate::features;
use crate::{MergeError, Result};

/// Long edge used solely to detect alignment features (warping always runs at 100% full resolution).
const ALIGN_WORK_EDGE: usize = 1600;

/// Options controlling [`merge_trichrome`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrichromeOptions {
    pub align: bool,
    pub motion_warn_threshold: f32,
    pub motion_refuse_threshold: f32,
    pub refuse_on_motion: bool,
    pub normalize_exposure: bool,
}

impl Default for TrichromeOptions {
    fn default() -> Self {
        Self { align: true, motion_warn_threshold: 0.08, motion_refuse_threshold: 0.35, refuse_on_motion: false, normalize_exposure: false }
    }
}

/// Exact axis-aligned inner overlap rectangle preserved without black borders or downscaling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlapRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub full_width: usize,
    pub full_height: usize,
    pub trimmed_margins_px: [usize; 4],
}

impl OverlapRect {
    pub fn kept_area_fraction(&self) -> f64 {
        let full = (self.full_width as f64) * (self.full_height as f64);
        if full <= 0.0 { 0.0 } else { (self.width as f64 * self.height as f64) / full }
    }
}

/// Per-channel alignment record reported to callers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrichromeChannelAlignment {
    pub channel: &'static str,
    pub model: &'static str,
    pub inliers: usize,
    pub rms_px: f64,
    pub applied: bool,
}

/// Full output of [`merge_trichrome`].
#[derive(Clone, Debug)]
pub struct TrichromeResult {
    /// Full-resolution linear RGB image cropped strictly to [`Self::overlap`].
    pub image: Rgb32f,
    pub overlap: OverlapRect,
    pub alignments: [TrichromeChannelAlignment; 3],
    pub motion_fraction: f32,
    pub edge_fringe_score: f32,
    pub halo_pixel_fraction: f32,
    pub warnings: Vec<String>,
    pub peak_bytes: usize,
}

/// Extract a monochrome plane from a linear RGB frame (average of identical channels for mono sensors).
fn to_mono_plane(img: &Rgb32f) -> Plane {
    let mut out = Plane::new(img.width, img.height);
    for (dst, p) in out.data.iter_mut().zip(img.data.iter()) {
        *dst = ((p[0] + p[1] + p[2]) * (1.0 / 3.0)).max(0.0);
    }
    out
}

/// Contrast-polarity-invariant log-luminance gradient magnitude work image for cross-filter alignment.
fn grad_work_plane(plane: &Plane, max_edge: usize) -> (Plane, f64) {
    let (w, h) = (plane.width, plane.height);
    let scale = if w.max(h) > max_edge { max_edge as f64 / w.max(h) as f64 } else { 1.0 };
    let sw = ((w as f64 * scale).round() as usize).max(4);
    let sh = ((h as f64 * scale).round() as usize).max(4);
    let small = if scale < 1.0 {
        let tmp = Rgb32f::from_fn(w, h, |x, y| {
            let v = plane.data[y * w + x];
            [v, v, v]
        });
        let r = fit(&tmp, sw, sh, Filter::Box);
        to_mono_plane(&r)
    } else {
        plane.clone()
    };

    let (gw, gh) = (small.width, small.height);
    let mut log_p = Plane::new(gw, gh);
    for i in 0..small.data.len() {
        log_p.data[i] = (small.data[i].max(0.0) + 1e-4).ln();
    }
    let mut mag = Plane::new(gw, gh);
    let mut pos: Vec<f32> = Vec::new();
    for y in 1..gh - 1 {
        for x in 1..gw - 1 {
            let gx = log_p.data[y * gw + x + 1] - log_p.data[y * gw + x - 1];
            let gy = log_p.data[(y + 1) * gw + x] - log_p.data[(y - 1) * gw + x];
            let g = (gx * gx + gy * gy).sqrt();
            mag.data[y * gw + gx_wrap(x, gw)] = g;
            if g > 1e-6 {
                pos.push(g);
            }
        }
    }
    let p98 = if pos.is_empty() {
        1e-4
    } else {
        pos.sort_by(f32::total_cmp);
        let idx = ((pos.len() - 1) as f64 * 0.98).round() as usize;
        pos[idx.min(pos.len() - 1)].max(1e-4)
    };
    let inv = 1.0 / p98;
    for v in &mut mag.data {
        *v = (*v * inv).clamp(0.0, 1.0);
    }
    (mag, gw as f64 / w as f64)
}

/// Zero-mean normalized cross-correlation (ZNCC) integer + parabolic sub-pixel translation fallback
/// used when MOPS keypoints are sparse across cross-filter contrast inversions.
///
/// Sign convention: `align::warp` evaluates `out(p) = img(h(p))`, so `wg(x + dx, y + dy)` matches
/// `ref_g(x, y)` directly and yields `h(x, y) = (x + dx / scale, y + dy / scale)`.
fn zncc_translation_fallback(ref_g: &Plane, wg: &Plane, scale: f64) -> Option<Alignment> {
    let w = ref_g.width.min(wg.width) as isize;
    let h = ref_g.height.min(wg.height) as isize;
    if w < 16 || h < 16 || scale <= 0.0 || !scale.is_finite() {
        return None;
    }
    let zncc_at = |dx: isize, dy: isize, step: isize| -> Option<(f64, usize)> {
        let x0 = 1_isize.max(1 - dx);
        let x1 = (w - 1).min(w - 1 - dx);
        let y0 = 1_isize.max(1 - dy);
        let y1 = (h - 1).min(h - 1 - dy);
        if x1 - x0 < 8 || y1 - y0 < 8 {
            return None;
        }
        let mut sum_a = 0.0_f64;
        let mut sum_b = 0.0_f64;
        let mut sum_aa = 0.0_f64;
        let mut sum_bb = 0.0_f64;
        let mut sum_ab = 0.0_f64;
        let mut n = 0usize;
        let mut y = y0;
        while y < y1 {
            let r_row = (y as usize) * ref_g.width;
            let w_row = ((y + dy) as usize) * wg.width;
            let mut x = x0;
            while x < x1 {
                let a = f64::from(ref_g.data[r_row + x as usize]);
                let b = f64::from(wg.data[w_row + (x + dx) as usize]);
                sum_a += a;
                sum_b += b;
                sum_aa += a * a;
                sum_bb += b * b;
                sum_ab += a * b;
                n += 1;
                x += step;
            }
            y += step;
        }
        if n < 32 {
            return None;
        }
        let nf = n as f64;
        let num = sum_ab - (sum_a * sum_b) / nf;
        let da = (sum_aa - (sum_a * sum_a) / nf).max(0.0);
        let db = (sum_bb - (sum_b * sum_b) / nf).max(0.0);
        let denom = (da * db).sqrt();
        if denom <= 1e-12 {
            return None;
        }
        Some((num / denom, n))
    };

    let coarse_step = (w.max(h) / 240).max(1);
    let mut best_c = (0_isize, 0_isize);
    let mut best_zncc = f64::NEG_INFINITY;
    let mut dy = -32_isize;
    while dy <= 32 {
        let mut dx = -32_isize;
        while dx <= 32 {
            if let Some((c, _)) = zncc_at(dx, dy, coarse_step)
                && c > best_zncc
            {
                best_zncc = c;
                best_c = (dx, dy);
            }
            dx += 2;
        }
        dy += 2;
    }

    let fine_step = (w.max(h) / 480).max(1);
    let mut best_f = best_c;
    let mut best_f_zncc = f64::NEG_INFINITY;
    let mut best_n = 0usize;
    for fdy in (best_c.1 - 2)..=(best_c.1 + 2) {
        for fdx in (best_c.0 - 2)..=(best_c.0 + 2) {
            if let Some((c, n)) = zncc_at(fdx, fdy, fine_step)
                && c > best_f_zncc
            {
                best_f_zncc = c;
                best_f = (fdx, fdy);
                best_n = n;
            }
        }
    }

    if !best_f_zncc.is_finite() || best_f_zncc < 0.35 {
        return None;
    }
    if best_f == (0, 0) {
        return Some(Alignment::identity());
    }
    let refine_axis = |c_m1: f64, c_0: f64, c_p1: f64| -> f64 {
        let denom = 2.0 * (c_m1 - 2.0 * c_0 + c_p1);
        if denom < -1e-9 { ((c_m1 - c_p1) / denom).clamp(-0.5, 0.5) } else { 0.0 }
    };
    let cx_m1 = zncc_at(best_f.0 - 1, best_f.1, fine_step).map_or(best_f_zncc, |(c, _)| c);
    let cx_p1 = zncc_at(best_f.0 + 1, best_f.1, fine_step).map_or(best_f_zncc, |(c, _)| c);
    let cy_m1 = zncc_at(best_f.0, best_f.1 - 1, fine_step).map_or(best_f_zncc, |(c, _)| c);
    let cy_p1 = zncc_at(best_f.0, best_f.1 + 1, fine_step).map_or(best_f_zncc, |(c, _)| c);
    let dx_sub = best_f.0 as f64 + refine_axis(cx_m1, best_f_zncc, cx_p1);
    let dy_sub = best_f.1 as f64 + refine_axis(cy_m1, best_f_zncc, cy_p1);
    Some(Alignment {
        h: Homography([1.0, 0.0, dx_sub / scale, 0.0, 1.0, dy_sub / scale, 0.0, 0.0, 1.0]),
        model: "zncc_translation",
        inliers: best_n,
        rms: (1.0 - best_f_zncc).max(0.0),
    })
}

#[inline]
fn gx_wrap(x: usize, w: usize) -> usize {
    x.min(w - 1)
}

fn plane_median(plane: &Plane) -> f32 {
    let step = (plane.data.len() / 50_000).max(1);
    let mut vals: Vec<f32> = plane.data.iter().step_by(step).copied().filter(|v| v.is_finite() && *v > 1e-6).collect();
    if vals.is_empty() {
        return 1.0;
    }
    vals.sort_by(f32::total_cmp);
    vals[vals.len() / 2].max(1e-6)
}

/// Warp a single monochrome plane into reference geometry using `align::warp` (Lanczos-3).
fn warp_plane(plane: &Plane, h: &Homography) -> (Plane, Vec<bool>) {
    if *h == Homography::IDENTITY {
        return (plane.clone(), vec![true; plane.width * plane.height]);
    }
    let rgb = Rgb32f::from_fn(plane.width, plane.height, |x, y| {
        let v = plane.data[y * plane.width + x];
        [v, v, v]
    });
    let (warped, valid) = align::warp(&rgb, h);
    (to_mono_plane(&warped), valid)
}

/// Largest safe axis-aligned inner rectangle where all 3 aligned channels are valid.
fn inner_overlap_rect(w: usize, h: usize, valid: &[bool]) -> OverlapRect {
    let mut left = 0usize;
    let mut right = w;
    let mut top = 0usize;
    let mut bottom = h;
    // Shrink each border inward until every border pixel is valid (bounded, deterministic).
    loop {
        if left >= right || top >= bottom {
            return OverlapRect { x: 0, y: 0, width: 0, height: 0, full_width: w, full_height: h, trimmed_margins_px: [w, h, 0, 0] };
        }
        let top_bad = (left..right).any(|x| !valid[top * w + x]);
        let bot_bad = (left..right).any(|x| !valid[(bottom - 1) * w + x]);
        let left_bad = (top..bottom).any(|y| !valid[y * w + left]);
        let right_bad = (top..bottom).any(|y| !valid[y * w + (right - 1)]);
        if !top_bad && !bot_bad && !left_bad && !right_bad {
            break;
        }
        if top_bad {
            top += 1;
        }
        if bot_bad && bottom > top {
            bottom -= 1;
        }
        if left_bad && left < right {
            left += 1;
        }
        if right_bad && right > left {
            right -= 1;
        }
    }
    OverlapRect {
        x: left,
        y: top,
        width: right.saturating_sub(left),
        height: bottom.saturating_sub(top),
        full_width: w,
        full_height: h,
        trimmed_margins_px: [left, top, w.saturating_sub(right), h.saturating_sub(bottom)],
    }
}

/// Tile-wise polarity-invariant gradient-orientation disagreement (`motion_fraction`) and
/// high-contrast edge chroma halo metrics.
///
/// Cross-filter captures legitimately differ in edge amplitude and contrast polarity, so motion
/// is detected from non-collinear gradient directions (`sin²(Δθ) = 1 - cos²(Δθ)`) on shared edges
/// plus dense unmatched high-frequency texture on flat reference regions.
fn measure_motion_and_halos(img: &Rgb32f) -> (f32, f32, f32) {
    let (w, h) = (img.width, img.height);
    if w < 16 || h < 16 {
        return (0.0, 0.0, 0.0);
    }
    let tile = (w.min(h) / 16).clamp(8, 64);
    let mut active_tiles = 0usize;
    let mut moving_tiles = 0usize;
    let mut edge_px = 0usize;
    let mut halo_px = 0usize;
    let mut fringe_sum = 0.0_f64;

    let mut gx_r = vec![0.0_f32; w * h];
    let mut gy_r = vec![0.0_f32; w * h];
    let mut gx_g = vec![0.0_f32; w * h];
    let mut gy_g = vec![0.0_f32; w * h];
    let mut gx_b = vec![0.0_f32; w * h];
    let mut gy_b = vec![0.0_f32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let p_xp = img.data[y * w + x + 1];
            let p_xm = img.data[y * w + x - 1];
            let p_yp = img.data[(y + 1) * w + x];
            let p_ym = img.data[(y - 1) * w + x];
            let lg = |v: f32| (v.max(0.0) + 0.01).ln();
            let idx = y * w + x;
            gx_r[idx] = lg(p_xp[0]) - lg(p_xm[0]);
            gy_r[idx] = lg(p_yp[0]) - lg(p_ym[0]);
            gx_g[idx] = lg(p_xp[1]) - lg(p_xm[1]);
            gy_g[idx] = lg(p_yp[1]) - lg(p_ym[1]);
            gx_b[idx] = lg(p_xp[2]) - lg(p_xm[2]);
            gy_b[idx] = lg(p_yp[2]) - lg(p_ym[2]);

            let lin_g = |c: usize| {
                let dx = p_xp[c] - p_xm[c];
                let dy = p_yp[c] - p_ym[c];
                (dx * dx + dy * dy).sqrt()
            };
            let max_g = lin_g(0).max(lin_g(1)).max(lin_g(2));
            if max_g > 0.08 {
                let p = img.data[idx];
                let chroma = (p[0] - p[1]).abs().max((p[1] - p[2]).abs()).max((p[0] - p[2]).abs());
                let rel_fringe = chroma / (p[0].max(p[1]).max(p[2]).max(0.05));
                fringe_sum += f64::from(rel_fringe);
                edge_px += 1;
                if rel_fringe > 0.55 {
                    halo_px += 1;
                }
            }
        }
    }

    for ty in (1..h - 1).step_by(tile) {
        let y_end = (ty + tile).min(h - 1);
        for tx in (1..w - 1).step_by(tile) {
            let x_end = (tx + tile).min(w - 1);
            let mut co_r = 0usize;
            let mut co_b = 0usize;
            let mut err_r = 0.0_f64;
            let mut err_b = 0.0_f64;
            let mut unm_r = 0.0_f64;
            let mut unm_b = 0.0_f64;
            let mut n = 0usize;
            for y in ty..y_end {
                for x in tx..x_end {
                    let idx = y * w + x;
                    let (xr, yr) = (f64::from(gx_r[idx]), f64::from(gy_r[idx]));
                    let (xg, yg) = (f64::from(gx_g[idx]), f64::from(gy_g[idx]));
                    let (xb, yb) = (f64::from(gx_b[idx]), f64::from(gy_b[idx]));
                    let mr2 = xr * xr + yr * yr;
                    let mg2 = xg * xg + yg * yg;
                    let mb2 = xb * xb + yb * yb;
                    let mr = mr2.sqrt();
                    let mg = mg2.sqrt();
                    let mb = mb2.sqrt();
                    if mg > 0.03 && mr > 0.03 {
                        let dot = xr * xg + yr * yg;
                        let cos2 = (dot * dot) / (mr2 * mg2).max(1e-18);
                        err_r += (1.0 - cos2).clamp(0.0, 1.0);
                        co_r += 1;
                    } else if mr > 0.25 && mg < 0.015 {
                        unm_r += mr;
                    }
                    if mg > 0.03 && mb > 0.03 {
                        let dot = xb * xg + yb * yg;
                        let cos2 = (dot * dot) / (mb2 * mg2).max(1e-18);
                        err_b += (1.0 - cos2).clamp(0.0, 1.0);
                        co_b += 1;
                    } else if mb > 0.25 && mg < 0.015 {
                        unm_b += mb;
                    }
                    n += 1;
                }
            }
            if n == 0 || (co_r < 4 && co_b < 4 && unm_r <= 0.0 && unm_b <= 0.0) {
                continue;
            }
            active_tiles += 1;
            let orient_bad = (co_r >= 4 && err_r / (co_r as f64) > 0.22) || (co_b >= 4 && err_b / (co_b as f64) > 0.22);
            let tex_bad = (unm_r / (n as f64) > 0.15) || (unm_b / (n as f64) > 0.15);
            if orient_bad || tex_bad {
                moving_tiles += 1;
            }
        }
    }

    let motion_frac = if active_tiles == 0 { 0.0 } else { moving_tiles as f32 / active_tiles as f32 };
    let edge_fringe = if edge_px == 0 { 0.0 } else { (fringe_sum / edge_px as f64) as f32 };
    let halo_frac = if edge_px == 0 { 0.0 } else { halo_px as f32 / edge_px as f32 };
    (motion_frac, edge_fringe, halo_frac)
}

/// Merge exactly 3 linear monochrome frames ordered `[R, G, B]` at full sensor resolution.
pub fn merge_trichrome(frames: [Rgb32f; 3], opts: &TrichromeOptions) -> Result<TrichromeResult> {
    let (w, h) = (frames[1].width, frames[1].height);
    if frames.iter().any(|f| f.width != w || f.height != h) {
        return Err(MergeError::Mismatch("trichrome merge requires all 3 frames to have matching dimensions".into()));
    }
    if w == 0 || h == 0 {
        return Err(MergeError::Mismatch("trichrome frame is empty".into()));
    }
    let plane_bytes = w.saturating_mul(h).saturating_mul(std::mem::size_of::<f32>());
    let mut peak_bytes = plane_bytes.saturating_mul(6);

    let mut planes = [to_mono_plane(&frames[0]), to_mono_plane(&frames[1]), to_mono_plane(&frames[2])];
    if opts.normalize_exposure {
        let ref_med = plane_median(&planes[1]);
        for idx in [0usize, 2usize] {
            let m = plane_median(&planes[idx]);
            let gain = (ref_med / m).clamp(0.1, 10.0);
            for v in &mut planes[idx].data {
                *v = (*v * gain).max(0.0);
            }
        }
    }

    let mut warnings = Vec::new();
    let mut align_records = [
        TrichromeChannelAlignment { channel: "R", model: "identity", inliers: 0, rms_px: 0.0, applied: false },
        TrichromeChannelAlignment { channel: "G", model: "reference", inliers: 0, rms_px: 0.0, applied: false },
        TrichromeChannelAlignment { channel: "B", model: "identity", inliers: 0, rms_px: 0.0, applied: false },
    ];

    let mut valid_all = vec![true; w * h];
    if opts.align {
        let (ref_g, ref_scale) = grad_work_plane(&planes[1], ALIGN_WORK_EDGE);
        let ref_feat = features::detect(&ref_g, 1500);
        for (ch_idx, ch_label) in [(0usize, "R"), (2usize, "B")] {
            let (wg, _) = grad_work_plane(&planes[ch_idx], ALIGN_WORK_EDGE);
            let feat = features::detect(&wg, 1500);
            let mut al: Alignment = align::align_pair(&ref_feat, &feat, ref_scale, w, h, 0x5452_4900 + ch_idx as u64);
            if al.inliers < 8
                && let Some(fb) = zncc_translation_fallback(&ref_g, &wg, ref_scale)
                && fb.h != Homography::IDENTITY
            {
                al = fb;
            }
            let applied = al.h != Homography::IDENTITY && (al.inliers >= 5 || al.model == "zncc_translation");
            if applied {
                let (warped, valid) = warp_plane(&planes[ch_idx], &al.h);
                peak_bytes = peak_bytes.saturating_add(plane_bytes * 3);
                planes[ch_idx] = warped;
                for i in 0..valid_all.len() {
                    valid_all[i] = valid_all[i] && valid[i];
                }
            } else if ref_feat.points.len() >= 12 && feat.points.len() >= 12 {
                // Distinguish identical static frames from unaligned shifts via direct gradient correlation.
                let mut diff = 0.0_f64;
                let mut energy = 0.0_f64;
                for i in 0..ref_g.data.len().min(wg.data.len()) {
                    diff += f64::from((ref_g.data[i] - wg.data[i]).abs());
                    energy += f64::from(ref_g.data[i]);
                }
                if energy > 1.0 && diff / energy > 0.65 {
                    warnings.push(format!("Channel {ch_label} could not be aligned reliably (insufficient RANSAC inliers)."));
                }
            }
            align_records[ch_idx] = TrichromeChannelAlignment {
                channel: ch_label,
                model: if applied { al.model } else { "identity" },
                inliers: al.inliers,
                rms_px: al.rms,
                applied,
            };
        }
    }

    let overlap = inner_overlap_rect(w, h, &valid_all);
    if overlap.width < 16 || overlap.height < 16 {
        return Err(MergeError::NoOverlap("aligned trichrome overlap region is empty or too small".into()));
    }
    if overlap.trimmed_margins_px.iter().any(|&m| m > 0) {
        warnings.push(format!(
            "Cropped to aligned overlap {}x{} from {}x{} (margins L{} T{} R{} B{} px).",
            overlap.width,
            overlap.height,
            overlap.full_width,
            overlap.full_height,
            overlap.trimmed_margins_px[0],
            overlap.trimmed_margins_px[1],
            overlap.trimmed_margins_px[2],
            overlap.trimmed_margins_px[3],
        ));
    }

    let mut image = Rgb32f::new(overlap.width, overlap.height);
    for y in 0..overlap.height {
        let sy = overlap.y + y;
        for x in 0..overlap.width {
            let sx = overlap.x + x;
            let sidx = sy * w + sx;
            image.data[y * overlap.width + x] = [planes[0].data[sidx], planes[1].data[sidx], planes[2].data[sidx]];
        }
    }
    let (motion_fraction, edge_fringe_score, halo_pixel_fraction) = measure_motion_and_halos(&image);
    if motion_fraction >= opts.motion_refuse_threshold || (opts.refuse_on_motion && motion_fraction >= opts.motion_warn_threshold) {
        return Err(MergeError::Refused(format!(
            "Excessive motion/structural disagreement across trichrome channels (motionFraction={motion_fraction:.3}, warn={:.3}, refuse={:.3}).",
            opts.motion_warn_threshold, opts.motion_refuse_threshold
        )));
    }
    if motion_fraction >= opts.motion_warn_threshold {
        warnings.push(format!(
            "Motion/structure disagreement detected across channels (motionFraction={motion_fraction:.3}); inspect foliage/edges for colour fringes."
        ));
    }
    if halo_pixel_fraction > 0.15 {
        warnings.push(format!("High-contrast colour fringe/halo fraction is {:.1}%.", halo_pixel_fraction * 100.0));
    }

    Ok(TrichromeResult { image, overlap, alignments: align_records, motion_fraction, edge_fringe_score, halo_pixel_fraction, warnings, peak_bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target_rgb(w: usize, h: usize) -> Rgb32f {
        // Non-periodic multi-scale structure so MOPS 40x40 descriptors are unique, with distinct
        // per-channel contrast/polarity to emulate cross-filter IR/visible monochrome captures.
        let shapes: [(usize, usize, usize, usize, [f32; 3]); 14] = [
            (28, 22, 62, 54, [0.85, 0.25, 0.72]),
            (78, 18, 122, 46, [0.18, 0.80, 0.30]),
            (142, 26, 176, 68, [0.76, 0.70, 0.16]),
            (208, 20, 262, 58, [0.22, 0.32, 0.88]),
            (274, 34, 304, 82, [0.90, 0.35, 0.20]),
            (40, 82, 92, 126, [0.15, 0.72, 0.84]),
            (112, 74, 158, 134, [0.88, 0.18, 0.44]),
            (184, 88, 232, 124, [0.30, 0.86, 0.22]),
            (246, 102, 296, 152, [0.74, 0.28, 0.82]),
            (24, 152, 76, 204, [0.84, 0.66, 0.18]),
            (94, 160, 148, 212, [0.20, 0.82, 0.68]),
            (166, 148, 212, 206, [0.68, 0.22, 0.90]),
            (228, 170, 286, 218, [0.92, 0.40, 0.32]),
            (132, 118, 170, 154, [0.12, 0.16, 0.14]),
        ];
        Rgb32f::from_fn(w, h, |x, y| {
            let mut rgb = [0.20 + 0.12 * (x as f32 / w as f32), 0.22 + 0.10 * (y as f32 / h as f32), 0.24 + 0.10 * ((w - x) as f32 / w as f32)];
            for &(x0, y0, x1, y1, col) in &shapes {
                if (x0..x1).contains(&x) && (y0..y1).contains(&y) {
                    rgb = col;
                }
            }
            rgb
        })
    }

    #[test]
    fn static_shift_and_motion_cases() {
        let gt = target_rgb(320, 240);
        let ch = |c: usize, dx: isize, dy: isize| {
            Rgb32f::from_fn(gt.width, gt.height, |x, y| {
                let sx = (x as isize + dx).clamp(0, gt.width as isize - 1) as usize;
                let sy = (y as isize + dy).clamp(0, gt.height as isize - 1) as usize;
                let v = gt.data[sy * gt.width + sx][c];
                [v, v, v]
            })
        };

        // Static exact recovery
        let res = merge_trichrome([ch(0, 0, 0), ch(1, 0, 0), ch(2, 0, 0)], &TrichromeOptions::default()).unwrap();
        assert_eq!((res.overlap.width, res.overlap.height), (320, 240));
        assert_eq!(res.overlap.kept_area_fraction(), 1.0);

        // Shifted R and B channels align back and report trimmed margins
        let shifted = merge_trichrome([ch(0, 6, 3), ch(1, 0, 0), ch(2, -4, 2)], &TrichromeOptions::default()).unwrap();
        assert!(shifted.alignments[0].applied && shifted.alignments[2].applied, "{:?}", shifted.alignments);
        assert!(shifted.overlap.width < 320 && shifted.overlap.height < 240, "{:?}", shifted.overlap);
        assert!(shifted.overlap.trimmed_margins_px.iter().any(|&m| m > 0));

        // Perturbed motion frame triggers warning or refusal
        let mut moved = ch(0, 0, 0);
        for y in 20..220 {
            for x in 20..300 {
                let v = if ((x + y) / 10) % 2 == 0 { 0.95 } else { 0.05 };
                moved.data[y * 320 + x] = [v, v, v];
            }
        }
        let refused = merge_trichrome(
            [moved, ch(1, 0, 0), ch(2, 0, 0)],
            &TrichromeOptions { refuse_on_motion: true, motion_warn_threshold: 0.05, ..Default::default() },
        );
        assert!(matches!(refused, Err(MergeError::Refused(_))), "{refused:?}");
    }
}
