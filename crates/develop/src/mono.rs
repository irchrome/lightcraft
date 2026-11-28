//! Monochrome RAW debayering and monochrome film-look settings.

use serde::{Deserialize, Serialize};

/// How a raw sensor mosaic (or monochrome sensor) is turned into linear image pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebayerMode {
    /// Standard colour demosaic for CFA cameras; automatic `MonoRaw` for native monochrome (`cfa == None`)
    /// or cameras matched by a saved camera debayer rule.
    #[default]
    Auto,
    /// Bypass demosaicing completely: read every photosite 1:1 as monochrome luminance.
    MonoRaw,
    /// `MonoRaw` followed by 2×2 sub-grid phase equalization to suppress CFA-removal checkerboard.
    MonoEqualized,
    /// 2×2 block-mean monochrome binning (half resolution, lower noise, zero checkerboard).
    MonoSuperpixel,
    /// Extract only the red CFA photosites (bilinearly filled from same-channel neighbours).
    MonoChannelR,
    /// Extract only the green CFA photosites (bilinearly filled from same-channel neighbours).
    MonoChannelG,
    /// Extract only the blue CFA photosites (bilinearly filled from same-channel neighbours).
    MonoChannelB,
    /// Force standard colour AHD demosaicing (useful for A/B comparison on stripped sensors).
    ColorAhd,
    /// Force fast bilinear colour demosaicing.
    ColorBilinear,
}

impl DebayerMode {
    pub const ALL: [DebayerMode; 9] = [
        DebayerMode::Auto,
        DebayerMode::MonoRaw,
        DebayerMode::MonoEqualized,
        DebayerMode::MonoSuperpixel,
        DebayerMode::MonoChannelR,
        DebayerMode::MonoChannelG,
        DebayerMode::MonoChannelB,
        DebayerMode::ColorAhd,
        DebayerMode::ColorBilinear,
    ];

    /// Whether this mode produces a monochrome (non-colour-matrix) decoded source.
    pub fn is_mono(self) -> bool {
        matches!(
            self,
            DebayerMode::MonoRaw
                | DebayerMode::MonoEqualized
                | DebayerMode::MonoSuperpixel
                | DebayerMode::MonoChannelR
                | DebayerMode::MonoChannelG
                | DebayerMode::MonoChannelB
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DebayerMode::Auto => "auto",
            DebayerMode::MonoRaw => "monoRaw",
            DebayerMode::MonoEqualized => "monoEqualized",
            DebayerMode::MonoSuperpixel => "monoSuperpixel",
            DebayerMode::MonoChannelR => "monoChannelR",
            DebayerMode::MonoChannelG => "monoChannelG",
            DebayerMode::MonoChannelB => "monoChannelB",
            DebayerMode::ColorAhd => "colorAhd",
            DebayerMode::ColorBilinear => "colorBilinear",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "auto" => Some(DebayerMode::Auto),
            "monoRaw" | "mono_raw" => Some(DebayerMode::MonoRaw),
            "monoEqualized" | "mono_equalized" => Some(DebayerMode::MonoEqualized),
            "monoSuperpixel" | "mono_superpixel" => Some(DebayerMode::MonoSuperpixel),
            "monoChannelR" | "mono_channel_r" => Some(DebayerMode::MonoChannelR),
            "monoChannelG" | "mono_channel_g" => Some(DebayerMode::MonoChannelG),
            "monoChannelB" | "mono_channel_b" => Some(DebayerMode::MonoChannelB),
            "colorAhd" | "color_ahd" => Some(DebayerMode::ColorAhd),
            "colorBilinear" | "color_bilinear" => Some(DebayerMode::ColorBilinear),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DebayerMode::Auto => "Auto",
            DebayerMode::MonoRaw => "Mono Raw (No Debayer)",
            DebayerMode::MonoEqualized => "Mono Equalized (2×2)",
            DebayerMode::MonoSuperpixel => "Mono Superpixel (2×2 Bin)",
            DebayerMode::MonoChannelR => "Red Channel Only",
            DebayerMode::MonoChannelG => "Green Channel Only",
            DebayerMode::MonoChannelB => "Blue Channel Only",
            DebayerMode::ColorAhd => "Color (AHD)",
            DebayerMode::ColorBilinear => "Color (Bilinear)",
        }
    }
}

/// Strategy for 2×2 sub-grid phase equalization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqualizeMethod {
    Off,
    /// Single global 4-phase gain estimated from smooth image regions.
    Global,
    /// 2D optical surface + local tile residual equalization to compensate radial microlens/CFA shading.
    #[default]
    Adaptive,
}

impl EqualizeMethod {
    pub const ALL: [EqualizeMethod; 3] = [EqualizeMethod::Off, EqualizeMethod::Global, EqualizeMethod::Adaptive];

    pub fn as_str(self) -> &'static str {
        match self {
            EqualizeMethod::Off => "off",
            EqualizeMethod::Global => "global",
            EqualizeMethod::Adaptive => "adaptive",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "off" => Some(EqualizeMethod::Off),
            "global" => Some(EqualizeMethod::Global),
            "adaptive" => Some(EqualizeMethod::Adaptive),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EqualizeMethod::Off => "Off",
            EqualizeMethod::Global => "Global",
            EqualizeMethod::Adaptive => "Adaptive",
        }
    }
}

/// Manual multiplicative gains for each 2×2 sub-grid phase `(row%2, col%2)`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhaseGains {
    pub p00: f64,
    pub p01: f64,
    pub p10: f64,
    pub p11: f64,
}

impl Default for PhaseGains {
    fn default() -> Self {
        Self { p00: 1.0, p01: 1.0, p10: 1.0, p11: 1.0 }
    }
}

impl PhaseGains {
    pub fn as_array_f32(self) -> [f32; 4] {
        [self.p00 as f32, self.p01 as f32, self.p10 as f32, self.p11 as f32]
    }
}

/// Per-photo raw debayering & sensor cleanup parameters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DebayerSettings {
    pub mode: DebayerMode,
    pub equalize: EqualizeMethod,
    pub equalize_strength: f64,
    pub phase_gains: PhaseGains,
    pub mono_hot_pixels: bool,
    pub mono_dead_pixels: bool,
    pub auto_meter: bool,
}

impl Default for DebayerSettings {
    fn default() -> Self {
        Self {
            mode: DebayerMode::Auto,
            equalize: EqualizeMethod::Adaptive,
            equalize_strength: 100.0,
            phase_gains: PhaseGains::default(),
            mono_hot_pixels: true,
            mono_dead_pixels: true,
            auto_meter: false,
        }
    }
}

impl DebayerSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Monochrome base display gamma curve presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonoGamma {
    /// Leave LightCraft's standard display encoding unchanged.
    #[default]
    Default,
    /// Classic sRGB-like piecewise curve (gamma 2.222, toe slope 4.5).
    Srgb222,
    Pure22,
    Soft18,
    Hard24,
    Linear10,
    Low15,
    High28,
}

impl MonoGamma {
    pub const ALL: [MonoGamma; 8] = [
        MonoGamma::Default,
        MonoGamma::Srgb222,
        MonoGamma::Pure22,
        MonoGamma::Soft18,
        MonoGamma::Hard24,
        MonoGamma::Linear10,
        MonoGamma::Low15,
        MonoGamma::High28,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MonoGamma::Default => "default",
            MonoGamma::Srgb222 => "srgb222",
            MonoGamma::Pure22 => "pure22",
            MonoGamma::Soft18 => "soft18",
            MonoGamma::Hard24 => "hard24",
            MonoGamma::Linear10 => "linear10",
            MonoGamma::Low15 => "low15",
            MonoGamma::High28 => "high28",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "default" => Some(MonoGamma::Default),
            "srgb222" => Some(MonoGamma::Srgb222),
            "pure22" => Some(MonoGamma::Pure22),
            "soft18" => Some(MonoGamma::Soft18),
            "hard24" => Some(MonoGamma::Hard24),
            "linear10" => Some(MonoGamma::Linear10),
            "low15" => Some(MonoGamma::Low15),
            "high28" => Some(MonoGamma::High28),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MonoGamma::Default => "Standard (Pipeline)",
            MonoGamma::Srgb222 => "sRGB (2.222)",
            MonoGamma::Pure22 => "Pure 2.2",
            MonoGamma::Soft18 => "Soft 1.8",
            MonoGamma::Hard24 => "Hard 2.4",
            MonoGamma::Linear10 => "Linear 1.0",
            MonoGamma::Low15 => "Low Contrast 1.5",
            MonoGamma::High28 => "High Contrast 2.8",
        }
    }

    /// `(gamma, toe_slope)` relative to sRGB (returns `None` for `Default`).
    pub fn params(self) -> Option<(f32, f32)> {
        match self {
            MonoGamma::Default => None,
            MonoGamma::Srgb222 => Some((2.222, 4.5)),
            MonoGamma::Pure22 => Some((2.2, 0.0)),
            MonoGamma::Soft18 => Some((1.8, 0.0)),
            MonoGamma::Hard24 => Some((2.4, 0.0)),
            MonoGamma::Linear10 => Some((1.0, 0.0)),
            MonoGamma::Low15 => Some((1.5, 0.0)),
            MonoGamma::High28 => Some((2.8, 0.0)),
        }
    }
}

/// Quick print toning styles for monochrome photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonoToner {
    #[default]
    None,
    Sepia,
    WarmSilver,
    Selenium,
    Platinum,
    Cyanotype,
}

impl MonoToner {
    pub const ALL: [MonoToner; 6] =
        [MonoToner::None, MonoToner::Sepia, MonoToner::WarmSilver, MonoToner::Selenium, MonoToner::Platinum, MonoToner::Cyanotype];

    pub fn as_str(self) -> &'static str {
        match self {
            MonoToner::None => "none",
            MonoToner::Sepia => "sepia",
            MonoToner::WarmSilver => "warmSilver",
            MonoToner::Selenium => "selenium",
            MonoToner::Platinum => "platinum",
            MonoToner::Cyanotype => "cyanotype",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "none" | "neutral" => Some(MonoToner::None),
            "sepia" => Some(MonoToner::Sepia),
            "warmSilver" | "warm_silver" => Some(MonoToner::WarmSilver),
            "selenium" => Some(MonoToner::Selenium),
            "platinum" => Some(MonoToner::Platinum),
            "cyanotype" => Some(MonoToner::Cyanotype),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MonoToner::None => "Neutral",
            MonoToner::Sepia => "Sepia",
            MonoToner::WarmSilver => "Warm Silver",
            MonoToner::Selenium => "Selenium",
            MonoToner::Platinum => "Platinum",
            MonoToner::Cyanotype => "Cyanotype",
        }
    }

    /// Multiplicative RGB tint weights (calibrated from clean-room print recipes; Sepia = [1.07, 0.74, 0.43]).
    pub fn weights(self) -> [f32; 3] {
        match self {
            MonoToner::None => [1.0, 1.0, 1.0],
            MonoToner::Sepia => [1.07, 0.74, 0.43],
            MonoToner::WarmSilver => [1.03, 0.99, 0.92],
            MonoToner::Selenium => [1.02, 0.96, 1.04],
            MonoToner::Platinum => [1.04, 1.00, 0.94],
            MonoToner::Cyanotype => [0.72, 0.92, 1.12],
        }
    }
}

/// Monochrome film-look parameters (H&D characteristic curve, halation, mono NR, base gamma, toner).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonoFilm {
    pub gamma: MonoGamma,
    /// H&D curve shape S (`0.0` = off; `2.0` = Silver Halide).
    pub hd_curve_s: f64,
    /// Highlight halation/bloom strength (`0..100`).
    pub halation_amount: f64,
    /// Highlight halation threshold (`0.50..0.99`, default `0.86`).
    pub halation_threshold: f64,
    /// Edge-preserving trimmed-7 monochrome noise reduction (`0..100`).
    pub nr_strength: f64,
    pub toner: MonoToner,
    /// Toner blend strength (`0..100`).
    pub toner_amount: f64,
}

impl Default for MonoFilm {
    fn default() -> Self {
        Self {
            gamma: MonoGamma::Default,
            hd_curve_s: 0.0,
            halation_amount: 0.0,
            halation_threshold: 0.86,
            nr_strength: 0.0,
            toner: MonoToner::None,
            toner_amount: 0.0,
        }
    }
}

impl MonoFilm {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
