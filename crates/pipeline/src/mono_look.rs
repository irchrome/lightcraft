//! Monochrome film look stages ported cleanly from `MONO-rebuild`:
//! - H&D characteristic curve LUT (`0.018 + 0.982 * (0.45 * x + 0.55 * smoothstep(S))`)
//! - Monochrome base display gamma curves (dcraw piecewise sRGB 2.222 + pure power gammas)
//! - Edge-preserving 3×3 trimmed-7 monochrome noise reduction
//! - Low-frequency 1/8-scale highlight halation / bloom
//! - Quick print toners (Sepia `[1.07, 0.74, 0.43]`, Warm Silver, Selenium, Platinum, Cyanotype)

use lightcraft_develop::{MonoFilm, MonoGamma, MonoToner};
use rayon::prelude::*;

pub const MONO_LUT_N: usize = 1024;

/// Precompute a 1025-entry LUT for the `MONO-rebuild` H&D characteristic curve:
/// `0.018 + 0.982 * (0.45 * x + 0.55 * (x^S / (x^S + (1 - x)^S)))`.
pub fn hd_curve_lut(s: f32) -> Box<[f32; MONO_LUT_N + 1]> {
    let s = s.max(1e-4) as f64;
    let mut lut = Box::new([0.0f32; MONO_LUT_N + 1]);
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f64 / MONO_LUT_N as f64;
        let xs = x.powf(s);
        let oms = (1.0 - x).powf(s);
        let t = if xs + oms > 1e-12 { xs / (xs + oms) } else { x };
        let curve = 0.018 + 0.982 * (0.45 * x + 0.55 * t);
        *slot = curve.clamp(0.0, 1.0) as f32;
    }
    lut
}

/// Precompute a 1025-entry LUT for a `MonoGamma` display transfer (`dcraw` piecewise curve).
pub fn gamma_lut(gamma: MonoGamma) -> Option<Box<[f32; MONO_LUT_N + 1]>> {
    let (gam_f, ts_f) = gamma.params()?;
    let gam = (gam_f as f64).max(1e-4);
    let ts = ts_f as f64;
    let mut lut = Box::new([0.0f32; MONO_LUT_N + 1]);

    if ts <= 0.0 || (gam - 1.0).abs() < 1e-6 {
        for (i, slot) in lut.iter_mut().enumerate() {
            let x = i as f64 / MONO_LUT_N as f64;
            *slot = x.powf(1.0 / gam).clamp(0.0, 1.0) as f32;
        }
        return Some(lut);
    }

    let mut lo = 1e-9f64;
    let mut hi = 1.0f64;
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if 1.0 + (gam - 1.0) * ts * mid < gam * ts * mid.powf(1.0 - 1.0 / gam) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let x0 = 0.5 * (lo + hi);
    let a = (gam - 1.0) * ts * x0;

    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f64 / MONO_LUT_N as f64;
        let y = if x <= x0 { ts * x } else { (1.0 + a) * x.max(1e-12).powf(1.0 / gam) - a };
        *slot = y.clamp(0.0, 1.0) as f32;
    }
    Some(lut)
}

#[inline]
pub fn eval_lut(lut: &[f32; MONO_LUT_N + 1], v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        return lut[0];
    }
    if v >= 1.0 {
        return lut[MONO_LUT_N] + (v - 1.0);
    }
    let pos = v * MONO_LUT_N as f32;
    let idx = (pos as usize).min(MONO_LUT_N - 1);
    let frac = pos - idx as f32;
    lut[idx] + (lut[idx + 1] - lut[idx]) * frac
}

#[inline]
pub fn apply_toner(e: [f32; 3], toner: MonoToner, amount_pct: f32) -> [f32; 3] {
    let amt = (amount_pct / 100.0).clamp(0.0, 1.0);
    if toner == MonoToner::None || amt <= 0.0 {
        return e;
    }
    let lum = (0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]).max(0.0);
    let w = toner.weights();
    let tinted = [lum * w[0], lum * w[1], lum * w[2]];
    [e[0] + (tinted[0] - e[0]) * amt, e[1] + (tinted[1] - e[1]) * amt, e[2] + (tinted[2] - e[2]) * amt]
}

/// V2.10 edge-preserving monochrome noise reduction (3×3 trimmed-7 mean, quadratic soft gate,
/// dark-region weighting `(1 - g)^1.5`).
pub fn apply_edge_preserving_nr(buf: &mut [[f32; 3]], w: usize, h: usize, strength_pct: f32) {
    let s = (strength_pct / 100.0).clamp(0.0, 1.0);
    if s <= 0.0 || w < 3 || h < 3 || buf.len() != w * h {
        return;
    }
    const EDGE_THRESHOLD: f32 = 0.035;
    const DARK_EXP: f32 = 1.5;

    let lum: Vec<f32> = buf.par_iter().map(|p| (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).clamp(0.0, 1.0)).collect();
    let mut out_lum = vec![0.0f32; w * h];
    out_lum.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(h - 1);
        for (x, dst) in row.iter_mut().enumerate() {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(w - 1);
            let g = lum[y * w + x];
            let nbs = [
                lum[ym * w + xm],
                lum[ym * w + x],
                lum[ym * w + xp],
                lum[y * w + xm],
                lum[y * w + xp],
                lum[yp * w + xm],
                lum[yp * w + x],
                lum[yp * w + xp],
            ];
            let mut sum = 0.0f32;
            let mut min_v = f32::MAX;
            let mut max_v = f32::MIN;
            for v in nbs {
                sum += v;
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
            let far = if (max_v - g).abs() >= (min_v - g).abs() { max_v } else { min_v };
            let trimmed7 = (sum - far) / 7.0;
            let edge = (trimmed7 - g).abs();
            let gate_base = (1.0 - edge / EDGE_THRESHOLD).clamp(0.0, 1.0);
            let gate = gate_base * gate_base;
            let dark_w = (1.0 - g).clamp(0.0, 1.0).powf(DARK_EXP);
            let w_eff = s * gate * dark_w;
            *dst = (g * (1.0 - w_eff) + trimmed7 * w_eff).clamp(0.0, 1.0);
        }
    });

    buf.par_iter_mut().zip(out_lum.par_iter()).for_each(|(p, &nl)| {
        let ol = (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).max(1e-6);
        let ratio = nl / ol;
        if ol <= 1e-4 {
            *p = [nl, nl, nl];
        } else {
            p[0] *= ratio;
            p[1] *= ratio;
            p[2] *= ratio;
        }
    });
}

/// Low-frequency 1/8-scale highlight halation / bloom ported from `MONO-rebuild`.
pub fn apply_halation(buf: &mut [[f32; 3]], w: usize, h: usize, threshold: f32, amount_pct: f32) {
    let amt = (amount_pct / 100.0).clamp(0.0, 2.0);
    if amt <= 0.0 || w == 0 || h == 0 || buf.len() != w * h {
        return;
    }
    let thresh = threshold.clamp(0.3, 0.99);
    let denom = (1.0 - thresh).max(1e-4);

    let scale = 8usize;
    let dw = (w / scale).max(1);
    let dh = (h / scale).max(1);
    let mut small = vec![0.0f32; dw * dh];

    if w >= scale && h >= scale {
        small.par_chunks_mut(dw).enumerate().for_each(|(sy, row)| {
            for (sx, dst) in row.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for dy in 0..scale {
                    let y = (sy * scale + dy).min(h - 1);
                    for dx in 0..scale {
                        let x = (sx * scale + dx).min(w - 1);
                        let p = buf[y * w + x];
                        let lum = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                        sum += ((lum - thresh) / denom).clamp(0.0, 1.0);
                    }
                }
                *dst = sum / (scale * scale) as f32;
            }
        });
    } else {
        for (i, p) in buf.iter().enumerate() {
            let lum = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
            if i < small.len() {
                small[i] = ((lum - thresh) / denom).clamp(0.0, 1.0);
            }
        }
    }

    let radius = (dw.min(dh) / 8).max(2);
    let sigma = (radius as f32 / 2.0).max(0.8);
    let mut ker = Vec::with_capacity(radius * 2 + 1);
    let mut ksum = 0.0f32;
    for i in -(radius as isize)..=(radius as isize) {
        let v = (-((i * i) as f32) / (2.0 * sigma * sigma)).exp();
        ker.push(v);
        ksum += v;
    }
    for v in &mut ker {
        *v /= ksum.max(1e-6);
    }

    let mut tmp = vec![0.0f32; dw * dh];
    tmp.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for (k_i, &kw) in ker.iter().enumerate() {
                let sx = (x as isize + k_i as isize - radius as isize).clamp(0, dw as isize - 1) as usize;
                acc += small[y * dw + sx] * kw;
            }
            *dst = acc;
        }
    });
    let mut blurred = vec![0.0f32; dw * dh];
    blurred.par_chunks_mut(dw).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            for (k_i, &kw) in ker.iter().enumerate() {
                let sy = (y as isize + k_i as isize - radius as isize).clamp(0, dh as isize - 1) as usize;
                acc += tmp[sy * dw + x] * kw;
            }
            *dst = acc;
        }
    });

    // Bilinear upscale and additive bloom
    buf.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = if h > 1 { (y as f32 / (h - 1) as f32) * (dh - 1) as f32 } else { 0.0 };
        let y0 = (fy.floor() as usize).min(dh - 1);
        let y1 = (y0 + 1).min(dh - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        for (x, dst) in row.iter_mut().enumerate() {
            let fx = if w > 1 { (x as f32 / (w - 1) as f32) * (dw - 1) as f32 } else { 0.0 };
            let x0 = (fx.floor() as usize).min(dw - 1);
            let x1 = (x0 + 1).min(dw - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let b00 = blurred[y0 * dw + x0];
            let b01 = blurred[y0 * dw + x1];
            let b10 = blurred[y1 * dw + x0];
            let b11 = blurred[y1 * dw + x1];
            let bloom = ((b00 * (1.0 - wx) + b01 * wx) * (1.0 - wy) + (b10 * (1.0 - wx) + b11 * wx) * wy) * amt;
            dst[0] = (dst[0] + bloom).clamp(0.0, 1.0);
            dst[1] = (dst[1] + bloom).clamp(0.0, 1.0);
            dst[2] = (dst[2] + bloom).clamp(0.0, 1.0);
        }
    });
}

/// Active monochrome film parameters extracted for [`crate::finish::FinishParams`].
#[derive(Clone, Debug)]
pub struct MonoFinish {
    pub gamma_lut: Option<Box<[f32; MONO_LUT_N + 1]>>,
    pub hd_lut: Option<Box<[f32; MONO_LUT_N + 1]>>,
    pub halation_amount: f32,
    pub halation_threshold: f32,
    pub nr_strength: f32,
    pub toner: MonoToner,
    pub toner_amount: f32,
}

impl MonoFinish {
    pub fn new(m: &MonoFilm) -> Option<Self> {
        if m.is_default() {
            return None;
        }
        let gamma_lut = gamma_lut(m.gamma);
        let hd_lut = (m.hd_curve_s > 0.0).then(|| hd_curve_lut(m.hd_curve_s as f32));
        Some(Self {
            gamma_lut,
            hd_lut,
            halation_amount: m.halation_amount as f32,
            halation_threshold: m.halation_threshold as f32,
            nr_strength: m.nr_strength as f32,
            toner: m.toner,
            toner_amount: m.toner_amount as f32,
        })
    }

    pub fn needs_spatial(&self) -> bool {
        self.halation_amount > 0.0 || self.nr_strength > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hd_curve_is_monotonic_and_keeps_base_fog() {
        let lut = hd_curve_lut(2.0);
        assert!((lut[0] - 0.018).abs() < 1e-4);
        assert!((lut[MONO_LUT_N] - 1.0).abs() < 1e-4);
        for w in lut.windows(2) {
            assert!(w[1] >= w[0]);
        }
    }

    #[test]
    fn halation_blooms_around_bright_spot_without_lifting_far_blacks() {
        let (w, h) = (64, 64);
        let mut buf = vec![[0.0f32; 3]; w * h];
        for y in 28..36 {
            for x in 28..36 {
                buf[y * w + x] = [1.0, 1.0, 1.0];
            }
        }
        apply_halation(&mut buf, w, h, 0.86, 50.0);
        // Near halo should brighten; far corner stays black
        assert!(buf[24 * w + 32][0] > 0.005);
        assert!(buf[0][0] < 1e-4);
    }

    #[test]
    fn edge_preserving_nr_smooths_flat_noise_but_keeps_step_edge() {
        let (w, h) = (16, 16);
        let mut buf = vec![[0.2f32; 3]; w * h];
        for y in 0..h {
            for x in 8..w {
                buf[y * w + x] = [0.8, 0.8, 0.8];
            }
        }
        buf[4 * w + 4] = [0.22, 0.22, 0.22]; // mild noise on dark side
        apply_edge_preserving_nr(&mut buf, w, h, 100.0);
        assert!(buf[4 * w + 4][0] < 0.22 && buf[4 * w + 4][0] > 0.20, "got {}", buf[4 * w + 4][0]);
        assert!((buf[4 * w + 7][0] - 0.2).abs() < 0.01);
        assert!((buf[4 * w + 8][0] - 0.8).abs() < 0.01);
    }

    #[test]
    fn sepia_toner_matches_expected_ratios() {
        let out = apply_toner([0.5, 0.5, 0.5], MonoToner::Sepia, 100.0);
        assert!((out[0] - 0.535).abs() < 1e-4);
        assert!((out[1] - 0.370).abs() < 1e-4);
        assert!((out[2] - 0.215).abs() < 1e-4);
    }
}
