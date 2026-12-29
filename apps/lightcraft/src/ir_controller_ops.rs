//! Mode-specific discrete selectors, toggle actions, Smart WB, and Mask operations
//! for the Behringer X-Touch Mini v2 controller host.

use lightcraft_engine::cmd::dcp_profiles::is_dcp_id;
use lightcraft_engine::develop::controls;
use lightcraft_engine::develop::{DebayerMode, DevelopSettings, EqualizeMethod, MonoGamma, MonoToner};
use lightcraft_engine::mono_presets;
use lightcraft_engine::pipeline::ir_chrome::{IrChromeBase, IrChromeFinish, active_chrome_base, active_chrome_look, has_e6_rolloff};
use lightcraft_engine::pipeline::ir_superblue::{SuperBlueBase, SuperBlueFoliage, active_superblue_look};
use lightcraft_engine::pipeline::ir_swap::catalog::{HUB_IR_MIXES, HubIrMixSpec};
use lightcraft_engine::pipeline::ir_swap::{active_hub_ir_mix, active_ir_mix};
use lightcraft_engine::pipeline::local::{active_channel_permutation, ir_wb_to_display};
use lightcraft_ir_controller::{FcFamily, MaskExtraKind, MaskKnob, RingStyle, ToggleAction, ring_for_control};
use lightcraft_ui_egui::LightcraftApp;
use serde_json::json;

const DEBAYER_MODES: [DebayerMode; 7] = [
    DebayerMode::Auto,
    DebayerMode::MonoRaw,
    DebayerMode::MonoEqualized,
    DebayerMode::MonoSuperpixel,
    DebayerMode::MonoChannelR,
    DebayerMode::MonoChannelG,
    DebayerMode::MonoChannelB,
];

const EQ_METHODS: [EqualizeMethod; 3] = [EqualizeMethod::Off, EqualizeMethod::Global, EqualizeMethod::Adaptive];

const MONO_TONERS: [MonoToner; 6] =
    [MonoToner::None, MonoToner::Sepia, MonoToner::WarmSilver, MonoToner::Selenium, MonoToner::Platinum, MonoToner::Cyanotype];

const MONO_GAMMAS: [MonoGamma; 8] = [
    MonoGamma::Default,
    MonoGamma::Srgb222,
    MonoGamma::Pure22,
    MonoGamma::Soft18,
    MonoGamma::Hard24,
    MonoGamma::Linear10,
    MonoGamma::Low15,
    MonoGamma::High28,
];

/// Returns true when the active photo uses DCP-free wide infrared white balance (`wb.irTemp`/`wb.irTint`).
pub fn uses_ir_wb(app: &LightcraftApp) -> bool {
    let Some(id) = app.session.active() else { return false };
    let Some(dev) = app.session.develop_of(id) else { return false };
    app.session.source_info(id).raw && !is_dcp_id(&dev.profile.id)
}

/// Adjust Smart WB Temperature (`is_temp = true`) or Tint (`is_temp = false`), routing DCP-free
/// IR RAWs through `develop.irWbTrim` so mouse, keyboard, and MIDI share one log-gain fine scale.
pub fn adjust_smart_wb(
    app: &mut LightcraftApp,
    ctx: &egui::Context,
    mode: lightcraft_ir_controller::ProcessingMode,
    is_temp: bool,
    ticks: i8,
    fine: bool,
) -> bool {
    let Some(id) = app.session.active() else { return false };

    let mag = f64::from(ticks.unsigned_abs());
    let accel = if fine || mag <= 1.0 { mag } else { mag * (1.0 + 0.35 * (mag - 1.0)) };
    let sign = if ticks < 0 { -1.0 } else { 1.0 };

    if uses_ir_wb(app) {
        let step = if fine {
            0.1
        } else {
            match mode {
                lightcraft_ir_controller::ProcessingMode::IrChrome => {
                    if is_temp {
                        0.5
                    } else {
                        0.25
                    }
                }
                lightcraft_ir_controller::ProcessingMode::IrSuperBlue => {
                    if is_temp {
                        1.0
                    } else {
                        0.5
                    }
                }
                _ => 2.0,
            }
        };
        let delta = sign * step * accel;
        let params = if is_temp { json!({"deltaTemp": delta}) } else { json!({"deltaTint": delta}) };
        match app.run("develop.irWbTrim", params) {
            Ok(out) => {
                let label = if is_temp { "IR Temp" } else { "IR Tint" };
                let off = out[if is_temp { "tempOffset" } else { "tintOffset" }].as_f64().unwrap_or(0.0);
                let suffix = if fine { " [Fine]" } else { "" };
                app.toast_for(ctx, format!("{label}: {off:+.1}{suffix}"), 0.9);
                true
            }
            Err(_) => false,
        }
    } else {
        let control = if is_temp { "wb.temp" } else { "wb.tint" };
        let base = match (is_temp, fine) {
            (true, false) => 100.0,
            (true, true) => 25.0,
            (false, false) => 2.0,
            (false, true) => 1.0,
        };
        let delta = sign * base * accel;
        let ok = app.run("develop.adjust", json!({"control": control, "delta": delta})).is_ok();
        if ok
            && let Some(spec) = controls::find(control)
            && let Some(d2) = app.session.develop_of(id)
            && let Some(val) = controls::get(&d2, control)
        {
            let suffix = if fine { " [Fine]" } else { "" };
            app.toast_for(ctx, format!("{}: {}{suffix}", spec.label, spec.format(val)), 0.9);
        }
        ok
    }
}

/// Reset Smart WB Temperature or Tint: clears a non-zero fine offset on that axis first, or resets
/// the WB base back to As Shot when the fine offset is already zero (`IR-08`).
pub fn reset_smart_wb(app: &mut LightcraftApp, ctx: &egui::Context, is_temp: bool) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    if uses_ir_wb(app) {
        let perm = active_channel_permutation(&dev);
        let anchor = dev.wb.ir_anchor.unwrap_or([dev.wb.ir_temp, dev.wb.ir_tint]);
        let (anc_t, anc_ti) = ir_wb_to_display(anchor[0], anchor[1], perm);
        let (cur_t, cur_ti) = ir_wb_to_display(dev.wb.ir_temp, dev.wb.ir_tint, perm);
        let off = if is_temp {
            lightcraft_engine::develop::ir_wb::fine_offset_from_slider(anc_t, cur_t, lightcraft_engine::develop::ir_wb::IrWbAxis::Temp)
        } else {
            lightcraft_engine::develop::ir_wb::fine_offset_from_slider(anc_ti, cur_ti, lightcraft_engine::develop::ir_wb::IrWbAxis::Tint)
        };
        if off.abs() > 0.01 {
            let params = if is_temp { json!({"tempOffset": 0.0}) } else { json!({"tintOffset": 0.0}) };
            if app.run("develop.irWbTrim", params).is_ok() {
                app.toast_for(ctx, "Clear Fine Offset", 1.0);
            }
        } else if app.run("develop.irWbResetBase", json!({})).is_ok() {
            app.toast_for(ctx, "Reset WB Base (As Shot)", 1.0);
        }
    } else if app.run("develop.irWbResetBase", json!({})).is_ok() {
        app.toast_for(ctx, "Reset WB Base (As Shot)", 1.0);
    }
}

/// Ring style & position for Smart WB Temperature / Tint.
pub fn ring_smart_wb(app: &LightcraftApp, dev: &DevelopSettings, is_temp: bool) -> (RingStyle, f64) {
    if uses_ir_wb(app) {
        let perm = active_channel_permutation(dev);
        let (disp_t, disp_ti) = ir_wb_to_display(dev.wb.ir_temp, dev.wb.ir_tint, perm);
        let id = if is_temp { "wb.irTemp" } else { "wb.irTint" };
        let val = if is_temp { disp_t } else { disp_ti };
        controls::find(id).map_or((RingStyle::Off, 0.0), |s| ring_for_control(s, val))
    } else {
        let id = if is_temp { "wb.temp" } else { "wb.tint" };
        let val = controls::get(dev, id).unwrap_or(0.0);
        controls::find(id).map_or((RingStyle::Off, 0.0), |s| ring_for_control(s, val))
    }
}

fn step_index(current: Option<usize>, len: usize, dir: i8) -> usize {
    if len == 0 {
        return 0;
    }
    match current {
        Some(i) => ((i as isize + isize::from(dir.signum())).rem_euclid(len as isize)) as usize,
        None => {
            if dir < 0 {
                len - 1
            } else {
                0
            }
        }
    }
}

pub fn false_color_mixes(family: FcFamily) -> Vec<&'static HubIrMixSpec> {
    HUB_IR_MIXES
        .iter()
        .filter(|s| !matches!(s.family, "mono" | "chrome") && !s.filters.contains(&"superblue"))
        .filter(|s| match family {
            FcFamily::All => true,
            FcFamily::Builtin => s.ir_mix_id.is_some(),
            _ => s.family == family.key(),
        })
        .collect()
}

pub fn swap_mixes() -> Vec<&'static HubIrMixSpec> {
    HUB_IR_MIXES.iter().filter(|s| matches!(s.family, "swap" | "swap-variant") && !s.filters.contains(&"superblue")).collect()
}

pub fn ir_mono_mixes() -> Vec<&'static HubIrMixSpec> {
    HUB_IR_MIXES.iter().filter(|s| s.family == "mono" && !s.filters.contains(&"superblue")).collect()
}

pub fn superblue_mono_mixes() -> Vec<&'static HubIrMixSpec> {
    HUB_IR_MIXES.iter().filter(|s| s.family == "mono" && s.filters.contains(&"superblue")).collect()
}

pub fn cycle_mix_list(app: &mut LightcraftApp, ctx: &egui::Context, list: &[&HubIrMixSpec], dir: i8, prefix: &str) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    if list.is_empty() {
        return;
    }
    let active_id = active_hub_ir_mix(&dev).map(|s| s.id);
    let cur = active_id.and_then(|aid| list.iter().position(|s| s.id == aid));
    let next = list[step_index(cur, list.len(), dir)];
    let mix_arg = next.ir_mix_id.unwrap_or(next.id);
    if app.run("develop.mixerIrMix", json!({"mix": mix_arg})).is_ok() {
        app.toast_for(ctx, format!("{prefix}: {}", next.name), 1.1);
    }
}

pub fn cycle_mono_preset(app: &mut LightcraftApp, ctx: &egui::Context, idx_slot: &mut Option<usize>, dir: i8) {
    let presets = mono_presets::all();
    if presets.is_empty() || app.session.active().is_none() {
        return;
    }
    let next = step_index(*idx_slot, presets.len(), dir);
    let spec = &presets[next];
    if app.run("mono.applyLook", json!({"id": spec.id})).is_ok() {
        *idx_slot = Some(next);
        app.toast_for(ctx, format!("Film: {}", spec.name), 1.1);
    }
}

pub fn cycle_mono_toner(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur = MONO_TONERS.iter().position(|&t| t == dev.mono.toner);
    let next = MONO_TONERS[step_index(cur, MONO_TONERS.len(), dir)];
    if app.run("mono.setFilm", json!({"toner": next.as_str()})).is_ok() {
        app.toast_for(ctx, format!("Toner: {}", next.label()), 1.0);
    }
}

pub fn toggle_mono_toner(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let next = if dev.mono.toner == MonoToner::None { MonoToner::Selenium } else { MonoToner::None };
    if app.run("mono.setFilm", json!({"toner": next.as_str()})).is_ok() {
        app.toast_for(ctx, format!("Toner: {}", next.label()), 1.0);
    }
}

pub fn cycle_mono_gamma(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur = MONO_GAMMAS.iter().position(|&g| g == dev.mono.gamma);
    let next = MONO_GAMMAS[step_index(cur, MONO_GAMMAS.len(), dir)];
    if app.run("mono.setFilm", json!({"gamma": next.as_str()})).is_ok() {
        app.toast_for(ctx, format!("Gamma: {}", next.label()), 1.0);
    }
}

pub fn cycle_debayer_mode(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur = DEBAYER_MODES.iter().position(|&m| m == dev.debayer.mode);
    let next = DEBAYER_MODES[step_index(cur, DEBAYER_MODES.len(), dir)];
    if app.run("debayer.set", json!({"mode": next.as_str()})).is_ok() {
        app.toast_for(ctx, format!("Debayer: {}", next.label()), 1.0);
    }
}

pub fn cycle_debayer_eq(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur = EQ_METHODS.iter().position(|&m| m == dev.debayer.equalize);
    let next = EQ_METHODS[step_index(cur, EQ_METHODS.len(), dir)];
    if app.run("debayer.set", json!({"equalize": next.as_str()})).is_ok() {
        app.toast_for(ctx, format!("Equalize: {}", next.label()), 1.0);
    }
}

pub fn cycle_chrome_base(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur_look = active_chrome_look(&dev);
    let cur_base = active_chrome_base(&dev).and_then(|b| IrChromeBase::ALL.iter().position(|&x| x == b));
    let next = IrChromeBase::ALL[step_index(cur_base, IrChromeBase::ALL.len(), dir)];
    let finish = cur_look.map_or(IrChromeFinish::MatrixOnly, |(_, f, _)| f);
    let rolloff = cur_look.map_or_else(|| has_e6_rolloff(&dev), |(_, _, r)| r);
    if app.run("develop.irChromeLook", json!({"base": next.id(), "finish": finish.id(), "rolloff": rolloff})).is_ok() {
        app.toast_for(ctx, format!("IRChrome: {}", next.label()), 1.1);
    }
}

pub fn cycle_chrome_finish(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur_look = active_chrome_look(&dev);
    let base = active_chrome_base(&dev).unwrap_or(IrChromeBase::Standard);
    let cur_f = cur_look.map(|(_, f, _)| f).and_then(|f| IrChromeFinish::ALL.iter().position(|&x| x == f));
    let next = IrChromeFinish::ALL[step_index(cur_f, IrChromeFinish::ALL.len(), dir)];
    let rolloff = cur_look.map_or_else(|| has_e6_rolloff(&dev), |(_, _, r)| r);
    if app.run("develop.irChromeLook", json!({"base": base.id(), "finish": next.id(), "rolloff": rolloff})).is_ok() {
        app.toast_for(ctx, format!("E-6 Finish: {}", next.label()), 1.0);
    }
}

pub fn toggle_chrome_finish(app: &mut LightcraftApp, ctx: &egui::Context) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur_look = active_chrome_look(&dev);
    let base = active_chrome_base(&dev).unwrap_or(IrChromeBase::Standard);
    let next = if cur_look.is_some_and(|(_, f, _)| f == IrChromeFinish::ClassicE6) { IrChromeFinish::MatrixOnly } else { IrChromeFinish::ClassicE6 };
    let rolloff = cur_look.map_or_else(|| has_e6_rolloff(&dev), |(_, _, r)| r);
    if app.run("develop.irChromeLook", json!({"base": base.id(), "finish": next.id(), "rolloff": rolloff})).is_ok() {
        app.toast_for(ctx, format!("E-6 Finish: {}", next.label()), 1.0);
    }
}

pub fn cycle_superblue_base(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur_look = active_superblue_look(&dev);
    let cur_idx = cur_look.and_then(|(b, _)| SuperBlueBase::ALL.iter().position(|&x| x == b));
    let next = SuperBlueBase::ALL[step_index(cur_idx, SuperBlueBase::ALL.len(), dir)];
    let foliage = cur_look.map_or(SuperBlueFoliage::Base, |(_, f)| f);
    if app.run("develop.superBlueLook", json!({"base": next.id(), "foliage": foliage.id()})).is_ok() {
        app.toast_for(ctx, format!("SuperBlue: {}", next.label()), 1.1);
    }
}

pub fn cycle_superblue_foliage(app: &mut LightcraftApp, ctx: &egui::Context, dir: i8) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let cur_look = active_superblue_look(&dev);
    let base = cur_look.map_or(SuperBlueBase::SnowCobalt, |(b, _)| b);
    let cur_idx = cur_look.and_then(|(_, f)| SuperBlueFoliage::ALL.iter().position(|&x| x == f));
    let next = SuperBlueFoliage::ALL[step_index(cur_idx, SuperBlueFoliage::ALL.len(), dir)];
    if app.run("develop.superBlueLook", json!({"base": base.id(), "foliage": next.id()})).is_ok() {
        app.toast_for(ctx, format!("Foliage: {}", next.label()), 1.0);
    }
}

pub fn run_toggle_action(app: &mut LightcraftApp, ctx: &egui::Context, action: ToggleAction) {
    match action {
        ToggleAction::MixerPicker => {
            if app.ui.tool == "mixerPicker" {
                app.ui.tool.clear();
            } else if let Err(e) = app.run("tool.mixerPicker", json!({})) {
                app.toast(ctx, e);
            }
        }
        ToggleAction::ResetMixer => {
            if app.run("develop.resetSection", json!({"section": "channelMixer"})).is_ok() {
                app.toast_for(ctx, "Reset Channel Mixer", 1.0);
            }
        }
        ToggleAction::AutoTone => {
            if app.run("develop.auto", json!({})).is_ok() {
                app.toast_for(ctx, "Auto Settings", 1.0);
            }
        }
        ToggleAction::DebayerHotPixels => {
            let cur = app.session.active().and_then(|id| app.session.develop_of(id)).is_some_and(|d| d.debayer.mono_hot_pixels);
            if app.run("debayer.set", json!({"hotPixels": !cur})).is_ok() {
                app.toast_for(ctx, if !cur { "Hot Pixels: ON" } else { "Hot Pixels: OFF" }, 1.0);
            }
        }
        ToggleAction::DebayerDeadPixels => {
            let cur = app.session.active().and_then(|id| app.session.develop_of(id)).is_some_and(|d| d.debayer.mono_dead_pixels);
            if app.run("debayer.set", json!({"deadPixels": !cur})).is_ok() {
                app.toast_for(ctx, if !cur { "Dead Pixels: ON" } else { "Dead Pixels: OFF" }, 1.0);
            }
        }
        ToggleAction::DebayerAutoMeter => {
            let cur = app.session.active().and_then(|id| app.session.develop_of(id)).is_some_and(|d| d.debayer.auto_meter);
            if app.run("debayer.set", json!({"autoMeter": !cur})).is_ok() {
                app.toast_for(ctx, if !cur { "Auto Meter: ON" } else { "Auto Meter: OFF" }, 1.0);
            }
        }
        ToggleAction::DebayerSaveCameraDefault => match app.run("debayer.setCameraDefault", json!({})) {
            Ok(_) => app.toast_for(ctx, "Saved Debayer default for camera", 1.3),
            Err(e) => app.toast_error(ctx, e),
        },
        ToggleAction::IrChromeNeutralWb => match app.run("develop.irChromeNeutral", json!({})) {
            Ok(_) => app.toast_for(ctx, "IRChrome: Filter Neutral WB", 1.0),
            Err(e) => app.toast(ctx, e),
        },
        ToggleAction::IrChromeRolloff => {
            let Some(id) = app.session.active() else { return };
            let Some(dev) = app.session.develop_of(id) else { return };
            let cur_look = active_chrome_look(&dev);
            let base = active_chrome_base(&dev).unwrap_or(IrChromeBase::Standard);
            let finish = cur_look.map_or(IrChromeFinish::MatrixOnly, |(_, f, _)| f);
            let rolloff = !cur_look.map_or_else(|| has_e6_rolloff(&dev), |(_, _, r)| r);
            if app.run("develop.irChromeLook", json!({"base": base.id(), "finish": finish.id(), "rolloff": rolloff})).is_ok() {
                app.toast_for(ctx, if rolloff { "Highlight Roll-off: ON" } else { "Highlight Roll-off: OFF" }, 1.0);
            }
        }
        ToggleAction::SuperBlueVividGold => {
            let Some(id) = app.session.active() else { return };
            let Some(dev) = app.session.develop_of(id) else { return };
            let foliage = active_superblue_look(&dev).map_or(SuperBlueFoliage::Base, |(_, f)| f);
            if app.run("develop.superBlueLook", json!({"base": SuperBlueBase::VividGold.id(), "foliage": foliage.id()})).is_ok() {
                app.toast_for(ctx, "SuperBlue: SB Vivid Gold", 1.0);
            }
        }
    }
}

pub fn toggle_action_ring(app: &LightcraftApp, dev: &DevelopSettings, action: ToggleAction) -> (RingStyle, f64) {
    let on = match action {
        ToggleAction::MixerPicker => app.ui.tool == "mixerPicker",
        ToggleAction::ResetMixer => !dev.channel_mixer.is_identity() || dev.ir_mix.is_some(),
        ToggleAction::AutoTone => false,
        ToggleAction::DebayerHotPixels => dev.debayer.mono_hot_pixels,
        ToggleAction::DebayerDeadPixels => dev.debayer.mono_dead_pixels,
        ToggleAction::DebayerAutoMeter => dev.debayer.auto_meter,
        ToggleAction::DebayerSaveCameraDefault => false,
        ToggleAction::IrChromeNeutralWb => false,
        ToggleAction::IrChromeRolloff => active_chrome_look(dev).map_or_else(|| has_e6_rolloff(dev), |(_, _, r)| r),
        ToggleAction::SuperBlueVividGold => active_superblue_look(dev).is_some_and(|(b, _)| b == SuperBlueBase::VividGold),
    };
    if on { (RingStyle::Fan, 1.0) } else { (RingStyle::Off, 0.0) }
}

/// Handle pushing a knob in Group 7 (`Masks`).
pub fn handle_mask_press(app: &mut LightcraftApp, ctx: &egui::Context, knob: MaskKnob, extra: MaskExtraKind) {
    let create = |app: &mut LightcraftApp, ctx: &egui::Context, kind: &str, label: &str| {
        let res = if kind == "brush" { app.run("tool.brush", json!({"new": true})) } else { app.run("mask.add", json!({"kind": kind})) };
        match res {
            Ok(_) => app.toast_for(ctx, format!("Mask: {label}"), 1.1),
            Err(e) => app.toast(ctx, e),
        }
    };
    match knob {
        MaskKnob::SubjectAndExposure => create(app, ctx, "subject", "Subject"),
        MaskKnob::SkyAndContrast => create(app, ctx, "sky", "Sky"),
        MaskKnob::BackgroundAndHighlights => create(app, ctx, "background", "Background"),
        MaskKnob::ObjectAndShadows => create(app, ctx, "object", "Object (click photo)"),
        MaskKnob::ExtraKindAndSelect => create(app, ctx, extra.kind_id(), extra.label()),
        MaskKnob::OverlayAndSaturation => {
            let _ = app.run("view.maskOverlay", json!({}));
        }
        MaskKnob::InvertAndClarity => {
            if app.run("mask.invert", json!({})).is_ok() {
                app.toast_for(ctx, "Mask inverted", 0.9);
            }
        }
        MaskKnob::VisibleAndSelectMask => {
            let _ = app.run("mask.visible", json!({}));
        }
    }
}

/// Handle turning a knob in Group 7 (`Masks`).
pub fn handle_mask_turn(app: &mut LightcraftApp, ctx: &egui::Context, knob: MaskKnob, extra: &mut MaskExtraKind, ticks: i8, fine: bool) {
    match knob {
        MaskKnob::ExtraKindAndSelect => {
            *extra = extra.step(ticks);
            app.toast_for(ctx, format!("Mask type: {} (press to add)", extra.label()), 1.0);
        }
        MaskKnob::VisibleAndSelectMask => {
            let Some(id) = app.session.active() else { return };
            let Some(dev) = app.session.develop_of(id) else { return };
            if dev.masks.is_empty() {
                return;
            }
            let cur = app.session.active_mask.and_then(|mid| dev.masks.iter().position(|m| m.id == mid));
            let next = &dev.masks[step_index(cur, dev.masks.len(), ticks)];
            if app.run("mask.select", json!({"id": next.id})).is_ok() {
                app.toast_for(ctx, format!("Mask: {}", next.name), 1.0);
            }
        }
        _ => adjust_mask_local(app, ctx, knob, ticks, fine),
    }
}

fn adjust_mask_local(app: &mut LightcraftApp, ctx: &egui::Context, knob: MaskKnob, ticks: i8, fine: bool) {
    let Some(id) = app.session.active() else { return };
    let Some(dev) = app.session.develop_of(id) else { return };
    let Some(mid) = app.session.active_mask else { return };
    let Some(mask) = dev.masks.iter().find(|m| m.id == mid) else { return };

    let (field, label, current, min, max, step, fine_step) = match knob {
        MaskKnob::SubjectAndExposure => ("exposure", "Mask Exposure", mask.adjust.exposure, -4.0, 4.0, 0.05, 0.01),
        MaskKnob::SkyAndContrast => ("contrast", "Mask Contrast", mask.adjust.contrast, -100.0, 100.0, 2.0, 1.0),
        MaskKnob::BackgroundAndHighlights => ("highlights", "Mask Highlights", mask.adjust.highlights, -100.0, 100.0, 2.0, 1.0),
        MaskKnob::ObjectAndShadows => ("shadows", "Mask Shadows", mask.adjust.shadows, -100.0, 100.0, 2.0, 1.0),
        MaskKnob::OverlayAndSaturation => ("saturation", "Mask Saturation", mask.adjust.saturation, -100.0, 100.0, 2.0, 1.0),
        MaskKnob::InvertAndClarity => ("clarity", "Mask Clarity", mask.adjust.clarity, -100.0, 100.0, 2.0, 1.0),
        MaskKnob::ExtraKindAndSelect | MaskKnob::VisibleAndSelectMask => return,
    };
    let mag = f64::from(ticks.unsigned_abs());
    let accel = if fine || mag <= 1.0 { mag } else { mag * (1.0 + 0.35 * (mag - 1.0)) };
    let sign = if ticks < 0 { -1.0 } else { 1.0 };
    let base = if fine { fine_step } else { step };
    let next = (current + sign * base * accel).clamp(min, max);
    if app.run("mask.adjust", json!({"values": {field: next}})).is_ok() {
        app.toast_for(ctx, format!("{label}: {next:+.2}"), 0.9);
    }
}

pub fn mask_knob_ring(app: &LightcraftApp, dev: &DevelopSettings, knob: MaskKnob, extra: MaskExtraKind) -> (RingStyle, f64) {
    let active = app.session.active_mask.and_then(|mid| dev.masks.iter().find(|m| m.id == mid));
    match knob {
        MaskKnob::ExtraKindAndSelect => {
            let idx = MaskExtraKind::ALL.iter().position(|&k| k == extra).unwrap_or(0);
            (RingStyle::Single, idx as f64 / (MaskExtraKind::ALL.len() - 1) as f64)
        }
        MaskKnob::OverlayAndSaturation => {
            if app.ui.mask_overlay {
                (RingStyle::Fan, 1.0)
            } else {
                active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.saturation + 100.0) / 200.0))
            }
        }
        MaskKnob::VisibleAndSelectMask => match active {
            Some(m) if m.visible => (RingStyle::Fan, 1.0),
            _ => (RingStyle::Off, 0.0),
        },
        MaskKnob::SubjectAndExposure => active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.exposure + 4.0) / 8.0)),
        MaskKnob::SkyAndContrast => active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.contrast + 100.0) / 200.0)),
        MaskKnob::BackgroundAndHighlights => active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.highlights + 100.0) / 200.0)),
        MaskKnob::ObjectAndShadows => active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.shadows + 100.0) / 200.0)),
        MaskKnob::InvertAndClarity => active.map_or((RingStyle::Off, 0.0), |m| (RingStyle::Trim, (m.adjust.clarity + 100.0) / 200.0)),
    }
}

/// True when any IR mix or non-identity channel mixer is active.
pub fn has_ir_swap_or_mix(dev: &DevelopSettings) -> bool {
    active_ir_mix(dev).is_some() || active_hub_ir_mix(dev).is_some() || !dev.channel_mixer.is_identity()
}
