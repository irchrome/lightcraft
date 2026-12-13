//! Default IR-first X-Touch Mini mapping profile and optional JSON override loader.
//!
//! Each bank maps the 8 endless encoders to develop controls (`lightcraft_develop::controls`).
//! Pressing an encoder resets its bound control to its default value.
//! Top-row buttons 1..=4 select the active bank; remaining buttons trigger IR/edit/culling commands.

use std::path::Path;

use lightcraft_develop::controls::{self, ControlSpec, Track};
use serde::{Deserialize, Serialize};

use crate::xtouch::{ButtonId, ENCODER_COUNT, RingStyle};

/// One rotary encoder binding inside a bank.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderSlot {
    /// Control ID from `lightcraft_develop::controls` (e.g. `"light.exposure"`, `"wb.irTemp"`).
    pub control: String,
    /// Optional human label override; defaults to `ControlSpec::label`.
    #[serde(default)]
    pub label: Option<String>,
    /// Normal single-tick step (multiplied by `delta` and optional velocity curve).
    /// When `None`, derived from `ControlSpec::step`.
    #[serde(default)]
    pub step: Option<f64>,
    /// Fine-mode single-tick step (when Layer A precision mode is active).
    /// When `None`, uses `0.25 * normal_step` clamped to `>= ControlSpec::step`.
    #[serde(default)]
    pub fine_step: Option<f64>,
}

impl EncoderSlot {
    /// Build a slot with explicit normal and fine steps.
    pub fn new(control: impl Into<String>, step: f64, fine_step: f64) -> Self {
        Self { control: control.into(), label: None, step: Some(step), fine_step: Some(fine_step) }
    }

    /// Compute the delta to apply to `control` for a relative encoder turn (`ticks` != 0).
    ///
    /// Fast spins (`|ticks| >= 2`) apply mild quadratic acceleration in normal mode so
    /// sweeping `-100..+100` feels brisk while slow single-click turns remain surgical.
    pub fn compute_delta(&self, ticks: i8, fine: bool, spec: &ControlSpec) -> f64 {
        let base = if fine { self.fine_step.unwrap_or_else(|| (self.normal_step(spec) * 0.25).max(spec.step)) } else { self.normal_step(spec) };
        let mag = f64::from(ticks.unsigned_abs());
        let accel = if fine || mag <= 1.0 { mag } else { mag * (1.0 + 0.35 * (mag - 1.0)) };
        let sign = if ticks < 0 { -1.0 } else { 1.0 };
        sign * base * accel
    }

    /// Normal single-tick step for this slot.
    pub fn normal_step(&self, spec: &ControlSpec) -> f64 {
        self.step.unwrap_or_else(|| (spec.step * 2.0).max(spec.step))
    }

    /// Display label for toasts and logs.
    pub fn display_label<'a>(&'a self, spec: Option<&'a ControlSpec>) -> &'a str {
        if let Some(custom) = self.label.as_deref() {
            return custom;
        }
        spec.map_or(self.control.as_str(), |s| s.label)
    }
}

/// A named bank of 8 rotary encoders.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BankSpec {
    pub name: String,
    pub encoders: [EncoderSlot; ENCODER_COUNT],
}

/// Action triggered when a physical button is pressed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ButtonAction {
    /// Switch to encoder bank `index` (`0..banks.len()`).
    SelectBank { index: usize },
    /// Toggle Fine precision mode (`0.25x` encoder steps).
    ToggleFine,
    /// Toggle between Detail view and Photo Grid.
    ToggleDetailGrid,
    /// Run a registered LightCraft engine or UI command (`id` + JSON `params`).
    Command {
        id: String,
        #[serde(default)]
        params: serde_json::Value,
    },
    /// Toggle Pick flag on the active photo (`pick` ↔ `none`).
    TogglePick,
    /// Toggle Reject flag on the active photo (`reject` ↔ `none`).
    ToggleReject,
    /// Cycle star rating on the active photo (`0 → 1 → 2 → 3 → 4 → 5 → 0`).
    CycleRating,
}

/// Action driven by the 60mm fader (`0.0..=1.0`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FaderAction {
    /// Smooth zoom control (`0.0` = Fit, `> 0.0` = `50%..400%` exponential zoom).
    Zoom,
    /// Drive a specific develop control with soft-takeover pickup protection.
    Control { control: String },
    /// Ignore fader movements.
    Disabled,
}

/// Complete controller profile (banks + button bindings + fader action).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerProfile {
    pub version: u32,
    pub banks: Vec<BankSpec>,
    pub buttons: Vec<(ButtonId, ButtonAction)>,
    pub fader: FaderAction,
}

/// Where the active profile came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileSource {
    BuiltIn,
    UserFile(std::path::PathBuf),
}

impl ControllerProfile {
    /// Built-in IR-first profile for the Behringer X-Touch Mini.
    pub fn default_xtouch_mini() -> Self {
        let banks = vec![
            BankSpec {
                name: "Light & IR WB".into(),
                encoders: [
                    EncoderSlot::new("light.exposure", 0.05, 0.01),
                    EncoderSlot::new("light.contrast", 2.0, 1.0),
                    EncoderSlot::new("light.highlights", 2.0, 1.0),
                    EncoderSlot::new("light.shadows", 2.0, 1.0),
                    EncoderSlot::new("light.whites", 2.0, 1.0),
                    EncoderSlot::new("light.blacks", 2.0, 1.0),
                    EncoderSlot::new("wb.irTemp", 2.0, 0.5),
                    EncoderSlot::new("wb.irTint", 2.0, 0.5),
                ],
            },
            BankSpec {
                name: "Effects, Color & Detail".into(),
                encoders: [
                    EncoderSlot::new("effects.texture", 2.0, 1.0),
                    EncoderSlot::new("effects.clarity", 2.0, 1.0),
                    EncoderSlot::new("effects.dehaze", 2.0, 1.0),
                    EncoderSlot::new("color.vibrance", 2.0, 1.0),
                    EncoderSlot::new("color.saturation", 2.0, 1.0),
                    EncoderSlot::new("vignette.amount", 2.0, 1.0),
                    EncoderSlot::new("detail.sharpenAmount", 2.0, 1.0),
                    EncoderSlot::new("detail.nrLuminance", 2.0, 1.0),
                ],
            },
            BankSpec {
                name: "IR Channel Mixer".into(),
                encoders: [
                    EncoderSlot::new("channelMixer.red.red", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.red.green", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.red.blue", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.green.red", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.green.green", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.green.blue", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.blue.red", 2.0, 1.0),
                    EncoderSlot::new("channelMixer.blue.blue", 2.0, 1.0),
                ],
            },
            BankSpec {
                name: "Tone, Mono & Kelvin WB".into(),
                encoders: [
                    EncoderSlot::new("curve.highlights", 2.0, 1.0),
                    EncoderSlot::new("curve.lights", 2.0, 1.0),
                    EncoderSlot::new("curve.darks", 2.0, 1.0),
                    EncoderSlot::new("curve.shadows", 2.0, 1.0),
                    EncoderSlot::new("wb.temp", 100.0, 25.0),
                    EncoderSlot::new("wb.tint", 2.0, 1.0),
                    EncoderSlot::new("mono.hdCurve", 0.1, 0.05),
                    EncoderSlot::new("mono.halationAmount", 2.0, 1.0),
                ],
            },
        ];

        let cmd = |id: &str| ButtonAction::Command { id: id.into(), params: serde_json::json!({}) };

        let buttons = vec![
            // Top row 1..4: direct bank select (LED shows active bank)
            (ButtonId::Top1, ButtonAction::SelectBank { index: 0 }),
            (ButtonId::Top2, ButtonAction::SelectBank { index: 1 }),
            (ButtonId::Top3, ButtonAction::SelectBank { index: 2 }),
            (ButtonId::Top4, ButtonAction::SelectBank { index: 3 }),
            // Top row 5..8: IR swap & view toggles
            (ButtonId::Top5, cmd("develop.mixerSwapRBsRGB")),
            (ButtonId::Top6, cmd("view.showOriginal")),
            (ButtonId::Top7, cmd("view.clipping")),
            (ButtonId::Top8, cmd("view.zoomToggle")),
            // Bottom row 9..16: culling, history & WB picker
            (ButtonId::Bottom1, cmd("library.previous")),
            (ButtonId::Bottom2, cmd("library.next")),
            (ButtonId::Bottom3, cmd("edit.undo")),
            (ButtonId::Bottom4, cmd("edit.redo")),
            (ButtonId::Bottom5, ButtonAction::TogglePick),
            (ButtonId::Bottom6, ButtonAction::ToggleReject),
            (ButtonId::Bottom7, ButtonAction::CycleRating),
            (ButtonId::Bottom8, cmd("tool.wbPicker")),
            // Layer A / Layer B
            (ButtonId::LayerA, ButtonAction::ToggleFine),
            (ButtonId::LayerB, ButtonAction::ToggleDetailGrid),
        ];

        Self { version: 1, banks, buttons, fader: FaderAction::Zoom }
    }

    /// Look up the action bound to `button`.
    pub fn button_action(&self, button: ButtonId) -> Option<&ButtonAction> {
        self.buttons.iter().find(|(b, _)| *b == button).map(|(_, a)| a)
    }

    /// Load an optional user override JSON file, falling back cleanly to the built-in profile.
    pub fn load_or_default(path: Option<&Path>) -> (Self, ProfileSource) {
        let Some(path) = path else {
            return (Self::default_xtouch_mini(), ProfileSource::BuiltIn);
        };
        if !path.is_file() {
            return (Self::default_xtouch_mini(), ProfileSource::BuiltIn);
        }
        match std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Self>(&s).ok()) {
            Some(profile) if !profile.banks.is_empty() => (profile, ProfileSource::UserFile(path.to_path_buf())),
            _ => {
                log::warn!("ir-controller: ignoring invalid controller profile at {}", path.display());
                (Self::default_xtouch_mini(), ProfileSource::BuiltIn)
            }
        }
    }
}

/// Choose the X-Touch LED ring style and normalized position `0.0..=1.0` for a develop control value.
pub fn ring_for_control(spec: &ControlSpec, value: f64) -> (RingStyle, f64) {
    let pos = spec.position(value);
    let style = match spec.track {
        Track::Centered | Track::Temp | Track::Tint | Track::Hue { .. } => RingStyle::Trim,
        Track::Rainbow => RingStyle::Single,
        Track::Plain | Track::Gradient { .. } | Track::Sat { .. } | Track::Lum { .. } => {
            if spec.min < 0.0 && spec.max > 0.0 {
                RingStyle::Trim
            } else {
                RingStyle::Fan
            }
        }
    };
    (style, pos)
}

/// Validate that every control ID in the built-in profile exists in `lightcraft_develop::controls`.
pub fn unknown_controls(profile: &ControllerProfile) -> Vec<String> {
    let mut bad = Vec::new();
    for bank in &profile.banks {
        for slot in &bank.encoders {
            if controls::find(&slot.control).is_none() {
                bad.push(slot.control.clone());
            }
        }
    }
    if let FaderAction::Control { control } = &profile.fader
        && controls::find(control).is_none()
    {
        bad.push(control.clone());
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_profile_references_only_valid_develop_controls() {
        let profile = ControllerProfile::default_xtouch_mini();
        assert_eq!(unknown_controls(&profile), Vec::<String>::new());
        assert_eq!(profile.banks.len(), 4);
        let bank2_controls: Vec<&str> = profile.banks[1].encoders.iter().map(|s| s.control.as_str()).collect();
        assert_eq!(&bank2_controls[..3], &["effects.texture", "effects.clarity", "effects.dehaze"]);
        assert!(!bank2_controls.contains(&"wb.temp"));
        assert!(!bank2_controls.contains(&"wb.tint"));
    }

    #[test]
    fn fast_spin_accelerates_more_than_single_tick_in_normal_mode_only() {
        let slot = EncoderSlot::new("light.exposure", 0.05, 0.01);
        let Some(spec) = controls::find("light.exposure") else {
            return;
        };
        let one = slot.compute_delta(1, false, spec);
        let three = slot.compute_delta(3, false, spec);
        assert!(three > 3.0 * one, "normal mode should accelerate on fast spins: one={one}, three={three}");

        let fine_one = slot.compute_delta(1, true, spec);
        let fine_three = slot.compute_delta(3, true, spec);
        assert!((fine_three - 3.0 * fine_one).abs() < 1e-9, "fine mode stays linear");
        assert!(fine_one < one);
    }

    #[test]
    fn centered_and_plain_controls_map_to_expected_ring_styles() {
        let Some(exp) = controls::find("light.exposure") else { return };
        let (style, pos) = ring_for_control(exp, 0.0);
        assert_eq!(style, RingStyle::Trim);
        assert!((pos - 0.5).abs() < 1e-6);

        let Some(sharp) = controls::find("detail.sharpenAmount") else { return };
        let (style, pos) = ring_for_control(sharp, 0.0);
        assert_eq!(style, RingStyle::Fan);
        assert!(pos.abs() < 1e-6);
    }

    #[test]
    fn builtin_profile_round_trips_through_json() {
        let profile = ControllerProfile::default_xtouch_mini();
        let json = serde_json::to_string(&profile).ok();
        let parsed = json.as_deref().and_then(|s| serde_json::from_str::<ControllerProfile>(s).ok());
        assert_eq!(parsed, Some(profile));
    }
}
