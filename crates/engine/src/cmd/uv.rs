//! Fork (`edition: "uv"`): ultraviolet photography commands (`UV-REFLECTED`, `UV-BG / BEE`,
//! `UV-FLUORESCENCE`). Kept in a dedicated module so `cmd.rs` only adds two lines.

use lightcraft_develop::{DevelopSettings, WbMode};
use lightcraft_pipeline::uv_mix::{UvPalette, active_uv_palette, apply_uv_palette};
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_active, str_param};
use crate::{Result, Session, wb_sample};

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
            "{flatFieldPath?: string|null, flatFieldStrength?: 0..100, flatColorOnly?: bool, pdafStrength?: 0..100, subtractPath?: string|null, subtractWeight?: 0..2, reset?: bool} → {active, uvPre} — configures pre-demosaic linear RAW calibration: diffused PTFE flat-fielding (removing dichroic corners), PDAF horizontal line suppression, and Dark/Ambient/IR linear frame subtraction",
            has_active,
            |s, p| {
                const C: &str = "develop.uvPreDemosaic";
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();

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
                                    if !std::path::Path::new(trimmed).is_file() {
                                        return Err(bad(C, format!("flat-field RAW file not found: `{trimmed}`")));
                                    }
                                    d.uv_pre.flat_field_path = Some(trimmed.to_owned());
                                }
                            }
                            _ => return Err(bad(C, "`flatFieldPath` must be a string or null")),
                        }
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
                                    if !std::path::Path::new(trimmed).is_file() {
                                        return Err(bad(C, format!("reference RAW file not found: `{trimmed}`")));
                                    }
                                    d.uv_pre.subtract_path = Some(trimmed.to_owned());
                                }
                            }
                            _ => return Err(bad(C, "`subtractPath` must be a string or null")),
                        }
                    }
                    if let Some(v) = opt_f64(p, "subtractWeight", C)? {
                        d.uv_pre.subtract_weight = v.clamp(0.0, 2.0);
                    }
                }

                let uv_pre = d.uv_pre.clone();
                let is_active = uv_pre.is_active();
                s.set_develop(id, d, "UV Pre-Demosaic")?;
                Ok(json!({
                    "active": is_active,
                    "uvPre": uv_pre,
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

    #[test]
    fn uv_wb_dual_reset_preserves_exposure_and_palette() {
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
    }

    #[test]
    fn uv_wb_pick_marquee_and_fluorescence_preset_work() {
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
    }

    #[test]
    fn uv_palette_bee_lms_and_mono_red_round_trip() {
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
    }

    #[test]
    fn uv_predemosaic_command_validates_paths_sets_pdaf_and_resets() {
        let (mut s, id) = session_with_demo_photo();
        // Non-existent path must be rejected cleanly.
        assert!(s.execute("develop.uvPreDemosaic", &json!({"flatFieldPath": "/no/such/uv_flat.nef"})).is_err());

        let r = s.execute("develop.uvPreDemosaic", &json!({"pdafStrength": 75.0, "flatColorOnly": true})).unwrap();
        assert_eq!(r["active"], true);
        let d = s.develop_of(id).unwrap();
        assert_eq!(d.uv_pre.pdaf_strength, 75.0);
        assert!(d.uv_pre.flat_color_only);
        assert!(d.uv_pre.is_active());

        let rr = s.execute("develop.uvPreDemosaic", &json!({"reset": true})).unwrap();
        assert_eq!(rr["active"], false);
        assert!(s.develop_of(id).unwrap().uv_pre.is_default());
    }
}
