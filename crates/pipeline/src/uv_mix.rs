//! Fork (`edition: "uv"`): clean-room ultraviolet false-colour palettes, single-shot UV+B+G
//! (Bee/Bug) wavelength-order mapping, and exposure-safe two-layer UV white balance.
//!
//! All channel palettes are defined between linear sRGB primaries (white-preserving: every row
//! sums to `1.0`) and conjugated into the pipeline's linear Rec.2020 Channel Mixer (`P · S · P⁻¹`).
//! When `preserve_luminance` is enabled (`IR-17`), the conjugated matrix is projected onto the exact
//! Rec.2020 luminance-preserving affine subspace `M_lum = M + 1 · (yᵀ - yᵀ M)` so both Rec.2020
//! luminance (`yᵀ M_lum = yᵀ`) and neutral white (`M_lum · 1 = 1`) are preserved on CPU and GPU.

use lightcraft_color::Mat3;
use lightcraft_develop::{DevelopSettings, IrMixState, MixRow, WhiteBalance};

use crate::SourceInfo;
use crate::ir_swap::{IR_MIX_ERROR, srgb_matrix_to_rec2020};
use crate::local::{ir_wb_matrix_for, ir_wb_matrix_max_norm_for};

/// Rec.2020 luminance weights (matching `local.rs` and `finish.wgsl`).
const REC2020_LUMA: [f64; 3] = [0.2627, 0.6780, 0.0593];

/// Clean-room ultraviolet channel palettes (reflected UV 320–400 nm and single-shot UV+B+G).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UvPalette {
    /// Standard reproducible PTFE reflected-UV palette (380–400 nm blue, 345–365 nm yellow, grey neutral).
    Standard,
    /// Wavelength-inverted R↔B swap (`BGR`): cyan-blue UV skies and natural warm UV portrait skin tones.
    WavelengthBGR,
    /// 65 % R↔B blend: softer skies and gentle warm shift on UV portraits.
    SoftBGR,
    /// Single-shot `UV+Blue+Green` (`UG5 / U-330 / ZWB3 + S8612 / TSN575`) wavelength-ordered LMS rotation
    /// (`-120°`: `R(UV)→B`, `B→G`, `G→R` — spectral opposite of Aerochrome).
    UvBgLms,
    /// Single-shot `UV+Blue+Green` preserving human Blue and Green with UV shown in Red.
    UvBgNoSwap,
    /// UV Monochrome from Red channel (highest UV-A SNR/acuity; removes green dichroic corners).
    UvMonoRed,
    /// UV Monochrome from Green channel (emphasizes shorter UV-A < 355 nm).
    UvMonoGreen,
    /// UV Monochrome luminance (`Rec.709` luma after PTFE white balance).
    UvMonoLuma,
}

impl UvPalette {
    /// Every UV palette with its command id, English UI label, and tooltip description.
    pub const ALL: [(Self, &'static str, &'static str, &'static str); 8] = [
        (Self::Standard, "uvStandard", "Standard UV (PTFE)", "Reproducible PTFE false-colour palette: blue, yellow, and neutral grey"),
        (Self::WavelengthBGR, "uvBGR", "Red ↔ Blue (BGR)", "Swap Red and Blue: cyan-blue skies and warm natural skin tones in UV portraits"),
        (Self::SoftBGR, "uvSoftBGR", "Soft BGR (65%)", "65% Red ↔ Blue blend for gentle warm skin and subtle sky colour"),
        (Self::UvBgLms, "uvBgLms", "Bee / Bug LMS (-120°)", "Single-shot UV+B+G wavelength order (R(UV)→B, B→G, G→R): blue sky, yellow UV absorbers"),
        (
            Self::UvBgNoSwap,
            "uvBgNoSwap",
            "Bee / Bug No-Swap",
            "Single-shot UV+B+G keeping visible Blue and Green in place with UV highlighted in Red",
        ),
        (Self::UvMonoRed, "uvMonoRed", "UV Mono (Red)", "Sharpest UV-A monochrome from the Red channel; eliminates green dichroic corner casts"),
        (Self::UvMonoGreen, "uvMonoGreen", "UV Mono (Green)", "Deeper UV-A monochrome emphasizing shorter wavelengths (<355 nm)"),
        (Self::UvMonoLuma, "uvMonoLuma", "UV Mono (Luma)", "Balanced luminance monochrome after white balance; masks wide-angle dichroic rings"),
    ];

    /// Reflected UV (320–400 nm) palettes shown in the `UV-REFLECTED` workspace.
    pub const REFLECTED: [Self; 6] = [Self::Standard, Self::WavelengthBGR, Self::SoftBGR, Self::UvMonoRed, Self::UvMonoGreen, Self::UvMonoLuma];

    /// Single-shot UV+B+G (`Bee / Bug`) palettes shown in the `UV-BG / BEE` workspace.
    pub const BEE_BUG: [Self; 2] = [Self::UvBgLms, Self::UvBgNoSwap];

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, i, _, _)| *i == id).map(|(p, _, _, _)| *p)
    }

    pub fn id(self) -> &'static str {
        Self::ALL.iter().find(|(p, _, _, _)| *p == self).map_or("", |(_, i, _, _)| i)
    }

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(p, _, _, _)| *p == self).map_or("", |(_, _, l, _)| l)
    }

    pub fn tip(self) -> &'static str {
        Self::ALL.iter().find(|(p, _, _, _)| *p == self).map_or("", |(_, _, _, tip)| tip)
    }

    /// True when the palette produces monochrome output (luminance preservation is not applicable).
    pub const fn is_mono(self) -> bool {
        matches!(self, Self::UvMonoRed | Self::UvMonoGreen | Self::UvMonoLuma)
    }

    /// Default luminance preservation for this palette (on for `-120°` Bee/Bug so `B→G` transfer
    /// does not amplify perceived grain 6×).
    pub const fn default_preserve_luminance(self) -> bool {
        matches!(self, Self::UvBgLms)
    }

    /// The sRGB primary mixing matrix (rows: R, G, B outputs; columns: R, G, B inputs).
    pub fn srgb(self) -> Mat3 {
        match self {
            Self::Standard | Self::UvBgNoSwap => Mat3::IDENTITY,
            Self::WavelengthBGR => Mat3([[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]),
            Self::SoftBGR => Mat3([[0.35, 0.0, 0.65], [0.0, 1.0, 0.0], [0.65, 0.0, 0.35]]),
            // R(UV) -> B, B -> G, G -> R  (exact -120° LMS wavelength order)
            Self::UvBgLms => Mat3([[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]),
            Self::UvMonoRed => Mat3([[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
            Self::UvMonoGreen => Mat3([[0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]]),
            Self::UvMonoLuma => Mat3([[0.2126, 0.7152, 0.0722], [0.2126, 0.7152, 0.0722], [0.2126, 0.7152, 0.0722]]),
        }
    }

    /// Linear Rec.2020 matrix for `self` with `strength` (`0..=1`) and optional exact Rec.2020
    /// luminance preservation (`M_lum = M + 1 · (yᵀ - yᵀ M)`).
    pub fn rec2020(self, strength: f64, preserve_luminance: bool) -> Mat3 {
        let s = strength.clamp(0.0, 1.0);
        let target = self.srgb();
        let blended = Mat3(std::array::from_fn(|r| {
            std::array::from_fn(|c| {
                let id = if r == c { 1.0 } else { 0.0 };
                id * (1.0 - s) + target.0[r][c] * s
            })
        }));
        let m = srgb_matrix_to_rec2020(blended);
        if preserve_luminance && !self.is_mono() { project_preserve_luminance(m) } else { m }
    }
}

/// Project a white-preserving Rec.2020 matrix `m` onto the exact luminance-preserving subspace:
/// `M_lum = M + 1 · (yᵀ - yᵀ M)`. Preserves both `yᵀ M_lum = yᵀ` and `M_lum · 1 = 1`.
pub fn project_preserve_luminance(m: Mat3) -> Mat3 {
    let mut y_m = [0.0f64; 3];
    for c in 0..3 {
        y_m[c] = REC2020_LUMA[0] * m.0[0][c] + REC2020_LUMA[1] * m.0[1][c] + REC2020_LUMA[2] * m.0[2][c];
    }
    let delta = [REC2020_LUMA[0] - y_m[0], REC2020_LUMA[1] - y_m[1], REC2020_LUMA[2] - y_m[2]];
    Mat3(std::array::from_fn(|r| std::array::from_fn(|c| m.0[r][c] + delta[c])))
}

/// Encode `(palette, strength_pct, preserve_luminance)` into the `IrMixState::mix` identifier so
/// round-tripping, active-button state, and Undo work without adding extra fields to `IrMixState`.
pub fn encode_uv_mix_key(palette: UvPalette, strength_pct: f64, preserve_luminance: bool) -> String {
    let s = strength_pct.clamp(0.0, 100.0).round() as u32;
    let pl = preserve_luminance && !palette.is_mono();
    if s == 100 && pl == palette.default_preserve_luminance() {
        palette.id().to_string()
    } else {
        format!("{}:{s}:{}", palette.id(), if pl { "lum" } else { "raw" })
    }
}

/// Decode an `IrMixState::mix` key written by [`encode_uv_mix_key`].
pub fn decode_uv_mix_key(key: &str) -> Option<(UvPalette, f64, bool)> {
    if let Some(p) = UvPalette::from_id(key) {
        return Some((p, 100.0, p.default_preserve_luminance()));
    }
    let mut parts = key.split(':');
    let p = UvPalette::from_id(parts.next()?)?;
    let s: u32 = parts.next()?.parse().ok()?;
    let mode = parts.next()?;
    if parts.next().is_some() || s > 100 {
        return None;
    }
    let pl = match mode {
        "lum" => true,
        "raw" => false,
        _ => return None,
    };
    Some((p, f64::from(s), pl))
}

fn mixer_matrix(m: &lightcraft_develop::ChannelMixer) -> Option<Mat3> {
    let rows = m.rows();
    if rows.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    Some(Mat3(rows.map(|r| r.map(|v| v * 0.01))))
}

fn write_scaled(out: &mut lightcraft_develop::ChannelMixer, m: Mat3) -> f64 {
    let mut peak = 0.0f64;
    for r in 0..3 {
        for c in 0..3 {
            peak = peak.max(m.0[r][c].abs() * 100.0);
        }
    }
    let scale = if peak > 200.0 { 200.0 / peak } else { 1.0 };
    let row = |r: usize| MixRow {
        red: (m.0[r][0] * 100.0 * scale).clamp(-200.0, 200.0),
        green: (m.0[r][1] * 100.0 * scale).clamp(-200.0, 200.0),
        blue: (m.0[r][2] * 100.0 * scale).clamp(-200.0, 200.0),
    };
    out.red = row(0);
    out.green = row(1);
    out.blue = row(2);
    if scale < 1.0 { (1.0 / scale).log2() } else { 0.0 }
}

/// Returns the active UV palette `(palette, strength_pct, preserve_luminance)` if `d.channel_mixer`
/// still matches the recorded `d.ir_mix` UV state.
pub fn active_uv_palette(d: &DevelopSettings) -> Option<(UvPalette, f64, bool)> {
    let state = d.ir_mix.as_ref()?;
    let (palette, strength, preserve_lum) = decode_uv_mix_key(&state.mix)?;
    let base_m = mixer_matrix(&state.base)?;
    let mut expected = state.base;
    write_scaled(&mut expected, palette.rec2020(strength / 100.0, preserve_lum).mul(&base_m));
    let matches = expected.rows().iter().flatten().zip(d.channel_mixer.rows().iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4);
    matches.then_some((palette, strength, preserve_lum))
}

/// Apply `palette` with `strength_pct` (`0..=100`) and `preserve_luminance` to `d` (replaces any
/// active UV/IR mix without stacking). Choosing `UvPalette::Standard` or `UvPalette::UvBgNoSwap`
/// cleanly restores the base mixer and clears `d.ir_mix`.
pub fn apply_uv_palette(d: &mut DevelopSettings, palette: UvPalette, strength_pct: f64, preserve_luminance: bool) -> Result<f64, &'static str> {
    let strength_pct = strength_pct.clamp(0.0, 100.0);
    let base = if active_uv_palette(d).is_some() {
        d.ir_mix.as_ref().map_or(d.channel_mixer, |s| s.base)
    } else if crate::ir_swap::active_ir_mix(d).is_some() || crate::ir_swap::active_hub_ir_mix(d).is_some() {
        d.ir_mix.as_ref().map_or(d.channel_mixer, |s| s.base)
    } else {
        d.channel_mixer
    };
    let base_m = mixer_matrix(&base).ok_or(IR_MIX_ERROR)?;
    if matches!(palette, UvPalette::Standard | UvPalette::UvBgNoSwap) || strength_pct <= 1e-6 {
        d.channel_mixer = base;
        d.ir_mix = None;
        return Ok(0.0);
    }
    let m = palette.rec2020(strength_pct / 100.0, preserve_luminance).mul(&base_m);
    let darker = write_scaled(&mut d.channel_mixer, m);
    d.ir_mix = Some(IrMixState {
        base,
        mix: encode_uv_mix_key(palette, strength_pct, preserve_luminance),
        foliage: None,
        strength: strength_pct,
        preserve_luminance,
    });
    Ok(darker)
}

/// Effective combined wide `(temp, tint)` including the `IR-08` fine trim around the base anchor.
pub fn effective_wide_wb_sliders(wb: &WhiteBalance) -> (f64, f64) {
    let max = lightcraft_develop::ir_wb::IR_WB_MAX;
    let t = (wb.ir_temp + wb.uv_trim_temp).clamp(-max, max);
    let ti = (wb.ir_tint + wb.uv_trim_tint).clamp(-max, max);
    (t, ti)
}

/// Wide UV/IR white-balance matrix combining base anchor (`ir_temp`/`ir_tint`) with fine trim
/// (`uv_trim_temp`/`uv_trim_tint`) and applying exposure-safe max-gain normalization when
/// `wb.uv_safe_highlights` is enabled so unclipped UV clouds stay below `1.0`.
pub fn wide_wb_matrix_for(info: &SourceInfo, wb: &WhiteBalance) -> Option<Mat3> {
    if wb.mode == lightcraft_develop::WbMode::AsShot {
        return None;
    }
    let (t, ti) = effective_wide_wb_sliders(wb);
    if t.abs() < 1e-9 && ti.abs() < 1e-9 {
        return None;
    }
    if wb.uv_safe_highlights { ir_wb_matrix_max_norm_for(info, t, ti) } else { ir_wb_matrix_for(info, t, ti) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_uv_palette_keeps_white_neutral_and_luminance_projection_is_exact() {
        for &(palette, _, _, _) in &UvPalette::ALL {
            for preserve_lum in [false, true] {
                let m = palette.rec2020(1.0, preserve_lum);
                let w = m.apply([1.0, 1.0, 1.0]);
                for c in w {
                    assert!((c - 1.0).abs() < 1e-6, "{palette:?} preserve_lum={preserve_lum}: white={w:?}");
                }
                if preserve_lum && !palette.is_mono() {
                    for sample in [[0.8, 0.2, 0.5], [0.1, 0.9, 0.3], [0.2, 0.3, 0.9]] {
                        let y_in = REC2020_LUMA[0] * sample[0] + REC2020_LUMA[1] * sample[1] + REC2020_LUMA[2] * sample[2];
                        let out = m.apply(sample);
                        let y_out = REC2020_LUMA[0] * out[0] + REC2020_LUMA[1] * out[1] + REC2020_LUMA[2] * out[2];
                        assert!((y_in - y_out).abs() < 1e-6, "{palette:?}: y_in={y_in} y_out={y_out} for {sample:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn uv_bg_lms_maps_uv_red_to_blue_blue_to_green_green_to_red() {
        let s = UvPalette::UvBgLms.srgb();
        assert_eq!(s.apply([1.0, 0.0, 0.0]), [0.0, 0.0, 1.0]); // R(UV) -> B
        assert_eq!(s.apply([0.0, 0.0, 1.0]), [0.0, 1.0, 0.0]); // B -> G
        assert_eq!(s.apply([0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]); // G -> R
    }

    #[test]
    fn applying_and_switching_palettes_never_stacks_and_restores_base() {
        let mut d = DevelopSettings::default();
        apply_uv_palette(&mut d, UvPalette::WavelengthBGR, 100.0, false).unwrap();
        assert_eq!(active_uv_palette(&d), Some((UvPalette::WavelengthBGR, 100.0, false)));
        apply_uv_palette(&mut d, UvPalette::UvBgLms, 80.0, true).unwrap();
        assert_eq!(active_uv_palette(&d), Some((UvPalette::UvBgLms, 80.0, true)));
        apply_uv_palette(&mut d, UvPalette::Standard, 100.0, false).unwrap();
        assert!(active_uv_palette(&d).is_none());
        assert!(d.channel_mixer.is_identity());
    }

    #[test]
    fn exposure_safe_uv_wb_never_boosts_any_channel_above_unity() {
        let info = SourceInfo::default();
        let mut wb = WhiteBalance { mode: lightcraft_develop::WbMode::Custom, ir_temp: -3.1, ir_tint: -82.5, ..Default::default() };
        let m_standard = wide_wb_matrix_for(&info, &wb).unwrap();
        wb.uv_safe_highlights = true;
        let m_safe = wide_wb_matrix_for(&info, &wb).unwrap();
        let g_std = m_standard.apply([0.0, 1.0, 0.0])[1];
        let g_safe = m_safe.apply([0.0, 1.0, 0.0])[1];
        assert!(g_std > 1.2, "standard IR WB boosts green past 1.0 at ir_tint=-82.5 (got {g_std})");
        assert!(g_safe <= 1.0 + 1e-6, "exposure-safe UV WB must cap channel gain at <= 1.0 (got {g_safe})");
        // Chromaticity ratio between channels stays identical!
        let r_std = m_standard.apply([1.0, 0.0, 0.0])[0];
        let r_safe = m_safe.apply([1.0, 0.0, 0.0])[0];
        assert!(((r_std / g_std) - (r_safe / g_safe)).abs() < 1e-5, "hue/neutrality ratio must match");
    }
}
