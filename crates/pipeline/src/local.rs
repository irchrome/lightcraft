//! Scene-linear preparation: white balance + exposure, and the spatial planes the per-pixel stage
//! needs (edge-aware base layer for highlights/shadows, clarity/texture bands, dehaze veil),
//! backed by `craft_develop::local`.

use std::sync::Arc;

use lightcraft_color::Xy;
use lightcraft_develop::DevelopSettings;
use lightcraft_raster::blur::{gauss_taps, gaussian, gaussian_taps};
use lightcraft_raster::{Plane, Rgb32f, par_join};

use crate::geometry::Frame;
use crate::{Prepared, Quality, SourceInfo, masks, timed};

pub use craft_develop::local::{
    AIRLIGHT_STEP, BASE_COARSE_STEP, BASE_DETAIL, BASE_DETAIL_MAX, BASE_EPS, BaseKey, CHROMA_SIGMA, CLARITY_EPS, NRC_SAMPLES, NrColor, NrLum,
    NrcNoise, NrcParams, NrcPass, PlaneSigmas, SHARPEN_SIGMA_MAX, SHARPEN_SIGMA_MIN, SharpenKey, airlight_of, base_detail_radius, dark_of,
    detail_scale, fit_nonneg_line, guided_fast_step, log_lum, plane_at, sharpen_gain, sharpen_sigma, texture_sigma,
};

/// White balance (relative to the source's as-shot white) and exposure, in place.
pub fn scene_linear_pre(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 2f32.powf(s.light.exposure as f32), None);
}

/// White balance only (exposure is applied by the per-pixel stage, see [`crate::Prepared`]).
pub fn white_balance(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings) {
    wb_gain(img, info, s, 1.0, None);
}

/// White balance only, using `frame` to sample [`SourceInfo::highlight_clip`] in output geometry.
pub fn white_balance_in(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, frame: Option<&Frame>) {
    wb_gain(img, info, s, 1.0, frame);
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

fn wb_gain(img: &mut Rgb32f, info: &SourceInfo, s: &DevelopSettings, gain: f32, frame: Option<&Frame>) {
    let m = wb_matrix_for(info, s);
    let tables = profile_tables_for(info, s);
    let clip = m.as_ref().and(info.highlight_clip.as_deref());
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
                    None if (w, h) == (clip.0.width, clip.0.height) => clip.0.data.get(y * w + x).copied().unwrap_or(0) as f32 * (1.0 / 255.0),
                    None => clip.sample((x as f64 + 0.5) / w.max(1) as f64, (y as f64 + 0.5) / h.max(1) as f64),
                };
                if clip_w > 0.0 {
                    let luma = (c[0] * 0.2627 + c[1] * 0.6780 + c[2] * 0.0593).max(0.0);
                    c = [c[0] + (luma - c[0]) * clip_w, c[1] + (luma - c[1]) * clip_w, c[2] + (luma - c[2]) * clip_w];
                }
            }
            if let Some(tables) = &tables {
                c = tables.apply(c, 1.0).map(|v| if v.is_finite() { v } else { 0.0 });
            }
            *p = [(c[0] * gain).max(0.0), (c[1] * gain).max(0.0), (c[2] * gain).max(0.0)];
        }
    });
}

/// Whether `s` uses the checked Bradford white-balance adaptation (`Process::V10` on) instead
/// of the legacy matrix (V1 to V9, which stay frozen).
pub fn checked_wb(s: &DevelopSettings) -> bool {
    craft_develop::local::checked_wb(&crate::bridge::to_craft_settings(s))
}

const IR_WB_MAX: f64 = lightcraft_develop::controls::IR_WB_MAX;
// Quadratic-in-magnitude log-gain curve: fine control near 0 (~1% per unit),
// symmetric wide IR reach at ±200 under all channel permutations (R/B up to e^9 ≈ 8100×,
// G/√(RB) up to e^6.5 ≈ 665× so swapping R/G/B never clamps Tint or Temp).
const IR_ALPHA_C1: f64 = 1.0;
const IR_ALPHA_C2: f64 = 3.5;
const IR_BETA_C1: f64 = 1.0;
const IR_BETA_C2: f64 = 5.5;

fn ir_slider_to_log(val: f64, c1: f64, c2: f64) -> f64 {
    let s = (val / IR_WB_MAX).clamp(-1.0, 1.0);
    let a = s.abs();
    (c1 * a + c2 * a * a).copysign(s)
}

fn ir_log_to_slider(y: f64, c1: f64, c2: f64) -> f64 {
    if !y.is_finite() {
        return 0.0;
    }
    let ay = y.abs();
    let s = ((-c1 + (c1 * c1 + 4.0 * c2 * ay).sqrt()) / (2.0 * c2)).min(1.0);
    (s * IR_WB_MAX).copysign(y)
}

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
    let g = raw_m.apply([1.0, 1.0, 1.0]);
    let y = g[0] * 0.2627 + g[1] * 0.6780 + g[2] * 0.0593;
    if y.is_finite() && y.abs() > 1e-12 { Some(raw_m.mul(&lightcraft_color::Mat3::diag(1.0 / y, 1.0 / y, 1.0 / y))) } else { Some(raw_m) }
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
    if let Some(ir) = (s.wb.mode != lightcraft_develop::WbMode::AsShot).then(|| ir_wb_matrix_for(info, s.wb.ir_temp, s.wb.ir_tint)).flatten() {
        // Wide IR WB supersedes Kelvin Temp/Tint so stale/pasted/clamped Kelvin values never stack on top.
        return Some(ir.to_f32());
    }
    let rebalance = |target: craft_color_transform::Xy| {
        let cc = info.camera_color.as_deref()?;
        lightcraft_raw::color::rebalance(&cc.tags, cc.developed_for, crate::bridge::from_craft_xy(target)).map(crate::bridge::to_craft_mat3)
    };
    let cb: Option<&dyn Fn(craft_color_transform::Xy) -> Option<craft_color_transform::Mat3>> =
        (info.camera_color.is_some() && info.raw && !info.relative_wb).then_some(&rebalance);
    craft_develop::local::wb_matrix_for_with(&crate::bridge::to_craft_wb_source(info), &crate::bridge::to_craft_settings(s), cb)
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

pub fn denoise(img: &mut Rgb32f, s: &DevelopSettings, scale: f32, colour_noise: Option<&crate::nrc_joint::JointNoise>) {
    let mut craft = crate::bridge::take_craft_rgb32f(img);
    craft_develop::local::denoise(&mut craft, &crate::bridge::to_craft_settings(s), scale, colour_noise);
    crate::bridge::put_craft_rgb32f(img, craft);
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

pub fn sharpen_sigma_raw(s: &DevelopSettings, px_per_long: f64, native_long: f64) -> f32 {
    craft_develop::local::sharpen_sigma_raw(&crate::bridge::to_craft_settings(s), px_per_long, native_long)
}

pub fn plane_sigmas(s: &DevelopSettings, px_per_long: f64, native_long: f64, q: Quality) -> PlaneSigmas {
    craft_develop::local::plane_sigmas(&crate::bridge::to_craft_settings(s), px_per_long, native_long, crate::bridge::to_craft_quality(q))
}

/// The spatial planes the per-pixel stage needs for `img` (white-balanced, before exposure),
/// reusing whatever `planes` already holds for it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    img: Arc<Rgb32f>,
    s: &DevelopSettings,
    frame: &Frame,
    px_per_long: f64,
    native_long: f64,
    q: Quality,
    planes: &mut Planes,
    mattes: Option<&masks::Mattes>,
) -> Prepared {
    let log_l = planes.log_l.get_or_insert_with(|| Arc::new(timed("log_l", || img.map(log_lum)))).clone();
    let PlaneSigmas {
        base: base_sigma,
        base_detail,
        clarity: clarity_sigma,
        texture: texture_sigma,
        sharpen: sharpen_sigma_px,
        dark: dark_sigma,
        chroma: chroma_sigma,
    } = plane_sigmas(s, px_per_long, native_long, q);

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
        || base_sigma.map(|sg| plane_at(sb, base_key(s, sg, base_detail), || timed("base", || tone_base(l, sg, base_detail, base_keeps_gaps(s))))),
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
    let masks = timed("masks", || masks::evaluate(&s.masks, frame, img.width, img.height, &img, &log_l, ev, mattes));
    Prepared { img, log_l, base, clarity_blur, texture_blur, sharpen_blur, dark, chroma_blur, air, masks, px_per_long }
}

/// The airlight of the whole output frame, estimated on a small render of it (`proxy_w` px wide).
pub(crate) fn frame_airlight(src: &Rgb32f, info: &SourceInfo, s: &DevelopSettings, frame: &Frame, proxy_w: usize, proxy_h: usize) -> f32 {
    let mut img = Rgb32f::clone(&frame_proxy(src, frame, proxy_w, proxy_h));
    white_balance(&mut img, info, s);
    let sigma = (0.02 * frame.px_per_long(proxy_w)).max(1.0) as f32;
    airlight(&gaussian(&img.map(dark_of), sigma))
}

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
