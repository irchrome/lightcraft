//! Fork (irchrome/lightcraft, infrared): native dual-band SuperBlue (BG3) looks.
//!
//! Unlike 590/720 nm infrared, native SuperBlue passes visible blue into `B` and NIR (> 700 nm)
//! into `R`, so an `R<->B` swap inverts sky and foliage. Each look pairs a neutral-preserving
//! 3x3 sRGB base matrix (`sb-*` from `ir_mix_catalog`) with a single-stage Cartesian OkLab
//! foliage recolouring operator, leaving cobalt/azure skies, neutrals, all 8 `PointColor` slots,
//! and user `Foliage & Sky HSL` sliders untouched.

use std::f32::consts::{PI, TAU};

use lightcraft_color::perceptual::{oklab_from_2020, oklab_to_2020};
use lightcraft_develop::{DevelopSettings, PointColor};

use crate::ir_swap::{
    active_hub_ir_mix,
    catalog::{HubIrMixSpec, find_hub_ir_mix},
    choose_hub_ir_mix,
};

/// Dual-band SuperBlue sky/tonal base matrices from `ir-profiles-hub`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperBlueBase {
    SnowCobalt,
    VividGold,
    CobaltGold,
    VividOrange,
    AutumnAmber,
    CoralAzure,
    NeutralFilm,
}

impl SuperBlueBase {
    /// Owner-approved primary sky bases shown at the top of `IR-SUPERBLUE`.
    pub const PRIMARY: [SuperBlueBase; 2] = [SuperBlueBase::SnowCobalt, SuperBlueBase::VividGold];

    /// Additional clean-room SuperBlue bases shown under `More Sky Bases`.
    pub const EXTRA: [SuperBlueBase; 5] =
        [SuperBlueBase::CobaltGold, SuperBlueBase::VividOrange, SuperBlueBase::AutumnAmber, SuperBlueBase::CoralAzure, SuperBlueBase::NeutralFilm];

    /// All 7 colour SuperBlue base matrices.
    pub const ALL: [SuperBlueBase; 7] = [
        SuperBlueBase::SnowCobalt,
        SuperBlueBase::VividGold,
        SuperBlueBase::CobaltGold,
        SuperBlueBase::VividOrange,
        SuperBlueBase::AutumnAmber,
        SuperBlueBase::CoralAzure,
        SuperBlueBase::NeutralFilm,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            SuperBlueBase::SnowCobalt => "sb-snow-cobalt",
            SuperBlueBase::VividGold => "sb-vivid-gold",
            SuperBlueBase::CobaltGold => "sb-cobalt-gold",
            SuperBlueBase::VividOrange => "sb-vivid-orange",
            SuperBlueBase::AutumnAmber => "sb-autumn-amber",
            SuperBlueBase::CoralAzure => "sb-coral-azure",
            SuperBlueBase::NeutralFilm => "sb-neutral-tame",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            SuperBlueBase::SnowCobalt => "SB Snow Cobalt",
            SuperBlueBase::VividGold => "SB Vivid Gold",
            SuperBlueBase::CobaltGold => "SB Cobalt Gold",
            SuperBlueBase::VividOrange => "SB Vivid Orange",
            SuperBlueBase::AutumnAmber => "SB Autumn Amber",
            SuperBlueBase::CoralAzure => "SB Coral Azure",
            SuperBlueBase::NeutralFilm => "SB Neutral Film",
        }
    }

    pub fn from_id(id: &str) -> Option<SuperBlueBase> {
        SuperBlueBase::ALL.into_iter().find(|b| b.id() == id)
    }

    pub fn spec(self) -> Option<&'static HubIrMixSpec> {
        find_hub_ir_mix(self.id())
    }

    /// Low-chroma foliage bases (`SnowCobalt`, `NeutralFilm`) need stronger chroma lift to match
    /// the vivid bases while leaving real neutrals and bright clouds untouched.
    pub const fn is_low_chroma(self) -> bool {
        matches!(self, SuperBlueBase::SnowCobalt | SuperBlueBase::NeutralFilm)
    }
}

/// Foliage colour palette applied natively on top of a [`SuperBlueBase`] without shifting cobalt skies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperBlueFoliage {
    Base,
    BrightYellow,
    BrightOrange,
    BrightRed,
    BrightPink,
}

impl SuperBlueFoliage {
    pub const ALL: [SuperBlueFoliage; 5] = [
        SuperBlueFoliage::Base,
        SuperBlueFoliage::BrightYellow,
        SuperBlueFoliage::BrightOrange,
        SuperBlueFoliage::BrightRed,
        SuperBlueFoliage::BrightPink,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            SuperBlueFoliage::Base => "base",
            SuperBlueFoliage::BrightYellow => "yellow",
            SuperBlueFoliage::BrightOrange => "orange",
            SuperBlueFoliage::BrightRed => "red",
            SuperBlueFoliage::BrightPink => "pink",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            SuperBlueFoliage::Base => "Base",
            SuperBlueFoliage::BrightYellow => "Yellow",
            SuperBlueFoliage::BrightOrange => "Orange",
            SuperBlueFoliage::BrightRed => "Red",
            SuperBlueFoliage::BrightPink => "Pink",
        }
    }

    pub fn from_id(id: &str) -> Option<SuperBlueFoliage> {
        SuperBlueFoliage::ALL.into_iter().find(|f| f.id() == id)
    }
}

/// Per-pixel parameters for the Cartesian OkLab SuperBlue foliage recolouring stage
/// (mirrored in `lightcraft-gpu`'s `finish.wgsl`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuperBlueFoliageParams {
    /// Target OkLCh hue in radians.
    pub target_h: f32,
    /// Self-limiting chroma boost factor (tapers to 0 for already-vivid foliage).
    pub sat_boost: f32,
    /// Subtle OkLab lightness offset for foliage depth.
    pub dl: f32,
}

// Keep in exact step with `ir_superblue_foliage` in `crates/gpu/src/wgsl/finish.wgsl`.
const H_MID: f32 = 58.5 * PI / 180.0;
const H_NEG_INNER: f32 = 43.5 * PI / 180.0;
const H_NEG_OUTER: f32 = 70.5 * PI / 180.0;
const H_POS_INNER: f32 = 96.5 * PI / 180.0;
const H_POS_OUTER: f32 = 119.5 * PI / 180.0;
const H_REF: f32 = 60.0 * PI / 180.0;
const H_VAR_MAX: f32 = 40.0 * PI / 180.0;
const H_KEEP: f32 = 0.16;
const C_HUE_LO: f32 = 0.005;
const C_HUE_HI: f32 = 0.014;
const C_SAT_LO: f32 = 0.012;
const C_SAT_HI: f32 = 0.028;
const C_KNEE_LO: f32 = 0.06;
const C_KNEE_HI: f32 = 0.16;
const CLOUD_L_LO: f32 = 0.86;
const CLOUD_L_HI: f32 = 0.94;
const CLOUD_C_LO: f32 = 0.019;
const CLOUD_C_HI: f32 = 0.030;

const fn sb_params(target_deg: f32, sat_boost: f32, dl: f32) -> SuperBlueFoliageParams {
    SuperBlueFoliageParams { target_h: target_deg * PI / 180.0, sat_boost, dl }
}

/// Returns the OkLab foliage parameters for `(low_chroma, foliage)`, or `None` for `Base`.
pub const fn foliage_params(low_chroma: bool, foliage: SuperBlueFoliage) -> Option<SuperBlueFoliageParams> {
    match (low_chroma, foliage) {
        (_, SuperBlueFoliage::Base) => None,
        (true, SuperBlueFoliage::BrightYellow) => Some(sb_params(86.0, 1.35, -0.005)),
        (true, SuperBlueFoliage::BrightOrange) => Some(sb_params(50.0, 1.45, -0.014)),
        (true, SuperBlueFoliage::BrightRed) => Some(sb_params(21.0, 1.50, -0.022)),
        (true, SuperBlueFoliage::BrightPink) => Some(sb_params(352.0, 1.35, -0.008)),
        (false, SuperBlueFoliage::BrightYellow) => Some(sb_params(86.0, 0.55, -0.005)),
        (false, SuperBlueFoliage::BrightOrange) => Some(sb_params(50.0, 0.60, -0.012)),
        (false, SuperBlueFoliage::BrightRed) => Some(sb_params(21.0, 0.65, -0.020)),
        (false, SuperBlueFoliage::BrightPink) => Some(sb_params(352.0, 0.55, -0.008)),
    }
}

#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn wrap_angle(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// Applies the SuperBlue foliage shift in OkLab space (`[L, a, b]`).
#[inline]
pub fn apply_foliage_oklab(lab: [f32; 3], p: SuperBlueFoliageParams) -> [f32; 3] {
    let [l, a, b] = lab;
    let c = (a * a + b * b).sqrt();
    if !c.is_finite() || c <= 0.0 {
        return lab;
    }
    let h = b.atan2(a);
    let dh = wrap_angle(h - H_MID);
    let (h_inner, h_outer) = if dh >= 0.0 { (H_POS_INNER, H_POS_OUTER) } else { (H_NEG_INNER, H_NEG_OUTER) };
    let wh = 1.0 - smooth(h_inner, h_outer, dh.abs());
    if wh <= 0.0 {
        return lab;
    }
    let w_c_hue = smooth(C_HUE_LO, C_HUE_HI, c);
    let w_cloud = 1.0 - smooth(CLOUD_L_LO, CLOUD_L_HI, l) * (1.0 - smooth(CLOUD_C_LO, CLOUD_C_HI, c));
    let w_blend = wh * w_c_hue * w_cloud;
    if w_blend <= 0.0 {
        return lab;
    }
    let w_sat = smooth(C_SAT_LO, C_SAT_HI, c) * w_cloud;
    let sat_gain = p.sat_boost * (1.0 - smooth(C_KNEE_LO, C_KNEE_HI, c));
    let c_tgt = c * (1.0 + w_sat * sat_gain);
    let h_tgt = p.target_h + H_KEEP * wrap_angle(h - H_REF).clamp(-H_VAR_MAX, H_VAR_MAX);
    let (sin_h, cos_h) = h_tgt.sin_cos();
    let a_out = a + w_blend * (c_tgt * cos_h - a);
    let b_out = b + w_blend * (c_tgt * sin_h - b);
    let l_out = (l + w_blend * w_sat * p.dl).max(0.0);
    [l_out, a_out, b_out]
}

/// Applies the SuperBlue foliage shift to display-linear Rec.2020 `[R, G, B]`, leaving non-foliage
/// pixels bit-exact unchanged.
#[inline]
pub fn apply_foliage_rgb(rgb: [f32; 3], p: SuperBlueFoliageParams) -> [f32; 3] {
    let lab = oklab_from_2020(rgb);
    let out = apply_foliage_oklab(lab, p);
    if out == lab { rgb } else { oklab_to_2020(out) }
}

/// Applies [`apply_foliage_rgb`] when `params` is `Some`, leaving `rgb` untouched when `None`.
#[inline]
pub fn apply_foliage(rgb: [f32; 3], params: Option<SuperBlueFoliageParams>) -> [f32; 3] {
    match params {
        Some(p) => apply_foliage_rgb(rgb, p),
        None => rgb,
    }
}

// Legacy multi-step PointColor presets from earlier builds, stripped on upgrade/clear so stale
// saved edits do not double-shift foliage.
const fn legacy_sb_point(hue: f64, hue_shift: f64, sat_shift: f64, lum_shift: f64, hue_range: f64, chroma: f64, sat_range: f64) -> PointColor {
    PointColor { lum: 0.55, chroma, hue, hue_shift, sat_shift, lum_shift, variance: 0.0, range: 75.0, hue_range, sat_range, lum_range: 62.0 }
}

static LEGACY_SB_POINTS: &[PointColor] = &[
    legacy_sb_point(88.0, -14.0, 95.0, -2.0, 54.0, 0.065, 65.0),
    legacy_sb_point(82.0, -4.0, 45.0, -2.0, 48.0, 0.065, 65.0),
    legacy_sb_point(88.0, -100.0, 0.0, 0.0, 56.0, 0.075, 65.0),
    legacy_sb_point(60.0, -34.0, 95.0, -5.0, 52.0, 0.065, 65.0),
    legacy_sb_point(50.0, 0.0, 40.0, -2.0, 46.0, 0.065, 65.0),
    legacy_sb_point(60.0, -100.0, 0.0, 0.0, 54.0, 0.075, 65.0),
    legacy_sb_point(32.0, -38.0, 95.0, -8.0, 50.0, 0.065, 65.0),
    legacy_sb_point(23.0, 0.0, 40.0, -3.0, 46.0, 0.065, 65.0),
    legacy_sb_point(32.0, -100.0, 0.0, 0.0, 52.0, 0.075, 65.0),
    legacy_sb_point(4.0, -26.0, 95.0, -3.0, 50.0, 0.065, 65.0),
    legacy_sb_point(86.0, -12.0, 40.0, -2.0, 54.0, 0.095, 45.0),
    legacy_sb_point(86.0, -100.0, 0.0, 0.0, 56.0, 0.095, 45.0),
    legacy_sb_point(58.0, -24.0, 42.0, -5.0, 52.0, 0.095, 45.0),
    legacy_sb_point(58.0, -100.0, 0.0, 0.0, 54.0, 0.095, 45.0),
    legacy_sb_point(30.0, -20.0, 45.0, -7.0, 50.0, 0.095, 45.0),
    legacy_sb_point(30.0, -100.0, 0.0, 0.0, 52.0, 0.095, 45.0),
    legacy_sb_point(2.0, -10.0, 35.0, -3.0, 50.0, 0.095, 45.0),
];

fn approx_eq(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6
}

fn point_eq(a: &PointColor, b: &PointColor) -> bool {
    approx_eq(a.lum, b.lum)
        && approx_eq(a.chroma, b.chroma)
        && approx_eq(a.hue, b.hue)
        && approx_eq(a.hue_shift, b.hue_shift)
        && approx_eq(a.sat_shift, b.sat_shift)
        && approx_eq(a.lum_shift, b.lum_shift)
        && approx_eq(a.variance, b.variance)
        && approx_eq(a.range, b.range)
        && approx_eq(a.hue_range, b.hue_range)
        && approx_eq(a.sat_range, b.sat_range)
        && approx_eq(a.lum_range, b.lum_range)
}

fn is_legacy_superblue_point_color(p: &PointColor) -> bool {
    LEGACY_SB_POINTS.iter().any(|q| point_eq(p, q))
}

/// Returns the active [`SuperBlueBase`] if `d`'s Channel Mixer currently matches one of the
/// SuperBlue colour bases.
pub fn active_superblue_base(d: &DevelopSettings) -> Option<SuperBlueBase> {
    let spec = active_hub_ir_mix(d)?;
    SuperBlueBase::from_id(spec.id)
}

/// Returns the active [`SuperBlueFoliage`] for `base`, reading `ir_mix.foliage` (or `Base` when unset).
pub fn active_superblue_foliage(d: &DevelopSettings, _base: SuperBlueBase) -> Option<SuperBlueFoliage> {
    let state = d.ir_mix.as_ref()?;
    match state.foliage.as_deref() {
        None => Some(SuperBlueFoliage::Base),
        Some(id) => SuperBlueFoliage::from_id(id),
    }
}

/// Returns the active `(base, foliage)` look if `d` currently matches one.
pub fn active_superblue_look(d: &DevelopSettings) -> Option<(SuperBlueBase, SuperBlueFoliage)> {
    let base = active_superblue_base(d)?;
    let foliage = active_superblue_foliage(d, base)?;
    Some((base, foliage))
}

/// Returns the active OkLab foliage parameters for rendering `d`, or `None` when `channelMixer`
/// is disabled or no non-`Base` SuperBlue look is active.
pub fn active_foliage_params(d: &DevelopSettings) -> Option<SuperBlueFoliageParams> {
    if !d.section_enabled("channelMixer") {
        return None;
    }
    let (base, foliage) = active_superblue_look(d)?;
    foliage_params(base.is_low_chroma(), foliage)
}

/// Clears SuperBlue foliage state (`ir_mix.foliage`) and removes any legacy SuperBlue-managed
/// `point_colors` anchors, preserving all `mixer` sliders and user `point_colors`.
pub fn clear_superblue_foliage(d: &mut DevelopSettings) {
    if let Some(m) = d.ir_mix.as_mut() {
        m.foliage = None;
    }
    d.point_colors.retain(|p| !is_legacy_superblue_point_color(p));
}

fn write_foliage(d: &mut DevelopSettings, _base: SuperBlueBase, foliage: SuperBlueFoliage) {
    clear_superblue_foliage(d);
    if foliage == SuperBlueFoliage::Base {
        return;
    }
    if let Some(m) = d.ir_mix.as_mut() {
        m.foliage = Some(foliage.id().to_string());
    }
}

fn set_base_matrix(d: &mut DevelopSettings, base: SuperBlueBase) -> Result<f64, &'static str> {
    let spec = base.spec().ok_or("unknown SuperBlue base mix")?;
    if active_superblue_base(d) == Some(base) {
        return Ok(0.0);
    }
    choose_hub_ir_mix(d, spec)
}

/// Applies `(base, foliage)` to `d` with toggle semantics:
/// - Clicking the active non-`Base` foliage reverts foliage back to `Base` (keeping `base` sky).
/// - Clicking the active `(base, Base)` toggles the SuperBlue base off back to `ir_mix.base`.
/// - Switching between bases or foliage colours never stacks or accumulates.
pub fn apply_superblue_look(d: &mut DevelopSettings, base: SuperBlueBase, foliage: SuperBlueFoliage) -> Result<f64, &'static str> {
    if active_superblue_look(d) == Some((base, foliage)) {
        if foliage != SuperBlueFoliage::Base {
            clear_superblue_foliage(d);
            return Ok(0.0);
        }
        let spec = base.spec().ok_or("unknown SuperBlue base mix")?;
        let darker = choose_hub_ir_mix(d, spec)?;
        clear_superblue_foliage(d);
        return Ok(darker);
    }
    let darker = set_base_matrix(d, base)?;
    write_foliage(d, base, foliage);
    Ok(darker)
}

/// Non-toggling preview of `(base, foliage)` for UI hover previews, ensuring `channelMixer` is
/// enabled so the preview reflects what clicking will render.
pub fn preview_superblue_look(d: &DevelopSettings, base: SuperBlueBase, foliage: SuperBlueFoliage) -> Result<DevelopSettings, &'static str> {
    let mut s = d.clone();
    set_base_matrix(&mut s, base)?;
    write_foliage(&mut s, base, foliage);
    if !s.section_enabled("channelMixer") {
        s.set_section_enabled("channelMixer", true);
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use lightcraft_develop::{ChannelMixer, Hsl, MixRow};

    use super::*;
    use crate::ir_swap::apply_srgb_matrix;

    fn hsl(hue: f64, sat: f64, lum: f64) -> Hsl {
        Hsl { hue, sat, lum }
    }

    fn picked_base() -> ChannelMixer {
        ChannelMixer {
            red: MixRow { red: 58.0, ..MixRow::default() },
            green: MixRow { green: 164.0, ..MixRow::default() },
            blue: MixRow { blue: 45.0, ..MixRow::default() },
        }
    }

    fn wrap_deg(deg: f64) -> f64 {
        (deg + 180.0).rem_euclid(360.0) - 180.0
    }

    fn run_lch(p: SuperBlueFoliageParams, l: f32, c: f32, h_deg: f32) -> (f32, f32, f32) {
        let h_rad = h_deg.to_radians();
        let [lo, ao, bo] = apply_foliage_oklab([l, c * h_rad.cos(), c * h_rad.sin()], p);
        (lo, (ao * ao + bo * bo).sqrt(), bo.atan2(ao).to_degrees().rem_euclid(360.0))
    }

    #[test]
    fn all_bases_exist_with_superblue_filter_and_preserve_white() {
        for base in SuperBlueBase::ALL {
            let spec = base.spec().unwrap_or_else(|| panic!("missing spec for {}", base.id()));
            assert!(spec.filters.contains(&"superblue"), "{} missing superblue filter", base.id());
            let (m, darker) = apply_srgb_matrix(spec.rows_unit, &ChannelMixer::default()).unwrap();
            let k = 2f64.powf(-darker) * 100.0;
            for r in m.rows() {
                assert!((r.iter().sum::<f64>() - k).abs() < 1e-4, "{}: {:?}", base.id(), r);
                assert!(r.iter().all(|v| v.abs() <= 200.0 + 1e-9), "{}: {:?}", base.id(), r);
            }
        }
    }

    #[test]
    fn switching_bases_and_foliage_preserves_mixer_hsl_and_user_points_and_cleans_legacy() {
        let mut d = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        d.mixer.red = hsl(5.0, -10.0, 0.0);
        d.mixer.orange = hsl(-8.0, 12.0, 4.0);
        d.mixer.yellow = hsl(3.0, 8.0, -2.0);
        d.mixer.blue = hsl(-12.0, 25.0, -5.0);
        let user_pt = PointColor { hue: 240.0, sat_shift: 10.0, ..PointColor::default() };
        d.point_colors.push(user_pt);
        d.point_colors.push(LEGACY_SB_POINTS[0]);

        for base in [SuperBlueBase::SnowCobalt, SuperBlueBase::VividGold, SuperBlueBase::VividOrange] {
            for foliage in SuperBlueFoliage::ALL {
                apply_superblue_look(&mut d, base, foliage).unwrap();
                assert_eq!(active_superblue_look(&d), Some((base, foliage)));
                assert_eq!(d.ir_mix.as_ref().map(|s| s.base), Some(picked_base()));
                assert_eq!(d.mixer.red, hsl(5.0, -10.0, 0.0), "red HSL must stay intact");
                assert_eq!(d.mixer.orange, hsl(-8.0, 12.0, 4.0), "orange HSL must stay intact");
                assert_eq!(d.mixer.yellow, hsl(3.0, 8.0, -2.0), "yellow HSL must stay intact");
                assert_eq!(d.mixer.blue, hsl(-12.0, 25.0, -5.0), "blue HSL must stay intact");
                assert_eq!(d.point_colors, vec![user_pt], "only user point color must remain");
            }
        }

        // Idempotent when re-applied from scratch after switching
        let mut fresh = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        fresh.mixer = d.mixer;
        fresh.point_colors.push(user_pt);
        apply_superblue_look(&mut fresh, SuperBlueBase::VividOrange, SuperBlueFoliage::BrightPink).unwrap();
        assert_eq!(d.channel_mixer, fresh.channel_mixer);
        assert_eq!(d.ir_mix, fresh.ir_mix);
        assert_eq!(d.mixer, fresh.mixer);
        assert_eq!(d.point_colors, fresh.point_colors);

        // Clicking active non-base foliage reverts to Base (keeping sky base)
        apply_superblue_look(&mut d, SuperBlueBase::VividOrange, SuperBlueFoliage::BrightPink).unwrap();
        assert_eq!(active_superblue_look(&d), Some((SuperBlueBase::VividOrange, SuperBlueFoliage::Base)));
        assert_eq!(active_foliage_params(&d), None);
        assert_eq!(d.point_colors, vec![user_pt]);

        // Clicking active (base, Base) turns SuperBlue base off back to picked_base()
        apply_superblue_look(&mut d, SuperBlueBase::VividOrange, SuperBlueFoliage::Base).unwrap();
        assert_eq!(active_superblue_look(&d), None);
        assert_eq!(d.channel_mixer, picked_base());
        assert!(d.ir_mix.is_none());
        assert_eq!(d.mixer.blue, hsl(-12.0, 25.0, -5.0));
    }

    #[test]
    fn active_foliage_params_gates_on_section_and_manual_mixer_edits() {
        let mut d = DevelopSettings::default();
        apply_superblue_look(&mut d, SuperBlueBase::VividGold, SuperBlueFoliage::BrightPink).unwrap();
        assert!(active_foliage_params(&d).is_some());

        d.set_section_enabled("channelMixer", false);
        assert_eq!(active_foliage_params(&d), None);

        d.set_section_enabled("channelMixer", true);
        assert!(active_foliage_params(&d).is_some());

        d.channel_mixer.red.red += 5.0;
        assert_eq!(active_foliage_params(&d), None);
    }

    #[test]
    fn foliage_presets_converge_across_frames_and_protect_sky_clouds_and_neutrals() {
        // Foliage samples spanning backlit low-chroma twigs, dense leaves, deep shadow,
        // bright sunlit NIR highlights, CoralAzure warm input, and cool-WB input.
        let foliage_samples: &[(f32, f32, f32, &str)] = &[
            (0.50, 0.045, 36.0, "upper sunlit leaf"),
            (0.47, 0.032, 42.0, "mid dense leaf"),
            (0.47, 0.025, 53.0, "backlit twig leaf 0.025"),
            (0.46, 0.021, 53.0, "backlit twig leaf 0.021"),
            (0.45, 0.019, 60.0, "backlit twig leaf 0.019"),
            (0.48, 0.021, 74.0, "cool backlit twig leaf"),
            (0.22, 0.035, 50.0, "deep shadow leaf"),
            (0.88, 0.170, 74.0, "bright sunlit NIR Wood effect"),
            (0.65, 0.055, 76.0, "VividGold sunlit leaf"),
            (0.63, 0.066, 31.0, "CoralAzure warm leaf"),
            (0.65, 0.037, 95.0, "cool WB leaf"),
            (0.58, 0.045, 138.0, "WB-picked + cooled chartreuse leaf"),
            (0.54, 0.040, 152.0, "WB-picked + cooled green leaf"),
        ];

        for base in SuperBlueBase::ALL {
            for foliage in [SuperBlueFoliage::BrightYellow, SuperBlueFoliage::BrightOrange, SuperBlueFoliage::BrightRed, SuperBlueFoliage::BrightPink]
            {
                let mut d = DevelopSettings::default();
                apply_superblue_look(&mut d, base, foliage).unwrap();
                let p = active_foliage_params(&d).expect("active foliage params");

                // Skies (cobalt, azure, and cyan-teal >= 185°) must remain completely untouched
                let (_, c_cobalt, h_cobalt) = run_lch(p, 0.55, 0.11, 265.0);
                assert!((c_cobalt - 0.11).abs() < 1e-4 && wrap_deg(h_cobalt as f64 - 265.0).abs() < 0.1, "{base:?}/{foliage:?} cobalt sky shifted");

                let (_, c_azure, h_azure) = run_lch(p, 0.69, 0.12, 208.0);
                assert!((c_azure - 0.12).abs() < 1e-4 && wrap_deg(h_azure as f64 - 208.0).abs() < 0.1, "{base:?}/{foliage:?} azure sky shifted");

                let (_, c_cyan, h_cyan) = run_lch(p, 0.70, 0.08, 185.0);
                assert!((c_cyan - 0.08).abs() < 1e-4 && wrap_deg(h_cyan as f64 - 185.0).abs() < 0.1, "{base:?}/{foliage:?} cyan sky shifted");

                // Near-neutral warm tones (skin/legs/stone C=0.008) must not amplify
                let (_, c_leg, _) = run_lch(p, 0.50, 0.008, 95.0);
                assert!(c_leg < 0.010, "{base:?}/{foliage:?} neutral leg amplified to C={c_leg}");

                // Bright slightly-warm clouds (L=0.92..0.96, C=0.015..0.018) must not get blotchy
                let (_, c_cloud_hi, _) = run_lch(p, 0.96, 0.018, 70.0);
                let (_, c_cloud_md, _) = run_lch(p, 0.92, 0.015, 84.0);
                assert!(c_cloud_hi <= 0.019, "{base:?}/{foliage:?} bright cloud amplified to C={c_cloud_hi}");
                assert!(c_cloud_md <= 0.016, "{base:?}/{foliage:?} mid cloud amplified to C={c_cloud_md}");

                // All foliage samples must converge tightly into the palette's hue band (< 12° spread)
                // without chroma explosion on bright sunlit leaves.
                let target_deg = p.target_h.to_degrees();
                let mut offsets = Vec::with_capacity(foliage_samples.len());
                for &(l, c, h, label) in foliage_samples {
                    let (_, c_out, h_out) = run_lch(p, l, c, h);
                    let offset = wrap_deg(h_out as f64 - target_deg as f64);
                    offsets.push(offset);
                    assert!(offset.abs() <= 8.0, "{base:?}/{foliage:?} {label}: h_out={h_out:.1}° (target {target_deg:.1}°)");
                    if c >= 0.16 {
                        assert!(c_out <= c + 0.005, "{base:?}/{foliage:?} {label}: C exploded from {c} to {c_out}");
                    } else {
                        assert!(c_out > c && c_out <= 0.17, "{base:?}/{foliage:?} {label}: unexpected C={c_out}");
                    }
                }
                let min_off = offsets.iter().copied().fold(f64::INFINITY, f64::min);
                let max_off = offsets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                assert!(max_off - min_off < 12.0, "{base:?}/{foliage:?} hue spread too wide: {:.1}°", max_off - min_off);
            }
        }
    }
}
