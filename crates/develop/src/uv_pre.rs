//! Non-destructive pre-demosaic Ultraviolet (UV) calibration settings (`LightCraft UV` v2).
//!
//! Stored on [`crate::DevelopSettings::uv_pre`] and omitted from JSON while at default so
//! existing IR/visible photos keep byte-for-byte identical settings and render-cache hashes.

use serde::{Deserialize, Serialize};

fn default_flat_strength() -> f64 {
    100.0
}

fn default_subtract_weight() -> f64 {
    1.0
}

/// Pre-demosaic linear RAW calibration applied in `crates/raw/src/uv_predemosaic.rs`
/// before demosaicing and colour-matrix conversion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UvPreDemosaic {
    /// Path to a diffused PTFE flat-field RAW matching camera × lens × filter × aperture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flat_field_path: Option<String>,
    /// Flat-field correction strength (`0..=100`, default `100`).
    #[serde(default = "default_flat_strength")]
    pub flat_field_strength: f64,
    /// When `true`, cancels only per-channel chromatic/dichroic corner colour shifts while
    /// preserving neutral optical vignetting (avoids lifting corner noise).
    #[serde(default)]
    pub flat_color_only: bool,
    /// Pre-demosaic PDAF horizontal line banding suppression (`0..=100`, `0` = off).
    #[serde(default)]
    pub pdaf_strength: f64,
    /// Path to a matched reference RAW for linear frame subtraction (Dark / Ambient / OOB-IR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtract_path: Option<String>,
    /// Linear subtraction scale factor (`0.0..=2.0`, default `1.0`).
    #[serde(default = "default_subtract_weight")]
    pub subtract_weight: f64,
}

impl Default for UvPreDemosaic {
    fn default() -> Self {
        Self {
            flat_field_path: None,
            flat_field_strength: default_flat_strength(),
            flat_color_only: false,
            pdaf_strength: 0.0,
            subtract_path: None,
            subtract_weight: default_subtract_weight(),
        }
    }
}

impl UvPreDemosaic {
    /// True when no pre-demosaic stage is configured (keeps default JSON/hash untouched).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// True when at least one pre-demosaic calibration stage will actually execute on decode.
    pub fn is_active(&self) -> bool {
        let has_flat = self.flat_field_path.as_deref().is_some_and(|s| !s.trim().is_empty()) && self.flat_field_strength > 0.0;
        let has_pdaf = self.pdaf_strength > 0.0;
        let has_sub = self.subtract_path.as_deref().is_some_and(|s| !s.trim().is_empty()) && self.subtract_weight > 0.0;
        has_flat || has_pdaf || has_sub
    }
}
