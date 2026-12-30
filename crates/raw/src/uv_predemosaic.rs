//! Pre-demosaic Ultraviolet (UV) linear sensor calibration (v2).
//!
//! Runs directly on the linearized, undemosaiced sensor mosaic (`RawImage`) **before**
//! demosaicing and colour matrix conversion, preserving exact radiometric linearity:
//!
//! 1. **Linear Frame Subtraction (`Dark / Ambient / Calibrated OOB-IR`):**
//!    Subtracts a matched-geometry reference RAW (`v_out = max(0, v_sci - w * v_ref)`)
//!    for dark-current removal, UVIVF ambient-light cancellation, or calibrated NIR-leakage
//!    subtraction (`IR-22`).
//! 2. **PDAF Horizontal Line Suppressor:**
//!    Per-CFA-phase robust 2nd-order vertical residual equalization. Eliminates sensor-wide
//!    phase-detect autofocus banding rows exposed by extreme UV green gain (`~3.5–4.0×`)
//!    while leaving linear gradients and sharp horizontal scene edges intact.
//! 3. **Linear Flat-Field Calibration (`Full` or `Chromatic / Dichroic Corners Only`):**
//!    Divides each CFA phase by a smooth, outlier-rejected 2D spatial model fitted to a
//!    diffused PTFE flat-field RAW normalized at the frame center. Removes both optical
//!    vignetting and angle-of-incidence dichroic UV filter colour shifts (e.g. green corners
//!    on wide lenses) without introducing flat-frame shot noise or dust specks.

use rayon::prelude::*;

use crate::{BlackLevel, Cfa, Normalized, RawData, RawError, RawImage, Rect, Result};

/// Grid dimensions for smooth per-phase flat-field spatial modelling.
const FLAT_GRID_W: usize = 48;
const FLAT_GRID_H: usize = 32;

/// Minimum/maximum flat-field correction gain (protects dark corners and dead pixels).
const FLAT_GAIN_MIN: f32 = 0.25;
const FLAT_GAIN_MAX: f32 = 4.0;

/// Precomputed per-CFA-phase normalized `48×32` flat-field grids (~24 KB) cached in memory so
/// adjusting strength or toggling colour-only mode never re-reads or re-normalizes a 50 MP RAW.
#[derive(Clone, Debug)]
pub struct UvFlatFieldModel {
    width: usize,
    height: usize,
    cpp: usize,
    cfa: Option<Cfa>,
    grids: Vec<Vec<f32>>,
    gw: usize,
    gh: usize,
}

impl UvFlatFieldModel {
    /// Normalize `flat_raw` once and fit smooth centre-normalized per-CFA-phase grids.
    pub fn from_raw(flat_raw: &RawImage) -> Result<Self> {
        let flat_norm = flat_raw.normalized()?;
        let (grids, gw, gh) = build_flat_grids(&flat_norm, false);
        Ok(Self { width: flat_norm.width, height: flat_norm.height, cpp: flat_norm.cpp, cfa: flat_norm.cfa, grids, gw, gh })
    }

    fn verify_matches(&self, sci: &Normalized, label: &str) -> Result<()> {
        verify_geometry_meta(sci, (self.width, self.height, self.cpp), self.cfa.as_ref(), label)
    }
}

/// Pre-normalized linear reference RAW frame (Dark / Ambient / OOB-IR) cached in memory so
/// dragging `subtractWeight` never re-reads or re-decodes the reference RAW from disk.
#[derive(Clone, Debug)]
pub struct UvReferenceFrame(Normalized);

impl UvReferenceFrame {
    /// Normalize `ref_raw` once to linear active-area floating-point samples.
    pub fn from_raw(ref_raw: &RawImage) -> Result<Self> {
        Ok(Self(ref_raw.normalized()?))
    }
}

/// Options controlling the pre-demosaic UV calibration stages.
#[derive(Clone, Debug)]
pub struct UvPreDemosaicOptions<'a> {
    /// Optional reference RAW to subtract in linear sensor space (Dark / Ambient / OOB-IR).
    pub subtract_frame: Option<&'a RawImage>,
    /// Optional pre-normalized cached reference RAW (takes precedence over `subtract_frame`).
    pub subtract_model: Option<&'a UvReferenceFrame>,
    /// Linear subtraction scale factor (`0.0..=2.0`, default `1.0`).
    pub subtract_weight: f32,
    /// PDAF horizontal row banding suppression strength (`0.0..=1.0`, `0.0` = off).
    pub pdaf_strength: f32,
    /// Optional diffused PTFE flat-field RAW for linear per-phase calibration.
    pub flat_field_frame: Option<&'a RawImage>,
    /// Optional cached `48×32` per-phase flat-field model (takes precedence over `flat_field_frame`).
    pub flat_field_model: Option<&'a UvFlatFieldModel>,
    /// Flat-field correction strength (`0.0..=1.0`, default `1.0`).
    pub flat_field_strength: f32,
    /// When `true`, cancels only per-channel chromatic/dichroic corner colour shifts while
    /// keeping neutral optical vignetting (avoids lifting corner shadow noise).
    pub flat_color_only: bool,
}

impl Default for UvPreDemosaicOptions<'_> {
    fn default() -> Self {
        Self {
            subtract_frame: None,
            subtract_model: None,
            subtract_weight: 1.0,
            pdaf_strength: 0.0,
            flat_field_frame: None,
            flat_field_model: None,
            flat_field_strength: 1.0,
            flat_color_only: false,
        }
    }
}

impl UvPreDemosaicOptions<'_> {
    /// Whether any pre-demosaic UV stage is active.
    pub fn is_active(&self) -> bool {
        ((self.subtract_frame.is_some() || self.subtract_model.is_some()) && self.subtract_weight > 0.0)
            || self.pdaf_strength > 0.0
            || ((self.flat_field_frame.is_some() || self.flat_field_model.is_some()) && self.flat_field_strength > 0.0)
    }
}

/// Summary of what pre-demosaic calibration stages ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UvPreDemosaicReport {
    pub subtracted: bool,
    pub pdaf_rows_adjusted: usize,
    pub flat_field_applied: bool,
}

/// Apply active pre-demosaic UV calibration stages to `raw` in place.
///
/// When no stage is active, returns immediately without copying or modifying `raw`.
/// Otherwise normalizes `raw` to linear active-area floating-point samples (`0.0` = black,
/// `1.0` = white), runs Subtraction -> PDAF Line Suppression -> Flat-Field in order, and
/// stores the calibrated `RawData::F32` mosaic back into `raw` so all downstream paths
/// (`develop`, `develop_balanced_masked`, `develop_binned_masked`, `starting_colour`)
/// consume the calibrated sensor data identically.
pub fn apply_uv_predemosaic(raw: &mut RawImage, opts: &UvPreDemosaicOptions<'_>) -> Result<UvPreDemosaicReport> {
    if !opts.is_active() {
        return Ok(UvPreDemosaicReport::default());
    }

    let mut norm = raw.normalized()?;
    let mut report = UvPreDemosaicReport::default();

    let sub_w = opts.subtract_weight.clamp(0.0, 2.0);
    if sub_w > 0.0 {
        if let Some(ref_model) = opts.subtract_model {
            apply_linear_subtraction_norm(&mut norm, &ref_model.0, sub_w)?;
            report.subtracted = true;
        } else if let Some(ref_raw) = opts.subtract_frame {
            let ref_norm = ref_raw.normalized()?;
            apply_linear_subtraction_norm(&mut norm, &ref_norm, sub_w)?;
            report.subtracted = true;
        }
    }

    let pdaf_s = opts.pdaf_strength.clamp(0.0, 1.0);
    if pdaf_s > 0.0 {
        report.pdaf_rows_adjusted = apply_pdaf_line_suppressor(&mut norm, pdaf_s);
    }

    let flat_s = opts.flat_field_strength.clamp(0.0, 1.0);
    if flat_s > 0.0 {
        if let Some(flat_model) = opts.flat_field_model {
            apply_flat_field_model(&mut norm, flat_model, flat_s, opts.flat_color_only)?;
            report.flat_field_applied = true;
        } else if let Some(flat_raw) = opts.flat_field_frame {
            let flat_model = UvFlatFieldModel::from_raw(flat_raw)?;
            apply_flat_field_model(&mut norm, &flat_model, flat_s, opts.flat_color_only)?;
            report.flat_field_applied = true;
        }
    }

    raw.width = norm.width;
    raw.height = norm.height;
    raw.active_area = Rect::new(0, 0, norm.width, norm.height);
    raw.cfa = norm.cfa;
    raw.black = BlackLevel::uniform(0.0);
    raw.white = vec![1.0; norm.cpp];
    raw.opcodes.list1.clear();
    raw.opcodes.list2.clear();
    raw.data = RawData::F32(norm.data);

    Ok(report)
}

fn verify_geometry_meta(sci: &Normalized, (w, h, cpp): (usize, usize, usize), cfa: Option<&Cfa>, label: &str) -> Result<()> {
    if sci.width != w || sci.height != h || sci.cpp != cpp {
        return Err(RawError::Unsupported(format!(
            "{label} RAW active area ({}×{}×{}) does not match science RAW ({}×{}×{})",
            w, h, cpp, sci.width, sci.height, sci.cpp
        )));
    }
    match (&sci.cfa, cfa) {
        (Some(a), Some(b)) if a.width == b.width && a.height == b.height && a.pattern == b.pattern => Ok(()),
        (None, None) => Ok(()),
        _ => Err(RawError::Unsupported(format!("{label} RAW colour filter pattern does not match science RAW"))),
    }
}

/// Stage 1: Linear radiometric frame subtraction (`v_out = max(0, v_sci - weight * v_ref)`).
fn apply_linear_subtraction_norm(sci: &mut Normalized, ref_norm: &Normalized, weight: f32) -> Result<()> {
    verify_geometry_meta(sci, (ref_norm.width, ref_norm.height, ref_norm.cpp), ref_norm.cfa.as_ref(), "reference")?;
    sci.data.par_iter_mut().zip(ref_norm.data.par_iter()).for_each(|(s, &r)| {
        let v = *s - weight * r;
        *s = if v.is_finite() && v > 0.0 { v } else { 0.0 };
    });
    Ok(())
}

/// Exact in-place median of a non-empty finite `f32` slice.
fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let mid = vals.len() / 2;
    let (_, nth, _) = vals.select_nth_unstable_by(mid, f32::total_cmp);
    *nth
}

/// Per-row, per-horizontal-CFA-phase PDAF correction computed from immutable sensor rows.
#[derive(Clone, Copy, Debug)]
enum RowCorrection {
    None,
    Gain(f32),
    Offset(f32),
}

/// Stage 2: Pre-demosaic PDAF horizontal line suppressor.
///
/// Compares each row `y` (within each horizontal CFA phase `px`) against the average of its
/// two nearest same-phase neighbours `y - cfa.height` and `y + cfa.height` across vertically
/// smooth, unclipped columns. Because `0.5 * (f(y - h) + f(y + h)) == f(y)` for any linear
/// vertical gradient and high-contrast horizontal edges fail the smoothness gate, only true
/// sensor-wide PDAF row anomalies are corrected.
fn apply_pdaf_line_suppressor(norm: &mut Normalized, strength: f32) -> usize {
    let Some(cfa) = &norm.cfa else {
        return 0;
    };
    if norm.cpp != 1 || cfa.width == 0 || cfa.height == 0 {
        return 0;
    }
    let (w, h) = (norm.width, norm.height);
    let step_y = cfa.height;
    let step_x = cfa.width;
    if h < step_y * 4 || w < step_x * 8 {
        return 0;
    }

    // Stride columns on very large sensors so 50 MP runs in ~15 ms while still sampling >1,000 pts/row.
    let col_stride = ((w / step_x) / 1024).max(1) * step_x;
    let data_ref: &[f32] = &norm.data;

    let corrections: Vec<Vec<RowCorrection>> = (0..h)
        .into_par_iter()
        .map(|y| {
            let mut row_corrs = vec![RowCorrection::None; step_x];
            if y < step_y || y + step_y >= h {
                return row_corrs;
            }
            let up_row = &data_ref[(y - step_y) * w..(y - step_y + 1) * w];
            let cur_row = &data_ref[y * w..(y + 1) * w];
            let dn_row = &data_ref[(y + step_y) * w..(y + step_y + 1) * w];

            let mut ratios = Vec::with_capacity(1024);
            let mut deltas = Vec::with_capacity(1024);

            for (px, slot) in row_corrs.iter_mut().enumerate().take(step_x) {
                ratios.clear();
                deltas.clear();
                let mut considered = 0usize;
                let mut x = px;
                while x < w {
                    let vu = up_row[x];
                    let vc = cur_row[x];
                    let vd = dn_row[x];
                    if vu.is_finite() && vc.is_finite() && vd.is_finite() && vu < 0.90 && vc < 0.90 && vd < 0.90 {
                        considered += 1;
                        let vref = 0.5 * (vu + vd);
                        let smooth_tol = 0.06 * (vref.abs() + 0.005);
                        if (vu - vd).abs() <= smooth_tol {
                            deltas.push(vref - vc);
                            if vc > 0.005 && vref > 0.005 {
                                let r = vref / vc;
                                if (0.85..=1.20).contains(&r) {
                                    ratios.push(r);
                                }
                            }
                        }
                    }
                    x += col_stride;
                }

                let min_smooth = (considered / 8).max(16);
                if ratios.len() >= min_smooth {
                    let g = median_f32(&mut ratios).clamp(0.90, 1.12);
                    if (g - 1.0).abs() > 0.0015 {
                        *slot = RowCorrection::Gain(1.0 + strength * (g - 1.0));
                    }
                } else if deltas.len() >= min_smooth {
                    let d = median_f32(&mut deltas).clamp(-0.02, 0.02);
                    if d.abs() > 0.00015 {
                        *slot = RowCorrection::Offset(strength * d);
                    }
                }
            }
            row_corrs
        })
        .collect();

    let mut adjusted_rows = 0usize;
    for row_corrs in &corrections {
        if row_corrs.iter().any(|c| !matches!(c, RowCorrection::None)) {
            adjusted_rows += 1;
        }
    }

    if adjusted_rows == 0 {
        return 0;
    }

    norm.data.par_chunks_mut(w).zip(corrections.par_iter()).for_each(|(row, corrs)| {
        if corrs.iter().all(|c| matches!(c, RowCorrection::None)) {
            return;
        }
        for (px, &corr) in corrs.iter().enumerate() {
            match corr {
                RowCorrection::None => {}
                RowCorrection::Gain(g) => {
                    let mut x = px;
                    while x < w {
                        let v = row[x];
                        if v < 0.98 {
                            row[x] = (v * g).max(0.0);
                        }
                        x += step_x;
                    }
                }
                RowCorrection::Offset(d) => {
                    let mut x = px;
                    while x < w {
                        let v = row[x];
                        if v < 0.98 {
                            row[x] = (v + d).max(0.0);
                        }
                        x += step_x;
                    }
                }
            }
        }
    });

    adjusted_rows
}

/// Smooth 2D separable `[1, 2, 1] / 4` blur pass on a compact `gw × gh` grid.
fn smooth_grid_3x3(grid: &mut [f32], gw: usize, gh: usize) {
    let mut tmp = vec![0.0f32; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(gw - 1);
            tmp[y * gw + x] = 0.25 * grid[y * gw + xm] + 0.5 * grid[y * gw + x] + 0.25 * grid[y * gw + xp];
        }
    }
    for y in 0..gh {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(gh - 1);
        for x in 0..gw {
            grid[y * gw + x] = 0.25 * tmp[ym * gw + x] + 0.5 * tmp[y * gw + x] + 0.25 * tmp[yp * gw + x];
        }
    }
}

/// Bilinear lookup in a `gw × gh` grid at normalized coordinates `(u, v)` in `[0, 1]`.
#[inline]
fn sample_grid(grid: &[f32], gw: usize, gh: usize, u: f32, v: f32) -> f32 {
    let fx = (u * gw as f32 - 0.5).clamp(0.0, (gw.saturating_sub(1)) as f32);
    let fy = (v * gh as f32 - 0.5).clamp(0.0, (gh.saturating_sub(1)) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(gw - 1);
    let y1 = (y0 + 1).min(gh - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let top = grid[y0 * gw + x0] + (grid[y0 * gw + x1] - grid[y0 * gw + x0]) * tx;
    let bot = grid[y1 * gw + x0] + (grid[y1 * gw + x1] - grid[y1 * gw + x0]) * tx;
    top + (bot - top) * ty
}

/// Build per-phase normalized flat-field grids (`planes` × `gw × gh`) from a linearized flat frame.
fn build_flat_grids(flat: &Normalized, color_only: bool) -> (Vec<Vec<f32>>, usize, usize) {
    let (w, h, cpp) = (flat.width, flat.height, flat.cpp);
    let gw = FLAT_GRID_W.min(w.max(1));
    let gh = FLAT_GRID_H.min(h.max(1));
    let (pw, ph, planes) = match (&flat.cfa, cpp) {
        (Some(c), 1) => (c.width, c.height, c.width * c.height),
        _ => (1, 1, cpp.max(1)),
    };

    let mut sums = vec![vec![0.0f64; gw * gh]; planes];
    let mut counts = vec![vec![0u64; gw * gh]; planes];

    // Stride large flat frames slightly while keeping hundreds of samples per grid cell.
    let stride_y = (h / (gh * 16)).max(1) * ph;
    let stride_x = (w / (gw * 16)).max(1) * pw;

    for py in 0..ph {
        let mut y = py;
        while y < h {
            let gy = ((y * gh) / h).min(gh - 1);
            let row_base = y * w * cpp;
            for px in 0..pw {
                let mut x = px;
                while x < w {
                    let gx = ((x * gw) / w).min(gw - 1);
                    let cell = gy * gw + gx;
                    if cpp == 1 && flat.cfa.is_some() {
                        let plane = py * pw + px;
                        let v = flat.data[row_base + x];
                        if v.is_finite() && v > 1e-4 && v < 0.96 {
                            sums[plane][cell] += f64::from(v);
                            counts[plane][cell] += 1;
                        }
                    } else {
                        for s in 0..cpp {
                            let v = flat.data[row_base + x * cpp + s];
                            if v.is_finite() && v > 1e-4 && v < 0.96 {
                                sums[s][cell] += f64::from(v);
                                counts[s][cell] += 1;
                            }
                        }
                    }
                    x += stride_x;
                }
            }
            y += stride_y;
        }
    }

    let mut grids = vec![vec![1.0f32; gw * gh]; planes];
    for p in 0..planes {
        let mut global_sum = 0.0f64;
        let mut global_cnt = 0u64;
        for i in 0..(gw * gh) {
            global_sum += sums[p][i];
            global_cnt += counts[p][i];
        }
        let fallback = if global_cnt > 0 { (global_sum / global_cnt as f64) as f32 } else { 1.0 };

        for i in 0..(gw * gh) {
            grids[p][i] = if counts[p][i] > 0 { (sums[p][i] / counts[p][i] as f64) as f32 } else { fallback };
        }
        // Two 3×3 Gaussian passes remove flat-frame shot noise and tiny dust spots cleanly.
        smooth_grid_3x3(&mut grids[p], gw, gh);
        smooth_grid_3x3(&mut grids[p], gw, gh);

        // Normalize each phase to 1.0 at the frame centre (middle 20% box) so centre WB & exposure stay unchanged.
        let cx0 = (gw * 2) / 5;
        let cx1 = ((gw * 3) / 5).max(cx0 + 1).min(gw);
        let cy0 = (gh * 2) / 5;
        let cy1 = ((gh * 3) / 5).max(cy0 + 1).min(gh);
        let mut csum = 0.0f64;
        let mut ccnt = 0usize;
        for cy in cy0..cy1 {
            for cx in cx0..cx1 {
                csum += f64::from(grids[p][cy * gw + cx]);
                ccnt += 1;
            }
        }
        let center_val = if ccnt > 0 && csum > 1e-6 { (csum / ccnt as f64) as f32 } else { fallback.max(1e-4) };
        let inv_center = 1.0 / center_val.max(1e-5);
        for v in &mut grids[p] {
            *v = (*v * inv_center).max(1e-4);
        }
    }

    if color_only && planes > 1 {
        // Divide out the local neutral luminance falloff so only per-channel chromatic/dichroic
        // corner shifts are removed while natural lens vignetting is preserved.
        for i in 0..(gw * gh) {
            let mut mean = 0.0f32;
            for g in &grids {
                mean += g[i];
            }
            mean /= planes as f32;
            if mean > 1e-4 {
                for g in &mut grids {
                    g[i] /= mean;
                }
            }
        }
    }

    (grids, gw, gh)
}

/// Stage 3: Linear per-CFA-phase flat-field calibration from a cached or freshly fitted model.
fn apply_flat_field_model(sci: &mut Normalized, flat: &UvFlatFieldModel, strength: f32, color_only: bool) -> Result<()> {
    flat.verify_matches(sci, "flat-field")?;

    let (gw, gh) = (flat.gw, flat.gh);
    let chromatic;
    let grids: &[Vec<f32>] = if color_only && flat.grids.len() > 1 {
        let planes = flat.grids.len();
        let mut out = flat.grids.clone();
        for i in 0..(gw * gh) {
            let mut mean = 0.0f32;
            for g in &out {
                mean += g[i];
            }
            mean /= planes as f32;
            if mean > 1e-4 {
                for g in &mut out {
                    g[i] /= mean;
                }
            }
        }
        chromatic = out;
        &chromatic
    } else {
        &flat.grids
    };
    let (w, h, cpp) = (sci.width, sci.height, sci.cpp);
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;
    let cfa_dims: Option<(usize, usize)> = sci.cfa.as_ref().map(|c: &Cfa| (c.width, c.height));
    let row_len = w * cpp;

    sci.data.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) * inv_h;
        if let Some((pw, ph)) = cfa_dims
            && cpp == 1
        {
            let py = y % ph;
            for (x, sample) in row.iter_mut().enumerate() {
                let u = (x as f32 + 0.5) * inv_w;
                let plane = py * pw + (x % pw);
                let flat_val = sample_grid(&grids[plane], gw, gh, u, v);
                let inv_gain = (1.0 / flat_val.max(1e-4)).clamp(FLAT_GAIN_MIN, FLAT_GAIN_MAX);
                let gain = 1.0 + strength * (inv_gain - 1.0);
                *sample = (*sample * gain).max(0.0);
            }
        } else {
            for x in 0..w {
                let u = (x as f32 + 0.5) * inv_w;
                for s in 0..cpp {
                    let flat_val = sample_grid(&grids[s], gw, gh, u, v);
                    let inv_gain = (1.0 / flat_val.max(1e-4)).clamp(FLAT_GAIN_MIN, FLAT_GAIN_MAX);
                    let gain = 1.0 + strength * (inv_gain - 1.0);
                    let idx = x * cpp + s;
                    row[idx] = (row[idx] * gain).max(0.0);
                }
            }
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorData, LensMetadata, Metadata, OpcodeLists, Orientation, RawFormat};

    fn make_bayer_raw(w: usize, h: usize, fill: impl Fn(usize, usize, u8) -> f32) -> RawImage {
        let cfa = crate::bayer("RGGB");
        let mut data = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let ch = cfa.pattern[(y % 2) * 2 + (x % 2)];
                data[y * w + x] = fill(x, y, ch);
            }
        }
        RawImage {
            format: RawFormat::Dng,
            width: w,
            height: h,
            cpp: 1,
            data: RawData::F32(data),
            cfa: Some(cfa),
            bits: 16,
            black: BlackLevel::uniform(0.0),
            white: vec![1.0],
            active_area: Rect::new(0, 0, w, h),
            crop: Rect::new(0, 0, w, h),
            orientation: Orientation::Normal,
            color: ColorData::default(),
            wb_multipliers: None,
            linearized: true,
            pixel_aspect: 1.0,
            opcodes: OpcodeLists::default(),
            metadata: Metadata::default(),
            lens_metadata: LensMetadata::default(),
        }
    }

    #[test]
    fn linear_subtraction_removes_ambient_or_ir_leakage_and_clamps_at_zero() {
        let mut sci = make_bayer_raw(64, 64, |_, _, ch| match ch {
            0 => 0.40,
            1 => 0.20,
            _ => 0.10,
        });
        let ambient = make_bayer_raw(64, 64, |_, _, ch| match ch {
            0 => 0.15,
            1 => 0.12,
            _ => 0.20, // exceeds science blue -> must clamp to 0.0
        });
        let opts = UvPreDemosaicOptions { subtract_frame: Some(&ambient), subtract_weight: 1.0, ..Default::default() };
        let rep = apply_uv_predemosaic(&mut sci, &opts).unwrap();
        assert!(rep.subtracted);
        let n = sci.normalized().unwrap();
        assert!((n.data[0] - 0.25).abs() < 1e-5, "R should be 0.40 - 0.15 = 0.25");
        assert!((n.data[1] - 0.08).abs() < 1e-5, "G should be 0.20 - 0.12 = 0.08");
        assert!((n.data[65] - 0.0).abs() < 1e-5, "B should clamp to 0.0");
    }

    #[test]
    fn pdaf_suppressor_eliminates_banding_rows_without_disturbing_edges_or_gradients() {
        let (w, h) = (160, 96);
        let base_val = |x: usize, y: usize| -> f32 {
            // Smooth vertical + horizontal gradient with a sharp horizontal step at y == 48.
            let step = if y >= 48 { 0.22 } else { 0.0 };
            0.15 + 0.10 * (y as f32 / h as f32) + 0.05 * (x as f32 / w as f32) + step
        };
        let mut raw = make_bayer_raw(w, h, |x, y, _| {
            let v = base_val(x, y);
            // Inject -4% PDAF gain deficit on rows 12, 24, 36, 60, 72.
            if matches!(y, 12 | 24 | 36 | 60 | 72) { v * 0.96 } else { v }
        });
        let opts = UvPreDemosaicOptions { pdaf_strength: 1.0, ..Default::default() };
        let rep = apply_uv_predemosaic(&mut raw, &opts).unwrap();
        assert!(rep.pdaf_rows_adjusted >= 5, "expected PDAF rows to be detected, got {}", rep.pdaf_rows_adjusted);
        let n = raw.normalized().unwrap();
        // Check PDAF row 24 is restored within 0.3% of true gradient.
        for x in (0..w).step_by(8) {
            let expected = base_val(x, 24);
            let actual = n.data[24 * w + x];
            assert!((actual - expected).abs() < 0.002, "PDAF row 24 at x={x}: got {actual}, expected {expected}");
        }
        // Check the sharp horizontal edge at y=47 vs y=48 stayed sharp (not blurred!).
        let before_edge = n.data[47 * w + 80];
        let after_edge = n.data[48 * w + 80];
        assert!(after_edge - before_edge > 0.20, "sharp horizon edge must remain intact: diff = {}", after_edge - before_edge);
    }

    #[test]
    fn flat_field_removes_dichroic_green_corners_in_full_and_color_only_modes() {
        let (w, h) = (192, 128);
        // Simulate a wide-angle UV dichroic filter: radial vignetting (-35% at corners)
        // PLUS a +35% green corner tint relative to red/blue.
        let flat_profile = |x: usize, y: usize, ch: u8| -> f32 {
            let dx = (x as f32 / w as f32 - 0.5) * 2.0;
            let dy = (y as f32 / h as f32 - 0.5) * 2.0;
            let r2 = (dx * dx + dy * dy).min(2.0);
            let vig = 1.0 - 0.18 * r2;
            let dichroic = if ch == 1 { 1.0 + 0.18 * r2 } else { 1.0 };
            0.5 * vig * dichroic
        };
        let flat = make_bayer_raw(w, h, flat_profile);
        let mut sci_full = make_bayer_raw(w, h, |x, y, ch| 0.6 * flat_profile(x, y, ch));
        let mut sci_chrom = sci_full.clone();

        // 1. Full flat-field removes both vignetting and green corner cast.
        let rep = apply_uv_predemosaic(
            &mut sci_full,
            &UvPreDemosaicOptions { flat_field_frame: Some(&flat), flat_field_strength: 1.0, flat_color_only: false, ..Default::default() },
        )
        .unwrap();
        assert!(rep.flat_field_applied);
        let nf = sci_full.normalized().unwrap();
        let center_r = nf.data[(h / 2) * w + (w / 2)];
        let corner_r = nf.data[4 * w + 4];
        let corner_g = nf.data[4 * w + 5];
        assert!((corner_r / center_r - 1.0).abs() < 0.05, "full flat-field should lift vignetted corner: ratio={}", corner_r / center_r);
        assert!((corner_g / corner_r - 1.0).abs() < 0.04, "full flat-field should cancel green corner tint: G/R={}", corner_g / corner_r);

        // 2. Chromatic-only flat-field cancels the green corner tint while preserving natural vignetting.
        apply_uv_predemosaic(
            &mut sci_chrom,
            &UvPreDemosaicOptions { flat_field_frame: Some(&flat), flat_field_strength: 1.0, flat_color_only: true, ..Default::default() },
        )
        .unwrap();
        let nc = sci_chrom.normalized().unwrap();
        let c_center_r = nc.data[(h / 2) * w + (w / 2)];
        let c_corner_r = nc.data[4 * w + 4];
        let c_corner_g = nc.data[4 * w + 5];
        assert!((c_corner_g / c_corner_r - 1.0).abs() < 0.04, "color-only mode should cancel green corner tint: G/R={}", c_corner_g / c_corner_r);
        assert!(
            c_corner_r / c_center_r < 0.85,
            "color-only mode must preserve optical vignetting (not boost corner noise): ratio={}",
            c_corner_r / c_center_r
        );
    }

    #[test]
    fn mismatched_reference_geometry_returns_error_without_panicking() {
        let mut sci = make_bayer_raw(64, 64, |_, _, _| 0.3);
        let wrong = make_bayer_raw(32, 32, |_, _, _| 0.3);
        let err = apply_uv_predemosaic(&mut sci, &UvPreDemosaicOptions { flat_field_frame: Some(&wrong), ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("does not match"), "unexpected error: {err}");
    }
}
