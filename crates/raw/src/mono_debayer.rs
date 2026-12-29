//! Clean-room monochrome RAW development:
//! - 1:1 sensor luminance extraction without colour demosaicing (`MonoRaw`)
//! - 2×2 sub-grid phase diagnostics & equalization (`MonoEqualized`, global or 16×12 adaptive)
//! - 2×2 superpixel binning (`MonoSuperpixel`)
//! - Single-CFA-channel extraction (`MonoChannelR` / `G` / `B`)
//! - 8-neighbour monochrome hot & dead pixel suppression (independent of `cfa`)
//! - Optional 99th-percentile auto-metering

use serde::{Deserialize, Serialize};

use crate::hotpixel::HOT_PIXEL_MAX_SHARE;
use crate::{Cfa, RawImage, Rect, Result, Rgb32f};
use rayon::prelude::*;

/// Monochrome-capable sensor decode modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonoDebayerMode {
    #[default]
    MonoRaw,
    MonoEqualized,
    MonoSuperpixel,
    MonoChannelR,
    MonoChannelG,
    MonoChannelB,
}

/// Strategy for 2×2 sub-grid phase equalization on stripped CFA sensors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonoEqualizeMethod {
    Off,
    Global,
    #[default]
    Adaptive,
}

/// Parameters controlling [`develop_mono`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonoDecodeOptions {
    pub mode: MonoDebayerMode,
    pub equalize: MonoEqualizeMethod,
    /// Blend strength `0.0..=1.0`.
    pub equalize_strength: f32,
    /// Manual multiplicative gain per `(row%2, col%2)` phase (`p00, p01, p10, p11`).
    pub phase_gains: [f32; 4],
    pub hot_pixels: bool,
    pub dead_pixels: bool,
    pub auto_meter: bool,
    /// Optional preview target long-edge (enables fast block averaging after sensor processing).
    pub preview_max_edge: Option<usize>,
}

impl Default for MonoDecodeOptions {
    fn default() -> Self {
        Self {
            mode: MonoDebayerMode::MonoRaw,
            equalize: MonoEqualizeMethod::Adaptive,
            equalize_strength: 1.0,
            phase_gains: [1.0; 4],
            hot_pixels: true,
            dead_pixels: true,
            auto_meter: false,
            preview_max_edge: None,
        }
    }
}

/// Sensor diagnostics measured during [`develop_mono`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonoDiagnostics {
    pub native_mono: bool,
    #[serde(default)]
    pub already_equalized: bool,
    pub cfa_name: String,
    pub raw_phase_ratios: [f32; 4],
    pub applied_phase_gains: [f32; 4],
    pub residual_phase_ratios: [f32; 4],
    pub maze_before_pct: f32,
    pub maze_after_pct: f32,
    #[serde(default)]
    pub corner_maze_before_pct: f32,
    #[serde(default)]
    pub corner_maze_after_pct: f32,
    pub hot_pixels_fixed: usize,
    pub dead_pixels_fixed: usize,
    pub meter_gain: f32,
}

fn maze_percent(ratios: [f32; 4]) -> f32 {
    let mut min_v = f32::MAX;
    let mut max_v = f32::MIN;
    let mut sum = 0.0f32;
    for v in ratios {
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        sum += v;
    }
    let mean = (sum * 0.25).max(1e-6);
    ((max_v - min_v) / mean * 100.0).max(0.0)
}

/// Normalize the raw sensor's active area into a single-plane `f32` buffer (0..1 = black..white),
/// applying `OpcodeList1` and `OpcodeList2` when present.
fn normalize_mono_plane(raw: &RawImage) -> Result<(Vec<f32>, usize, usize)> {
    raw.validate()?;
    let n = raw.normalized()?;
    if n.cpp == 1 {
        return Ok((n.data, n.width, n.height));
    }
    // LinearRaw RGB (cpp == 3): collapse to CIE luminance so mono modes work uniformly.
    let mut mono = vec![0.0f32; n.width * n.height];
    for (dst, px) in mono.iter_mut().zip(n.data.chunks_exact(n.cpp)) {
        let y = 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
        *dst = if y.is_finite() { y } else { 0.0 };
    }
    Ok((mono, n.width, n.height))
}

#[inline]
fn median8(buf: &mut [f32; 8]) -> f32 {
    buf.sort_by(f32::total_cmp);
    0.5 * (buf[3] + buf[4])
}

#[inline]
fn neighbors8(plane: &[f32], w: usize, x: usize, y: usize) -> [f32; 8] {
    let xm1 = x - 1;
    let xp1 = x + 1;
    let ym1 = y - 1;
    let yp1 = y + 1;
    [
        plane[ym1 * w + xm1],
        plane[ym1 * w + x],
        plane[ym1 * w + xp1],
        plane[y * w + xm1],
        plane[y * w + xp1],
        plane[yp1 * w + xm1],
        plane[yp1 * w + x],
        plane[yp1 * w + xp1],
    ]
}

fn robust_mad_sigma(plane: &[f32], w: usize, h: usize) -> f32 {
    let mut diffs = Vec::with_capacity(((h / 5) + 1) * ((w / 5) + 1));
    let mut y = 2usize;
    while y + 2 < h {
        let mut x = 2usize;
        while x + 2 < w {
            let mut nbs = neighbors8(plane, w, x, y);
            let med = median8(&mut nbs);
            diffs.push((plane[y * w + x] - med).abs());
            x += 5;
        }
        y += 5;
    }
    if diffs.is_empty() {
        return 0.01;
    }
    diffs.sort_by(f32::total_cmp);
    let mad = diffs[diffs.len() / 2];
    (mad * 1.4826).clamp(0.002, 0.12)
}

/// 8-neighbour monochrome hot & dead pixel repair (independent of `cfa`).
/// Protects real bright stars / dark micro-features when >= 2 direct neighbours share the excursion.
fn suppress_mono_defects(plane: &mut [f32], w: usize, h: usize, fix_hot: bool, fix_dead: bool) -> (usize, usize) {
    if (!fix_hot && !fix_dead) || w < 8 || h < 8 {
        return (0, 0);
    }
    let sigma_base = robust_mad_sigma(plane, w, h);
    let k_hot = 5.5f32;
    let k_spot = 4.0f32;
    let max_fix = ((w * h) as f64 * HOT_PIXEL_MAX_SHARE) as usize;

    let row_fixes: Vec<Vec<(usize, f32, bool)>> = (2..h - 2)
        .into_par_iter()
        .map(|y| {
            let mut local = Vec::new();
            for x in 2..w - 2 {
                let idx = y * w + x;
                let v = plane[idx];
                let mut nbs = neighbors8(plane, w, x, y);
                let med = median8(&mut nbs);
                let min8 = nbs[0];
                let max8 = nbs[7];
                let sig = (sigma_base * (1.0 + 1.5 * med.max(0.0).sqrt())).max(0.0025);

                if fix_hot && v > max8 + k_hot * sig {
                    let mut lit = 0usize;
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = (x as isize + dx) as usize;
                            let ny = (y as isize + dy) as usize;
                            let mut nn = neighbors8(plane, w, nx, ny);
                            let nmed = median8(&mut nn);
                            if plane[ny * w + nx] > nmed + k_spot * sig {
                                lit += 1;
                            }
                        }
                    }
                    if lit < 2 {
                        local.push((idx, med, true));
                    }
                } else if fix_dead && v < min8 - k_hot * sig {
                    let mut dark = 0usize;
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = (x as isize + dx) as usize;
                            let ny = (y as isize + dy) as usize;
                            let mut nn = neighbors8(plane, w, nx, ny);
                            let nmed = median8(&mut nn);
                            if plane[ny * w + nx] < nmed - k_spot * sig {
                                dark += 1;
                            }
                        }
                    }
                    if dark < 2 {
                        local.push((idx, med, false));
                    }
                }
            }
            local
        })
        .collect();

    let total: usize = row_fixes.iter().map(Vec::len).sum();
    if total > max_fix {
        return (0, 0);
    }
    let mut hot_fixed = 0usize;
    let mut dead_fixed = 0usize;
    for row in row_fixes {
        for (idx, val, is_hot) in row {
            plane[idx] = val;
            if is_hot {
                hot_fixed += 1;
            } else {
                dead_fixed += 1;
            }
        }
    }
    (hot_fixed, dead_fixed)
}

fn compute_adaptive_floor(plane: &[f32], w: usize, h: usize) -> f32 {
    let step = (w.max(h) / 256).clamp(1, 16);
    let mut samples = Vec::with_capacity((w / step + 1) * (h / step + 1));
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let v = plane[y * w + x];
            if v.is_finite() && v > 0.0 {
                samples.push(v);
            }
            x += step;
        }
        y += step;
    }
    if samples.len() < 16 {
        return 0.015;
    }
    let idx = samples.len() / 2;
    let (_, p50, _) = samples.select_nth_unstable_by(idx, f32::total_cmp);
    (*p50 * 0.25).clamp(0.0015, 0.015)
}

#[inline]
fn is_smooth_quad(plane: &[f32], w: usize, y: usize, x: usize, min_floor: f32, rel_tol: f32) -> Option<[f32; 4]> {
    let r0 = y * w;
    let r1 = (y + 1) * w;
    let r2 = (y + 2) * w;
    let r3 = (y + 3) * w;
    let v = [plane[r0 + x], plane[r0 + x + 1], plane[r1 + x], plane[r1 + x + 1]];
    let min_q = v[0].min(v[1]).min(v[2]).min(v[3]);
    let max_q = v[0].max(v[1]).max(v[2]).max(v[3]);
    if min_q < min_floor || max_q > 0.92 || !min_q.is_finite() || !max_q.is_finite() {
        return None;
    }
    let tol = rel_tol * (v[0] + 0.03);
    let vr = [plane[r0 + x + 2], plane[r0 + x + 3], plane[r1 + x + 2], plane[r1 + x + 3]];
    let vd = [plane[r2 + x], plane[r2 + x + 1], plane[r3 + x], plane[r3 + x + 1]];
    for p in 0..4 {
        if (v[p] - vr[p]).abs() > tol || (v[p] - vd[p]).abs() > tol {
            return None;
        }
    }
    Some(v)
}

/// Measure mean 2×2 sub-grid phase ratios `(p00, p01, p10, p11)` normalized to average `1.0`.
fn measure_phase_ratios(plane: &[f32], w: usize, h: usize, min_floor: f32) -> [f32; 4] {
    if w < 6 || h < 6 {
        return [1.0; 4];
    }
    for rel_tol in [0.035f32, 0.12f32] {
        let mut sums = [0.0f64; 4];
        let mut count = 0u64;
        let step_y = if h > 1000 { 4 } else { 2 };
        let step_x = if w > 1000 { 4 } else { 2 };
        let mut y = 0usize;
        while y + 3 < h {
            let mut x = 0usize;
            while x + 3 < w {
                if let Some(v) = is_smooth_quad(plane, w, y, x, min_floor, rel_tol) {
                    for p in 0..4 {
                        sums[p] += v[p] as f64;
                    }
                    count += 1;
                }
                x += step_x;
            }
            y += step_y;
        }
        if count >= 128 || rel_tol > 0.1 {
            let total: f64 = sums.iter().sum();
            if count > 0 && total > 1e-6 {
                let avg = total / 4.0;
                return [(sums[0] / avg) as f32, (sums[1] / avg) as f32, (sums[2] / avg) as f32, (sums[3] / avg) as f32];
            }
        }
    }
    [1.0; 4]
}

fn measure_worst_tile_maze(plane: &[f32], w: usize, h: usize, min_floor: f32, fallback: f32) -> f32 {
    const TW: usize = 8;
    const TH: usize = 6;
    if w < 64 || h < 48 {
        return fallback;
    }
    let mut tile_sums = [[0.0f64; 4]; TW * TH];
    let mut tile_cnt = [0u64; TW * TH];
    let step_y = if h > 1000 { 4 } else { 2 };
    let step_x = if w > 1000 { 4 } else { 2 };
    let mut y = 0usize;
    while y + 3 < h {
        let ty = (y * TH / h).min(TH - 1);
        let mut x = 0usize;
        while x + 3 < w {
            if let Some(v) = is_smooth_quad(plane, w, y, x, min_floor, 0.035) {
                let tx = (x * TW / w).min(TW - 1);
                let idx = ty * TW + tx;
                for p in 0..4 {
                    tile_sums[idx][p] += v[p] as f64;
                }
                tile_cnt[idx] += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    let mut worst: Option<f32> = None;
    for idx in 0..TW * TH {
        if tile_cnt[idx] < 64 {
            continue;
        }
        let s = tile_sums[idx];
        let total: f64 = s.iter().sum();
        if total <= 1e-6 {
            continue;
        }
        let avg = total / 4.0;
        let ratios = [(s[0] / avg) as f32, (s[1] / avg) as f32, (s[2] / avg) as f32, (s[3] / avg) as f32];
        let m = maze_percent(ratios);
        worst = Some(worst.map_or(m, |prev| prev.max(m)));
    }
    worst.unwrap_or(fallback)
}

fn gains_from_ratios(ratios: [f32; 4], strength: f32) -> [f32; 4] {
    let s = strength.clamp(0.0, 1.0);
    ratios.map(|r| {
        let inv = if r > 1e-4 { (1.0 / r).clamp(0.75, 1.35) } else { 1.0 };
        1.0 + s * (inv - 1.0)
    })
}

const GRID_W: usize = 16;
const GRID_H: usize = 12;

fn solve_linear_7(a: &mut [[f64; 7]; 7], b: &mut [f64; 7]) -> Option<[f64; 7]> {
    for col in 0..7 {
        let mut piv = col;
        let mut best = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if best < 1e-12 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let diag = a[col][col];
        for r in (col + 1)..7 {
            let factor = a[r][col] / diag;
            a[r][col] = 0.0;
            for c in (col + 1)..7 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 7];
    for r in (0..7).rev() {
        let mut sum = b[r];
        for c in (r + 1)..7 {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
    }
    Some(x)
}

#[inline]
fn eval_quad_r4(c: &[f64; 7], x: f64, y: f64) -> f64 {
    let x2 = x * x;
    let y2 = y * y;
    let r2 = x2 + y2;
    c[0] + c[1] * x + c[2] * y + c[3] * x2 + c[4] * x * y + c[5] * y2 + c[6] * r2 * r2
}

type SmoothFitPoint = ([f64; 7], f64, [f64; 4]);

fn collect_smooth_tiles(
    plane: &[f32],
    w: usize,
    h: usize,
    global_ratios: [f32; 4],
    min_floor: f32,
) -> (Vec<[f32; 4]>, Vec<u64>, Vec<SmoothFitPoint>) {
    let mut tile_sums = vec![[0.0f64; 4]; GRID_W * GRID_H];
    let mut tile_cnt = vec![0u64; GRID_W * GRID_H];

    for rel_tol in [0.035f32, 0.12f32] {
        tile_sums.fill([0.0; 4]);
        tile_cnt.fill(0);
        let mut y = 0usize;
        while y + 3 < h {
            let ty = (y * GRID_H / h).min(GRID_H - 1);
            let mut x = 0usize;
            while x + 3 < w {
                if let Some(v) = is_smooth_quad(plane, w, y, x, min_floor, rel_tol) {
                    let tx = (x * GRID_W / w).min(GRID_W - 1);
                    let idx = ty * GRID_W + tx;
                    for p in 0..4 {
                        tile_sums[idx][p] += v[p] as f64;
                    }
                    tile_cnt[idx] += 1;
                }
                x += 2;
            }
            y += 2;
        }
        if tile_cnt.iter().filter(|&&c| c >= 64).count() >= 8 || rel_tol > 0.1 {
            break;
        }
    }

    let mut tile_rat = vec![global_ratios; GRID_W * GRID_H];
    let mut fit_points = Vec::with_capacity(GRID_W * GRID_H);
    for ty in 0..GRID_H {
        let yn = ((ty as f64 + 0.5) / GRID_H as f64) * 2.0 - 1.0;
        for tx in 0..GRID_W {
            let idx = ty * GRID_W + tx;
            let cnt = tile_cnt[idx];
            let s = tile_sums[idx];
            let total: f64 = s.iter().sum();
            if cnt < 16 || total <= 1e-6 {
                continue;
            }
            let avg = total / 4.0;
            let rat = [(s[0] / avg) as f32, (s[1] / avg) as f32, (s[2] / avg) as f32, (s[3] / avg) as f32];
            tile_rat[idx] = rat;
            if cnt >= 64 {
                let xn = ((tx as f64 + 0.5) / GRID_W as f64) * 2.0 - 1.0;
                let r2 = xn * xn + yn * yn;
                let feat = [1.0, xn, yn, xn * xn, xn * yn, yn * yn, r2 * r2];
                let wt = cnt as f64 / (cnt as f64 + 128.0);
                fit_points.push((feat, wt, [rat[0] as f64, rat[1] as f64, rat[2] as f64, rat[3] as f64]));
            }
        }
    }
    (tile_rat, tile_cnt, fit_points)
}

fn fit_phase_surfaces(global_ratios: [f32; 4], fit_points: &[SmoothFitPoint]) -> [[f64; 7]; 4] {
    let mut coeffs = [[0.0f64; 7]; 4];
    for p in 0..4 {
        coeffs[p][0] = global_ratios[p] as f64;
    }
    if fit_points.len() < 8 {
        return coeffs;
    }
    let ridge = [1e-6, 0.05, 0.05, 0.05, 0.05, 0.05, 0.1];
    let mut norm_a = [[0.0f64; 7]; 7];
    for i in 0..7 {
        norm_a[i][i] = ridge[i];
    }
    for (feat, wt, _) in fit_points {
        for i in 0..7 {
            let wfi = wt * feat[i];
            for j in i..7 {
                norm_a[i][j] += wfi * feat[j];
            }
        }
    }
    for i in 0..7 {
        for j in 0..i {
            norm_a[i][j] = norm_a[j][i];
        }
    }
    for p in 0..4 {
        let mut a_copy = norm_a;
        let mut b = [0.0f64; 7];
        let g0 = global_ratios[p] as f64;
        for (feat, wt, rat) in fit_points {
            let dy = wt * (rat[p] - g0);
            for i in 0..7 {
                b[i] += feat[i] * dy;
            }
        }
        if let Some(mut c) = solve_linear_7(&mut a_copy, &mut b) {
            c[0] += g0;
            coeffs[p] = c;
        }
    }
    coeffs
}

fn build_smoothed_residuals(tile_rat: &[[f32; 4]], tile_cnt: &[u64], coeffs: &[[f64; 7]; 4]) -> Vec<[f32; 4]> {
    let mut res_grid = vec![[1.0f32; 4]; GRID_W * GRID_H];
    for ty in 0..GRID_H {
        let yn = ((ty as f64 + 0.5) / GRID_H as f64) * 2.0 - 1.0;
        for tx in 0..GRID_W {
            let idx = ty * GRID_W + tx;
            let cnt = tile_cnt[idx];
            if cnt < 16 {
                continue;
            }
            let xn = ((tx as f64 + 0.5) / GRID_W as f64) * 2.0 - 1.0;
            let w_loc = cnt as f32 / (cnt as f32 + 512.0);
            for p in 0..4 {
                let pred = eval_quad_r4(&coeffs[p], xn, yn).max(0.5) as f32;
                let res_ratio = (tile_rat[idx][p] / pred).clamp(0.92, 1.08);
                res_grid[idx][p] = 1.0 + w_loc * (res_ratio - 1.0);
            }
        }
    }

    let mut tmp = vec![[1.0f32; 4]; GRID_W * GRID_H];
    for ty in 0..GRID_H {
        for tx in 0..GRID_W {
            let l = res_grid[ty * GRID_W + tx.saturating_sub(1)];
            let c = res_grid[ty * GRID_W + tx];
            let r = res_grid[ty * GRID_W + (tx + 1).min(GRID_W - 1)];
            for p in 0..4 {
                tmp[ty * GRID_W + tx][p] = 0.25 * l[p] + 0.5 * c[p] + 0.25 * r[p];
            }
        }
    }
    let mut smoothed = vec![[1.0f32; 4]; GRID_W * GRID_H];
    for ty in 0..GRID_H {
        for tx in 0..GRID_W {
            let u = tmp[ty.saturating_sub(1) * GRID_W + tx];
            let c = tmp[ty * GRID_W + tx];
            let d = tmp[(ty + 1).min(GRID_H - 1) * GRID_W + tx];
            for p in 0..4 {
                smoothed[ty * GRID_W + tx][p] = 0.25 * u[p] + 0.5 * c[p] + 0.25 * d[p];
            }
        }
    }
    smoothed
}

fn apply_adaptive_equalize(plane: &mut [f32], w: usize, h: usize, global_ratios: [f32; 4], min_floor: f32, strength: f32, manual: [f32; 4]) {
    let (tile_rat, tile_cnt, fit_points) = collect_smooth_tiles(plane, w, h, global_ratios, min_floor);
    let coeffs = fit_phase_surfaces(global_ratios, &fit_points);
    let smoothed_res = build_smoothed_residuals(&tile_rat, &tile_cnt, &coeffs);

    let s = strength.clamp(0.0, 1.0);
    plane.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) / h as f32) * GRID_H as f32 - 0.5;
        let y0 = (fy.floor() as isize).clamp(0, GRID_H as isize - 1) as usize;
        let y1 = (y0 + 1).min(GRID_H - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        let yn = ((y as f64 + 0.5) / h as f64) * 2.0 - 1.0;
        let p_row = (y & 1) << 1;

        for (x, px) in row.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) / w as f32) * GRID_W as f32 - 0.5;
            let x0 = (fx.floor() as isize).clamp(0, GRID_W as isize - 1) as usize;
            let x1 = (x0 + 1).min(GRID_W - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let xn = ((x as f64 + 0.5) / w as f64) * 2.0 - 1.0;
            let p = p_row | (x & 1);
            let r00 = smoothed_res[y0 * GRID_W + x0][p];
            let r01 = smoothed_res[y0 * GRID_W + x1][p];
            let r10 = smoothed_res[y1 * GRID_W + x0][p];
            let r11 = smoothed_res[y1 * GRID_W + x1][p];
            let res_interp = (r00 * (1.0 - wx) + r01 * wx) * (1.0 - wy) + (r10 * (1.0 - wx) + r11 * wx) * wy;
            let surface = eval_quad_r4(&coeffs[p], xn, yn) as f32;
            let pred = (surface * res_interp).clamp(0.7, 1.4);
            let inv = (1.0 / pred).clamp(0.75, 1.35);
            let gain = (1.0 + s * (inv - 1.0)) * manual[p];
            *px *= gain;
        }
    });
}

fn apply_global_gains(plane: &mut [f32], w: usize, gains: [f32; 4]) {
    plane.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let base = (y & 1) << 1;
        let g0 = gains[base];
        let g1 = gains[base | 1];
        for (x, px) in row.iter_mut().enumerate() {
            *px *= if (x & 1) == 0 { g0 } else { g1 };
        }
    });
}

/// Extract a single CFA channel (`target` in 0..=2) and bilinearly interpolate missing sites
/// from nearest same-channel neighbours without cross-channel contamination.
fn extract_single_channel(plane: &[f32], w: usize, h: usize, cfa: &Cfa, target: u8) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, dst) in row.iter_mut().enumerate() {
            if cfa.color_at(x, y) == target {
                *dst = plane[y * w + x];
                continue;
            }
            let mut sum = 0.0f32;
            let mut wsum = 0.0f32;
            for radius in [1isize, 2isize] {
                for dy in -radius..=radius {
                    let ny = y as isize + dy;
                    if ny < 0 || ny >= h as isize {
                        continue;
                    }
                    for dx in -radius..=radius {
                        if dx.abs() != radius && dy.abs() != radius {
                            continue;
                        }
                        let nx = x as isize + dx;
                        if nx < 0 || nx >= w as isize {
                            continue;
                        }
                        let (ux, uy) = (nx as usize, ny as usize);
                        if cfa.color_at(ux, uy) == target {
                            let wt = 1.0 / ((dx * dx + dy * dy) as f32);
                            sum += plane[uy * w + ux] * wt;
                            wsum += wt;
                        }
                    }
                }
                if wsum > 0.0 {
                    break;
                }
            }
            *dst = if wsum > 0.0 { sum / wsum } else { plane[y * w + x] };
        }
    });
    out
}

/// Sparse 99th-percentile auto-metering (targets 0.600 linear) inspired by `MONO-rebuild`.
fn compute_meter_gain(plane: &[f32], w: usize, h: usize) -> f32 {
    let step = (w.max(h) / 512).clamp(1, 8);
    let mut samples = Vec::with_capacity((w / step + 1) * (h / step + 1));
    let mut y = 0usize;
    while y < h {
        let mut x = 0usize;
        while x < w {
            let v = plane[y * w + x];
            if v.is_finite() && v > 0.0 {
                samples.push(v);
            }
            x += step;
        }
        y += step;
    }
    if samples.len() < 16 {
        return 1.0;
    }
    let idx = (samples.len() * 99 / 100).min(samples.len() - 1);
    let (_, p99, _) = samples.select_nth_unstable_by(idx, f32::total_cmp);
    if *p99 > 1e-4 { (0.600 / *p99).clamp(0.25, 8.0) } else { 1.0 }
}

/// Crop `plane` to `crop`, optionally block-average (`bin_k >= 2`), and pack into `[y, y, y]` [`Rgb32f`].
fn plane_to_rgb(plane: &[f32], w: usize, _h: usize, crop: Rect, bin_k: usize, gain: f32) -> Rgb32f {
    let k = bin_k.max(1);
    let ow = (crop.width / k).max(1);
    let oh = (crop.height / k).max(1);
    let mut out = Rgb32f::new(ow, oh);
    let inv = 1.0 / ((k * k) as f32);
    out.data.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
        if k == 1 {
            let sy = crop.y + oy;
            let src = &plane[sy * w + crop.x..sy * w + crop.x + ow];
            for (dst, &v) in row.iter_mut().zip(src) {
                let g = (v * gain).max(0.0);
                *dst = [g, g, g];
            }
        } else {
            for (ox, dst) in row.iter_mut().enumerate() {
                let sx0 = crop.x + ox * k;
                let sy0 = crop.y + oy * k;
                let mut sum = 0.0f32;
                for dy in 0..k {
                    let base = (sy0 + dy) * w + sx0;
                    for dx in 0..k {
                        sum += plane[base + dx];
                    }
                }
                let g = (sum * inv * gain).max(0.0);
                *dst = [g, g, g];
            }
        }
    });
    out
}

/// Develop a [`RawImage`] using one of the clean-room monochrome debayering modes.
///
/// Runs 8-neighbour defect cleanup, 2×2 phase diagnostics/equalization, optional 2×2 superpixel
/// binning or single-CFA-channel extraction, optional p99 metering, default crop, and pixel-aspect stretch.
pub fn develop_mono(raw: &RawImage, opts: &MonoDecodeOptions) -> Result<(Rgb32f, MonoDiagnostics)> {
    let native_mono = raw.cpp == 1 && raw.cfa.is_none();
    let cfa_name = raw.cfa.as_ref().map(|c| c.name()).unwrap_or_else(|| "None (Monochrome)".to_string());
    let (mut plane, w, h) = normalize_mono_plane(raw)?;

    let min_floor = compute_adaptive_floor(&plane, w, h);
    let raw_phase_ratios = measure_phase_ratios(&plane, w, h, min_floor);
    let maze_before_pct = maze_percent(raw_phase_ratios);
    let corner_maze_before_pct = measure_worst_tile_maze(&plane, w, h, min_floor, maze_before_pct);
    let already_equalized = native_mono || raw.cpp > 1 || (maze_before_pct < 0.12 && corner_maze_before_pct < 0.25);

    let manual = opts.phase_gains.map(|g| if g.is_finite() { g.clamp(0.5, 1.5) } else { 1.0 });
    let has_manual = manual.iter().any(|&g| (g - 1.0).abs() > 1e-4);
    let mut applied_phase_gains = manual;

    match opts.mode {
        MonoDebayerMode::MonoEqualized => {
            if already_equalized {
                if has_manual {
                    apply_global_gains(&mut plane, w, manual);
                }
            } else {
                let global_eq =
                    if opts.equalize == MonoEqualizeMethod::Off { [1.0; 4] } else { gains_from_ratios(raw_phase_ratios, opts.equalize_strength) };
                applied_phase_gains = [global_eq[0] * manual[0], global_eq[1] * manual[1], global_eq[2] * manual[2], global_eq[3] * manual[3]];
                match opts.equalize {
                    MonoEqualizeMethod::Adaptive if w >= 32 && h >= 24 => {
                        apply_adaptive_equalize(&mut plane, w, h, raw_phase_ratios, min_floor, opts.equalize_strength, manual);
                    }
                    _ => {
                        apply_global_gains(&mut plane, w, applied_phase_gains);
                    }
                }
            }
        }
        MonoDebayerMode::MonoRaw if has_manual => {
            apply_global_gains(&mut plane, w, manual);
        }
        _ => {}
    }

    // Defect cleanup runs AFTER 2x2 phase equalization so darker edge/corner photosites are not misclassified as dead pixels.
    let (hot_pixels_fixed, dead_pixels_fixed) = suppress_mono_defects(&mut plane, w, h, opts.hot_pixels, opts.dead_pixels);

    let (residual_phase_ratios, maze_after_pct, corner_maze_after_pct) =
        if (opts.mode == MonoDebayerMode::MonoEqualized && !already_equalized) || has_manual {
            let r = measure_phase_ratios(&plane, w, h, min_floor);
            let m = maze_percent(r);
            let cm = measure_worst_tile_maze(&plane, w, h, min_floor, m);
            (r, m, cm)
        } else if opts.mode == MonoDebayerMode::MonoSuperpixel {
            ([1.0; 4], 0.0, 0.0)
        } else {
            (raw_phase_ratios, maze_before_pct, corner_maze_before_pct)
        };

    let channel_plane = match opts.mode {
        MonoDebayerMode::MonoChannelR | MonoDebayerMode::MonoChannelG | MonoDebayerMode::MonoChannelB => {
            if let Some(cfa) = raw.cfa.as_ref() {
                let target = match opts.mode {
                    MonoDebayerMode::MonoChannelR => 0,
                    MonoDebayerMode::MonoChannelG => 1,
                    _ => 2,
                };
                let shifted = cfa.shifted(raw.active_area.x, raw.active_area.y);
                Some(extract_single_channel(&plane, w, h, &shifted, target))
            } else {
                None
            }
        }
        _ => None,
    };
    let active_plane = channel_plane.as_deref().unwrap_or(&plane);

    let meter_gain = if opts.auto_meter { compute_meter_gain(active_plane, w, h) } else { 1.0 };

    let crop = raw.develop_crop(w, h);
    let bin_k = match opts.mode {
        MonoDebayerMode::MonoSuperpixel => {
            let preview_k = opts.preview_max_edge.map(|m| (crop.width.max(crop.height) / m.max(1)).max(2)).unwrap_or(2);
            preview_k.max(2)
        }
        _ => opts.preview_max_edge.map(|m| (crop.width.max(crop.height) / m.max(1)).max(1)).unwrap_or(1).min(8),
    };
    let rgb = plane_to_rgb(active_plane, w, h, crop, bin_k, meter_gain);
    let rgb = raw.stretched(rgb);

    Ok((
        rgb,
        MonoDiagnostics {
            native_mono,
            already_equalized,
            cfa_name,
            raw_phase_ratios,
            applied_phase_gains,
            residual_phase_ratios,
            maze_before_pct,
            maze_after_pct,
            corner_maze_before_pct,
            corner_maze_after_pct,
            hot_pixels_fixed,
            dead_pixels_fixed,
            meter_gain,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlackLevel, ColorData, LensMetadata, Metadata, OpcodeLists, Orientation, RawData, RawFormat};

    fn make_raw(width: usize, height: usize, cfa: Option<Cfa>, data: Vec<u16>) -> RawImage {
        RawImage {
            format: RawFormat::Dng,
            width,
            height,
            cpp: 1,
            data: RawData::U16(data),
            cfa,
            bits: 14,
            black: BlackLevel::uniform(0.0),
            white: vec![10000.0],
            active_area: Rect::new(0, 0, width, height),
            crop: Rect::new(0, 0, width, height),
            orientation: Orientation::Normal,
            color: ColorData::default(),
            wb_multipliers: None,
            linearized: false,
            pixel_aspect: 1.0,
            opcodes: OpcodeLists::default(),
            metadata: Metadata::default(),
            lens_metadata: LensMetadata::default(),
        }
    }

    #[test]
    fn adaptive_surface_equalizes_radial_corner_cra_without_false_dead_pixels() {
        let (w, h) = (320, 240);
        let mut data = vec![0u16; w * h];
        for y in 0..h {
            let yn = ((y as f32 + 0.5) / h as f32) * 2.0 - 1.0;
            for x in 0..w {
                let xn = ((x as f32 + 0.5) / w as f32) * 2.0 - 1.0;
                let r2 = xn * xn + yn * yn;
                let gains = [0.985 + 0.032 * r2, 1.015, 1.015, 0.985 - 0.032 * r2];
                let p = ((y & 1) << 1) | (x & 1);
                data[y * w + x] = (5500.0 * gains[p]).round() as u16;
            }
        }
        let raw = make_raw(w, h, Some(Cfa::bayer("RGGB").unwrap()), data);
        let (_, global_diag) = develop_mono(
            &raw,
            &MonoDecodeOptions { mode: MonoDebayerMode::MonoEqualized, equalize: MonoEqualizeMethod::Global, ..Default::default() },
        )
        .unwrap();
        let (_, adaptive_diag) = develop_mono(
            &raw,
            &MonoDecodeOptions { mode: MonoDebayerMode::MonoEqualized, equalize: MonoEqualizeMethod::Adaptive, ..Default::default() },
        )
        .unwrap();
        assert!(global_diag.corner_maze_after_pct > 2.5, "global cannot fix radial corner shift: {}", global_diag.corner_maze_after_pct);
        assert!(adaptive_diag.corner_maze_after_pct < 0.35, "adaptive surface should flatten corners: {}", adaptive_diag.corner_maze_after_pct);
        assert_eq!(adaptive_diag.dead_pixels_fixed, 0, "equalized corner p11 must not trigger false dead pixels");
    }

    #[test]
    fn equalized_removes_2x2_phase_imbalance_global_and_adaptive() {
        let (w, h) = (96, 96);
        let gains = [1.02f32, 1.04, 0.99, 0.95];
        let mut data = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                let p = ((y & 1) << 1) | (x & 1);
                let base = 4000.0 + 1000.0 * (x as f32 / w as f32);
                data[y * w + x] = (base * gains[p]).round() as u16;
            }
        }
        let raw = make_raw(w, h, Some(Cfa::bayer("RGGB").unwrap()), data);
        for eq in [MonoEqualizeMethod::Global, MonoEqualizeMethod::Adaptive] {
            let (img, diag) =
                develop_mono(&raw, &MonoDecodeOptions { mode: MonoDebayerMode::MonoEqualized, equalize: eq, ..Default::default() }).unwrap();
            assert_eq!((img.width, img.height), (w, h));
            assert!(diag.maze_before_pct > 5.0, "expected >5% maze, got {}", diag.maze_before_pct);
            assert!(diag.maze_after_pct < 0.3, "{eq:?} residual maze too high: {}", diag.maze_after_pct);
        }
    }

    #[test]
    fn mono_hot_and_dead_pixels_fixed_while_star_preserved() {
        let (w, h) = (48, 48);
        let mut data = vec![3000u16; w * h];
        // Isolated hot pixel at (10, 10) and dead pixel at (20, 20)
        data[10 * w + 10] = 9800;
        data[20 * w + 20] = 50;
        // 2x2 bright star at (30..32, 30..32) must NOT be erased
        for y in 30..32 {
            for x in 30..32 {
                data[y * w + x] = 9500;
            }
        }
        let raw = make_raw(w, h, None, data);
        let (img, diag) = develop_mono(&raw, &MonoDecodeOptions::default()).unwrap();
        assert!(diag.native_mono);
        assert_eq!(diag.hot_pixels_fixed, 1);
        assert_eq!(diag.dead_pixels_fixed, 1);
        assert!((img.get(10, 10)[0] - 0.3).abs() < 0.01);
        assert!((img.get(20, 20)[0] - 0.3).abs() < 0.01);
        assert!(img.get(30, 30)[0] > 0.9);
    }

    #[test]
    fn superpixel_halves_dimensions_and_averages_2x2() {
        let (w, h) = (40, 30);
        let mut data = vec![0u16; w * h];
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = if (x + y) % 2 == 0 { 6000 } else { 2000 };
            }
        }
        let raw = make_raw(w, h, Some(Cfa::bayer("RGGB").unwrap()), data);
        let (img, diag) = develop_mono(
            &raw,
            &MonoDecodeOptions { mode: MonoDebayerMode::MonoSuperpixel, hot_pixels: false, dead_pixels: false, ..Default::default() },
        )
        .unwrap();
        assert_eq!((img.width, img.height), (20, 15));
        assert_eq!(diag.maze_after_pct, 0.0);
        assert!((img.get(5, 5)[0] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn single_channel_extracts_pure_bayer_channel() {
        let (w, h) = (32, 32);
        let mut data = vec![0u16; w * h];
        // RGGB: R=8000, G=4000, B=1000
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = match (y & 1, x & 1) {
                    (0, 0) => 8000,
                    (1, 1) => 1000,
                    _ => 4000,
                };
            }
        }
        let raw = make_raw(w, h, Some(Cfa::bayer("RGGB").unwrap()), data);
        let (r_img, _) = develop_mono(&raw, &MonoDecodeOptions { mode: MonoDebayerMode::MonoChannelR, ..Default::default() }).unwrap();
        let (b_img, _) = develop_mono(&raw, &MonoDecodeOptions { mode: MonoDebayerMode::MonoChannelB, ..Default::default() }).unwrap();
        assert!((r_img.get(10, 10)[0] - 0.8).abs() < 1e-3);
        assert!((r_img.get(11, 11)[0] - 0.8).abs() < 1e-3);
        assert!((b_img.get(10, 10)[0] - 0.1).abs() < 1e-3);
    }

    #[test]
    fn native_mono_and_already_flat_planes_skip_double_equalization() {
        let (w, h) = (96, 96);
        let data = vec![4200u16; w * h];
        // Native 1-channel monochrome (cfa: None)
        let native_raw = make_raw(w, h, None, data.clone());
        let (_, nd) = develop_mono(
            &native_raw,
            &MonoDecodeOptions { mode: MonoDebayerMode::MonoEqualized, equalize: MonoEqualizeMethod::Adaptive, ..Default::default() },
        )
        .unwrap();
        assert!(nd.native_mono);
        assert!(nd.already_equalized);
        assert_eq!(nd.applied_phase_gains, [1.0; 4]);
        assert_eq!(nd.maze_after_pct, nd.maze_before_pct);

        // Converted CFA sensor that is already equalized / flat
        let flat_cfa = make_raw(w, h, Some(Cfa::bayer("RGGB").unwrap()), data);
        let (_, fd) = develop_mono(
            &flat_cfa,
            &MonoDecodeOptions { mode: MonoDebayerMode::MonoEqualized, equalize: MonoEqualizeMethod::Adaptive, ..Default::default() },
        )
        .unwrap();
        assert!(!fd.native_mono);
        assert!(fd.already_equalized);
        assert_eq!(fd.applied_phase_gains, [1.0; 4]);
    }
}
