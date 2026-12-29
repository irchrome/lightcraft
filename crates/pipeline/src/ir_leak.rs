//! Research module (`IR-22`): pre-WB linear UV infrared-leakage measurement and gated subtraction.
//!
//! Enforces strict provenance and linear-RAW input checks before reporting or recommending any
//! IR-leak subtraction (`C' = max(0, C_uv - alpha * scale * C_ir850)`). Never runs on JPEGs,
//! preview-only RAWs, monochrome sensors, mismatched cameras/resolutions, missing exposure ratios,
//! or mismatched scenes.

use lightcraft_raster::Rgb32f;
use serde::{Deserialize, Serialize};

/// Metadata describing one capture submitted to [`measure_uv_ir_leak`].
#[derive(Clone, Debug, PartialEq)]
pub struct LeakFrameMeta {
    pub is_raw: bool,
    pub preview_only: bool,
    pub is_mono: bool,
    pub camera_make: String,
    pub camera_model: String,
    pub exposure_ev: Option<f64>,
}

/// Optional normalized ROI rectangles `[x0, y0, x1, y1]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeakRegions {
    pub neutral_rect: Option<[f64; 4]>,
    pub uv_target_rect: Option<[f64; 4]>,
    pub shadow_rect: Option<[f64; 4]>,
}

/// Full measurement and safety-gate decision for `IR-22`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UvIrLeakReport {
    pub calibrated: bool,
    pub correction_available: bool,
    pub recommended_enabled: bool,
    pub rejection_reason: Option<String>,
    pub uv_pre_wb_channel_means: [f32; 3],
    pub uv_channel_shares: [f32; 3],
    pub ir850_channel_ratios_to_b: Option<[f32; 3]>,
    pub exposure_scale_uv_over_ir: Option<f64>,
    pub scene_gradient_correlation: Option<f32>,
    pub leakage_fraction_by_channel: Option<[f32; 3]>,
    pub contamination_reduction_pct: Option<f32>,
    pub shadow_noise_growth_ratio: Option<f32>,
    pub useful_uv_signal_retained: Option<f32>,
    pub zero_clipped_fraction_delta: Option<f32>,
    pub neutral_balance_before: Option<[f32; 3]>,
    pub neutral_balance_after: Option<[f32; 3]>,
    pub alpha: f32,
}

fn rect_pixels(w: usize, h: usize, rect: Option<[f64; 4]>) -> (usize, usize, usize, usize) {
    match rect {
        Some([a, b, c, d]) => {
            let x0 = (a.min(c).clamp(0.0, 1.0) * w as f64).floor() as usize;
            let y0 = (b.min(d).clamp(0.0, 1.0) * h as f64).floor() as usize;
            let x1 = (a.max(c).clamp(0.0, 1.0) * w as f64).ceil() as usize;
            let y1 = (b.max(d).clamp(0.0, 1.0) * h as f64).ceil() as usize;
            (x0.min(w), y0.min(h), x1.min(w).max(x0.min(w)), y1.min(h).max(y0.min(h)))
        }
        None => (0, 0, w, h),
    }
}

fn mean_rgb(img: &Rgb32f, rect: Option<[f64; 4]>) -> [f32; 3] {
    let (x0, y0, x1, y1) = rect_pixels(img.width, img.height, rect);
    let mut sum = [0.0_f64; 3];
    let mut n = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.data[y * img.width + x];
            if p.iter().all(|v| v.is_finite()) {
                for c in 0..3 {
                    sum[c] += f64::from(p[c].max(0.0));
                }
                n += 1;
            }
        }
    }
    if n == 0 { [0.0; 3] } else { [(sum[0] / n as f64) as f32, (sum[1] / n as f64) as f32, (sum[2] / n as f64) as f32] }
}

fn std_luma(img: &Rgb32f, rect: Option<[f64; 4]>) -> f32 {
    let (x0, y0, x1, y1) = rect_pixels(img.width, img.height, rect);
    let mut sum = 0.0_f64;
    let mut sum2 = 0.0_f64;
    let mut n = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.data[y * img.width + x];
            let l = 0.25 * f64::from(p[0].max(0.0)) + 0.5 * f64::from(p[1].max(0.0)) + 0.25 * f64::from(p[2].max(0.0));
            sum += l;
            sum2 += l * l;
            n += 1;
        }
    }
    if n < 2 {
        return 0.0;
    }
    let m = sum / n as f64;
    (sum2 / n as f64 - m * m).max(0.0).sqrt() as f32
}

fn downsample_grad(img: &Rgb32f, side: usize) -> Vec<f32> {
    let gw = side.min(img.width).max(2);
    let gh = side.min(img.height).max(2);
    let mut luma = vec![0.0_f32; gw * gh];
    for gy in 0..gh {
        let sy = (gy * img.height / gh).min(img.height - 1);
        for gx in 0..gw {
            let sx = (gx * img.width / gw).min(img.width - 1);
            let p = img.data[sy * img.width + sx];
            let y = (0.25 * p[0].max(0.0) + 0.5 * p[1].max(0.0) + 0.25 * p[2].max(0.0)).max(0.0);
            luma[gy * gw + gx] = (y + 1e-4).ln();
        }
    }
    let mut mag = vec![0.0_f32; gw * gh];
    for gy in 1..gh - 1 {
        for gx in 1..gw - 1 {
            let dx = luma[gy * gw + gx + 1] - luma[gy * gw + gx - 1];
            let dy = luma[(gy + 1) * gw + gx] - luma[(gy - 1) * gw + gx];
            mag[gy * gw + gx] = (dx * dx + dy * dy).sqrt();
        }
    }
    mag
}

fn pearson_corr(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n < 4 {
        return 0.0;
    }
    let ma: f64 = a.iter().take(n).map(|&v| f64::from(v)).sum::<f64>() / n as f64;
    let mb: f64 = b.iter().take(n).map(|&v| f64::from(v)).sum::<f64>() / n as f64;
    let mut num = 0.0_f64;
    let mut da = 0.0_f64;
    let mut db = 0.0_f64;
    for i in 0..n {
        let xa = f64::from(a[i]) - ma;
        let xb = f64::from(b[i]) - mb;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    let denom = (da * db).sqrt();
    if denom <= 1e-12 { 0.0 } else { (num / denom) as f32 }
}

fn rejected(uv_means: [f32; 3], uv_shares: [f32; 3], alpha: f32, reason: String) -> UvIrLeakReport {
    UvIrLeakReport {
        calibrated: false,
        correction_available: false,
        recommended_enabled: false,
        rejection_reason: Some(reason),
        uv_pre_wb_channel_means: uv_means,
        uv_channel_shares: uv_shares,
        ir850_channel_ratios_to_b: None,
        exposure_scale_uv_over_ir: None,
        scene_gradient_correlation: None,
        leakage_fraction_by_channel: None,
        contamination_reduction_pct: None,
        shadow_noise_growth_ratio: None,
        useful_uv_signal_retained: None,
        zero_clipped_fraction_delta: None,
        neutral_balance_before: None,
        neutral_balance_after: None,
        alpha,
    }
}

/// Measure linear pre-WB IR leakage on a UV capture paired with an optional ~850 nm control frame.
pub fn measure_uv_ir_leak(
    uv_img: &Rgb32f,
    uv_meta: &LeakFrameMeta,
    ir_pair: Option<(&Rgb32f, &LeakFrameMeta)>,
    alpha: f32,
    manual_exposure_ratio: Option<f64>,
    regions: &LeakRegions,
) -> UvIrLeakReport {
    let alpha = if alpha.is_finite() { alpha.clamp(0.0, 2.0) } else { 1.0 };
    let uv_means = mean_rgb(uv_img, None);
    let total = (uv_means[0] + uv_means[1] + uv_means[2]).max(1e-9);
    let uv_shares = uv_means.map(|v| v / total);

    if !uv_meta.is_raw {
        return rejected(
            uv_means,
            uv_shares,
            alpha,
            "UV input is a rendered image/JPEG, not a linear RAW capture; IR-leak measurement refused.".into(),
        );
    }
    if uv_meta.preview_only {
        return rejected(uv_means, uv_shares, alpha, "UV input is preview-only (no linear RAW samples decoded); IR-leak measurement refused.".into());
    }
    if uv_meta.is_mono {
        return rejected(
            uv_means,
            uv_shares,
            alpha,
            "Monochrome sensor UV frame lacks R/G/B leakage separation; dedicated mono calibration required.".into(),
        );
    }

    let Some((ir_img, ir_meta)) = ir_pair else {
        return rejected(
            uv_means,
            uv_shares,
            alpha,
            "No ~850 nm same-scene control RAW supplied; IR-leak correction remains disabled until calibrated.".into(),
        );
    };

    if !ir_meta.is_raw || ir_meta.preview_only {
        return rejected(uv_means, uv_shares, alpha, "~850 nm control input is a JPEG or preview-only file; linear RAW required.".into());
    }
    if ir_meta.is_mono {
        return rejected(uv_means, uv_shares, alpha, "~850 nm control input is monochrome; colour CFA sensor ratios cannot be measured.".into());
    }
    if !uv_meta.camera_model.eq_ignore_ascii_case(&ir_meta.camera_model) || !uv_meta.camera_make.eq_ignore_ascii_case(&ir_meta.camera_make) {
        return rejected(
            uv_means,
            uv_shares,
            alpha,
            format!(
                "Camera mismatch: UV ({} {}) vs 850 nm control ({} {}).",
                uv_meta.camera_make, uv_meta.camera_model, ir_meta.camera_make, ir_meta.camera_model
            ),
        );
    }
    if uv_img.width != ir_img.width || uv_img.height != ir_img.height {
        return rejected(
            uv_means,
            uv_shares,
            alpha,
            format!("Sensor dimension mismatch: UV {}x{} vs 850 nm {}x{}.", uv_img.width, uv_img.height, ir_img.width, ir_img.height),
        );
    }

    let scale = match (manual_exposure_ratio, uv_meta.exposure_ev, ir_meta.exposure_ev) {
        (Some(r), _, _) if r.is_finite() && r > 0.0 => r,
        (_, Some(ev_uv), Some(ev_ir)) if ev_uv.is_finite() && ev_ir.is_finite() => 2f64.powf(ev_uv - ev_ir),
        _ => {
            return rejected(
                uv_means,
                uv_shares,
                alpha,
                "Missing exposure metadata on UV or 850 nm control frame; cannot scale IR subtraction safely.".into(),
            );
        }
    };

    let g_uv = downsample_grad(uv_img, 64);
    let g_ir = downsample_grad(ir_img, 64);
    let corr = pearson_corr(&g_uv, &g_ir);
    if corr < 0.55 {
        let mut r = rejected(
            uv_means,
            uv_shares,
            alpha,
            format!("Scene mismatch between UV and ~850 nm frames (gradient correlation {corr:.3} < 0.55); correction disabled."),
        );
        r.scene_gradient_correlation = Some(corr);
        r.exposure_scale_uv_over_ir = Some(scale);
        return r;
    }

    let ir_means = mean_rgb(ir_img, None);
    let ir_b = ir_means[2].max(1e-6);
    let ratios = [ir_means[0] / ir_b, ir_means[1] / ir_b, 1.0];

    let mut corr_img = Rgb32f::new(uv_img.width, uv_img.height);
    let mut clipped_before = 0usize;
    let mut clipped_after = 0usize;
    let total_px = uv_img.data.len().max(1);
    let mut leak_sum = [0.0_f64; 3];
    let mut uv_sum = [0.0_f64; 3];
    let mut sub_sum = [0.0_f64; 3];
    let sc = scale as f32;

    for i in 0..uv_img.data.len() {
        let u = uv_img.data[i];
        let ir = ir_img.data[i];
        let sub =
            [u[0].max(0.0) - alpha * sc * ir[0].max(0.0), u[1].max(0.0) - alpha * sc * ir[1].max(0.0), u[2].max(0.0) - alpha * sc * ir[2].max(0.0)];
        if u[0] <= 1e-6 && u[1] <= 1e-6 && u[2] <= 1e-6 {
            clipped_before += 1;
        }
        let clamped = sub.map(|v| v.max(0.0));
        if clamped[0] <= 1e-6 && clamped[1] <= 1e-6 && clamped[2] <= 1e-6 {
            clipped_after += 1;
        }
        corr_img.data[i] = clamped;
        for c in 0..3 {
            let uv_c = f64::from(u[c].max(0.0));
            let lk_c = (f64::from(alpha * sc * ir[c].max(0.0))).min(uv_c);
            uv_sum[c] += uv_c;
            leak_sum[c] += lk_c;
            sub_sum[c] += f64::from(clamped[c]);
        }
    }

    let leak_frac =
        [(leak_sum[0] / uv_sum[0].max(1e-9)) as f32, (leak_sum[1] / uv_sum[1].max(1e-9)) as f32, (leak_sum[2] / uv_sum[2].max(1e-9)) as f32];
    let total_leak = leak_sum[0] + leak_sum[1] + leak_sum[2];
    let total_uv = (uv_sum[0] + uv_sum[1] + uv_sum[2]).max(1e-9);
    let contam_drop_pct = (total_leak / total_uv * 100.0) as f32;

    let sh_before = std_luma(uv_img, regions.shadow_rect).max(1e-6);
    let sh_after = std_luma(&corr_img, regions.shadow_rect);
    let noise_growth = sh_after / sh_before;

    let target_before = mean_rgb(uv_img, regions.uv_target_rect);
    let target_after = mean_rgb(&corr_img, regions.uv_target_rect);
    // Measure retained useful UV signal on the blue (UV-carrier) channel rather than R+G+B,
    // otherwise strong IR-leak removal in R would falsely trip the retention safety gate.
    let tb = target_before[2].max(1e-9);
    let ta = target_after[2];
    let useful_retained = ta / tb;
    let zero_delta = (clipped_after as f32 - clipped_before as f32) / total_px as f32;

    let neu_before = mean_rgb(uv_img, regions.neutral_rect);
    let neu_after = mean_rgb(&corr_img, regions.neutral_rect);

    let mut gate_reason = None;
    let recommended = if useful_retained < 0.70 {
        gate_reason =
            Some(format!("Subtraction removes too much useful UV signal (retained {:.1}% < 70%); keep correction OFF.", useful_retained * 100.0));
        false
    } else if zero_delta > 0.05 {
        gate_reason = Some(format!("Subtraction crushes {:.1}% extra pixels to zero (> 5% limit); keep correction OFF.", zero_delta * 100.0));
        false
    } else if noise_growth > 2.5 {
        gate_reason = Some(format!("Shadow noise increased {noise_growth:.2}x (> 2.5x limit); keep correction OFF."));
        false
    } else {
        true
    };

    UvIrLeakReport {
        calibrated: true,
        correction_available: true,
        recommended_enabled: recommended,
        rejection_reason: gate_reason,
        uv_pre_wb_channel_means: uv_means,
        uv_channel_shares: uv_shares,
        ir850_channel_ratios_to_b: Some(ratios),
        exposure_scale_uv_over_ir: Some(scale),
        scene_gradient_correlation: Some(corr),
        leakage_fraction_by_channel: Some(leak_frac),
        contamination_reduction_pct: Some(contam_drop_pct),
        shadow_noise_growth_ratio: Some(noise_growth),
        useful_uv_signal_retained: Some(useful_retained),
        zero_clipped_fraction_delta: Some(zero_delta),
        neutral_balance_before: Some(neu_before),
        neutral_balance_after: Some(neu_after),
        alpha,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(is_raw: bool, model: &str, ev: Option<f64>) -> LeakFrameMeta {
        LeakFrameMeta { is_raw, preview_only: false, is_mono: false, camera_make: "Test".into(), camera_model: model.into(), exposure_ev: ev }
    }

    #[test]
    fn rejects_jpeg_mismatch_and_uncalibrated_pairs() {
        let img = Rgb32f::from_fn(32, 32, |x, y| [(x as f32) / 32.0, (y as f32) / 32.0, 0.5]);
        assert!(!measure_uv_ir_leak(&img, &meta(false, "Cam", Some(0.0)), None, 1.0, None, &LeakRegions::default()).correction_available);
        assert!(!measure_uv_ir_leak(&img, &meta(true, "Cam", Some(0.0)), None, 1.0, None, &LeakRegions::default()).correction_available);
        assert!(
            !measure_uv_ir_leak(
                &img,
                &meta(true, "CamA", Some(0.0)),
                Some((&img, &meta(true, "CamB", Some(0.0)))),
                1.0,
                None,
                &LeakRegions::default()
            )
            .correction_available
        );
        let flipped = Rgb32f::from_fn(32, 32, |x, y| {
            let v = if x < 16 { 0.8 } else { 0.1 };
            let _ = y;
            [v, v, v]
        });
        let checker = Rgb32f::from_fn(32, 32, |x, y| {
            let v = if y < 16 { 0.8 } else { 0.1 };
            let _ = x;
            [v, v, v]
        });
        assert!(
            !measure_uv_ir_leak(
                &flipped,
                &meta(true, "Cam", Some(0.0)),
                Some((&checker, &meta(true, "Cam", Some(0.0)))),
                1.0,
                None,
                &LeakRegions::default()
            )
            .correction_available
        );
    }

    #[test]
    fn measures_leak_and_disables_when_useful_signal_lost() {
        let ir = Rgb32f::from_fn(40, 40, |x, y| {
            let pat = 0.08 + 0.06 * ((x / 4 + y / 4) % 2) as f32;
            [pat * 1.4, pat * 1.1, pat * 0.9]
        });
        let uv_good = Rgb32f::from_fn(40, 40, |x, y| {
            let pat = 0.08 + 0.06 * ((x / 4 + y / 4) % 2) as f32;
            [pat * 1.4 + 0.02, pat * 1.1 + 0.15, pat * 0.9 + 0.45]
        });
        let ok = measure_uv_ir_leak(
            &uv_good,
            &meta(true, "Cam", Some(0.0)),
            Some((&ir, &meta(true, "Cam", Some(0.0)))),
            1.0,
            None,
            &LeakRegions::default(),
        );
        assert!(ok.calibrated && ok.recommended_enabled, "{ok:?}");
        assert!(ok.leakage_fraction_by_channel.unwrap()[0] > 0.7);

        let over =
            measure_uv_ir_leak(&ir, &meta(true, "Cam", Some(0.0)), Some((&ir, &meta(true, "Cam", Some(0.0)))), 1.5, None, &LeakRegions::default());
        assert!(over.calibrated && !over.recommended_enabled, "over-subtraction must turn recommendation off: {over:?}");
    }
}
