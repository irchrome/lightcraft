//! Fork (irchrome/lightcraft, infrared): clean-room IR Chrome (Classic E-6) and 80A looks.
//!
//! Unlike 590/720 nm false-colour infrared, dual-band IR Chrome and 80A cooling filters transmit
//! visible blue/green alongside near-infrared in red, so **no** `R <-> B` channel swap is applied.
//! Each look pairs a neutral-preserving 3x3 sRGB base matrix (`family: "chrome"` from
//! `ir_mix_catalog` plus `own-80a-native` for 80A Native Coral) with an optional calibrated
//! OkLCh `PointColor` E-6 finish, the smooth highlight roll-off curve (`E6_ROLLOFF_CURVE`), and
//! clean-room camera neutral white-balance anchors (`compute_chrome_neutral_wb`), leaving user
//! `mixer` HSL sliders and unrelated `PointColor` / curve edits untouched.

use lightcraft_develop::{ChannelMixer, DevelopSettings, MAX_POINT_COLORS, PointColor, ToneCurve, controls::WB_MIN_TEMP};
use lightcraft_geom::Point;

use crate::SourceInfo;
use crate::ir_swap::{
    active_hub_ir_mix,
    catalog::{HubIrMixSpec, find_hub_ir_mix},
    choose_hub_ir_mix,
};

/// Clean-room 80A Native Coral 3x3 sRGB matrix (mirrors the hub's `own-80a-native-finish` matrix).
pub const EIGHTY_A_NATIVE_SPEC: HubIrMixSpec = HubIrMixSpec {
    id: "own-80a-native",
    ir_mix_id: None,
    name: "80A Native Coral",
    family: "chrome",
    filters: &["80a"],
    rows_unit: [[1.10, -0.08, -0.02], [-0.06, 1.00, 0.06], [0.04, -0.12, 1.08]],
};

/// Looks up fork-defined IR Chrome specs not emitted into `HUB_IR_MIXES` (currently `own-80a-native`).
pub fn find_extra_chrome_spec(id: &str) -> Option<&'static HubIrMixSpec> {
    (id == EIGHTY_A_NATIVE_SPEC.id).then_some(&EIGHTY_A_NATIVE_SPEC)
}

/// Smooth film-like highlight roll-off curve preventing red-channel clipping on sunlit foliage.
pub const E6_ROLLOFF_CURVE: [(f64, f64); 7] = [(0.0, 0.0), (0.08, 0.065), (0.25, 0.24), (0.50, 0.52), (0.75, 0.78), (0.90, 0.91), (1.0, 1.0)];

/// Clean-room IR Chrome and 80A base matrices (zero `R <-> B` channel swap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrChromeBase {
    Standard,
    Lite,
    Compat,
    Portrait,
    BalancedRedIr,
    HighRedLowBlue,
    Cooling80AE6,
    Cooling80ANative,
}

impl IrChromeBase {
    /// Primary Classic E-6 filter bases shown prominently in `AEROCHROME`.
    pub const PRIMARY: [IrChromeBase; 4] = [IrChromeBase::Standard, IrChromeBase::Lite, IrChromeBase::Compat, IrChromeBase::Portrait];

    /// Additional dual-band red/IR filter bases under `More Filter Bands`.
    pub const EXTRA_BANDS: [IrChromeBase; 2] = [IrChromeBase::BalancedRedIr, IrChromeBase::HighRedLowBlue];

    /// Dedicated 80A cooling filter sub-track.
    pub const COOLING_80A: [IrChromeBase; 2] = [IrChromeBase::Cooling80AE6, IrChromeBase::Cooling80ANative];

    /// All 8 IR Chrome and 80A base matrices.
    pub const ALL: [IrChromeBase; 8] = [
        IrChromeBase::Standard,
        IrChromeBase::Lite,
        IrChromeBase::Compat,
        IrChromeBase::Portrait,
        IrChromeBase::BalancedRedIr,
        IrChromeBase::HighRedLowBlue,
        IrChromeBase::Cooling80AE6,
        IrChromeBase::Cooling80ANative,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            IrChromeBase::Standard => "own-aerochrome-e6-standard",
            IrChromeBase::Lite => "own-aerochrome-e6-lite",
            IrChromeBase::Compat => "own-aerochrome-e6-compat",
            IrChromeBase::Portrait => "own-aerochrome-e6-portrait",
            IrChromeBase::BalancedRedIr => "own-aerochrome-e6-soviet",
            IrChromeBase::HighRedLowBlue => "own-aerochrome-e6-aerored",
            IrChromeBase::Cooling80AE6 => "own-80a-aerochrome-match",
            IrChromeBase::Cooling80ANative => "own-80a-native",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            IrChromeBase::Standard => "Classic E-6 — Standard",
            IrChromeBase::Lite => "Classic E-6 — Lite",
            IrChromeBase::Compat => "Classic E-6 — Compatible",
            IrChromeBase::Portrait => "Classic E-6 — Portrait",
            IrChromeBase::BalancedRedIr => "Balanced Red-IR Band",
            IrChromeBase::HighRedLowBlue => "High-Red Low-Blue Band",
            IrChromeBase::Cooling80AE6 => "80A → Aerochrome E-6",
            IrChromeBase::Cooling80ANative => "80A Native Coral",
        }
    }

    pub fn from_id(id: &str) -> Option<IrChromeBase> {
        IrChromeBase::ALL.into_iter().find(|b| b.id() == id)
    }

    pub fn spec(self) -> Option<&'static HubIrMixSpec> {
        find_hub_ir_mix(self.id()).or_else(|| find_extra_chrome_spec(self.id()))
    }
}

/// Optional OkLCh finishing refinement applied on top of an [`IrChromeBase`] without touching the
/// user's 8-band `mixer` sliders, cobalt sky, green shadows, or near-neutral stone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrChromeFinish {
    MatrixOnly,
    ClassicE6,
    PortraitSafe,
    CoralNative,
}

impl IrChromeFinish {
    pub const ALL: [IrChromeFinish; 4] =
        [IrChromeFinish::MatrixOnly, IrChromeFinish::ClassicE6, IrChromeFinish::PortraitSafe, IrChromeFinish::CoralNative];

    pub const fn id(self) -> &'static str {
        match self {
            IrChromeFinish::MatrixOnly => "base",
            IrChromeFinish::ClassicE6 => "e6",
            IrChromeFinish::PortraitSafe => "portrait",
            IrChromeFinish::CoralNative => "coral",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            IrChromeFinish::MatrixOnly => "Matrix",
            IrChromeFinish::ClassicE6 => "Classic E-6",
            IrChromeFinish::PortraitSafe => "Portrait",
            IrChromeFinish::CoralNative => "80A Coral",
        }
    }

    pub fn from_id(id: &str) -> Option<IrChromeFinish> {
        IrChromeFinish::ALL.into_iter().find(|f| f.id() == id)
    }
}

// Calibrated OkLCh anchors gated on chroma >= ~0.08 so near-neutral stone/concrete and blue sky stay untouched.
static CLASSIC_E6_PTS: &[PointColor] = &[PointColor {
    lum: 0.52,
    chroma: 0.13,
    hue: 32.0,
    hue_shift: -78.0,
    sat_shift: 6.0,
    lum_shift: -8.0,
    variance: -15.0,
    range: 72.0,
    hue_range: 50.0,
    sat_range: 55.0,
    lum_range: 100.0,
}];
static PORTRAIT_SAFE_PTS: &[PointColor] = &[PointColor {
    lum: 0.50,
    chroma: 0.14,
    hue: 30.0,
    hue_shift: -60.0,
    sat_shift: 2.0,
    lum_shift: -8.0,
    variance: -10.0,
    range: 65.0,
    hue_range: 38.0,
    sat_range: 50.0,
    lum_range: 90.0,
}];
static CORAL_NATIVE_PTS: &[PointColor] = &[PointColor {
    lum: 0.58,
    chroma: 0.12,
    hue: 40.0,
    hue_shift: -42.0,
    sat_shift: 4.0,
    lum_shift: -2.0,
    variance: -10.0,
    range: 68.0,
    hue_range: 40.0,
    sat_range: 55.0,
    lum_range: 100.0,
}];

const ALL_CHROME_POINTS: &[&[PointColor]] = &[CLASSIC_E6_PTS, PORTRAIT_SAFE_PTS, CORAL_NATIVE_PTS];

fn finish_points(finish: IrChromeFinish) -> &'static [PointColor] {
    match finish {
        IrChromeFinish::MatrixOnly => &[],
        IrChromeFinish::ClassicE6 => CLASSIC_E6_PTS,
        IrChromeFinish::PortraitSafe => PORTRAIT_SAFE_PTS,
        IrChromeFinish::CoralNative => CORAL_NATIVE_PTS,
    }
}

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

fn is_chrome_point_color(p: &PointColor) -> bool {
    ALL_CHROME_POINTS.iter().any(|list| list.iter().any(|q| point_eq(p, q)))
}

fn has_any_chrome_points(d: &DevelopSettings) -> bool {
    d.point_colors.iter().any(is_chrome_point_color)
}

fn contains_ordered_points(haystack: &[PointColor], needle: &[PointColor]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w.iter().zip(needle).all(|(a, b)| point_eq(a, b)))
}

/// True when `pts` equals [`E6_ROLLOFF_CURVE`].
pub fn is_e6_rolloff_curve(pts: &[Point]) -> bool {
    pts.len() == E6_ROLLOFF_CURVE.len() && pts.iter().zip(E6_ROLLOFF_CURVE).all(|(p, (x, y))| approx_eq(p.x, x) && approx_eq(p.y, y))
}

/// True when the E-6 highlight roll-off curve is active and Light section is enabled.
pub fn has_e6_rolloff(d: &DevelopSettings) -> bool {
    d.section_enabled("light") && is_e6_rolloff_curve(&d.curve.master)
}

/// Returns the active [`IrChromeBase`] if `d`'s Channel Mixer currently matches one.
pub fn active_chrome_base(d: &DevelopSettings) -> Option<IrChromeBase> {
    let spec = active_hub_ir_mix(d)?;
    IrChromeBase::from_id(spec.id)
}

/// Returns the active [`IrChromeFinish`] if `d`'s `point_colors` match one (or `MatrixOnly`).
pub fn active_chrome_finish(d: &DevelopSettings) -> Option<IrChromeFinish> {
    if !has_any_chrome_points(d) {
        return Some(IrChromeFinish::MatrixOnly);
    }
    if !d.section_enabled("color") {
        return None;
    }
    [IrChromeFinish::ClassicE6, IrChromeFinish::PortraitSafe, IrChromeFinish::CoralNative]
        .into_iter()
        .find(|&f| contains_ordered_points(&d.point_colors, finish_points(f)))
}

/// Returns the active `(base, finish, rolloff)` look if `d` currently matches an IR Chrome look.
pub fn active_chrome_look(d: &DevelopSettings) -> Option<(IrChromeBase, IrChromeFinish, bool)> {
    let base = active_chrome_base(d)?;
    let finish = active_chrome_finish(d)?;
    Some((base, finish, has_e6_rolloff(d)))
}

/// Removes only IR Chrome-managed `point_colors` and `E6_ROLLOFF_CURVE`, leaving user `mixer`,
/// user `point_colors`, and custom user tone curves untouched.
pub fn clear_chrome_finish(d: &mut DevelopSettings) {
    d.point_colors.retain(|p| !is_chrome_point_color(p));
    if is_e6_rolloff_curve(&d.curve.master) {
        d.curve.master.clear();
    }
}

fn write_finish(d: &mut DevelopSettings, finish: IrChromeFinish) {
    d.point_colors.retain(|p| !is_chrome_point_color(p));
    if finish == IrChromeFinish::MatrixOnly {
        return;
    }
    for pt in finish_points(finish) {
        if d.point_colors.len() >= MAX_POINT_COLORS {
            break;
        }
        d.point_colors.push(*pt);
    }
}

fn write_rolloff(d: &mut DevelopSettings, rolloff: bool) {
    if rolloff {
        if ToneCurve::point_curve_is_identity(&d.curve.master) || is_e6_rolloff_curve(&d.curve.master) {
            d.curve.master = E6_ROLLOFF_CURVE.iter().map(|&(x, y)| Point::new(x, y)).collect();
        }
    } else if is_e6_rolloff_curve(&d.curve.master) {
        d.curve.master.clear();
    }
}

fn set_base_matrix(d: &mut DevelopSettings, base: IrChromeBase) -> Result<f64, &'static str> {
    let spec = base.spec().ok_or("unknown IR Chrome base mix")?;
    if active_chrome_base(d) == Some(base) {
        return Ok(0.0);
    }
    choose_hub_ir_mix(d, spec)
}

/// Applies `(base, finish, rolloff)` to `d` with clean non-stacking and toggle semantics:
/// - Clicking the exact active `(base, finish, rolloff)` with `finish != MatrixOnly` reverts
///   `finish` back to `MatrixOnly` (keeping `base` and `rolloff`).
/// - Clicking the exact active `(base, MatrixOnly, rolloff)` toggles the IR Chrome look off back
///   to `ir_mix.base` and clears Chrome finish points and E-6 roll-off.
/// - Switching between bases, finishes, or roll-off never stacks.
pub fn apply_chrome_look(d: &mut DevelopSettings, base: IrChromeBase, finish: IrChromeFinish, rolloff: bool) -> Result<f64, &'static str> {
    if active_chrome_look(d) == Some((base, finish, rolloff)) {
        if finish != IrChromeFinish::MatrixOnly {
            write_finish(d, IrChromeFinish::MatrixOnly);
            return Ok(0.0);
        }
        let spec = base.spec().ok_or("unknown IR Chrome base mix")?;
        let darker = choose_hub_ir_mix(d, spec)?;
        clear_chrome_finish(d);
        return Ok(darker);
    }
    let darker = set_base_matrix(d, base)?;
    write_finish(d, finish);
    write_rolloff(d, rolloff);
    Ok(darker)
}

/// Non-toggling preview of `(base, finish, rolloff)` for UI hover previews.
pub fn preview_chrome_look(d: &DevelopSettings, base: IrChromeBase, finish: IrChromeFinish, rolloff: bool) -> Result<DevelopSettings, &'static str> {
    let mut s = d.clone();
    set_base_matrix(&mut s, base)?;
    write_finish(&mut s, finish);
    write_rolloff(&mut s, rolloff);
    if !s.section_enabled("channelMixer") {
        s.set_section_enabled("channelMixer", true);
    }
    if finish != IrChromeFinish::MatrixOnly && !s.section_enabled("color") {
        s.set_section_enabled("color", true);
    }
    if rolloff && !s.section_enabled("light") {
        s.set_section_enabled("light", true);
    }
    Ok(s)
}

/// Result of resolving a camera-and-filter neutral WB anchor for IR Chrome / 80A.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeNeutralWb {
    pub temp: f64,
    pub tint: f64,
    pub anchor: [f64; 3],
    pub calibrated: bool,
    pub clamped: bool,
    pub residual_mixer: Option<ChannelMixer>,
}

fn norm_cam_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Returns the measured linear camera neutral `[R, G, B]` (`G = 1.0`) for `(camera_make, camera_model, base)`
/// and whether that camera-filter pair has a calibrated measurement (`calibrated = true`).
pub fn neutral_anchor_for(camera_make: &str, camera_model: &str, base: IrChromeBase) -> ([f64; 3], bool) {
    let key = format!("{}{}", norm_cam_key(camera_make), norm_cam_key(camera_model));
    let is_zf = key.contains("nikonzf") || (key.contains("nikon") && key.ends_with("zf"));
    let is_z5ii = key.contains("z52") || key.contains("z5ii");
    let is_gfx50sii = key.contains("gfx50sii");

    if is_zf {
        return match base {
            IrChromeBase::Standard | IrChromeBase::Portrait => ([0.440, 1.0, 1.440], true),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.520, 1.0, 1.180], true),
            IrChromeBase::Compat => ([0.503, 1.0, 1.410], false),
            IrChromeBase::Lite => ([0.235, 1.0, 1.020], false),
            IrChromeBase::BalancedRedIr => ([0.710, 1.0, 1.010], false),
            IrChromeBase::HighRedLowBlue => ([0.800, 1.0, 0.470], false),
        };
    }
    if is_gfx50sii {
        return match base {
            IrChromeBase::Standard | IrChromeBase::Portrait => ([0.360, 1.0, 1.000], true),
            IrChromeBase::Lite => ([0.235, 1.0, 1.020], true),
            IrChromeBase::BalancedRedIr => ([0.710, 1.0, 1.010], true),
            IrChromeBase::HighRedLowBlue => ([0.800, 1.0, 0.470], true),
            IrChromeBase::Compat => ([0.503, 1.0, 1.410], false),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.520, 1.0, 1.180], false),
        };
    }
    if is_z5ii {
        return match base {
            IrChromeBase::Compat => ([0.503, 1.0, 1.410], true),
            IrChromeBase::Standard | IrChromeBase::Portrait => ([0.440, 1.0, 1.440], false),
            IrChromeBase::Lite => ([0.235, 1.0, 1.020], false),
            IrChromeBase::BalancedRedIr => ([0.710, 1.0, 1.010], false),
            IrChromeBase::HighRedLowBlue => ([0.800, 1.0, 0.470], false),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.520, 1.0, 1.180], false),
        };
    }

    let default_anchor = match base {
        IrChromeBase::Standard | IrChromeBase::Portrait => [0.440, 1.0, 1.440],
        IrChromeBase::Lite => [0.235, 1.0, 1.020],
        IrChromeBase::Compat => [0.503, 1.0, 1.410],
        IrChromeBase::BalancedRedIr => [0.710, 1.0, 1.010],
        IrChromeBase::HighRedLowBlue => [0.800, 1.0, 0.470],
        IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => [0.520, 1.0, 1.180],
    };
    (default_anchor, false)
}

/// Computes `(temp, tint)` (and a residual diagonal `ChannelMixer` if WB hits the Kelvin/Tint
/// limits) from the measured neutral anchor for `(camera_make, camera_model, base)`.
pub fn compute_chrome_neutral_wb(
    info: &SourceInfo,
    camera_make: &str,
    camera_model: &str,
    base: IrChromeBase,
    raw_wb_multipliers: Option<[f32; 3]>,
) -> Result<ChromeNeutralWb, &'static str> {
    if !info.raw {
        return Err("IR Chrome neutral WB requires a RAW photo");
    }
    let (anchor, calibrated) = neutral_anchor_for(camera_make, camera_model, base);

    let solve_residual_from_rec2020 = |rec2020: [f64; 3]| -> Option<ChannelMixer> {
        let max_c = rec2020.iter().copied().fold(0.0_f64, f64::max);
        let min_c = rec2020.iter().copied().fold(f64::INFINITY, f64::min);
        if rec2020.iter().all(|v| v.is_finite() && *v > 1e-6) && min_c > 0.0 && max_c / min_c > 1.02 {
            crate::colorops::mixer_neutral(&ChannelMixer::default(), rec2020, None).ok().map(|(m, _)| m)
        } else {
            None
        }
    };

    if let Some(cc) = info.camera_color.as_deref() {
        let xy = lightcraft_raw::color::neutral_to_xy(&cc.tags, anchor);
        let (raw_temp, raw_tint) = lightcraft_color::cct::xy_to_temp_tint(xy);
        let temp = raw_temp.clamp(WB_MIN_TEMP, 50000.0).round();
        let tint = raw_tint.clamp(-150.0, 150.0).round();
        let clamped_xy = lightcraft_color::cct::temp_tint_to_xy(temp, tint);
        let xf = lightcraft_raw::color::camera_transform_of(&cc.tags, clamped_xy);
        let wb_cam = [anchor[0] * f64::from(xf.wb[0]), anchor[1] * f64::from(xf.wb[1]), anchor[2] * f64::from(xf.wb[2])];
        let residual_mixer = solve_residual_from_rec2020(xf.matrix.apply(wb_cam));
        let clamped = (temp - raw_temp).abs() > 1.0 || (tint - raw_tint).abs() > 1.0 || residual_mixer.is_some();
        return Ok(ChromeNeutralWb { temp, tint, anchor, calibrated, clamped, residual_mixer });
    }

    if !info.relative_wb
        && let Some(cam) = lightcraft_raw::spectral::find((!camera_make.is_empty()).then_some(camera_make), camera_model)
            .or_else(|| lightcraft_raw::spectral::find_camera(camera_model))
    {
        let mut tags = lightcraft_raw::ColorData::default();
        cam.fill(&mut tags);
        let shot = lightcraft_color::cct::temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint);
        let xf = lightcraft_raw::color::camera_transform_of(&tags, shot);
        let wb_cam = [anchor[0] * f64::from(xf.wb[0]), anchor[1] * f64::from(xf.wb[1]), anchor[2] * f64::from(xf.wb[2])];
        let c_rec2020 = xf.matrix.apply(wb_cam);
        let xyz = lightcraft_color::bradford(lightcraft_color::REC2020.white, shot).apply(lightcraft_color::REC2020.to_xyz().apply(c_rec2020));
        if xyz[0] + xyz[1] + xyz[2] <= 0.0 {
            return Err("IR Chrome neutral WB could not resolve a valid white point");
        }
        let seen = lightcraft_color::Xy::from_xyz(xyz);
        let (raw_temp, raw_tint) = lightcraft_color::cct::xy_to_temp_tint(seen);
        let temp = raw_temp.clamp(WB_MIN_TEMP, 50000.0).round();
        let tint = raw_tint.clamp(-150.0, 150.0).round();
        let clamped_xy = lightcraft_color::cct::temp_tint_to_xy(temp, tint);
        let rec2020 = lightcraft_color::REC2020.from_xyz().apply(lightcraft_color::bradford(clamped_xy, lightcraft_color::REC2020.white).apply(xyz));
        let residual_mixer = solve_residual_from_rec2020(rec2020);
        let clamped = (temp - raw_temp).abs() > 1.0 || (tint - raw_tint).abs() > 1.0 || residual_mixer.is_some();
        return Ok(ChromeNeutralWb { temp, tint, anchor, calibrated, clamped, residual_mixer });
    }

    if let Some([wr, wg, wb]) = raw_wb_multipliers
        && [wr, wg, wb].into_iter().all(|v| v.is_finite() && v > 0.0)
    {
        let seen_srgb = [anchor[0] * f64::from(wr / wg), anchor[1], anchor[2] * f64::from(wb / wg)];
        let c_rec2020 = lightcraft_color::SRGB.to_space(&lightcraft_color::REC2020).apply(seen_srgb);
        let shot = lightcraft_color::cct::temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint);
        let xyz = lightcraft_color::bradford(lightcraft_color::REC2020.white, shot).apply(lightcraft_color::REC2020.to_xyz().apply(c_rec2020));
        if xyz[0] + xyz[1] + xyz[2] <= 0.0 {
            return Err("IR Chrome neutral WB could not resolve a valid white point");
        }
        let seen = lightcraft_color::Xy::from_xyz(xyz);
        let (raw_temp, raw_tint) = lightcraft_color::cct::xy_to_temp_tint(seen);
        let temp = raw_temp.clamp(WB_MIN_TEMP, 50000.0).round();
        let tint = raw_tint.clamp(-150.0, 150.0).round();
        let clamped_xy = lightcraft_color::cct::temp_tint_to_xy(temp, tint);
        let rec2020 = lightcraft_color::REC2020.from_xyz().apply(lightcraft_color::bradford(clamped_xy, lightcraft_color::REC2020.white).apply(xyz));
        let residual_mixer = solve_residual_from_rec2020(rec2020);
        let clamped = (temp - raw_temp).abs() > 1.0 || (tint - raw_tint).abs() > 1.0 || residual_mixer.is_some();
        return Ok(ChromeNeutralWb { temp, tint, anchor, calibrated, clamped, residual_mixer });
    }

    Err("IR Chrome neutral WB requires a RAW photo with camera colour matrices or raw WB multipliers")
}

#[cfg(test)]
mod tests {
    use lightcraft_develop::{ChannelMixer, MixRow};

    use super::*;
    use crate::colorops::ColorOps;
    use crate::ir_swap::apply_srgb_matrix;

    fn picked_base() -> ChannelMixer {
        ChannelMixer {
            red: MixRow { red: 88.0, ..MixRow::default() },
            green: MixRow { green: 112.0, ..MixRow::default() },
            blue: MixRow { blue: 94.0, ..MixRow::default() },
        }
    }

    fn hsl(hue: f64, sat: f64, lum: f64) -> lightcraft_develop::Hsl {
        lightcraft_develop::Hsl { hue, sat, lum }
    }

    #[test]
    fn all_bases_exist_preserve_white_and_never_swap_rb() {
        for base in IrChromeBase::ALL {
            let spec = base.spec().unwrap_or_else(|| panic!("missing spec for {}", base.id()));
            assert_eq!(spec.family, "chrome", "{} must have family == chrome", base.id());
            assert!(spec.rows_unit[0][0] > 0.8 && spec.rows_unit[2][2] > 0.8, "{} must not swap R and B: {:?}", base.id(), spec.rows_unit);
            let (m, darker) = apply_srgb_matrix(spec.rows_unit, &ChannelMixer::default()).unwrap();
            let k = 2f64.powf(-darker) * 100.0;
            for r in m.rows() {
                assert!((r.iter().sum::<f64>() - k).abs() < 1e-4, "{}: {:?}", base.id(), r);
                assert!(r.iter().all(|v| v.is_finite() && v.abs() <= 200.0 + 1e-9), "{}: {:?}", base.id(), r);
            }
        }
    }

    #[test]
    fn switching_bases_finishes_and_rolloff_never_stacks_and_preserves_user_edits() {
        let mut d = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        d.mixer.red = hsl(5.0, -10.0, 0.0);
        d.mixer.blue = hsl(-12.0, 25.0, -5.0);
        let user_pt = PointColor { hue: 240.0, sat_shift: 10.0, ..PointColor::default() };
        d.point_colors.push(user_pt);

        for base in [IrChromeBase::Standard, IrChromeBase::Cooling80AE6] {
            for finish in IrChromeFinish::ALL {
                for rolloff in [false, true] {
                    apply_chrome_look(&mut d, base, finish, rolloff).unwrap();
                    assert_eq!(active_chrome_look(&d), Some((base, finish, rolloff)));
                    assert_eq!(d.ir_mix.as_ref().map(|s| s.base), Some(picked_base()));
                    assert_eq!(d.mixer.red, hsl(5.0, -10.0, 0.0));
                    assert_eq!(d.mixer.blue, hsl(-12.0, 25.0, -5.0));
                    assert!(d.point_colors.contains(&user_pt), "user point color must stay intact");
                }
            }
        }

        // Idempotent when re-applied from scratch after switching
        let mut fresh = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        fresh.mixer = d.mixer;
        fresh.point_colors.push(user_pt);
        apply_chrome_look(&mut fresh, IrChromeBase::Cooling80AE6, IrChromeFinish::CoralNative, true).unwrap();
        assert_eq!(d.channel_mixer, fresh.channel_mixer);
        assert_eq!(d.mixer, fresh.mixer);
        assert_eq!(d.point_colors, fresh.point_colors);
        assert_eq!(d.curve.master, fresh.curve.master);

        // Clicking active non-MatrixOnly finish reverts finish to MatrixOnly (keeping base and rolloff)
        apply_chrome_look(&mut d, IrChromeBase::Cooling80AE6, IrChromeFinish::CoralNative, true).unwrap();
        assert_eq!(active_chrome_look(&d), Some((IrChromeBase::Cooling80AE6, IrChromeFinish::MatrixOnly, true)));
        assert_eq!(d.point_colors, vec![user_pt]);

        // Clicking active (base, MatrixOnly, rolloff) turns look off back to picked_base() and clears roll-off
        apply_chrome_look(&mut d, IrChromeBase::Cooling80AE6, IrChromeFinish::MatrixOnly, true).unwrap();
        assert_eq!(active_chrome_look(&d), None);
        assert_eq!(d.channel_mixer, picked_base());
        assert!(d.ir_mix.is_none());
        assert!(d.curve.master.is_empty());

        // Custom user master curve is preserved when applying look with rolloff=true
        let custom_curve = vec![Point::new(0.0, 0.0), Point::new(0.5, 0.6), Point::new(1.0, 1.0)];
        d.curve.master = custom_curve.clone();
        apply_chrome_look(&mut d, IrChromeBase::Standard, IrChromeFinish::ClassicE6, true).unwrap();
        assert_eq!(d.curve.master, custom_curve);
    }

    #[test]
    fn finishes_protect_neutrals_sky_green_shadows_and_portrait_skin() {
        let wrap_deg = |deg: f64| -> f64 { (deg + 180.0).rem_euclid(360.0) - 180.0 };
        let run_lch = |pts: &[craft_develop::colorops::PointK], l: f32, c: f32, h_deg: f32| -> (f32, f32, f32) {
            let mut lch = [l, c, h_deg.to_radians()];
            for p in pts {
                lch = p.apply(lch);
            }
            (lch[0], lch[1], lch[2].to_degrees().rem_euclid(360.0))
        };

        for (base, finish) in [
            (IrChromeBase::Standard, IrChromeFinish::ClassicE6),
            (IrChromeBase::Portrait, IrChromeFinish::PortraitSafe),
            (IrChromeBase::Cooling80ANative, IrChromeFinish::CoralNative),
        ] {
            let mut d = DevelopSettings::default();
            apply_chrome_look(&mut d, base, finish, true).unwrap();
            let ops = ColorOps::new(&d);
            assert!(!ops.mixer, "IR Chrome finish must not touch 8-band mixer");

            // Cobalt sky (h=265) and shadow green (h=140) stay untouched
            let (_, c_sky, h_sky) = run_lch(&ops.points, 0.55, 0.11, 265.0);
            assert!((c_sky - 0.11).abs() < 1e-4 && wrap_deg(h_sky as f64 - 265.0).abs() < 0.1, "{finish:?} sky shifted");

            let (_, c_green, h_green) = run_lch(&ops.points, 0.50, 0.05, 140.0);
            assert!((c_green - 0.05).abs() < 1e-4 && wrap_deg(h_green as f64 - 140.0).abs() < 0.1, "{finish:?} green shifted");

            // Near-neutral stone (C=0.008) is protected by chroma gate
            let (_, c_neu, _) = run_lch(&ops.points, 0.55, 0.008, 35.0);
            assert!(c_neu < 0.010, "{finish:?} neutral stone shifted to C={c_neu}");

            // Saturated orange-red foliage shifts toward crimson
            let (_, _, h_fol) = run_lch(&ops.points, 0.52, 0.14, 34.0);
            assert!(wrap_deg(h_fol as f64 - 34.0) < -2.0, "{finish:?} foliage hue should rotate toward crimson, got {h_fol}");

            if finish == IrChromeFinish::PortraitSafe {
                let (_, _, h_fol_deep) = run_lch(&ops.points, 0.48, 0.16, 22.0);
                let (_, _, h_skin) = run_lch(&ops.points, 0.68, 0.065, 58.0);
                let gap = wrap_deg(h_skin as f64 - h_fol_deep as f64).abs();
                assert!(gap >= 15.0, "Portrait skin/foliage gap too small: {gap:.1} deg (skin={h_skin:.1}, fol={h_fol_deep:.1})");
            }
        }
    }

    #[test]
    fn neutral_anchors_match_calibrated_cameras_and_fallback_cleanly() {
        let (zf, cal_zf) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z f", IrChromeBase::Standard);
        assert!(cal_zf && (zf[0] - 0.440).abs() < 1e-6 && (zf[2] - 1.440).abs() < 1e-6);

        let (zf80, cal_80) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z f", IrChromeBase::Cooling80AE6);
        assert!(cal_80 && (zf80[0] - 0.520).abs() < 1e-6 && (zf80[2] - 1.180).abs() < 1e-6);

        let (gfx_lite, cal_lite) = neutral_anchor_for("FUJIFILM", "GFX 50S II", IrChromeBase::Lite);
        assert!(cal_lite && (gfx_lite[0] - 0.235).abs() < 1e-6 && (gfx_lite[2] - 1.020).abs() < 1e-6);

        let (z5ii, cal_z5) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z 5 2", IrChromeBase::Compat);
        assert!(cal_z5 && (z5ii[0] - 0.503).abs() < 1e-6 && (z5ii[2] - 1.410).abs() < 1e-6);

        let (_, cal_other) = neutral_anchor_for("OLYMPUS CORPORATION", "E-M1MarkII", IrChromeBase::Standard);
        assert!(!cal_other);
    }

    #[test]
    fn compute_chrome_neutral_wb_supports_spectral_and_relative_raw_paths() {
        // Path 2: Nikon Z f spectral fallback (no camera_color cached)
        let info_zf = SourceInfo { raw: true, relative_wb: false, ..Default::default() };
        let res_zf = compute_chrome_neutral_wb(&info_zf, "NIKON CORPORATION", "NIKON Z f", IrChromeBase::Standard, None).unwrap();
        assert!(res_zf.calibrated);
        assert!(res_zf.temp >= WB_MIN_TEMP && res_zf.temp <= 50000.0);

        // Path 3: Fujifilm GFX 50S II relative WB + raw_wb_multipliers
        let info_gfx = SourceInfo { raw: true, relative_wb: true, as_shot_temp: 6500.0, as_shot_tint: 0.0, ..Default::default() };
        let res_gfx = compute_chrome_neutral_wb(&info_gfx, "FUJIFILM", "GFX 50S II", IrChromeBase::Lite, Some([4.97, 1.0, 1.23])).unwrap();
        assert!(res_gfx.calibrated);
        assert!(res_gfx.temp >= WB_MIN_TEMP && res_gfx.temp <= 50000.0);

        // Extreme raw multipliers trigger clamping + residual_mixer
        let res_extreme = compute_chrome_neutral_wb(&info_gfx, "FUJIFILM", "GFX 50S II", IrChromeBase::Lite, Some([0.30, 1.0, 4.0])).unwrap();
        assert!(res_extreme.clamped);
        assert!(res_extreme.residual_mixer.is_some());
    }
}
