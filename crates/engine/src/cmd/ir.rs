//! Fork (irchrome/lightcraft, infrared) commands. Kept out of upstream's command files so that a
//! sync touches two lines of `cmd.rs` and nothing else.

use lightcraft_develop::ir_wb::{IR_WB_MAX, IrWbAxis, IrWbScalePreset, apply_fine_offset_to_slider, available_fine_range, fine_offset_from_slider};
use lightcraft_develop::{DebayerMode, DevelopSettings, Grain, IrStyleKind, Light, MonoFilm, Treatment, Vignette, WbMode, WhiteBalance};
use lightcraft_pipeline::ir_chrome::{
    IrChromeBase, IrChromeFinish, IrChromeStyle, active_chrome_base, active_chrome_look, active_chrome_style_with_amount,
    active_or_recorded_chrome_style, apply_chrome_look, apply_chrome_style, clear_chrome_finish, clear_chrome_style,
    compute_chrome_neutral_wb_with_image, find_extra_chrome_spec,
};
use lightcraft_pipeline::ir_superblue::{
    SuperBlueBase, SuperBlueFoliage, active_superblue_base, active_superblue_look, apply_superblue_look, clear_superblue_foliage,
};
use lightcraft_pipeline::ir_swap::{IrMix, active_hub_ir_mix, active_ir_mix, catalog, choose_hub_ir_mix, choose_ir_mix};
use lightcraft_pipeline::local::{active_channel_permutation, ir_wb_from_display, ir_wb_to_display};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, bool_or, cmd, has_active, str_param};
use crate::ir_edition::{IrEdition, check_command_allowed, detect_hidden_adjustments};
use crate::{EngineError, Result, Selection, Session};

const DEFAULT_FORK_VERSION: &str = "0.24.0-ir.1-beta.2";

fn ir_catalog_digest() -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for spec in &catalog::HUB_IR_MIXES {
        feed(spec.id.as_bytes());
        feed(&[0]);
        if let Some(m) = spec.ir_mix_id {
            feed(m.as_bytes());
        }
        feed(&[0]);
        feed(spec.family.as_bytes());
        feed(&[0]);
        for row in &spec.rows_unit {
            for &v in row {
                feed(&v.to_le_bytes());
            }
        }
    }
    format!("{h:016x}")
}

/// Non-invasive build, edition, pipeline, and recipe-catalog fingerprint (`IR-07`).
pub(crate) fn ir_build_info() -> Value {
    let fork_version = option_env!("LIGHTCRAFT_IR_VERSION").filter(|v| !v.is_empty()).unwrap_or(DEFAULT_FORK_VERSION);
    let edition = IrEdition::current();
    json!({
        "forkVersion": fork_version,
        "edition": edition.slug(),
        "processLatest": lightcraft_develop::ProcessVersion::LATEST.0,
        "irRenderCacheEpoch": crate::media::IR_RENDER_CACHE_EPOCH,
        "nikonHe": crate::HAS_NIKON_HE,
        "irMixCatalogCount": catalog::HUB_IR_MIXES.len(),
        "irMixCatalogDigest": ir_catalog_digest(),
        "monoPresetsCount": crate::mono_presets::MONO_PRESETS.len(),
        "chromeStylesCount": IrChromeStyle::ALL.len(),
        "superBlueBasesCount": SuperBlueBase::ALL.len(),
    })
}

fn mono_preset_matches_settings(d: &DevelopSettings) -> bool {
    if d.treatment != Treatment::Bw {
        return false;
    }
    let eq = |a: f64, b: f64| (a - b).abs() < 0.15;
    crate::mono_presets::MONO_PRESETS.iter().any(|s| {
        eq(d.light.exposure, (s.exposure * 0.02).clamp(-5.0, 5.0))
            && eq(d.light.contrast, (s.contrast * 1.15).clamp(-100.0, 100.0))
            && eq(d.light.highlights, -(s.highlights * 1.1).clamp(-100.0, 100.0))
            && eq(d.light.shadows, (s.shadows * 1.2).clamp(-100.0, 100.0))
            && eq(d.light.whites, (s.white_point * 2.2).clamp(-100.0, 100.0))
            && eq(d.light.blacks, -(s.black_point * 2.2).clamp(-100.0, 100.0))
            && eq(d.vignette.amount, -(s.vignette * 1.1).clamp(-100.0, 100.0))
            && eq(d.grain.amount, (s.grain * 1.1).clamp(0.0, 100.0))
            && eq(d.mono.nr_strength, s.nr_strength)
            && eq(d.mono.hd_curve_s, s.hd_curve_s)
            && eq(d.mono.halation_amount, s.halation_amount)
    })
}

fn wb_trim_report(d: &DevelopSettings) -> Value {
    let perm = active_channel_permutation(d);
    let anchor = d.wb.ir_anchor.unwrap_or([d.wb.ir_temp, d.wb.ir_tint]);
    let (anc_t, anc_ti) = ir_wb_to_display(anchor[0], anchor[1], perm);
    let (cur_t, cur_ti) = ir_wb_to_display(d.wb.ir_temp, d.wb.ir_tint, perm);
    let off_t = fine_offset_from_slider(anc_t, cur_t, IrWbAxis::Temp);
    let off_ti = fine_offset_from_slider(anc_ti, cur_ti, IrWbAxis::Tint);
    let range_obj = |preset: IrWbScalePreset| {
        let (t_lo, t_hi) = available_fine_range(anc_t, preset.window_temp(), IrWbAxis::Temp);
        let (ti_lo, ti_hi) = available_fine_range(anc_ti, preset.window_tint(), IrWbAxis::Tint);
        json!({"temp": [t_lo, t_hi], "tint": [ti_lo, ti_hi]})
    };
    json!({
        "mode": d.wb.mode,
        "irTemp": d.wb.ir_temp,
        "irTint": d.wb.ir_tint,
        "displayTemp": cur_t,
        "displayTint": cur_ti,
        "anchor": d.wb.ir_anchor,
        "effectiveAnchor": anchor,
        "displayAnchor": [anc_t, anc_ti],
        "tempOffset": off_t,
        "tintOffset": off_ti,
        "atLimit": d.wb.ir_temp.abs() >= IR_WB_MAX - 1e-6 || d.wb.ir_tint.abs() >= IR_WB_MAX - 1e-6,
        "available": {
            "aerochrome": range_obj(IrWbScalePreset::AerochromeFine),
            "aerochromeUltra": range_obj(IrWbScalePreset::AerochromeUltraFine),
            "superBlue": range_obj(IrWbScalePreset::SuperBlueFine),
            "falseColor": range_obj(IrWbScalePreset::FalseColorFine),
        },
    })
}

fn opt_finite(p: &Value, key: &str, cmd: &str) -> Result<Option<f64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be a finite number"))),
    }
}

fn active(s: &Session, c: &str) -> Result<lightcraft_catalog::PhotoId> {
    s.active().ok_or_else(|| bad(c, "no active photo"))
}

fn is_pure_mono_sensor(s: &Session, id: lightcraft_catalog::PhotoId) -> bool {
    let info = s.source_info(id);
    if info.is_mono_source {
        return true;
    }
    let Some(ph) = s.catalog.photo(id) else {
        return false;
    };
    if ph.develops_raw()
        && matches!(
            s.media.effective_debayer(ph).mode,
            DebayerMode::MonoRaw
                | DebayerMode::MonoEqualized
                | DebayerMode::MonoSuperpixel
                | DebayerMode::MonoChannelR
                | DebayerMode::MonoChannelG
                | DebayerMode::MonoChannelB
        )
    {
        return true;
    }
    if ph.kind == lightcraft_catalog::MediaKind::Raw
        && let lightcraft_catalog::Source::File { path } = &ph.source
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(ri) = lightcraft_raw::probe_info(&bytes)
        && ri.cpp == 1
        && ri.cfa.is_none()
    {
        return true;
    }
    false
}

fn guard_not_pure_mono(s: &Session, id: lightcraft_catalog::PhotoId, cmd: &str) -> Result<()> {
    if is_pure_mono_sensor(s, id) {
        return Err(EngineError::Disabled(
            cmd.into(),
            "Pure monochrome sensor RAW — open in LightCraft MONO. Colour channel swaps and colour IR presets do not apply.".into(),
        ));
    }
    Ok(())
}

fn norm_tag(tag: &str) -> String {
    tag.chars().filter(|ch| !matches!(ch, '-' | '_' | '‐' | '‑' | '–' | '—') && !ch.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// Tagging gate for automatic SuperBlue preset application (`IR-14`).
pub fn verify_superblue_tagging(s: &Session, id: lightcraft_catalog::PhotoId) -> Value {
    if is_pure_mono_sensor(s, id) {
        return json!({
            "status": "mismatched",
            "confirmed": false,
            "reason": "Pure monochrome sensor RAW cannot use SuperBlue auto setup; open in LightCraft MONO.",
            "matchedTags": [],
            "conflictingTags": [],
        });
    }
    let Some(ph) = s.catalog.photo(id) else {
        return json!({
            "status": "unconfirmed",
            "confirmed": false,
            "reason": "Photo not found in catalog.",
            "matchedTags": [],
            "conflictingTags": [],
        });
    };
    const SB_TAGS: &[&str] = &["superblue", "irsuperblue", "bg3"];
    const CONFLICT_TAGS: &[&str] =
        &["550nm", "590nm", "665nm", "720nm", "742nm", "760nm", "830nm", "850nm", "irchrome", "aerochrome", "80a", "irmono", "monodebayer"];
    let mut matched = Vec::new();
    let mut conflicts = Vec::new();
    for kw in &ph.meta.keywords {
        let n = norm_tag(kw);
        if SB_TAGS.iter().any(|t| n == *t) {
            matched.push(kw.clone());
        } else if CONFLICT_TAGS.iter().any(|t| n == *t) {
            conflicts.push(kw.clone());
        }
    }
    if !conflicts.is_empty() {
        json!({
            "status": "mismatched",
            "confirmed": false,
            "reason": format!("Conflicting filter tag(s): {}", conflicts.join(", ")),
            "matchedTags": matched,
            "conflictingTags": conflicts,
        })
    } else if !matched.is_empty() {
        json!({
            "status": "confirmed",
            "confirmed": true,
            "reason": Value::Null,
            "matchedTags": matched,
            "conflictingTags": [],
        })
    } else {
        json!({
            "status": "unconfirmed",
            "confirmed": false,
            "reason": "No confirmed SuperBlue/BG3 filter tag on this photo; automatic preset application is blocked.",
            "matchedTags": [],
            "conflictingTags": [],
        })
    }
}

fn channel_clip_to_json(cc: &lightcraft_pipeline::ChannelClipDiagnosis) -> Value {
    let channels = if cc.is_mono { json!({"mono": cc.channels[0]}) } else { json!({"r": cc.channels[0], "g": cc.channels[1], "b": cc.channels[2]}) };
    json!({
        "measuredOn": cc.measured_on,
        "measuredLabel": cc.measured_label(),
        "isMono": cc.is_mono,
        "channels": channels,
        "clippedChannels": cc.clipped_channels(0.001),
        "whiteLevels": cc.white_levels,
        "threshold": cc.threshold,
        "summary": cc.summary(),
    })
}

fn norm_cmp_path(path: &str) -> String {
    let p = std::path::Path::new(path);
    let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = canon.to_string_lossy().replace('\\', "/");
    if cfg!(windows) { s.to_ascii_lowercase() } else { s }
}

fn apply_mix_params_to(d: &mut DevelopSettings, p: &Value, cmd: &str) -> Result<bool> {
    let mut changed = false;
    if let Some(strength) = opt_finite(p, "strength", cmd)? {
        if !(0.0..=100.0).contains(&strength) {
            return Err(bad(cmd, format!("`strength` must be between 0 and 100, got {strength}")));
        }
        if let Some(st) = d.ir_mix.as_mut()
            && (st.strength - strength).abs() > 1e-9
        {
            st.strength = strength;
            changed = true;
        }
    }
    match p.get("preserveLuminance") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(b)) => {
            if let Some(st) = d.ir_mix.as_mut()
                && st.preserve_luminance != *b
            {
                st.preserve_luminance = *b;
                changed = true;
            }
        }
        Some(other) => return Err(bad(cmd, format!("`preserveLuminance` must be true or false, not {other}"))),
    }
    Ok(changed)
}

/// Fork (infrared): changing the camera profile invalidates any active IR swap, SuperBlue foliage,
/// IR Chrome finish, or channel-mixer neutral pick calibrated for the previous profile's colour matrices.
pub(crate) fn reset_swap_on_profile_change(d: &mut lightcraft_develop::DevelopSettings) {
    if active_superblue_base(d).is_some() {
        clear_superblue_foliage(d);
    }
    if active_chrome_base(d).is_some() {
        clear_chrome_finish(d);
    }
    d.channel_mixer = lightcraft_develop::ChannelMixer::default();
    d.ir_mix = None;
}

fn finish_mix(s: &mut Session, id: lightcraft_catalog::PhotoId, d: lightcraft_develop::DevelopSettings, darker: f64, label: &str) -> Result<Value> {
    let mut d = d;
    if !d.section_enabled("channelMixer") {
        d.set_section_enabled("channelMixer", true);
    }
    let on = active_ir_mix(&d).map(IrMix::id).or_else(|| active_hub_ir_mix(&d).map(|spec| spec.ir_mix_id.unwrap_or(spec.id)));
    let mixer = d.channel_mixer;
    let strength = d.ir_mix.as_ref().map(|st| st.strength).unwrap_or(100.0);
    let preserve_luminance = d.ir_mix.as_ref().is_some_and(|st| st.preserve_luminance);
    s.set_develop(id, d, label)?;
    Ok(json!({"mixer": mixer, "darker": darker, "irMix": on, "strength": strength, "preserveLuminance": preserve_luminance}))
}

/// Choose `mix` for the active photo's Channel Mixer in one undo step ([`choose_ir_mix`]: it replaces the IR mix
/// that is on, or turns it off when it is that one), switching the section on when its eye is off (a mix the render
/// ignores would look like a dead button).
fn run_mix(s: &mut Session, c: &str, mix: IrMix, label: &str, params: &Value) -> Result<Value> {
    let id = active(s, c)?;
    guard_not_pure_mono(s, id, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    if active_superblue_base(&d).is_some() {
        clear_superblue_foliage(&mut d);
    }
    if active_chrome_base(&d).is_some() {
        clear_chrome_finish(&mut d);
    }
    let darker = choose_ir_mix(&mut d, mix).map_err(|e| bad(c, e))?;
    apply_mix_params_to(&mut d, params, c)?;
    finish_mix(s, id, d, darker, label)
}

fn run_hub_mix(s: &mut Session, c: &str, spec: &catalog::HubIrMixSpec, params: &Value) -> Result<Value> {
    let id = active(s, c)?;
    guard_not_pure_mono(s, id, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    if active_superblue_base(&d).is_some() && SuperBlueBase::from_id(spec.id).is_none() {
        clear_superblue_foliage(&mut d);
    }
    if active_chrome_base(&d).is_some() && IrChromeBase::from_id(spec.id).is_none() {
        clear_chrome_finish(&mut d);
    }
    let darker = choose_hub_ir_mix(&mut d, spec).map_err(|e| bad(c, e))?;
    apply_mix_params_to(&mut d, params, c)?;
    finish_mix(s, id, d, darker, spec.name)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "develop.mixerSwapRBsRGB",
            "Swap Red and Blue (sRGB)",
            [],
            None,
            "{} (no parameters) → {mixer, darker: EV the photo came out darker when the mix had to be scaled into ±200 %, irMix: the IR mix now on or null} — the infrared swap between sRGB primaries, as sRGB-based editors do it: a gold sky turns azure where the plain swap (develop.mixerSwapRB, on Rec.2020) turns it teal; the same as develop.mixerIrMix {mix: swapRB}: it replaces the IR mix that is on, and twice gives the mix back; with the section's eye off it switches the section on in the same step",
            has_active,
            |s, _| {
                check_command_allowed(IrEdition::current(), "develop.mixerSwapRBsRGB", &json!({}))?;
                run_mix(s, "develop.mixerSwapRBsRGB", IrMix::SwapRB, "Swap Red and Blue (sRGB)", &json!({}))
            }
        ),
        cmd!(
            "develop.mixerIrMix",
            "Infrared Channel Mix",
            [],
            None,
            "{mix: swapRB | swapRG | swapGB | rotateRGB | rotateRBG | swapRB70 | swapRB30 | monoRed | <hub-recipe-id>, strength?: 0..100, preserveLuminance?: bool} → {mixer, darker, irMix: the IR mix now on or null, strength, preserveLuminance} — an infrared channel mix between sRGB primaries (built-in or clean-room hub catalog) applied to the mixer from before the first IR mix (a white balance or neutral pick made before stays in): it replaces the IR mix that is on, and the mix that is on, chosen again, returns to that mixer; a mixer changed since by anything else is the new starting point; one undo step; scaled into ±200 % when needed (`darker` says by how many EV)",
            has_active,
            |s, p| {
                const C: &str = "develop.mixerIrMix";
                check_command_allowed(IrEdition::current(), C, p)?;
                let name = str_param(p, "mix").ok_or_else(|| bad(C, "missing `mix`"))?;
                if let Some((mix, _, label)) = IrMix::ALL.iter().find(|(_, id, _)| *id == name).copied() {
                    return run_mix(s, C, mix, label, p);
                }
                let spec =
                    catalog::find_hub_ir_mix(name).or_else(|| find_extra_chrome_spec(name)).ok_or_else(|| bad(C, format!("unknown mix `{name}`")))?;
                run_hub_mix(s, C, spec, p)
            }
        ),
        cmd!(
            "develop.irMixParams",
            "Infrared Mix Strength & Luminance",
            [],
            None,
            "{strength?: 0..100, preserveLuminance?: bool} → {irMix, strength, preserveLuminance, changed} — adjusts the global blend strength (0% = untouched base mixer, 100% = full active mix) and Rec.2020 luminance preservation of the active IR channel mix in one undo step",
            has_active,
            |s, p| {
                const C: &str = "develop.irMixParams";
                check_command_allowed(IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                let Some(active_spec) = active_hub_ir_mix(&d) else {
                    return Err(bad(C, "no active IR channel mix"));
                };
                if let Some(ws) = crate::ir_edition::classify_mix_id(active_spec.id)
                    && !IrEdition::current().allows(ws)
                {
                    return Err(EngineError::Disabled(
                        C.into(),
                        format!(
                            "{} is not available in edition `{}`. Open a copy in LightCraft IR to use it.",
                            ws.label(),
                            IrEdition::current().slug()
                        ),
                    ));
                }
                let changed = apply_mix_params_to(&mut d, p, C)?;
                let on = active_hub_ir_mix(&d).map(|spec| spec.ir_mix_id.unwrap_or(spec.id));
                let strength = d.ir_mix.as_ref().map(|st| st.strength).unwrap_or(100.0);
                let preserve_luminance = d.ir_mix.as_ref().is_some_and(|st| st.preserve_luminance);
                if changed {
                    s.set_develop(id, d, "IR Mix Strength")?;
                }
                Ok(json!({"irMix": on, "strength": strength, "preserveLuminance": preserve_luminance, "changed": changed}))
            }
        ),
        cmd!(
            "develop.superBlueLook",
            "SuperBlue IR Look",
            [],
            None,
            "{base: sb-snow-cobalt | sb-vivid-gold | sb-cobalt-gold | sb-vivid-orange | sb-autumn-amber | sb-coral-azure | sb-neutral-tame, foliage?: base | yellow | orange | red | pink} → {mixer, darker, irMix, base, foliage} — applies a dual-band SuperBlue sky base matrix and native OkLCh foliage palette in one undo step without shifting cobalt skies or neutrals",
            has_active,
            |s, p| {
                const C: &str = "develop.superBlueLook";
                check_command_allowed(IrEdition::current(), C, p)?;
                let base_id = str_param(p, "base").ok_or_else(|| bad(C, "missing `base`"))?;
                let base = SuperBlueBase::from_id(base_id).ok_or_else(|| bad(C, format!("unknown SuperBlue base `{base_id}`")))?;
                let foliage = match p.get("foliage") {
                    None | Some(Value::Null) => SuperBlueFoliage::Base,
                    Some(Value::String(v)) => SuperBlueFoliage::from_id(v).ok_or_else(|| bad(C, format!("unknown SuperBlue foliage `{v}`")))?,
                    Some(other) => return Err(bad(C, format!("invalid `foliage`: {other}"))),
                };
                let id = active(s, C)?;
                guard_not_pure_mono(s, id, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if active_chrome_base(&d).is_some() {
                    clear_chrome_finish(&mut d);
                }
                let darker = apply_superblue_look(&mut d, base, foliage).map_err(|e| bad(C, e))?;
                if !d.section_enabled("channelMixer") {
                    d.set_section_enabled("channelMixer", true);
                }
                let active_sb = active_superblue_look(&d);
                let label =
                    if foliage == SuperBlueFoliage::Base { base.label().to_string() } else { format!("{} · {}", base.label(), foliage.label()) };
                let mixer = d.channel_mixer;
                let on = active_hub_ir_mix(&d).map(|spec| spec.ir_mix_id.unwrap_or(spec.id));
                s.set_develop(id, d, &label)?;
                Ok(json!({
                    "mixer": mixer,
                    "darker": darker,
                    "irMix": on,
                    "base": active_sb.map(|(b, _)| b.id()),
                    "foliage": active_sb.map(|(_, f)| f.id()),
                }))
            }
        ),
        cmd!(
            "develop.irChromeLook",
            "IR Chrome / 80A Look",
            [],
            None,
            "{base: own-aerochrome-e6-standard | own-aerochrome-e6-deep | own-aerochrome-e6-lite | own-aerochrome-e6-compat | own-aerochrome-e6-portrait | own-aerochrome-e6-soviet | own-aerochrome-e6-aerored | own-80a-aerochrome-match | own-80a-native, finish?: base | e6 | portrait | coral, rolloff?: bool} → {mixer, darker, irMix, base, finish, rolloff} — applies a clean-room IR Chrome (Classic E-6) or 80A 3x3 sRGB matrix (no R<->B swap), optional OkLCh finish, and highlight roll-off curve in one undo step without modifying HSL sliders",
            has_active,
            |s, p| {
                const C: &str = "develop.irChromeLook";
                check_command_allowed(IrEdition::current(), C, p)?;
                let base_id = str_param(p, "base").ok_or_else(|| bad(C, "missing `base`"))?;
                let base = IrChromeBase::from_id(base_id).ok_or_else(|| bad(C, format!("unknown IR Chrome base `{base_id}`")))?;
                let finish = match p.get("finish") {
                    None | Some(Value::Null) => IrChromeFinish::MatrixOnly,
                    Some(Value::String(v)) => IrChromeFinish::from_id(v).ok_or_else(|| bad(C, format!("unknown IR Chrome finish `{v}`")))?,
                    Some(other) => return Err(bad(C, format!("invalid `finish`: {other}"))),
                };
                let rolloff = match p.get("rolloff") {
                    None | Some(Value::Null) => finish != IrChromeFinish::MatrixOnly,
                    Some(Value::Bool(b)) => *b,
                    Some(other) => return Err(bad(C, format!("invalid `rolloff`: {other}"))),
                };
                let id = active(s, C)?;
                guard_not_pure_mono(s, id, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if active_superblue_base(&d).is_some() {
                    clear_superblue_foliage(&mut d);
                }
                let was_same = active_chrome_look(&d) == Some((base, finish, rolloff));
                let darker = apply_chrome_look(&mut d, base, finish, rolloff).map_err(|e| bad(C, e))?;
                if !d.section_enabled("channelMixer") {
                    d.set_section_enabled("channelMixer", true);
                }
                if !was_same && finish != IrChromeFinish::MatrixOnly && !d.section_enabled("color") {
                    d.set_section_enabled("color", true);
                }
                if !was_same && rolloff && !d.section_enabled("light") {
                    d.set_section_enabled("light", true);
                }
                let active_look = active_chrome_look(&d);
                let label = match (finish, rolloff) {
                    (IrChromeFinish::MatrixOnly, false) => base.label().to_string(),
                    (IrChromeFinish::MatrixOnly, true) => format!("{} · Roll-off", base.label()),
                    _ => format!("{} · {}", base.label(), finish.label()),
                };
                let mixer = d.channel_mixer;
                let on = active_hub_ir_mix(&d).map(|spec| spec.ir_mix_id.unwrap_or(spec.id));
                s.set_develop(id, d, &label)?;
                Ok(json!({
                    "mixer": mixer,
                    "darker": darker,
                    "irMix": on,
                    "base": active_look.map(|(b, _, _)| b.id()),
                    "finish": active_look.map(|(_, f, _)| f.id()),
                    "rolloff": active_look.map(|(_, _, r)| r),
                }))
            }
        ),
        cmd!(
            "develop.irChromeStyle",
            "IR Chrome Look Preset",
            [],
            None,
            "{style: true-crimson | faded-vintage | summer-vintage | autumn-vintage | deep-red-cobalt | nuclear-magenta, amount?: 0..200} → {style, amount} — applies a curated Aerochrome finishing style (tone, curves, HSL, color grading, calibration, presence, grain, vignette) at `amount` % (default 100) in one undo step without changing profile, white balance, exposure, or channel mixer; applying the exact active style and amount toggles it off",
            has_active,
            |s, p| {
                const C: &str = "develop.irChromeStyle";
                check_command_allowed(IrEdition::current(), C, p)?;
                let style_id = str_param(p, "style").ok_or_else(|| bad(C, "missing `style`"))?;
                let style = IrChromeStyle::from_id(style_id).ok_or_else(|| bad(C, format!("unknown IR Chrome style `{style_id}`")))?;
                let amount_pct = match p.get("amount") {
                    None | Some(Value::Null) => 100.0,
                    Some(v) => v.as_f64().ok_or_else(|| bad(C, format!("invalid `amount`: {v}")))?,
                };
                if !amount_pct.is_finite() || !(0.0..=200.0).contains(&amount_pct) {
                    return Err(bad(C, format!("`amount` must be between 0 and 200, got {amount_pct}")));
                }
                let id = active(s, C)?;
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                let applied = apply_chrome_style(&mut d, style, amount_pct / 100.0);
                if applied {
                    for sec in ["light", "color", "effects", "grain"] {
                        if !d.section_enabled(sec) {
                            d.set_section_enabled(sec, true);
                        }
                    }
                    if d.vignette.amount.abs() > 1e-6 && !d.section_enabled("vignette") {
                        d.set_section_enabled("vignette", true);
                    }
                }
                let active_style = active_chrome_style_with_amount(&d);
                let label = if applied {
                    if (amount_pct - 100.0).abs() < 0.5 {
                        format!("IR Chrome: {}", style.label())
                    } else {
                        format!("IR Chrome: {} ({:.0}%)", style.label(), amount_pct)
                    }
                } else {
                    format!("Clear {}", style.label())
                };
                s.set_develop(id, d, &label)?;
                Ok(json!({
                    "style": active_style.map(|(st, _)| st.id()),
                    "amount": active_style.map(|(_, a)| (a * 100.0).round()),
                }))
            }
        ),
        cmd!(
            "develop.irChromeNeutral",
            "IR Chrome Neutral WB",
            [],
            None,
            "{base?: own-aerochrome-e6-standard | …} → {temp, tint, anchor, calibrated, clamped, residualMixer, darker} — computes neutral white balance from clean-room measured linear camera RGB anchors for IR Chrome or 80A filters, with residual channel-mixer neutralization if Kelvin/Tint clamps",
            has_active,
            |s, p| {
                const C: &str = "develop.irChromeNeutral";
                check_command_allowed(IrEdition::current(), C, p)?;
                let id = active(s, C)?;
                let (make, camera, file_path) = s
                    .catalog
                    .photo(id)
                    .map(|ph| {
                        let path = match &ph.source {
                            lightcraft_catalog::Source::File { path } => Some(path.clone()),
                            _ => None,
                        };
                        (ph.meta.make.clone(), ph.meta.camera.clone(), path)
                    })
                    .ok_or_else(|| bad(C, "no active photo"))?;
                let thumb = s.source_now(id, crate::SourceLevel::Thumb).ok();
                let info = s.source_info(id);
                let raw_wb_multipliers = if info.camera_color.is_none() {
                    file_path
                        .as_deref()
                        .and_then(|path| std::fs::read(path).ok())
                        .and_then(|bytes| lightcraft_raw::probe_info(&bytes).ok())
                        .and_then(|ri| ri.wb_multipliers)
                } else {
                    None
                };
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                let base = match p.get("base") {
                    None | Some(Value::Null) => active_chrome_base(&d).unwrap_or(IrChromeBase::Standard),
                    Some(Value::String(v)) => IrChromeBase::from_id(v).ok_or_else(|| bad(C, format!("unknown IR Chrome base `{v}`")))?,
                    Some(other) => return Err(bad(C, format!("invalid `base`: {other}"))),
                };
                let neutral =
                    compute_chrome_neutral_wb_with_image(&info, &make, &camera, base, raw_wb_multipliers, thumb.as_deref()).map_err(|e| bad(C, e))?;
                let use_ir_wb = info.raw && !crate::cmd::dcp_profiles::is_dcp_id(&d.profile.id);
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                d.wb.mode = lightcraft_develop::WbMode::Custom;
                let active_look = active_chrome_look(&d);
                let mut darker = 0.0;
                if use_ir_wb {
                    d.wb.temp = info.as_shot_temp;
                    d.wb.tint = info.as_shot_tint;
                    d.wb.ir_temp = neutral.ir_temp;
                    d.wb.ir_tint = neutral.ir_tint;
                    d.wb.ir_anchor = Some([neutral.ir_temp, neutral.ir_tint]);
                    if let Some((cur_base, cur_finish, cur_rolloff)) = active_look
                        && d.ir_mix.as_ref().is_some_and(|st| !st.base.is_identity())
                    {
                        d.channel_mixer = lightcraft_develop::ChannelMixer::default();
                        d.ir_mix = None;
                        darker = apply_chrome_look(&mut d, cur_base, cur_finish, cur_rolloff).map_err(|e| bad(C, e))?;
                    }
                } else {
                    d.wb.temp = neutral.temp;
                    d.wb.tint = neutral.tint;
                    d.wb.ir_temp = 0.0;
                    d.wb.ir_tint = 0.0;
                    d.wb.ir_anchor = None;
                    if let Some(res_base) = neutral.residual_mixer {
                        d.channel_mixer = res_base;
                        d.ir_mix = None;
                        if !d.section_enabled("channelMixer") {
                            d.set_section_enabled("channelMixer", true);
                        }
                        if let Some((cur_base, cur_finish, cur_rolloff)) = active_look {
                            darker = apply_chrome_look(&mut d, cur_base, cur_finish, cur_rolloff).map_err(|e| bad(C, e))?;
                        }
                    }
                }
                let applied_residual = if use_ir_wb { None } else { neutral.residual_mixer };
                let applied_clamped = if use_ir_wb { false } else { neutral.clamped };
                s.set_develop(id, d, "IR Chrome Neutral WB")?;
                Ok(json!({
                    "temp": if use_ir_wb { info.as_shot_temp } else { neutral.temp },
                    "tint": if use_ir_wb { info.as_shot_tint } else { neutral.tint },
                    "irTemp": if use_ir_wb { neutral.ir_temp } else { 0.0 },
                    "irTint": if use_ir_wb { neutral.ir_tint } else { 0.0 },
                    "irAnchor": if use_ir_wb { json!([neutral.ir_temp, neutral.ir_tint]) } else { Value::Null },
                    "anchor": neutral.anchor,
                    "calibrated": neutral.calibrated,
                    "clamped": applied_clamped,
                    "residualMixer": applied_residual,
                    "darker": darker,
                }))
            }
        ),
        cmd!(
            "develop.irReset",
            "Reset IR WB & Mix",
            [],
            None,
            "{} → {ok, changed} — resets ONLY White Balance to As Shot (clearing wide IR WB & fine anchor), Channel Mixer, active IR mix, SuperBlue foliage, and Chrome E-6 finish/roll-off in one undo step; preserves manual Contrast, Exposure, Color Vibrance/Saturation, Curves, Grain, Mono, Debayer, and Look Presets",
            has_active,
            |s, _| {
                const C: &str = "develop.irReset";
                let id = active(s, C)?;
                let info = s.source_info(id);
                let before = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut d = before.clone();
                clear_chrome_finish(&mut d);
                if active_superblue_base(&d).is_some() {
                    clear_superblue_foliage(&mut d);
                }
                d.channel_mixer = lightcraft_develop::ChannelMixer::default();
                d.ir_mix = None;
                d.wb = WhiteBalance {
                    mode: WbMode::AsShot,
                    temp: info.as_shot_temp,
                    tint: info.as_shot_tint,
                    ir_temp: 0.0,
                    ir_tint: 0.0,
                    ir_anchor: None,
                    scale: d.wb.scale,
                    ..Default::default()
                };
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                let changed = d != before;
                if changed {
                    s.set_develop(id, d, "Reset IR WB & Mix")?;
                }
                Ok(json!({"ok": true, "changed": changed}))
            }
        ),
        cmd!(
            "develop.irClearStyle",
            "Clear Look / Style",
            [],
            None,
            "{scope?: auto|chromeStyle|monoLook|all} → {changed, cleared, sections} — explicitly clears curated AEROCHROME look presets (9 style sections, preserving Exposure & grain seed) and/or Monochrome film looks (treatment -> color, mono defaults; resets Light/Vignette/Grain only when backed by a Mono film preset) in one undo step without touching WB, Channel Mixer, IR mix, or Debayer",
            has_active,
            |s, p| {
                const C: &str = "develop.irClearStyle";
                let scope = match str_param(p, "scope") {
                    None => "auto",
                    Some(v @ ("auto" | "chromeStyle" | "monoLook" | "all")) => v,
                    Some(other) => return Err(bad(C, format!("unknown `scope` `{other}` (use auto|chromeStyle|monoLook|all)"))),
                };
                let id = active(s, C)?;
                let before = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut d = before.clone();
                let mut cleared: Vec<&'static str> = Vec::new();
                let mut sections: Vec<&'static str> = Vec::new();

                let chrome_active = active_or_recorded_chrome_style(&d).is_some();
                let mono_recorded = d.ir_style.as_ref().is_some_and(|st| st.kind == IrStyleKind::MonoLook);
                let mono_preset_match = mono_preset_matches_settings(&d);
                let mono_active = mono_recorded || mono_preset_match || d.treatment == Treatment::Bw || !d.mono.is_default();

                let do_chrome = matches!(scope, "chromeStyle" | "all") || (scope == "auto" && chrome_active);
                let do_mono = matches!(scope, "monoLook" | "all") || (scope == "auto" && mono_active);

                if do_chrome && (chrome_active || scope == "chromeStyle" || scope == "all") {
                    clear_chrome_style(&mut d);
                    cleared.push("chromeStyle");
                    for sec in ["light", "curve", "color", "mixer", "grading", "calibration", "effects", "vignette", "grain"] {
                        if !sections.contains(&sec) {
                            sections.push(sec);
                        }
                    }
                }
                if do_mono && (mono_active || scope == "monoLook" || scope == "all") {
                    let seed = d.grain.seed;
                    if mono_recorded || mono_preset_match {
                        d.light = Light::default();
                        d.vignette = Vignette::default();
                        d.grain = Grain { seed, ..Grain::default() };
                        for sec in ["light", "vignette", "grain"] {
                            if !sections.contains(&sec) {
                                sections.push(sec);
                            }
                        }
                    }
                    d.treatment = Treatment::Color;
                    d.mono = MonoFilm::default();
                    if d.ir_style.as_ref().is_some_and(|st| st.kind == IrStyleKind::MonoLook) {
                        d.ir_style = None;
                    }
                    cleared.push("monoLook");
                    for sec in ["treatment", "monoFilm"] {
                        if !sections.contains(&sec) {
                            sections.push(sec);
                        }
                    }
                }

                let changed = d != before;
                if changed {
                    s.set_develop(id, d, "Clear Look/Style")?;
                }
                Ok(json!({"changed": changed, "cleared": cleared, "sections": sections}))
            }
        ),
        cmd!(
            "develop.irWbTrim",
            "Fine-Trim IR White Balance",
            [],
            None,
            "{tempOffset?, tintOffset?, deltaTemp?, deltaTint?, windowTemp?, windowTint?, setAnchor?: bool} → WB trim state — applies log-gain-uniform fine offset relative to the saved IR WB anchor (without clipping untouched extreme edits or touching Contrast/Exposure/Style)",
            has_active,
            |s, p| {
                const C: &str = "develop.irWbTrim";
                let abs_t = opt_finite(p, "tempOffset", C)?;
                let abs_ti = opt_finite(p, "tintOffset", C)?;
                let delta_t = opt_finite(p, "deltaTemp", C)?;
                let delta_ti = opt_finite(p, "deltaTint", C)?;
                let win_t = opt_finite(p, "windowTemp", C)?.map(|v| v.abs().clamp(0.1, IR_WB_MAX));
                let win_ti = opt_finite(p, "windowTint", C)?.map(|v| v.abs().clamp(0.1, IR_WB_MAX));
                let set_anchor = p.get("setAnchor").and_then(Value::as_bool).unwrap_or(false);

                let id = active(s, C)?;
                let info = s.source_info(id);
                let before = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut d = before.clone();
                let perm = active_channel_permutation(&d);
                let anchor = if set_anchor { [d.wb.ir_temp, d.wb.ir_tint] } else { d.wb.ir_anchor.unwrap_or([d.wb.ir_temp, d.wb.ir_tint]) };
                let (anc_t, anc_ti) = ir_wb_to_display(anchor[0], anchor[1], perm);
                let (cur_t, cur_ti) = ir_wb_to_display(d.wb.ir_temp, d.wb.ir_tint, perm);
                let cur_off_t = fine_offset_from_slider(anc_t, cur_t, IrWbAxis::Temp);
                let cur_off_ti = fine_offset_from_slider(anc_ti, cur_ti, IrWbAxis::Tint);

                let mut next_off_t = abs_t.unwrap_or(cur_off_t) + delta_t.unwrap_or(0.0);
                let mut next_off_ti = abs_ti.unwrap_or(cur_off_ti) + delta_ti.unwrap_or(0.0);
                if let Some(w) = win_t {
                    next_off_t = next_off_t.clamp(-w, w);
                }
                if let Some(w) = win_ti {
                    next_off_ti = next_off_ti.clamp(-w, w);
                }

                let next_disp_t = apply_fine_offset_to_slider(anc_t, next_off_t, IrWbAxis::Temp);
                let next_disp_ti = apply_fine_offset_to_slider(anc_ti, next_off_ti, IrWbAxis::Tint);
                let offset_changed = next_off_t.abs() > 1e-12
                    || next_off_ti.abs() > 1e-12
                    || (next_disp_t - cur_t).abs() > 1e-12
                    || (next_disp_ti - cur_ti).abs() > 1e-12;

                if set_anchor || offset_changed || d.wb.ir_anchor.is_some() {
                    let (ir_t, ir_ti) = if !offset_changed && !set_anchor {
                        (d.wb.ir_temp, d.wb.ir_tint)
                    } else if next_off_t.abs() <= 1e-12 && next_off_ti.abs() <= 1e-12 {
                        (anchor[0], anchor[1])
                    } else {
                        ir_wb_from_display(next_disp_t, next_disp_ti, perm)
                    };
                    if set_anchor || (ir_t - d.wb.ir_temp).abs() > 1e-12 || (ir_ti - d.wb.ir_tint).abs() > 1e-12 {
                        lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                        d.wb.mode = WbMode::Custom;
                        d.wb.temp = info.as_shot_temp;
                        d.wb.tint = info.as_shot_tint;
                        d.wb.ir_temp = ir_t;
                        d.wb.ir_tint = ir_ti;
                        d.wb.ir_anchor = Some(anchor);
                    }
                }

                if d != before {
                    s.set_develop(id, d.clone(), "IR WB Fine Trim")?;
                }
                Ok(wb_trim_report(&d))
            }
        ),
        cmd!(
            "develop.irWbClearOffset",
            "Clear WB Fine Offset",
            [],
            None,
            "{} → WB trim state — restores wide IR WB to the saved anchor without touching Exposure, Contrast, Channel Mixer, or Style",
            has_active,
            |s, _| {
                const C: &str = "develop.irWbClearOffset";
                let id = active(s, C)?;
                let before = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut d = before.clone();
                if let Some(anc) = d.wb.ir_anchor {
                    d.wb.ir_temp = anc[0];
                    d.wb.ir_tint = anc[1];
                }
                let changed = d != before;
                if changed {
                    s.set_develop(id, d.clone(), "Clear WB Fine Offset")?;
                }
                let mut out = wb_trim_report(&d);
                out["changed"] = json!(changed);
                Ok(out)
            }
        ),
        cmd!(
            "develop.irWbResetBase",
            "Reset WB Base (As Shot)",
            [],
            None,
            "{} → WB trim state — resets White Balance (and fine anchor) back to As Shot without touching Channel Mixer, IR mix, Exposure, Contrast, Color, or Style",
            has_active,
            |s, _| {
                const C: &str = "develop.irWbResetBase";
                let id = active(s, C)?;
                let info = s.source_info(id);
                let before = (*s.develop_of(id).unwrap_or_default()).clone();
                let mut d = before.clone();
                d.wb = WhiteBalance {
                    mode: WbMode::AsShot,
                    temp: info.as_shot_temp,
                    tint: info.as_shot_tint,
                    ir_temp: 0.0,
                    ir_tint: 0.0,
                    ir_anchor: None,
                    scale: d.wb.scale,
                    ..Default::default()
                };
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                let changed = d != before;
                if changed {
                    s.set_develop(id, d.clone(), "Reset WB Base")?;
                }
                let mut out = wb_trim_report(&d);
                out["changed"] = json!(changed);
                Ok(out)
            }
        ),
        cmd!(
            "develop.superBlueAuto",
            "Auto SuperBlue Look (Tag-Gated)",
            [],
            None,
            "{base?: sb-snow-cobalt | …, foliage?: base | …} → {mixer, darker, irMix, base, foliage, tagStatus} — applies a SuperBlue look ONLY when camera/filter metadata confirms a SuperBlue/BG3 tag with no conflicting filter tags and a colour sensor; blocks unconfirmed or mismatched photos",
            has_active,
            |s, p| {
                const C: &str = "develop.superBlueAuto";
                check_command_allowed(IrEdition::current(), "develop.superBlueLook", p)?;
                let id = active(s, C)?;
                let tag = verify_superblue_tagging(s, id);
                if tag["confirmed"] != Value::Bool(true) {
                    let why = tag["reason"].as_str().unwrap_or("unconfirmed SuperBlue camera/filter tagging");
                    return Err(EngineError::Disabled(C.into(), why.to_string()));
                }
                let base_id = str_param(p, "base").unwrap_or("sb-snow-cobalt");
                let base = SuperBlueBase::from_id(base_id).ok_or_else(|| bad(C, format!("unknown SuperBlue base `{base_id}`")))?;
                let foliage = match p.get("foliage") {
                    None | Some(Value::Null) => SuperBlueFoliage::Base,
                    Some(Value::String(v)) => SuperBlueFoliage::from_id(v).ok_or_else(|| bad(C, format!("unknown SuperBlue foliage `{v}`")))?,
                    Some(other) => return Err(bad(C, format!("invalid `foliage`: {other}"))),
                };
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if active_chrome_base(&d).is_some() {
                    clear_chrome_finish(&mut d);
                }
                let darker = apply_superblue_look(&mut d, base, foliage).map_err(|e| bad(C, e))?;
                if !d.section_enabled("channelMixer") {
                    d.set_section_enabled("channelMixer", true);
                }
                let active_sb = active_superblue_look(&d);
                let label = format!("Auto {}", base.label());
                let mixer = d.channel_mixer;
                let on = active_hub_ir_mix(&d).map(|spec| spec.ir_mix_id.unwrap_or(spec.id));
                s.set_develop(id, d, &label)?;
                Ok(json!({
                    "mixer": mixer,
                    "darker": darker,
                    "irMix": on,
                    "base": active_sb.map(|(b, _)| b.id()),
                    "foliage": active_sb.map(|(_, f)| f.id()),
                    "tagStatus": tag,
                }))
            }
        ),
        cmd!(
            read "photo.channelClip",
            "Inspect Pre-WB Channel Clipping",
            [],
            None,
            "{id?} → {id, measuredOn, measuredLabel, isMono, channels, clippedChannels, whiteLevels, threshold, summary} — reports per-channel saturation measured before white balance, channel swaps, and styles (explicitly labels rawSensor, monoSensor, embeddedPreview, or renderedImage)",
            always,
            |s, p| {
                const C: &str = "photo.channelClip";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => s.active().ok_or_else(|| bad(C, "no active photo"))?,
                };
                let cached = s.media.channel_clip(id).or_else(|| s.source_info(id).channel_clip);
                let diag = match cached {
                    Some(cc) => cc,
                    None => {
                        // Load thumbnail-level source once so RAW headers/samples are measured directly;
                        // sources without decoder `SourceInfo` (demo scenes, offline smart previews) measure on the linear proxy.
                        let img = s.source_now(id, crate::SourceLevel::Thumb).map_err(|e| bad(C, e))?;
                        match s.media.channel_clip(id).or_else(|| s.source_info(id).channel_clip) {
                            Some(cc) => cc,
                            None => {
                                let cc = lightcraft_pipeline::measure_rendered_channel_clip(
                                    &img,
                                    lightcraft_pipeline::ChannelClipMeasuredOn::RenderedImage,
                                    crate::files::HIGHLIGHT_CLIP,
                                );
                                s.media.set_channel_clip(id, cc.clone());
                                cc
                            }
                        }
                    }
                };
                let mut out = channel_clip_to_json(&diag);
                out["id"] = json!(id.0);
                Ok(out)
            }
        ),
        cmd!(
            query "library.exportSelectionList",
            "Save Selected File List",
            [],
            None,
            "{path, ids?, onlyPicked?: bool} → {ok, path, count, exportedFromEdition} — writes a portable JSON selection manifest containing file paths, names, content hashes, and flags with zero DevelopSettings",
            always,
            |s, p| {
                const C: &str = "library.exportSelectionList";
                let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
                s.check_write_target(path).map_err(|e| bad(C, e))?;
                let only_picked = bool_or(p, "onlyPicked", false);
                let ids: Vec<lightcraft_catalog::PhotoId> = if p.get("ids").is_some() {
                    super::photo_ids(p, C)?.unwrap_or_default()
                } else if only_picked {
                    s.catalog
                        .photos()
                        .filter(|ph| !ph.deleted && ph.flag == lightcraft_catalog::Flag::Pick)
                        .map(|ph| ph.id)
                        .collect()
                } else {
                    s.selected()
                };
                let mut items = Vec::new();
                for id in ids {
                    let Some(ph) = s.catalog.photo(id).filter(|ph| !ph.deleted) else { continue };
                    let lightcraft_catalog::Source::File { path: fpath } = &ph.source else { continue };
                    let flag = match ph.flag {
                        lightcraft_catalog::Flag::Pick => "pick",
                        lightcraft_catalog::Flag::Reject => "reject",
                        lightcraft_catalog::Flag::None => "none",
                    };
                    items.push(json!({
                        "path": fpath,
                        "fileName": ph.file_name,
                        "contentHash": ph.content_hash,
                        "flag": flag,
                    }));
                }
                let edition = IrEdition::current().slug();
                let payload = json!({
                    "schema": 1,
                    "kind": "lightcraft-ir-selection-list",
                    "exportedFromEdition": edition,
                    "items": items,
                });
                let dest = std::path::Path::new(path);
                if let Some(parent) = dest.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| bad(C, format!("{path}: {e}")))?;
                }
                let text = serde_json::to_string_pretty(&payload).map_err(|e| bad(C, e.to_string()))? + "\n";
                lightcraft_catalog::safe_file::write_atomic(dest, text.as_bytes()).map_err(|e| bad(C, format!("{path}: {e}")))?;
                Ok(json!({
                    "ok": true,
                    "path": path,
                    "count": items.len(),
                    "exportedFromEdition": edition,
                }))
            }
        ),
        cmd!(
            "library.importSelectionList",
            "Load Selected File List",
            [],
            None,
            "{path, importMissing?: bool (default true), restorePickFlags?: bool (default false)} → {ok, sourceEdition, matched, imported, missing, selectedIds} — selects files from a saved selection list in the current edition without importing any foreign DevelopSettings",
            always,
            |s, p| {
                use std::io::Read as _;
                const C: &str = "library.importSelectionList";
                const MAX_SELECTION_LIST_BYTES: u64 = 16 * 1024 * 1024;
                let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
                let import_missing = bool_or(p, "importMissing", true);
                let restore_flags = bool_or(p, "restorePickFlags", false);
                let file = std::fs::File::open(path).map_err(|e| bad(C, format!("{path}: {e}")))?;
                let mut bytes = Vec::new();
                file.take(MAX_SELECTION_LIST_BYTES + 1).read_to_end(&mut bytes).map_err(|e| bad(C, format!("{path}: {e}")))?;
                if bytes.len() as u64 > MAX_SELECTION_LIST_BYTES {
                    return Err(bad(C, format!("{path}: larger than {} MB, not a selection list", MAX_SELECTION_LIST_BYTES >> 20)));
                }
                let raw = String::from_utf8(bytes).map_err(|_| bad(C, format!("{path}: not UTF-8 text")))?;
                let doc: Value = serde_json::from_str(&raw).map_err(|e| bad(C, format!("{path}: {e}")))?;
                if doc.get("schema").and_then(Value::as_u64) != Some(1)
                    || doc.get("kind").and_then(Value::as_str) != Some("lightcraft-ir-selection-list")
                {
                    return Err(bad(C, "not a schema 1 lightcraft-ir-selection-list JSON file"));
                }
                let source_edition = doc.get("exportedFromEdition").and_then(Value::as_str).map(str::to_string);
                let items = doc.get("items").and_then(Value::as_array).ok_or_else(|| bad(C, "selection list missing `items` array"))?;

                let mut matched_ids: Vec<lightcraft_catalog::PhotoId> = Vec::new();
                let mut to_import: Vec<(String, Option<String>)> = Vec::new();
                let mut missing_paths: Vec<String> = Vec::new();
                let mut flag_targets: Vec<(lightcraft_catalog::PhotoId, lightcraft_catalog::Flag)> = Vec::new();

                let parse_flag = |v: Option<&str>| match v {
                    Some("pick") => lightcraft_catalog::Flag::Pick,
                    Some("reject") => lightcraft_catalog::Flag::Reject,
                    _ => lightcraft_catalog::Flag::None,
                };

                for item in items {
                    let fpath = item.get("path").and_then(Value::as_str).unwrap_or("");
                    let fname = item.get("fileName").and_then(Value::as_str).unwrap_or("");
                    let chash = item.get("contentHash").and_then(Value::as_str).unwrap_or("");
                    let want_flag = item.get("flag").and_then(Value::as_str);

                    let norm_want = if fpath.is_empty() { String::new() } else { norm_cmp_path(fpath) };
                    let by_path = if norm_want.is_empty() {
                        None
                    } else {
                        s.catalog
                            .photos()
                            .find(|ph| {
                                !ph.deleted && matches!(&ph.source, lightcraft_catalog::Source::File { path } if norm_cmp_path(path) == norm_want)
                            })
                            .map(|ph| ph.id)
                    };
                    let by_hash = if by_path.is_none() && !chash.is_empty() {
                        s.catalog.photos().find(|ph| !ph.deleted && ph.content_hash.as_deref() == Some(chash)).map(|ph| ph.id)
                    } else {
                        None
                    };
                    let by_name = if by_path.is_none() && by_hash.is_none() && !fname.is_empty() {
                        let hits: Vec<_> = s.catalog.photos().filter(|ph| !ph.deleted && ph.file_name == fname).map(|ph| ph.id).collect();
                        match hits.as_slice() {
                            [only] => Some(*only),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(pid) = by_path.or(by_hash).or(by_name) {
                        if !matched_ids.contains(&pid) {
                            matched_ids.push(pid);
                            if restore_flags {
                                flag_targets.push((pid, parse_flag(want_flag)));
                            }
                        }
                    } else if import_missing && !fpath.is_empty() && std::path::Path::new(fpath).is_file() {
                        to_import.push((fpath.to_string(), want_flag.map(str::to_string)));
                    } else if !fpath.is_empty() {
                        missing_paths.push(fpath.to_string());
                    }
                }

                let matched_count = matched_ids.len();
                let mut imported_ids: Vec<lightcraft_catalog::PhotoId> = Vec::new();
                if !to_import.is_empty() {
                    let undo0 = s.undo.len();
                    let import_paths: Vec<String> = to_import.iter().map(|(fp, _)| fp.clone()).collect();
                    let opts = crate::import::ImportOptions { mode: crate::import::ImportMode::Add, ..Default::default() };
                    let report = crate::import::import_with(s, &import_paths, &opts)?;
                    for raw_id in report.imported {
                        let pid = lightcraft_catalog::PhotoId(raw_id);
                        // Strip any sidecar/embedded foreign develop settings or history so only the file list is transferred.
                        if s.develop_of(pid).is_some_and(|d| *d != DevelopSettings::default()) {
                            let _ = s.commit(
                                "Reset",
                                lightcraft_catalog::Op::SetDevelop {
                                    id: pid,
                                    settings: std::sync::Arc::new(DevelopSettings::default()),
                                    label: "Reset".into(),
                                    edited: None,
                                },
                            );
                        }
                        if s.catalog.photo(pid).is_some_and(|ph| !ph.history.is_empty()) {
                            let _ = s.commit("Clear History", lightcraft_catalog::Op::SetHistory { id: pid, history: Vec::new() });
                        }
                        if !matched_ids.contains(&pid) {
                            matched_ids.push(pid);
                        }
                        imported_ids.push(pid);
                    }
                    if restore_flags {
                        for (pid, (_, wf)) in imported_ids.iter().zip(to_import.iter()) {
                            flag_targets.push((*pid, parse_flag(wf.as_deref())));
                        }
                    }
                    for f in report.failed {
                        missing_paths.push(f.0);
                    }
                    let n = s.undo.len().saturating_sub(undo0);
                    if n > 0 {
                        s.merge_undo(n, "Load Selection List");
                    }
                }

                if restore_flags && !flag_targets.is_empty() {
                    let ops: Vec<lightcraft_catalog::Op> =
                        flag_targets.into_iter().map(|(id, flag)| lightcraft_catalog::Op::SetFlag { id, flag }).collect();
                    s.commit("Restore Pick Flags", lightcraft_catalog::Op::Batch { ops })?;
                }

                if !matched_ids.is_empty() {
                    s.selection = Selection { active: matched_ids.first().copied(), ids: matched_ids.clone() };
                    s.save_view();
                }

                Ok(json!({
                    "ok": true,
                    "sourceEdition": source_edition,
                    "matched": matched_count,
                    "imported": imported_ids.len(),
                    "missing": missing_paths,
                    "selectedIds": matched_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                }))
            }
        ),
        cmd!(
            read "develop.irInspect",
            "Inspect IR Edition State",
            [],
            None,
            "{id?} → {edition, allowedWorkspaces, hiddenAdjustments, activeStyle, wb, channelClip, superBlueTagStatus, pureMono}",
            always,
            |s, p| {
                const C: &str = "develop.irInspect";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => s.active().ok_or_else(|| bad(C, "no active photo"))?,
                };
                let d = s.develop_of(id).unwrap_or_default();
                let edition = IrEdition::current();
                let clip_json = s.media.channel_clip(id).or_else(|| s.source_info(id).channel_clip).as_ref().map(channel_clip_to_json);
                Ok(json!({
                    "edition": edition.slug(),
                    "allowedWorkspaces": edition.allowed_workspaces().iter().map(|w| w.id()).collect::<Vec<_>>(),
                    "hiddenAdjustments": detect_hidden_adjustments(edition, &d),
                    "activeStyle": d.ir_style,
                    "wb": wb_trim_report(&d),
                    "channelClip": clip_json,
                    "superBlueTagStatus": verify_superblue_tagging(s, id),
                    "pureMono": is_pure_mono_sensor(s, id),
                }))
            }
        ),
        cmd!(
            "photo.setIrMeta",
            "Set IR Filter Metadata",
            [],
            None,
            "{id?, filter?, layerOrder?: [string], recipeId?, recipeVersion?, clear?: bool} → {id, irMeta} — stores portable filter/stack/recipe metadata under lcir: without touching dc:description",
            has_active,
            |s, p| {
                const C: &str = "photo.setIrMeta";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if bool_or(p, "clear", false) {
                    d.ir_meta = None;
                } else {
                    let mut m = d.ir_meta.clone().unwrap_or_default();
                    if let Some(f) = p.get("filter") {
                        m.filter = f.as_str().ok_or_else(|| bad(C, "`filter` must be a string"))?.trim().to_string();
                    }
                    if let Some(layers) = p.get("layerOrder") {
                        let arr = layers.as_array().ok_or_else(|| bad(C, "`layerOrder` must be an array of strings"))?;
                        let mut out = Vec::with_capacity(arr.len());
                        for item in arr {
                            let st = item.as_str().ok_or_else(|| bad(C, "`layerOrder` entries must be strings"))?.trim();
                            if !st.is_empty() {
                                out.push(st.to_string());
                            }
                        }
                        m.layer_order = out;
                    }
                    if let Some(rid) = p.get("recipeId") {
                        m.recipe_id = rid.as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
                    }
                    if let Some(rver) = p.get("recipeVersion") {
                        m.recipe_version = rver.as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
                    }
                    d.ir_meta = (!m.is_empty()).then_some(m);
                }
                let out_meta = d.ir_meta.clone();
                s.set_develop(id, d, "IR Filter Metadata")?;
                Ok(json!({"id": id.0, "irMeta": out_meta}))
            }
        ),
        cmd!(
            read "photo.previewIrXmp",
            "Preview Portable IR XMP",
            [],
            None,
            "{id?} → {found, path, legacyXmp, incoming, current, hasForeignCrs, preservedDescription, conflicts, canImport, refusalReason} — read-only preview before importing lcir: metadata",
            has_active,
            |s, p| {
                const C: &str = "photo.previewIrXmp";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let ph = s.catalog.photo(id).ok_or_else(|| bad(C, "no such photo"))?;
                let lightcraft_catalog::Source::File { path: orig } = &ph.source else {
                    return Ok(json!({
                        "found": false,
                        "path": Value::Null,
                        "legacyXmp": true,
                        "incoming": Value::Null,
                        "current": ph.develop.ir_meta,
                        "hasForeignCrs": false,
                        "preservedDescription": Value::Null,
                        "conflicts": [],
                        "canImport": false,
                        "refusalReason": "Photo has no file on disk",
                    }));
                };
                let Some((packet, from)) = crate::sidecar::read_packet(orig, ph.kind, s.sidecar_lookup(id)).map_err(|e| bad(C, e))? else {
                    return Ok(json!({
                        "found": false,
                        "path": Value::Null,
                        "legacyXmp": true,
                        "incoming": Value::Null,
                        "current": ph.develop.ir_meta,
                        "hasForeignCrs": false,
                        "preservedDescription": Value::Null,
                        "conflicts": [],
                        "canImport": false,
                        "refusalReason": "No XMP sidecar or embedded XMP packet",
                    }));
                };
                let parsed = lightcraft_meta::parse_xmp(&packet).map_err(|e| bad(C, format!("{}: {e}", from.display())))?;
                let incoming = crate::sidecar::parse_lcir(&parsed);
                let has_foreign_crs = crate::crs::has_adjustments(&parsed.properties);
                let preserved_desc = parsed.metadata.caption.clone();
                let mut conflicts: Vec<String> = Vec::new();
                if let (Some(inc), Some(cur)) = (&incoming, &ph.develop.ir_meta) {
                    if let Some(f) = &inc.filter
                        && !cur.filter.is_empty()
                        && !cur.filter.eq_ignore_ascii_case(f)
                    {
                        conflicts.push(format!("filter differs (current '{}', incoming '{}')", cur.filter, f));
                    }
                    if !inc.layer_order.is_empty() && !cur.layer_order.is_empty() && cur.layer_order != inc.layer_order {
                        conflicts.push(format!("layerOrder differs (current {:?}, incoming {:?})", cur.layer_order, inc.layer_order));
                    }
                    if let (Some(ir), Some(cr)) = (&inc.recipe_id, &cur.recipe_id)
                        && ir != cr
                    {
                        conflicts.push(format!("recipeId differs (current '{cr}', incoming '{ir}')"));
                    }
                    if let (Some(iv), Some(cv)) = (&inc.recipe_version, &cur.recipe_version)
                        && iv != cv
                    {
                        conflicts.push(format!("recipeVersion differs (current '{cv}', incoming '{iv}')"));
                    }
                }
                let legacy_xmp = incoming.is_none();
                let ed_now = IrEdition::current().slug();
                if let Some(inc) = &incoming
                    && let Some(inc_ed) = inc.edition.as_deref()
                    && inc_ed != ed_now
                {
                    conflicts.push(format!("origin edition differs (current '{ed_now}', incoming '{inc_ed}')"));
                }
                let can_import = incoming.is_some();
                let refusal = if legacy_xmp { Some("Legacy XMP has no lcir: metadata fields; nothing to import") } else { None };
                Ok(json!({
                    "found": true,
                    "path": from.display().to_string(),
                    "legacyXmp": legacy_xmp,
                    "incoming": incoming,
                    "current": ph.develop.ir_meta,
                    "hasForeignCrs": has_foreign_crs,
                    "preservedDescription": preserved_desc,
                    "conflicts": conflicts,
                    "canImport": can_import,
                    "refusalReason": refusal,
                }))
            }
        ),
        cmd!(
            "photo.writeIrXmp",
            "Save IR XMP Metadata",
            [],
            None,
            "{id?, force?: bool} → {ok, path, merged, edition, irMeta} — merges ONLY lcir: properties into the sidecar, keeping dc:description, crs:, and unknown fields untouched; refuses conflicting existing lcir: or foreign edition unless force=true",
            has_active,
            |s, p| {
                const C: &str = "photo.writeIrXmp";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let force = bool_or(p, "force", false);
                let ph = s.catalog.photo(id).ok_or_else(|| bad(C, "no such photo"))?;
                let meta = ph.develop.ir_meta.clone().filter(|m| !m.is_empty()).ok_or_else(|| bad(C, "no IR filter metadata set on this photo"))?;
                if ph.copy_of.is_some() {
                    return Err(bad(C, format!("{} is a virtual copy: its settings live only in the library", ph.file_name)));
                }
                let lightcraft_catalog::Source::File { path: orig } = &ph.source else {
                    return Err(bad(C, "photo has no file on disk"));
                };
                if std::path::Path::new(orig).is_relative() || !std::path::Path::new(orig).is_file() {
                    return Err(bad(C, format!("{}: the original {orig} is missing; no XMP sidecar is written", ph.file_name)));
                }
                let sidecar_path =
                    crate::sidecar::find_sidecar(orig, s.xmp.naming).unwrap_or_else(|| crate::sidecar::sidecar_path(orig, s.xmp.naming));
                let edition = IrEdition::current().slug();
                if sidecar_path.is_file() && !force {
                    let bytes = std::fs::read(&sidecar_path).map_err(|e| bad(C, format!("{}: {e}", sidecar_path.display())))?;
                    let text = String::from_utf8(bytes).map_err(|_| bad(C, format!("{}: sidecar is not UTF-8", sidecar_path.display())))?;
                    let parsed = lightcraft_meta::parse_xmp(&text).map_err(|e| bad(C, format!("{}: {e}", sidecar_path.display())))?;
                    let mut conflicts: Vec<String> = Vec::new();
                    if let Some(existing_lcir) = crate::sidecar::parse_lcir(&parsed) {
                        if let Some(ef) = existing_lcir.filter.as_deref()
                            && !meta.filter.is_empty()
                            && !ef.eq_ignore_ascii_case(&meta.filter)
                        {
                            conflicts.push(format!("existing lcir:filter='{ef}' != '{}'", meta.filter));
                        }
                        if !existing_lcir.layer_order.is_empty() && !meta.layer_order.is_empty() && existing_lcir.layer_order != meta.layer_order {
                            conflicts.push(format!("existing lcir:layerOrder={:?} != {:?}", existing_lcir.layer_order, meta.layer_order));
                        }
                        if let Some(ee) = existing_lcir.edition.as_deref()
                            && ee != edition
                        {
                            conflicts.push(format!("existing lcir:edition='{ee}' != '{edition}'"));
                        }
                    }
                    if crate::crs::has_adjustments(&parsed.properties) && parsed.lc_settings.is_some() {
                        // Safe because we merge ONLY `lcir:*`, never touching `crs:*` or `lc:settings`.
                    }
                    if !conflicts.is_empty() {
                        return Err(bad(
                            C,
                            format!(
                                "refused to overwrite conflicting sidecar {} ({}); pass force: true after review",
                                sidecar_path.display(),
                                conflicts.join("; ")
                            ),
                        ));
                    }
                }
                let merged =
                    crate::sidecar::save_lcir_only(&sidecar_path, &meta, edition).map_err(|e| bad(C, format!("{}: {e}", sidecar_path.display())))?;
                Ok(json!({
                    "ok": true,
                    "path": sidecar_path.display().to_string(),
                    "merged": merged,
                    "edition": edition,
                    "irMeta": meta,
                }))
            }
        ),
        cmd!(
            "photo.importIrXmp",
            "Import Portable IR XMP",
            [],
            None,
            "{id?, applyRecipe?: bool, onConflict?: \"refuse\"|\"acceptIncoming\"|\"keepCurrent\", virtualCopy?: bool} → {ok, id, imported, recipeApplied, conflicts, keptDescription} — imports lcir: metadata from XMP after preview without overwriting dc:description or auto-writing sidecars",
            has_active,
            |s, p| {
                const C: &str = "photo.importIrXmp";
                let src_id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let apply_recipe = bool_or(p, "applyRecipe", false);
                let virtual_copy = bool_or(p, "virtualCopy", false);
                let on_conflict = str_param(p, "onConflict").unwrap_or("refuse");
                if !matches!(on_conflict, "refuse" | "acceptIncoming" | "keepCurrent") {
                    return Err(bad(C, "`onConflict` must be refuse|acceptIncoming|keepCurrent"));
                }
                let ph = s.catalog.photo(src_id).ok_or_else(|| bad(C, "no such photo"))?;
                let lightcraft_catalog::Source::File { path: orig } = &ph.source else {
                    return Err(bad(C, "photo has no file on disk"));
                };
                let Some((packet, from)) = crate::sidecar::read_packet(orig, ph.kind, s.sidecar_lookup(src_id)).map_err(|e| bad(C, e))? else {
                    return Err(bad(C, "no XMP sidecar or embedded XMP packet"));
                };
                let parsed = lightcraft_meta::parse_xmp(&packet).map_err(|e| bad(C, format!("{}: {e}", from.display())))?;
                let Some(incoming) = crate::sidecar::parse_lcir(&parsed) else {
                    return Err(bad(C, "legacy XMP has no lcir: fields to import"));
                };
                let mut conflicts: Vec<String> = Vec::new();
                if let Some(cur) = &ph.develop.ir_meta {
                    if let Some(f) = &incoming.filter
                        && !cur.filter.is_empty()
                        && !cur.filter.eq_ignore_ascii_case(f)
                    {
                        conflicts.push(format!("filter differs (current '{}', incoming '{}')", cur.filter, f));
                    }
                    if !incoming.layer_order.is_empty() && !cur.layer_order.is_empty() && cur.layer_order != incoming.layer_order {
                        conflicts.push("layerOrder differs".into());
                    }
                }
                if !conflicts.is_empty() && on_conflict == "refuse" {
                    return Err(bad(
                        C,
                        format!("XMP import conflict refused ({}); pass onConflict: acceptIncoming or keepCurrent", conflicts.join("; ")),
                    ));
                }
                if on_conflict == "keepCurrent" && !conflicts.is_empty() {
                    return Ok(json!({
                        "ok": true,
                        "id": src_id.0,
                        "imported": false,
                        "recipeApplied": false,
                        "conflicts": conflicts,
                        "keptDescription": ph.meta.caption,
                    }));
                }
                let target_id = if virtual_copy {
                    let vc = s.execute("photo.virtualCopy", &json!({"ids": [src_id.0]}))?;
                    vc.get("ids")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_u64)
                        .map(lightcraft_catalog::PhotoId)
                        .unwrap_or(src_id)
                } else {
                    src_id
                };
                let mut d = (*s.develop_of(target_id).unwrap_or_default()).clone();
                let mut recipe_applied = false;
                if apply_recipe && let Some(rid) = incoming.recipe_id.as_deref() {
                    check_command_allowed(IrEdition::current(), "develop.mixerIrMix", &json!({"mix": rid}))?;
                    let spec = catalog::find_hub_ir_mix(rid).ok_or_else(|| bad(C, format!("unknown or incompatible recipe id `{rid}`")))?;
                    choose_hub_ir_mix(&mut d, spec).map_err(|e| bad(C, e))?;
                    if !d.section_enabled("channelMixer") {
                        d.set_section_enabled("channelMixer", true);
                    }
                    recipe_applied = true;
                }
                d.ir_meta = Some(lightcraft_develop::IrFilterMeta {
                    filter: incoming.filter.clone().unwrap_or_default(),
                    layer_order: incoming.layer_order.clone(),
                    recipe_id: incoming.recipe_id.clone(),
                    recipe_version: incoming.recipe_version.clone(),
                });
                s.set_develop(target_id, d, "Import IR XMP")?;
                s.skip_auto_write = true;
                let kept_desc = s.catalog.photo(target_id).map(|x| x.meta.caption.clone()).unwrap_or_default();
                Ok(json!({
                    "ok": true,
                    "id": target_id.0,
                    "imported": true,
                    "recipeApplied": recipe_applied,
                    "conflicts": conflicts,
                    "keptDescription": kept_desc,
                }))
            }
        ),
        cmd!(
            read "develop.irFoliageMaskEval",
            "Evaluate Foliage Mask (Research)",
            [],
            None,
            "{id?, stage?: \"preMix\"|\"postMix\"|\"both\", regions?: [{name, kind, rect: [x0,y0,x1,y1]}], threshold?: f64, refineEdges?: bool} → research metrics comparing pre-mix vs post-mix uncalibrated broadband foliage heuristic (NOT calibrated NDVI; hidden from UI)",
            has_active,
            |s, p| {
                use lightcraft_pipeline::ir_foliage_mask::{
                    FoliageMaskStage, FoliageRoi, HEURISTIC_NAME, compare_alpha_planes, evaluate_foliage_mask,
                };
                const C: &str = "develop.irFoliageMaskEval";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let stage_str = str_param(p, "stage").unwrap_or("both");
                if !matches!(stage_str, "preMix" | "postMix" | "both") {
                    return Err(bad(C, "`stage` must be preMix|postMix|both"));
                }
                let threshold = opt_finite(p, "threshold", C)?.unwrap_or(0.20) as f32;
                let refine_edges = bool_or(p, "refineEdges", true);
                let rois: Vec<FoliageRoi> = match p.get("regions") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(v) => serde_json::from_value(v.clone()).map_err(|e| bad(C, format!("invalid `regions`: {e}")))?,
                };
                let src = s.source_now(id, crate::SourceLevel::Thumb).map_err(|e| bad(C, e))?;
                let info = s.source_info(id);
                let d = s.develop_of(id).unwrap_or_default();
                let mut wb_img = (*src).clone();
                lightcraft_pipeline::local::white_balance_in(&mut wb_img, &info, &d.effective(), None);
                let pre = evaluate_foliage_mask(
                    &wb_img,
                    &d,
                    info.highlight_clip.as_deref(),
                    FoliageMaskStage::PreMix,
                    threshold,
                    refine_edges,
                    &rois,
                );
                let post = evaluate_foliage_mask(
                    &wb_img,
                    &d,
                    info.highlight_clip.as_deref(),
                    FoliageMaskStage::PostMix,
                    threshold,
                    refine_edges,
                    &rois,
                );
                let (mean_diff, max_diff, changed_frac) = compare_alpha_planes(&pre.alpha, &post.alpha);
                let mut out = json!({
                    "id": id.0,
                    "heuristicName": HEURISTIC_NAME,
                    "isCalibratedNdvi": false,
                    "uiExposed": false,
                    "size": [wb_img.width, wb_img.height],
                    "threshold": threshold,
                    "refineEdges": refine_edges,
                    "preVsPostDiff": {
                        "meanAbsDiff": mean_diff,
                        "maxAbsDiff": max_diff,
                        "changedFractionGt002": changed_frac,
                    },
                });
                if matches!(stage_str, "preMix" | "both") {
                    out["preMix"] = json!({"regions": pre.regions});
                }
                if matches!(stage_str, "postMix" | "both") {
                    out["postMix"] = json!({"regions": post.regions});
                }
                Ok(out)
            }
        ),
        cmd!(
            "merge.irTrichrome",
            "IR Monochrome Trichrome Merge",
            [],
            None,
            "{ids: [r, g, b], filters?: [str, str, str], outputPath, format?: \"tiff16\"|\"dng16\", align?: bool, onMotion?: \"warn\"|\"refuse\", normalizeExposure?: bool} → full-resolution 16-bit aligned overlap export with motion/halo/crop telemetry",
            always,
            |s, p| {
                const C: &str = "merge.irTrichrome";
                check_command_allowed(IrEdition::current(), C, p)?;
                let ids = super::photo_ids(p, C)?.ok_or_else(|| bad(C, "missing `ids` array of exactly 3 photo IDs"))?;
                if ids.len() != 3 {
                    return Err(bad(C, format!("trichrome merge requires exactly 3 frames (got {}); missing or extra frame refused", ids.len())));
                }
                let out_path = str_param(p, "outputPath").ok_or_else(|| bad(C, "missing `outputPath`"))?;
                s.check_write_target(out_path).map_err(|e| bad(C, e))?;
                let format = str_param(p, "format").unwrap_or("tiff16");
                if !matches!(format, "tiff16" | "dng16") {
                    return Err(bad(C, "`format` must be tiff16|dng16"));
                }
                let on_motion = str_param(p, "onMotion").unwrap_or("warn");
                if !matches!(on_motion, "warn" | "refuse") {
                    return Err(bad(C, "`onMotion` must be warn|refuse"));
                }
                let opts = lightcraft_merge::TrichromeOptions {
                    align: bool_or(p, "align", true),
                    refuse_on_motion: on_motion == "refuse",
                    normalize_exposure: bool_or(p, "normalizeExposure", false),
                    ..Default::default()
                };
                let filter_labels: Vec<Option<String>> = p
                    .get("filters")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();

                let t0 = std::time::Instant::now();
                let mut frames_vec: Vec<lightcraft_raster::Rgb32f> = Vec::with_capacity(3);
                let mut exposures: Vec<Option<f64>> = Vec::with_capacity(3);
                let mut ref_meta = lightcraft_meta::Metadata::default();
                let mut ref_color = lightcraft_merge::FrameColor::Linear {
                    to_xyz_d50: lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50).mul(&lightcraft_color::SRGB.to_xyz()),
                };
                for (idx, id) in ids.iter().enumerate() {
                    let ph = s.catalog.photo(*id).ok_or_else(|| bad(C, format!("no such photo {}", id.0)))?;
                    let lightcraft_catalog::Source::File { path } = &ph.source else {
                        return Err(bad(C, format!("photo {} has no file on disk", id.0)));
                    };
                    let bytes = std::fs::read(path).map_err(|e| bad(C, format!("{path}: {e}")))?;
                    if lightcraft_raw::probe(&bytes).is_some() {
                        let mut raw = lightcraft_raw::decode(&bytes).map_err(|e| bad(C, format!("{path}: {e}")))?;
                        let meta = if raw.metadata == lightcraft_meta::Metadata::default() {
                            lightcraft_meta::extract(&bytes)
                        } else {
                            raw.metadata.clone()
                        };
                        let exposure = lightcraft_merge::frame::exif_exposure(&meta).or_else(|| {
                            ph.meta.exposure_time.filter(|t| *t > 0.0 && t.is_finite()).map(|t| {
                                let iso = ph.meta.iso.filter(|i| *i > 0).unwrap_or(100) as f64;
                                let f = ph.meta.aperture.map(f64::from).filter(|n| *n > 0.0 && n.is_finite()).unwrap_or(1.0);
                                (t * iso / (f * f)).log2()
                            })
                        });
                        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
                        let mode = if raw.cpp == 1 && raw.cfa.is_none() {
                            lightcraft_raw::mono_debayer::MonoDebayerMode::MonoRaw
                        } else {
                            lightcraft_raw::mono_debayer::MonoDebayerMode::MonoEqualized
                        };
                        let mopts = lightcraft_raw::mono_debayer::MonoDecodeOptions {
                            mode,
                            equalize: lightcraft_raw::mono_debayer::MonoEqualizeMethod::Global,
                            equalize_strength: 1.0,
                            phase_gains: [1.0; 4],
                            hot_pixels: true,
                            dead_pixels: true,
                            auto_meter: false,
                            preview_max_edge: None,
                        };
                        let (mut img, _diag) =
                            lightcraft_raw::mono_debayer::develop_mono(&raw, &mopts).map_err(|e| bad(C, format!("{path}: {e}")))?;
                        for px in &mut img.data {
                            *px = px.map(|v| v.max(0.0));
                        }
                        let img = img.into_oriented(raw.orientation);
                        exposures.push(exposure);
                        if idx == 1 {
                            ref_meta = meta;
                            ref_color = lightcraft_merge::FrameColor::Linear {
                                to_xyz_d50: lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50)
                                    .mul(&lightcraft_color::SRGB.to_xyz()),
                            };
                        }
                        frames_vec.push(img);
                    } else {
                        let frame = lightcraft_merge::load_frame(&bytes, None, false, true).map_err(|e| bad(C, format!("{path}: {e}")))?;
                        exposures.push(frame.exposure);
                        if idx == 1 {
                            ref_meta = frame.metadata.clone();
                            ref_color = frame.color.clone();
                        }
                        frames_vec.push(frame.image);
                    }
                }
                let Ok(frames_arr): std::result::Result<[lightcraft_raster::Rgb32f; 3], _> = frames_vec.try_into() else {
                    return Err(bad(C, "failed to assemble 3 trichrome frames"));
                };
                let res = lightcraft_merge::merge_trichrome(frames_arr, &opts).map_err(|e| bad(C, e.to_string()))?;
                let (ow, oh) = (res.overlap.width, res.overlap.height);

                let encoded = match format {
                    "tiff16" => {
                        let mut samples = Vec::with_capacity(ow * oh * 3);
                        for px in &res.image.data {
                            for &v in px {
                                let lin = v.clamp(0.0, 1.0);
                                let enc = lightcraft_color::transfer::linear_to_srgb(lin);
                                samples.push((enc.clamp(0.0, 1.0) * 65535.0).round() as u16);
                            }
                        }
                        let img = lightcraft_codecs::EncodeImage::new(ow as u32, oh as u32, 3, lightcraft_codecs::Samples::U16(&samples));
                        lightcraft_codecs::encode_tiff(&img, lightcraft_codecs::TiffCompression::Deflate, &lightcraft_codecs::EncodeMeta::default())
                            .map_err(|e| bad(C, e.to_string()))?
                    }
                    _ => lightcraft_merge::write_linear_dng(
                        &res.image,
                        &ref_color,
                        lightcraft_geom::Orientation::Normal,
                        &ref_meta,
                        0.0,
                        lightcraft_merge::DngSamples::U16,
                        &[],
                    )
                    .map_err(|e| bad(C, e.to_string()))?,
                };
                let dest = std::path::Path::new(out_path);
                if let Some(parent) = dest.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| bad(C, format!("{out_path}: {e}")))?;
                }
                lightcraft_catalog::safe_file::write_atomic(dest, &encoded).map_err(|e| bad(C, format!("{out_path}: {e}")))?;
                let elapsed_ms = t0.elapsed().as_millis() as u64;
                Ok(json!({
                    "ok": true,
                    "outputPath": out_path,
                    "format": format,
                    "bitDepth": 16,
                    "channelOrder": [
                        {"channel": "R", "photoId": ids[0].0, "filter": filter_labels.first().and_then(|x| x.clone())},
                        {"channel": "G", "photoId": ids[1].0, "filter": filter_labels.get(1).and_then(|x| x.clone())},
                        {"channel": "B", "photoId": ids[2].0, "filter": filter_labels.get(2).and_then(|x| x.clone())},
                    ],
                    "exposuresEv": exposures,
                    "alignments": res.alignments,
                    "fullSize": [res.overlap.full_width, res.overlap.full_height],
                    "overlapRect": res.overlap,
                    "croppedSize": [ow, oh],
                    "keptAreaFraction": res.overlap.kept_area_fraction(),
                    "trimmedMarginsPx": res.overlap.trimmed_margins_px,
                    "motionFraction": res.motion_fraction,
                    "edgeFringeScore": res.edge_fringe_score,
                    "haloPixelFraction": res.halo_pixel_fraction,
                    "warnings": res.warnings,
                    "elapsedMs": elapsed_ms,
                    "peakBytes": res.peak_bytes,
                }))
            }
        ),
        cmd!(
            read "develop.uvIrLeakMeasure",
            "Measure UV IR Leakage (Research)",
            [],
            None,
            "{uvId, ir850Id?, alpha?: f64, exposureRatio?: f64, neutralRect?, uvTargetRect?, shadowRect?} → pre-WB linear IR-leak telemetry and calibration safety gate (refuses JPEG, preview-only, mono, mismatched pairs)",
            always,
            |s, p| {
                use lightcraft_pipeline::ir_leak::{LeakFrameMeta, LeakRegions, measure_uv_ir_leak};
                const C: &str = "develop.uvIrLeakMeasure";
                let uv_id = p
                    .get("uvId")
                    .and_then(Value::as_u64)
                    .map(lightcraft_catalog::PhotoId)
                    .ok_or_else(|| bad(C, "missing `uvId`"))?;
                let mut load_linear = |id: lightcraft_catalog::PhotoId| -> Result<(lightcraft_raster::Rgb32f, LeakFrameMeta)> {
                    let (is_raw, preview_only, ev, camera_make, camera_model) = {
                        let ph = s.catalog.photo(id).ok_or_else(|| bad(C, format!("no such photo {}", id.0)))?;
                        let ev = ph.meta.exposure_time.filter(|t| *t > 0.0 && t.is_finite()).map(|t| {
                            let iso = ph.meta.iso.filter(|i| *i > 0).unwrap_or(100) as f64;
                            let f = ph.meta.aperture.map(f64::from).filter(|n| *n > 0.0 && n.is_finite()).unwrap_or(1.0);
                            (t * iso / (f * f)).log2()
                        });
                        (
                            ph.kind == lightcraft_catalog::MediaKind::Raw,
                            ph.preview_only.is_some(),
                            ev,
                            ph.meta.make.clone(),
                            ph.meta.camera.clone(),
                        )
                    };
                    let img = s.source_now(id, crate::SourceLevel::Thumb).map_err(|e| bad(C, e))?;
                    let info = s.source_info(id);
                    let meta = LeakFrameMeta {
                        is_raw,
                        preview_only,
                        is_mono: info.is_mono_source || is_pure_mono_sensor(s, id),
                        camera_make,
                        camera_model,
                        exposure_ev: ev,
                    };
                    Ok(((*img).clone(), meta))
                };
                let (uv_img, uv_meta) = load_linear(uv_id)?;
                let ir_opt = match p.get("ir850Id").and_then(Value::as_u64) {
                    Some(raw_id) => Some(load_linear(lightcraft_catalog::PhotoId(raw_id))?),
                    None => None,
                };
                let alpha = opt_finite(p, "alpha", C)?.unwrap_or(1.0) as f32;
                let exposure_ratio = opt_finite(p, "exposureRatio", C)?;
                let parse_rect = |k: &str| -> Result<Option<[f64; 4]>> {
                    match p.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| bad(C, format!("invalid `{k}`: {e}"))),
                    }
                };
                let regions = LeakRegions {
                    neutral_rect: parse_rect("neutralRect")?,
                    uv_target_rect: parse_rect("uvTargetRect")?,
                    shadow_rect: parse_rect("shadowRect")?,
                };
                let pair = ir_opt.as_ref().map(|(img, meta)| (img, meta));
                let report = measure_uv_ir_leak(&uv_img, &uv_meta, pair, alpha, exposure_ratio, &regions);
                Ok(serde_json::to_value(report).unwrap_or_default())
            }
        ),
        cmd!(
            read "export.irCubePreview",
            "Preview 3D LUT (.cube) Export Audit",
            [],
            None,
            "{id?, size?: 17..65} → spec, included ops, active excluded ops, round-trip OKLab ΔE per zone, tolerance decision, and limitation notice",
            has_active,
            |s, p| {
                const C: &str = "export.irCubePreview";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let size = p.get("size").and_then(Value::as_u64).unwrap_or(33) as usize;
                let src = s.source_now(id, crate::SourceLevel::Thumb).map_err(|e| bad(C, e))?;
                let info = s.source_info(id);
                let d = s.develop_of(id).unwrap_or_default();
                let title = s.catalog.photo(id).map(|ph| ph.file_name.clone()).unwrap_or_else(|| "LightCraft IR".into());
                let (_, report) = lightcraft_pipeline::cube_export::audit_cube_equivalence(&src, &info, &d, size, 512, &title)
                    .map_err(|e| bad(C, e))?;
                Ok(serde_json::to_value(report).unwrap_or_default())
            }
        ),
        cmd!(
            "export.irCube",
            "Export 3D LUT (.cube)",
            [],
            None,
            "{id?, path, size?: 17..65, acknowledgeLimitations?: bool} → writes .cube after auditing equivalence; refuses if out of tolerance or excluded ops are active unless acknowledgeLimitations=true",
            has_active,
            |s, p| {
                const C: &str = "export.irCube";
                let id = match super::photo_id(p, C)? {
                    Some(id) if s.catalog.photo(id).is_some() => id,
                    Some(id) => return Err(bad(C, format!("no such photo {}", id.0))),
                    None => active(s, C)?,
                };
                let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
                s.check_write_target(path).map_err(|e| bad(C, e))?;
                let size = p.get("size").and_then(Value::as_u64).unwrap_or(33) as usize;
                let ack = bool_or(p, "acknowledgeLimitations", false);
                let src = s.source_now(id, crate::SourceLevel::Thumb).map_err(|e| bad(C, e))?;
                let info = s.source_info(id);
                let d = s.develop_of(id).unwrap_or_default();
                let title = s.catalog.photo(id).map(|ph| ph.file_name.clone()).unwrap_or_else(|| "LightCraft IR".into());
                let (cube_text, report) =
                    lightcraft_pipeline::cube_export::audit_cube_equivalence(&src, &info, &d, size, 512, &title).map_err(|e| bad(C, e))?;
                if !report.within_tolerance && !ack {
                    return Err(bad(
                        C,
                        format!("{} Review limitations and pass acknowledgeLimitations: true to export anyway.", report.limitation_notice),
                    ));
                }
                let dest = std::path::Path::new(path);
                if let Some(parent) = dest.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| bad(C, format!("{path}: {e}")))?;
                }
                lightcraft_catalog::safe_file::write_atomic(dest, cube_text.as_bytes()).map_err(|e| bad(C, format!("{path}: {e}")))?;
                Ok(json!({
                    "ok": true,
                    "path": path,
                    "bytes": cube_text.len(),
                    "audit": report,
                }))
            }
        ),
        cmd!(
            read "app.irVersion",
            "IR Build Fingerprint",
            [],
            None,
            "{} → {forkVersion, edition, processLatest, irRenderCacheEpoch, nikonHe, irMixCatalogCount, irMixCatalogDigest, monoPresetsCount, chromeStylesCount, superBlueBasesCount}",
            always,
            |_, _| Ok(ir_build_info())
        ),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    fn mixer(s: &Session) -> lightcraft_develop::ChannelMixer {
        s.develop_of(s.active().unwrap()).unwrap().channel_mixer
    }

    /// The sRGB swap switches the section on, keeps white (rows sum to 100), and one undo restores
    /// the mix and the section's off state; twice gives the default mix back.
    #[test]
    fn srgb_swap_is_one_undo_step_and_twice_is_the_identity() {
        let mut s = Session::with_demo();
        s.execute("develop.sectionEnabled", &json!({"section": "channelMixer", "enabled": false})).unwrap();
        let out = s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        assert!(out.get("mixer").is_some() && out["darker"] == 0.0, "{out}");
        let d = s.develop_of(s.active().unwrap()).unwrap();
        assert!(d.section_enabled("channelMixer"), "the swap switched the section on");
        for r in d.channel_mixer.rows() {
            assert!((r.iter().sum::<f64>() - 100.0).abs() < 1e-4, "{r:?}");
        }
        assert!(d.channel_mixer.blue.red > 140.0, "blue takes mostly from red: {:?}", d.channel_mixer);

        s.execute("edit.undo", &json!({})).unwrap();
        let d = s.develop_of(s.active().unwrap()).unwrap();
        assert!(d.channel_mixer.is_identity() && !d.section_enabled("channelMixer"), "undo restores both");

        s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        assert!(mixer(&s).is_identity(), "{:?}", mixer(&s));
    }

    /// Every named mix runs, keeps white, and is one undo step; an unknown name is refused unchanged.
    #[test]
    fn every_ir_mix_runs_and_undoes() {
        let mut s = Session::with_demo();
        for (_, id, _) in lightcraft_pipeline::ir_swap::IrMix::ALL {
            let out = s.execute("develop.mixerIrMix", &json!({"mix": id})).unwrap();
            let k = 100.0 * 2f64.powf(-out["darker"].as_f64().unwrap());
            for r in mixer(&s).rows() {
                assert!((r.iter().sum::<f64>() - k).abs() < 1e-4, "{id}: {r:?}");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(mixer(&s).is_identity(), "{id}: undo");
        }
        assert!(s.execute("develop.mixerIrMix", &json!({"mix": "nope"})).is_err());
        assert!(s.execute("develop.mixerIrMix", &json!({})).is_err());
        assert!(mixer(&s).is_identity());
    }

    fn set_mixer(s: &mut Session, m: &lightcraft_develop::ChannelMixer) {
        for (row, out) in m.rows().iter().zip(["red", "green", "blue"]) {
            for (v, inp) in row.iter().zip(["red", "green", "blue"]) {
                s.execute("develop.set", &json!({"control": format!("channelMixer.{out}.{inp}"), "value": v})).unwrap();
            }
        }
    }

    fn base() -> lightcraft_develop::ChannelMixer {
        use lightcraft_develop::MixRow;
        lightcraft_develop::ChannelMixer {
            red: MixRow { red: 58.0, ..MixRow::default() },
            green: MixRow { green: 164.0, ..MixRow::default() },
            blue: MixRow { blue: 45.0, ..MixRow::default() },
        }
    }

    /// The owner's bug (2026-11-12): after "Mono from Red" further mixes did nothing. Each click now replaces the IR
    /// mix that is on (applied to the mixer from before the first one), the mix that is on clicked again returns to
    /// that mixer, and every click is one undo step that restores the mixer and the stored IR mix.
    #[test]
    fn mixes_replace_each_other_toggle_off_and_undo() {
        use lightcraft_pipeline::ir_swap::{IrMix, apply_ir_mix};
        let mut s = Session::with_demo();
        set_mixer(&mut s, &base());
        assert_eq!(mixer(&s), base());
        let mut states = vec![(*s.develop_of(s.active().unwrap()).unwrap()).clone()];
        let mono = s.execute("develop.mixerIrMix", &json!({"mix": "monoRed"})).unwrap();
        assert_eq!(mono["irMix"], "monoRed");
        states.push((*s.develop_of(s.active().unwrap()).unwrap()).clone());
        let swap = s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        assert_eq!(mixer(&s), apply_ir_mix(IrMix::SwapRB, &base()).unwrap().0, "the swap of the base, not of mono");
        assert_eq!(swap["irMix"], "swapRB");
        states.push((*s.develop_of(s.active().unwrap()).unwrap()).clone());
        // the sRGB swap button is the same mix: it turns it off
        let off = s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        assert_eq!((mixer(&s), off["irMix"].clone()), (base(), json!(null)));
        assert!(s.develop_of(s.active().unwrap()).unwrap().ir_mix.is_none());
        while let Some(want) = states.pop() {
            s.execute("edit.undo", &json!({})).unwrap();
            let d = s.develop_of(s.active().unwrap()).unwrap();
            assert_eq!((d.channel_mixer, d.ir_mix.clone()), (want.channel_mixer, want.ir_mix.clone()), "undo to {:?}", want.ir_mix);
        }
    }

    /// A slider moved after a mix makes the moved mixer the next mix's starting point.
    #[test]
    fn a_slider_after_a_mix_is_the_next_base() {
        use lightcraft_pipeline::ir_swap::{IrMix, apply_ir_mix};
        let mut s = Session::with_demo();
        s.execute("develop.mixerIrMix", &json!({"mix": "swapRG"})).unwrap();
        s.execute("develop.set", &json!({"control": "channelMixer.green.green", "value": 150.0})).unwrap();
        let moved = mixer(&s);
        let out = s.execute("develop.mixerIrMix", &json!({"mix": "swapRG"})).unwrap();
        assert_eq!(out["irMix"], "swapRG", "a new mix, not the old one turned off");
        assert_eq!(mixer(&s), apply_ir_mix(IrMix::SwapRG, &moved).unwrap().0);
    }

    /// A mix past ±200 % is scaled down, not refused, and says how much darker it came out.
    #[test]
    fn a_mix_past_the_sliders_is_scaled() {
        let mut s = Session::with_demo();
        s.execute("develop.set", &json!({"control": "channelMixer.red.red", "value": 200.0})).unwrap();
        let out = s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        assert!(out["darker"].as_f64().unwrap() > 0.0, "{out}");
        assert!(mixer(&s).rows().iter().flatten().all(|v| v.abs() <= 200.0 + 1e-9));
    }

    #[test]
    fn hub_catalog_recipe_runs_toggles_and_undoes() {
        let mut s = Session::with_demo();
        let out = s.execute("develop.mixerIrMix", &json!({"mix": "own-swap-amber"})).unwrap();
        assert_eq!(out["irMix"], "own-swap-amber");
        assert!(!mixer(&s).is_identity());
        let off = s.execute("develop.mixerIrMix", &json!({"mix": "own-swap-amber"})).unwrap();
        assert_eq!(off["irMix"], json!(null));
        assert!(mixer(&s).is_identity());
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(!mixer(&s).is_identity());
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(mixer(&s).is_identity());
    }

    #[test]
    fn changing_profile_resets_active_swap_and_undoes_together() {
        let mut s = Session::with_demo();
        s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        let pid = s.active().unwrap();
        assert!(!mixer(&s).is_identity());
        assert!(s.develop_of(pid).unwrap().ir_mix.is_some());

        s.execute("develop.profile", &json!({"id": "lc.vivid"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.profile.id, "lc.vivid");
        assert!(d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_none());

        s.execute("edit.undo", &json!({})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.profile.id, "lc.color");
        assert!(!d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_some());
    }

    #[test]
    fn changing_profile_resets_manual_channel_mixer_too() {
        let mut s = Session::with_demo();
        s.execute("develop.set", &json!({"control": "channelMixer.red.blue", "value": 100.0})).unwrap();
        assert!(!mixer(&s).is_identity());
        s.execute("develop.profile", &json!({"id": "lc.vivid"})).unwrap();
        assert!(mixer(&s).is_identity());
    }

    #[test]
    fn same_profile_amount_change_keeps_swap() {
        let mut s = Session::with_demo();
        s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        let swapped = mixer(&s);
        s.execute("develop.profile", &json!({"id": "lc.color", "amount": 80.0})).unwrap();
        let d = s.develop_of(s.active().unwrap()).unwrap();
        assert_eq!(d.profile.amount, 80.0);
        assert_eq!(d.channel_mixer, swapped);
        assert!(d.ir_mix.is_some());
    }

    #[test]
    fn superblue_look_applies_switches_toggles_and_undoes_in_one_step() {
        let mut s = Session::with_demo();
        s.execute("develop.sectionEnabled", &json!({"section": "channelMixer", "enabled": false})).unwrap();

        let out = s.execute("develop.superBlueLook", &json!({"base": "sb-snow-cobalt", "foliage": "red"})).unwrap();
        assert_eq!(out["base"], "sb-snow-cobalt");
        assert_eq!(out["foliage"], "red");
        let pid = s.active().unwrap();
        let d = s.develop_of(pid).unwrap();
        assert!(d.section_enabled("channelMixer"));
        assert!(d.point_colors.is_empty());
        assert!(d.mixer.is_neutral());
        assert_eq!(d.ir_mix.as_ref().and_then(|m| m.foliage.as_deref()), Some("red"));

        // Single undo restores section and settings
        s.execute("edit.undo", &json!({})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert!(!d.section_enabled("channelMixer"));
        assert!(d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_none());
        assert!(d.point_colors.is_empty());

        // Re-apply, switch base without stacking, toggle foliage off, toggle base off
        s.execute("develop.superBlueLook", &json!({"base": "sb-snow-cobalt", "foliage": "red"})).unwrap();
        let switched = s.execute("develop.superBlueLook", &json!({"base": "sb-vivid-gold", "foliage": "pink"})).unwrap();
        assert_eq!(switched["base"], "sb-vivid-gold");
        assert_eq!(switched["foliage"], "pink");
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.ir_mix.as_ref().and_then(|m| m.foliage.as_deref()), Some("pink"));
        assert!(d.point_colors.is_empty());

        let back_to_base = s.execute("develop.superBlueLook", &json!({"base": "sb-vivid-gold", "foliage": "pink"})).unwrap();
        assert_eq!(back_to_base["base"], "sb-vivid-gold");
        assert_eq!(back_to_base["foliage"], "base");
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.ir_mix.as_ref().and_then(|m| m.foliage.as_deref()), None);
        assert!(d.point_colors.is_empty());

        let off = s.execute("develop.superBlueLook", &json!({"base": "sb-vivid-gold", "foliage": "base"})).unwrap();
        assert_eq!(off["base"], json!(null));
        assert!(s.develop_of(pid).unwrap().channel_mixer.is_identity());
        assert!(s.develop_of(pid).unwrap().ir_mix.is_none());
    }

    #[test]
    fn superblue_look_resets_on_profile_change_and_rejects_bad_params() {
        let mut s = Session::with_demo();
        s.execute("develop.superBlueLook", &json!({"base": "sb-vivid-gold", "foliage": "orange"})).unwrap();
        let pid = s.active().unwrap();
        assert_eq!(s.develop_of(pid).unwrap().ir_mix.as_ref().and_then(|m| m.foliage.as_deref()), Some("orange"));

        s.execute("develop.profile", &json!({"id": "lc.vivid"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert!(d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_none());
        assert!(d.point_colors.is_empty());
        assert!(d.mixer.is_neutral());

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.develop_of(pid).unwrap().ir_mix.as_ref().and_then(|m| m.foliage.as_deref()), Some("orange"));

        assert!(s.execute("develop.superBlueLook", &json!({})).is_err());
        assert!(s.execute("develop.superBlueLook", &json!({"base": "nope"})).is_err());
        assert!(s.execute("develop.superBlueLook", &json!({"base": "sb-snow-cobalt", "foliage": "blue"})).is_err());
    }

    #[test]
    fn ir_chrome_look_applies_toggles_and_undoes() {
        use lightcraft_pipeline::ir_chrome::{IrChromeBase, IrChromeFinish, active_chrome_look};

        let mut s = Session::with_demo();
        let pid = s.active().unwrap();
        s.execute("develop.sectionEnabled", &json!({"section": "channelMixer", "enabled": false})).unwrap();
        s.execute("develop.sectionEnabled", &json!({"section": "color", "enabled": false})).unwrap();

        for base in IrChromeBase::ALL {
            let out = s.execute("develop.irChromeLook", &json!({"base": base.id(), "finish": "e6", "rolloff": true})).unwrap();
            assert_eq!(out["base"], base.id());
            assert_eq!(out["finish"], "e6");
            assert_eq!(out["rolloff"], true);
            let d = s.develop_of(pid).unwrap();
            assert!(d.section_enabled("channelMixer"));
            assert!(d.section_enabled("color"));
            assert!(d.section_enabled("light"));
            assert_eq!(active_chrome_look(&d), Some((base, IrChromeFinish::ClassicE6, true)));
        }

        // Toggle active finish back to base, then toggle look off
        let out = s.execute("develop.irChromeLook", &json!({"base": IrChromeBase::Cooling80ANative.id(), "finish": "e6", "rolloff": true})).unwrap();
        assert_eq!(out["finish"], "base");
        assert_eq!(out["rolloff"], true);
        let off =
            s.execute("develop.irChromeLook", &json!({"base": IrChromeBase::Cooling80ANative.id(), "finish": "base", "rolloff": true})).unwrap();
        assert_eq!(off["base"], json!(null));
        assert!(mixer(&s).is_identity());
        assert!(s.develop_of(pid).unwrap().curve.master.is_empty());

        // Undo restores the active base+rolloff
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(active_chrome_look(&s.develop_of(pid).unwrap()), Some((IrChromeBase::Cooling80ANative, IrChromeFinish::MatrixOnly, true)));
    }

    #[test]
    fn ir_chrome_look_clears_on_profile_swap_or_reset() {
        use lightcraft_pipeline::ir_chrome::active_chrome_look;

        let mut s = Session::with_demo();
        let pid = s.active().unwrap();

        // Switching to swapRB clears Chrome finish & roll-off
        s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "e6", "rolloff": true})).unwrap();
        s.execute("develop.mixerSwapRBsRGB", &json!({})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(active_chrome_look(&d), None);
        assert!(d.point_colors.is_empty());
        assert!(d.curve.master.is_empty());

        // Profile change clears Chrome finish & roll-off together
        s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-portrait", "finish": "portrait", "rolloff": true})).unwrap();
        s.execute("develop.profile", &json!({"id": "lc.vivid"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.profile.id, "lc.vivid");
        assert!(d.channel_mixer.is_identity());
        assert!(d.point_colors.is_empty());
        assert!(d.curve.master.is_empty());

        // Resetting channelMixer section clears Chrome finish & roll-off too
        s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "e6", "rolloff": true})).unwrap();
        s.execute("develop.resetSection", &json!({"section": "channelMixer"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(active_chrome_look(&d), None);
        assert!(d.channel_mixer.is_identity());
        assert!(d.point_colors.is_empty());
        assert!(d.curve.master.is_empty());

        // Error handling
        assert!(s.execute("develop.irChromeLook", &json!({"base": "nope"})).is_err());
        assert!(s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "nope"})).is_err());
    }

    #[test]
    fn ir_reset_preserves_contrast_and_color_until_clear_style() {
        let mut s = Session::with_demo();
        let pid = s.active().unwrap();
        // `develop.irReset` resets WB (including wide IR WB & anchor) and mix/finish, while preserving
        // manual Contrast, Vibrance, Saturation, and Look Presets (`IR-06` Action 2; fixes B-01/B-02).
        s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "e6", "rolloff": true})).unwrap();
        s.execute("develop.irChromeStyle", &json!({"style": "true-crimson", "amount": 100.0})).unwrap();
        s.execute("develop.set", &json!({"control": "light.contrast", "value": 31.0})).unwrap();
        s.execute("develop.set", &json!({"control": "color.vibrance", "value": 24.0})).unwrap();
        s.execute("develop.set", &json!({"control": "color.saturation", "value": 18.0})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTemp", "value": -80.0})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTint", "value": 45.0})).unwrap();
        s.execute("develop.irReset", &json!({})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.wb.mode, lightcraft_develop::WbMode::AsShot);
        assert_eq!(d.wb.ir_temp, 0.0);
        assert_eq!(d.wb.ir_tint, 0.0);
        assert!(d.wb.ir_anchor.is_none());
        assert_eq!(d.light.contrast, 31.0, "irReset must preserve manual contrast");
        assert_eq!(d.color.vibrance, 24.0, "irReset must preserve vibrance");
        assert_eq!(d.color.saturation, 18.0, "irReset must preserve saturation");
        assert!(d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_none());
        assert!(d.point_colors.is_empty());
        assert!(d.ir_style.is_some(), "irReset must preserve active Chrome style provenance until Clear Look/Style");

        // `develop.irClearStyle` clears the tweaked Chrome style in one undo step (`IR-06` Action 3; fixes B-11).
        let cleared = s.execute("develop.irClearStyle", &json!({"scope": "chromeStyle"})).unwrap();
        assert_eq!(cleared["changed"], true);
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.light.contrast, 0.0);
        assert_eq!(d.color.vibrance, 0.0);
        assert_eq!(d.color.saturation, 0.0);
        assert!(d.curve.master.is_empty());
        assert!(d.ir_style.is_none());
    }

    #[test]
    fn ir_wb_trim_and_dual_resets_preserve_contrast_and_extreme_anchors() {
        let mut s = Session::with_demo();
        let pid = s.active().unwrap();
        s.execute("develop.set", &json!({"control": "light.contrast", "value": 31.0})).unwrap();
        s.execute("develop.set", &json!({"control": "light.exposure", "value": 0.4})).unwrap();
        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTemp", "value": -195.0})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTint", "value": 12.0})).unwrap();

        // Zero fine offset keeps extreme -195 untouched bit-exactly.
        let untouched = s.develop_of(pid).unwrap();
        let trim0 = s.execute("develop.irWbTrim", &json!({"tempOffset": 0.0, "tintOffset": 0.0})).unwrap();
        assert_eq!(trim0["irTemp"], json!(-195.0));
        assert_eq!(s.develop_of(pid).unwrap().wb.ir_temp.to_bits(), untouched.wb.ir_temp.to_bits());

        // Fine trim records anchor and moves perceptually along swapRB axes.
        let moved = s.execute("develop.irWbTrim", &json!({"deltaTemp": 2.0, "deltaTint": -1.0, "windowTemp": 10.0, "windowTint": 5.0})).unwrap();
        assert!(moved["anchor"].is_array());
        assert!((moved["tempOffset"].as_f64().unwrap() - 2.0).abs() < 1e-6);

        // Action "Clear WB Fine Offset" returns to anchor without touching contrast, exposure, or mixer.
        let off = s.execute("develop.irWbClearOffset", &json!({})).unwrap();
        assert_eq!(off["changed"], true);
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.wb.ir_temp, -195.0);
        assert_eq!(d.wb.ir_tint, 12.0);
        assert_eq!(d.light.contrast, 31.0);
        assert_eq!(d.light.exposure, 0.4);
        assert!(!d.channel_mixer.is_identity());

        // Action "Reset WB Base" resets WB to As Shot without touching contrast, exposure, or mixer.
        let base_reset = s.execute("develop.irWbResetBase", &json!({})).unwrap();
        assert_eq!(base_reset["changed"], true);
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.wb.mode, lightcraft_develop::WbMode::AsShot);
        assert_eq!(d.wb.ir_temp, 0.0);
        assert!(d.wb.ir_anchor.is_none());
        assert_eq!(d.light.contrast, 31.0);
        assert_eq!(d.light.exposure, 0.4);
        assert!(!d.channel_mixer.is_identity());

        // `app.irVersion` and `library.info["irBuild"]` agree.
        let ver = s.execute("app.irVersion", &json!({})).unwrap();
        let lib = s.execute("library.info", &json!({})).unwrap();
        assert_eq!(ver, lib["irBuild"]);
        assert_eq!(ver["irMixCatalogCount"], 62);
        assert_eq!(ver["irRenderCacheEpoch"], 1);
    }

    #[test]
    fn ir_clear_style_clears_mono_look_and_preserves_manual_contrast_without_preset() {
        let mut s = Session::with_demo();
        let pid = s.active().unwrap();
        s.execute("develop.set", &json!({"control": "light.contrast", "value": 27.0})).unwrap();
        s.execute("develop.treatment", &json!({"bw": true})).unwrap();
        s.execute("develop.irClearStyle", &json!({"scope": "monoLook"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.treatment, lightcraft_develop::Treatment::Color);
        assert_eq!(d.light.contrast, 27.0, "manual contrast survives clearing manual B&W treatment");

        // Preset-backed mono look resets preset tone/grain/mono/treatment cleanly.
        s.execute("mono.applyLook", &json!({"id": "mono-silver-halide"})).unwrap();
        assert!(s.develop_of(pid).unwrap().ir_style.is_some());
        s.execute("develop.irClearStyle", &json!({"scope": "monoLook"})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.treatment, lightcraft_develop::Treatment::Color);
        assert!(d.mono.is_default());
        assert!(d.ir_style.is_none());
        assert_eq!(d.light.contrast, 0.0);
    }

    #[test]
    fn ir_chrome_neutral_refuses_demo_without_camera_matrices_and_mixer_ir_mix_accepts_chrome() {
        let mut s = Session::with_demo();
        let err = s.execute("develop.irChromeNeutral", &json!({})).unwrap_err();
        assert!(err.to_string().contains("camera colour matrices") || err.to_string().contains("RAW"), "{err}");

        let out = s.execute("develop.mixerIrMix", &json!({"mix": "own-aerochrome-e6-standard"})).unwrap();
        assert_eq!(out["irMix"], "own-aerochrome-e6-standard");
        assert!(!mixer(&s).is_identity());
    }

    #[test]
    fn wb_pick_and_display_axes_handle_channel_permutations_and_mixer_pick_keeps_superblue() {
        use lightcraft_pipeline::ir_superblue::{SuperBlueBase, SuperBlueFoliage, active_superblue_look};
        use lightcraft_pipeline::local::{active_channel_permutation, ir_wb_from_display, ir_wb_to_display};

        let mut s = Session::with_demo();
        let pid = s.active().unwrap();

        // 1. Channel permutation round-trips perceptual Temp/Tint across all 6 permutations
        for (mix, want_perm) in
            [("swapRB", [2, 1, 0]), ("swapRG", [1, 0, 2]), ("swapGB", [0, 2, 1]), ("rotateRGB", [2, 0, 1]), ("rotateRBG", [1, 2, 0])]
        {
            s.execute("develop.mixerIrMix", &json!({"mix": mix})).unwrap();
            let d = s.develop_of(pid).unwrap();
            assert_eq!(active_channel_permutation(&d), want_perm, "{mix}");
            let (ir_t, ir_ti) = ir_wb_from_display(-65.0, -105.0, want_perm);
            let (back_t, back_ti) = ir_wb_to_display(ir_t, ir_ti, want_perm);
            assert!((back_t - -65.0).abs() < 1e-4 && (back_ti - -105.0).abs() < 1e-4, "{mix}: ({back_t}, {back_ti})");
            s.execute("develop.mixerIrMix", &json!({"mix": mix})).unwrap();
        }

        // 2. `develop.mixerNeutralPick` preserves active SuperBlue base and foliage
        s.execute("develop.superBlueLook", &json!({"base": "sb-vivid-gold", "foliage": "orange"})).unwrap();
        s.execute("develop.mixerNeutralPick", &json!({"x": 0.5, "y": 0.25})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(
            active_superblue_look(&d),
            Some((SuperBlueBase::VividGold, SuperBlueFoliage::BrightOrange)),
            "mixerNeutralPick must preserve active SuperBlue base and foliage"
        );
        assert!(!d.ir_mix.as_ref().unwrap().base.is_identity(), "neutralized pre-mix base stored in ir_mix.base");
    }

    #[test]
    fn ir_chrome_neutral_writes_ir_wb_on_lc_color_and_kelvin_on_dcp() {
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        use lightcraft_pipeline::SourceInfo;

        let dir = std::env::temp_dir().join(format!("lc-ir-chrome-neutral-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut s = Session::new();
        let pid = s.catalog.alloc_photo_id();
        let mut ph =
            Photo::new(pid, Source::File { path: dir.join("DSC_0014.NEF").to_string_lossy().into() }, "DSC_0014.NEF", "NEF", 64, 64, "2026-12-01");
        ph.kind = MediaKind::Raw;
        ph.meta.make = "NIKON CORPORATION".into();
        ph.meta.camera = "NIKON Z f".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let info = SourceInfo { raw: true, relative_wb: false, as_shot_temp: 5100.0, as_shot_tint: 18.0, ..Default::default() };
        let img = std::sync::Arc::new(lightcraft_raster::Rgb32f::filled(64, 64, [0.42, 0.36, 1.12]));
        s.media.insert_source(pid, crate::SourceLevel::Thumb, crate::media::DecodedSource::new(img, Some(info)));

        // On default `lc.color`, `develop.irChromeNeutral` writes wide `wb.ir_temp` / `wb.ir_tint`
        let out = s.execute("develop.irChromeNeutral", &json!({"base": "own-aerochrome-e6-standard"})).unwrap();
        assert_eq!(out["calibrated"], true);
        assert!(out["irTemp"].as_f64().unwrap().abs() > 0.1 || out["irTint"].as_f64().unwrap().abs() > 0.1, "{out}");
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.wb.temp, 5100.0);
        assert_eq!(d.wb.tint, 18.0);
        assert!((d.wb.ir_temp - out["irTemp"].as_f64().unwrap()).abs() < 1e-6);
        assert!((d.wb.ir_tint - out["irTint"].as_f64().unwrap()).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ir_mix_params_adjust_strength_luma_and_undo_in_one_step() {
        let mut s = Session::with_demo();
        assert!(s.execute("develop.irMixParams", &json!({"strength": 50.0})).is_err(), "no active mix");
        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        let out = s.execute("develop.irMixParams", &json!({"strength": 35.0, "preserveLuminance": true})).unwrap();
        assert_eq!(out["strength"], 35.0);
        assert_eq!(out["preserveLuminance"], true);
        let d = s.develop_of(s.active().unwrap()).unwrap();
        assert_eq!(d.ir_mix.as_ref().map(|m| (m.strength, m.preserve_luminance)), Some((35.0, true)));
        s.execute("edit.undo", &json!({})).unwrap();
        let d = s.develop_of(s.active().unwrap()).unwrap();
        assert_eq!(d.ir_mix.as_ref().map(|m| (m.strength, m.preserve_luminance)), Some((100.0, false)));
    }

    #[test]
    fn channel_clip_is_style_invariant_and_reports_source_plane() {
        let mut s = Session::with_demo();
        let id = s.active().unwrap();
        let base = s.execute("photo.channelClip", &json!({"id": id.0})).unwrap();
        assert_eq!(base["measuredOn"], "renderedImage");
        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        s.execute("develop.irChromeStyle", &json!({"style": "nuclear-magenta", "amount": 100.0})).unwrap();
        s.execute("develop.set", &json!({"control": "light.contrast", "value": 60.0})).unwrap();
        let after = s.execute("photo.channelClip", &json!({"id": id.0})).unwrap();
        assert_eq!(base["channels"], after["channels"]);
        assert_eq!(base["measuredOn"], after["measuredOn"]);
        assert_eq!(base["summary"], after["summary"]);
    }

    #[test]
    fn selection_list_round_trips_without_foreign_edits_and_protects_originals() {
        use lightcraft_catalog::{Op, Photo, Source};
        let dir = std::env::temp_dir().join(format!("lc-sel-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw_a = dir.join("a.png");
        let raw_b = dir.join("b.png");
        let make_png = |rgba: [u8; 4]| {
            let mut img = lightcraft_raster::Rgba8::new(8, 8);
            img.data.fill(rgba);
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&img), &lightcraft_codecs::EncodeMeta::default()).unwrap()
        };
        std::fs::write(&raw_a, make_png([120, 140, 160, 255])).unwrap();
        std::fs::write(&raw_b, make_png([160, 120, 140, 255])).unwrap();

        let mut s1 = Session::new().with_fs();
        s1.open_library(dir.join("lib1"), false).unwrap();
        let add = |s: &mut Session, p: &std::path::Path, name: &str| {
            let id = s.catalog.alloc_photo_id();
            let ph = Photo::new(id, Source::File { path: p.to_string_lossy().into() }, name, "PNG", 8, 8, "2026-12-29");
            s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
            id
        };
        let a = add(&mut s1, &raw_a, "a.png");
        let b = add(&mut s1, &raw_b, "b.png");
        s1.execute("library.select", &json!({"ids": [a.0]})).unwrap();
        s1.execute("develop.set", &json!({"control": "light.exposure", "value": 1.75})).unwrap();
        s1.execute("library.select", &json!({"ids": [a.0, b.0]})).unwrap();

        // Refuses overwriting a catalog photo.
        assert!(s1.execute("library.exportSelectionList", &json!({"path": raw_a.to_string_lossy()})).is_err());

        let list_path = dir.join("picks.json");
        let exp = s1.execute("library.exportSelectionList", &json!({"path": list_path.to_string_lossy()})).unwrap();
        assert_eq!(exp["count"], 2);
        let text = std::fs::read_to_string(&list_path).unwrap();
        assert!(!text.contains("exposure") && !text.contains("develop"), "selection list must carry zero DevelopSettings");

        // Second library imports the list cleanly with zero foreign develop edits.
        let mut s2 = Session::new().with_fs();
        s2.open_library(dir.join("lib2"), false).unwrap();
        let imp = s2.execute("library.importSelectionList", &json!({"path": list_path.to_string_lossy()})).unwrap();
        assert_eq!(imp["imported"], 2);
        let sel_ids = s2.selected();
        assert_eq!(sel_ids.len(), 2);
        for pid in sel_ids {
            assert_eq!(*s2.develop_of(pid).unwrap(), lightcraft_develop::DevelopSettings::default());
        }
        s2.close_library().unwrap();
        drop(s2);
        let mut s3 = Session::new().with_fs();
        s3.open_library(dir.join("lib2"), false).unwrap();
        assert_eq!(s3.selected().len(), 2, "selection must persist across library reopen");
        drop(s3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn superblue_auto_gates_on_confirmed_tags_and_blocks_conflicts_or_mono() {
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        let mut s = Session::new();
        let mut add = |name: &str, kws: &[&str]| {
            let id = s.catalog.alloc_photo_id();
            let mut ph = Photo::new(id, Source::Demo { scene: 0 }, name, "ORF", 64, 64, "2026-12-29");
            ph.kind = MediaKind::Raw;
            ph.meta.keywords = kws.iter().map(|k| k.to_string()).collect();
            s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
            id
        };
        let untagged = add("u.orf", &[]);
        let conflict = add("c.orf", &["superblue", "590nm"]);
        let confirmed = add("ok.orf", &["superblue"]);

        s.execute("library.select", &json!({"ids": [untagged.0]})).unwrap();
        assert!(s.execute("develop.superBlueAuto", &json!({})).is_err());

        s.execute("library.select", &json!({"ids": [conflict.0]})).unwrap();
        assert!(s.execute("develop.superBlueAuto", &json!({})).is_err());

        s.execute("library.select", &json!({"ids": [confirmed.0]})).unwrap();
        let out = s.execute("develop.superBlueAuto", &json!({"base": "sb-snow-cobalt"})).unwrap();
        assert_eq!(out["base"], "sb-snow-cobalt");
        assert_eq!(out["tagStatus"]["confirmed"], true);

        // Pure mono sensor debayer mode blocks both superBlueAuto and colour swaps.
        s.execute("debayer.set", &json!({"mode": "monoRaw"})).unwrap();
        assert!(s.execute("develop.superBlueAuto", &json!({})).is_err());
        assert!(s.execute("develop.mixerSwapRBsRGB", &json!({})).is_err());
    }

    #[test]
    fn stage_e_ir18_dual_pickers_and_conflict_safe_lcir_xmp() {
        use lightcraft_catalog::{Op, Photo, Source};
        use lightcraft_pipeline::SourceInfo;

        let dir = std::env::temp_dir().join(format!("lc-stage-e-ir18-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let img_path = dir.join("sample.png");
        let mut rgba = lightcraft_raster::Rgba8::new(32, 32);
        rgba.data.fill([180, 120, 90, 255]);
        let png = lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&rgba), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(&img_path, png).unwrap();

        let xmp_path = dir.join("sample.xmp");
        let foreign_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:vendor="https://example.org/custom/1.0/"
    crs:Exposure2012="+0.50"
    vendor:KeepMe="orig-vendor-val">
   <dc:description>
    <rdf:Alt><rdf:li xml:lang="x-default">Keep photographer caption</rdf:li></rdf:Alt>
   </dc:description>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
        std::fs::write(&xmp_path, foreign_xmp).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let mut ph = Photo::new(pid, Source::File { path: img_path.to_string_lossy().into() }, "sample.png", "PNG", 32, 32, "2026-12-29");
        ph.meta.caption = "Keep photographer caption".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let info = SourceInfo { raw: false, relative_wb: true, as_shot_temp: 6500.0, as_shot_tint: 0.0, ..Default::default() };
        let src_img = std::sync::Arc::new(lightcraft_raster::Rgb32f::filled(32, 32, [0.45, 0.30, 0.18]));
        s.media.insert_source(pid, crate::SourceLevel::Thumb, crate::media::DecodedSource::new(src_img, Some(info.clone())));

        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        let wb = s.execute("develop.wbPick", &json!({"x": 0.5, "y": 0.5})).unwrap();
        assert_eq!(wb["sampledStage"], "preMixSource");
        assert_eq!(wb["rawHighlightClipped"], false);
        let mx = s.execute("develop.mixerNeutralPick", &json!({"x": 0.5, "y": 0.5})).unwrap();
        assert_eq!(mx["sampledStage"], "postWbMixer");
        assert_eq!(mx["rawHighlightClipped"], false);

        // Blown white source photo on disk triggers clip warnings on both pickers.
        let blown_path = dir.join("blown.png");
        let mut white = lightcraft_raster::Rgba8::new(32, 32);
        white.data.fill([255, 255, 255, 255]);
        let white_png =
            lightcraft_codecs::encode_png(&lightcraft_codecs::EncodeImage::rgba8(&white), &lightcraft_codecs::EncodeMeta::default()).unwrap();
        std::fs::write(&blown_path, white_png).unwrap();
        let bid = s.catalog.alloc_photo_id();
        let bph = Photo::new(bid, Source::File { path: blown_path.to_string_lossy().into() }, "blown.png", "PNG", 32, 32, "2026-12-29");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(bph) }).unwrap();
        s.execute("library.select", &json!({"ids": [bid.0]})).unwrap();
        let wb_clip = s.execute("develop.wbPick", &json!({"x": 0.5, "y": 0.5})).unwrap();
        let mx_clip = s.execute("develop.mixerNeutralPick", &json!({"x": 0.5, "y": 0.5})).unwrap();
        assert_eq!(wb_clip["rawHighlightClipped"], true, "{wb_clip}");
        assert_eq!(wb_clip["neutralRecoveryImpossible"], true, "{wb_clip}");
        assert_eq!(mx_clip["rawHighlightClipped"], true, "{mx_clip}");
        assert_eq!(mx_clip["neutralRecoveryImpossible"], true, "{mx_clip}");
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();
        let _ = info;

        // Setting ir_meta must not change the render hash.
        let h_before = s.develop_of(pid).unwrap().hash64();
        s.execute("photo.setIrMeta", &json!({"id": pid.0, "filter": "OG590", "layerOrder": ["OG590", "FullSpectrum"], "recipeId": "swapRB"}))
            .unwrap();
        let h_after = s.develop_of(pid).unwrap().hash64();
        assert_eq!(h_before, h_after, "ir_meta must never alter DevelopSettings::hash64()");

        // Write lcir: into foreign XMP sidecar and verify foreign fields survive verbatim.
        s.execute("photo.writeIrXmp", &json!({"id": pid.0})).unwrap();
        let written = std::fs::read_to_string(&xmp_path).unwrap();
        assert!(written.contains("Keep photographer caption"));
        assert!(written.contains("Exposure2012"));
        assert!(written.contains("orig-vendor-val"));
        assert!(written.contains("lcir:filter") && written.contains("OG590"));

        // Rewrite sidecar with another edition marker -> writeIrXmp refuses without force.
        let foreign_ed = written.replace("<lcir:edition>ir</lcir:edition>", "<lcir:edition>irchrome</lcir:edition>");
        assert_ne!(foreign_ed, written, "expected <lcir:edition>ir</lcir:edition> in:\n{written}");
        std::fs::write(&xmp_path, &foreign_ed).unwrap();
        assert!(s.execute("photo.writeIrXmp", &json!({"id": pid.0})).is_err(), "cross-edition overwrite must be refused");

        // Preview sees edition conflict without altering develop state.
        let prev = s.execute("photo.previewIrXmp", &json!({"id": pid.0})).unwrap();
        assert_eq!(prev["canImport"], true);
        assert!(!prev["conflicts"].as_array().unwrap().is_empty());

        // Local change causes conflict on importIrXmp -> refuse vs acceptIncoming.
        s.execute("photo.setIrMeta", &json!({"id": pid.0, "filter": "Hoya R72", "layerOrder": ["R72"]})).unwrap();
        assert!(s.execute("photo.importIrXmp", &json!({"id": pid.0, "onConflict": "refuse"})).is_err());
        let imp = s.execute("photo.importIrXmp", &json!({"id": pid.0, "onConflict": "acceptIncoming"})).unwrap();
        assert_eq!(imp["imported"], true);
        assert_eq!(imp["keptDescription"], "Keep photographer caption");
        assert_eq!(s.develop_of(pid).unwrap().ir_meta.as_ref().map(|m| m.filter.as_str()), Some("OG590"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_e_ir19_foliage_mask_is_pre_mix_invariant_and_hidden() {
        use lightcraft_catalog::{Op, Photo, Source};
        use lightcraft_pipeline::SourceInfo;

        let mut s = Session::new();
        let pid = s.catalog.alloc_photo_id();
        let ph = Photo::new(pid, Source::Demo { scene: 0 }, "roi.png", "PNG", 64, 64, "2026-12-29");
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let img = lightcraft_raster::Rgb32f::from_fn(64, 64, |x, y| {
            if y < 24 {
                [0.08, 0.14, 0.50]
            } else if x < 32 {
                [0.65, 0.25, 0.12]
            } else if x < 48 {
                [0.58, 0.34, 0.22]
            } else {
                [1.0, 1.0, 1.0]
            }
        });
        let info = SourceInfo { raw: false, relative_wb: true, ..Default::default() };
        s.media.insert_source(pid, crate::SourceLevel::Thumb, crate::media::DecodedSource::new(std::sync::Arc::new(img), Some(info)));

        let rois = json!([
            {"name": "sky", "kind": "sky", "rect": [0.05, 0.05, 0.95, 0.30]},
            {"name": "foliage", "kind": "foliage", "rect": [0.05, 0.45, 0.45, 0.95]},
            {"name": "skin", "kind": "skin", "rect": [0.52, 0.45, 0.72, 0.95]},
        ]);
        let r0 = s.execute("develop.irFoliageMaskEval", &json!({"id": pid.0, "stage": "both", "regions": rois})).unwrap();
        assert_eq!(r0["isCalibratedNdvi"], false);
        assert_eq!(r0["uiExposed"], false);
        assert_eq!(r0["heuristicName"], "uncalibrated_broadband_foliage_ratio");

        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        let r1 = s.execute("develop.irFoliageMaskEval", &json!({"id": pid.0, "stage": "both", "regions": rois})).unwrap();
        assert_eq!(r0["preMix"], r1["preMix"], "pre-mix mask must stay invariant across channel permutations");
        assert_ne!(r0["postMix"], r1["postMix"], "post-mix mask shifts under swapRB");
        assert!(r1["preVsPostDiff"]["maxAbsDiff"].as_f64().unwrap() > 0.05);
    }

    #[test]
    fn stage_e_ir20_trichrome_exports_16bit_and_enforces_gates() {
        use crate::ir_edition::{IrEdition, check_command_allowed};
        use lightcraft_catalog::{Op, Photo, Source};

        assert!(check_command_allowed(IrEdition::IrChrome, "merge.irTrichrome", &json!({})).is_err());

        let dir = std::env::temp_dir().join(format!("lc-stage-e-ir20-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let make_gray_png = |name: &str, bias: u16| {
            let p = dir.join(name);
            let mut px = Vec::with_capacity(64 * 48);
            for y in 0..48usize {
                for x in 0..64usize {
                    let chk = (((x / 8) + (y / 8)) % 2) as u16;
                    px.push(12000 + chk * 22000 + bias);
                }
            }
            let img = lightcraft_codecs::EncodeImage::new(64, 48, 1, lightcraft_codecs::Samples::U16(&px));
            let bytes = lightcraft_codecs::encode_png(&img, &lightcraft_codecs::EncodeMeta::default()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let p_r = make_gray_png("r.png", 4000);
        let p_g = make_gray_png("g.png", 1500);
        let p_b = make_gray_png("b.png", 0);

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let mut add = |p: &std::path::Path, name: &str| {
            let id = s.catalog.alloc_photo_id();
            let ph = Photo::new(id, Source::File { path: p.to_string_lossy().into() }, name, "PNG", 64, 48, "2026-12-29");
            s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
            id
        };
        let r_id = add(&p_r, "r.png");
        let g_id = add(&p_g, "g.png");
        let b_id = add(&p_b, "b.png");

        // <3 frames must be refused.
        let missing = dir.join("missing.tif");
        assert!(s.execute("merge.irTrichrome", &json!({"ids": [r_id.0, g_id.0], "outputPath": missing.to_string_lossy()})).is_err());

        let tif_out = dir.join("tri.tif");
        let res_tif = s
            .execute(
                "merge.irTrichrome",
                &json!({"ids": [r_id.0, g_id.0, b_id.0], "filters": ["R", "G", "B"], "outputPath": tif_out.to_string_lossy(), "format": "tiff16"}),
            )
            .unwrap();
        assert_eq!(res_tif["bitDepth"], 16);
        assert!(res_tif["keptAreaFraction"].as_f64().unwrap() > 0.9);
        assert!(tif_out.is_file() && std::fs::metadata(&tif_out).unwrap().len() > 256);

        let dng_out = dir.join("tri.dng");
        let res_dng = s
            .execute("merge.irTrichrome", &json!({"ids": [r_id.0, g_id.0, b_id.0], "outputPath": dng_out.to_string_lossy(), "format": "dng16"}))
            .unwrap();
        assert_eq!(res_dng["bitDepth"], 16);
        assert!(dng_out.is_file() && lightcraft_raw::probe(&std::fs::read(&dng_out).unwrap()).is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_e_ir22_paired_linear_dng_calibrates_and_gates_oversubtraction() {
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        use lightcraft_pipeline::SourceInfo;

        let dir = std::env::temp_dir().join(format!("lc-stage-e-ir22-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let linear_color = lightcraft_merge::FrameColor::Linear {
            to_xyz_d50: lightcraft_color::bradford(lightcraft_color::D65, lightcraft_color::D50).mul(&lightcraft_color::SRGB.to_xyz()),
        };
        let meta_cam = |model: &str, shutter: f64| lightcraft_meta::Metadata {
            make: Some("TestMake".into()),
            model: Some(model.into()),
            exposure_time: Some(shutter),
            f_number: Some(4.0),
            iso: Some(100),
            ..Default::default()
        };
        let write_pair_dng = |name: &str, img: &lightcraft_raster::Rgb32f, meta: &lightcraft_meta::Metadata| {
            let bytes = lightcraft_merge::write_linear_dng(
                img,
                &linear_color,
                lightcraft_geom::Orientation::Normal,
                meta,
                0.0,
                lightcraft_merge::DngSamples::U16,
                &[],
            )
            .unwrap();
            let p = dir.join(name);
            std::fs::write(&p, &bytes).unwrap();
            let decoded = lightcraft_raw::decode(&bytes).unwrap();
            (p, decoded.develop(lightcraft_raw::Method::Bilinear).unwrap())
        };

        // Scene 1: checkerboard + IR leakage stronger in R than B, with useful UV signal in B.
        let ir1 = lightcraft_raster::Rgb32f::from_fn(48, 48, |x, y| {
            let pat = 0.05 + 0.07 * (((x / 6) + (y / 6)) % 2) as f32;
            [pat * 1.4, pat * 1.0, pat * 0.6]
        });
        let uv1 = lightcraft_raster::Rgb32f::from_fn(48, 48, |x, y| {
            let pat = 0.05 + 0.07 * (((x / 6) + (y / 6)) % 2) as f32;
            [pat * 1.4 + 0.02, pat * 1.0 + 0.14, pat * 0.6 + 0.45]
        });
        // Held-out Scene 2: diagonal stripe geometry, different UV/IR ratio.
        let ir2 = lightcraft_raster::Rgb32f::from_fn(48, 48, |x, y| {
            let pat = 0.04 + 0.08 * (((x + y) / 8) % 2) as f32;
            [pat * 1.35, pat * 0.95, pat * 0.55]
        });
        let uv2 = lightcraft_raster::Rgb32f::from_fn(48, 48, |x, y| {
            let pat = 0.04 + 0.08 * (((x + y) / 8) % 2) as f32;
            [pat * 1.35 + 0.03, pat * 0.95 + 0.18, pat * 0.55 + 0.50]
        });

        let m_same = meta_cam("TestCam", 0.1);
        let m_other = meta_cam("OtherCam", 0.1);
        let (p_uv1, d_uv1) = write_pair_dng("s1_uv.dng", &uv1, &m_same);
        let (p_ir1, d_ir1) = write_pair_dng("s1_ir850.dng", &ir1, &m_same);
        let (p_uv2, d_uv2) = write_pair_dng("s2_uv.dng", &uv2, &m_same);
        let (p_ir2, d_ir2) = write_pair_dng("s2_ir850.dng", &ir2, &m_same);
        let (p_other, d_other) = write_pair_dng("other_ir850.dng", &ir1, &m_other);

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let mut add_raw = |p: &std::path::Path, name: &str, m: &lightcraft_meta::Metadata, img: lightcraft_raster::Rgb32f| {
            let id = s.catalog.alloc_photo_id();
            let mut ph = Photo::new(id, Source::File { path: p.to_string_lossy().into() }, name, "DNG", 48, 48, "2026-12-29");
            ph.kind = MediaKind::Raw;
            ph.meta.make = m.make.clone().unwrap_or_default();
            ph.meta.camera = m.model.clone().unwrap_or_default();
            ph.meta.exposure_time = m.exposure_time;
            ph.meta.aperture = m.f_number.map(|v| v as f32);
            ph.meta.iso = m.iso;
            s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
            let info = SourceInfo { raw: true, relative_wb: false, ..Default::default() };
            s.media.insert_source(id, crate::SourceLevel::Thumb, crate::media::DecodedSource::new(std::sync::Arc::new(img), Some(info)));
            id
        };
        let uv1_id = add_raw(&p_uv1, "s1_uv.dng", &m_same, d_uv1);
        let ir1_id = add_raw(&p_ir1, "s1_ir850.dng", &m_same, d_ir1);
        let uv2_id = add_raw(&p_uv2, "s2_uv.dng", &m_same, d_uv2);
        let ir2_id = add_raw(&p_ir2, "s2_ir850.dng", &m_same, d_ir2);
        let other_id = add_raw(&p_other, "other_ir850.dng", &m_other, d_other);

        let cal = s.execute("develop.uvIrLeakMeasure", &json!({"uvId": uv1_id.0, "ir850Id": ir1_id.0, "alpha": 1.0})).unwrap();
        assert_eq!(cal["calibrated"], true, "{cal}");
        assert_eq!(cal["recommendedEnabled"], true, "{cal}");

        let held_out = s.execute("develop.uvIrLeakMeasure", &json!({"uvId": uv2_id.0, "ir850Id": ir2_id.0, "alpha": 1.0})).unwrap();
        assert_eq!(held_out["calibrated"], true, "{held_out}");
        assert_eq!(held_out["recommendedEnabled"], true, "{held_out}");

        let over = s.execute("develop.uvIrLeakMeasure", &json!({"uvId": ir1_id.0, "ir850Id": ir1_id.0, "alpha": 1.5})).unwrap();
        assert_eq!(over["calibrated"], true, "{over}");
        assert_eq!(over["recommendedEnabled"], false, "over-subtraction must turn correction OFF: {over}");

        let mismatch_cam = s.execute("develop.uvIrLeakMeasure", &json!({"uvId": uv1_id.0, "ir850Id": other_id.0})).unwrap();
        assert_eq!(mismatch_cam["correctionAvailable"], false, "{mismatch_cam}");

        let mismatch_scene = s.execute("develop.uvIrLeakMeasure", &json!({"uvId": uv1_id.0, "ir850Id": ir2_id.0})).unwrap();
        assert_eq!(mismatch_scene["correctionAvailable"], false, "{mismatch_scene}");

        if let Some(out_path) = std::env::var_os("LC_STAGE_E_IR22_OUT") {
            let report = json!({
                "scene1Calibration": cal,
                "scene2HeldOut": held_out,
                "overSubtractionAutoOff": over,
                "cameraMismatchRejected": mismatch_cam,
                "sceneMismatchRejected": mismatch_scene,
            });
            if let Some(parent) = std::path::Path::new(&out_path).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(out_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_e_ir23_cube_export_refuses_without_ack_when_excluded_ops_or_out_of_tolerance() {
        let dir = std::env::temp_dir().join(format!("lc-stage-e-ir23-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let ph = lightcraft_catalog::Photo::new(pid, lightcraft_catalog::Source::Demo { scene: 0 }, "grad.png", "PNG", 32, 32, "2026-12-29");
        s.catalog.apply(lightcraft_catalog::Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let grad = lightcraft_raster::Rgb32f::from_fn(32, 32, |x, y| [x as f32 / 31.0, y as f32 / 31.0, 0.5]);
        let info = lightcraft_pipeline::SourceInfo { raw: false, relative_wb: true, ..Default::default() };
        s.media.insert_source(pid, crate::SourceLevel::Thumb, crate::media::DecodedSource::new(std::sync::Arc::new(grad), Some(info)));

        s.execute("develop.mixerIrMix", &json!({"mix": "swapRB"})).unwrap();
        s.execute("develop.set", &json!({"control": "grain.amount", "value": 35.0})).unwrap();

        let prev = s.execute("export.irCubePreview", &json!({"id": pid.0, "size": 17})).unwrap();
        assert_eq!(prev["withinTolerance"], false, "grain is an excluded spatial op: {prev}");
        assert!(!prev["activeExcludedOperations"].as_array().unwrap().is_empty(), "{prev}");

        let cube_path = dir.join("out.cube");
        assert!(
            s.execute("export.irCube", &json!({"id": pid.0, "path": cube_path.to_string_lossy(), "size": 17, "acknowledgeLimitations": false}))
                .is_err(),
            "must refuse save without acknowledgeLimitations=true"
        );
        assert!(!cube_path.exists());

        let saved = s
            .execute("export.irCube", &json!({"id": pid.0, "path": cube_path.to_string_lossy(), "size": 17, "acknowledgeLimitations": true}))
            .unwrap();
        assert_eq!(saved["ok"], true);
        let text = std::fs::read_to_string(&cube_path).unwrap();
        assert!(text.contains("LUT_3D_SIZE 17") && text.contains("DOMAIN_MIN") && text.contains("DOMAIN_MAX"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
