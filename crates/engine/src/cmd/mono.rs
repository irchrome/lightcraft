//! Monochrome camera debayering rules, sensor inspection, and mono film-look commands.

use lightcraft_develop::{DebayerMode, DebayerSettings, EqualizeMethod, MonoGamma, MonoToner};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_active, str_param};
use crate::{Result, Session};

/// Saved default debayer settings for a camera (matched by `serial` first if present, else `make + model`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CameraDebayerRule {
    pub make: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    pub debayer: DebayerSettings,
}

impl CameraDebayerRule {
    pub fn matches(&self, camera: &str, serial: &str) -> bool {
        if let Some(rule_serial) = self.serial.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if serial.trim().eq_ignore_ascii_case(rule_serial) {
                return true;
            }
            // A rule pinned to a specific serial never matches another body of the same model.
            return false;
        }
        let cam = camera.trim().to_ascii_lowercase();
        let model = self.model.trim().to_ascii_lowercase();
        let make = self.make.trim().to_ascii_lowercase();
        if model.is_empty() || cam.is_empty() {
            return false;
        }
        if cam == model {
            return true;
        }
        let full = if make.is_empty() { model.clone() } else { format!("{make} {model}") };
        cam == full || cam.contains(&model)
    }
}

fn active(s: &Session, c: &str) -> Result<lightcraft_catalog::PhotoId> {
    s.active().ok_or_else(|| bad(c, "no active photo"))
}

fn edit(s: &mut Session, c: &str, label: &str, f: impl FnOnce(&mut lightcraft_develop::DevelopSettings) -> Result<()>) -> Result<Value> {
    let id = active(s, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    f(&mut d)?;
    s.set_develop(id, d, label)?;
    Ok(json!({ "ok": true }))
}

fn forget_matching_sources(s: &mut Session, make: &str, model: &str, serial: Option<&str>) {
    let probe_rule = CameraDebayerRule {
        make: make.to_string(),
        model: model.to_string(),
        serial: serial.map(str::to_string),
        debayer: DebayerSettings::default(),
    };
    let ids: Vec<_> = s.catalog.photos().filter(|p| probe_rule.matches(&p.meta.camera, &p.meta.serial_number)).map(|p| p.id).collect();
    for id in ids {
        s.media.forget(id);
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "debayer.set",
            "Set Debayer Settings",
            [],
            None,
            "{mode?: auto|monoRaw|monoEqualized|monoSuperpixel|monoChannelR|monoChannelG|monoChannelB|colorAhd|colorBilinear, equalize?: off|global|adaptive, equalizeStrength?: 0..100, phaseGains?: [p00,p01,p10,p11], hotPixels?: bool, deadPixels?: bool, autoMeter?: bool}",
            has_active,
            |s, p| {
                const C: &str = "debayer.set";
                crate::ir_edition::check_command_allowed(crate::ir_edition::IrEdition::current(), C, p)?;
                edit(s, C, "Debayer", |d| {
                    if let Some(m) = str_param(p, "mode") {
                        d.debayer.mode = DebayerMode::parse(m).ok_or_else(|| bad(C, format!("unknown debayer mode `{m}`")))?;
                    }
                    if let Some(eq) = str_param(p, "equalize") {
                        d.debayer.equalize = EqualizeMethod::parse(eq).ok_or_else(|| bad(C, format!("unknown equalize `{eq}`")))?;
                    }
                    if let Some(v) = p.get("equalizeStrength").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.debayer.equalize_strength = v.clamp(0.0, 100.0);
                    }
                    if let Some(arr) = p.get("phaseGains").and_then(Value::as_array)
                        && arr.len() == 4
                    {
                        let g: Vec<f64> = arr.iter().filter_map(Value::as_f64).map(|v| if v.is_finite() { v.clamp(0.5, 1.5) } else { 1.0 }).collect();
                        if g.len() == 4 {
                            d.debayer.phase_gains.p00 = g[0];
                            d.debayer.phase_gains.p01 = g[1];
                            d.debayer.phase_gains.p10 = g[2];
                            d.debayer.phase_gains.p11 = g[3];
                        }
                    }
                    if let Some(b) = p.get("hotPixels").and_then(Value::as_bool) {
                        d.debayer.mono_hot_pixels = b;
                    }
                    if let Some(b) = p.get("deadPixels").and_then(Value::as_bool) {
                        d.debayer.mono_dead_pixels = b;
                    }
                    if let Some(b) = p.get("autoMeter").and_then(Value::as_bool) {
                        d.debayer.auto_meter = b;
                    }
                    Ok(())
                })
            }
        ),
        cmd!(
            "debayer.setCameraDefault",
            "Remember Debayer for Camera",
            [],
            None,
            "{serialOnly?: bool} — save the active photo's debayer settings as the default rule for this camera model (or serial)",
            has_active,
            |s, p| {
                const C: &str = "debayer.setCameraDefault";
                crate::ir_edition::check_command_allowed(crate::ir_edition::IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let photo = s.catalog.photo(id).ok_or_else(|| bad(C, "photo missing"))?;
                let camera = photo.meta.camera.trim().to_string();
                if camera.is_empty() {
                    return Err(bad(C, "photo has no camera model metadata"));
                }
                let serial_only = p.get("serialOnly").and_then(Value::as_bool).unwrap_or(false);
                let serial =
                    if serial_only && !photo.meta.serial_number.trim().is_empty() { Some(photo.meta.serial_number.trim().to_string()) } else { None };
                let mut debayer = photo.develop.debayer;
                if debayer.mode == DebayerMode::Auto {
                    let native_mono = s.source_info(id).mono_diagnostics.as_ref().is_some_and(|d| d.native_mono);
                    debayer.mode = if native_mono { DebayerMode::MonoRaw } else { DebayerMode::MonoEqualized };
                }
                let rule = CameraDebayerRule { make: String::new(), model: camera.clone(), serial: serial.clone(), debayer };
                s.media.camera_debayer_rules.retain(|r| !(r.model.eq_ignore_ascii_case(&camera) && r.serial == serial));
                s.media.camera_debayer_rules.push(rule.clone());
                forget_matching_sources(s, "", &camera, serial.as_deref());
                let _ = s.save_prefs();
                Ok(json!({ "rule": rule, "totalRules": s.media.camera_debayer_rules.len() }))
            }
        ),
        cmd!(
            "debayer.clearCameraDefault",
            "Clear Camera Debayer Rule",
            [],
            None,
            "{} — remove saved debayer default rule matching the active photo's camera",
            has_active,
            |s, _| {
                const C: &str = "debayer.clearCameraDefault";
                crate::ir_edition::check_command_allowed(crate::ir_edition::IrEdition::current(), C, &json!({}))?;
                let id = active(s, C)?;
                let photo = s.catalog.photo(id).ok_or_else(|| bad(C, "photo missing"))?;
                let camera = photo.meta.camera.clone();
                let serial = photo.meta.serial_number.clone();
                let before = s.media.camera_debayer_rules.len();
                s.media.camera_debayer_rules.retain(|r| !r.matches(&camera, &serial));
                let removed = before.saturating_sub(s.media.camera_debayer_rules.len());
                if removed > 0 {
                    forget_matching_sources(s, "", &camera, None);
                    let _ = s.save_prefs();
                }
                Ok(json!({ "removed": removed }))
            }
        ),
        cmd!(
            read "debayer.inspect",
            "Inspect Sensor Debayer & Phases",
            [],
            None,
            "{} → {camera, serial, sensorClass, bwirRecommended, effectiveDebayer, cameraRule, diagnostics}",
            has_active,
            |s, _| {
                const C: &str = "debayer.inspect";
                let id = active(s, C)?;
                let (is_raw, camera, serial, file_path, effective, rule) = {
                    let photo = s.catalog.photo(id).ok_or_else(|| bad(C, "photo missing"))?;
                    let file_path = match &photo.source {
                        lightcraft_catalog::Source::File { path } => Some(path.clone()),
                        _ => None,
                    };
                    (
                        photo.develops_raw(),
                        photo.meta.camera.clone(),
                        photo.meta.serial_number.clone(),
                        file_path,
                        s.media.effective_debayer(photo),
                        s.media.matching_debayer_rule(photo).cloned(),
                    )
                };
                let is_mono_mode = matches!(
                    effective.mode,
                    DebayerMode::MonoRaw
                        | DebayerMode::MonoEqualized
                        | DebayerMode::MonoSuperpixel
                        | DebayerMode::MonoChannelR
                        | DebayerMode::MonoChannelG
                        | DebayerMode::MonoChannelB
                );
                if is_raw && is_mono_mode && s.source_info(id).mono_diagnostics.is_none() {
                    let _ = s.source_now(id, crate::SourceLevel::Thumb);
                }
                let photo = s.catalog.photo(id).ok_or_else(|| bad(C, "photo missing"))?;
                let profile = s.media.camera_profile_of(photo);
                let lens = crate::media::chosen_lens(photo);
                let facts = s.media.source_facts(photo, s.source_info(id), profile.as_ref().map(|(id, _)| id.as_str()), lens.as_deref());
                let header_native_mono = if facts.mono_diagnostics.is_none() && is_raw {
                    file_path
                        .as_deref()
                        .and_then(|path| std::fs::read(path).ok())
                        .and_then(|bytes| lightcraft_raw::probe_info(&bytes).ok())
                        .map(|ri| (ri.cpp == 1 && ri.cfa.is_none(), ri.cfa.is_some()))
                } else {
                    None
                };
                let (sensor_class, bwir_recommended) = if !is_raw {
                    ("rendered", false)
                } else if facts.mono_diagnostics.as_ref().is_some_and(|d| d.native_mono) || header_native_mono.is_some_and(|(native, _)| native) {
                    ("nativeMono", false)
                } else if is_mono_mode || facts.mono_diagnostics.is_some() {
                    ("convertedCfaMono", false)
                } else {
                    ("colorCfa", true)
                };
                Ok(json!({
                    "camera": camera,
                    "serial": serial,
                    "sensorClass": sensor_class,
                    "bwirRecommended": bwir_recommended,
                    "effectiveDebayer": effective,
                    "cameraRule": rule,
                    "diagnostics": facts.mono_diagnostics,
                }))
            }
        ),
        cmd!(
            "mono.setFilm",
            "Set Mono Film Parameters",
            [],
            None,
            "{gamma?: default|srgb222|pure22|soft18|hard24|linear10|low15|high28, hdCurve?: 0..4, halationAmount?: 0..100, halationThreshold?: 0.5..0.99, nrStrength?: 0..100, toner?: none|sepia|warmSilver|selenium|platinum|cyanotype, tonerAmount?: 0..100}",
            has_active,
            |s, p| {
                const C: &str = "mono.setFilm";
                crate::ir_edition::check_command_allowed(crate::ir_edition::IrEdition::current(), C, p)?;
                edit(s, C, "Mono Film", |d| {
                    if !d.section_enabled("monoFilm") {
                        d.set_section_enabled("monoFilm", true);
                    }
                    if let Some(g) = str_param(p, "gamma") {
                        d.mono.gamma = MonoGamma::parse(g).ok_or_else(|| bad(C, format!("unknown gamma `{g}`")))?;
                    }
                    if let Some(v) = p.get("hdCurve").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.mono.hd_curve_s = v.clamp(0.0, 4.0);
                    }
                    if let Some(v) = p.get("halationAmount").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.mono.halation_amount = v.clamp(0.0, 100.0);
                    }
                    if let Some(v) = p.get("halationThreshold").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.mono.halation_threshold = v.clamp(0.5, 0.99);
                    }
                    if let Some(v) = p.get("nrStrength").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.mono.nr_strength = v.clamp(0.0, 100.0);
                    }
                    if let Some(t) = str_param(p, "toner") {
                        d.mono.toner = MonoToner::parse(t).ok_or_else(|| bad(C, format!("unknown toner `{t}`")))?;
                        if d.mono.toner != MonoToner::None && d.mono.toner_amount == 0.0 && p.get("tonerAmount").is_none() {
                            d.mono.toner_amount = 100.0;
                        }
                    }
                    if let Some(v) = p.get("tonerAmount").and_then(Value::as_f64).filter(|v| v.is_finite()) {
                        d.mono.toner_amount = v.clamp(0.0, 100.0);
                    }
                    Ok(())
                })
            }
        ),
        cmd!(
            "mono.applyLook",
            "Apply Mono Film Look",
            [],
            None,
            "{id: <mono-preset-id>, amount?: 0..200} — apply one of the 29 clean-room monochrome film presets while keeping debayer and IR channel mixer untouched",
            has_active,
            |s, p| {
                const C: &str = "mono.applyLook";
                crate::ir_edition::check_command_allowed(crate::ir_edition::IrEdition::current(), C, p)?;
                let look_id = str_param(p, "id").ok_or_else(|| bad(C, "missing `id`"))?;
                let spec = crate::mono_presets::find(look_id).ok_or_else(|| bad(C, format!("unknown mono look `{look_id}`")))?;
                let amount = p.get("amount").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(100.0).clamp(0.0, 200.0) / 100.0;
                let preset = spec.into_preset();
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if !d.section_enabled("monoFilm") {
                    d.set_section_enabled("monoFilm", true);
                }
                // Preserve existing debayer, channel_mixer, ir_mix, wb, profile; blend only the look keys.
                let mut next = lightcraft_develop::apply_partial(&d, &preset.settings, amount);
                next.ir_style = Some(lightcraft_develop::IrStyleState {
                    kind: lightcraft_develop::IrStyleKind::MonoLook,
                    id: spec.id.to_string(),
                    amount: (amount * 100.0).round(),
                });
                s.set_develop(id, next, spec.name)?;
                Ok(json!({ "id": spec.id, "name": spec.name }))
            }
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debayer_set_and_camera_rule_and_undo() {
        let mut s = Session::with_demo();
        let id = s.active().unwrap();
        s.execute("debayer.set", &json!({"mode": "monoEqualized", "equalize": "adaptive", "autoMeter": true})).unwrap();
        let d = s.develop_of(id).unwrap();
        assert_eq!(d.debayer.mode, DebayerMode::MonoEqualized);
        assert_eq!(d.debayer.equalize, EqualizeMethod::Adaptive);
        assert!(d.debayer.auto_meter);

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.develop_of(id).unwrap().debayer.mode, DebayerMode::Auto);

        s.execute("debayer.set", &json!({"mode": "monoEqualized"})).unwrap();
        let res = s.execute("debayer.setCameraDefault", &json!({})).unwrap();
        assert_eq!(res["totalRules"], 1);
        let photo = s.catalog.photo(id).unwrap();
        assert_eq!(s.media.effective_debayer(photo).mode, DebayerMode::MonoEqualized);

        s.execute("debayer.clearCameraDefault", &json!({})).unwrap();
        assert!(s.media.camera_debayer_rules.is_empty());
    }

    #[test]
    fn mono_apply_look_preserves_debayer_and_ir_channel_mixer() {
        let mut s = Session::with_demo();
        let id = s.active().unwrap();
        s.execute("debayer.set", &json!({"mode": "monoEqualized"})).unwrap();
        s.execute("develop.mixerIrMix", &json!({"mix": "monoRed"})).unwrap();
        let mixer_before = s.develop_of(id).unwrap().channel_mixer;

        s.execute("mono.applyLook", &json!({"id": "mono-silver-halide"})).unwrap();
        let d = s.develop_of(id).unwrap();
        assert_eq!(d.debayer.mode, DebayerMode::MonoEqualized);
        assert_eq!(d.channel_mixer, mixer_before);
        assert_eq!(d.treatment, lightcraft_develop::Treatment::Bw);
        assert!((d.mono.hd_curve_s - 2.0).abs() < 1e-6);
        assert!((d.mono.halation_amount - 35.0).abs() < 1e-6);
    }
}
