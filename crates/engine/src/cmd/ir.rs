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
}
