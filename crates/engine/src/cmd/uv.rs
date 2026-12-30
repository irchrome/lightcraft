//! Fork (`edition: "uv"`): ultraviolet photography commands (`UV-REFLECTED`, `UV-BG / BEE`,
//! `UV-FLUORESCENCE`). Kept in a dedicated module so `cmd.rs` only adds two lines.

use lightcraft_catalog::{PhotoId, Source};
use lightcraft_develop::{DevelopSettings, WbMode};
use lightcraft_pipeline::uv_mix::{UvPalette, active_uv_palette, apply_uv_palette};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_active, str_param};
use crate::ir_edition::{IrEdition, check_command_allowed};
use crate::{Result, Session, wb_sample};

#[cfg(not(target_arch = "wasm32"))]
fn validate_uv_calibration_path(trimmed: &str, label: &str, cmd_name: &str) -> Result<String> {
    let path = std::path::Path::new(trimmed);
    if !path.is_absolute() {
        return Err(bad(cmd_name, format!("{label} path must be an absolute path: `{trimmed}`")));
    }
    if path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(bad(cmd_name, format!("{label} path must not contain `..`: `{trimmed}`")));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| bad(cmd_name, format!("{label} RAW file not found: `{trimmed}`")))?;
    if !meta.is_file() {
        return Err(bad(cmd_name, format!("{label} path must be a regular file: `{trimmed}`")));
    }
    Ok(trimmed.to_owned())
}

const MAX_UV_FLAT_RULES: usize = 64;

/// Remembered UV flat-field RAW path matched to a camera × lens × aperture combination.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UvFlatRule {
    pub camera: String,
    pub lens: String,
    pub aperture_tenths: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub path: String,
}

fn aperture_tenths(aperture: Option<f32>) -> Option<u32> {
    aperture.filter(|a| a.is_finite() && *a > 0.0).map(|a| (a * 10.0).round() as u32)
}

fn dims_compatible(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0 == 0 || a.1 == 0 || b.0 == 0 || b.1 == 0 || a == b || (a.0, a.1) == (b.1, b.0)
}

/// Find the best remembered flat-field RAW rule matching photo `id`.
///
/// Ranks most-recent rules by exact `(camera, lens, aperture)`, then `(camera, lens)`, and
/// finally `camera` alone for adapted manual UV lenses with empty lens metadata.
pub fn matching_uv_flat(s: &Session, id: PhotoId) -> Option<&UvFlatRule> {
    let photo = s.catalog.photo(id)?;
    let camera = photo.meta.camera.trim();
    if camera.is_empty() {
        return None;
    }
    let lens = photo.meta.lens.trim();
    let ap = aperture_tenths(photo.meta.aperture);
    let own_path = match &photo.source {
        Source::File { path } => Some(path.as_str()),
        _ => None,
    };

    let mut best: Option<(u8, &UvFlatRule)> = None;
    for rule in s.media.uv_flat_rules.iter().rev() {
        let trimmed = rule.path.trim();
        if trimmed.is_empty() || own_path.is_some_and(|op| op == trimmed) {
            continue;
        }
        if !rule.camera.trim().eq_ignore_ascii_case(camera) {
            continue;
        }
        if !dims_compatible((rule.width, rule.height), (photo.width, photo.height)) {
            continue;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !std::path::Path::new(trimmed).is_file() {
            continue;
        }
        let rule_lens = rule.lens.trim();
        let tier = if !lens.is_empty() && rule_lens.eq_ignore_ascii_case(lens) && ap.is_some() && rule.aperture_tenths == ap {
            3u8
        } else if !lens.is_empty() && rule_lens.eq_ignore_ascii_case(lens) {
            2u8
        } else if lens.is_empty() && rule_lens.is_empty() {
            1u8
        } else {
            continue;
        };
        if best.is_none_or(|(bt, _)| tier > bt) {
            best = Some((tier, rule));
            if tier == 3 {
                break;
            }
        }
    }
    best.map(|(_, r)| r)
}

fn remember_uv_flat_rule(s: &mut Session, id: PhotoId, path: &str) {
    let Some(photo) = s.catalog.photo(id) else { return };
    let camera = photo.meta.camera.trim();
    if camera.is_empty() {
        return;
    }
    let lens = photo.meta.lens.trim();
    let ap = aperture_tenths(photo.meta.aperture);
    let rule = UvFlatRule {
        camera: camera.to_owned(),
        lens: lens.to_owned(),
        aperture_tenths: ap,
        width: photo.width,
        height: photo.height,
        path: path.to_owned(),
    };
    s.media
        .uv_flat_rules
        .retain(|r| !(r.camera.trim().eq_ignore_ascii_case(camera) && r.lens.trim().eq_ignore_ascii_case(lens) && r.aperture_tenths == ap));
    s.media.uv_flat_rules.push(rule);
    if s.media.uv_flat_rules.len() > MAX_UV_FLAT_RULES {
        let excess = s.media.uv_flat_rules.len() - MAX_UV_FLAT_RULES;
        s.media.uv_flat_rules.drain(0..excess);
    }
    let _ = s.save_prefs();
}

fn resolve_catalog_photo_path(s: &Session, active_id: PhotoId, pid: u64, label: &str, cmd_name: &str) -> Result<String> {
    if pid == active_id.0 {
        return Err(bad(cmd_name, format!("{label} photo must be different from the active photo")));
    }
    let photo = s.catalog.photo(PhotoId(pid)).ok_or_else(|| bad(cmd_name, format!("no catalog photo {pid}")))?;
    if photo.deleted {
        return Err(bad(cmd_name, format!("{label} photo {pid} is in Recently Deleted")));
    }
    let path = match &photo.source {
        Source::File { path } => path.trim(),
        _ => return Err(bad(cmd_name, format!("{label} photo {pid} is not backed by a file on disk"))),
    };
    if path.is_empty() {
        return Err(bad(cmd_name, format!("{label} photo {pid} has an empty file path")));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !std::path::Path::new(path).is_file() {
        return Err(bad(cmd_name, format!("{label} RAW file not found: `{path}`")));
    }
    Ok(path.to_owned())
}

fn resolve_neighbour_path(s: &mut Session, active_id: PhotoId, dir: &str, label: &str, cmd_name: &str) -> Result<String> {
    let step: isize = match dir {
        "previous" | "prev" => -1,
        "next" => 1,
        other => return Err(bad(cmd_name, format!("invalid neighbour direction `{other}` (expected previous or next)"))),
    };
    let (_, vis) = s.visible_shared();
    let pos = vis.iter().position(|p| *p == active_id).ok_or_else(|| bad(cmd_name, "active photo is not in the current view"))?;
    let mut i = pos as isize + step;
    while i >= 0 && (i as usize) < vis.len() {
        let cid = vis[i as usize];
        if let Some(photo) = s.catalog.photo(cid)
            && !photo.deleted
            && photo.kind == lightcraft_catalog::MediaKind::Raw
            && let Source::File { path } = &photo.source
        {
            let trimmed = path.trim();
            #[cfg(not(target_arch = "wasm32"))]
            let exists = !trimmed.is_empty() && std::path::Path::new(trimmed).is_file();
            #[cfg(target_arch = "wasm32")]
            let exists = !trimmed.is_empty();
            if exists {
                return Ok(trimmed.to_owned());
            }
        }
        i += step;
    }
    Err(bad(cmd_name, format!("no {dir} RAW photo available to use as {label}")))
}

fn active(s: &Session, c: &str) -> Result<lightcraft_catalog::PhotoId> {
    s.active().ok_or_else(|| bad(c, "no active photo"))
}

fn opt_f64(p: &Value, key: &str, c: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(Some).ok_or_else(|| bad(c, format!("invalid `{key}`"))),
    }
}

fn opt_bool(p: &Value, key: &str, c: &str) -> Result<Option<bool>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(bad(c, format!("invalid `{key}`"))),
    }
}

/// Emission white-balance presets for UV-Induced Visible Fluorescence (`UVIVF`), where PTFE cannot
/// be used because fluorescence emits new visible light rather than reflecting a neutral illuminant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UvFluorescencePreset {
    Daylight,
    HighK,
    Barrier2A,
}

impl UvFluorescencePreset {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "daylight" | "d65" => Some(Self::Daylight),
            "highK" | "highk" | "12000k" => Some(Self::HighK),
            "barrier2A" | "barrier2a" | "2a" | "warm" => Some(Self::Barrier2A),
            _ => None,
        }
    }

    fn temp_tint(self) -> (f64, f64) {
        match self {
            Self::Daylight => (5500.0, 0.0),
            Self::HighK => (12000.0, 0.0),
            Self::Barrier2A => (2600.0, 0.0),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Daylight => "UVIVF Daylight (5500 K)",
            Self::HighK => "UVIVF High-K (12000 K)",
            Self::Barrier2A => "UVIVF Barrier 2A (2600 K)",
        }
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "develop.uvWbPick",
            "UV PTFE White Balance Pick",
            [],
            None,
            "{x, y, size?} or {x0, y0, x1, y1} (normalized 0..1 marquee), {safeHighlights?: true} → {ir_temp, ir_tint, safeHighlights, clippedPct, warning?} — sets the wide UV white-balance anchor from PTFE / neutral target while automatically ignoring clipped pixels (>= 98%), zeroes only the fine trim (IR-08), and enables exposure-safe highlight normalization so unclipped UV clouds stay intact",
            has_active,
            |s, p| {
                const C: &str = "develop.uvWbPick";
                check_command_allowed(IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let safe_highlights = opt_bool(p, "safeHighlights", C)?.unwrap_or(true);
                let (src, info) = s.wb_source_now(id, true).map_err(|e| bad(C, e))?;
                let d0 = (*s.develop_of(id).unwrap_or_default()).clone();
                let positive = lightcraft_pipeline::negative::pixel_converter(&d0);

                let (sample, clipped_frac) = if let (Some(x0), Some(y0), Some(x1), Some(y1)) =
                    (opt_f64(p, "x0", C)?, opt_f64(p, "y0", C)?, opt_f64(p, "x1", C)?, opt_f64(p, "y1", C)?)
                {
                    let (mean, frac, _) = wb_sample::sample_rect_unclipped_with(&src, d0.orientation, [x0, y0, x1, y1], 0.98, positive);
                    (mean, frac)
                } else {
                    let x = opt_f64(p, "x", C)?.ok_or_else(|| bad(C, "missing `x` or marquee `{x0,y0,x1,y1}`"))?;
                    let y = opt_f64(p, "y", C)?.ok_or_else(|| bad(C, "missing `y` or marquee `{x0,y0,x1,y1}`"))?;
                    let size = match p.get("size") {
                        None | Some(Value::Null) => wb_sample::SIZE_DEFAULT,
                        Some(v) => v.as_u64().map(|n| n as usize).filter(|&n| wb_sample::valid_size(n)).ok_or_else(|| bad(C, "invalid `size`"))?,
                    };
                    let long = src.width.max(src.height).max(1) as f64;
                    let half = (wb_sample::actual_side(size, src.width.max(src.height)) as f64 / 2.0) / long;
                    let (mean, frac, _) =
                        wb_sample::sample_rect_unclipped_with(&src, d0.orientation, [x - half, y - half, x + half, y + half], 0.98, positive);
                    (mean, frac)
                };

                let target_sample = if d0.section_enabled("channelMixer") && !d0.channel_mixer.is_identity() {
                    let rows = d0.channel_mixer.rows().map(|r| r.map(|v| v.clamp(-200.0, 200.0) / 100.0));
                    lightcraft_color::Mat3(rows)
                        .inverse()
                        .map(|mi| mi.apply([1.0, 1.0, 1.0]))
                        .filter(|u| u.iter().all(|v| v.is_finite() && *v > 1e-6))
                        .map(|u| [sample[0] / u[0] as f32, sample[1] / u[1] as f32, sample[2] / u[2] as f32])
                        .unwrap_or(sample)
                } else {
                    sample
                };

                let (ir_temp, ir_tint) = lightcraft_pipeline::local::ir_wb_for_sample_with(&info, target_sample);
                let mut d = d0;
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                d.wb.mode = WbMode::Custom;
                d.wb.temp = info.as_shot_temp;
                d.wb.tint = info.as_shot_tint;
                d.wb.ir_temp = ir_temp;
                d.wb.ir_tint = ir_tint;
                d.wb.uv_trim_temp = 0.0;
                d.wb.uv_trim_tint = 0.0;
                d.wb.uv_safe_highlights = safe_highlights;
                if !d.section_enabled("color") {
                    d.set_section_enabled("color", true);
                }
                s.set_develop(id, d, "UV White Balance")?;

                let clipped_pct = (clipped_frac * 1000.0).round() / 10.0;
                let warning =
                    if clipped_frac > 0.80 { Some("Over 80% of the sampled PTFE area is clipped; try a darker reference spot.") } else { None };
                Ok(json!({
                    "ir_temp": ir_temp,
                    "ir_tint": ir_tint,
                    "uv_trim_temp": 0.0,
                    "uv_trim_tint": 0.0,
                    "safeHighlights": safe_highlights,
                    "clippedPct": clipped_pct,
                    "warning": warning,
                }))
            }
        ),
        cmd!(
            "develop.uvSafeHighlights",
            "UV Safe Highlights WB",
            [],
            None,
            "{on?: bool} → {safeHighlights: bool} — toggles exposure-safe max-gain UV white-balance normalization (attenuates strong R/B instead of boosting weak UV green above 1.0, preserving unclipped UV clouds)",
            has_active,
            |s, p| {
                const C: &str = "develop.uvSafeHighlights";
                check_command_allowed(IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                let next = opt_bool(p, "on", C)?.unwrap_or(!d.wb.uv_safe_highlights);
                d.wb.uv_safe_highlights = next;
                s.set_develop(id, d, "UV Safe Highlights")?;
                Ok(json!({"safeHighlights": next}))
            }
        ),
        cmd!(
            "develop.uvResetTrim",
            "Reset UV WB Trim",
            [],
            None,
            "{} → {uv_trim_temp: 0.0, uv_trim_tint: 0.0} — zeroes only the fine UV white-balance trim around the PTFE anchor without touching the base anchor, exposure, contrast, or palette (IR-08)",
            has_active,
            |s, _| {
                const C: &str = "develop.uvResetTrim";
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                d.wb.uv_trim_temp = 0.0;
                d.wb.uv_trim_tint = 0.0;
                s.set_develop(id, d, "Reset UV WB Trim")?;
                Ok(json!({"uv_trim_temp": 0.0, "uv_trim_tint": 0.0}))
            }
        ),
        cmd!(
            "develop.uvResetWbBase",
            "Reset UV WB Base",
            [],
            None,
            "{} → {mode: asShot} — resets the UV white-balance base anchor and fine trim back to As Shot without changing exposure, tone, or UV palette (IR-08)",
            has_active,
            |s, _| {
                const C: &str = "develop.uvResetWbBase";
                let id = active(s, C)?;
                let info = s.source_info(id);
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                d.wb.mode = WbMode::AsShot;
                d.wb.temp = info.as_shot_temp;
                d.wb.tint = info.as_shot_tint;
                d.wb.ir_temp = 0.0;
                d.wb.ir_tint = 0.0;
                d.wb.uv_trim_temp = 0.0;
                d.wb.uv_trim_tint = 0.0;
                d.wb.uv_safe_highlights = false;
                s.set_develop(id, d, "Reset UV WB Base")?;
                Ok(json!({"mode": "asShot", "ir_temp": 0.0, "ir_tint": 0.0}))
            }
        ),
        cmd!(
            "develop.uvPalette",
            "UV Colour Palette",
            [],
            None,
            "{palette: uvStandard | uvBGR | uvSoftBGR | uvBgLms | uvBgNoSwap | uvMonoRed | uvMonoGreen | uvMonoLuma, strength?: 0..100, preserveLuminance?: bool} → {palette, strength, preserveLuminance, darker, mixer} — applies a clean-room reflected-UV or single-shot UV+B+G (Bee/Bug -120°) sRGB palette with strength and exact Rec.2020 luminance preservation (IR-17) in one undo step",
            has_active,
            |s, p| {
                const C: &str = "develop.uvPalette";
                check_command_allowed(IrEdition::current(), C, p)?;
                let pid = str_param(p, "palette").ok_or_else(|| bad(C, "missing `palette`"))?;
                let palette = UvPalette::from_id(pid).ok_or_else(|| bad(C, format!("unknown UV palette `{pid}`")))?;
                let strength = opt_f64(p, "strength", C)?.unwrap_or(100.0).clamp(0.0, 100.0);
                let preserve_lum = opt_bool(p, "preserveLuminance", C)?.unwrap_or_else(|| palette.default_preserve_luminance());
                let id = active(s, C)?;
                let mut d: DevelopSettings = (*s.develop_of(id).unwrap_or_default()).clone();
                let darker = apply_uv_palette(&mut d, palette, strength, preserve_lum).map_err(|e| bad(C, e))?;
                if !d.section_enabled("channelMixer") {
                    d.set_section_enabled("channelMixer", true);
                }
                let mixer = d.channel_mixer;
                let active_p = active_uv_palette(&d);
                s.set_develop(id, d, palette.label())?;
                Ok(json!({
                    "palette": active_p.map_or(palette.id(), |(p, _, _)| p.id()),
                    "strength": active_p.map_or(100.0, |(_, st, _)| st),
                    "preserveLuminance": active_p.is_some_and(|(_, _, pl)| pl),
                    "darker": darker,
                    "mixer": mixer,
                }))
            }
        ),
        cmd!(
            "develop.uvFluorescencePreset",
            "UV Fluorescence WB Preset",
            [],
            None,
            "{preset: daylight | highK | barrier2A} → {preset, temp, tint, gamutProtected: true} — sets a UV-induced visible fluorescence (UVIVF) emission white balance (without PTFE) and enables ACES gamut protection for narrowband neon fluorescence",
            has_active,
            |s, p| {
                const C: &str = "develop.uvFluorescencePreset";
                check_command_allowed(IrEdition::current(), C, p)?;
                let pid = str_param(p, "preset").ok_or_else(|| bad(C, "missing `preset`"))?;
                let preset = UvFluorescencePreset::from_id(pid).ok_or_else(|| bad(C, format!("unknown UVIVF preset `{pid}`")))?;
                let (temp, tint) = preset.temp_tint();
                let id = active(s, C)?;
                let info = s.source_info(id);
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                d.wb.mode = WbMode::Custom;
                d.wb.temp = temp;
                d.wb.tint = tint;
                d.wb.ir_temp = 0.0;
                d.wb.ir_tint = 0.0;
                d.wb.uv_trim_temp = 0.0;
                d.wb.uv_trim_tint = 0.0;
                // Enables ACES gamut compression for narrowband fluorescence without altering Kelvin WB
                d.wb.uv_safe_highlights = true;
                if !d.section_enabled("color") {
                    d.set_section_enabled("color", true);
                }
                s.set_develop(id, d, preset.label())?;
                Ok(json!({
                    "preset": pid,
                    "temp": temp,
                    "tint": tint,
                    "gamutProtected": true,
                }))
            }
        ),
        cmd!(
            "develop.uvPreDemosaic",
            "UV Pre-Demosaic Calibration",
            [],
            None,
            "{flatFieldPath?: string|null, flatFieldPhotoId?: u64, flatFieldNeighbour?: \"previous\"|\"next\", autoMatchFlat?: bool, flatFieldStrength?: 0..100, flatColorOnly?: bool, pdafStrength?: 0..100, subtractPath?: string|null, subtractPhotoId?: u64, subtractNeighbour?: \"previous\"|\"next\", subtractWeight?: 0..2, reset?: bool} → {active, uvPre, matchedFlat?} — configures pre-demosaic linear RAW calibration: diffused PTFE flat-fielding (removing dichroic corners), PDAF horizontal line suppression, and Dark/Ambient/IR linear frame subtraction, remembering the flat-field per camera × lens × aperture",
            has_active,
            |s, p| {
                const C: &str = "develop.uvPreDemosaic";
                check_command_allowed(IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut new_flat_set: Option<String> = None;

                if opt_bool(p, "reset", C)?.unwrap_or(false) {
                    d.uv_pre = lightcraft_develop::UvPreDemosaic::default();
                } else {
                    if let Some(val) = p.get("flatFieldPath") {
                        match val {
                            Value::Null => d.uv_pre.flat_field_path = None,
                            Value::String(path) => {
                                let trimmed = path.trim();
                                if trimmed.is_empty() {
                                    d.uv_pre.flat_field_path = None;
                                } else {
                                    #[cfg(not(target_arch = "wasm32"))]
                                    let checked = validate_uv_calibration_path(trimmed, "flat-field", C)?;
                                    #[cfg(target_arch = "wasm32")]
                                    let checked = trimmed.to_owned();
                                    d.uv_pre.flat_field_path = Some(checked.clone());
                                    new_flat_set = Some(checked);
                                }
                            }
                            _ => return Err(bad(C, "`flatFieldPath` must be a string or null")),
                        }
                    }
                    if let Some(val) = p.get("flatFieldPhotoId").filter(|v| !v.is_null()) {
                        let pid = val.as_u64().ok_or_else(|| bad(C, "invalid `flatFieldPhotoId`"))?;
                        let path = resolve_catalog_photo_path(s, id, pid, "flat-field", C)?;
                        d.uv_pre.flat_field_path = Some(path.clone());
                        new_flat_set = Some(path);
                    }
                    if let Some(dir) = str_param(p, "flatFieldNeighbour") {
                        let path = resolve_neighbour_path(s, id, dir, "flat-field", C)?;
                        d.uv_pre.flat_field_path = Some(path.clone());
                        new_flat_set = Some(path);
                    }
                    if opt_bool(p, "autoMatchFlat", C)?.unwrap_or(false) {
                        let matched =
                            matching_uv_flat(s, id).ok_or_else(|| bad(C, "no remembered flat-field RAW matches this camera, lens, and aperture"))?;
                        d.uv_pre.flat_field_path = Some(matched.path.clone());
                    }
                    if let Some(v) = opt_f64(p, "flatFieldStrength", C)? {
                        d.uv_pre.flat_field_strength = v.clamp(0.0, 100.0);
                    }
                    if let Some(b) = opt_bool(p, "flatColorOnly", C)? {
                        d.uv_pre.flat_color_only = b;
                    }
                    if let Some(v) = opt_f64(p, "pdafStrength", C)? {
                        d.uv_pre.pdaf_strength = v.clamp(0.0, 100.0);
                    }
                    if let Some(val) = p.get("subtractPath") {
                        match val {
                            Value::Null => d.uv_pre.subtract_path = None,
                            Value::String(path) => {
                                let trimmed = path.trim();
                                if trimmed.is_empty() {
                                    d.uv_pre.subtract_path = None;
                                } else {
                                    #[cfg(not(target_arch = "wasm32"))]
                                    let checked = validate_uv_calibration_path(trimmed, "reference", C)?;
                                    #[cfg(target_arch = "wasm32")]
                                    let checked = trimmed.to_owned();
                                    d.uv_pre.subtract_path = Some(checked);
                                }
                            }
                            _ => return Err(bad(C, "`subtractPath` must be a string or null")),
                        }
                    }
                    if let Some(val) = p.get("subtractPhotoId").filter(|v| !v.is_null()) {
                        let pid = val.as_u64().ok_or_else(|| bad(C, "invalid `subtractPhotoId`"))?;
                        let path = resolve_catalog_photo_path(s, id, pid, "reference", C)?;
                        d.uv_pre.subtract_path = Some(path);
                    }
                    if let Some(dir) = str_param(p, "subtractNeighbour") {
                        let path = resolve_neighbour_path(s, id, dir, "reference", C)?;
                        d.uv_pre.subtract_path = Some(path);
                    }
                    if let Some(v) = opt_f64(p, "subtractWeight", C)? {
                        d.uv_pre.subtract_weight = v.clamp(0.0, 2.0);
                    }
                }

                let uv_pre = d.uv_pre.clone();
                let is_active = uv_pre.is_active();
                s.set_develop(id, d, "UV Pre-Demosaic")?;
                if let Some(path) = new_flat_set {
                    remember_uv_flat_rule(s, id, &path);
                }
                let matched_flat = matching_uv_flat(s, id).map(|r| r.path.clone());
                Ok(json!({
                    "active": is_active,
                    "uvPre": uv_pre,
                    "matchedFlat": matched_flat,
                }))
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    fn session_with_demo_photo() -> (Session, lightcraft_catalog::PhotoId) {
        let mut s = Session::with_demo();
        let id = s.catalog.photos().next().expect("demo photo").id;
        s.execute("library.select", &json!({"ids": [id.0]})).unwrap();
        (s, id)
    }

    fn with_uv<R>(f: impl FnOnce() -> R) -> R {
        crate::ir_edition::with_test_edition(crate::ir_edition::IrEdition::Uv, f)
    }

    #[test]
    fn uv_wb_dual_reset_preserves_exposure_and_palette() {
        with_uv(|| {
            let (mut s, id) = session_with_demo_photo();
            s.execute("develop.set", &json!({"values": {"light.exposure": -0.75, "wb.irTemp": -5.0, "wb.irTint": -80.0}})).unwrap();
            s.execute("develop.uvSafeHighlights", &json!({"on": true})).unwrap();
            s.execute("develop.uvPalette", &json!({"palette": "uvBGR"})).unwrap();
            s.execute("develop.set", &json!({"values": {"wb.uvTrimTemp": 12.0, "wb.uvTrimTint": -6.0}})).unwrap();

            // Reset Trim: keeps anchor (-5, -80), safeHighlights, exposure, and palette
            s.execute("develop.uvResetTrim", &json!({})).unwrap();
            let d = s.develop_of(id).unwrap();
            assert_eq!((d.wb.uv_trim_temp, d.wb.uv_trim_tint), (0.0, 0.0));
            assert_eq!((d.wb.ir_temp, d.wb.ir_tint), (-5.0, -80.0));
            assert!(d.wb.uv_safe_highlights);
            assert_eq!(d.light.exposure, -0.75);
            assert!(lightcraft_pipeline::uv_mix::active_uv_palette(&d).is_some());

            // Reset WB Base: clears anchor & safeHighlights, still keeps exposure and palette
            s.execute("develop.uvResetWbBase", &json!({})).unwrap();
            let d = s.develop_of(id).unwrap();
            assert_eq!((d.wb.ir_temp, d.wb.ir_tint), (0.0, 0.0));
            assert!(!d.wb.uv_safe_highlights);
            assert_eq!(d.light.exposure, -0.75);
            assert!(lightcraft_pipeline::uv_mix::active_uv_palette(&d).is_some());
        });
    }

    #[test]
    fn uv_wb_pick_marquee_and_fluorescence_preset_work() {
        with_uv(|| {
            let (mut s, id) = session_with_demo_photo();
            let r = s.execute("develop.uvWbPick", &json!({"x0": 0.2, "y0": 0.2, "x1": 0.4, "y1": 0.4})).unwrap();
            assert_eq!(r["safeHighlights"], true);
            let d = s.develop_of(id).unwrap();
            assert!(d.wb.uv_safe_highlights);
            assert_eq!((d.wb.uv_trim_temp, d.wb.uv_trim_tint), (0.0, 0.0));

            let rf = s.execute("develop.uvFluorescencePreset", &json!({"preset": "highK"})).unwrap();
            assert_eq!(rf["temp"], 12000.0);
            assert_eq!(rf["gamutProtected"], true);
            let df = s.develop_of(id).unwrap();
            assert_eq!(df.wb.temp, 12000.0);
            assert!(lightcraft_pipeline::ir_gamut::active(&df));
        });
    }

    #[test]
    fn uv_palette_bee_lms_and_mono_red_round_trip() {
        with_uv(|| {
            let (mut s, id) = session_with_demo_photo();
            let r = s.execute("develop.uvPalette", &json!({"palette": "uvBgLms", "strength": 85.0})).unwrap();
            assert_eq!(r["palette"], "uvBgLms");
            assert_eq!(r["preserveLuminance"], true);
            let d = s.develop_of(id).unwrap();
            assert_eq!(lightcraft_pipeline::uv_mix::active_uv_palette(&d), Some((lightcraft_pipeline::uv_mix::UvPalette::UvBgLms, 85.0, true)));

            let rm = s.execute("develop.uvPalette", &json!({"palette": "uvMonoRed"})).unwrap();
            assert_eq!(rm["palette"], "uvMonoRed");
            let dm = s.develop_of(id).unwrap();
            assert_eq!(lightcraft_pipeline::uv_mix::active_uv_palette(&dm), Some((lightcraft_pipeline::uv_mix::UvPalette::UvMonoRed, 100.0, false)));
        });
    }

    #[test]
    fn uv_predemosaic_command_validates_paths_sets_pdaf_and_resets() {
        with_uv(|| {
            let (mut s, id) = session_with_demo_photo();
            // Non-existent path and traversal path must be rejected cleanly.
            assert!(s.execute("develop.uvPreDemosaic", &json!({"flatFieldPath": "/no/such/uv_flat.nef"})).is_err());
            assert!(s.execute("develop.uvPreDemosaic", &json!({"flatFieldPath": "relative/uv_flat.nef"})).is_err());

            let r = s.execute("develop.uvPreDemosaic", &json!({"pdafStrength": 75.0, "flatColorOnly": true})).unwrap();
            assert_eq!(r["active"], true);
            let d = s.develop_of(id).unwrap();
            assert_eq!(d.uv_pre.pdaf_strength, 75.0);
            assert!(d.uv_pre.flat_color_only);
            assert!(d.uv_pre.is_active());

            let rr = s.execute("develop.uvPreDemosaic", &json!({"reset": true})).unwrap();
            assert_eq!(rr["active"], false);
            assert!(s.develop_of(id).unwrap().uv_pre.is_default());
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn uv_predemosaic_catalog_picker_neighbour_and_auto_match() {
        with_uv(|| {
            use lightcraft_catalog::{MediaKind, Op, Photo, Source};

            let dir = std::env::temp_dir().join(format!("lc-uv-flat-rules-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let flat_path = dir.join("ptfe_flat.dng");
            let sub_path = dir.join("dark_ref.dng");
            let sci1_path = dir.join("sci1.dng");
            let sci2_path = dir.join("sci2.dng");
            let other_path = dir.join("other.dng");
            for p in [&flat_path, &sub_path, &sci1_path, &sci2_path, &other_path] {
                std::fs::write(p, b"stub-raw").unwrap();
            }

            let mut s = Session::new();
            let add_raw = |s: &mut Session, path: &std::path::Path, name: &str, captured: &str, lens: &str, aperture: Option<f32>| {
                let id = s.catalog.alloc_photo_id();
                let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, "DNG", 6000, 4000, captured);
                p.kind = MediaKind::Raw;
                p.meta.camera = "Fujifilm GFX 50R".into();
                p.meta.lens = lens.into();
                p.meta.aperture = aperture;
                s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
                id
            };

            let flat_id = add_raw(&mut s, &flat_path, "ptfe_flat.dng", "2026-12-30T10:01:00", "UV-Nikkor 105mm", Some(8.0));
            let sci1_id = add_raw(&mut s, &sci1_path, "sci1.dng", "2026-12-30T10:02:00", "UV-Nikkor 105mm", Some(8.0));
            let sci2_id = add_raw(&mut s, &sci2_path, "sci2.dng", "2026-12-30T10:03:00", "UV-Nikkor 105mm", Some(8.0));
            let sub_id = add_raw(&mut s, &sub_path, "dark_ref.dng", "2026-12-30T10:04:00", "UV-Nikkor 105mm", Some(8.0));
            let other_id = add_raw(&mut s, &other_path, "other.dng", "2026-12-30T10:05:00", "Other Lens 50mm", Some(2.8));
            s.execute("library.sort", &json!({"key": "captureDate", "ascending": true})).unwrap();

            // Select sci1 and refuse self-reference.
            s.execute("library.select", &json!({"ids": [sci1_id.0]})).unwrap();
            assert!(s.execute("develop.uvPreDemosaic", &json!({"flatFieldPhotoId": sci1_id.0})).is_err());

            // Pick previous neighbour (ptfe_flat.dng) as flat-field and explicit photo as reference.
            let r1 = s.execute("develop.uvPreDemosaic", &json!({"flatFieldNeighbour": "previous", "subtractPhotoId": sub_id.0})).unwrap();
            assert_eq!(r1["active"], true);
            let d1 = s.develop_of(sci1_id).unwrap();
            assert_eq!(d1.uv_pre.flat_field_path.as_deref(), Some(flat_path.to_str().unwrap()));
            assert_eq!(d1.uv_pre.subtract_path.as_deref(), Some(sub_path.to_str().unwrap()));
            let _ = flat_id;

            // Matching lens+aperture photo sci2 receives the remembered flat in one call.
            s.execute("library.select", &json!({"ids": [sci2_id.0]})).unwrap();
            assert_eq!(super::matching_uv_flat(&s, sci2_id).map(|r| r.path.as_str()), Some(flat_path.to_str().unwrap()));
            let r2 = s.execute("develop.uvPreDemosaic", &json!({"autoMatchFlat": true})).unwrap();
            assert_eq!(r2["uvPre"]["flat_field_path"], flat_path.to_str().unwrap());

            // Different lens must not match the remembered rule.
            s.execute("library.select", &json!({"ids": [other_id.0]})).unwrap();
            assert!(super::matching_uv_flat(&s, other_id).is_none());
            assert!(s.execute("develop.uvPreDemosaic", &json!({"autoMatchFlat": true})).is_err());

            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
