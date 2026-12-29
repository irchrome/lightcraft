//! Fork (irchrome/lightcraft): per-edition capability matrix, command/settings guardrails,
//! and hidden-adjustment detection (`IR-06`).
//!
//! Every front end (egui UI, keyboard shortcuts, keyword auto-open, MIDI controller, CLI, MCP,
//! and control channel) consults this single matrix so hidden spectral workspaces cannot be
//! activated through alternate paths while existing photos remain readable, undoable, and clearable.

use lightcraft_develop::{DevelopSettings, IrStyleKind, Treatment};
use lightcraft_pipeline::ir_chrome::{IrChromeBase, active_or_recorded_chrome_style, find_extra_chrome_spec};
use lightcraft_pipeline::ir_superblue::active_superblue_base;
use lightcraft_pipeline::ir_swap::catalog;
use serde::Serialize;
use serde_json::Value;

use crate::{EngineError, Result};

/// The five spectral/monochrome Edit workspaces of LightCraft IR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IrWorkspace {
    MonoDebayer,
    IrFalseColor,
    IrMono,
    IrChrome,
    IrSuperBlue,
}

impl IrWorkspace {
    pub const ALL: [Self; 5] = [Self::MonoDebayer, Self::IrFalseColor, Self::IrMono, Self::IrChrome, Self::IrSuperBlue];

    pub const fn id(self) -> &'static str {
        match self {
            Self::MonoDebayer => "monoDebayer",
            Self::IrFalseColor => "irFalseColor",
            Self::IrMono => "irMono",
            Self::IrChrome => "irAerochrome",
            Self::IrSuperBlue => "irSuperBlue",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MonoDebayer => "MONO / DEBAYER",
            Self::IrFalseColor => "IR-FALSE-COLOR",
            Self::IrMono => "IR-MONO",
            Self::IrChrome => "AEROCHROME",
            Self::IrSuperBlue => "IR-SUPERBLUE",
        }
    }

    pub fn from_section_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.id() == id)
    }
}

/// Normalized edition scope derived from the immutable library profile (`LIGHTCRAFT_IR_FLAVOR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IrEdition {
    FullIr,
    Mono,
    BwirColor,
    IrChrome,
    SuperBlue,
}

impl IrEdition {
    pub fn from_slug(slug: Option<&str>) -> Self {
        match slug {
            Some("mono") => Self::Mono,
            Some("bwir-color") => Self::BwirColor,
            Some("irchrome") => Self::IrChrome,
            Some("super-blue") => Self::SuperBlue,
            _ => Self::FullIr,
        }
    }

    pub fn current() -> Self {
        Self::from_slug(crate::library::profile::current())
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::FullIr => "ir",
            Self::Mono => "mono",
            Self::BwirColor => "bwir-color",
            Self::IrChrome => "irchrome",
            Self::SuperBlue => "super-blue",
        }
    }

    pub const fn allowed_workspaces(self) -> &'static [IrWorkspace] {
        match self {
            Self::FullIr => &IrWorkspace::ALL,
            Self::Mono => &[IrWorkspace::MonoDebayer],
            Self::BwirColor => &[IrWorkspace::IrFalseColor, IrWorkspace::IrMono],
            Self::IrChrome => &[IrWorkspace::IrChrome],
            Self::SuperBlue => &[IrWorkspace::IrSuperBlue],
        }
    }

    pub fn allows(self, ws: IrWorkspace) -> bool {
        self.allowed_workspaces().contains(&ws)
    }

    pub fn allows_mono_film(self) -> bool {
        self.allows(IrWorkspace::MonoDebayer) || self.allows(IrWorkspace::IrMono)
    }
}

/// Classify a built-in, catalog, or extra Chrome mix identifier into its owning [`IrWorkspace`].
pub fn classify_mix_id(id: &str) -> Option<IrWorkspace> {
    if IrChromeBase::from_id(id).is_some() || find_extra_chrome_spec(id).is_some() {
        return Some(IrWorkspace::IrChrome);
    }
    let spec = catalog::find_hub_ir_mix(id)?;
    if spec.filters.contains(&"superblue") {
        Some(IrWorkspace::IrSuperBlue)
    } else if spec.family == "chrome" {
        Some(IrWorkspace::IrChrome)
    } else if spec.family == "mono" {
        Some(IrWorkspace::IrMono)
    } else {
        Some(IrWorkspace::IrFalseColor)
    }
}

fn disabled(cmd: &str, edition: IrEdition, what: &str) -> EngineError {
    EngineError::Disabled(cmd.into(), format!("{what} is not available in edition `{}`. Open a copy in LightCraft IR to use it.", edition.slug()))
}

/// Check whether `cmd` with `params` is permitted in `edition`.
/// Inspection, undo/redo, and reset/clear commands are always permitted so hidden edits on
/// opened photos can always be viewed or explicitly cleared.
pub fn check_command_allowed(edition: IrEdition, cmd: &str, params: &Value) -> Result<()> {
    if edition == IrEdition::FullIr {
        return Ok(());
    }
    match cmd {
        "debayer.set" | "debayer.setCameraDefault" | "debayer.clearCameraDefault" => {
            if !edition.allows(IrWorkspace::MonoDebayer) {
                return Err(disabled(cmd, edition, "MONO / DEBAYER"));
            }
        }
        "mono.setFilm" | "mono.applyLook" => {
            if !edition.allows_mono_film() {
                return Err(disabled(cmd, edition, "Mono film looks"));
            }
        }
        "develop.irChromeLook" | "develop.irChromeStyle" | "develop.irChromeNeutral" => {
            if !edition.allows(IrWorkspace::IrChrome) {
                return Err(disabled(cmd, edition, "AEROCHROME tools"));
            }
        }
        "develop.superBlueLook" => {
            if !edition.allows(IrWorkspace::IrSuperBlue) {
                return Err(disabled(cmd, edition, "IR-SUPERBLUE tools"));
            }
        }
        "develop.mixerSwapRBsRGB" | "develop.mixerSwapRB" => {
            if !edition.allows(IrWorkspace::IrFalseColor) {
                return Err(disabled(cmd, edition, "False-colour channel swaps"));
            }
        }
        "develop.mixerIrMix" => {
            if let Some(mix_id) = params.get("mix").and_then(Value::as_str)
                && let Some(ws) = classify_mix_id(mix_id)
                && !edition.allows(ws)
            {
                return Err(disabled(cmd, edition, ws.label()));
            }
        }
        "develop.irMixParams" if !(edition.allows(IrWorkspace::IrFalseColor) || edition.allows(IrWorkspace::IrMono)) => {
            return Err(disabled(cmd, edition, "IR channel-mix strength and luminance controls"));
        }
        "merge.irTrichrome" if !edition.allows(IrWorkspace::MonoDebayer) => {
            return Err(disabled(cmd, edition, "MONO trichrome merge"));
        }
        _ => {}
    }
    Ok(())
}

/// Guard against activating hidden-workspace state via generic mutation paths (`develop.set`,
/// `develop.adjust`, `develop.merge`, `develop.paste`, `develop.sync`, `preset.apply`).
/// Leaving an existing hidden edit unchanged or clearing it back to default is always permitted.
pub fn check_settings_transition(edition: IrEdition, before: &DevelopSettings, after: &DevelopSettings, cmd: &str) -> Result<()> {
    if edition == IrEdition::FullIr {
        return Ok(());
    }
    if !edition.allows(IrWorkspace::MonoDebayer) && after.debayer != before.debayer && !after.debayer.is_default() {
        return Err(disabled(cmd, edition, "MONO / DEBAYER settings"));
    }
    if !edition.allows_mono_film() && after.mono != before.mono && !after.mono.is_default() {
        return Err(disabled(cmd, edition, "Mono film settings"));
    }
    if edition == IrEdition::Mono && after.channel_mixer != before.channel_mixer && !after.channel_mixer.is_identity() {
        return Err(disabled(cmd, edition, "Channel mixer edits"));
    }
    if after.ir_mix != before.ir_mix
        && let Some(st) = after.ir_mix.as_ref()
        && let Some(ws) = classify_mix_id(&st.mix)
        && !edition.allows(ws)
    {
        return Err(disabled(cmd, edition, ws.label()));
    }
    if after.ir_style != before.ir_style
        && let Some(st) = after.ir_style.as_ref()
    {
        match st.kind {
            IrStyleKind::ChromeStyle if !edition.allows(IrWorkspace::IrChrome) => {
                return Err(disabled(cmd, edition, "AEROCHROME look presets"));
            }
            IrStyleKind::MonoLook if !edition.allows_mono_film() => {
                return Err(disabled(cmd, edition, "Mono film presets"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Structured description of an active adjustment that belongs to a hidden workspace or conflicts
/// with the active spectral mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HiddenAdjustment {
    pub kind: &'static str,
    pub label: String,
    pub detail: String,
    pub action_command: &'static str,
    pub action_label: &'static str,
    pub action_scope: Option<&'static str>,
}

/// Detect active edits hidden by `edition` or carried over from another spectral mode so the UI
/// and `develop.irInspect` can surface them visibly without silently removing them.
pub fn detect_hidden_adjustments(edition: IrEdition, d: &DevelopSettings) -> Vec<HiddenAdjustment> {
    let mut out = Vec::new();
    let active_mix_ws = d.ir_mix.as_ref().and_then(|st| classify_mix_id(&st.mix));
    let color_mix_active = matches!(active_mix_ws, Some(IrWorkspace::IrChrome | IrWorkspace::IrSuperBlue | IrWorkspace::IrFalseColor));

    if !edition.allows(IrWorkspace::MonoDebayer) && !d.debayer.is_default() {
        out.push(HiddenAdjustment {
            kind: "debayer",
            label: "Debayer settings".into(),
            detail: format!("Active mode: {}", d.debayer.mode.label()),
            action_command: "develop.resetSection",
            action_label: "Reset Debayer",
            action_scope: Some("debayer"),
        });
    }

    if let Some(st) = &d.ir_mix
        && let Some(ws) = active_mix_ws
        && !edition.allows(ws)
    {
        out.push(HiddenAdjustment {
            kind: "irMix",
            label: format!("{} mix", ws.label()),
            detail: format!("Active mix: {}", st.mix),
            action_command: "develop.irReset",
            action_label: "Reset WB & Mix",
            action_scope: None,
        });
    }

    let chrome_style = active_or_recorded_chrome_style(d);
    if let Some((style, amount, modified)) = chrome_style {
        let hidden_by_edition = !edition.allows(IrWorkspace::IrChrome);
        let cross_mode_conflict = active_mix_ws.is_some() && active_mix_ws != Some(IrWorkspace::IrChrome);
        if hidden_by_edition || cross_mode_conflict {
            let pct = (amount * 100.0).round();
            let suffix = if modified { " (modified)" } else { "" };
            out.push(HiddenAdjustment {
                kind: "chromeStyle",
                label: "AEROCHROME look preset".into(),
                detail: format!("{} ({pct:.0}%){suffix}", style.label()),
                action_command: "develop.irClearStyle",
                action_label: "Clear Style",
                action_scope: Some("chromeStyle"),
            });
        }
    }

    let mono_look_recorded = d.ir_style.as_ref().is_some_and(|st| st.kind == IrStyleKind::MonoLook);
    let mono_hidden = !edition.allows_mono_film() && (!d.mono.is_default() || mono_look_recorded);
    let mono_conflict = color_mix_active && (d.treatment == Treatment::Bw || !d.mono.is_default() || mono_look_recorded);
    if mono_hidden || mono_conflict {
        let detail = if let Some(st) = d.ir_style.as_ref().filter(|s| s.kind == IrStyleKind::MonoLook) {
            format!("B&W / Mono Look: {}", st.id)
        } else if d.treatment == Treatment::Bw {
            "Black & White treatment is active".into()
        } else {
            "Mono film curve/toner is active".into()
        };
        out.push(HiddenAdjustment {
            kind: "monoLook",
            label: "Monochrome look".into(),
            detail,
            action_command: "develop.irClearStyle",
            action_label: "Clear Mono Look",
            action_scope: Some("monoLook"),
        });
    }

    if edition == IrEdition::Mono && !d.channel_mixer.is_identity() && active_mix_ws.is_none() {
        out.push(HiddenAdjustment {
            kind: "channelMixer",
            label: "Channel Mixer".into(),
            detail: "Non-identity matrix active on this photo".into(),
            action_command: "develop.resetSection",
            action_label: "Reset Mixer",
            action_scope: Some("channelMixer"),
        });
    }

    // Warn if SuperBlue foliage or Chrome base is present outside its home edition even without ir_mix classification.
    if !edition.allows(IrWorkspace::IrSuperBlue) && active_superblue_base(d).is_some() && !out.iter().any(|h| h.kind == "irMix") {
        out.push(HiddenAdjustment {
            kind: "superBlue",
            label: "IR-SUPERBLUE base".into(),
            detail: "Active SuperBlue sky/foliage transform".into(),
            action_command: "develop.irReset",
            action_label: "Reset WB & Mix",
            action_scope: None,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightcraft_develop::{DebayerMode, IrMixState, IrStyleState};
    use serde_json::json;

    #[test]
    fn edition_matrix_blocks_foreign_commands_and_allows_reset_and_inspect() {
        assert!(check_command_allowed(IrEdition::Mono, "debayer.set", &json!({"mode": "monoRaw"})).is_ok());
        assert!(check_command_allowed(IrEdition::Mono, "mono.applyLook", &json!({"id": "mono-silver-halide"})).is_ok());
        assert!(check_command_allowed(IrEdition::Mono, "develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard"})).is_err());
        assert!(check_command_allowed(IrEdition::Mono, "develop.superBlueLook", &json!({"base": "sb-snow-cobalt"})).is_err());
        assert!(check_command_allowed(IrEdition::Mono, "develop.mixerSwapRBsRGB", &json!({})).is_err());
        assert!(check_command_allowed(IrEdition::Mono, "develop.mixerIrMix", &json!({"mix": "swapRB"})).is_err());

        assert!(check_command_allowed(IrEdition::IrChrome, "develop.irChromeLook", &json!({"base": "own-aerochrome-e6-standard"})).is_ok());
        assert!(check_command_allowed(IrEdition::IrChrome, "develop.mixerIrMix", &json!({"mix": "own-aerochrome-e6-deep"})).is_ok());
        assert!(check_command_allowed(IrEdition::IrChrome, "develop.mixerIrMix", &json!({"mix": "sb-snow-cobalt"})).is_err());
        assert!(check_command_allowed(IrEdition::IrChrome, "develop.mixerIrMix", &json!({"mix": "swapRB"})).is_err());
        assert!(check_command_allowed(IrEdition::IrChrome, "debayer.set", &json!({"mode": "monoRaw"})).is_err());

        assert!(check_command_allowed(IrEdition::BwirColor, "develop.mixerIrMix", &json!({"mix": "swapRB"})).is_ok());
        assert!(check_command_allowed(IrEdition::BwirColor, "develop.mixerIrMix", &json!({"mix": "monoRed"})).is_ok());
        assert!(check_command_allowed(IrEdition::BwirColor, "mono.applyLook", &json!({"id": "mono-silver-halide"})).is_ok());
        assert!(check_command_allowed(IrEdition::BwirColor, "develop.superBlueLook", &json!({"base": "sb-snow-cobalt"})).is_err());
        assert!(check_command_allowed(IrEdition::BwirColor, "develop.irChromeStyle", &json!({"style": "true-crimson"})).is_err());

        for ed in [IrEdition::Mono, IrEdition::BwirColor, IrEdition::IrChrome, IrEdition::SuperBlue] {
            assert!(check_command_allowed(ed, "develop.irReset", &json!({})).is_ok());
            assert!(check_command_allowed(ed, "develop.irClearStyle", &json!({})).is_ok());
            assert!(check_command_allowed(ed, "develop.irWbClearOffset", &json!({})).is_ok());
            assert!(check_command_allowed(ed, "develop.irWbResetBase", &json!({})).is_ok());
        }
    }

    #[test]
    fn settings_transition_blocks_activation_but_allows_keeping_or_clearing_hidden_edits() {
        let base = DevelopSettings::default();
        let mut with_debayer = base.clone();
        with_debayer.debayer.mode = DebayerMode::MonoEqualized;
        assert!(check_settings_transition(IrEdition::IrChrome, &base, &with_debayer, "develop.merge").is_err());

        // Editing exposure on a photo that already carries hidden debayer is allowed.
        let mut edited_exposure = with_debayer.clone();
        edited_exposure.light.exposure = 0.75;
        assert!(check_settings_transition(IrEdition::IrChrome, &with_debayer, &edited_exposure, "develop.set").is_ok());

        // Clearing hidden debayer back to default is allowed.
        assert!(check_settings_transition(IrEdition::IrChrome, &with_debayer, &base, "develop.resetSection").is_ok());

        // Hidden Chrome style and cross-mode B&W conflict are detected visibly.
        let mut cross = base.clone();
        cross.ir_mix = Some(IrMixState { mix: "sb-snow-cobalt".into(), ..Default::default() });
        cross.ir_style = Some(IrStyleState { kind: IrStyleKind::ChromeStyle, id: "summer-vintage".into(), amount: 100.0 });
        cross.treatment = Treatment::Bw;
        let hidden = detect_hidden_adjustments(IrEdition::SuperBlue, &cross);
        assert!(hidden.iter().any(|h| h.kind == "chromeStyle"));
        assert!(hidden.iter().any(|h| h.kind == "monoLook"));
    }
}
