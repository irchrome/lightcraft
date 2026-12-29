//! Research module (`IR-23`): `.cube` 3D LUT export specification, baking, and honest round-trip
//! `OKLab ΔE` equivalence audit.
//!
//! Exports ONLY global reproducible point colour/tone transforms applied on display-encoded sRGB
//! `[0, 1]` after white balance and base tone mapping. Spatial, local, stochastic, geometric, and
//! image-dependent operations are explicitly excluded and reported before saving.

use std::collections::BTreeMap;

use lightcraft_color::perceptual::oklab_from_2020;
use lightcraft_color::transfer::srgb_to_linear;
use lightcraft_color::{REC2020, SRGB};
use lightcraft_develop::{DevelopSettings, MonoGamma, MonoToner, Profile, Treatment};
use lightcraft_raster::{Rgb32f, Rgba8};
use serde::{Deserialize, Serialize};

use crate::imported::{ImportedProfiles, Registration};
use crate::lut::Lut3d;
use crate::{OutputDepth, RenderRequest, SourceInfo};

/// Pre-fixed equivalence tolerances in OKLab ΔE (`IR-23`, fixed before running comparisons).
pub const MEAN_DE_MAX: f64 = 0.005;
pub const P99_DE_MAX: f64 = 0.020;
pub const MAX_DE_MAX: f64 = 0.050;

/// Colour-space, curve, range, and pipeline placement contract for exported `.cube` tables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CubeExportSpec {
    pub grid_size: usize,
    pub input_space: String,
    pub input_transfer: String,
    pub output_space: String,
    pub output_transfer: String,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
    pub output_range: [f32; 2],
    pub application_point: String,
}

impl CubeExportSpec {
    pub fn srgb(grid_size: usize) -> Self {
        Self {
            grid_size: grid_size.clamp(17, 65),
            input_space: "sRGB".into(),
            input_transfer: "sRGB (IEC 61966-2-1)".into(),
            output_space: "sRGB".into(),
            output_transfer: "sRGB (IEC 61966-2-1)".into(),
            domain_min: [0.0, 0.0, 0.0],
            domain_max: [1.0, 1.0, 1.0],
            output_range: [0.0, 1.0],
            application_point: "display_encoded_srgb_post_wb_base_tone".into(),
        }
    }
}

/// OKLab ΔE summary for one tonal/chromatic zone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneDeltaStats {
    pub pixels: usize,
    pub mean_de: f64,
    pub p99_de: f64,
    pub max_de: f64,
}

/// Full result of [`audit_cube_equivalence`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CubeAuditReport {
    pub spec: CubeExportSpec,
    pub included_transforms: Vec<String>,
    pub active_excluded_operations: Vec<String>,
    pub always_excluded_categories: Vec<String>,
    pub thresholds: BTreeMap<String, f64>,
    pub overall: ZoneDeltaStats,
    pub shadows: ZoneDeltaStats,
    pub midtones: ZoneDeltaStats,
    pub neutral_highlights: ZoneDeltaStats,
    pub saturated_colors: ZoneDeltaStats,
    pub within_tolerance: bool,
    pub equivalence_claimed: bool,
    pub limitation_notice: String,
}

/// Architectural categories that a 3D LUT can never reproduce.
pub const ALWAYS_EXCLUDED_CATEGORIES: &[&str] = &[
    "RAW white balance camera matrices and HighlightClipMap recovery",
    "Local adjustments and AI/heuristic masks",
    "Spatial tone ops (Highlights, Shadows, Texture, Clarity, Dehaze)",
    "Noise reduction, sharpening, lens blur, halation, and film grain",
    "Spot removal, red-eye, vignette, optics, perspective geometry, and crop",
    "Image-dependent auto/HDR/negative inversion operators",
];

fn point_color_only(s: &DevelopSettings) -> DevelopSettings {
    let mut c = DevelopSettings { process: s.process, ..DevelopSettings::default() };
    c.profile = s.profile.clone();
    c.treatment = s.treatment;
    c.channel_mixer = s.channel_mixer;
    c.ir_mix = s.ir_mix.clone();
    c.ir_style = s.ir_style.clone();
    c.calibration = s.calibration;
    c.color = s.color;
    c.mixer = s.mixer;
    c.point_colors = s.point_colors.clone();
    c.bw_mix = s.bw_mix;
    c.grading = s.grading;
    c.curve = s.curve.clone();
    c.mono.hd_curve_s = s.mono.hd_curve_s;
    c.mono.gamma = s.mono.gamma;
    c.mono.toner = s.mono.toner;
    c.mono.toner_amount = s.mono.toner_amount;
    if !s.section_enabled("channelMixer") {
        c.set_section_enabled("channelMixer", false);
    }
    if !s.section_enabled("calibration") {
        c.set_section_enabled("calibration", false);
    }
    if !s.section_enabled("color") {
        c.set_section_enabled("color", false);
    }
    c
}

fn base_without_point_color(s: &DevelopSettings) -> DevelopSettings {
    let mut b = s.clone();
    b.profile = Profile::default();
    b.treatment = Treatment::Color;
    b.channel_mixer = Default::default();
    b.ir_mix = None;
    b.ir_style = None;
    b.calibration = Default::default();
    b.color = Default::default();
    b.mixer = Default::default();
    b.point_colors.clear();
    b.bw_mix = Default::default();
    b.grading = Default::default();
    b.curve = Default::default();
    b.mono.hd_curve_s = 0.0;
    b.mono.gamma = MonoGamma::default();
    b.mono.toner = MonoToner::None;
    b.mono.toner_amount = 0.0;
    b
}

/// Partition `s` into included reproducible global colour ops and active excluded ops.
pub fn classify_settings(s: &DevelopSettings) -> (Vec<String>, Vec<String>) {
    let def = DevelopSettings::default();
    let mut inc = Vec::new();
    let mut exc = Vec::new();

    if s.profile.id != def.profile.id || (s.profile.amount - def.profile.amount).abs() > 1e-6 {
        inc.push(format!("profile ({})", s.profile.id));
    }
    if s.section_enabled("channelMixer") && !s.channel_mixer.is_identity() {
        inc.push("channelMixer".into());
    }
    if let Some(st) = &s.ir_mix {
        inc.push(format!("irMix ({}, strength {:.0}%, preserveLuma={})", st.mix, st.strength, st.preserve_luminance));
    }
    if s.section_enabled("calibration") && s.calibration != def.calibration {
        inc.push("calibration".into());
    }
    if s.section_enabled("color") {
        if s.color != def.color {
            inc.push("color (vibrance/saturation)".into());
        }
        if s.mixer != def.mixer {
            inc.push("hslMixer".into());
        }
        if !s.point_colors.is_empty() {
            inc.push("pointColors".into());
        }
        if s.grading != def.grading {
            inc.push("colorGrading".into());
        }
        if s.treatment == Treatment::Bw {
            inc.push("treatment (B&W)".into());
        }
    }
    if s.curve != def.curve {
        inc.push("toneCurve".into());
    }
    if s.mono.hd_curve_s.abs() > 1e-6 || s.mono.gamma != MonoGamma::default() || (s.mono.toner != MonoToner::None && s.mono.toner_amount > 0.0) {
        inc.push("mono1dCurveOrToner".into());
    }

    if s.wb.mode != def.wb.mode || s.wb.ir_temp.abs() > 1e-6 || s.wb.ir_tint.abs() > 1e-6 {
        exc.push("whiteBalance (camera WB/HighlightClipMap)".into());
    }
    if s.light.exposure.abs() > 1e-6
        || s.light.contrast.abs() > 1e-6
        || s.light.highlights.abs() > 1e-6
        || s.light.shadows.abs() > 1e-6
        || s.light.whites.abs() > 1e-6
        || s.light.blacks.abs() > 1e-6
    {
        exc.push("light (exposure/tone/highlights/shadows)".into());
    }
    if s.effects != def.effects {
        exc.push("effects (texture/clarity/dehaze)".into());
    }
    if !s.masks.is_empty() {
        exc.push(format!("masks ({})", s.masks.len()));
    }
    if !s.spots.is_empty() {
        exc.push(format!("spots ({})", s.spots.len()));
    }
    if !s.red_eye.is_empty() {
        exc.push(format!("redEye ({})", s.red_eye.len()));
    }
    if s.detail != def.detail {
        exc.push("detail (sharpen/noiseReduction)".into());
    }
    if s.lens_blur != def.lens_blur {
        exc.push("lensBlur".into());
    }
    if s.grain != def.grain {
        exc.push("grain".into());
    }
    if s.mono.nr_strength > 0.0 || s.mono.halation_amount > 0.0 {
        exc.push("monoSpatial (nr/halation)".into());
    }
    if s.vignette != def.vignette {
        exc.push("vignette".into());
    }
    if s.optics != def.optics {
        exc.push("optics".into());
    }
    if s.geometry != def.geometry || s.crop != def.crop || s.orientation != def.orientation {
        exc.push("geometryOrCrop".into());
    }
    if s.hdr != def.hdr {
        exc.push("hdr".into());
    }
    if s.negative != def.negative {
        exc.push("negative".into());
    }

    (inc, exc)
}

/// Bake an `N³` sRGB `.cube` 3D LUT text from the global reproducible colour ops of `settings`.
pub fn bake_cube_text(settings: &DevelopSettings, info: &SourceInfo, grid_size: usize, title: &str) -> String {
    let spec = CubeExportSpec::srgb(grid_size);
    let n = spec.grid_size;
    let total = n * n * n;
    let to_2020 = SRGB.to_space(&REC2020);
    let mut img = Rgb32f::new(total, 1);

    // Adobe .cube ordering: red varies fastest, then green, then blue.
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let mut idx = 0usize;
    for bi in 0..n {
        let bs = bi as f32 / denom;
        let bl = srgb_to_linear(bs);
        for gi in 0..n {
            let gs = gi as f32 / denom;
            let gl = srgb_to_linear(gs);
            for ri in 0..n {
                let rs = ri as f32 / denom;
                let rl = srgb_to_linear(rs);
                let rec = to_2020.apply([f64::from(rl), f64::from(gl), f64::from(bl)]);
                img.data[idx] = [rec[0] as f32, rec[1] as f32, rec[2] as f32];
                idx += 1;
            }
        }
    }

    let c_only = point_color_only(settings);
    let neutral_info = SourceInfo { raw: false, as_shot_temp: 6500.0, as_shot_tint: 0.0, profiles: info.profiles.clone(), ..SourceInfo::default() };
    let req = RenderRequest { max_w: total, max_h: 1, depth: OutputDepth::U8, ..RenderRequest::exact(total, 1) };
    let rendered = crate::render(&img, &neutral_info, &c_only, &req);

    let (included, active_excluded) = classify_settings(settings);
    let mut out = String::with_capacity(total * 28 + 1024);
    out.push_str(&format!("# LightCraft IR 3D LUT ({title})\n"));
    out.push_str(&format!("# Input space: {} / {}\n", spec.input_space, spec.input_transfer));
    out.push_str(&format!("# Output space: {} / {}\n", spec.output_space, spec.output_transfer));
    out.push_str("# Domain: 0.0 0.0 0.0 to 1.0 1.0 1.0 | Output range: 0.0..1.0\n");
    out.push_str(&format!("# Application point: {}\n", spec.application_point));
    out.push_str(&format!("# Included global ops: {}\n", if included.is_empty() { "none (identity)".into() } else { included.join(", ") }));
    out.push_str(&format!(
        "# Active excluded ops on photo: {}\n",
        if active_excluded.is_empty() { "none".into() } else { active_excluded.join(", ") }
    ));
    out.push_str("# Always excluded: masks, local ops, NR, sharpening, grain, halation, vignette, geometry, crop, RAW WB matrices\n");
    out.push_str(&format!("TITLE \"{title}\"\n"));
    out.push_str(&format!("LUT_3D_SIZE {n}\n"));
    out.push_str("DOMAIN_MIN 0.0 0.0 0.0\n");
    out.push_str("DOMAIN_MAX 1.0 1.0 1.0\n");
    for px in &rendered.image.data {
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        out.push_str(&format!("{r:.6} {g:.6} {b:.6}\n"));
    }
    out
}

fn rgba8_to_oklab(px: [u8; 4]) -> [f64; 3] {
    let to_2020 = SRGB.to_space(&REC2020);
    let lin = [srgb_to_linear(f32::from(px[0]) / 255.0), srgb_to_linear(f32::from(px[1]) / 255.0), srgb_to_linear(f32::from(px[2]) / 255.0)];
    let rec = to_2020.apply(lin.map(f64::from));
    let lab = oklab_from_2020([rec[0] as f32, rec[1] as f32, rec[2] as f32]);
    lab.map(f64::from)
}

fn finish_zone(mut vals: Vec<f64>) -> ZoneDeltaStats {
    if vals.is_empty() {
        return ZoneDeltaStats::default();
    }
    vals.sort_by(f64::total_cmp);
    let n = vals.len();
    let mean = vals.iter().sum::<f64>() / n as f64;
    let p99_idx = ((n as f64 * 0.99).floor() as usize).min(n - 1);
    ZoneDeltaStats { pixels: n, mean_de: mean, p99_de: vals[p99_idx], max_de: vals[n - 1] }
}

fn compare_renders(direct: &Rgba8, reapplied: &Rgba8) -> (ZoneDeltaStats, ZoneDeltaStats, ZoneDeltaStats, ZoneDeltaStats, ZoneDeltaStats) {
    let n = direct.data.len().min(reapplied.data.len());
    let mut overall = Vec::with_capacity(n);
    let mut shadows = Vec::new();
    let mut midtones = Vec::new();
    let mut neu_hi = Vec::new();
    let mut sat = Vec::new();
    for i in 0..n {
        let la = rgba8_to_oklab(direct.data[i]);
        let lb = rgba8_to_oklab(reapplied.data[i]);
        let de = ((la[0] - lb[0]).powi(2) + (la[1] - lb[1]).powi(2) + (la[2] - lb[2]).powi(2)).sqrt();
        let chroma = (la[1] * la[1] + la[2] * la[2]).sqrt();
        overall.push(de);
        if la[0] < 0.35 {
            shadows.push(de);
        } else if la[0] <= 0.72 {
            midtones.push(de);
        } else if chroma < 0.04 {
            neu_hi.push(de);
        }
        if chroma >= 0.12 {
            sat.push(de);
        }
    }
    (finish_zone(overall), finish_zone(shadows), finish_zone(midtones), finish_zone(neu_hi), finish_zone(sat))
}

/// Bake `.cube` and audit direct render vs base render + re-applied `.cube` on `src`.
pub fn audit_cube_equivalence(
    src: &Rgb32f,
    info: &SourceInfo,
    settings: &DevelopSettings,
    grid_size: usize,
    max_edge: usize,
    title: &str,
) -> Result<(String, CubeAuditReport), String> {
    let spec = CubeExportSpec::srgb(grid_size);
    let cube_text = bake_cube_text(settings, info, spec.grid_size, title);
    let lut = Lut3d::parse_cube(&cube_text).map_err(|e| format!("failed to parse baked .cube: {e}"))?;

    let req = RenderRequest::fit(max_edge.max(64), max_edge.max(64));
    let direct = crate::render(src, info, settings, &req);

    let mut audit_profiles = ImportedProfiles::default();
    let audit_id = "lut:ir-export-audit";
    audit_profiles.set(audit_id, Registration { lut: Some(lut), ..Default::default() });
    let mut audit_info = info.clone();
    audit_info.profiles = audit_profiles;

    let mut reapplied_settings = base_without_point_color(settings);
    reapplied_settings.profile = Profile { id: audit_id.into(), amount: 100.0, ..Profile::default() };
    let reapplied = crate::render(src, &audit_info, &reapplied_settings, &req);

    let (overall, shadows, midtones, neutral_highlights, saturated_colors) = compare_renders(&direct.image, &reapplied.image);
    let (included_transforms, active_excluded_operations) = classify_settings(settings);

    let thresholds =
        BTreeMap::from([("meanDeMax".to_string(), MEAN_DE_MAX), ("p99DeMax".to_string(), P99_DE_MAX), ("maxDeMax".to_string(), MAX_DE_MAX)]);
    let numeric_ok = overall.mean_de <= MEAN_DE_MAX && overall.p99_de <= P99_DE_MAX && overall.max_de <= MAX_DE_MAX;
    let within_tolerance = numeric_ok && active_excluded_operations.is_empty();
    let limitation_notice = if within_tolerance {
        format!(
            "Baked {}^3 sRGB .cube matches direct render within OKLab tolerance (mean {:.4}, p99 {:.4}, max {:.4}).",
            spec.grid_size, overall.mean_de, overall.p99_de, overall.max_de
        )
    } else if !numeric_ok {
        format!(
            "Equivalence NOT guaranteed: round-trip OKLab ΔE (mean {:.4}, p99 {:.4}, max {:.4}) exceeds pre-fixed tolerance ({MEAN_DE_MAX:.3}/{P99_DE_MAX:.3}/{MAX_DE_MAX:.3}). Excluded ops active: {}.",
            overall.mean_de,
            overall.p99_de,
            overall.max_de,
            if active_excluded_operations.is_empty() { "none".into() } else { active_excluded_operations.join(", ") }
        )
    } else {
        format!(
            "Numeric point colour matches (mean {:.4}, p99 {:.4}, max {:.4}), but excluded non-LUT operations are active ({}); equivalence is NOT claimed.",
            overall.mean_de,
            overall.p99_de,
            overall.max_de,
            active_excluded_operations.join(", ")
        )
    };

    Ok((
        cube_text,
        CubeAuditReport {
            spec,
            included_transforms,
            active_excluded_operations,
            always_excluded_categories: ALWAYS_EXCLUDED_CATEGORIES.iter().map(|s| (*s).to_string()).collect(),
            thresholds,
            overall,
            shadows,
            midtones,
            neutral_highlights,
            saturated_colors,
            within_tolerance,
            equivalence_claimed: within_tolerance,
            limitation_notice,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::MixRow;

    #[test]
    fn cube_bake_and_audit_reports_header_and_limitations() {
        let grad = Rgb32f::from_fn(48, 48, |x, y| {
            let fx = x as f32 / 47.0;
            let fy = y as f32 / 47.0;
            [fx, fy, 1.0 - 0.5 * fx]
        });
        let mut s = DevelopSettings::default();
        s.channel_mixer.red = MixRow { red: 0.0, green: 0.0, blue: 100.0 };
        s.channel_mixer.blue = MixRow { red: 100.0, green: 0.0, blue: 0.0 };
        s.masks.clear();
        let (cube, rep) = audit_cube_equivalence(&grad, &SourceInfo::default(), &s, 17, 64, "IR-23 Test").unwrap();
        assert!(cube.contains("LUT_3D_SIZE 17"));
        assert!(cube.contains("Input space: sRGB / sRGB (IEC 61966-2-1)"));
        assert!(cube.contains("Application point: display_encoded_srgb_post_wb_base_tone"));
        assert!(rep.included_transforms.iter().any(|t| t == "channelMixer"));
        assert_eq!(rep.overall.pixels, 64 * 64);
        assert!(rep.overall.mean_de.is_finite());

        // Adding grain marks active excluded op and forbids claiming equivalence.
        s.grain.amount = 35.0;
        let (_, rep_grain) = audit_cube_equivalence(&grad, &SourceInfo::default(), &s, 17, 48, "IR-23 Grain").unwrap();
        assert!(!rep_grain.equivalence_claimed);
        assert!(rep_grain.active_excluded_operations.iter().any(|o| o.contains("grain")));
    }
}
