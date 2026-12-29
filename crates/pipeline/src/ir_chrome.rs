//! Fork (irchrome/lightcraft, infrared): clean-room IR Chrome (Classic E-6) and 80A looks.
//!
//! Unlike 590/720 nm false-colour infrared, dual-band IR Chrome and 80A cooling filters transmit
//! visible blue/green alongside near-infrared in red, so **no** `R <-> B` channel swap is applied.
//! Each look pairs a neutral-preserving 3x3 sRGB base matrix (`family: "chrome"` from
//! `ir_mix_catalog` plus `own-80a-native` for 80A Native Coral) with an optional calibrated
//! OkLCh `PointColor` E-6 finish, the smooth highlight roll-off curve (`E6_ROLLOFF_CURVE`), and
//! clean-room camera neutral white-balance anchors (`compute_chrome_neutral_wb`), leaving user
//! `mixer` HSL sliders and unrelated `PointColor` / curve edits untouched.

use lightcraft_develop::{
    Calibration, ChannelMixer, ColorAdj, ColorGrading, DevelopSettings, Effects, Grain, Hsl, IrStyleKind, IrStyleState, Light, MAX_POINT_COLORS,
    Mixer, PointColor, ToneCurve, Vignette, VignetteStyle, Wheel, controls::WB_MIN_TEMP,
};
use lightcraft_geom::Point;
use lightcraft_raster::Rgb32f;

use crate::SourceInfo;
use crate::ir_swap::{
    active_hub_ir_mix,
    catalog::{HubIrMixSpec, find_hub_ir_mix},
    choose_hub_ir_mix,
};

/// Clean-room 80A Native Coral 3x3 sRGB matrix calibrated against full-spectrum + 80A RAWs:
/// preserves neutral roofs/walls, tames broadband IR haze, and renders foliage in warm coral-peach
/// against a natural cerulean sky (distinct from `own-80a-aerochrome-match`'s crimson E-6 foliage).
pub const EIGHTY_A_NATIVE_SPEC: HubIrMixSpec = HubIrMixSpec {
    id: "own-80a-native",
    ir_mix_id: None,
    name: "80A Native Coral",
    family: "chrome",
    filters: &["80a"],
    rows_unit: [[0.96, 0.08, -0.04], [0.14, 0.84, 0.02], [-0.10, 0.04, 1.06]],
};

/// Clean-room Deep Crimson E-6 primary-separation 3x3 sRGB matrix for dual-band IR Chrome on
/// built-in `Color` + wide `wb.irTemp`/`wb.irTint` (DCP-free): suppresses green crosstalk from
/// near-infrared foliage to produce deep slide-film crimson straight from linear light while
/// lifting blue-sky separation and keeping neutral clouds/stone exact (`row_sum == 1.0`).
pub const DEEP_CRIMSON_SPEC: HubIrMixSpec = HubIrMixSpec {
    id: "own-aerochrome-e6-deep",
    ir_mix_id: None,
    name: "IR Chrome Classic E-6 — Deep Crimson",
    family: "chrome",
    filters: &["irchrome"],
    rows_unit: [[1.20, -0.18, -0.02], [-0.18, 1.14, 0.04], [0.10, -0.18, 1.08]],
};

/// Looks up fork-defined IR Chrome specs not emitted into `HUB_IR_MIXES`.
pub fn find_extra_chrome_spec(id: &str) -> Option<&'static HubIrMixSpec> {
    if id == EIGHTY_A_NATIVE_SPEC.id {
        Some(&EIGHTY_A_NATIVE_SPEC)
    } else if id == DEEP_CRIMSON_SPEC.id {
        Some(&DEEP_CRIMSON_SPEC)
    } else {
        None
    }
}

/// Returns the fork-defined IR Chrome spec (`own-80a-native` or `own-aerochrome-e6-deep`) if it
/// is the active IR mix matching `d.channel_mixer`.
pub fn active_extra_chrome_spec(d: &DevelopSettings) -> Option<&'static HubIrMixSpec> {
    let spec = active_hub_ir_mix(d)?;
    find_extra_chrome_spec(spec.id)
}

/// Smooth filmic highlight shoulder curve compressing hot highlights on sunlit IR foliage.
pub const E6_ROLLOFF_CURVE: [(f64, f64); 7] = [(0.0, 0.0), (0.10, 0.092), (0.28, 0.280), (0.50, 0.490), (0.68, 0.630), (0.84, 0.745), (1.0, 0.865)];

/// Dedicated Red-channel upper-highlight shoulder curve taming hot red/crimson foliage while
/// returning to `(1.0, 1.0)` at peak white so bright clouds stay neutral.
pub const E6_RED_ROLLOFF_CURVE: [(f64, f64); 5] = [(0.0, 0.0), (0.45, 0.450), (0.74, 0.710), (0.90, 0.880), (1.0, 1.0)];

/// Clean-room IR Chrome and 80A base matrices (zero `R <-> B` channel swap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrChromeBase {
    Standard,
    DeepCrimson,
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
    pub const PRIMARY: [IrChromeBase; 5] =
        [IrChromeBase::Standard, IrChromeBase::DeepCrimson, IrChromeBase::Lite, IrChromeBase::Compat, IrChromeBase::Portrait];

    /// Additional dual-band red/IR filter bases under `More Filter Bands`.
    pub const EXTRA_BANDS: [IrChromeBase; 2] = [IrChromeBase::BalancedRedIr, IrChromeBase::HighRedLowBlue];

    /// Dedicated 80A cooling filter sub-track.
    pub const COOLING_80A: [IrChromeBase; 2] = [IrChromeBase::Cooling80AE6, IrChromeBase::Cooling80ANative];

    /// All 9 IR Chrome and 80A base matrices.
    pub const ALL: [IrChromeBase; 9] = [
        IrChromeBase::Standard,
        IrChromeBase::DeepCrimson,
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
            IrChromeBase::DeepCrimson => "own-aerochrome-e6-deep",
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
            IrChromeBase::DeepCrimson => "Classic E-6 — Deep Crimson",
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

// Calibrated OkLCh anchors gated on chroma >= ~0.07 so pale warm highlights (waterfalls, clouds,
// stone) and blue sky stay untouched while sunlit orange-red foliage rotates cleanly into crimson.
static CLASSIC_E6_PTS: &[PointColor] = &[PointColor {
    lum: 0.48,
    chroma: 0.155,
    hue: 32.0,
    hue_shift: -78.0,
    sat_shift: 6.0,
    lum_shift: -8.0,
    variance: -15.0,
    range: 64.0,
    hue_range: 58.0,
    sat_range: 40.0,
    lum_range: 62.0,
}];
static PORTRAIT_SAFE_PTS: &[PointColor] = &[PointColor {
    lum: 0.54,
    chroma: 0.175,
    hue: 28.0,
    hue_shift: -44.0,
    sat_shift: 2.0,
    lum_shift: -6.0,
    variance: -8.0,
    range: 50.0,
    hue_range: 42.0,
    sat_range: 50.0,
    lum_range: 60.0,
}];
static CORAL_NATIVE_PTS: &[PointColor] = &[PointColor {
    lum: 0.54,
    chroma: 0.145,
    hue: 40.0,
    hue_shift: -24.0,
    sat_shift: 6.0,
    lum_shift: -2.0,
    variance: -10.0,
    range: 62.0,
    hue_range: 44.0,
    sat_range: 40.0,
    lum_range: 68.0,
}];

const ALL_CHROME_POINTS: &[&[PointColor]] = &[CLASSIC_E6_PTS, PORTRAIT_SAFE_PTS, CORAL_NATIVE_PTS];

// Previous Classic E-6 / 80A Coral anchors retained so existing catalog edits refresh or clear
// cleanly without ever double-stacking when the user clicks an E-6 Finish or Look Preset.
static LEGACY_CHROME_POINTS: &[PointColor] = &[
    PointColor {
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
    },
    PointColor {
        lum: 0.58,
        chroma: 0.12,
        hue: 40.0,
        hue_shift: -24.0,
        sat_shift: 6.0,
        lum_shift: -2.0,
        variance: -10.0,
        range: 68.0,
        hue_range: 38.0,
        sat_range: 55.0,
        lum_range: 100.0,
    },
];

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
    ALL_CHROME_POINTS.iter().any(|list| list.iter().any(|q| point_eq(p, q))) || LEGACY_CHROME_POINTS.iter().any(|q| point_eq(p, q))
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

/// True when `pts` equals [`E6_RED_ROLLOFF_CURVE`].
pub fn is_e6_red_rolloff_curve(pts: &[Point]) -> bool {
    pts.len() == E6_RED_ROLLOFF_CURVE.len() && pts.iter().zip(E6_RED_ROLLOFF_CURVE).all(|(p, (x, y))| approx_eq(p.x, x) && approx_eq(p.y, y))
}

/// True when the E-6 highlight roll-off curve is active and Light section is enabled.
pub fn has_e6_rolloff(d: &DevelopSettings) -> bool {
    d.section_enabled("light") && (is_e6_rolloff_curve(&d.curve.master) || is_e6_red_rolloff_curve(&d.curve.red))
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

/// Removes only IR Chrome-managed `point_colors` and E-6 roll-off curves, leaving user `mixer`,
/// user `point_colors`, and custom user tone curves untouched.
pub fn clear_chrome_finish(d: &mut DevelopSettings) {
    d.point_colors.retain(|p| !is_chrome_point_color(p));
    if is_e6_rolloff_curve(&d.curve.master) {
        d.curve.master.clear();
    }
    if is_e6_red_rolloff_curve(&d.curve.red) {
        d.curve.red.clear();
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
        if ToneCurve::point_curve_is_identity(&d.curve.red) || is_e6_red_rolloff_curve(&d.curve.red) {
            d.curve.red = E6_RED_ROLLOFF_CURVE.iter().map(|&(x, y)| Point::new(x, y)).collect();
        }
    } else {
        if is_e6_rolloff_curve(&d.curve.master) {
            d.curve.master.clear();
        }
        if is_e6_red_rolloff_curve(&d.curve.red) {
            d.curve.red.clear();
        }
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
    pub ir_temp: f64,
    pub ir_tint: f64,
    pub anchor: [f64; 3],
    pub calibrated: bool,
    pub clamped: bool,
    pub residual_mixer: Option<ChannelMixer>,
}

fn norm_cam_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Returns the measured linear raw sensor neutral `[R/G, 1.0, B/G]` (`CameraNeutral`) for
/// `(camera_make, camera_model, base)` and whether that camera-filter pair has a calibrated measurement.
pub fn neutral_anchor_for(camera_make: &str, camera_model: &str, base: IrChromeBase) -> ([f64; 3], bool) {
    let key = format!("{}{}", norm_cam_key(camera_make), norm_cam_key(camera_model));
    let is_zf = key.contains("nikonzf") || (key.contains("nikon") && key.ends_with("zf"));
    let is_z5ii = key.contains("z52") || key.contains("z5ii");
    let is_gfx50 = key.contains("gfx50sii") || key.contains("gfx50s") || key.contains("gfx50r");

    if is_zf {
        return match base {
            IrChromeBase::Standard | IrChromeBase::DeepCrimson | IrChromeBase::Portrait => ([0.420, 1.0, 1.480], true),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.580, 1.0, 1.180], true),
            IrChromeBase::Compat => ([0.500, 1.0, 1.520], false),
            IrChromeBase::Lite => ([0.200, 1.0, 1.050], false),
            IrChromeBase::BalancedRedIr => ([0.630, 1.0, 1.090], false),
            IrChromeBase::HighRedLowBlue => ([0.770, 1.0, 0.480], false),
        };
    }
    if is_gfx50 {
        return match base {
            IrChromeBase::Standard | IrChromeBase::DeepCrimson | IrChromeBase::Portrait => ([0.440, 1.0, 0.620], true),
            IrChromeBase::Lite => ([0.200, 1.0, 1.050], true),
            IrChromeBase::BalancedRedIr => ([0.630, 1.0, 1.090], true),
            IrChromeBase::HighRedLowBlue => ([0.770, 1.0, 0.480], true),
            IrChromeBase::Compat => ([0.500, 1.0, 1.520], false),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.580, 1.0, 1.180], false),
        };
    }
    if is_z5ii {
        return match base {
            IrChromeBase::Compat => ([0.500, 1.0, 1.520], true),
            IrChromeBase::Standard | IrChromeBase::DeepCrimson | IrChromeBase::Portrait => ([0.420, 1.0, 1.480], false),
            IrChromeBase::Lite => ([0.200, 1.0, 1.050], false),
            IrChromeBase::BalancedRedIr => ([0.630, 1.0, 1.090], false),
            IrChromeBase::HighRedLowBlue => ([0.770, 1.0, 0.480], false),
            IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => ([0.580, 1.0, 1.180], false),
        };
    }

    let default_anchor = match base {
        IrChromeBase::Standard | IrChromeBase::DeepCrimson | IrChromeBase::Portrait => [0.420, 1.0, 1.480],
        IrChromeBase::Lite => [0.200, 1.0, 1.050],
        IrChromeBase::Compat => [0.500, 1.0, 1.520],
        IrChromeBase::BalancedRedIr => [0.630, 1.0, 1.090],
        IrChromeBase::HighRedLowBlue => [0.770, 1.0, 0.480],
        IrChromeBase::Cooling80AE6 | IrChromeBase::Cooling80ANative => [0.580, 1.0, 1.180],
    };
    (default_anchor, false)
}

/// Refines `prior_rec2020` against unclipped near-neutral non-foliage/non-sky candidates in `img`
/// (clouds, concrete, roofs, stone) in linear sensor RGB space (`develop_matrix^-1 * p`),
/// compensating both scene illumination shifts and `camera_look.hue_sat` compression before high-gain
/// `develop_matrix` rows amplify small sensor `B/G` offsets into visible yellow/green casts.
fn refine_neutral_from_image(info: &SourceInfo, prior_rec2020: [f64; 3], img: &Rgb32f) -> [f64; 3] {
    if img.width * img.height < 64 || !prior_rec2020.iter().all(|v| v.is_finite() && *v > 1e-6) {
        return prior_rec2020;
    }
    let (to_cam, from_cam) = match info.develop_matrix.and_then(|m| m.inverse().map(|inv| (inv, m))) {
        Some(pair) => pair,
        None => (lightcraft_color::Mat3::IDENTITY, lightcraft_color::Mat3::IDENTITY),
    };
    let cam_prior = to_cam.apply(prior_rec2020);
    if !cam_prior.iter().all(|v| v.is_finite() && *v > 1e-6) {
        return prior_rec2020;
    }
    let r0 = cam_prior[0] / cam_prior[1];
    let b0 = cam_prior[2] / cam_prior[1];
    let step = (img.data.len() / 8192).max(1);

    let mut gs: Vec<f64> = img
        .data
        .iter()
        .step_by(step)
        .filter_map(|px| {
            let p = [f64::from(px[0]), f64::from(px[1]), f64::from(px[2])];
            if !p.into_iter().all(f64::is_finite) {
                return None;
            }
            let c = to_cam.apply(p);
            (c[0] > 1e-4 && c[1] > 0.005 && c[2] > 1e-4).then_some(c[1])
        })
        .collect();
    if gs.len() < 32 {
        return prior_rec2020;
    }
    gs.sort_by(f64::total_cmp);
    let p90_g = gs[gs.len() * 9 / 10].max(0.02);
    let p995_g = gs[(gs.len() * 995 / 1000).min(gs.len() - 1)].max(p90_g);
    let g_min = (0.15 * p90_g).max(0.01);
    let g_clip = (0.96 * p995_g).max(0.95 * p90_g);

    let (mut w_sum, mut lr_sum, mut lb_sum, mut count) = (0.0f64, 0.0f64, 0.0f64, 0usize);
    const LR_INNER: f64 = 0.24;
    const LR_OUTER: f64 = 0.38;
    const LB_NEG_INNER: f64 = 0.42;
    const LB_NEG_OUTER: f64 = 0.62;
    const LB_POS_INNER: f64 = 0.14;
    const LB_POS_OUTER: f64 = 0.26;

    let smooth_gate = |d: f64, inner: f64, outer: f64| -> f64 {
        if d <= inner {
            1.0
        } else if d >= outer {
            0.0
        } else {
            let t = (d - inner) / (outer - inner);
            (1.0 - t * t).powi(2)
        }
    };

    for px in img.data.iter().step_by(step) {
        let p = [f64::from(px[0]), f64::from(px[1]), f64::from(px[2])];
        if !p.into_iter().all(f64::is_finite) {
            continue;
        }
        let c = to_cam.apply(p);
        if !(c[0] > 1e-4 && c[1] >= g_min && c[1] <= g_clip && c[2] > 1e-4) {
            continue;
        }
        let lr = ((c[0] / c[1]) / r0).ln();
        let lb = ((c[2] / c[1]) / b0).ln();
        let wr = smooth_gate(lr.abs(), LR_INNER, LR_OUTER);
        let wb = if lb < 0.0 { smooth_gate(-lb, LB_NEG_INNER, LB_NEG_OUTER) } else { smooth_gate(lb, LB_POS_INNER, LB_POS_OUTER) };
        if wr > 0.0 && wb > 0.0 {
            let w = (c[1] / p90_g).clamp(0.10, 1.4).powi(2) * wr * wb;
            w_sum += w;
            lr_sum += w * lr;
            lb_sum += w * lb;
            count += 1;
        }
    }

    if count < 8 || count * 200 < gs.len() || w_sum <= 1e-9 {
        return prior_rec2020;
    }
    let cam_refined = [r0 * (lr_sum / w_sum).exp(), 1.0, b0 * (lb_sum / w_sum).exp()];
    let rec2020 = from_cam.apply(cam_refined);
    if rec2020.iter().all(|v| v.is_finite() && *v > 1e-6) { rec2020 } else { prior_rec2020 }
}

/// Computes `(ir_temp, ir_tint)` (for `lc.color` wide IR WB) and `(temp, tint, residual_mixer)`
/// (for matrix DCP profiles) from the measured neutral anchor for `(camera_make, camera_model, base)`,
/// optionally refined against non-foliage neutral candidates in `src`.
pub fn compute_chrome_neutral_wb_with_image(
    info: &SourceInfo,
    camera_make: &str,
    camera_model: &str,
    base: IrChromeBase,
    raw_wb_multipliers: Option<[f32; 3]>,
    src: Option<&Rgb32f>,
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

    // Map the physical raw sensor neutral `[R_raw/G_raw, 1.0, B_raw/G_raw]` through the exact
    // as-shot WB multipliers and `develop_matrix` used when decoding `info`.
    let prior_rec2020 = if let Some(cc) = info.camera_color.as_deref() {
        let xf_shot = lightcraft_raw::color::camera_transform_of(&cc.tags, cc.developed_for);
        let wg = f64::from(xf_shot.wb[1]).max(1e-6);
        let wb_cam = [anchor[0] * f64::from(xf_shot.wb[0]) / wg, anchor[1], anchor[2] * f64::from(xf_shot.wb[2]) / wg];
        info.develop_matrix.unwrap_or(xf_shot.matrix).apply(wb_cam)
    } else if let Some([wr, wg, wb]) = raw_wb_multipliers
        && [wr, wg, wb].into_iter().all(|v| v.is_finite() && v > 0.0)
    {
        let wb_cam = [anchor[0] * f64::from(wr / wg), anchor[1], anchor[2] * f64::from(wb / wg)];
        let spectral_mat = info.develop_matrix.or_else(|| {
            if info.relative_wb {
                return None;
            }
            let cam = lightcraft_raw::spectral::find((!camera_make.is_empty()).then_some(camera_make), camera_model)
                .or_else(|| lightcraft_raw::spectral::find_camera(camera_model))?;
            let mut tags = lightcraft_raw::ColorData::default();
            cam.fill(&mut tags);
            let shot = lightcraft_color::cct::temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint);
            let xf = lightcraft_raw::color::camera_transform_of(&tags, shot);
            (!xf.matrix_is_fallback).then_some(xf.matrix)
        });
        let dev_mat = spectral_mat.unwrap_or_else(|| lightcraft_color::SRGB.to_space(&lightcraft_color::REC2020));
        dev_mat.apply(wb_cam)
    } else if !info.relative_wb
        && let Some(cam) = lightcraft_raw::spectral::find((!camera_make.is_empty()).then_some(camera_make), camera_model)
            .or_else(|| lightcraft_raw::spectral::find_camera(camera_model))
    {
        let mut tags = lightcraft_raw::ColorData::default();
        cam.fill(&mut tags);
        let shot = lightcraft_color::cct::temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint);
        let xf = lightcraft_raw::color::camera_transform_of(&tags, shot);
        let wg = f64::from(xf.wb[1]).max(1e-6);
        let wb_cam = [anchor[0] * f64::from(xf.wb[0]) / wg, anchor[1], anchor[2] * f64::from(xf.wb[2]) / wg];
        info.develop_matrix.unwrap_or(xf.matrix).apply(wb_cam)
    } else {
        return Err("IR Chrome neutral WB requires a RAW photo with camera colour matrices or raw WB multipliers");
    };

    let target_rec2020 = match src {
        Some(img) => refine_neutral_from_image(info, prior_rec2020, img),
        None => prior_rec2020,
    };
    let (ir_temp, ir_tint) = crate::local::ir_wb_for_sample_with(info, target_rec2020.map(|v| v as f32));

    if let Some(cc) = info.camera_color.as_deref() {
        let xy = lightcraft_raw::color::neutral_white(&cc.tags, cc.developed_for, target_rec2020)
            .unwrap_or_else(|| lightcraft_raw::color::neutral_to_xy(&cc.tags, anchor));
        let (raw_temp, raw_tint) = lightcraft_color::cct::xy_to_temp_tint(xy);
        let temp = raw_temp.clamp(WB_MIN_TEMP, 50000.0).round();
        let tint = raw_tint.clamp(-150.0, 150.0).round();
        let clamped_xy = lightcraft_color::cct::temp_tint_to_xy(temp, tint);
        let rebal = lightcraft_raw::color::rebalance(&cc.tags, cc.developed_for, clamped_xy).unwrap_or(lightcraft_color::Mat3::IDENTITY);
        let residual_mixer = solve_residual_from_rec2020(rebal.apply(target_rec2020));
        let clamped = (temp - raw_temp).abs() > 1.0 || (tint - raw_tint).abs() > 1.0 || residual_mixer.is_some();
        return Ok(ChromeNeutralWb { temp, tint, ir_temp, ir_tint, anchor, calibrated, clamped, residual_mixer });
    }

    let shot = lightcraft_color::cct::temp_tint_to_xy(info.as_shot_temp, info.as_shot_tint);
    let xyz = lightcraft_color::bradford(lightcraft_color::REC2020.white, shot).apply(lightcraft_color::REC2020.to_xyz().apply(target_rec2020));
    if !xyz.iter().all(|v| v.is_finite()) || xyz[0] + xyz[1] + xyz[2] <= 0.0 {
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
    Ok(ChromeNeutralWb { temp, tint, ir_temp, ir_tint, anchor, calibrated, clamped, residual_mixer })
}

/// Computes neutral WB from the measured camera-filter anchor without a decoded image sample.
pub fn compute_chrome_neutral_wb(
    info: &SourceInfo,
    camera_make: &str,
    camera_model: &str,
    base: IrChromeBase,
    raw_wb_multipliers: Option<[f32; 3]>,
) -> Result<ChromeNeutralWb, &'static str> {
    compute_chrome_neutral_wb_with_image(info, camera_make, camera_model, base, raw_wb_multipliers, None)
}

/// Curated Aerochrome / IR Chrome finishing style presets (tone, curves, HSL, color grading,
/// calibration, presence, grain, and optional vignette).
///
/// Styles never modify `profile`, `wb`, `channel_mixer`, `ir_mix`, custom user `point_colors`,
/// `light.exposure`, or `detail`, while clearing IR Chrome-managed `E-6 Finish` point-color
/// rotators back to `Matrix` so foliage hue shifts never double-stack into magenta skin casts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrChromeStyle {
    TrueCrimson,
    FadedVintage,
    SummerVintage,
    AutumnVintage,
    DeepRedCobalt,
    NuclearMagenta,
}

impl IrChromeStyle {
    pub const ALL: [IrChromeStyle; 6] = [
        IrChromeStyle::TrueCrimson,
        IrChromeStyle::FadedVintage,
        IrChromeStyle::SummerVintage,
        IrChromeStyle::AutumnVintage,
        IrChromeStyle::DeepRedCobalt,
        IrChromeStyle::NuclearMagenta,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            IrChromeStyle::TrueCrimson => "true-crimson",
            IrChromeStyle::FadedVintage => "faded-vintage",
            IrChromeStyle::SummerVintage => "summer-vintage",
            IrChromeStyle::AutumnVintage => "autumn-vintage",
            IrChromeStyle::DeepRedCobalt => "deep-red-cobalt",
            IrChromeStyle::NuclearMagenta => "nuclear-magenta",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            IrChromeStyle::TrueCrimson => "True Crimson",
            IrChromeStyle::FadedVintage => "Faded Vintage",
            IrChromeStyle::SummerVintage => "Summer Vintage",
            IrChromeStyle::AutumnVintage => "Autumn Vintage",
            IrChromeStyle::DeepRedCobalt => "Deep Red & Cobalt",
            IrChromeStyle::NuclearMagenta => "Nuclear Magenta",
        }
    }

    pub const fn tip(self) -> &'static str {
        match self {
            IrChromeStyle::TrueCrimson => "Clean slide-film crimson with crisp S-curve and minimal calibration shift (click again to clear)",
            IrChromeStyle::FadedVintage => {
                "Soft matte vintage slide look with lifted shadows, gentle desaturation, and subtle vignette (click again to clear)"
            }
            IrChromeStyle::SummerVintage => {
                "Warm sun-bleached vintage slide with golden highlights, airy muted sky, and medium film grain (click again to clear)"
            }
            IrChromeStyle::AutumnVintage => {
                "Cool slate shadows paired with warm amber-rust foliage, subtle vignette, and coarse film grain (click again to clear)"
            }
            IrChromeStyle::DeepRedCobalt => {
                "High-drama deep blood-red foliage against dark saturated cobalt sky with punchy S-curve (click again to clear)"
            }
            IrChromeStyle::NuclearMagenta => "Surreal vivid neon magenta foliage with lifted blue shadows and fine grain (click again to clear)",
        }
    }

    pub fn from_id(id: &str) -> Option<IrChromeStyle> {
        IrChromeStyle::ALL.into_iter().find(|s| s.id() == id)
    }
}

struct StyleSpec {
    light: Light,
    param_curve: (f64, f64, f64, f64), // (highlights, lights, darks, shadows)
    master_curve: &'static [(u8, u8)],
    red_curve: &'static [(u8, u8)],
    green_curve: &'static [(u8, u8)],
    blue_curve: &'static [(u8, u8)],
    color: ColorAdj,
    mixer: Mixer,
    grading: ColorGrading,
    calibration: Calibration,
    effects: Effects,
    vignette: Vignette,
    grain: Grain,
}

const fn hsl(hue: f64, sat: f64, lum: f64) -> Hsl {
    Hsl { hue, sat, lum }
}

const fn wheel(hue: f64, sat: f64, lum: f64) -> Wheel {
    Wheel { hue, sat, lum }
}

fn style_spec(style: IrChromeStyle) -> StyleSpec {
    match style {
        IrChromeStyle::TrueCrimson => StyleSpec {
            light: Light { exposure: 0.0, contrast: 25.0, highlights: -22.0, shadows: 15.0, whites: 10.0, blacks: -16.0 },
            param_curve: (-10.0, -4.0, 5.0, 5.0),
            master_curve: &[(0, 5), (64, 52), (192, 205), (255, 250)],
            red_curve: &[],
            green_curve: &[],
            blue_curve: &[],
            color: ColorAdj { vibrance: 5.0, saturation: 0.0 },
            mixer: Mixer {
                red: hsl(-22.0, 18.0, -6.0),
                orange: hsl(-14.0, 0.0, -2.0),
                yellow: hsl(-25.0, -25.0, 0.0),
                green: hsl(-40.0, -80.0, 0.0),
                aqua: hsl(0.0, -10.0, 5.0),
                blue: hsl(0.0, 0.0, 0.0),
                purple: hsl(0.0, -10.0, 0.0),
                magenta: hsl(0.0, 12.0, 0.0),
            },
            grading: ColorGrading::default(),
            calibration: Calibration { red_hue: -8.0, red_sat: 10.0, ..Calibration::default() },
            effects: Effects { texture: 6.0, clarity: 4.0, dehaze: 3.0 },
            vignette: Vignette::default(),
            grain: Grain { amount: 10.0, size: 24.0, roughness: 50.0, seed: 0 },
        },
        IrChromeStyle::FadedVintage => StyleSpec {
            light: Light { exposure: 0.0, contrast: 22.0, highlights: -15.0, shadows: 12.0, whites: 8.0, blacks: -22.0 },
            param_curve: (-8.0, -4.0, 4.0, 0.0),
            master_curve: &[(0, 6), (64, 54), (192, 206), (255, 246)],
            red_curve: &[],
            green_curve: &[],
            blue_curve: &[],
            color: ColorAdj { vibrance: -4.0, saturation: -8.0 },
            mixer: Mixer {
                red: hsl(-5.0, -5.0, -8.0),
                orange: hsl(-8.0, -20.0, -5.0),
                yellow: hsl(-10.0, -35.0, 0.0),
                green: hsl(-20.0, -70.0, -5.0),
                aqua: hsl(0.0, -10.0, 5.0),
                blue: hsl(0.0, 0.0, 0.0),
                purple: hsl(0.0, -5.0, 0.0),
                magenta: hsl(0.0, -5.0, 0.0),
            },
            grading: ColorGrading {
                shadows: wheel(0.0, 0.0, -3.0),
                midtones: Wheel::default(),
                highlights: wheel(0.0, 0.0, -2.0),
                global: Wheel::default(),
                blending: 50.0,
                balance: 0.0,
            },
            calibration: Calibration { red_hue: -5.0, green_hue: 10.0, green_sat: -5.0, blue_sat: -5.0, ..Calibration::default() },
            effects: Effects { texture: 10.0, clarity: 4.0, dehaze: 0.0 },
            vignette: Vignette {
                amount: -5.0,
                midpoint: 50.0,
                roundness: 0.0,
                feather: 50.0,
                highlights: 0.0,
                style: VignetteStyle::HighlightPriority,
            },
            grain: Grain { amount: 22.0, size: 32.0, roughness: 58.0, seed: 0 },
        },
        IrChromeStyle::SummerVintage => StyleSpec {
            light: Light { exposure: 0.0, contrast: 30.0, highlights: -30.0, shadows: 20.0, whites: 10.0, blacks: -30.0 },
            param_curve: (-12.0, -4.0, 5.0, 0.0),
            master_curve: &[(0, 8), (64, 52), (192, 204), (255, 248)],
            red_curve: &[(0, 0), (128, 128), (255, 249)],
            green_curve: &[(0, 0), (128, 128), (255, 248)],
            blue_curve: &[(0, 0), (128, 127), (255, 245)],
            color: ColorAdj { vibrance: 4.0, saturation: 0.0 },
            mixer: Mixer {
                red: hsl(-8.0, 20.0, -15.0),
                orange: hsl(-8.0, -45.0, -8.0),
                yellow: hsl(-24.0, -70.0, 10.0),
                green: hsl(-40.0, -100.0, -5.0),
                aqua: hsl(10.0, -65.0, 30.0),
                blue: hsl(5.0, -35.0, 20.0),
                purple: hsl(0.0, -10.0, 10.0),
                magenta: hsl(-5.0, 20.0, 5.0),
            },
            grading: ColorGrading {
                shadows: wheel(38.0, 4.0, -5.0),
                midtones: wheel(38.0, 2.0, 0.0),
                highlights: wheel(44.0, 5.0, 2.0),
                global: Wheel::default(),
                blending: 60.0,
                balance: 20.0,
            },
            calibration: Calibration {
                shadows_tint: 0.0,
                red_hue: -10.0,
                red_sat: 18.0,
                green_hue: 26.0,
                green_sat: -25.0,
                blue_hue: 5.0,
                blue_sat: -20.0,
            },
            effects: Effects { texture: 10.0, clarity: 8.0, dehaze: 5.0 },
            vignette: Vignette::default(),
            grain: Grain { amount: 22.0, size: 30.0, roughness: 55.0, seed: 0 },
        },
        IrChromeStyle::AutumnVintage => StyleSpec {
            light: Light { exposure: 0.0, contrast: 30.0, highlights: -25.0, shadows: 12.0, whites: 12.0, blacks: -25.0 },
            param_curve: (-10.0, -4.0, 5.0, -5.0),
            master_curve: &[(0, 6), (64, 52), (192, 206), (255, 248)],
            red_curve: &[],
            green_curve: &[],
            blue_curve: &[],
            color: ColorAdj { vibrance: 0.0, saturation: -4.0 },
            mixer: Mixer {
                red: hsl(5.0, 12.0, -10.0),
                orange: hsl(8.0, -25.0, -5.0),
                yellow: hsl(-25.0, -55.0, 5.0),
                green: hsl(-40.0, -100.0, -10.0),
                aqua: hsl(5.0, -45.0, 15.0),
                blue: hsl(0.0, -25.0, 10.0),
                purple: hsl(0.0, -15.0, 5.0),
                magenta: hsl(-8.0, 10.0, 0.0),
            },
            grading: ColorGrading {
                shadows: wheel(210.0, 6.0, -6.0),
                midtones: Wheel::default(),
                highlights: wheel(45.0, 4.0, 0.0),
                global: Wheel::default(),
                blending: 55.0,
                balance: -5.0,
            },
            calibration: Calibration {
                shadows_tint: -2.0,
                red_hue: -12.0,
                red_sat: 15.0,
                green_hue: 35.0,
                green_sat: -25.0,
                blue_hue: -5.0,
                blue_sat: -20.0,
            },
            effects: Effects { texture: 15.0, clarity: 8.0, dehaze: 3.0 },
            vignette: Vignette {
                amount: -8.0,
                midpoint: 50.0,
                roundness: 0.0,
                feather: 50.0,
                highlights: 0.0,
                style: VignetteStyle::HighlightPriority,
            },
            grain: Grain { amount: 26.0, size: 35.0, roughness: 60.0, seed: 0 },
        },
        IrChromeStyle::DeepRedCobalt => StyleSpec {
            light: Light { exposure: 0.0, contrast: 28.0, highlights: -30.0, shadows: 10.0, whites: 15.0, blacks: -25.0 },
            param_curve: (-12.0, 5.0, 5.0, -10.0),
            master_curve: &[(0, 8), (64, 50), (192, 210), (255, 250)],
            red_curve: &[],
            green_curve: &[],
            blue_curve: &[],
            color: ColorAdj { vibrance: 8.0, saturation: -4.0 },
            mixer: Mixer {
                red: hsl(-8.0, 25.0, -10.0),
                orange: hsl(-15.0, 10.0, -5.0),
                yellow: hsl(-25.0, -25.0, 0.0),
                green: hsl(-40.0, -100.0, -15.0),
                aqua: hsl(-10.0, 30.0, -30.0),
                blue: hsl(-15.0, 40.0, -25.0),
                purple: hsl(0.0, 0.0, 0.0),
                magenta: hsl(5.0, 20.0, 0.0),
            },
            grading: ColorGrading {
                shadows: wheel(0.0, 0.0, -10.0),
                midtones: Wheel::default(),
                highlights: Wheel::default(),
                global: Wheel::default(),
                blending: 50.0,
                balance: 0.0,
            },
            calibration: Calibration {
                shadows_tint: 0.0,
                red_hue: -12.0,
                red_sat: 35.0,
                green_hue: 50.0,
                green_sat: -40.0,
                blue_hue: -15.0,
                blue_sat: 25.0,
            },
            effects: Effects { texture: 10.0, clarity: 15.0, dehaze: 5.0 },
            vignette: Vignette::default(),
            grain: Grain { amount: 15.0, size: 25.0, roughness: 50.0, seed: 0 },
        },
        IrChromeStyle::NuclearMagenta => StyleSpec {
            light: Light { exposure: 0.0, contrast: 22.0, highlights: -22.0, shadows: 30.0, whites: 10.0, blacks: -20.0 },
            param_curve: (-8.0, 0.0, 5.0, 8.0),
            master_curve: &[(0, 10), (255, 255)],
            red_curve: &[],
            green_curve: &[],
            blue_curve: &[],
            color: ColorAdj { vibrance: 10.0, saturation: 4.0 },
            mixer: Mixer {
                red: hsl(-22.0, 20.0, 10.0),
                orange: hsl(-38.0, -5.0, 5.0),
                yellow: hsl(-40.0, -60.0, -10.0),
                green: hsl(-50.0, -100.0, -20.0),
                aqua: hsl(-20.0, 10.0, -10.0),
                blue: hsl(-8.0, 20.0, 5.0),
                purple: hsl(15.0, 35.0, 10.0),
                magenta: hsl(10.0, 45.0, 5.0),
            },
            grading: ColorGrading {
                shadows: Wheel::default(),
                midtones: wheel(0.0, 0.0, 4.0),
                highlights: Wheel::default(),
                global: Wheel::default(),
                blending: 55.0,
                balance: -15.0,
            },
            calibration: Calibration {
                shadows_tint: 0.0,
                red_hue: -25.0,
                red_sat: 40.0,
                green_hue: 60.0,
                green_sat: -60.0,
                blue_hue: -25.0,
                blue_sat: 15.0,
            },
            effects: Effects { texture: 5.0, clarity: 10.0, dehaze: 0.0 },
            vignette: Vignette::default(),
            grain: Grain { amount: 8.0, size: 20.0, roughness: 40.0, seed: 0 },
        },
    }
}

fn scale_100(v: f64, amount: f64) -> f64 {
    (v * amount).clamp(-100.0, 100.0)
}

fn scale_hsl(h: Hsl, amount: f64) -> Hsl {
    Hsl { hue: scale_100(h.hue, amount), sat: scale_100(h.sat, amount), lum: scale_100(h.lum, amount) }
}

fn scale_wheel(w: Wheel, amount: f64) -> Wheel {
    Wheel { hue: w.hue, sat: (w.sat * amount).clamp(0.0, 100.0), lum: scale_100(w.lum, amount) }
}

fn scale_curve(pts: &[(u8, u8)], amount: f64) -> Vec<Point> {
    if amount <= 1e-6 || pts.is_empty() {
        return Vec::new();
    }
    pts.iter()
        .map(|&(x, y)| {
            let xf = f64::from(x) / 255.0;
            let yf = f64::from(y) / 255.0;
            Point::new(xf, (xf + (yf - xf) * amount).clamp(0.0, 1.0))
        })
        .collect()
}

/// Resets only the fields managed by [`IrChromeStyle`] back to neutral defaults, leaving
/// `profile`, `wb`, `channel_mixer`, `ir_mix`, `point_colors`, `light.exposure`, `grain.seed`,
/// and `detail` untouched.
pub fn clear_chrome_style(d: &mut DevelopSettings) {
    let exposure = d.light.exposure;
    let seed = d.grain.seed;
    d.light = Light { exposure, ..Light::default() };
    d.curve = ToneCurve::default();
    d.color = ColorAdj::default();
    d.mixer = Mixer::default();
    d.grading = ColorGrading::default();
    d.calibration = Calibration::default();
    d.effects = Effects::default();
    d.vignette = Vignette::default();
    d.grain = Grain { seed, ..Grain::default() };
    if d.ir_style.as_ref().is_some_and(|st| st.kind == IrStyleKind::ChromeStyle) {
        d.ir_style = None;
    }
}

fn write_chrome_style(d: &mut DevelopSettings, style: IrChromeStyle, amount: f64) {
    let a = if amount.is_finite() { amount.clamp(0.0, 2.0) } else { 1.0 };
    if a <= 1e-6 {
        clear_chrome_style(d);
        return;
    }
    // Clear IR Chrome-managed E-6 Finish point-color rotators back to Matrix so Look Presets
    // never double-stack a second orange->magenta rotation on top of `Classic E-6` / `Portrait`,
    // while keeping any custom user `point_colors` intact.
    d.point_colors.retain(|p| !is_chrome_point_color(p));
    let spec = style_spec(style);
    let exposure = d.light.exposure;
    let seed = d.grain.seed;
    d.light = Light {
        exposure,
        contrast: scale_100(spec.light.contrast, a),
        highlights: scale_100(spec.light.highlights, a),
        shadows: scale_100(spec.light.shadows, a),
        whites: scale_100(spec.light.whites, a),
        blacks: scale_100(spec.light.blacks, a),
    };
    d.curve = ToneCurve {
        highlights: scale_100(spec.param_curve.0, a),
        lights: scale_100(spec.param_curve.1, a),
        darks: scale_100(spec.param_curve.2, a),
        shadows: scale_100(spec.param_curve.3, a),
        master: scale_curve(spec.master_curve, a),
        red: scale_curve(spec.red_curve, a),
        green: scale_curve(spec.green_curve, a),
        blue: scale_curve(spec.blue_curve, a),
        ..ToneCurve::default()
    };
    d.color = ColorAdj { vibrance: scale_100(spec.color.vibrance, a), saturation: scale_100(spec.color.saturation, a) };
    d.mixer = Mixer {
        red: scale_hsl(spec.mixer.red, a),
        orange: scale_hsl(spec.mixer.orange, a),
        yellow: scale_hsl(spec.mixer.yellow, a),
        green: scale_hsl(spec.mixer.green, a),
        aqua: scale_hsl(spec.mixer.aqua, a),
        blue: scale_hsl(spec.mixer.blue, a),
        purple: scale_hsl(spec.mixer.purple, a),
        magenta: scale_hsl(spec.mixer.magenta, a),
    };
    d.grading = ColorGrading {
        shadows: scale_wheel(spec.grading.shadows, a),
        midtones: scale_wheel(spec.grading.midtones, a),
        highlights: scale_wheel(spec.grading.highlights, a),
        global: scale_wheel(spec.grading.global, a),
        blending: spec.grading.blending,
        balance: scale_100(spec.grading.balance, a),
    };
    d.calibration = Calibration {
        shadows_tint: scale_100(spec.calibration.shadows_tint, a),
        red_hue: scale_100(spec.calibration.red_hue, a),
        red_sat: scale_100(spec.calibration.red_sat, a),
        green_hue: scale_100(spec.calibration.green_hue, a),
        green_sat: scale_100(spec.calibration.green_sat, a),
        blue_hue: scale_100(spec.calibration.blue_hue, a),
        blue_sat: scale_100(spec.calibration.blue_sat, a),
    };
    d.effects = Effects {
        texture: scale_100(spec.effects.texture, a),
        clarity: scale_100(spec.effects.clarity, a),
        dehaze: scale_100(spec.effects.dehaze, a),
    };
    d.vignette = if spec.vignette.amount.abs() > 1e-6 {
        Vignette { amount: scale_100(spec.vignette.amount, a), ..spec.vignette }
    } else {
        Vignette::default()
    };
    d.grain = Grain { amount: (spec.grain.amount * a).clamp(0.0, 100.0), size: spec.grain.size, roughness: spec.grain.roughness, seed };
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-3
}

fn hsl_near(a: Hsl, b: Hsl) -> bool {
    near(a.hue, b.hue) && near(a.sat, b.sat) && near(a.lum, b.lum)
}

fn wheel_near(a: Wheel, b: Wheel) -> bool {
    near(a.hue, b.hue) && near(a.sat, b.sat) && near(a.lum, b.lum)
}

fn curve_near(a: &[Point], b: &[Point]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(p, q)| near(p.x, q.x) && near(p.y, q.y))
}

fn matches_style_at(d: &DevelopSettings, style: IrChromeStyle, amount: f64) -> bool {
    let mut expected = DevelopSettings::default();
    expected.light.exposure = d.light.exposure;
    expected.grain.seed = d.grain.seed;
    write_chrome_style(&mut expected, style, amount);

    near(d.light.contrast, expected.light.contrast)
        && near(d.light.highlights, expected.light.highlights)
        && near(d.light.shadows, expected.light.shadows)
        && near(d.light.whites, expected.light.whites)
        && near(d.light.blacks, expected.light.blacks)
        && near(d.color.vibrance, expected.color.vibrance)
        && near(d.color.saturation, expected.color.saturation)
        && d.mixer.bands().into_iter().zip(expected.mixer.bands()).all(|(a, b)| hsl_near(a, b))
        && near(d.calibration.shadows_tint, expected.calibration.shadows_tint)
        && near(d.calibration.red_hue, expected.calibration.red_hue)
        && near(d.calibration.red_sat, expected.calibration.red_sat)
        && near(d.calibration.green_hue, expected.calibration.green_hue)
        && near(d.calibration.green_sat, expected.calibration.green_sat)
        && near(d.calibration.blue_hue, expected.calibration.blue_hue)
        && near(d.calibration.blue_sat, expected.calibration.blue_sat)
        && near(d.effects.texture, expected.effects.texture)
        && near(d.effects.clarity, expected.effects.clarity)
        && near(d.effects.dehaze, expected.effects.dehaze)
        && near(d.vignette.amount, expected.vignette.amount)
        && near(d.grain.amount, expected.grain.amount)
        && wheel_near(d.grading.shadows, expected.grading.shadows)
        && wheel_near(d.grading.midtones, expected.grading.midtones)
        && wheel_near(d.grading.highlights, expected.grading.highlights)
        && wheel_near(d.grading.global, expected.grading.global)
        && near(d.grading.balance, expected.grading.balance)
        && near(d.curve.highlights, expected.curve.highlights)
        && near(d.curve.lights, expected.curve.lights)
        && near(d.curve.darks, expected.curve.darks)
        && near(d.curve.shadows, expected.curve.shadows)
        && curve_near(&d.curve.master, &expected.curve.master)
        && curve_near(&d.curve.red, &expected.curve.red)
        && curve_near(&d.curve.green, &expected.curve.green)
        && curve_near(&d.curve.blue, &expected.curve.blue)
}

/// Returns the active `(style, amount)` if `d` currently matches one of the [`IrChromeStyle`] presets.
pub fn active_chrome_style_with_amount(d: &DevelopSettings) -> Option<(IrChromeStyle, f64)> {
    for style in IrChromeStyle::ALL {
        let base_contrast = style_spec(style).light.contrast;
        if base_contrast.abs() <= 1e-6 {
            continue;
        }
        let est = (d.light.contrast / base_contrast).clamp(0.0, 2.0);
        if est >= 0.01 && matches_style_at(d, style, est) {
            return Some((style, est));
        }
    }
    None
}

/// Returns the active [`IrChromeStyle`] if `d` matches one at any positive amount.
pub fn active_chrome_style(d: &DevelopSettings) -> Option<IrChromeStyle> {
    active_chrome_style_with_amount(d).map(|(s, _)| s)
}

/// Returns `(style, amount, modified)` using exact preset matching first (`modified = false`),
/// then falling back to recorded [`IrStyleState`] provenance (`modified = true`) so UI/CLI know
/// when a curated style has been tweaked away from its stock sliders.
pub fn active_or_recorded_chrome_style(d: &DevelopSettings) -> Option<(IrChromeStyle, f64, bool)> {
    if let Some((style, amount)) = active_chrome_style_with_amount(d) {
        return Some((style, amount, false));
    }
    let st = d.ir_style.as_ref()?;
    if st.kind != IrStyleKind::ChromeStyle {
        return None;
    }
    let style = IrChromeStyle::from_id(&st.id)?;
    let amount = if st.amount.is_finite() { (st.amount / 100.0).clamp(0.0, 2.0) } else { 1.0 };
    Some((style, amount, true))
}

/// Applies `style` at `amount` (`1.0` = 100%, clamped to `0.0..=2.0`) with clean non-stacking and
/// toggle semantics:
/// - Applying the exact already-active `(style, amount)` toggles it off back to neutral style fields.
/// - Switching styles or changing `amount` replaces cleanly without stacking.
///
/// Returns `true` if the style is active after the call, `false` if it was cleared.
pub fn apply_chrome_style(d: &mut DevelopSettings, style: IrChromeStyle, amount: f64) -> bool {
    let a = if amount.is_finite() { amount.clamp(0.0, 2.0) } else { 1.0 };
    if a <= 1e-6 {
        clear_chrome_style(d);
        return false;
    }
    if let Some((cur, cur_a)) = active_chrome_style_with_amount(d)
        && cur == style
        && (cur_a - a).abs() <= 1e-3
    {
        clear_chrome_style(d);
        return false;
    }
    write_chrome_style(d, style, a);
    d.ir_style = Some(IrStyleState { kind: IrStyleKind::ChromeStyle, id: style.id().to_string(), amount: (a * 100.0).round() });
    true
}

/// Non-toggling preview of `(style, amount)` for UI hover previews.
pub fn preview_chrome_style(d: &DevelopSettings, style: IrChromeStyle, amount: f64) -> DevelopSettings {
    let mut s = d.clone();
    write_chrome_style(&mut s, style, amount);
    for sec in ["light", "color", "effects", "grain"] {
        if !s.section_enabled(sec) {
            s.set_section_enabled(sec, true);
        }
    }
    if s.vignette.amount.abs() > 1e-6 && !s.section_enabled("vignette") {
        s.set_section_enabled("vignette", true);
    }
    s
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
        assert!(d.curve.red.is_empty());

        // Custom user master curve is preserved when applying look with rolloff=true
        let custom_curve = vec![Point::new(0.0, 0.0), Point::new(0.5, 0.6), Point::new(1.0, 1.0)];
        d.curve.master = custom_curve.clone();
        apply_chrome_look(&mut d, IrChromeBase::Standard, IrChromeFinish::ClassicE6, true).unwrap();
        assert_eq!(d.curve.master, custom_curve);
        assert!(is_e6_red_rolloff_curve(&d.curve.red));
    }

    #[test]
    fn eighty_a_e6_and_native_coral_keep_neutrals_and_separate_foliage_distinctly() {
        let e6_m = lightcraft_color::Mat3(IrChromeBase::Cooling80AE6.spec().unwrap().rows_unit);
        let coral_m = lightcraft_color::Mat3(IrChromeBase::Cooling80ANative.spec().unwrap().rows_unit);
        // Neutral white house/roof stays exact (1, 1, 1)
        for m in [e6_m, coral_m] {
            let w = m.apply([1.0, 1.0, 1.0]);
            assert!((w[0] - 1.0).abs() < 1e-6 && (w[1] - 1.0).abs() < 1e-6 && (w[2] - 1.0).abs() < 1e-6, "{w:?}");
        }
        // Measured post-WB 80A foliage `[0.67, 0.20, 0.11]`: E-6 yields crimson (`B > G`), Native Coral yields warm coral (`G >> B`)
        let fol_e6 = e6_m.apply([0.67, 0.20, 0.11]);
        let fol_coral = coral_m.apply([0.67, 0.20, 0.11]);
        assert!(fol_e6[0] > 0.70 && fol_e6[2] > fol_e6[1] + 0.08, "80A E-6 foliage must be crimson-magenta: {fol_e6:?}");
        assert!(fol_coral[0] > 0.55 && fol_coral[1] > fol_coral[2] + 0.12, "80A Native Coral foliage must be warm coral: {fol_coral:?}");
        // Highlight roll-off compresses upper highlights (`x >= 0.50`) on both master and red curves
        for &(x, y) in E6_ROLLOFF_CURVE.iter().chain(E6_RED_ROLLOFF_CURVE.iter()) {
            if (0.50..1.0).contains(&x) {
                assert!(y < x, "roll-off curve must compress highlights at x={x}, got y={y}");
            }
        }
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

            // Near-neutral stone (C=0.008) and pale warm highlights (C=0.045, L=0.74) stay untouched
            let (_, c_neu, _) = run_lch(&ops.points, 0.55, 0.008, 35.0);
            assert!(c_neu < 0.010, "{finish:?} neutral stone shifted to C={c_neu}");
            let (_, c_warm, h_warm) = run_lch(&ops.points, 0.74, 0.045, 48.0);
            assert!(
                (c_warm - 0.045).abs() < 1e-4 && wrap_deg(h_warm as f64 - 48.0).abs() < 0.2,
                "{finish:?} pale warm highlight must not rotate to pink (got C={c_warm}, H={h_warm})"
            );

            // Saturated orange-red foliage shifts toward crimson
            let (_, _, h_fol) = run_lch(&ops.points, 0.52, 0.14, 34.0);
            assert!(wrap_deg(h_fol as f64 - 34.0) < -2.0, "{finish:?} foliage hue should rotate toward crimson, got {h_fol}");

            if finish == IrChromeFinish::PortraitSafe {
                let (_, _, h_fol_deep) = run_lch(&ops.points, 0.48, 0.16, 22.0);
                let (_, _, h_skin) = run_lch(&ops.points, 0.68, 0.065, 58.0);
                let gap = wrap_deg(h_skin as f64 - h_fol_deep as f64).abs();
                assert!(gap >= 15.0, "Portrait skin/foliage gap too small: {gap:.1} deg (skin={h_skin:.1}, fol={h_fol_deep:.1})");

                // Warm skin midtones and facial shadows (C <= 0.09, H = 32..46 deg) must stay untouched.
                for (lbl, l, c, h) in [
                    ("under-eye shadow", 0.37, 0.058, 35.5),
                    ("sunlit hand", 0.715, 0.059, 46.2),
                    ("cheek", 0.683, 0.069, 44.8),
                    ("ear shadow", 0.608, 0.066, 44.0),
                    ("rosy cheek", 0.580, 0.090, 32.0),
                ] {
                    let (_, c_out, h_out) = run_lch(&ops.points, l, c, h);
                    assert!(
                        (c_out - c).abs() < 1e-4 && wrap_deg(h_out as f64 - h as f64).abs() < 0.1,
                        "PortraitSafe must not shift {lbl} skin (L={l}, C={c}, H={h}), got C={c_out}, H={h_out}"
                    );
                }
            }
        }
    }

    #[test]
    fn neutral_anchors_match_calibrated_cameras_and_fallback_cleanly() {
        let (zf, cal_zf) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z f", IrChromeBase::Standard);
        assert!(cal_zf && (zf[0] - 0.420).abs() < 1e-6 && (zf[2] - 1.480).abs() < 1e-6);

        let (zf80, cal_80) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z f", IrChromeBase::Cooling80AE6);
        assert!(cal_80 && (zf80[0] - 0.580).abs() < 1e-6 && (zf80[2] - 1.180).abs() < 1e-6);

        let (gfx_lite, cal_lite) = neutral_anchor_for("FUJIFILM", "GFX 50S II", IrChromeBase::Lite);
        assert!(cal_lite && (gfx_lite[0] - 0.200).abs() < 1e-6 && (gfx_lite[2] - 1.050).abs() < 1e-6);

        let (gfx50r, cal_50r) = neutral_anchor_for("FUJIFILM", "GFX 50R", IrChromeBase::DeepCrimson);
        assert!(cal_50r && (gfx50r[0] - 0.440).abs() < 1e-6 && (gfx50r[2] - 0.620).abs() < 1e-6);

        let (gfx50s, cal_50s) = neutral_anchor_for("FUJIFILM", "GFX 50S", IrChromeBase::Lite);
        assert!(cal_50s && (gfx50s[0] - 0.200).abs() < 1e-6 && (gfx50s[2] - 1.050).abs() < 1e-6);

        let (z5ii, cal_z5) = neutral_anchor_for("NIKON CORPORATION", "NIKON Z 5 2", IrChromeBase::Compat);
        assert!(cal_z5 && (z5ii[0] - 0.500).abs() < 1e-6 && (z5ii[2] - 1.520).abs() < 1e-6);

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

        // Extreme raw multipliers trigger Kelvin clamping + residual_mixer while wide ir_temp/ir_tint
        // stay cleanly inside ±200 without clamping on built-in Color.
        let res_extreme = compute_chrome_neutral_wb(&info_gfx, "FUJIFILM", "GFX 50S II", IrChromeBase::Lite, Some([0.30, 1.0, 4.0])).unwrap();
        assert!(res_extreme.clamped);
        assert!(res_extreme.residual_mixer.is_some());
        assert!(res_extreme.ir_temp.abs() < lightcraft_develop::controls::IR_WB_MAX, "wide IR Temp must not clamp: {res_extreme:?}");
        assert!(res_extreme.ir_tint.abs() < lightcraft_develop::controls::IR_WB_MAX, "wide IR Tint must not clamp: {res_extreme:?}");
        assert!(res_extreme.ir_temp.abs() > 10.0 || res_extreme.ir_tint.abs() > 10.0, "expected strong IR WB shift: {res_extreme:?}");

        // Extreme sub-2000 K IR Chrome anchor neutralizes cleanly through wide IR WB without clamping
        let res_sub_2000k =
            compute_chrome_neutral_wb(&info_gfx, "NIKON CORPORATION", "NIKON Z f", IrChromeBase::DeepCrimson, Some([8.5, 1.0, 0.25])).unwrap();
        assert!(res_sub_2000k.calibrated);
        assert!(res_sub_2000k.ir_temp < -30.0 && res_sub_2000k.ir_temp > -lightcraft_develop::controls::IR_WB_MAX, "{res_sub_2000k:?}");
    }

    #[test]
    fn deep_crimson_separates_sunlit_foliage_beyond_standard_while_preserving_sky_and_neutrals() {
        let std_m = lightcraft_color::Mat3(IrChromeBase::Standard.spec().unwrap().rows_unit);
        let deep_m = lightcraft_color::Mat3(IrChromeBase::DeepCrimson.spec().unwrap().rows_unit);
        let (_, darker) = apply_srgb_matrix(IrChromeBase::DeepCrimson.spec().unwrap().rows_unit, &ChannelMixer::default()).unwrap();
        assert_eq!(darker, 0.0, "Deep Crimson must fit inside ±200% without darkening");

        let neutral = deep_m.apply([0.5, 0.5, 0.5]);
        assert!((neutral[0] - 0.5).abs() < 1e-6 && (neutral[1] - 0.5).abs() < 1e-6 && (neutral[2] - 0.5).abs() < 1e-6);

        // Sunlit orange-yellow IR Chrome foliage shifts strongly toward red-crimson (lower G/R and higher B/G) vs Standard
        let fol_std = std_m.apply([0.75, 0.35, 0.12]);
        let fol_deep = deep_m.apply([0.75, 0.35, 0.12]);
        assert!(fol_deep[0] > 0.70 && fol_deep[1] > 0.0 && fol_deep[2] > 0.0, "deep foliage channels stay positive: {fol_deep:?}");
        assert!(
            fol_deep[1] / fol_deep[0] < fol_std[1] / fol_std[0] - 0.07,
            "Deep Crimson must suppress green crosstalk in foliage: {fol_deep:?} vs {fol_std:?}"
        );
        assert!(
            fol_deep[2] / fol_deep[1] > fol_std[2] / fol_std[1] + 0.08,
            "Deep Crimson must rotate foliage toward crimson rather than flat red: {fol_deep:?} vs {fol_std:?}"
        );

        // Blue sky stays cleanly blue (`B > G > R`) without green-cyan sky washout
        let sky = deep_m.apply([0.10, 0.28, 0.70]);
        assert!(sky[2] > sky[1] + 0.30 && sky[1] > sky[0] && sky[0] > 0.0, "Deep Crimson sky must remain clean blue: {sky:?}");

        // Overcast cool-grey / near-neutral surfaces must not turn greenish (`B >= G`)
        let overcast = deep_m.apply([0.30, 0.40, 0.45]);
        assert!(overcast[2] >= overcast[1], "Deep Crimson must keep cool overcast neutral without green cast: {overcast:?}");
    }

    #[test]
    fn chrome_styles_apply_scale_toggle_and_preserve_wb_mixer_and_exposure() {
        let mut d = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        d.wb.temp = 2400.0;
        d.wb.tint = -22.0;
        d.wb.ir_temp = -45.0;
        d.wb.ir_tint = 12.0;
        d.light.exposure = 0.65;
        d.grain.seed = 42;
        apply_chrome_look(&mut d, IrChromeBase::Standard, IrChromeFinish::ClassicE6, true).unwrap();
        let user_pt = PointColor { hue: 240.0, sat_shift: 12.0, ..PointColor::default() };
        d.point_colors.push(user_pt);
        let saved_wb = d.wb;
        let saved_mixer = d.channel_mixer;
        let saved_ir_mix = d.ir_mix.clone();

        for style in IrChromeStyle::ALL {
            assert!(apply_chrome_style(&mut d, style, 1.0));
            assert_eq!(active_chrome_style(&d), Some(style));
            assert_eq!(d.wb, saved_wb);
            assert_eq!(d.channel_mixer, saved_mixer);
            assert_eq!(d.ir_mix, saved_ir_mix);
            assert_eq!(active_chrome_finish(&d), Some(IrChromeFinish::MatrixOnly), "style must clear Chrome finish to Matrix");
            assert_eq!(d.point_colors, vec![user_pt], "custom user point colors must stay intact");
            assert!((d.light.exposure - 0.65).abs() < 1e-9);
            assert_eq!(d.grain.seed, 42);
            assert!(!has_e6_rolloff(&d), "style curves must supersede E-6 roll-off curve");
        }

        // Scaling amount to 50% updates without toggling off, and detects half amount
        assert!(apply_chrome_style(&mut d, IrChromeStyle::TrueCrimson, 0.5));
        let (active, amt) = active_chrome_style_with_amount(&d).expect("active at 50%");
        assert_eq!(active, IrChromeStyle::TrueCrimson);
        assert!((amt - 0.5).abs() < 1e-3);
        assert!((d.light.contrast - 12.5).abs() < 1e-6);

        // Re-applying exact active (style, amount) toggles style off while keeping base look & exposure
        assert!(!apply_chrome_style(&mut d, IrChromeStyle::TrueCrimson, 0.5));
        assert_eq!(active_chrome_style(&d), None);
        assert_eq!(d.light.contrast, 0.0);
        assert!((d.light.exposure - 0.65).abs() < 1e-9);
        assert_eq!(d.grain.seed, 42);
        assert_eq!(d.wb, saved_wb);
        assert_eq!(d.channel_mixer, saved_mixer);
    }

    #[test]
    fn legacy_chrome_finish_points_refresh_and_clear_without_stacking() {
        let mut d = DevelopSettings { channel_mixer: picked_base(), ..DevelopSettings::default() };
        apply_chrome_look(&mut d, IrChromeBase::Lite, IrChromeFinish::MatrixOnly, false).unwrap();
        let user_pt = PointColor { hue: 210.0, sat_shift: 10.0, ..PointColor::default() };
        d.point_colors.push(LEGACY_CHROME_POINTS[0]);
        d.point_colors.push(user_pt);

        // Re-selecting Classic E-6 replaces the legacy point cleanly without stacking
        apply_chrome_look(&mut d, IrChromeBase::Lite, IrChromeFinish::ClassicE6, false).unwrap();
        assert_eq!(d.point_colors.len(), 2);
        assert_eq!(d.point_colors[0], user_pt);
        assert_eq!(d.point_colors[1], CLASSIC_E6_PTS[0]);
        assert_eq!(active_chrome_finish(&d), Some(IrChromeFinish::ClassicE6));

        // Applying a Look Preset on a legacy point strips it cleanly while keeping user points
        d.point_colors = vec![LEGACY_CHROME_POINTS[1], user_pt];
        assert!(apply_chrome_style(&mut d, IrChromeStyle::TrueCrimson, 1.0));
        assert_eq!(d.point_colors, vec![user_pt]);
    }
}
