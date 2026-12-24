//! Mode-centric v2 mapping for the Behringer X-Touch Mini in LightCraft IR.
//!
//! ## Architecture
//! - **Bottom row (hardware icons, permanent across all modes):**
//!   `Bottom1`: Undo · `Bottom2`: Redo · `Bottom3 (◀◀)`: Previous Photo · `Bottom4 (▶▶)`: Next Photo ·
//!   `Bottom5 (↻)`: Cycle Processing Mode (hold + Top 1..5 = direct jump) ·
//!   `Bottom6 (■)`: Reject · `Bottom7 (▶)`: Pick · `Bottom8 (●)`: WB Picker
//! - **Right column (permanent):**
//!   `LayerA`: Fine 0.25x precision · `LayerB`: Cycle View (`Grid → Detail → Fullscreen`) ·
//!   `Fader`: Smooth Zoom (`Fit → 50%..400%`)
//! - **Top row (consistent muscle-memory skeleton across all 5 modes):**
//!   `Top1`: Light + WB (re-press toggles Clipping) · `Top2`: Mode core tools · `Top3`: Mode color/film ·
//!   `Top4`: Mode deep tuning · `Top5`: Tone Curve · `Top6`: Texture & Detail ·
//!   `Top7`: Masks (permanent) · `Top8`: Before/After Original (permanent)

use lightcraft_develop::controls::{self, ControlSpec, Track};

use crate::xtouch::{ENCODER_COUNT, RingStyle};

/// The 5 infrared & monochrome processing modes of LightCraft IR.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProcessingMode {
    #[default]
    IrFalseColor,
    IrMono,
    MonoDebayer,
    IrChrome,
    IrSuperBlue,
}

impl ProcessingMode {
    pub const ALL: [Self; 5] = [Self::IrFalseColor, Self::IrMono, Self::MonoDebayer, Self::IrChrome, Self::IrSuperBlue];

    pub const fn index(self) -> usize {
        match self {
            Self::IrFalseColor => 0,
            Self::IrMono => 1,
            Self::MonoDebayer => 2,
            Self::IrChrome => 3,
            Self::IrSuperBlue => 4,
        }
    }

    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::IrFalseColor),
            1 => Some(Self::IrMono),
            2 => Some(Self::MonoDebayer),
            3 => Some(Self::IrChrome),
            4 => Some(Self::IrSuperBlue),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Human-readable mode title for toasts.
    pub const fn label(self) -> &'static str {
        match self {
            Self::IrFalseColor => "IR-FALSE-COLOR",
            Self::IrMono => "IR-MONO",
            Self::MonoDebayer => "MONO / DEBAYER",
            Self::IrChrome => "IRCHROME",
            Self::IrSuperBlue => "IR-SUPERBLUE",
        }
    }

    /// Registered UI command ID that opens this mode's Edit section.
    pub const fn section_command(self) -> &'static str {
        match self {
            Self::IrFalseColor => "section.irFalseColor",
            Self::IrMono => "section.irMono",
            Self::MonoDebayer => "section.monoDebayer",
            Self::IrChrome => "section.irAerochrome",
            Self::IrSuperBlue => "section.irSuperBlue",
        }
    }
}

/// Active HSL attribute when Group 3 (`HSL`) is selected in color modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HslChannel {
    #[default]
    Hue,
    Sat,
    Lum,
}

impl HslChannel {
    pub const fn next(self) -> Self {
        match self {
            Self::Hue => Self::Sat,
            Self::Sat => Self::Lum,
            Self::Lum => Self::Hue,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hue => "HSL — Hue",
            Self::Sat => "HSL — Saturation",
            Self::Lum => "HSL — Luminance",
        }
    }
}

/// Active sub-group when Group 4 is selected in `IrChrome`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChromeSubGroup {
    #[default]
    Calibration,
    Grading,
}

impl ChromeSubGroup {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Calibration => Self::Grading,
            Self::Grading => Self::Calibration,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Calibration => "Primary Calibration",
            Self::Grading => "Color Grading",
        }
    }
}

/// False-color mix catalog family filter (scrolled in `IrFalseColor` Group 2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FcFamily {
    #[default]
    All,
    Swap,
    SwapVariant,
    Creative,
    Fit,
    Builtin,
}

impl FcFamily {
    pub const ALL: [Self; 6] = [Self::All, Self::Swap, Self::SwapVariant, Self::Creative, Self::Fit, Self::Builtin];

    pub const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Swap => "swap",
            Self::SwapVariant => "swap-variant",
            Self::Creative => "creative",
            Self::Fit => "fit",
            Self::Builtin => "builtin",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Swap => "Swaps",
            Self::SwapVariant => "Swap Variants",
            Self::Creative => "Creative",
            Self::Fit => "Fitted Looks",
            Self::Builtin => "Built-in",
        }
    }

    pub fn step(self, dir: i8) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0) as isize;
        let next = (idx + isize::from(dir.signum())).rem_euclid(len) as usize;
        Self::ALL[next]
    }
}

/// Additional mask creation types cycled on Knob 5 in Group 7 (`Masks`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskExtraKind {
    #[default]
    Brush,
    Linear,
    Radial,
    LuminanceRange,
    ColorRange,
}

impl MaskExtraKind {
    pub const ALL: [Self; 5] = [Self::Brush, Self::Linear, Self::Radial, Self::LuminanceRange, Self::ColorRange];

    pub const fn kind_id(self) -> &'static str {
        match self {
            Self::Brush => "brush",
            Self::Linear => "linear",
            Self::Radial => "radial",
            Self::LuminanceRange => "luminanceRange",
            Self::ColorRange => "colorRange",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Brush => "Brush",
            Self::Linear => "Linear Gradient",
            Self::Radial => "Radial Gradient",
            Self::LuminanceRange => "Luminance Range",
            Self::ColorRange => "Color Range",
        }
    }

    pub fn step(self, dir: i8) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = Self::ALL.iter().position(|&k| k == self).unwrap_or(0) as isize;
        let next = (idx + isize::from(dir.signum())).rem_euclid(len) as usize;
        Self::ALL[next]
    }
}

/// Push-button action assigned to an encoder's click switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleAction {
    MixerPicker,
    ResetMixer,
    AutoTone,
    DebayerHotPixels,
    DebayerDeadPixels,
    DebayerAutoMeter,
    DebayerSaveCameraDefault,
    IrChromeNeutralWb,
    IrChromeRolloff,
    SuperBlueVividGold,
}

/// One of the 8 rotary knobs in Group 7 (`Masks`, shared across all 5 modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskKnob {
    SubjectAndExposure,
    SkyAndContrast,
    BackgroundAndHighlights,
    ObjectAndShadows,
    ExtraKindAndSelect,
    OverlayAndSaturation,
    InvertAndClarity,
    VisibleAndSelectMask,
}

/// Numeric develop slider binding with step and acceleration parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncoderSlot {
    pub control: &'static str,
    pub step: f64,
    pub fine_step: f64,
}

impl EncoderSlot {
    pub const fn new(control: &'static str, step: f64, fine_step: f64) -> Self {
        Self { control, step, fine_step }
    }

    /// Compute the delta to apply to `control` for a relative encoder turn (`ticks` != 0).
    pub fn compute_delta(&self, ticks: i8, fine: bool) -> f64 {
        let base = if fine { self.fine_step } else { self.step };
        let mag = f64::from(ticks.unsigned_abs());
        let accel = if fine || mag <= 1.0 { mag } else { mag * (1.0 + 0.35 * (mag - 1.0)) };
        let sign = if ticks < 0 { -1.0 } else { 1.0 };
        sign * base * accel
    }
}

/// Complete binding for one of the 8 push-button rotary encoders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EncoderBinding {
    /// Standard develop control slider (turn = adjust, push = reset to default).
    Control(EncoderSlot),
    /// Smart White Balance Temperature: wide `wb.irTemp` (permutation-aware) on DCP-free RAWs,
    /// Kelvin `wb.temp` on DCPs/JPEGs.
    SmartWbTemp,
    /// Smart White Balance Tint: wide `wb.irTint` (permutation-aware) on DCP-free RAWs,
    /// `wb.tint` on DCPs/JPEGs.
    SmartWbTint,
    /// Intentionally dark/inactive slot (e.g. WB knobs 7–8 in `MonoDebayer` Group 1).
    Empty,
    /// Push = `Swap R↔B (sRGB)` toggle; turn = cycle Swap/SwapVariant mixes.
    IrFcSwapOrCycle,
    /// Turn = cycle False-Color mixes in active `FcFamily`; push = reset mix.
    IrFcMixCycle,
    /// Turn = cycle `FcFamily`; push = reset to `All`.
    IrFcFamilyCycle,
    /// Push = `Mono from Red` toggle; turn = cycle IR Mono mixes.
    IrMonoMixCycle,
    /// Turn = cycle 29 monochrome film presets; push = reset film look.
    MonoPresetCycle,
    /// Turn = cycle 6 print toners; push = toggle toner off/on.
    MonoTonerCycle,
    /// Turn = cycle 8 base gamma curves; push = default.
    MonoGammaCycle,
    /// Turn = cycle 7 debayer modes; push = `Auto`.
    DebayerModeCycle,
    /// Turn = cycle `Off / Global / Adaptive`; push = toggle `Adaptive ↔ Off`.
    DebayerEqCycle,
    /// Turn = cycle 9 IR Chrome / 80A bases; push = reset base.
    IrChromeBaseCycle,
    /// Turn = cycle 4 E-6 finishes; push = toggle `Classic E-6 ↔ Matrix`.
    IrChromeFinishCycle,
    /// Turn = cycle 7 SuperBlue sky bases; push = toggle `SB Snow Cobalt`.
    SuperBlueBaseCycle,
    /// Turn = cycle 5 OkLCh foliage chips; push = reset to `Base`.
    SuperBlueFoliageCycle,
    /// Turn = cycle SuperBlue mono mixes; push = reset.
    SuperBlueMonoCycle,
    /// Push-only toggle/action knob with full ring illumination when active.
    Action(ToggleAction),
    /// Push-button + local adjustment knob for Group 7 (`Masks`).
    Mask(MaskKnob),
}

/// Active parameter group (one of Top Buttons `1..=7`) and its 8 encoder bindings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupSpec {
    pub name: &'static str,
    pub encoders: [EncoderBinding; ENCODER_COUNT],
}

const fn ctrl(id: &'static str, step: f64, fine: f64) -> EncoderBinding {
    EncoderBinding::Control(EncoderSlot::new(id, step, fine))
}

const LIGHT_WITH_WB: GroupSpec = GroupSpec {
    name: "Light & WB",
    encoders: [
        ctrl("light.exposure", 0.05, 0.01),
        ctrl("light.contrast", 2.0, 1.0),
        ctrl("light.highlights", 2.0, 1.0),
        ctrl("light.shadows", 2.0, 1.0),
        ctrl("light.whites", 2.0, 1.0),
        ctrl("light.blacks", 2.0, 1.0),
        EncoderBinding::SmartWbTemp,
        EncoderBinding::SmartWbTint,
    ],
};

const LIGHT_MONO_NO_WB: GroupSpec = GroupSpec {
    name: "Light (Mono)",
    encoders: [
        ctrl("light.exposure", 0.05, 0.01),
        ctrl("light.contrast", 2.0, 1.0),
        ctrl("light.highlights", 2.0, 1.0),
        ctrl("light.shadows", 2.0, 1.0),
        ctrl("light.whites", 2.0, 1.0),
        ctrl("light.blacks", 2.0, 1.0),
        EncoderBinding::Empty,
        EncoderBinding::Empty,
    ],
};

const CHANNEL_MIXER: GroupSpec = GroupSpec {
    name: "Channel Mixer R/G/B",
    encoders: [
        ctrl("channelMixer.red.red", 2.0, 1.0),
        ctrl("channelMixer.red.green", 2.0, 1.0),
        ctrl("channelMixer.red.blue", 2.0, 1.0),
        ctrl("channelMixer.green.red", 2.0, 1.0),
        ctrl("channelMixer.green.green", 2.0, 1.0),
        ctrl("channelMixer.green.blue", 2.0, 1.0),
        ctrl("channelMixer.blue.red", 2.0, 1.0),
        ctrl("channelMixer.blue.blue", 2.0, 1.0),
    ],
};

const TONE_CURVE_COLOR: GroupSpec = GroupSpec {
    name: "Tone Curve",
    encoders: [
        ctrl("curve.highlights", 2.0, 1.0),
        ctrl("curve.lights", 2.0, 1.0),
        ctrl("curve.darks", 2.0, 1.0),
        ctrl("curve.shadows", 2.0, 1.0),
        ctrl("curve.splitShadows", 2.0, 1.0),
        ctrl("curve.splitMid", 2.0, 1.0),
        ctrl("curve.splitHighlights", 2.0, 1.0),
        ctrl("curve.refineSaturation", 2.0, 1.0),
    ],
};

const TONE_CURVE_MONO: GroupSpec = GroupSpec {
    name: "Tone Curve",
    encoders: [
        ctrl("curve.highlights", 2.0, 1.0),
        ctrl("curve.lights", 2.0, 1.0),
        ctrl("curve.darks", 2.0, 1.0),
        ctrl("curve.shadows", 2.0, 1.0),
        ctrl("curve.splitShadows", 2.0, 1.0),
        ctrl("curve.splitMid", 2.0, 1.0),
        ctrl("curve.splitHighlights", 2.0, 1.0),
        ctrl("crop.angle", 0.2, 0.05),
    ],
};

const DETAIL_COLOR: GroupSpec = GroupSpec {
    name: "Texture & Detail",
    encoders: [
        ctrl("effects.texture", 2.0, 1.0),
        ctrl("effects.clarity", 2.0, 1.0),
        ctrl("effects.dehaze", 2.0, 1.0),
        ctrl("detail.sharpenAmount", 2.0, 1.0),
        ctrl("detail.sharpenDetail", 2.0, 1.0),
        ctrl("detail.nrLuminance", 2.0, 1.0),
        ctrl("detail.nrColor", 2.0, 1.0),
        ctrl("crop.angle", 0.2, 0.05),
    ],
};

const DETAIL_MONO: GroupSpec = GroupSpec {
    name: "Texture, Grain & Detail",
    encoders: [
        ctrl("effects.texture", 2.0, 1.0),
        ctrl("effects.clarity", 2.0, 1.0),
        ctrl("effects.dehaze", 2.0, 1.0),
        ctrl("detail.sharpenAmount", 2.0, 1.0),
        ctrl("detail.nrLuminance", 2.0, 1.0),
        ctrl("grain.amount", 2.0, 1.0),
        ctrl("grain.size", 2.0, 1.0),
        ctrl("grain.roughness", 2.0, 1.0),
    ],
};

const MASKS_GROUP: GroupSpec = GroupSpec {
    name: "Masks",
    encoders: [
        EncoderBinding::Mask(MaskKnob::SubjectAndExposure),
        EncoderBinding::Mask(MaskKnob::SkyAndContrast),
        EncoderBinding::Mask(MaskKnob::BackgroundAndHighlights),
        EncoderBinding::Mask(MaskKnob::ObjectAndShadows),
        EncoderBinding::Mask(MaskKnob::ExtraKindAndSelect),
        EncoderBinding::Mask(MaskKnob::OverlayAndSaturation),
        EncoderBinding::Mask(MaskKnob::InvertAndClarity),
        EncoderBinding::Mask(MaskKnob::VisibleAndSelectMask),
    ],
};

const fn hsl_group(ch: HslChannel) -> GroupSpec {
    match ch {
        HslChannel::Hue => GroupSpec {
            name: "HSL — Hue",
            encoders: [
                ctrl("mixer.red.hue", 2.0, 1.0),
                ctrl("mixer.orange.hue", 2.0, 1.0),
                ctrl("mixer.yellow.hue", 2.0, 1.0),
                ctrl("mixer.green.hue", 2.0, 1.0),
                ctrl("mixer.aqua.hue", 2.0, 1.0),
                ctrl("mixer.blue.hue", 2.0, 1.0),
                ctrl("mixer.purple.hue", 2.0, 1.0),
                ctrl("mixer.magenta.hue", 2.0, 1.0),
            ],
        },
        HslChannel::Sat => GroupSpec {
            name: "HSL — Saturation",
            encoders: [
                ctrl("mixer.red.sat", 2.0, 1.0),
                ctrl("mixer.orange.sat", 2.0, 1.0),
                ctrl("mixer.yellow.sat", 2.0, 1.0),
                ctrl("mixer.green.sat", 2.0, 1.0),
                ctrl("mixer.aqua.sat", 2.0, 1.0),
                ctrl("mixer.blue.sat", 2.0, 1.0),
                ctrl("mixer.purple.sat", 2.0, 1.0),
                ctrl("mixer.magenta.sat", 2.0, 1.0),
            ],
        },
        HslChannel::Lum => GroupSpec {
            name: "HSL — Luminance",
            encoders: [
                ctrl("mixer.red.lum", 2.0, 1.0),
                ctrl("mixer.orange.lum", 2.0, 1.0),
                ctrl("mixer.yellow.lum", 2.0, 1.0),
                ctrl("mixer.green.lum", 2.0, 1.0),
                ctrl("mixer.aqua.lum", 2.0, 1.0),
                ctrl("mixer.blue.lum", 2.0, 1.0),
                ctrl("mixer.purple.lum", 2.0, 1.0),
                ctrl("mixer.magenta.lum", 2.0, 1.0),
            ],
        },
    }
}

const BW_MIXER: GroupSpec = GroupSpec {
    name: "B&W Color Mixer",
    encoders: [
        ctrl("bw.red", 2.0, 1.0),
        ctrl("bw.orange", 2.0, 1.0),
        ctrl("bw.yellow", 2.0, 1.0),
        ctrl("bw.green", 2.0, 1.0),
        ctrl("bw.aqua", 2.0, 1.0),
        ctrl("bw.blue", 2.0, 1.0),
        ctrl("bw.purple", 2.0, 1.0),
        ctrl("bw.magenta", 2.0, 1.0),
    ],
};

const FC_MIXES: GroupSpec = GroupSpec {
    name: "IR False-Color Mixes",
    encoders: [
        EncoderBinding::IrFcSwapOrCycle,
        EncoderBinding::IrFcMixCycle,
        EncoderBinding::IrFcFamilyCycle,
        EncoderBinding::Action(ToggleAction::MixerPicker),
        EncoderBinding::Action(ToggleAction::AutoTone),
        EncoderBinding::Action(ToggleAction::ResetMixer),
        ctrl("color.vibrance", 2.0, 1.0),
        ctrl("color.saturation", 2.0, 1.0),
    ],
};

const IR_MONO_CORE: GroupSpec = GroupSpec {
    name: "IR Mono & Film",
    encoders: [
        EncoderBinding::IrMonoMixCycle,
        EncoderBinding::MonoPresetCycle,
        EncoderBinding::MonoTonerCycle,
        ctrl("mono.tonerAmount", 2.0, 1.0),
        ctrl("mono.hdCurve", 0.1, 0.05),
        ctrl("mono.halationAmount", 2.0, 1.0),
        EncoderBinding::MonoGammaCycle,
        ctrl("mono.nrStrength", 2.0, 1.0),
    ],
};

const MONO_DEBAYER_CORE: GroupSpec = GroupSpec {
    name: "Debayer & Sensor",
    encoders: [
        EncoderBinding::DebayerModeCycle,
        EncoderBinding::DebayerEqCycle,
        ctrl("debayer.equalizeStrength", 2.0, 1.0),
        EncoderBinding::Action(ToggleAction::DebayerHotPixels),
        EncoderBinding::Action(ToggleAction::DebayerDeadPixels),
        EncoderBinding::Action(ToggleAction::DebayerAutoMeter),
        EncoderBinding::Action(ToggleAction::DebayerSaveCameraDefault),
        ctrl("mono.nrStrength", 2.0, 1.0),
    ],
};

const MONO_FILM_TONERS: GroupSpec = GroupSpec {
    name: "Mono Film & Toners",
    encoders: [
        EncoderBinding::MonoPresetCycle,
        EncoderBinding::MonoGammaCycle,
        ctrl("mono.hdCurve", 0.1, 0.05),
        ctrl("mono.halationAmount", 2.0, 1.0),
        ctrl("mono.halationThreshold", 0.02, 0.01),
        EncoderBinding::MonoTonerCycle,
        ctrl("mono.tonerAmount", 2.0, 1.0),
        ctrl("mono.nrStrength", 2.0, 1.0),
    ],
};

const MONO_PHASES: GroupSpec = GroupSpec {
    name: "Sensor Phases 2x2",
    encoders: [
        ctrl("debayer.phase00", 0.01, 0.005),
        ctrl("debayer.phase01", 0.01, 0.005),
        ctrl("debayer.phase10", 0.01, 0.005),
        ctrl("debayer.phase11", 0.01, 0.005),
        ctrl("debayer.equalizeStrength", 2.0, 1.0),
        ctrl("detail.sharpenDetail", 2.0, 1.0),
        ctrl("detail.sharpenMasking", 2.0, 1.0),
        ctrl("detail.nrLuminance", 2.0, 1.0),
    ],
};

const IR_CHROME_CORE: GroupSpec = GroupSpec {
    name: "Aerochrome / 80A",
    encoders: [
        EncoderBinding::Action(ToggleAction::IrChromeNeutralWb),
        EncoderBinding::IrChromeBaseCycle,
        EncoderBinding::IrChromeFinishCycle,
        EncoderBinding::Action(ToggleAction::IrChromeRolloff),
        EncoderBinding::Action(ToggleAction::MixerPicker),
        EncoderBinding::Action(ToggleAction::ResetMixer),
        ctrl("color.vibrance", 2.0, 1.0),
        ctrl("color.saturation", 2.0, 1.0),
    ],
};

const CHROME_CALIBRATION: GroupSpec = GroupSpec {
    name: "Primary Calibration",
    encoders: [
        ctrl("calibration.shadowsTint", 2.0, 1.0),
        ctrl("calibration.redHue", 2.0, 1.0),
        ctrl("calibration.redSat", 2.0, 1.0),
        ctrl("calibration.greenHue", 2.0, 1.0),
        ctrl("calibration.greenSat", 2.0, 1.0),
        ctrl("calibration.blueHue", 2.0, 1.0),
        ctrl("calibration.blueSat", 2.0, 1.0),
        ctrl("color.vibrance", 2.0, 1.0),
    ],
};

const CHROME_GRADING: GroupSpec = GroupSpec {
    name: "Color Grading",
    encoders: [
        ctrl("grading.shadows.hue", 4.0, 1.0),
        ctrl("grading.shadows.sat", 2.0, 1.0),
        ctrl("grading.midtones.hue", 4.0, 1.0),
        ctrl("grading.midtones.sat", 2.0, 1.0),
        ctrl("grading.highlights.hue", 4.0, 1.0),
        ctrl("grading.highlights.sat", 2.0, 1.0),
        ctrl("grading.blending", 2.0, 1.0),
        ctrl("grading.balance", 2.0, 1.0),
    ],
};

const SUPERBLUE_CORE: GroupSpec = GroupSpec {
    name: "SuperBlue Sky & Foliage",
    encoders: [
        EncoderBinding::SuperBlueBaseCycle,
        EncoderBinding::SuperBlueFoliageCycle,
        EncoderBinding::SuperBlueMonoCycle,
        EncoderBinding::Action(ToggleAction::MixerPicker),
        EncoderBinding::Action(ToggleAction::ResetMixer),
        EncoderBinding::Action(ToggleAction::SuperBlueVividGold),
        ctrl("color.vibrance", 2.0, 1.0),
        ctrl("color.saturation", 2.0, 1.0),
    ],
};

/// Resolve the active [`GroupSpec`] for `(mode, group_index 0..7, hsl_channel, chrome_sub)`.
pub const fn group_for(mode: ProcessingMode, group_idx: usize, hsl: HslChannel, chrome_sub: ChromeSubGroup) -> GroupSpec {
    match group_idx {
        // Group 1 (Top1): Light + WB everywhere (knobs 7..8 dark on MonoDebayer)
        0 => match mode {
            ProcessingMode::MonoDebayer => LIGHT_MONO_NO_WB,
            _ => LIGHT_WITH_WB,
        },
        // Group 2 (Top2): Core mode engine
        1 => match mode {
            ProcessingMode::IrFalseColor => FC_MIXES,
            ProcessingMode::IrMono => IR_MONO_CORE,
            ProcessingMode::MonoDebayer => MONO_DEBAYER_CORE,
            ProcessingMode::IrChrome => IR_CHROME_CORE,
            ProcessingMode::IrSuperBlue => SUPERBLUE_CORE,
        },
        // Group 3 (Top3): Color / Film
        2 => match mode {
            ProcessingMode::IrFalseColor | ProcessingMode::IrChrome | ProcessingMode::IrSuperBlue => hsl_group(hsl),
            ProcessingMode::IrMono => BW_MIXER,
            ProcessingMode::MonoDebayer => MONO_FILM_TONERS,
        },
        // Group 4 (Top4): Deep mode tuning
        3 => match mode {
            ProcessingMode::IrFalseColor | ProcessingMode::IrMono | ProcessingMode::IrSuperBlue => CHANNEL_MIXER,
            ProcessingMode::MonoDebayer => MONO_PHASES,
            ProcessingMode::IrChrome => match chrome_sub {
                ChromeSubGroup::Calibration => CHROME_CALIBRATION,
                ChromeSubGroup::Grading => CHROME_GRADING,
            },
        },
        // Group 5 (Top5): Tone Curve everywhere
        4 => match mode {
            ProcessingMode::IrMono | ProcessingMode::MonoDebayer => TONE_CURVE_MONO,
            _ => TONE_CURVE_COLOR,
        },
        // Group 6 (Top6): Texture & Detail everywhere
        5 => match mode {
            ProcessingMode::IrMono | ProcessingMode::MonoDebayer => DETAIL_MONO,
            _ => DETAIL_COLOR,
        },
        // Group 7 (Top7): Masks everywhere
        _ => MASKS_GROUP,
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

/// Validate that every develop control referenced across all 5 modes × 7 groups exists.
pub fn unknown_controls() -> Vec<&'static str> {
    let mut bad = Vec::new();
    for mode in ProcessingMode::ALL {
        for g in 0..7 {
            for hsl in [HslChannel::Hue, HslChannel::Sat, HslChannel::Lum] {
                for cs in [ChromeSubGroup::Calibration, ChromeSubGroup::Grading] {
                    let spec = group_for(mode, g, hsl, cs);
                    for binding in spec.encoders {
                        if let EncoderBinding::Control(slot) = binding
                            && controls::find(slot.control).is_none()
                            && !bad.contains(&slot.control)
                        {
                            bad.push(slot.control);
                        }
                    }
                }
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_and_group_references_only_valid_develop_controls() {
        assert_eq!(unknown_controls(), Vec::<&str>::new());
    }

    #[test]
    fn muscle_memory_invariants_hold_across_all_five_modes() {
        for mode in ProcessingMode::ALL {
            // Group 1 knobs 1..6 are always Exposure..Blacks.
            let g1 = group_for(mode, 0, HslChannel::Hue, ChromeSubGroup::Calibration);
            let expected_light = ["light.exposure", "light.contrast", "light.highlights", "light.shadows", "light.whites", "light.blacks"];
            for (i, id) in expected_light.iter().enumerate() {
                assert!(matches!(g1.encoders[i], EncoderBinding::Control(slot) if slot.control == *id), "{mode:?} knob {i}");
            }
            // MonoDebayer leaves knobs 7..8 dark/empty instead of repurposing WB.
            if mode == ProcessingMode::MonoDebayer {
                assert_eq!(g1.encoders[6], EncoderBinding::Empty);
                assert_eq!(g1.encoders[7], EncoderBinding::Empty);
            } else {
                assert_eq!(g1.encoders[6], EncoderBinding::SmartWbTemp);
                assert_eq!(g1.encoders[7], EncoderBinding::SmartWbTint);
            }
            // Group 7 is always Masks.
            let g7 = group_for(mode, 6, HslChannel::Hue, ChromeSubGroup::Calibration);
            assert_eq!(g7.name, "Masks");
        }
    }

    #[test]
    fn fast_spin_accelerates_more_than_single_tick_in_normal_mode_only() {
        let slot = EncoderSlot::new("light.exposure", 0.05, 0.01);
        let one = slot.compute_delta(1, false);
        let three = slot.compute_delta(3, false);
        assert!(three > 3.0 * one, "normal mode should accelerate: one={one}, three={three}");
        let fine_one = slot.compute_delta(1, true);
        let fine_three = slot.compute_delta(3, true);
        assert!((fine_three - 3.0 * fine_one).abs() < 1e-9, "fine mode stays linear");
    }

    #[test]
    fn processing_mode_cycles_through_all_five_modes() {
        let mut m = ProcessingMode::IrFalseColor;
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(m);
            m = m.next();
        }
        assert_eq!(seen, ProcessingMode::ALL);
        assert_eq!(m, ProcessingMode::IrFalseColor);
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
}
