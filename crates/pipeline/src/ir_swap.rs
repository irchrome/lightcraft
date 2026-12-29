//! Fork (irchrome/lightcraft, infrared): channel mixes between sRGB primaries.
//!
//! The Channel Mixer works on linear Rec.2020. Swapping its red and blue output rows there turns the
//! gold sky of a white-balanced infrared frame teal (h ≈ 216°) and pushes dark foliage towards
//! salmon, where sRGB-based editors give the classic azure sky (h ≈ 251°). Every [`IrMix`] here is
//! defined between sRGB primaries, as those editors do it, and applied to a base mixer:
//! `P · S · P⁻¹ · B`, with `P` linear sRGB → linear Rec.2020, `S` the mix and `B` the mixer before
//! the first IR mix of the current series (so a white balance or a neutral pick made before stays
//! in). Each `S` keeps white white (its rows sum to one), hence so does the result. A result past
//! the ±200 % sliders is scaled down as a whole, like the neutral picker does: colours stay, the
//! photo comes out darker by `darker` EV.
//!
//! The buttons choose one mix ([`choose_ir_mix`]): another mix replaces the one that is on (never
//! stacks on it: after "Mono from Red" every row is the same and a further mix stacked on it did
//! nothing), and the mix that is on, chosen again, returns to the base. The settings keep the base
//! and the mix ([`IrMixState`]); a mixer changed since by anything else becomes the next base.

use lightcraft_color::{Mat3, REC2020, SRGB};
use lightcraft_develop::{ChannelMixer, DevelopSettings, IrMixState, MixRow};

#[path = "ir_mix_catalog.rs"]
pub mod catalog;

/// What a mix refuses with: a value that is not a number (a damaged mixer).
pub const IR_MIX_ERROR: &str = "This Channel Mixer can't be mixed further: reset it, then try again";

/// The infrared channel mixes the fork offers, all between sRGB primaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrMix {
    /// Red and blue swapped: the classic false-colour swap (blue sky, cream or gold foliage).
    SwapRB,
    /// Red and green swapped.
    SwapRG,
    /// Green and blue swapped.
    SwapGB,
    /// Red input goes to green, green to blue, blue to red.
    RotateRGB,
    /// Red input goes to blue, blue to green, green to red.
    RotateRBG,
    /// Red and blue 70 % swapped: softer sky, pastel pink or gold foliage.
    SwapRB70,
    /// Red and blue 30 % swapped: mostly false colour, warm red to rust foliage.
    SwapRB30,
    /// Every output takes the red input: monochrome from the channel that carries most infrared.
    MonoRed,
}

impl IrMix {
    /// Every mix with its command id and English label (translated in the UI).
    pub const ALL: [(IrMix, &'static str, &'static str); 8] = [
        (IrMix::SwapRB, "swapRB", "Red ↔ Blue"),
        (IrMix::SwapRG, "swapRG", "Red ↔ Green"),
        (IrMix::SwapGB, "swapGB", "Green ↔ Blue"),
        (IrMix::RotateRGB, "rotateRGB", "Rotate R → G → B"),
        (IrMix::RotateRBG, "rotateRBG", "Rotate R → B → G"),
        (IrMix::SwapRB70, "swapRB70", "Red ↔ Blue 70 %"),
        (IrMix::SwapRB30, "swapRB30", "Red ↔ Blue 30 %"),
        (IrMix::MonoRed, "monoRed", "Mono from Red (IR)"),
    ];

    /// The mix named `id` (see [`IrMix::ALL`]).
    pub fn from_id(id: &str) -> Option<IrMix> {
        IrMix::ALL.iter().find(|(_, i, _)| *i == id).map(|(m, _, _)| *m)
    }

    /// The mix's command id (see [`IrMix::ALL`]).
    pub fn id(self) -> &'static str {
        IrMix::ALL.iter().find(|(m, _, _)| *m == self).map_or("", |(_, id, _)| id)
    }

    /// The mix between sRGB primaries (rows: red, green, blue outputs; columns: inputs).
    pub fn srgb(self) -> Mat3 {
        let partial = |s: f64| Mat3([[1.0 - s, 0.0, s], [0.0, 1.0, 0.0], [s, 0.0, 1.0 - s]]);
        match self {
            IrMix::SwapRB => Mat3([[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]]),
            IrMix::SwapRG => Mat3([[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]),
            IrMix::SwapGB => Mat3([[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]]),
            IrMix::RotateRGB => Mat3([[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            IrMix::RotateRBG => Mat3([[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]),
            IrMix::SwapRB70 => partial(0.7),
            IrMix::SwapRB30 => partial(0.3),
            IrMix::MonoRed => Mat3([[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
        }
    }

    /// The same mix expressed on the mixer's linear Rec.2020: `P · S · P⁻¹`.
    pub fn rec2020(self) -> Mat3 {
        srgb_matrix_to_rec2020(self.srgb())
    }
}

/// Express an sRGB primary mix `srgb` on the mixer's linear Rec.2020: `P · S · P⁻¹`.
pub fn srgb_matrix_to_rec2020(srgb: Mat3) -> Mat3 {
    let p = SRGB.to_space(&REC2020);
    // P is built from fixed, non-collinear primaries: its inverse exists
    let p_inv = p.inverse().unwrap_or(Mat3::IDENTITY);
    p.mul(&srgb).mul(&p_inv)
}

/// The swap between sRGB primaries on Rec.2020 (kept for callers of the first fork version).
pub fn swap_rb_srgb_matrix() -> Mat3 {
    IrMix::SwapRB.rec2020()
}

/// Apply a 3×3 unit sRGB mix matrix `rows_unit` to `m`, scaling into ±200 % when needed.
pub fn apply_srgb_matrix(rows_unit: [[f64; 3]; 3], m: &ChannelMixer) -> Result<(ChannelMixer, f64), &'static str> {
    let mut new = srgb_matrix_to_rec2020(Mat3(rows_unit)).mul(&Mat3(m.rows())).0;
    if new.iter().flatten().any(|v| !v.is_finite()) {
        return Err(IR_MIX_ERROR);
    }
    let max = new.iter().flatten().map(|v| v.abs()).fold(0.0, f64::max);
    let scaled = if max > 200.0 { 200.0 / max } else { 1.0 };
    let snap = |v: f64| if (v - v.round()).abs() < 1e-6 { v.round() + 0.0 } else { v };
    for v in new.iter_mut().flatten() {
        *v = snap(*v * scaled);
    }
    let row = |r: usize| MixRow { red: new[r][0], green: new[r][1], blue: new[r][2] };
    Ok((ChannelMixer { red: row(0), green: row(1), blue: row(2) }, -scaled.log2() + 0.0))
}

/// The mixer after `mix` (see the module docs) and how much darker the photo comes out (EV, 0 when
/// it fits the sliders). A value within 1e-6 % of a whole per cent snaps to it, so slider values
/// stay whole and swapping the default mixer twice gives back the identity.
pub fn apply_ir_mix(mix: IrMix, m: &ChannelMixer) -> Result<(ChannelMixer, f64), &'static str> {
    apply_srgb_matrix(mix.srgb().0, m)
}

/// The red/blue swap between sRGB primaries (`develop.mixerSwapRBsRGB`).
pub fn mixer_swap_rb_srgb(m: &ChannelMixer) -> Result<(ChannelMixer, f64), &'static str> {
    apply_ir_mix(IrMix::SwapRB, m)
}

/// How far a mixer coefficient (per cent) may be from the mix worked out again and still count as it.
const SAME: f64 = 1e-6;

fn mixer_matches(a: &ChannelMixer, b: &ChannelMixer) -> bool {
    a.rows().iter().flatten().zip(b.rows().iter().flatten()).all(|(x, y)| (x - y).abs() <= SAME)
}

fn find_srgb_spec(id: &str) -> Option<&'static catalog::HubIrMixSpec> {
    catalog::find_hub_ir_mix(id).or_else(|| crate::ir_chrome::find_extra_chrome_spec(id))
}

/// The hub IR mix spec that `d` currently shows (including the 8 built-in `IrMix` entries), if
/// the mixer still matches the spec applied to `IrMixState::base`.
pub fn active_hub_ir_mix(d: &DevelopSettings) -> Option<&'static catalog::HubIrMixSpec> {
    let state = d.ir_mix.as_ref()?;
    let spec = find_srgb_spec(&state.mix)?;
    let (want, _) = apply_srgb_matrix(spec.rows_unit, &state.base).ok()?;
    mixer_matches(&want, &d.channel_mixer).then_some(spec)
}

/// The IR mix the Channel Mixer of `d` shows: the one its [`IrMixState`] names, while the mixer is still that mix
/// applied to the state's base. `None` once anything else changed the mixer.
pub fn active_ir_mix(d: &DevelopSettings) -> Option<IrMix> {
    let state = d.ir_mix.as_ref()?;
    let mix = IrMix::from_id(&state.mix)?;
    let (want, _) = apply_ir_mix(mix, &state.base).ok()?;
    mixer_matches(&want, &d.channel_mixer).then_some(mix)
}

fn choose_srgb_mix_inner(d: &mut DevelopSettings, id: &str, rows_unit: [[f64; 3]; 3]) -> Result<f64, &'static str> {
    let active_spec = active_hub_ir_mix(d);
    let (base, prev_strength, prev_luma) = match (&d.ir_mix, active_spec) {
        (Some(state), Some(spec)) => {
            let same_special = spec.family == "chrome" || spec.filters.contains(&"superblue");
            if same_special { (state.base, 100.0, false) } else { (state.base, state.strength, state.preserve_luminance) }
        }
        _ => (d.channel_mixer, 100.0, false),
    };
    if active_spec.is_some_and(|s| s.id == id || s.ir_mix_id == Some(id)) {
        d.channel_mixer = base;
        d.ir_mix = None;
        return Ok(0.0);
    }
    let next_spec = find_srgb_spec(id);
    let next_special = next_spec.is_some_and(|s| s.family == "chrome" || s.filters.contains(&"superblue"));
    let (strength, preserve_luminance) = if next_special { (100.0, false) } else { (prev_strength, prev_luma) };
    let (mixer, darker) = apply_srgb_matrix(rows_unit, &base)?;
    d.channel_mixer = mixer;
    d.ir_mix = Some(IrMixState { base, mix: id.to_string(), foliage: None, strength, preserve_luminance });
    Ok(darker)
}

/// Choose hub IR mix `spec` for settings `d` with the same replace-not-stack and toggle semantics
/// as [`choose_ir_mix`].
pub fn choose_hub_ir_mix(d: &mut DevelopSettings, spec: &catalog::HubIrMixSpec) -> Result<f64, &'static str> {
    let id = spec.ir_mix_id.unwrap_or(spec.id);
    choose_srgb_mix_inner(d, id, spec.rows_unit)
}

/// Choose IR mix `mix` for settings `d` (an IR mix button): `mix` applied to the base mixer, replacing the IR mix
/// that is on; `mix` itself when it is on: back to the base, with no IR mix on. The base is the state's while
/// [`active_ir_mix`] holds, else the mixer as it is now. Returns how much darker the photo comes out (EV, see
/// [`apply_ir_mix`]); the Channel Mixer section's eye is left to the caller.
pub fn choose_ir_mix(d: &mut DevelopSettings, mix: IrMix) -> Result<f64, &'static str> {
    choose_srgb_mix_inner(d, mix.id(), mix.srgb().0)
}

/// Minimum positive linear Rec.2020 luminance for local IR luminance preservation.
/// Below this threshold (non-positive, zero, or ~−16 EV deep black), luminance scaling falls back to `g`.
pub const IR_LUMA_EPS: f32 = 1e-6;

/// Maximum gain multiplier for local IR luminance preservation (+2 EV).
/// Caps shadow amplification and prevents extreme boosts when a permuted colour has near-zero luminance.
pub const IR_LUMA_MAX_GAIN: f32 = 4.0;

/// Scale `t` by a common factor in linear Rec.2020 so `Y(t)` matches `Y(g)`, before gamut compression.
/// Falls back to `g` when either luminance is non-positive / below [`IR_LUMA_EPS`] or the ratio/result
/// is not finite, and caps the gain at [`IR_LUMA_MAX_GAIN`].
#[inline]
pub fn preserve_luminance_2020(g: [f32; 3], t: [f32; 3]) -> [f32; 3] {
    let yg = lightcraft_color::luminance_2020(g);
    let yt = lightcraft_color::luminance_2020(t);
    if !(yg.is_finite() && yt.is_finite() && yg > IR_LUMA_EPS && yt > IR_LUMA_EPS) {
        return g;
    }
    let ratio = yg / yt;
    if !(ratio.is_finite() && ratio > 0.0) {
        return g;
    }
    let gain = ratio.min(IR_LUMA_MAX_GAIN);
    let out = [t[0] * gain, t[1] * gain, t[2] * gain];
    if out.iter().any(|v| !v.is_finite()) { g } else { out }
}

/// Resolve the effective global channel mixer `G` and the pre-IR base mixer `B` for `s`.
/// When the `channelMixer` section is disabled, both `G` and `B` are identity.
/// Otherwise `G` is `s.channel_mixer`, and `B` is `s.ir_mix.base` iff [`active_hub_ir_mix`]
/// confirms the saved IR mix still matches `s.channel_mixer`; else `B` equals `G`.
pub fn effective_global_and_base_mixer(s: &DevelopSettings) -> (ChannelMixer, ChannelMixer) {
    if !s.section_enabled("channelMixer") {
        let id = ChannelMixer::default();
        return (id, id);
    }
    let g = s.channel_mixer;
    let b = match (&s.ir_mix, active_hub_ir_mix(s)) {
        (Some(state), Some(_)) => state.base,
        _ => g,
    };
    (g, b)
}

/// Map a non-inherit [`lightcraft_develop::MaskIrMix`] to its [`IrMix`] (`None` for `Inherit` and `Base`).
pub fn mask_ir_mix_to_ir_mix(mode: lightcraft_develop::MaskIrMix) -> Option<IrMix> {
    use lightcraft_develop::MaskIrMix;
    match mode {
        MaskIrMix::Inherit | MaskIrMix::Base => None,
        MaskIrMix::SwapRB => Some(IrMix::SwapRB),
        MaskIrMix::SwapRG => Some(IrMix::SwapRG),
        MaskIrMix::SwapGB => Some(IrMix::SwapGB),
        MaskIrMix::RotateRGB => Some(IrMix::RotateRGB),
        MaskIrMix::RotateRBG => Some(IrMix::RotateRBG),
    }
}

/// Resolve a mask's local channel mixer `M` and exposure darkening `darker` (EV) against `s`.
/// Returns `Ok(None)` when `mode == MaskIrMix::Inherit`, `Ok(Some((B, 0.0)))` for `Base`,
/// or `apply_ir_mix(mix, &B)` for any permutation.
pub fn resolve_mask_ir_mix(s: &DevelopSettings, mode: lightcraft_develop::MaskIrMix) -> Result<Option<(ChannelMixer, f64)>, &'static str> {
    if mode.is_inherit() {
        return Ok(None);
    }
    let (_, base) = effective_global_and_base_mixer(s);
    match mask_ir_mix_to_ir_mix(mode) {
        None => Ok(Some((base, 0.0))),
        Some(mix) => apply_ir_mix(mix, &base).map(Some),
    }
}

/// Number of `f32` words packed per mask for GPU local IR channel mixing (`strength`,
/// `preserve_luma`, `needs_gamut`, and the 9 row-major entries of `C · M`).
pub const MASK_IR_WORDS: usize = 12;

/// Precomputed per-mask local IR channel mix data used by CPU and GPU finish stages.
#[derive(Clone, Copy, Debug)]
pub struct MaskIrMixEntry {
    /// Strength in `0.0..=1.0` (`0.0` = inactive / `inherit`).
    pub strength: f32,
    /// Whether to preserve linear Rec.2020 luminance relative to `g = C · G · x`.
    pub preserve_luma: bool,
    /// `1.0` when `M` is non-identity (needs local IR gamut compression when global `ir_gamut` is off), else `0.0`.
    pub needs_gamut: f32,
    /// Row-major 3×3 matrix `C · M` on linear Rec.2020.
    pub matrix: [[f32; 3]; 3],
}

impl MaskIrMixEntry {
    /// Inactive entry (`inherit` or strength 0).
    pub const INACTIVE: Self =
        Self { strength: 0.0, preserve_luma: false, needs_gamut: 0.0, matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };

    /// Pack into [`MASK_IR_WORDS`] floats for the GPU `aux` buffer.
    pub fn words(&self) -> [f32; MASK_IR_WORDS] {
        [
            self.strength,
            if self.preserve_luma { 1.0 } else { 0.0 },
            self.needs_gamut,
            self.matrix[0][0],
            self.matrix[0][1],
            self.matrix[0][2],
            self.matrix[1][0],
            self.matrix[1][1],
            self.matrix[1][2],
            self.matrix[2][0],
            self.matrix[2][1],
            self.matrix[2][2],
        ]
    }
}

fn compose3(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

/// Precomputed global IR channel-mix interpolation parameters used by CPU and GPU finish stages (`IR-17`).
#[derive(Clone, Copy, Debug)]
pub struct GlobalIrMixEntry {
    /// Blend strength in `0.0..=1.0` between `base_matrix * x` and (optionally luminance-preserved) `mix_matrix * x`.
    pub strength: f32,
    /// Keep linear Rec.2020 luminance of the pre-mix base signal before gamut compression.
    pub preserve_luma: bool,
    /// Smooth IR gamut-compression coverage in `0.0..=1.0` (`1.0` when base/WB/DCP already activates global `ir_gamut`, else `strength`).
    pub gamut_cov: f32,
    /// Row-major 3×3 matrix `C · B` (calibration composed with pre-IR base mixer) on linear Rec.2020.
    pub base_matrix: [[f32; 3]; 3],
    /// Row-major 3×3 matrix `C · G` (calibration composed with full active mix) on linear Rec.2020.
    pub mix_matrix: [[f32; 3]; 3],
}

/// Prepare global IR mix interpolation when an active hub IR mix has `strength < 100%` or
/// `preserve_luminance == true`. Returns `None` for the default `(100%, false)` so existing
/// edits take the exact original single-matrix path with zero drift.
pub fn prepare_global_ir_mix(s: &DevelopSettings) -> Option<GlobalIrMixEntry> {
    if !s.section_enabled("channelMixer") {
        return None;
    }
    let state = s.ir_mix.as_ref()?;
    let _spec = active_hub_ir_mix(s)?;
    let strength = if state.strength.is_finite() { (state.strength / 100.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
    if strength >= 1.0 - 1e-6 && !state.preserve_luminance {
        return None;
    }
    let calib = if s.section_enabled("calibration") { crate::colorops::calibration_matrix(&s.calibration) } else { None };
    let identity = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let b_mat = crate::colorops::channel_mixer_matrix(&state.base).unwrap_or(identity);
    let g_mat = crate::colorops::channel_mixer_matrix(&s.channel_mixer).unwrap_or(identity);
    let (base_matrix, mix_matrix) = match calib {
        Some(c) => (compose3(c, b_mat), compose3(c, g_mat)),
        None => (b_mat, g_mat),
    };
    let gamut_cov = if crate::ir_gamut::active(s) { 1.0 } else { strength };
    Some(GlobalIrMixEntry { strength, preserve_luma: state.preserve_luminance, gamut_cov, base_matrix, mix_matrix })
}

/// Precompute per-mask `C · M` entries for `masks` (in the same order as `masks::evaluated`).
/// Returns an empty `Vec` when no mask introduces an effective difference from `G`, so the
/// per-pixel stage keeps its original path unchanged.
pub fn prepare_mask_ir_mixes<'a>(s: &DevelopSettings, masks: impl IntoIterator<Item = &'a lightcraft_develop::Mask>) -> Vec<MaskIrMixEntry> {
    let calib = if s.section_enabled("calibration") { crate::colorops::calibration_matrix(&s.calibration) } else { None };
    let (g_mixer, base) = effective_global_and_base_mixer(s);
    let identity = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut entries = Vec::new();
    let mut any_differs = false;

    for m in masks {
        let mode = m.adjust.ir_mix;
        let strength = if m.adjust.ir_strength.is_finite() { (m.adjust.ir_strength / 100.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
        if mode.is_inherit() || strength <= 0.0 {
            entries.push(MaskIrMixEntry::INACTIVE);
            continue;
        }
        let resolved = match mask_ir_mix_to_ir_mix(mode) {
            None => Ok(base),
            Some(mix) => apply_ir_mix(mix, &base).map(|(mx, _)| mx),
        };
        let Ok(m_mixer) = resolved else {
            entries.push(MaskIrMixEntry::INACTIVE);
            continue;
        };
        if !mixer_matches(&m_mixer, &g_mixer) {
            any_differs = true;
        }
        let m_mat = crate::colorops::channel_mixer_matrix(&m_mixer).unwrap_or(identity);
        let matrix = match calib {
            Some(c) => compose3(c, m_mat),
            None => m_mat,
        };
        let needs_gamut = if m_mixer.is_identity() { 0.0 } else { 1.0 };
        entries.push(MaskIrMixEntry { strength, preserve_luma: m.adjust.ir_preserve_luminance, needs_gamut, matrix });
    }

    if any_differs { entries } else { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// Every mix keeps white white: each row of the result sums to 100 % (times the scale).
    #[test]
    fn every_mix_keeps_white() {
        for (mix, id, _) in IrMix::ALL {
            let (m, darker) = apply_ir_mix(mix, &ChannelMixer::default()).unwrap();
            let k = 2f64.powf(-darker) * 100.0;
            for r in m.rows() {
                assert!(close(r.iter().sum::<f64>(), k, 1e-4), "{id}: {:?}", m.rows());
            }
        }
    }

    /// The identity becomes `P·S·P⁻¹`: published BT.2087 primaries give red-from-blue ≈ 69.6 % and
    /// blue-from-red ≈ 147.6 % for the swap.
    #[test]
    fn the_swap_matches_the_published_primaries() {
        let (m, darker) = mixer_swap_rb_srgb(&ChannelMixer::default()).unwrap();
        let rows = m.rows();
        assert_eq!(darker, 0.0);
        assert!(close(rows[0][2], 69.6, 0.2) && close(rows[2][0], 147.6, 0.2), "{rows:?}");
    }

    /// Swaps twice give the mix back (exactly for whole per cents); rotations three times.
    #[test]
    fn swaps_twice_and_rotations_thrice_give_the_mix_back() {
        for (mix, n) in [(IrMix::SwapRB, 2), (IrMix::SwapRG, 2), (IrMix::SwapGB, 2), (IrMix::RotateRGB, 3), (IrMix::RotateRBG, 3)] {
            let mut m = ChannelMixer::default();
            for _ in 0..n {
                m = apply_ir_mix(mix, &m).unwrap().0;
            }
            assert!(m.is_identity(), "{mix:?}: {:?}", m.rows());
        }
        let picked = ChannelMixer {
            red: MixRow { red: 57.9, ..MixRow::default() },
            green: MixRow { green: 163.6, ..MixRow::default() },
            blue: MixRow { blue: 45.0, ..MixRow::default() },
        };
        let back = mixer_swap_rb_srgb(&mixer_swap_rb_srgb(&picked).unwrap().0).unwrap().0;
        for (b, p) in back.rows().iter().flatten().zip(picked.rows().iter().flatten()) {
            assert!(close(*b, *p, 1e-9), "{back:?}");
        }
    }

    /// The defining property: an sRGB colour comes out with its sRGB channels mixed by `S`.
    #[test]
    fn mixes_act_on_srgb_colours() {
        let to2020 = SRGB.to_space(&REC2020);
        let back = to2020.inverse().unwrap();
        let gold = [0.9, 0.6, 0.2];
        for (mix, want) in [
            (IrMix::SwapRB, [0.2, 0.6, 0.9]),
            (IrMix::SwapRG, [0.6, 0.9, 0.2]),
            (IrMix::RotateRGB, [0.2, 0.9, 0.6]),
            (IrMix::SwapRB70, [0.41, 0.6, 0.69]),
            (IrMix::MonoRed, [0.9, 0.9, 0.9]),
        ] {
            let got = back.apply(mix.rec2020().apply(to2020.apply(gold)));
            for (g, w) in got.iter().zip(want) {
                assert!(close(*g, w, 1e-9), "{mix:?}: {got:?}");
            }
        }
    }

    /// A result past ±200 % is scaled down as a whole and says how much darker it is.
    #[test]
    fn a_mix_past_the_sliders_is_scaled_and_says_by_how_much() {
        let strong = ChannelMixer { red: MixRow { red: 200.0, ..MixRow::default() }, ..ChannelMixer::default() };
        let (m, darker) = mixer_swap_rb_srgb(&strong).unwrap();
        assert!(darker > 0.0, "{darker}");
        assert!(m.rows().iter().flatten().all(|v| v.abs() <= 200.0 + 1e-9), "{:?}", m.rows());
    }

    #[test]
    fn ids_round_trip() {
        for (mix, id, _) in IrMix::ALL {
            assert_eq!(IrMix::from_id(id), Some(mix));
            assert_eq!(mix.id(), id);
        }
        assert_eq!(IrMix::from_id("nope"), None);
    }

    /// A mixer with a white balance in it (as a neutral pick leaves it).
    fn picked() -> ChannelMixer {
        ChannelMixer {
            red: MixRow { red: 57.9, ..MixRow::default() },
            green: MixRow { green: 163.6, ..MixRow::default() },
            blue: MixRow { blue: 45.0, ..MixRow::default() },
        }
    }

    fn with_mixer(m: ChannelMixer) -> DevelopSettings {
        DevelopSettings { channel_mixer: m, ..DevelopSettings::default() }
    }

    /// The owner's bug: after "Mono from Red" every row was the same and further mixes, stacked on it, did nothing.
    /// Another mix now replaces it: exactly that mix on the mixer from before the first one.
    #[test]
    fn a_mix_after_mono_from_red_replaces_it() {
        let mut d = with_mixer(picked());
        choose_ir_mix(&mut d, IrMix::MonoRed).unwrap();
        let mono = d.channel_mixer.rows();
        assert!(mono.iter().all(|r| r.iter().zip(mono[0]).all(|(a, b)| close(*a, b, 1e-9))), "mono: {mono:?}");
        assert_eq!(active_ir_mix(&d), Some(IrMix::MonoRed));
        let darker = choose_ir_mix(&mut d, IrMix::SwapRB).unwrap();
        let (want, want_darker) = apply_ir_mix(IrMix::SwapRB, &picked()).unwrap();
        assert_eq!((d.channel_mixer, darker), (want, want_darker), "the swap on the picked mixer, not on mono");
        assert_eq!(active_ir_mix(&d), Some(IrMix::SwapRB));
        assert_eq!(d.ir_mix.as_ref().map(|s| s.base), Some(picked()));
        // every mix in turn: never stacked, never scaled further
        for (mix, _, _) in IrMix::ALL.into_iter().chain(IrMix::ALL) {
            if active_ir_mix(&d) == Some(mix) {
                continue;
            }
            choose_ir_mix(&mut d, mix).unwrap();
            assert_eq!(d.channel_mixer, apply_ir_mix(mix, &picked()).unwrap().0, "{mix:?}");
        }
    }

    /// The mix that is on, chosen again, returns to the base: no IR mix is on then.
    #[test]
    fn the_mix_that_is_on_chosen_again_returns_to_the_base() {
        for (mix, _, _) in IrMix::ALL {
            let mut d = with_mixer(picked());
            choose_ir_mix(&mut d, mix).unwrap();
            assert_ne!(d.channel_mixer, picked(), "{mix:?}");
            assert_eq!(choose_ir_mix(&mut d, mix).unwrap(), 0.0);
            assert_eq!((d.channel_mixer, d.ir_mix.clone(), active_ir_mix(&d)), (picked(), None, None), "{mix:?}");
        }
    }

    /// A mixer changed by anything else after a mix (here a slider) is the next mix's base; the stale state says
    /// no mix is on.
    #[test]
    fn a_mixer_changed_since_is_the_next_base() {
        let mut d = with_mixer(picked());
        choose_ir_mix(&mut d, IrMix::SwapRB).unwrap();
        d.channel_mixer.green.green = 120.0;
        assert_eq!(active_ir_mix(&d), None);
        let changed = d.channel_mixer;
        choose_ir_mix(&mut d, IrMix::SwapRB).unwrap();
        assert_eq!(d.channel_mixer, apply_ir_mix(IrMix::SwapRB, &changed).unwrap().0, "a swap of the changed mixer, not a toggle");
        assert_eq!(d.ir_mix.map(|s| s.base), Some(changed));
    }

    /// A state that names no known mix, or whose base can't be mixed, is not a mix that is on.
    #[test]
    fn a_damaged_state_is_no_mix() {
        let mut d = with_mixer(picked());
        d.ir_mix = Some(IrMixState { base: picked(), mix: "nope".into(), ..Default::default() });
        assert_eq!(active_ir_mix(&d), None);
        choose_ir_mix(&mut d, IrMix::SwapGB).unwrap();
        assert_eq!(d.channel_mixer, apply_ir_mix(IrMix::SwapGB, &picked()).unwrap().0);
    }

    #[test]
    fn hub_catalog_includes_all_builtins_and_applies_cleanly() {
        for (mix, id, _) in IrMix::ALL {
            let spec = catalog::find_hub_ir_mix(id).expect("built-in present in hub catalog");
            let want = mix.srgb().0;
            for (r_got, r_want) in spec.rows_unit.iter().zip(want.iter()) {
                for (g, w) in r_got.iter().zip(r_want.iter()) {
                    assert!(close(*g, *w, 1e-6), "{id}: {spec:?}");
                }
            }
        }
        for (i, spec) in catalog::HUB_IR_MIXES.iter().enumerate() {
            for (ri, r) in spec.rows_unit.iter().enumerate() {
                assert!(close(r.iter().sum::<f64>(), 1.0, 1e-6), "{} row {ri} must sum to 1.0: {:?}", spec.id, spec.rows_unit);
            }
            for prev in &catalog::HUB_IR_MIXES[..i] {
                let same = spec.rows_unit.iter().flatten().zip(prev.rows_unit.iter().flatten()).all(|(a, b)| close(*a, *b, 1e-6));
                assert!(!same, "duplicate sRGB matrix between {} and {}", prev.id, spec.id);
            }
            let (m, _darker) = apply_srgb_matrix(spec.rows_unit, &picked()).unwrap();
            assert!(m.rows().iter().flatten().all(|v| v.is_finite() && v.abs() <= 200.0 + 1e-9), "{}", spec.id);
        }

        // BUG 1 regression: `panel-swap-mixer-6` keeps slightly cool/green clouds neutral without negative-green clipping.
        let m6 = catalog::find_hub_ir_mix("panel-swap-mixer-6").unwrap();
        let cloud_out = Mat3(m6.rows_unit).apply([0.92, 1.00, 0.90]);
        assert!(cloud_out[1] > 0.80 && (cloud_out[1] - cloud_out[0]).abs() < 0.05, "panel-swap-mixer-6 cloud: {cloud_out:?}");
    }

    // -----------------------------------------------------------------------------------------
    // R1–R10: Local per-mask IR channel mix render tests (docs/ir-mask-channel-mix-tests.md)

    fn test_scene(w: usize, h: usize) -> lightcraft_raster::Rgb32f {
        // Distinct R/G/B patches, neutral grey strip, saturated patch, dark shadow & HDR patch.
        lightcraft_raster::Rgb32f::from_fn(w, h, |x, y| {
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            if fy < 0.2 {
                // Neutral grey ramp
                let g = 0.02 + 0.6 * fx;
                [g, g, g]
            } else if fy < 0.4 {
                // Distinct channels (foliage/gold-like: R > G > B)
                [0.45, 0.25, 0.08]
            } else if fy < 0.6 {
                // Saturated blue/cyan-like (B > G > R)
                [0.05, 0.18, 0.55]
            } else if fy < 0.8 {
                // Very saturated / near-gamut-edge
                [0.65, 0.04, 0.02]
            } else if fx < 0.5 {
                // Dark shadow
                [0.0004, 0.0002, 0.0001]
            } else {
                // Bright HDR
                [2.4, 0.8, 0.3]
            }
        })
    }

    fn full_mask(id: u32, mode: lightcraft_develop::MaskIrMix) -> lightcraft_develop::Mask {
        use lightcraft_develop::{LocalAdjustments, Mask, MaskComponent, MaskOp, MaskShape};
        Mask {
            id,
            name: format!("Mask {id}"),
            visible: true,
            invert: false,
            refine: 0.0,
            on_photo: true,
            components: vec![MaskComponent {
                name: None,
                op: MaskOp::Add,
                invert: false,
                shape: MaskShape::Linear { start: lightcraft_geom::Point::new(2.0, 0.5), end: lightcraft_geom::Point::new(2.01, 0.5) },
            }],
            adjust: LocalAdjustments { ir_mix: mode, ..Default::default() },
        }
    }

    fn left_half_mask(id: u32, mode: lightcraft_develop::MaskIrMix) -> lightcraft_develop::Mask {
        use lightcraft_develop::{LocalAdjustments, Mask, MaskComponent, MaskOp, MaskShape};
        Mask {
            id,
            name: format!("Left {id}"),
            visible: true,
            invert: false,
            refine: 0.0,
            on_photo: true,
            components: vec![MaskComponent {
                name: None,
                op: MaskOp::Add,
                invert: false,
                shape: MaskShape::Linear { start: lightcraft_geom::Point::new(0.499, 0.5), end: lightcraft_geom::Point::new(0.501, 0.5) },
            }],
            adjust: LocalAdjustments { ir_mix: mode, ..Default::default() },
        }
    }

    fn px_max_diff(a: &lightcraft_raster::Rgba8, b: &lightcraft_raster::Rgba8) -> u8 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.data.iter().zip(&b.data).flat_map(|(x, y)| (0..3).map(move |c| x[c].abs_diff(y[c]))).max().unwrap_or(0)
    }

    fn rect_max_diff(a: &lightcraft_raster::Rgba8, b: &lightcraft_raster::Rgba8, x0: usize, x1: usize, y0: usize, y1: usize) -> u8 {
        let mut max = 0u8;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = a.data[y * a.width + x];
                let q = b.data[y * b.width + x];
                for c in 0..3 {
                    max = max.max(p[c].abs_diff(q[c]));
                }
            }
        }
        max
    }

    /// R1: Local swapRG, rotateRGB and rotateRBG over global swapRB match their global equivalents inside
    /// and leave outside unchanged; rotateRGB and rotateRBG produce distinct channel orders.
    #[test]
    fn r1_local_permutations_match_global_reference_and_cycle_directions() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(64, 64);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(64, 64);

        let mut global_rb = DevelopSettings::default();
        choose_ir_mix(&mut global_rb, IrMix::SwapRB).unwrap();
        let ref_rb = crate::render(&src, &info, &global_rb, &req).image;

        let mut outs = Vec::new();
        for (local_mode, global_mix) in
            [(MaskIrMix::SwapRG, IrMix::SwapRG), (MaskIrMix::RotateRGB, IrMix::RotateRGB), (MaskIrMix::RotateRBG, IrMix::RotateRBG)]
        {
            let mut s = global_rb.clone();
            s.masks.push(left_half_mask(1, local_mode));
            let got = crate::render(&src, &info, &s, &req).image;

            let mut ref_s = DevelopSettings::default();
            choose_ir_mix(&mut ref_s, global_mix).unwrap();
            let ref_img = crate::render(&src, &info, &ref_s, &req).image;

            // Inside (left side, away from boundary): matches global reference of same mix from base B.
            assert_eq!(rect_max_diff(&got, &ref_img, 0, 28, 0, 64), 0, "{local_mode:?} inside");
            // Outside (right side): matches global R<->B untouched.
            assert_eq!(rect_max_diff(&got, &ref_rb, 36, 64, 0, 64), 0, "{local_mode:?} outside");
            outs.push(got);
        }
        // Distinct cyclic directions must differ on the distinct-channel patch (y in 16..38, x in 4..24).
        assert!(rect_max_diff(&outs[1], &outs[2], 4, 24, 16, 38) > 15, "rotateRGB vs rotateRBG must differ");
    }

    /// R2: Neutral-picked base, then global monoRed, then local `base` and `swapGB`.
    #[test]
    fn r2_base_and_swap_over_singular_mono_red_preserve_picked_base() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(64, 64);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(64, 64);

        let mut base_s = with_mixer(picked());
        let ref_base = crate::render(&src, &info, &base_s, &req).image;

        choose_ir_mix(&mut base_s, IrMix::MonoRed).unwrap();
        let ref_mono = crate::render(&src, &info, &base_s, &req).image;

        // Local `base` returns the picked base inside, keeps monoRed outside.
        let mut s_base = base_s.clone();
        s_base.masks.push(left_half_mask(1, MaskIrMix::Base));
        let got_base = crate::render(&src, &info, &s_base, &req).image;
        assert_eq!(rect_max_diff(&got_base, &ref_base, 0, 28, 0, 64), 0, "local base inside");
        assert_eq!(rect_max_diff(&got_base, &ref_mono, 36, 64, 0, 64), 0, "mono outside");

        // Local `swapGB` applies swapGB to the picked base (not singular monoRed).
        let mut ref_gb_s = with_mixer(picked());
        choose_ir_mix(&mut ref_gb_s, IrMix::SwapGB).unwrap();
        let ref_gb = crate::render(&src, &info, &ref_gb_s, &req).image;

        let mut s_gb = base_s.clone();
        s_gb.masks.push(left_half_mask(1, MaskIrMix::SwapGB));
        let got_gb = crate::render(&src, &info, &s_gb, &req).image;
        assert_eq!(rect_max_diff(&got_gb, &ref_gb, 0, 28, 0, 64), 0, "local swapGB over monoRed");
        assert_eq!(rect_max_diff(&got_gb, &ref_mono, 36, 64, 0, 64), 0, "mono outside");
    }

    /// R3: Manual channel mixer edit invalidates stale IrMixState base; disabling channelMixer section
    /// makes G and B identity while keeping local mixes working; re-enabling restores manual base.
    #[test]
    fn r3_manual_mixer_edit_and_disabled_channel_mixer_section() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(48, 48);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(48, 48);

        let mut s = with_mixer(picked());
        choose_ir_mix(&mut s, IrMix::SwapRB).unwrap();
        // Manual edit invalidates IrMixState::base
        s.channel_mixer.green.green = 120.0;
        assert_eq!(active_hub_ir_mix(&s), None);
        let manual = s.channel_mixer;
        assert_eq!(effective_global_and_base_mixer(&s), (manual, manual));

        // Disabling channelMixer section makes G=I, B=I, local swapRG still works from identity!
        let mut s_off = s.clone();
        s_off.set_section_enabled("channelMixer", false);
        s_off.masks.push(full_mask(1, MaskIrMix::SwapRG));
        let got_off = crate::render(&src, &info, &s_off, &req).image;

        let mut ref_id_rg = DevelopSettings::default();
        choose_ir_mix(&mut ref_id_rg, IrMix::SwapRG).unwrap();
        let ref_off = crate::render(&src, &info, &ref_id_rg, &req).image;
        assert_eq!(px_max_diff(&got_off, &ref_off), 0, "disabled channelMixer uses identity base");

        // Re-enabling restores manual mixer as base
        let mut s_on = s.clone();
        s_on.masks.push(full_mask(1, MaskIrMix::SwapRG));
        let got_on = crate::render(&src, &info, &s_on, &req).image;
        let mut ref_manual_rg = with_mixer(manual);
        choose_ir_mix(&mut ref_manual_rg, IrMix::SwapRG).unwrap();
        let ref_on = crate::render(&src, &info, &ref_manual_rg, &req).image;
        assert_eq!(px_max_diff(&got_on, &ref_on), 0, "re-enabled channelMixer uses manual base");
    }

    /// R4: No replacement vs inherit, hidden mask, zero strength, zero alpha, and identical mix
    /// keep output bit-identical; saturated background without global IR has no gamut-compression leak.
    #[test]
    fn r4_no_op_cases_and_no_gamut_compression_leak_without_global_ir() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(64, 64);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(64, 64);

        let plain = DevelopSettings::default();
        assert!(!crate::ir_gamut::active(&plain));
        let ref_plain = crate::render(&src, &info, &plain, &req).image;

        // 1. inherit
        let mut s = plain.clone();
        s.masks.push(full_mask(1, MaskIrMix::Inherit));
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s, &req).image, &ref_plain), 0, "inherit");

        // 2. hidden mask
        let mut s = plain.clone();
        let mut m = full_mask(1, MaskIrMix::SwapRB);
        m.visible = false;
        s.masks.push(m);
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s, &req).image, &ref_plain), 0, "hidden");

        // 3. zero strength
        let mut s = plain.clone();
        let mut m = full_mask(1, MaskIrMix::SwapRB);
        m.adjust.ir_strength = 0.0;
        s.masks.push(m);
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s, &req).image, &ref_plain), 0, "zero strength");

        // 4. zero alpha (amount = 0)
        let mut s = plain.clone();
        let mut m = full_mask(1, MaskIrMix::SwapRB);
        m.adjust.amount = 0.0;
        s.masks.push(m);
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s, &req).image, &ref_plain), 0, "zero alpha");

        // 5. same mix as global (base when global is identity)
        let mut s = plain.clone();
        s.masks.push(full_mask(1, MaskIrMix::Base));
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s, &req).image, &ref_plain), 0, "same as global");

        // 6. half-mask swapRB without global IR: right half (including saturated patch) is 100% untouched!
        let mut s = plain.clone();
        s.masks.push(left_half_mask(1, MaskIrMix::SwapRB));
        let got = crate::render(&src, &info, &s, &req).image;
        assert_eq!(rect_max_diff(&got, &ref_plain, 36, 64, 0, 64), 0, "saturated background untouched without global IR");
    }

    /// R5: Amount 50 + strength 100 == Amount 100 + strength 50; Amount 200 + strength 100 clamps to 1 (no extrapolation).
    #[test]
    fn r5_amount_and_strength_equivalence_and_clamping() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(48, 48);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(48, 48);

        let mut a = DevelopSettings::default();
        let mut m1 = full_mask(1, MaskIrMix::SwapRB);
        m1.adjust.amount = 50.0;
        m1.adjust.ir_strength = 100.0;
        a.masks.push(m1);

        let mut b = DevelopSettings::default();
        let mut m2 = full_mask(1, MaskIrMix::SwapRB);
        m2.adjust.amount = 100.0;
        m2.adjust.ir_strength = 50.0;
        b.masks.push(m2);

        assert_eq!(px_max_diff(&crate::render(&src, &info, &a, &req).image, &crate::render(&src, &info, &b, &req).image), 0);

        // Amount 200 with strength 100 must equal Amount 100 with strength 100 (clamped at 1.0, no extrapolation).
        let mut c100 = DevelopSettings::default();
        c100.masks.push(full_mask(1, MaskIrMix::SwapRB));
        let mut c200 = DevelopSettings::default();
        let mut m200 = full_mask(1, MaskIrMix::SwapRB);
        m200.adjust.amount = 200.0;
        c200.masks.push(m200);
        assert_eq!(px_max_diff(&crate::render(&src, &info, &c100, &req).image, &crate::render(&src, &info, &c200, &req).image), 0);
    }

    /// R6: Two overlapping masks: top (index 0) wins, reordering swaps priority only in overlap,
    /// hiding or setting top to `inherit` reveals bottom, setting top to `base` replaces bottom.
    #[test]
    fn r6_overlapping_mask_priority_reordering_inherit_and_base() {
        use lightcraft_develop::{LocalAdjustments, Mask, MaskComponent, MaskIrMix, MaskOp, MaskShape};
        let src = test_scene(64, 64);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(64, 64);

        let make_rect = |id: u32, x0: f64, x1: f64, mode: MaskIrMix| Mask {
            id,
            name: format!("M{id}"),
            visible: true,
            invert: false,
            refine: 0.0,
            on_photo: true,
            components: vec![
                MaskComponent {
                    name: None,
                    op: MaskOp::Add,
                    invert: false,
                    shape: MaskShape::Linear {
                        start: lightcraft_geom::Point::new(x1 - 0.001, 0.5),
                        end: lightcraft_geom::Point::new(x1 + 0.001, 0.5),
                    },
                },
                MaskComponent {
                    name: None,
                    op: MaskOp::Subtract,
                    invert: false,
                    shape: MaskShape::Linear {
                        start: lightcraft_geom::Point::new(x0 - 0.001, 0.5),
                        end: lightcraft_geom::Point::new(x0 + 0.001, 0.5),
                    },
                },
            ],
            adjust: LocalAdjustments { ir_mix: mode, ..Default::default() },
        };

        let mut base = with_mixer(picked());
        let img_base_ir = crate::render(&src, &info, &base, &req).image;
        choose_ir_mix(&mut base, IrMix::SwapRB).unwrap();

        let mut ref_rg = with_mixer(picked());
        choose_ir_mix(&mut ref_rg, IrMix::SwapRG).unwrap();
        let img_rg = crate::render(&src, &info, &ref_rg, &req).image;

        let mut ref_gb = with_mixer(picked());
        choose_ir_mix(&mut ref_gb, IrMix::SwapGB).unwrap();
        let img_gb = crate::render(&src, &info, &ref_gb, &req).image;

        // Top (index 0): x in [0.25, 0.75] swapRG; Bottom (index 1): x in [0.0, 0.6] swapGB.
        // Overlap is x in [0.25, 0.6] -> pixels x in 20..34.
        let mut s = base.clone();
        s.masks.push(make_rect(1, 0.25, 0.75, MaskIrMix::SwapRG));
        s.masks.push(make_rect(2, 0.0, 0.60, MaskIrMix::SwapGB));
        let got = crate::render(&src, &info, &s, &req).image;
        assert_eq!(rect_max_diff(&got, &img_rg, 20, 34, 16, 48), 0, "top (swapRG) wins in overlap");
        assert_eq!(rect_max_diff(&got, &img_gb, 2, 12, 16, 48), 0, "bottom (swapGB) visible left of overlap");

        // Swap order: now swapGB is index 0 (top).
        s.masks.swap(0, 1);
        let got_swapped = crate::render(&src, &info, &s, &req).image;
        assert_eq!(rect_max_diff(&got_swapped, &img_gb, 20, 34, 16, 48), 0, "new top (swapGB) wins in overlap");
        assert_eq!(rect_max_diff(&got_swapped, &img_rg, 42, 46, 16, 48), 0, "non-overlap stays swapRG");

        // Set top to `inherit`: reveals bottom (swapRG) in overlap.
        s.masks[0].adjust.ir_mix = MaskIrMix::Inherit;
        let got_inh = crate::render(&src, &info, &s, &req).image;
        assert_eq!(rect_max_diff(&got_inh, &img_rg, 20, 34, 16, 48), 0, "inherit reveals lower mask");

        // Set top to `base`: replaces bottom in overlap with pre-IR base (identity, with ir_gamut active).
        s.masks[0].adjust.ir_mix = MaskIrMix::Base;
        let got_base = crate::render(&src, &info, &s, &req).image;
        assert_eq!(rect_max_diff(&got_base, &img_base_ir, 20, 34, 16, 48), 0, "base replaces lower mask");
    }

    /// R7: Luminance preservation matches Y(g), preserves channel ratios, and handles black / near-zero / negative / HDR safely.
    #[test]
    fn r7_luminance_preservation_ratios_and_edge_cases() {
        let g = [0.4f32, 0.3, 0.1];
        let t = [0.1f32, 0.05, 0.4];
        let yg = lightcraft_color::luminance_2020(g);
        let out = preserve_luminance_2020(g, t);
        let yo = lightcraft_color::luminance_2020(out);
        assert!((yo - yg).abs() < 1e-5, "Y preserved: {yo} vs {yg}");
        // Channel ratios preserved
        assert!((out[0] / out[2] - t[0] / t[2]).abs() < 1e-5);
        assert!((out[1] / out[2] - t[1] / t[2]).abs() < 1e-5);

        // Edge cases: black, near-zero, negative Y, NaN, HDR
        assert_eq!(preserve_luminance_2020([0.0, 0.0, 0.0], t), [0.0, 0.0, 0.0]);
        assert_eq!(preserve_luminance_2020(g, [0.0, 0.0, 0.0]), g);
        assert_eq!(preserve_luminance_2020(g, [0.5, -0.5, 0.0]), g, "negative yt falls back to g");
        assert_eq!(preserve_luminance_2020([f32::NAN, 0.1, 0.1], t)[1], 0.1);
        // Gain cap at IR_LUMA_MAX_GAIN
        let tiny_t = [0.001, 0.001, 0.001];
        let capped = preserve_luminance_2020([0.5, 0.5, 0.5], tiny_t);
        assert!((capped[0] - tiny_t[0] * IR_LUMA_MAX_GAIN).abs() < 1e-6, "capped at max gain");
        // HDR stays finite
        let hdr = preserve_luminance_2020([10.0, 8.0, 4.0], [4.0, 10.0, 8.0]);
        assert!(hdr.iter().all(|v| v.is_finite()));
    }

    /// R8: Local Hue, Saturation, Exposure, Tint, Calibration, and global B&W compose cleanly without double calibration;
    /// neutral patch stays neutral under permutation.
    #[test]
    fn r8_local_adjustments_calibration_neutral_and_bw() {
        use lightcraft_develop::{MaskIrMix, Treatment};
        let src = test_scene(48, 48);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(48, 48);

        let mut base = DevelopSettings::default();
        base.calibration.red_hue = 15.0;
        base.calibration.blue_sat = 20.0;
        base.curve.highlights = 15.0;
        choose_ir_mix(&mut base, IrMix::SwapRB).unwrap();

        let mut local = base.clone();
        let mut m = full_mask(1, MaskIrMix::SwapRG);
        m.adjust.exposure = 0.5;
        m.adjust.hue = 15.0;
        m.adjust.saturation = 20.0;
        m.adjust.color_hue = 120.0;
        m.adjust.color_sat = 25.0;
        local.masks.push(m.clone());

        let mut global_ref = base.clone();
        choose_ir_mix(&mut global_ref, IrMix::SwapRG).unwrap();
        let mut m_ref = m;
        m_ref.adjust.ir_mix = MaskIrMix::Inherit;
        global_ref.masks.push(m_ref);

        assert_eq!(px_max_diff(&crate::render(&src, &info, &local, &req).image, &crate::render(&src, &info, &global_ref, &req).image), 0);

        // Neutral ramp (y in 0..8) stays neutral (R==G==B within 1 LSB dither) without tint.
        let mut neutral_s = DevelopSettings::default();
        neutral_s.masks.push(full_mask(1, MaskIrMix::RotateRGB));
        let nimg = crate::render(&src, &info, &neutral_s, &req).image;
        for x in 4..44 {
            let p = nimg.data[4 * 48 + x];
            assert!(p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1, "neutral stayed neutral: {p:?}");
        }

        // Global B&W remains monochrome even with local IR mix.
        let mut bw_s = DevelopSettings { treatment: Treatment::Bw, ..Default::default() };
        bw_s.masks.push(full_mask(1, MaskIrMix::SwapRG));
        let bw_img = crate::render(&src, &info, &bw_s, &req).image;
        for p in &bw_img.data {
            assert!(p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1, "B&W stayed monochrome: {p:?}");
        }
    }

    /// R9: ColorRange intersected with Linear gradient + invert + refine: changing `ir_mix` keeps alpha key
    /// identical (cache hit), cold and warm cache match, and windowed render matches full frame crop.
    #[test]
    fn r9_color_range_cache_reuse_and_window_crop_consistency() {
        use lightcraft_develop::{LocalAdjustments, Mask, MaskComponent, MaskIrMix, MaskOp, MaskShape};
        let src = std::sync::Arc::new(test_scene(96, 96));
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(96, 96);

        let mut s = DevelopSettings::default();
        s.crop.geometry.angle = 5.0;
        s.masks.push(Mask {
            id: 1,
            name: "CR".into(),
            visible: true,
            invert: true,
            refine: 30.0,
            on_photo: true,
            components: vec![
                MaskComponent {
                    name: None,
                    op: MaskOp::Add,
                    invert: false,
                    shape: MaskShape::ColorRange { samples: vec![[0.65, 0.10, 0.12]], refine: 50.0 },
                },
                MaskComponent {
                    name: None,
                    op: MaskOp::Intersect,
                    invert: false,
                    shape: MaskShape::Linear { start: lightcraft_geom::Point::new(0.2, 0.5), end: lightcraft_geom::Point::new(0.8, 0.5) },
                },
            ],
            adjust: LocalAdjustments { ir_mix: MaskIrMix::SwapRB, ..Default::default() },
        });

        let cache = crate::StageCache::default();
        let _warm1 = crate::render_cached(&src, &info, &s, &req, &cache);
        // Switch ir_mix -> alpha key unchanged, warm cache render must match cold render bit-for-bit!
        s.masks[0].adjust.ir_mix = MaskIrMix::RotateRGB;
        let warm2 = crate::render_cached(&src, &info, &s, &req, &cache).image;
        let cold2 = crate::render(&src, &info, &s, &req).image;
        assert_eq!(px_max_diff(&warm2, &cold2), 0, "warm cache matches cold render after ir_mix change");

        // Windowed render matches corresponding slice of full frame.
        let win = crate::PixelWindow { x: 24, y: 24, w: 48, h: 48 };
        let win_req = crate::RenderRequest { window: Some(win), ..req };
        let win_img = crate::render(&src, &info, &s, &win_req).image;
        for y in 0..48 {
            for x in 0..48 {
                let full_px = cold2.data[(y + 24) * 96 + (x + 24)];
                let win_px = win_img.data[y * 48 + x];
                for c in 0..3 {
                    assert!(full_px[c].abs_diff(win_px[c]) <= 1, "window mismatch at ({x},{y}): {full_px:?} vs {win_px:?}");
                }
            }
        }
    }

    /// R10: Local mix scaling past ±200% matches global scaling and reports the same `darker` EV.
    #[test]
    fn r10_local_mix_scaling_matches_global_and_reports_darker_ev() {
        use lightcraft_develop::MaskIrMix;
        let strong = ChannelMixer { red: MixRow { red: 200.0, ..MixRow::default() }, ..ChannelMixer::default() };
        let s = with_mixer(strong);
        let (global_m, global_darker) = apply_ir_mix(IrMix::SwapRB, &strong).unwrap();
        let (local_m, local_darker) = resolve_mask_ir_mix(&s, MaskIrMix::SwapRB).unwrap().unwrap();
        assert!(global_darker > 0.0);
        assert_eq!(local_m, global_m);
        assert!((local_darker - global_darker).abs() < 1e-12);
    }

    #[test]
    fn global_ir_strength_and_preserve_luminance_match_base_full_and_mask_reference() {
        use lightcraft_develop::MaskIrMix;
        let src = test_scene(48, 48);
        let info = crate::SourceInfo { raw: true, ..Default::default() };
        let req = crate::RenderRequest::fit(48, 48);

        let base = with_mixer(picked());
        let ref_base = crate::render(&src, &info, &base, &req).image;

        let mut full = base.clone();
        choose_ir_mix(&mut full, IrMix::SwapRB).unwrap();
        assert!(prepare_global_ir_mix(&full).is_none(), "default (100%, false) uses original path");
        let ref_full = crate::render(&src, &info, &full, &req).image;

        // 0% reproduces pre-mix base bit-for-bit.
        let mut s0 = full.clone();
        s0.ir_mix.as_mut().unwrap().strength = 0.0;
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s0, &req).image, &ref_base), 0);

        // 100%, preserve_luminance = false reproduces existing full mix bit-for-bit.
        let mut s100 = full.clone();
        s100.ir_mix.as_mut().unwrap().strength = 100.0;
        s100.ir_mix.as_mut().unwrap().preserve_luminance = false;
        assert_eq!(px_max_diff(&crate::render(&src, &info, &s100, &req).image, &ref_full), 0);

        // 100%, preserve_luminance = true matches full-frame local MaskIrMix with preserve_luminance.
        let mut sluma = full.clone();
        sluma.ir_mix.as_mut().unwrap().preserve_luminance = true;
        let got_luma = crate::render(&src, &info, &sluma, &req).image;

        let mut ref_mask = base.clone();
        let mut m = full_mask(1, MaskIrMix::SwapRB);
        m.adjust.ir_preserve_luminance = true;
        ref_mask.masks.push(m);
        let ref_luma = crate::render(&src, &info, &ref_mask, &req).image;
        assert_eq!(px_max_diff(&got_luma, &ref_luma), 0);
        assert!(px_max_diff(&got_luma, &ref_full) > 5, "preserve_luminance must measurably shift bright chroma patches");
    }
}
