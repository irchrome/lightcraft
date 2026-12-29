//! Scene-linear preparation: white balance + exposure, and the spatial planes the per-pixel stage
//! needs (edge-aware base layer for highlights/shadows, clarity/texture bands, dehaze veil),
//! backed by `craft_develop::local`.

use std::sync::Arc;

use lightcraft_color::Xy;
use lightcraft_develop::{DevelopSettings, Process};
use lightcraft_raster::blur::{gauss_taps, gaussian, gaussian_taps};
use lightcraft_raster::{Plane, Rgb32f, par_join};

use crate::geometry::{Frame, ViewWindow};
use crate::{Plan, Prepared, Quality, SourceInfo, for_rows, masks, timed};

pub use craft_develop::local::{
    AIRLIGHT_STEP, BASE_COARSE_STEP, BASE_DETAIL, BASE_DETAIL_MAX, BASE_EPS, BaseKey, CHROMA_SIGMA, CLARITY_EPS, NRC_SAMPLES, NrColor, NrLum,
    NrcNoise, NrcParams, NrcPass, SHARPEN_SIGMA_MAX, SHARPEN_SIGMA_MIN, SharpenKey, airlight_of, base_detail_radius, dark_of, detail_scale,
    fit_nonneg_line, guided_fast_step, log_lum, plane_at, sharpen_gain, sharpen_sigma, texture_sigma,
};

/// White balance (relative to the source's as-shot white) and exposure, in place.
pub fn scene_linear_pre(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 2f32.powf(s.light.exposure as f32), false, None);
}

/// White balance only (exposure is applied by the per-pixel stage, see [`crate::Prepared`]).
pub fn white_balance(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 1.0, false, None);
}

/// White balance only, using `frame` to sample [`SourceInfo::highlight_clip`] in output geometry.
pub fn white_balance_in(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, frame: Option<&Frame>) {
    wb_gain(img, info, s, 1.0, false, frame);
}

/// Keep the negative half of the sensor noise until the joint colour filter has averaged it,
/// sampling [`SourceInfo::highlight_clip`] through `frame`.
pub(crate) fn white_balance_for_nr_in(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, retain_signed: bool, frame: Option<&Frame>) {
    wb_gain(img, info, s, 1.0, retain_signed, frame);
}

/// The colour filter operates on signed samples, but stages after it still take nonnegative RGB.
pub(crate) fn clamp_after_nr(img: &mut Rgb32f) {
    let w = img.width;
    crate::for_rows(&mut img.data, w, |_, row| {
        for p in row {
            *p = p.map(|v| v.max(0.0));
        }
    });
}

/// Deferred DCP `ProfileHueSatMap` / `ProfileLookTable` for `(info, s)` interpolated at the active WB.
fn profile_tables_for(info: &SourceInfo, s: &DevelopSettings) -> Option<lightcraft_raw::profile::ProfileTables> {
    let look = info.profile_look.as_deref()?;
    let weight = match info.camera_color.as_deref() {
        Some(cc) => {
            let (t, tint) = effective_wb(info, s);
            let xy = lightcraft_color::cct::temp_tint_to_xy(t, tint);
            lightcraft_raw::color::illuminant_weight(&cc.tags, xy)
        }
        None => 0.5,
    };
    lightcraft_raw::profile::ProfileTables::new(look, weight)
}

/// White balance + deferred DCP profile tables for a single sample pixel (used by `mixerNeutralPick`).
pub fn apply_white_balance_pixel(info: &SourceInfo, s: &DevelopSettings, sample: [f32; 3]) -> [f32; 3] {
    let mut c = sample;
    if let Some(m) = wb_matrix_for(info, s) {
        c = [
            m[0][0] * c[0] + m[0][1] * c[1] + m[0][2] * c[2],
            m[1][0] * c[0] + m[1][1] * c[1] + m[1][2] * c[2],
            m[2][0] * c[0] + m[2][1] * c[1] + m[2][2] * c[2],
        ];
    }
    if let Some(tables) = profile_tables_for(info, s) {
        c = tables.apply(c, 1.0);
    }
    c.map(|v| if v.is_finite() { v } else { 0.0 })
}

fn chroma_cast(c: [f32; 3]) -> f32 {
    if !c.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let c = c.map(|v| v.max(0.0));
    let hi = c[0].max(c[1]).max(c[2]);
    let lo = c[0].min(c[1]).min(c[2]);
    if hi > 1e-6 { (hi - lo) / hi } else { 0.0 }
}

/// Scale factor (`0..=1`) for [`crate::HighlightClipMap`] neutralization.
///
/// When `unclipped_highlight` (the measured pre-WB chromaticity of bright unclipped pixels) is
/// available:
/// - If bright unclipped highlights were already near-neutral before WB (`chroma_cast(u_pre) < 0.15`),
///   or if `m` shifts them into at least as strong a cast as `m * [1,1,1]`, returns `0.0` so clipped
///   and unclipped highlights move together without carving a grey island inside a waterfall/sky.
/// - If bright unclipped highlights had a strong pre-WB cast (e.g. a red 590/720 nm RAW) and `m`
///   neutralizes them while casting `[1,1,1]` into neon cyan/yellow (`c_w > c_u`), ramps smoothly to
///   `1.0` proportional to the excess cast `(c_w - c_u) / c_w`.
///
/// When `unclipped_highlight` is `None` (synthetic tests), falls back to the WB matrix anisotropy
/// ramp (`1.75..2.40`).
pub fn highlight_clip_strength(m: &[[f32; 3]; 3], unclipped_highlight: Option<[f32; 3]>) -> f32 {
    let apply = |v: [f32; 3]| {
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    };
    let w = apply([1.0, 1.0, 1.0]);
    if !w.iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    let hi = w[0].max(w[1]).max(w[2]);
    let lo = w[0].min(w[1]).min(w[2]).max(1e-6);
    if hi <= 1e-6 {
        return 0.0;
    }
    let ratio = hi / lo;
    let t = ((ratio - 1.75) / (2.40 - 1.75)).clamp(0.0, 1.0);
    let by_ratio = t * t * (3.0 - 2.0 * t);

    let Some(u_pre) = unclipped_highlight else {
        return by_ratio;
    };
    let c_pre = chroma_cast(u_pre);
    let pre_t = ((c_pre - 0.18) / (0.40 - 0.18)).clamp(0.0, 1.0);
    let pre_gate = pre_t * pre_t * (3.0 - 2.0 * pre_t);
    if pre_gate <= 0.0 {
        return 0.0;
    }
    let c_w = chroma_cast(w);
    if c_w <= 0.15 {
        return 0.0;
    }
    let c_u = chroma_cast(apply(u_pre));
    let excess = ((c_w - c_u) / c_w).clamp(0.0, 1.0);
    let ex_t = ((excess - 0.25) / (0.65 - 0.25)).clamp(0.0, 1.0);
    let excess_gate = ex_t * ex_t * (3.0 - 2.0 * ex_t);
    by_ratio * pre_gate * excess_gate
}

fn wb_gain(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, gain: f32, retain_signed: bool, frame: Option<&Frame>) {
    let m = wb_matrix_for(info, s);
    let tables = profile_tables_for(info, s);
    let clip_strength =
        m.as_ref().zip(info.highlight_clip.as_deref()).map(|(mat, clip)| highlight_clip_strength(mat, clip.unclipped_highlight)).unwrap_or(0.0);
    let clip = (clip_strength > 0.0).then_some(info.highlight_clip.as_deref()).flatten();
    let (w, h) = (img.width, img.height);
    let geom = frame.map(|f| (f, f.ow.max(1e-9), f.oh.max(1e-9), f.out_to_oriented(w, h), f.orient.inverse()));
    crate::for_rows(&mut img.data, w, |y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let mut c = *p;
            if let Some(m) = &m {
                c = [
                    m[0][0] * c[0] + m[0][1] * c[1] + m[0][2] * c[2],
                    m[1][0] * c[0] + m[1][1] * c[1] + m[1][2] * c[2],
                    m[2][0] * c[0] + m[2][1] * c[1] + m[2][2] * c[2],
                ];
            }
            if let Some(clip) = clip {
                let clip_w = match &geom {
                    Some((f, ow, oh, o2t, user)) => {
                        let pt = match &f.warp {
                            Some(wp) => wp.frame(o2t, x, y).map(|(_, s)| s),
                            None => Some(o2t.apply(lightcraft_geom::Point::new(x as f64 + 0.5, y as f64 + 0.5))),
                        };
                        match pt {
                            Some(s) => {
                                let (u, v) = user.map(s.x / *ow, s.y / *oh, 1.0, 1.0);
                                clip.sample(u, v)
                            }
                            None => 0.0,
                        }
                    }
                    None if (w, h) == (clip.map.width, clip.map.height) => clip.map.data.get(y * w + x).copied().unwrap_or(0) as f32 * (1.0 / 255.0),
                    None => clip.sample((x as f64 + 0.5) / w.max(1) as f64, (y as f64 + 0.5) / h.max(1) as f64),
                } * clip_strength;
                if clip_w > 0.0 {
                    let luma = c[0].max(0.0) * 0.2627 + c[1].max(0.0) * 0.6780 + c[2].max(0.0) * 0.0593;
                    c = [c[0] + (luma - c[0]) * clip_w, c[1] + (luma - c[1]) * clip_w, c[2] + (luma - c[2]) * clip_w];
                }
            }
            if let Some(tables) = &tables {
                c = tables.apply(c, 1.0).map(|v| if v.is_finite() { v } else { 0.0 });
            }
            *p = if retain_signed { c.map(|v| v * gain) } else { c.map(|v| (v * gain).max(0.0)) };
        }
    });
}

/// Sample [`crate::HighlightClipMap`] into output geometry `(w, h)` as per-pixel blend weights in `0..=1`.
pub fn sample_highlight_clip(clip: &crate::HighlightClipMap, frame: &Frame, w: usize, h: usize) -> Vec<f32> {
    let ow = frame.ow.max(1e-9);
    let oh = frame.oh.max(1e-9);
    let o2t = frame.out_to_oriented(w, h);
    let user = frame.orient.inverse();
    let mut out = vec![0.0f32; w * h];
    crate::for_rows(&mut out, w, |y, row| {
        for (x, dst) in row.iter_mut().enumerate() {
            let pt = match &frame.warp {
                Some(wp) => wp.frame(&o2t, x, y).map(|(_, s)| s),
                None => Some(o2t.apply(lightcraft_geom::Point::new(x as f64 + 0.5, y as f64 + 0.5))),
            };
            *dst = match pt {
                Some(s) => {
                    let (u, v) = user.map(s.x / ow, s.y / oh, 1.0, 1.0);
                    clip.sample(u, v)
                }
                None => 0.0,
            };
        }
    });
    out
}

/// Whether `s` uses the checked Bradford white-balance adaptation (`Process::V10` on) instead
/// of the legacy matrix (V1 to V9, which stay frozen).
pub fn checked_wb(s: &DevelopSettings) -> bool {
    craft_develop::local::checked_wb(&crate::bridge::to_craft_settings(s))
}

/// Whether Bradford white balance bounds the cone responses before adapting the white point.
pub(crate) fn smooth_wb_tint(s: &DevelopSettings) -> bool {
    s.process.process() >= Process::V26
}

use lightcraft_develop::ir_wb::{IR_ALPHA_C1, IR_ALPHA_C2, IR_BETA_C1, IR_BETA_C2, IR_WB_MAX, ir_log_to_slider, ir_slider_to_log};

fn mat_inf_norm(m: &lightcraft_color::Mat3) -> f64 {
    m.0.iter().map(|r| r.iter().map(|v| v.abs()).sum::<f64>()).fold(0.0_f64, f64::max)
}

fn sensor_basis(info: &SourceInfo) -> Option<(lightcraft_color::Mat3, lightcraft_color::Mat3, [f64; 3])> {
    let m = info.develop_matrix?;
    if !m.0.iter().flatten().all(|v| v.is_finite()) || m.determinant() <= 1e-6 {
        return None;
    }
    let m_inv = m.inverse()?;
    if !m_inv.0.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    // Overfitted JPEG look matrices can have high infinity-norm condition numbers or negative
    // determinants, causing diagonal sensor WB conjugated through M * D * M^-1 to drive sky
    // highlights negative in one channel; fall back to diagonal linear Rec.2020 WB.
    let cond = mat_inf_norm(&m) * mat_inf_norm(&m_inv);
    if !cond.is_finite() || cond > 8.0 {
        return None;
    }
    let u = m_inv.apply([1.0, 1.0, 1.0]);
    u.iter().all(|v| v.is_finite() && *v > 1e-6).then_some((m, m_inv, u))
}

/// Singularity-free per-channel exponential white-balance matrix in linear Rec.2020 for
/// wide-range infrared shifts (`ir_temp`, `ir_tint` in `-200..+200`), operating in sensor RGB
/// space (`M * D * M^-1`) when `info.develop_matrix` is available.
pub fn ir_wb_matrix_for(info: &SourceInfo, ir_temp: f64, ir_tint: f64) -> Option<lightcraft_color::Mat3> {
    if !ir_temp.is_finite() || !ir_tint.is_finite() || (ir_temp.abs() < 1e-9 && ir_tint.abs() < 1e-9) {
        return None;
    }
    let alpha = ir_slider_to_log(ir_temp, IR_ALPHA_C1, IR_ALPHA_C2);
    let beta = ir_slider_to_log(ir_tint, IR_BETA_C1, IR_BETA_C2);
    let g_r = (alpha + beta / 3.0).exp();
    let g_g = (-2.0 * beta / 3.0).exp();
    let g_b = (-alpha + beta / 3.0).exp();
    let d = lightcraft_color::Mat3::diag(g_r, g_g, g_b);
    let raw_m = match sensor_basis(info) {
        Some((m, m_inv, _)) => m.mul(&d).mul(&m_inv),
        None => d,
    };
    let luma = |c: [f64; 3]| c[0] * 0.2627 + c[1] * 0.6780 + c[2] * 0.0593;
    let w = raw_m.apply([1.0, 1.0, 1.0]);
    let y = luma(w);
    let y_pos = luma(w.map(|v| v.max(0.0)));
    let y_d = luma([g_r, g_g, g_b]);
    // Keep as-shot white luminance unchanged where healthy (`y >= 0.5 * y_pos`), while flooring
    // strictly positive so negative off-diagonals of `M` can never create a pole or sign flip.
    const Y_POS_FLOOR: f64 = 0.5;
    let y_eff = if y_pos.is_finite() && y_pos > 1e-9 { y.max(Y_POS_FLOOR * y_pos) } else { y_d };
    if y_eff.is_finite() && y_eff > 1e-12 {
        Some(raw_m.mul(&lightcraft_color::Mat3::diag(1.0 / y_eff, 1.0 / y_eff, 1.0 / y_eff)))
    } else {
        Some(raw_m)
    }
}

/// Exposure-safe variant of [`ir_wb_matrix_for`] for reflected UV (`edition: "uv"`): normalizes
/// sensor-space gains by `max(g_r, g_g, g_b)` (and at least `y_eff`) so boosting the weak UV
/// green channel (`ir_tint ≈ -72..-85`) attenuates R/B instead of pushing unclipped clouds past 1.0.
pub fn ir_wb_matrix_max_norm_for(info: &SourceInfo, ir_temp: f64, ir_tint: f64) -> Option<lightcraft_color::Mat3> {
    if !ir_temp.is_finite() || !ir_tint.is_finite() || (ir_temp.abs() < 1e-9 && ir_tint.abs() < 1e-9) {
        return None;
    }
    let alpha = ir_slider_to_log(ir_temp, IR_ALPHA_C1, IR_ALPHA_C2);
    let beta = ir_slider_to_log(ir_tint, IR_BETA_C1, IR_BETA_C2);
    let g_r = (alpha + beta / 3.0).exp();
    let g_g = (-2.0 * beta / 3.0).exp();
    let g_b = (-alpha + beta / 3.0).exp();
    let d = lightcraft_color::Mat3::diag(g_r, g_g, g_b);
    let raw_m = match sensor_basis(info) {
        Some((m, m_inv, _)) => m.mul(&d).mul(&m_inv),
        None => d,
    };
    let max_g = g_r.max(g_g).max(g_b);
    let luma = |c: [f64; 3]| c[0] * 0.2627 + c[1] * 0.6780 + c[2] * 0.0593;
    let w = raw_m.apply([1.0, 1.0, 1.0]);
    let y_pos = luma(w.map(|v| v.max(0.0)));
    let norm = max_g.max(if y_pos.is_finite() { y_pos } else { 0.0 });
    if norm.is_finite() && norm > 1e-12 { Some(raw_m.mul(&lightcraft_color::Mat3::diag(1.0 / norm, 1.0 / norm, 1.0 / norm))) } else { Some(raw_m) }
}

/// Singularity-free per-channel exponential white-balance matrix in linear Rec.2020 for
/// wide-range infrared shifts (`ir_temp`, `ir_tint` in `-200..+200`).
pub fn ir_wb_matrix(ir_temp: f64, ir_tint: f64) -> Option<lightcraft_color::Mat3> {
    ir_wb_matrix_for(&SourceInfo::default(), ir_temp, ir_tint)
}

/// Compute `(ir_temp, ir_tint)` slider values that neutralize `sample` (linear Rec.2020) via
/// [`ir_wb_matrix_for`], unwinding `info.develop_matrix` into sensor RGB space when available.
pub fn ir_wb_for_sample_with(info: &SourceInfo, sample: [f32; 3]) -> (f64, f64) {
    let clean = sample.map(|v| if v.is_finite() { f64::from(v) } else { 0.0 });
    let work = match sensor_basis(info) {
        Some((_, m_inv, u)) => {
            let cam = m_inv.apply(clean);
            [cam[0] / u[0], cam[1] / u[1], cam[2] / u[2]]
        }
        None => clean,
    };
    let mx = work[0].max(work[1]).max(work[2]);
    if mx <= 1e-7 {
        return (0.0, 0.0);
    }
    let floor = (mx * 1e-3).max(1e-6);
    let (r, g, b) = (work[0].max(floor), work[1].max(floor), work[2].max(floor));
    let alpha = 0.5 * (b / r).ln();
    let beta = (g / (r * b).sqrt()).ln();
    let t = (ir_log_to_slider(alpha, IR_ALPHA_C1, IR_ALPHA_C2) * 10.0).round() / 10.0;
    let ti = (ir_log_to_slider(beta, IR_BETA_C1, IR_BETA_C2) * 10.0).round() / 10.0;
    (t.clamp(-IR_WB_MAX, IR_WB_MAX), ti.clamp(-IR_WB_MAX, IR_WB_MAX))
}

/// Compute `(ir_temp, ir_tint)` slider values that neutralize `sample` (linear Rec.2020) via [`ir_wb_matrix`].
pub fn ir_wb_for_sample(sample: [f32; 3]) -> (f64, f64) {
    ir_wb_for_sample_with(&SourceInfo::default(), sample)
}

/// Dominant input-channel permutation `[in_for_r, in_for_g, in_for_b]` of the active sRGB/Rec.2020
/// channel mixer when all 3 output channels map to distinct input channels, else `[0, 1, 2]`.
pub fn active_channel_permutation(s: &DevelopSettings) -> [usize; 3] {
    if !s.section_enabled("channelMixer") || s.channel_mixer.is_identity() {
        return [0, 1, 2];
    }
    let srgb_rows = if let Some(spec) = crate::ir_swap::active_hub_ir_mix(s) {
        if spec.family == "mono" {
            return [0, 1, 2];
        }
        spec.rows_unit
    } else {
        let p = lightcraft_color::SRGB.to_space(&lightcraft_color::REC2020);
        let Some(p_inv) = p.inverse() else {
            return [0, 1, 2];
        };
        let m2020 = lightcraft_color::Mat3(s.channel_mixer.rows().map(|r| r.map(|v| v * 0.01)));
        p_inv.mul(&m2020).mul(&p).0
    };
    let mut perm = [0usize; 3];
    let mut used = [false; 3];
    for (out_c, row) in srgb_rows.iter().enumerate() {
        let (mut best_col, mut best_val) = (0usize, f64::NEG_INFINITY);
        for (col, &v) in row.iter().enumerate() {
            if v > best_val {
                best_val = v;
                best_col = col;
            }
        }
        if !best_val.is_finite() || best_val <= 0.45 || used[best_col] {
            return [0, 1, 2];
        }
        used[best_col] = true;
        perm[out_c] = best_col;
    }
    perm
}

/// Projects sensor-space `(ir_temp, ir_tint)` into post-permutation perceptual `(Temp, Tint)`
/// so the Blue↔Yellow (`Temp`) and Green↔Magenta (`Tint`) sliders match the visible output axes
/// when a channel-permuting mix (`SwapGB`, `SwapRG`, `RotateRGB`, `RotateRBG`, `SwapRB`) is active.
pub fn ir_wb_to_display(ir_temp: f64, ir_tint: f64, perm: [usize; 3]) -> (f64, f64) {
    if perm == [0, 1, 2] {
        return (ir_temp, ir_tint);
    }
    let alpha = ir_slider_to_log(ir_temp, IR_ALPHA_C1, IR_ALPHA_C2);
    let beta = ir_slider_to_log(ir_tint, IR_BETA_C1, IR_BETA_C2);
    let l_in = [alpha + beta / 3.0, -2.0 * beta / 3.0, -alpha + beta / 3.0];
    let l_out = [l_in[perm[0]], l_in[perm[1]], l_in[perm[2]]];
    let alpha_out = 0.5 * (l_out[0] - l_out[2]);
    let beta_out = -1.5 * l_out[1];
    (
        ir_log_to_slider(alpha_out, IR_ALPHA_C1, IR_ALPHA_C2).clamp(-IR_WB_MAX, IR_WB_MAX),
        ir_log_to_slider(beta_out, IR_BETA_C1, IR_BETA_C2).clamp(-IR_WB_MAX, IR_WB_MAX),
    )
}

/// Unprojects post-permutation perceptual `(disp_temp, disp_tint)` back into sensor-space `(ir_temp, ir_tint)`.
pub fn ir_wb_from_display(disp_temp: f64, disp_tint: f64, perm: [usize; 3]) -> (f64, f64) {
    if perm == [0, 1, 2] {
        return (disp_temp, disp_tint);
    }
    let alpha_out = ir_slider_to_log(disp_temp, IR_ALPHA_C1, IR_ALPHA_C2);
    let beta_out = ir_slider_to_log(disp_tint, IR_BETA_C1, IR_BETA_C2);
    let l_out = [alpha_out + beta_out / 3.0, -2.0 * beta_out / 3.0, -alpha_out + beta_out / 3.0];
    let mut l_in = [0.0; 3];
    l_in[perm[0]] = l_out[0];
    l_in[perm[1]] = l_out[1];
    l_in[perm[2]] = l_out[2];
    let alpha = 0.5 * (l_in[0] - l_in[2]);
    let beta = -1.5 * l_in[1];
    (
        ir_log_to_slider(alpha, IR_ALPHA_C1, IR_ALPHA_C2).clamp(-IR_WB_MAX, IR_WB_MAX),
        ir_log_to_slider(beta, IR_BETA_C1, IR_BETA_C2).clamp(-IR_WB_MAX, IR_WB_MAX),
    )
}

/// The white-balance matrix (linear Rec.2020) for the settings, or `None` when the as-shot white
/// is kept.
pub fn wb_matrix_for(info: &SourceInfo, s: &DevelopSettings) -> Option<[[f32; 3]; 3]> {
    if info.is_mono_source {
        return None;
    }
    if let Some(ir) = crate::uv_mix::wide_wb_matrix_for(info, &s.wb) {
        // Wide IR/UV WB supersedes Kelvin Temp/Tint so stale/pasted/clamped Kelvin values never stack on top.
        return Some(ir.to_f32());
    }
    let rebalance = |target: craft_color_transform::Xy| {
        let cc = info.camera_color.as_deref()?;
        lightcraft_raw::color::rebalance(&cc.tags, cc.developed_for, crate::bridge::from_craft_xy(target)).map(crate::bridge::to_craft_mat3)
    };
    let cb: Option<&dyn Fn(craft_color_transform::Xy) -> Option<craft_color_transform::Mat3>> =
        (info.camera_color.is_some() && info.raw && !info.relative_wb).then_some(&rebalance);
    let source = crate::bridge::to_craft_wb_source(info);
    let settings = crate::bridge::to_craft_settings(s);
    if smooth_wb_tint(s) {
        craft_develop::local::wb_matrix_for_with_smooth_tint(&source, &settings, cb)
    } else {
        craft_develop::local::wb_matrix_for_with(&source, &settings, cb)
    }
}

pub fn effective_wb(info: &SourceInfo, s: &DevelopSettings) -> (f64, f64) {
    craft_develop::local::effective_wb(&crate::bridge::to_craft_wb_source(info), &crate::bridge::to_craft_settings(s))
}

pub fn legacy_white(temp: f64, tint: f64, as_shot: (f64, f64)) -> Option<Xy> {
    craft_develop::local::legacy_white(temp, tint, as_shot).map(crate::bridge::from_craft_xy)
}

pub fn legacy_to_kelvin(temp: f64, tint: f64, as_shot: (f64, f64)) -> (f64, f64) {
    craft_develop::local::legacy_to_kelvin(temp, tint, as_shot)
}

pub fn kelvin_to_legacy(temp: f64, tint: f64, as_shot: (f64, f64)) -> Option<(f64, f64)> {
    craft_develop::local::kelvin_to_legacy(temp, tint, as_shot)
}

pub fn normalize_wb(d: &mut DevelopSettings, info: &SourceInfo) {
    let mut craft = crate::bridge::to_craft_settings(d);
    craft_develop::local::normalize_wb(&mut craft, &crate::bridge::to_craft_wb_source(info));
    d.wb.mode = crate::bridge::from_craft_wb_mode(craft.wb.mode);
    d.wb.temp = craft.wb.temp;
    d.wb.tint = craft.wb.tint;
    d.wb.scale = crate::bridge::from_craft_wb_scale(craft.wb.scale);
}

pub fn guided(p: &Plane, sigma: f32, eps: f32) -> Plane {
    crate::bridge::from_craft_plane(craft_develop::local::guided(&crate::bridge::to_craft_plane(p), sigma, eps))
}

pub fn guided_fast(p: &Plane, sigma: f32, eps: f32) -> Plane {
    crate::bridge::from_craft_plane(craft_develop::local::guided_fast(&crate::bridge::to_craft_plane(p), sigma, eps))
}

pub fn median_hv(p: &Plane, r: usize) -> Plane {
    crate::bridge::from_craft_plane(craft_develop::local::median_hv(&crate::bridge::to_craft_plane(p), r))
}

pub fn tone_base_detail(s: &DevelopSettings, px_per_long: f64) -> usize {
    craft_develop::local::tone_base_detail(&crate::bridge::to_craft_settings(s), px_per_long)
}

pub fn tone_base(l: &Plane, sigma: f32, detail: usize, keeps_gaps: bool) -> Plane {
    crate::bridge::from_craft_plane(craft_develop::local::tone_base(&crate::bridge::to_craft_plane(l), sigma, detail, keeps_gaps))
}

pub fn detail_free(l: &Plane, r: usize) -> Plane {
    crate::bridge::from_craft_plane(craft_develop::local::detail_free(&crate::bridge::to_craft_plane(l), r))
}

pub fn nr_params(s: &DevelopSettings, scale: f32) -> (Option<NrLum>, Option<NrColor>) {
    craft_develop::local::nr_params(&crate::bridge::to_craft_settings(s), scale)
}

/// The Contrast slider as a 0..=1 weight. Hoisted out of the pixel loop, which used to divide by 100.
pub fn nr_contrast_weight(s: &DevelopSettings) -> f32 {
    let c = (s.detail.nr_contrast / 100.0) as f32;
    if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 }
}

/// How much of a log-luminance residual noise reduction may still apply.
///
/// Contrast 0 returns 1, so the blend is the historical one. At 1 the knee is 0.04 stops and a
/// residual past about 0.08 stops is left alone.
pub fn nr_lum_keep(delta: f32, contrast: f32) -> f32 {
    if contrast == 0.0 {
        return 1.0;
    }
    let knee = 0.04 + (1.0 - contrast) * 0.2;
    1.0 - ((delta.abs() - knee) / knee).clamp(0.0, 1.0)
}

/// Luminance noise reduction with the contrast weight applied to the residual.
///
/// The guide is the log luminance of the pixel clamped to black, and a pixel whose luminance is at
/// or below zero keeps a gain of 1: both only matter for the signed samples process V19 keeps for
/// joint colour noise reduction (`Plan::signed_nr`). On nonnegative pixels (every process before
/// V19, and V19 without joint RAW colour noise reduction) this is the historical filter, bit for
/// bit. With the signed log luminance as the guide, a pixel at or below zero read as about 21 stops
/// below black (a pixel just above zero almost as far), the filter pulled it toward its
/// neighbours, and a gain of many stops multiplied whatever channel was positive into a bright
/// speck (#2598).
fn apply_luminance(img: &mut Rgb32f, nr: NrLum, contrast: f32) {
    let w = img.width;
    let l = img.map(|p| log_lum(p.map(|v| v.max(0.0))));
    let f = guided(&l, nr.sigma, nr.eps);
    crate::for_rows(&mut img.data, w, |y, row| {
        for (x, p) in row.iter_mut().enumerate() {
            let i = y * w + x;
            let delta = f.data[i] - l.data[i];
            let d = delta * nr.k * nr_lum_keep(delta, contrast);
            let g = d.exp2();
            // (no gain where the signed luminance is at or below zero: there is no level to move)
            if lightcraft_color::luminance_2020(*p) > 0.0 {
                *p = p.map(|v| v * g);
            }
        }
    });
}

pub fn denoise(img: &mut Rgb32f, s: &DevelopSettings, scale: f32, colour_noise: Option<&crate::nrc_joint::JointNoise>) {
    // The shared developer's blend with its luminance step here ([`apply_luminance`]: at Contrast 0
    // the same filter, which also keeps V19's signed samples from turning into specks), then its
    // colour step, unchanged, including joint colour NR.
    let (lum, _) = nr_params(s, scale);
    if let Some(nr) = lum {
        apply_luminance(img, nr, nr_contrast_weight(s));
    }
    let mut rest = s.clone();
    rest.detail.nr_luminance = 0.0;
    let mut craft = crate::bridge::take_craft_rgb32f(img);
    craft_develop::local::denoise(&mut craft, &crate::bridge::to_craft_settings(&rest), scale, colour_noise);
    crate::bridge::put_craft_rgb32f(img, craft);
}

/// Luminance noise reduction for the colour-noise model ([`apply_luminance`]).
pub(crate) fn apply_luminance_nr(img: &mut Rgb32f, lum: Option<NrLum>, contrast: f32) {
    if let Some(nr) = lum {
        apply_luminance(img, nr, contrast);
    }
}

pub fn apply_nr(img: &mut Rgb32f, lum: Option<NrLum>, col: Option<NrColor>) {
    let mut craft = crate::bridge::take_craft_rgb32f(img);
    craft_develop::local::apply_nr(&mut craft, lum, col);
    crate::bridge::put_craft_rgb32f(img, craft);
}

pub fn nrc_params(s: &DevelopSettings, scale: f32) -> Option<NrcParams> {
    craft_develop::local::nrc_params(&crate::bridge::to_craft_settings(s), scale)
}

pub fn joint_colour_nr(s: &DevelopSettings) -> bool {
    craft_develop::local::joint_colour_nr(&crate::bridge::to_craft_settings(s))
}

#[derive(Clone, Default)]
pub(crate) struct Planes {
    pub key: u64,
    pub pre_nr: u64,
    pub log_l: Option<Arc<Plane>>,
    pub base: Option<(BaseKey, Arc<Plane>)>,
    pub clarity: Option<(u32, Arc<Plane>)>,
    pub texture: Option<(u32, Arc<Plane>)>,
    pub sharpen: Option<(SharpenKey, Arc<Plane>)>,
    pub dark: Option<(u32, Arc<Plane>, f32)>,
    pub chroma: Option<(u32, Arc<Rgb32f>)>,
}

impl Planes {
    pub fn for_other_nr(self) -> Planes {
        Planes { key: 0, pre_nr: self.pre_nr, log_l: None, texture: None, sharpen: None, ..self }
    }
}

pub fn sharpen_key(s: &DevelopSettings, sigma: f32) -> SharpenKey {
    craft_develop::local::sharpen_key(&crate::bridge::to_craft_settings(s), sigma)
}

pub fn base_keeps_gaps(s: &DevelopSettings) -> bool {
    craft_develop::local::base_keeps_gaps(&crate::bridge::to_craft_settings(s))
}

pub fn pixel_sharpen(s: &DevelopSettings) -> bool {
    craft_develop::local::pixel_sharpen(&crate::bridge::to_craft_settings(s))
}

pub fn base_key(s: &DevelopSettings, sigma: f32, detail: usize) -> BaseKey {
    craft_develop::local::base_key(&crate::bridge::to_craft_settings(s), sigma, detail)
}

/// Radii (px) of the spatial planes the settings need (`None` = not needed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaneSigmas {
    /// Edge-aware base for highlights/shadows ([`tone_base`]: fast guided filter, [`BASE_EPS`]; from
    /// process V2 of a median at [`BASE_DETAIL`], from V8 of a detail-free plane), or with
    /// `base_gaussian` the Gaussian neighbourhood Lightroom's Highlights / Shadows read on Apple
    /// ProRAW ([`crate::proraw::LR_CONTEXT_SIGMA`]).
    pub base: Option<f32>,
    pub base_gaussian: bool,
    /// Median radius (px) of that base ([`tone_base_detail`]: 0 under V1).
    pub base_detail: usize,
    /// Clarity band (fast guided filter, [`CLARITY_EPS`]).
    pub clarity: Option<f32>,
    /// Texture / sharpening band (Gaussian).
    pub texture: Option<f32>,
    /// Sharpening blur (exact Gaussian, see [`sharpen_sigma`]).
    pub sharpen: Option<f32>,
    /// Dehaze dark channel (Gaussian).
    pub dark: Option<f32>,
    /// Chromaticity blur for local Moiré / colour noise (Gaussian).
    pub chroma: Option<f32>,
}

pub fn sharpen_sigma_raw(s: &DevelopSettings, px_per_long: f64, native_long: f64) -> f32 {
    craft_develop::local::sharpen_sigma_raw(&crate::bridge::to_craft_settings(s), px_per_long, native_long)
}

impl PlaneSigmas {
    /// The [`BaseKey`] of the base plane of `s`: its σ, negated for the Gaussian kind.
    pub fn base_key(&self, s: &DevelopSettings) -> Option<BaseKey> {
        self.base.map(|sg| base_key(s, if self.base_gaussian { -sg } else { sg }, self.base_detail))
    }
}

/// The planes `s` needs at `px_per_long` output px per unit of the source long edge. `lr_tone`:
/// the tone sliders run as Lightroom applies them on Apple ProRAW ([`crate::proraw::active`]).
pub fn plane_sigmas(s: &DevelopSettings, px_per_long: f64, native_long: f64, q: Quality, lr_tone: bool) -> PlaneSigmas {
    let inner =
        craft_develop::local::plane_sigmas(&crate::bridge::to_craft_settings(s), px_per_long, native_long, crate::bridge::to_craft_quality(q));
    let base = if lr_tone && inner.base.is_some() { Some((crate::proraw::LR_CONTEXT_SIGMA * px_per_long as f32).max(1.0)) } else { inner.base };
    PlaneSigmas {
        base,
        base_gaussian: lr_tone,
        base_detail: if lr_tone { 0 } else { inner.base_detail },
        clarity: inner.clarity,
        texture: inner.texture,
        sharpen: inner.sharpen,
        dark: inner.dark,
        chroma: inner.chroma,
    }
}

/// The spatial planes and mask alphas the per-pixel stage needs for `img` (white-balanced, before
/// exposure), reusing whatever `planes` and `alphas` already hold for it. Missing planes are
/// computed side by side (each one alone scales poorly: the guided filters work on small
/// subsampled grids). On Apple ProRAW a windowed render reads Highlights / Shadows' neighbourhood
/// from the whole frame ([`Plan::frame_context`]).
pub(crate) fn prepare(img: Arc<Rgb32f>, plan: &Plan<'_>, q: Quality, planes: &mut Planes, alphas: Option<&mut masks::AlphaCache>) -> Prepared {
    let (s, frame, px_per_long, mattes) = (&*plan.settings, &plan.frame, plan.px_per_long, plan.mattes.as_ref());
    let log_l = planes.log_l.get_or_insert_with(|| Arc::new(timed("log_l", || img.map(log_lum)))).clone();
    let sigmas = plane_sigmas(s, px_per_long, plan.native_long as f64, q, plan.lr_tone);
    let base_key = sigmas.base_key(s);
    let PlaneSigmas {
        base: base_sigma,
        base_gaussian,
        base_detail,
        clarity: clarity_sigma,
        texture: texture_sigma,
        sharpen: sharpen_sigma_px,
        dark: dark_sigma,
        chroma: chroma_sigma,
    } = sigmas;
    let whole = plan.frame_context.as_ref().zip(frame.view).filter(|_| base_gaussian);

    let Planes { base: sb, clarity: sc, texture: st, sharpen: ss, dark: sd, chroma: sch, .. } = planes;
    let chroma_blur = chroma_sigma.map(|sg| match sch {
        Some((k, c)) if *k == sg.to_bits() => c.clone(),
        _ => {
            let c = timed("chroma", || Arc::new(gaussian(&img.map(masks::chromaticity), sg)));
            *sch = Some((sg.to_bits(), c.clone()));
            c
        }
    });
    let l = &log_l;
    let (base, (clarity_blur, ((texture_blur, sharpen_blur), dark))) = par_join(
        || {
            base_sigma.zip(base_key).map(|(sg, key)| {
                plane_at(sb, key, || {
                    timed("base", || match whole {
                        Some((ctx, view)) => context_window(ctx, view, img.width, img.height),
                        None if base_gaussian => gaussian(l, sg),
                        None => tone_base(l, sg, base_detail, base_keeps_gaps(s)),
                    })
                })
            })
        },
        || {
            par_join(
                || clarity_sigma.map(|sg| plane_at(sc, sg.to_bits(), || timed("clarity", || guided_fast(l, sg, CLARITY_EPS)))),
                || {
                    par_join(
                        || {
                            par_join(
                                || texture_sigma.map(|sg| plane_at(st, sg.to_bits(), || timed("texture", || gaussian(l, sg)))),
                                || {
                                    sharpen_sigma_px
                                        .map(|sg| plane_at(ss, sharpen_key(s, sg), || timed("sharpen", || gaussian_taps(l, &gauss_taps(sg)))))
                                },
                            )
                        },
                        || {
                            dark_sigma.map(|sg| match sd {
                                Some((k, d, air)) if *k == sg.to_bits() => (d.clone(), *air),
                                _ => {
                                    let d = timed("dehaze", || Arc::new(gaussian(&img.map(dark_of), sg)));
                                    let air = airlight(&d);
                                    *sd = Some((sg.to_bits(), d.clone(), air));
                                    (d, air)
                                }
                            })
                        },
                    )
                },
            )
        },
    );
    let base = base.unwrap_or_else(|| log_l.clone());
    let (dark, air) = match dark {
        Some((d, air)) => (Some(d), air),
        None => (None, 1.0),
    };
    let ev = s.light.exposure as f32;
    let masks = timed("masks", || match alphas {
        Some(cache) => {
            let keys = masks::AlphaKeys { geo: plan.geo, image: plan.lin_key };
            masks::evaluate_cached(&s.masks, frame, (&img, &log_l), ev, mattes, keys, cache)
        }
        None => masks::evaluate(&s.masks, frame, img.width, img.height, &img, &log_l, ev, mattes.map(Arc::as_ref)),
    });
    Prepared { img, log_l, base, clarity_blur, texture_blur, sharpen_blur, dark, chroma_blur, air, hs_range: None, masks, px_per_long }
}

/// The airlight of the whole output frame, estimated on a small render of it (`proxy_w` px wide).
pub(crate) fn frame_airlight(src: &Rgb32f, info: &SourceInfo, s: &DevelopSettings, frame: &Frame, proxy_w: usize, proxy_h: usize) -> f32 {
    let mut img = Rgb32f::clone(&frame_proxy(src, frame, proxy_w, proxy_h));
    // (the positive of a negative, as the render it stands in for sees it)
    crate::negative::apply_in(&mut img, s, Some(frame));
    white_balance(&mut img, info, s);
    let sigma = (0.02 * frame.px_per_long(proxy_w)).max(1.0) as f32;
    airlight(&gaussian(&img.map(dark_of), sigma))
}

/// The tonal range of the whole output frame for process V18's Highlights ([`crate::hs_range`]): the base layer's
/// percentiles on a small render of it (`proxy_w` px wide), so that a window, a preview and an export of one photo
/// share it. Before exposure, like [`Prepared::base`](crate::Prepared), and after the same stages before it that
/// change tone: Convert Negative when it is on, the camera's local tone mapping when it is on, then the white balance (as
/// `lin_cpu`).
///
/// Cached on what it depends on (the source, frame and proxy size, the process, the base layer's detail settings, the
/// white balance, the local tone map and Convert Negative), so the renders of one slider drag measure it once (review on #4100).
pub(crate) fn frame_range(
    src: &Rgb32f,
    info: &SourceInfo,
    s: &DevelopSettings,
    frame: &Frame,
    proxy_w: usize,
    proxy_h: usize,
) -> Option<crate::hs_range::FrameRange> {
    type Key = (u64, Frame, usize, usize, lightcraft_develop::Process, usize, bool, Option<[[u32; 3]; 3]>, Option<usize>, Option<String>);
    type Entry = (Key, Option<crate::hs_range::FrameRange>);
    static CACHE: std::sync::Mutex<Vec<Entry>> = std::sync::Mutex::new(Vec::new());
    let ppl = frame.px_per_long(proxy_w);
    let local_tone = info.local_tone.as_ref().filter(|_| crate::local_tone::enabled(info, s)).map(|lt| Arc::as_ptr(lt) as usize);
    let key: Key = (
        crate::optics::fingerprint(src),
        frame.clone(),
        proxy_w,
        proxy_h,
        s.process.process(),
        tone_base_detail(s, ppl),
        base_keeps_gaps(s),
        wb_matrix_for(info, s).map(|m| m.map(|r| r.map(f32::to_bits))),
        local_tone,
        crate::negative::enabled(s).then(|| format!("{:?}", s.negative)),
    );
    if let Some(e) = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().find(|e| e.0 == key) {
        return e.1;
    }
    let range = frame_range_uncached(src, info, s, frame, proxy_w, proxy_h);
    let mut c = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    c.push((key, range));
    if c.len() > FRAME_RANGES_KEPT {
        c.remove(0);
    }
    range
}

/// How many frame ranges [`frame_range`] keeps (a few bytes each).
const FRAME_RANGES_KEPT: usize = 16;

/// [`frame_range`], measured.
fn frame_range_uncached(
    src: &Rgb32f,
    info: &SourceInfo,
    s: &DevelopSettings,
    frame: &Frame,
    proxy_w: usize,
    proxy_h: usize,
) -> Option<crate::hs_range::FrameRange> {
    let mut img = Rgb32f::clone(&frame_proxy(src, frame, proxy_w, proxy_h));
    // (the positive of a negative, as the render it stands in for sees it)
    crate::negative::apply_in(&mut img, s, Some(frame));
    crate::local_tone::apply_in(&mut img, info, s, frame);
    white_balance(&mut img, info, s);
    let ppl = frame.px_per_long(proxy_w);
    let base = tone_base(&img.map(log_lum), (0.015 * ppl as f32).max(1.0), tone_base_detail(s, ppl), base_keeps_gaps(s));
    crate::hs_range::FrameRange::of(&base.data, 0.0)
}

/// The whole output frame's neighbourhood for Lightroom's Highlights / Shadows on Apple ProRAW
/// (log luminance blurred by [`crate::proraw::LR_CONTEXT_SIGMA`] of the long edge, as the base plane
/// of a whole render), estimated on a small render of it (`proxy_w` × `proxy_h`): its σ spans far
/// more than a zoomed window holds, so a windowed render reads it from here ([`context_window`]).
pub(crate) fn frame_context(src: &Rgb32f, info: &SourceInfo, s: &DevelopSettings, frame: &Frame, proxy_w: usize, proxy_h: usize) -> Plane {
    let mut img = Rgb32f::clone(&frame_proxy(src, frame, proxy_w, proxy_h));
    // (the positive of a negative, as the render it stands in for sees it)
    crate::negative::apply_in(&mut img, s, Some(frame));
    // (with the camera's local tone mapping, as the whole render's source has it)
    crate::local_tone::apply_in(&mut img, info, s, frame);
    white_balance(&mut img, info, s);
    let sigma = (crate::proraw::LR_CONTEXT_SIGMA as f64 * frame.px_per_long(proxy_w)).max(1.0) as f32;
    gaussian(&img.map(log_lum), sigma)
}

/// [`frame_context`] at the pixels of a `w` × `h` window at `view` of the whole output (bilinear,
/// clamped to the frame).
pub fn context_window(ctx: &Plane, view: ViewWindow, w: usize, h: usize) -> Plane {
    let (cw, ch) = (ctx.width, ctx.height);
    if cw == 0 || ch == 0 || ctx.data.len() < cw * ch {
        return Plane { width: w, height: h, data: vec![0.0; w * h] };
    }
    let (kx, ky) = (cw as f64 / view.full_w.max(1.0), ch as f64 / view.full_h.max(1.0));
    // proxy coordinate of a window pixel: its integer part and fraction
    let at = |o: f64, i: usize, k: f64, n: usize| {
        let f = ((o + i as f64 + 0.5) * k - 0.5).clamp(0.0, (n - 1) as f64);
        let i0 = (f as usize).min(n - 1);
        (i0, (i0 + 1).min(n - 1), (f - i0 as f64) as f32)
    };
    let cols: Vec<(usize, usize, f32)> = (0..w).map(|x| at(view.x, x, kx, cw)).collect();
    let mut data = vec![0.0f32; w * h];
    let px = |r: usize, c: usize| ctx.data.get(r * cw + c).copied().unwrap_or(0.0);
    for_rows(&mut data, w, |y, row| {
        let (y0, y1, ty) = at(view.y, y, ky, ch);
        for (o, &(x0, x1, tx)) in row.iter_mut().zip(&cols) {
            let top = px(y0, x0) + (px(y0, x1) - px(y0, x0)) * tx;
            let bottom = px(y1, x0) + (px(y1, x1) - px(y1, x0)) * tx;
            *o = top + (bottom - top) * ty;
        }
    });
    Plane { width: w, height: h, data }
}

/// How many airlight proxies [`frame_proxy`] keeps (one per photo and frame being zoomed into; each ≤ 1.8 MB).
const FRAME_PROXIES_KEPT: usize = 4;

fn frame_proxy(src: &Rgb32f, frame: &Frame, w: usize, h: usize) -> Arc<Rgb32f> {
    type Entry = (u64, Frame, usize, usize, Arc<Rgb32f>);
    static CACHE: std::sync::Mutex<Vec<Entry>> = std::sync::Mutex::new(Vec::new());
    let key = crate::optics::fingerprint(src);
    let found = |c: &[Entry]| c.iter().find(|e| e.0 == key && e.1 == *frame && (e.2, e.3) == (w, h)).map(|e| e.4.clone());
    if let Some(img) = found(&CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)) {
        return img;
    }
    let img = Arc::new(frame.sample(src, w, h));
    let mut c = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    c.push((key, frame.clone(), w, h, img.clone()));
    if c.len() > FRAME_PROXIES_KEPT {
        c.remove(0);
    }
    img
}

/// Airlight estimate: bright end of the dark channel.
pub fn airlight(dark: &Plane) -> f32 {
    craft_develop::local::airlight(&crate::bridge::to_craft_plane(dark))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Highlights' range is measured on the tones it adjusts: with the camera's local tone mapping on, the range proxy
    /// gets the same gain as the render before its base (review on #4100).
    #[test]
    fn the_range_is_measured_after_the_local_tone_map() {
        use lightcraft_develop::{DevelopSettings, Process};
        use lightcraft_raw::gaintable::{GainTableMap, SourcePlacement};
        let src = Rgb32f::from_fn(192, 128, |x, y| {
            let t = 0.02 + 0.2 * ((x * 5 + y * 3) % 192) as f32 / 192.0;
            [t, t, t]
        });
        // a gain rising from 1 at the left of the frame to 4 at the right
        let local_tone = crate::local_tone::LocalTone {
            map: GainTableMap {
                points_v: 1,
                points_h: 2,
                points_n: 1,
                spacing_v: 1.0,
                spacing_h: 1.0,
                origin_v: 0.0,
                origin_h: 0.0,
                weights: [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0, 0.0, 0.0],
                gamma: 1.0,
                gains: vec![1.0, 4.0],
            },
            placement: SourcePlacement { rect: [0.0, 0.0, 1.0, 1.0], orientation: lightcraft_geom::Orientation::Normal },
        };
        let info = SourceInfo { raw: true, local_tone: Some(Arc::new(local_tone)), ..Default::default() };
        let mut s = DevelopSettings { process: Process::V18.version(), ..Default::default() };
        s.light.highlights = -60.0;
        let range = |on: bool| {
            let mut s = s.clone();
            s.profile.camera_local_tone = on;
            let frame = crate::frame_for(&src, &info, &s, true);
            frame_range(&src, &info, &s, &frame, 96, 64).expect("a range")
        };
        let (off, on) = (range(false), range(true));
        // the brightened right lifts the top of the range by up to log2(4) = 2 stops, the dark end by less
        assert!(on.hi - off.hi > 1.0, "{off:?} -> {on:?}");
        assert!(on.hi - off.hi > on.lo - off.lo, "{off:?} -> {on:?}");
    }

    /// The cached frame range is always the one the settings would measure: a white balance or crop change measures
    /// again, an exposure change (which the range does not depend on) reuses it.
    #[test]
    fn the_cached_range_follows_what_it_depends_on() {
        use lightcraft_develop::{DevelopSettings, Process};
        let src = Rgb32f::from_fn(192, 128, |x, y| {
            let t = 0.01 + 0.4 * ((x * 7 + y * 5) % 192) as f32 / 192.0;
            [t, t * 0.8, t * 0.5]
        });
        let info = SourceInfo { raw: true, ..Default::default() };
        let base = DevelopSettings { process: Process::V18.version(), ..Default::default() };
        let mut variants = vec![base.clone()];
        for change in [
            (|s: &mut DevelopSettings| s.light.exposure = 1.5) as fn(&mut DevelopSettings),
            |s| s.wb.temp = 3200.0,
            |s| s.wb.tint = 40.0,
            |s| s.crop.flip_h = true,
        ] {
            let mut s = base.clone();
            change(&mut s);
            variants.push(s);
        }
        for s in variants.iter().chain(variants.iter()) {
            let frame = crate::frame_for(&src, &info, s, true);
            assert_eq!(frame_range(&src, &info, s, &frame, 96, 64), frame_range_uncached(&src, &info, s, &frame, 96, 64));
        }
    }

    /// A zoomed window of a converted negative estimates the airlight from the positive, as the
    /// whole-frame render it stands in for does.
    #[test]
    fn the_airlight_proxy_of_a_negative_is_the_positive() {
        let info = SourceInfo::default();
        let scan = Rgb32f::from_fn(300, 200, |x, _| {
            let t = 0.08 + 0.5 * x as f32 / 300.0;
            [t, t * 0.6, t * 0.3]
        });
        let mut s = DevelopSettings::default();
        let frame = crate::frame_for(&scan, &info, &s, true);
        let plain = frame_airlight(&scan, &info, &s, &frame, 48, 32);
        s.negative.enabled = true;
        let converted = frame_airlight(&scan, &info, &s, &frame, 48, 32);
        let mut positive = frame.sample(&scan, 48, 32);
        crate::negative::apply_in(&mut positive, &s, Some(&frame));
        white_balance(&mut positive, &info, &s);
        let want = airlight(&gaussian(&positive.map(dark_of), (0.02 * frame.px_per_long(48)).max(1.0) as f32));
        assert_eq!(converted.to_bits(), want.to_bits());
        assert_ne!(converted.to_bits(), plain.to_bits());
    }

    /// The frame context of a converted negative is read from the positive, as the whole-frame
    /// render it stands in for does.
    #[test]
    fn the_context_proxy_of_a_negative_is_the_positive() {
        let info = SourceInfo::default();
        let scan = Rgb32f::from_fn(300, 200, |x, _| {
            let t = 0.08 + 0.5 * x as f32 / 300.0;
            [t, t * 0.6, t * 0.3]
        });
        let mut s = DevelopSettings::default();
        let frame = crate::frame_for(&scan, &info, &s, true);
        let plain = frame_context(&scan, &info, &s, &frame, 48, 32);
        s.negative.enabled = true;
        let converted = frame_context(&scan, &info, &s, &frame, 48, 32);
        let mut positive = frame.sample(&scan, 48, 32);
        crate::negative::apply_in(&mut positive, &s, Some(&frame));
        white_balance(&mut positive, &info, &s);
        let want = gaussian(&positive.map(log_lum), (crate::proraw::LR_CONTEXT_SIGMA as f64 * frame.px_per_long(48)).max(1.0) as f32);
        assert!(converted.data.iter().zip(&want.data).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert!(converted.data.iter().zip(&plain.data).any(|(a, b)| a.to_bits() != b.to_bits()));
    }

    #[test]
    fn nr_lum_keep_pins_the_contrast_curve() {
        // Contrast 0 leaves every residual in the blend.
        assert_eq!(nr_lum_keep(0.01, 0.0), 1.0);
        assert_eq!(nr_lum_keep(1.0, 0.0), 1.0);
        // Contrast 100 (weight 1): knee 0.04. A small residual is fully reduced; 0.08 stops is held.
        assert!((nr_lum_keep(0.01, 1.0) - 1.0).abs() < 1e-5);
        assert!(nr_lum_keep(0.08, 1.0).abs() < 1e-5);
        // Contrast 50 (weight 0.5): knee 0.14. Halfway to twice the knee is half the blend.
        assert!((nr_lum_keep(0.01, 0.5) - 1.0).abs() < 1e-5);
        assert!((nr_lum_keep(0.21, 0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn nr_contrast_keeps_fine_texture() {
        let src = Rgb32f::from_fn(48, 16, |x, y| {
            let n = if (x + y) % 2 == 0 { 0.12 } else { -0.12 };
            [0.3 + n; 3]
        });
        let mut flat = DevelopSettings::default();
        flat.detail.nr_luminance = 100.0;
        let mut held = flat.clone();
        held.detail.nr_contrast = 100.0;
        let mut a = src.clone();
        let mut b = src.clone();
        denoise(&mut a, &flat, 1.0, None);
        denoise(&mut b, &held, 1.0, None);
        let spread = |img: &Rgb32f| {
            let row: Vec<f32> = (8..40).map(|x| img.get(x, 8)[0]).collect();
            let mean = row.iter().sum::<f32>() / row.len() as f32;
            row.iter().map(|v| (v - mean).abs()).sum::<f32>()
        };
        assert!(spread(&b) > spread(&a) * 1.4, "contrast {} vs flat {}", spread(&b), spread(&a));
    }
}
