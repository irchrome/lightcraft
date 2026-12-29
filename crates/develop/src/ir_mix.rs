//! Fork (irchrome/lightcraft, infrared): which infrared channel mix the Channel Mixer's IR buttons put on, and the
//! mixer it went on.
//!
//! An IR mix is applied to a base mixer, not stacked on the mix before it: choosing another IR mix replaces the one
//! that is on, and choosing the one that is on again returns to the base. The pipeline works the mixes out
//! (`lightcraft_pipeline::ir_swap`); this is only what the settings keep so it survives saving, reopening and undo.

use serde::{Deserialize, Serialize};

use crate::ChannelMixer;

/// The infrared mix that is on and the mixer it was applied to ([`crate::DevelopSettings::ir_mix`]). It describes the
/// Channel Mixer only while the mixer still shows `mix` applied to `base`: once anything else changes the mixer
/// (a slider, the neutral picker, a reset, a paste), the next IR mix starts from the mixer as it is then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IrMixState {
    /// The mixer before the first IR mix of the current series (a white balance made in the mixer stays in it).
    pub base: ChannelMixer,
    /// The mix's id (`lightcraft_pipeline::ir_swap::IrMix::ALL`, e.g. `swapRB`).
    pub mix: String,
    /// Optional SuperBlue foliage colour id (`yellow`, `orange`, `red`, `pink`) applied in OkLab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foliage: Option<String>,
    /// Global mix strength in `0.0..=100.0` (default `100.0`; omitted from JSON when default).
    #[serde(default = "default_ir_mix_strength", skip_serializing_if = "is_default_ir_mix_strength")]
    pub strength: f64,
    /// Keep linear Rec.2020 luminance of the pre-mix base signal (default `false`; omitted from JSON when default).
    #[serde(default, skip_serializing_if = "is_false")]
    pub preserve_luminance: bool,
}

fn default_ir_mix_strength() -> f64 {
    100.0
}

fn is_default_ir_mix_strength(v: &f64) -> bool {
    (*v - 100.0).abs() <= 1e-9
}

fn is_false(v: &bool) -> bool {
    !*v
}

impl Default for IrMixState {
    fn default() -> Self {
        Self { base: ChannelMixer::default(), mix: String::new(), foliage: None, strength: default_ir_mix_strength(), preserve_luminance: false }
    }
}

/// Fork (irchrome/lightcraft, infrared): which curated style system wrote [`IrStyleState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IrStyleKind {
    ChromeStyle,
    MonoLook,
}

/// Explicit provenance for an applied curated style or monochrome film look
/// ([`crate::DevelopSettings::ir_style`]), so `Clear Look/Style` remains exact even after the user
/// adjusts individual tone sliders away from the preset's exact values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IrStyleState {
    pub kind: IrStyleKind,
    pub id: String,
    #[serde(default = "default_style_amount")]
    pub amount: f64,
}

fn default_style_amount() -> f64 {
    100.0
}

/// Portable infrared filter, ordered layer stack, and recipe version metadata (`IR-18`).
///
/// Stored separately from `dc:description` and written under the `lcir:` XMP namespace so
/// third-party descriptions, `crs:` edits, and unknown fields are never overwritten.
/// Does not affect pixel rendering and is omitted from JSON when unset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IrFilterMeta {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filter: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layer_order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe_version: Option<String>,
}

impl IrFilterMeta {
    pub fn is_empty(&self) -> bool {
        self.filter.trim().is_empty()
            && self.layer_order.is_empty()
            && self.recipe_id.as_deref().is_none_or(|s| s.trim().is_empty())
            && self.recipe_version.as_deref().is_none_or(|s| s.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{DevelopSettings, IrMixState, MixRow, Section};

    /// Settings without an IR mix keep their JSON (and hash); one with it reads back the same; resetting the Channel
    /// Mixer section, or the whole photo, forgets it.
    #[test]
    fn stored_only_when_set_and_reset_with_the_channel_mixer() {
        let plain = DevelopSettings::default();
        assert!(plain.to_json().get("ir_mix").is_none());
        let mut d = plain.clone();
        d.channel_mixer.red = MixRow { red: 0.0, green: 0.0, blue: 100.0 };
        d.ir_mix = Some(IrMixState { base: plain.channel_mixer, mix: "swapRB".into(), ..Default::default() });
        let back = DevelopSettings::from_json(&d.to_json()).unwrap();
        assert_eq!(back, d);
        assert_eq!(d.to_json()["ir_mix"]["mix"], json!("swapRB"));
        assert!(d.to_json()["ir_mix"].get("foliage").is_none());
        assert!(d.to_json()["ir_mix"].get("strength").is_none(), "default strength 100 must be omitted");
        assert!(d.to_json()["ir_mix"].get("preserve_luminance").is_none(), "default preserve_luminance false must be omitted");
        let mut tuned = d.clone();
        let st = tuned.ir_mix.as_mut().unwrap();
        st.strength = 42.5;
        st.preserve_luminance = true;
        assert_eq!(tuned.to_json()["ir_mix"]["strength"], json!(42.5));
        assert_eq!(tuned.to_json()["ir_mix"]["preserve_luminance"], json!(true));
        assert_eq!(DevelopSettings::from_json(&tuned.to_json()).unwrap(), tuned);
        let merged_default_strength = plain.merged(&json!({"ir_mix": {"mix": "swapRB"}})).unwrap();
        assert_eq!(merged_default_strength.ir_mix.as_ref().map(|s| (s.strength, s.preserve_luminance)), Some((100.0, false)));
        // with SuperBlue foliage set, foliage round-trips and merges cleanly
        let mut sb = d.clone();
        sb.ir_mix.as_mut().unwrap().foliage = Some("pink".into());
        assert_eq!(sb.to_json()["ir_mix"]["foliage"], json!("pink"));
        assert_eq!(DevelopSettings::from_json(&sb.to_json()).unwrap(), sb);
        let merged_sb = plain.merged(&json!({"ir_mix": {"mix": "sb-vivid-gold", "foliage": "pink"}})).unwrap();
        assert_eq!(merged_sb.ir_mix.as_ref().and_then(|s| s.foliage.as_deref()), Some("pink"));
        // a partial state (an Auto Sync delta naming only the mix) still reads
        let partial = plain.merged(&json!({"ir_mix": {"mix": "monoRed"}})).unwrap();
        assert_eq!(partial.ir_mix.map(|s| s.mix), Some("monoRed".into()));
        // B-03: pasting from a plain photo explicitly states null and clears stale ir_mix / ir_style / ir_anchor
        let plain_merge = plain.to_json_for_merge();
        assert_eq!(plain_merge["ir_mix"], json!(null));
        assert_eq!(plain_merge["ir_style"], json!(null));
        assert_eq!(plain_merge["wb"]["ir_anchor"], json!(null));
        let mut with_anchor = sb.clone();
        with_anchor.wb.ir_anchor = Some([-80.0, 20.0]);
        with_anchor.ir_style = Some(crate::IrStyleState { kind: crate::IrStyleKind::ChromeStyle, id: "summer-vintage".into(), amount: 100.0 });
        let cleared = with_anchor.merged(&plain_merge).unwrap();
        assert!(cleared.ir_mix.is_none());
        assert!(cleared.ir_style.is_none());
        assert!(cleared.wb.ir_anchor.is_none());
        // B-04: atomic replacement never leaks SuperBlue foliage onto another mix
        let replaced = sb.merged(&json!({"ir_mix": {"mix": "swapRB"}})).unwrap();
        assert_eq!(replaced.ir_mix.as_ref().map(|s| s.mix.as_str()), Some("swapRB"));
        assert_eq!(replaced.ir_mix.as_ref().and_then(|s| s.foliage.as_deref()), None);
        // Hash invariance: unset ir_style and ir_anchor are omitted from to_json()
        assert!(plain.to_json().get("ir_style").is_none());
        assert!(plain.to_json()["wb"].get("ir_anchor").is_none());
        sb.reset_section(Section::ChannelMixer);
        assert!(sb.ir_mix.is_none() && sb.channel_mixer.is_identity());
    }
}
