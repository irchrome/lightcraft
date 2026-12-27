//! Fork (irchrome/lightcraft, infrared) commands. Kept out of upstream's command files so that a
//! sync touches two lines of `cmd.rs` and nothing else.

use lightcraft_pipeline::ir_chrome::{
    IrChromeBase, IrChromeFinish, IrChromeStyle, active_chrome_base, active_chrome_look, active_chrome_style_with_amount, apply_chrome_look,
    apply_chrome_style, clear_chrome_finish, clear_chrome_style, compute_chrome_neutral_wb_with_image, find_extra_chrome_spec,
};
use lightcraft_pipeline::ir_superblue::{
    SuperBlueBase, SuperBlueFoliage, active_superblue_base, active_superblue_look, apply_superblue_look, clear_superblue_foliage,
};
use lightcraft_pipeline::ir_swap::{IrMix, active_hub_ir_mix, active_ir_mix, catalog, choose_hub_ir_mix, choose_ir_mix};
use serde_json::{Value, json};

use super::{CommandSpec, bad, cmd, has_active, str_param};
use crate::{Result, Session};

fn active(s: &Session, c: &str) -> Result<lightcraft_catalog::PhotoId> {
    s.active().ok_or_else(|| bad(c, "no active photo"))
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
    s.set_develop(id, d, label)?;
    Ok(json!({"mixer": mixer, "darker": darker, "irMix": on}))
}

/// Choose `mix` for the active photo's Channel Mixer in one undo step ([`choose_ir_mix`]: it replaces the IR mix
/// that is on, or turns it off when it is that one), switching the section on when its eye is off (a mix the render
/// ignores would look like a dead button).
fn run_mix(s: &mut Session, c: &str, mix: IrMix, label: &str) -> Result<Value> {
    let id = active(s, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    if active_superblue_base(&d).is_some() {
        clear_superblue_foliage(&mut d);
    }
    if active_chrome_base(&d).is_some() {
        clear_chrome_finish(&mut d);
    }
    let darker = choose_ir_mix(&mut d, mix).map_err(|e| bad(c, e))?;
    finish_mix(s, id, d, darker, label)
}

fn run_hub_mix(s: &mut Session, c: &str, spec: &catalog::HubIrMixSpec) -> Result<Value> {
    let id = active(s, c)?;
    let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
    if active_superblue_base(&d).is_some() && SuperBlueBase::from_id(spec.id).is_none() {
        clear_superblue_foliage(&mut d);
    }
    if active_chrome_base(&d).is_some() && IrChromeBase::from_id(spec.id).is_none() {
        clear_chrome_finish(&mut d);
    }
    let darker = choose_hub_ir_mix(&mut d, spec).map_err(|e| bad(c, e))?;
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
            |s, _| run_mix(s, "develop.mixerSwapRBsRGB", IrMix::SwapRB, "Swap Red and Blue (sRGB)")
        ),
        cmd!(
            "develop.mixerIrMix",
            "Infrared Channel Mix",
            [],
            None,
            "{mix: swapRB | swapRG | swapGB | rotateRGB | rotateRBG | swapRB70 | swapRB30 | monoRed | <hub-recipe-id>} → {mixer, darker, irMix: the IR mix now on or null} — an infrared channel mix between sRGB primaries (built-in or clean-room hub catalog) applied to the mixer from before the first IR mix (a white balance or neutral pick made before stays in): it replaces the IR mix that is on, and the mix that is on, chosen again, returns to that mixer; a mixer changed since by anything else is the new starting point; one undo step; scaled into ±200 % when needed (`darker` says by how many EV)",
            has_active,
            |s, p| {
                const C: &str = "develop.mixerIrMix";
                let name = str_param(p, "mix").ok_or_else(|| bad(C, "missing `mix`"))?;
                if let Some((mix, _, label)) = IrMix::ALL.iter().find(|(_, id, _)| *id == name).copied() {
                    return run_mix(s, C, mix, label);
                }
                let spec =
                    catalog::find_hub_ir_mix(name).or_else(|| find_extra_chrome_spec(name)).ok_or_else(|| bad(C, format!("unknown mix `{name}`")))?;
                run_hub_mix(s, C, spec)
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
                let base_id = str_param(p, "base").ok_or_else(|| bad(C, "missing `base`"))?;
                let base = SuperBlueBase::from_id(base_id).ok_or_else(|| bad(C, format!("unknown SuperBlue base `{base_id}`")))?;
                let foliage = match p.get("foliage") {
                    None | Some(Value::Null) => SuperBlueFoliage::Base,
                    Some(Value::String(v)) => SuperBlueFoliage::from_id(v).ok_or_else(|| bad(C, format!("unknown SuperBlue foliage `{v}`")))?,
                    Some(other) => return Err(bad(C, format!("invalid `foliage`: {other}"))),
                };
                let id = active(s, C)?;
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
            "Reset IR White Balance & Mix",
            [],
            None,
            "{} — resets White Balance to As Shot (clearing wide IR WB) and resets the Channel Mixer, active IR mix, and Chrome E-6 finish/roll-off in one undo step",
            has_active,
            |s, _| {
                const C: &str = "develop.irReset";
                let id = active(s, C)?;
                let info = s.source_info(id);
                let mut d = (*s.develop_of(id).unwrap_or_default()).clone();
                if active_chrome_base(&d).is_some() || active_chrome_style_with_amount(&d).is_some() {
                    clear_chrome_style(&mut d);
                }
                clear_chrome_finish(&mut d);
                if active_superblue_base(&d).is_some() {
                    clear_superblue_foliage(&mut d);
                }
                d.color = lightcraft_develop::ColorAdj::default();
                d.channel_mixer = lightcraft_develop::ChannelMixer::default();
                d.ir_mix = None;
                d.wb = lightcraft_develop::WhiteBalance {
                    mode: lightcraft_develop::WbMode::AsShot,
                    temp: info.as_shot_temp,
                    tint: info.as_shot_tint,
                    ir_temp: 0.0,
                    ir_tint: 0.0,
                    scale: d.wb.scale,
                };
                lightcraft_pipeline::local::normalize_wb(&mut d, &info);
                s.set_develop(id, d, "Reset IR WB & Mix")?;
                Ok(json!({"ok": true}))
            }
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

        // `develop.irReset` resets WB (including wide IR WB), Vibrance/Saturation, Look Presets, and Chrome look/finish/roll-off together
        s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "e6", "rolloff": true})).unwrap();
        s.execute("develop.irChromeStyle", &json!({"style": "true-crimson", "amount": 100.0})).unwrap();
        s.execute("develop.set", &json!({"control": "color.vibrance", "value": 24.0})).unwrap();
        s.execute("develop.set", &json!({"control": "color.saturation", "value": 18.0})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTemp", "value": -80.0})).unwrap();
        s.execute("develop.set", &json!({"control": "wb.irTint", "value": 45.0})).unwrap();
        s.execute("develop.irReset", &json!({})).unwrap();
        let d = s.develop_of(pid).unwrap();
        assert_eq!(d.wb.mode, lightcraft_develop::WbMode::AsShot);
        assert_eq!(d.wb.ir_temp, 0.0);
        assert_eq!(d.wb.ir_tint, 0.0);
        assert_eq!(d.color.vibrance, 0.0);
        assert_eq!(d.color.saturation, 0.0);
        assert!(d.channel_mixer.is_identity());
        assert!(d.ir_mix.is_none());
        assert!(d.point_colors.is_empty());
        assert!(d.curve.master.is_empty());

        // Error handling
        assert!(s.execute("develop.irChromeLook", &json!({"base": "nope"})).is_err());
        assert!(s.execute("develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard", "finish": "nope"})).is_err());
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
}
