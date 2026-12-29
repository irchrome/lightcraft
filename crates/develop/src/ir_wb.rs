//! Fork (irchrome/lightcraft): wide-range infrared white-balance log-gain curve and
//! `sinh` UI track remap shared between `lightcraft-develop`, `lightcraft-pipeline`, and UI sliders.

/// Maximum absolute shift for the wide-range infrared white-balance sliders (`wb.irTemp`, `wb.irTint`).
pub const IR_WB_MAX: f64 = 200.0;

// Quadratic-in-magnitude log-gain curve: fine control near 0 (~1% per unit),
// symmetric wide IR reach at ±200 (R/B up to e^9 ≈ 8100×, G/√(RB) up to e^6.5 ≈ 665×).
pub const IR_ALPHA_C1: f64 = 1.0;
pub const IR_ALPHA_C2: f64 = 3.5;
pub const IR_BETA_C1: f64 = 1.0;
pub const IR_BETA_C2: f64 = 5.5;

/// `sinh(k) / k == IR_ALPHA_C1 + IR_ALPHA_C2` (4.5), decrowding the creative middle of `wb.irTemp`
/// while preserving linear centre slope and exact `±IR_WB_MAX` endpoints.
const IR_TEMP_SINH_K: f64 = 3.4311740786480627;
/// `sinh(k) / k == IR_BETA_C1 + IR_BETA_C2` (6.5), decrowding the creative middle of `wb.irTint`
/// while preserving linear centre slope and exact `±IR_WB_MAX` endpoints.
const IR_TINT_SINH_K: f64 = 3.9353245808798833;

/// Map a signed `wb.irTemp` or `wb.irTint` slider value (`-200..+200`) to its signed log-gain coordinate.
pub fn ir_slider_to_log(val: f64, c1: f64, c2: f64) -> f64 {
    let s = (val / IR_WB_MAX).clamp(-1.0, 1.0);
    let a = s.abs();
    (c1 * a + c2 * a * a).copysign(s)
}

/// Inverse of [`ir_slider_to_log`]: signed log-gain coordinate back to `-200..+200`.
pub fn ir_log_to_slider(y: f64, c1: f64, c2: f64) -> f64 {
    if !y.is_finite() {
        return 0.0;
    }
    let ay = y.abs();
    let s = ((-c1 + (c1 * c1 + 4.0 * c2 * ay).sqrt()) / (2.0 * c2)).min(1.0);
    (s * IR_WB_MAX).copysign(y)
}

fn track_params(id: &str) -> Option<(f64, f64, f64)> {
    match id {
        "wb.irTemp" => Some((IR_ALPHA_C1, IR_ALPHA_C2, IR_TEMP_SINH_K)),
        "wb.irTint" => Some((IR_BETA_C1, IR_BETA_C2, IR_TINT_SINH_K)),
        _ => None,
    }
}

/// Map a clamped `wb.irTemp`/`wb.irTint` value (`-200..+200`) to track position `0..=1`
/// via the `sinh` decrowding scale, or `None` for any other control id.
pub fn track_position(id: &str, value: f64) -> Option<f64> {
    let (c1, c2, k) = track_params(id)?;
    let y = ir_slider_to_log(value, c1, c2);
    let u = ((k * y.abs()).asinh() / k).min(1.0).copysign(y);
    Some((0.5 + 0.5 * u).clamp(0.0, 1.0))
}

/// Inverse of [`track_position`]: map track position `p` (`0..=1`) back to `-200..+200`,
/// or `None` for any other control id.
pub fn track_value_at(id: &str, position: f64) -> Option<f64> {
    let (c1, c2, k) = track_params(id)?;
    let u = (2.0 * position.clamp(0.0, 1.0) - 1.0).clamp(-1.0, 1.0);
    let y = ((k * u.abs()).sinh() / k).copysign(u);
    Some(ir_log_to_slider(y, c1, c2).clamp(-IR_WB_MAX, IR_WB_MAX))
}

/// Which wide-range IR white-balance axis is being trimmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrWbAxis {
    Temp,
    Tint,
}

impl IrWbAxis {
    const fn params(self) -> (f64, f64, f64) {
        match self {
            IrWbAxis::Temp => (IR_ALPHA_C1, IR_ALPHA_C2, IR_ALPHA_C1 + IR_ALPHA_C2),
            IrWbAxis::Tint => (IR_BETA_C1, IR_BETA_C2, IR_BETA_C1 + IR_BETA_C2),
        }
    }
}

/// Fine-trim and full-range scale presets for wide-range IR white balance (`IR-08`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrWbScalePreset {
    Full,
    FalseColorFine,
    SuperBlueFine,
    AerochromeFine,
    AerochromeUltraFine,
}

impl IrWbScalePreset {
    pub const fn window_temp(self) -> f64 {
        match self {
            IrWbScalePreset::Full => IR_WB_MAX,
            IrWbScalePreset::FalseColorFine => 40.0,
            IrWbScalePreset::SuperBlueFine => 20.0,
            IrWbScalePreset::AerochromeFine => 10.0,
            IrWbScalePreset::AerochromeUltraFine => 5.0,
        }
    }

    pub const fn window_tint(self) -> f64 {
        match self {
            IrWbScalePreset::Full => IR_WB_MAX,
            IrWbScalePreset::FalseColorFine => 20.0,
            IrWbScalePreset::SuperBlueFine => 10.0,
            IrWbScalePreset::AerochromeFine => 5.0,
            IrWbScalePreset::AerochromeUltraFine => 2.5,
        }
    }

    pub const fn step(self) -> f64 {
        match self {
            IrWbScalePreset::Full => 0.5,
            IrWbScalePreset::FalseColorFine => 0.2,
            IrWbScalePreset::SuperBlueFine | IrWbScalePreset::AerochromeFine | IrWbScalePreset::AerochromeUltraFine => 0.1,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            IrWbScalePreset::Full => "Full ±200",
            IrWbScalePreset::FalseColorFine => "Fine ±40/±20",
            IrWbScalePreset::SuperBlueFine => "Fine ±20/±10",
            IrWbScalePreset::AerochromeFine => "Fine ±10/±5",
            IrWbScalePreset::AerochromeUltraFine => "Fine ±5/±2.5",
        }
    }
}

/// Convert the difference between `anchor` and `current` (`-200..+200`) into uniform log-gain
/// fine units normalized to the linear center slope (`c1 / IR_WB_MAX`).
pub fn fine_offset_from_slider(anchor: f64, current: f64, axis: IrWbAxis) -> f64 {
    if !anchor.is_finite() || !current.is_finite() {
        return 0.0;
    }
    let a = anchor.clamp(-IR_WB_MAX, IR_WB_MAX);
    let c = current.clamp(-IR_WB_MAX, IR_WB_MAX);
    if (c - a).abs() <= 1e-12 {
        return 0.0;
    }
    let (c1, c2, _) = axis.params();
    let unit_log = c1 / IR_WB_MAX;
    (ir_slider_to_log(c, c1, c2) - ir_slider_to_log(a, c1, c2)) / unit_log
}

/// Apply a uniform log-gain `offset` on top of `anchor` (`-200..+200`), clamping cleanly at
/// `±IR_WB_MAX`. A zero (or non-finite) offset returns `anchor` bit-exactly so saved edits and
/// rendered pixels stay strictly unchanged (`OKLab ΔE = 0.0000`).
pub fn apply_fine_offset_to_slider(anchor: f64, offset: f64, axis: IrWbAxis) -> f64 {
    let a = if anchor.is_finite() { anchor.clamp(-IR_WB_MAX, IR_WB_MAX) } else { 0.0 };
    if !offset.is_finite() || offset.abs() <= 1e-12 {
        return a;
    }
    let (c1, c2, y_max) = axis.params();
    let unit_log = c1 / IR_WB_MAX;
    let y = (ir_slider_to_log(a, c1, c2) + offset * unit_log).clamp(-y_max, y_max);
    ir_log_to_slider(y, c1, c2).clamp(-IR_WB_MAX, IR_WB_MAX)
}

/// Return the reachable fine-offset range `(avail_min, avail_max)` inside `[-window, +window]`
/// before hitting the engine's `±200` limit from `anchor`.
pub fn available_fine_range(anchor: f64, window: f64, axis: IrWbAxis) -> (f64, f64) {
    let a = if anchor.is_finite() { anchor.clamp(-IR_WB_MAX, IR_WB_MAX) } else { 0.0 };
    let w = if window.is_finite() { window.abs() } else { 0.0 };
    let (c1, c2, y_max) = axis.params();
    let unit_log = c1 / IR_WB_MAX;
    let y_a = ir_slider_to_log(a, c1, c2);
    let lo = ((-y_max - y_a) / unit_log).max(-w).min(0.0);
    let hi = ((y_max - y_a) / unit_log).min(w).max(0.0);
    (lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_offset_is_bit_exact_and_roundtrips_at_steep_anchors() {
        for axis in [IrWbAxis::Temp, IrWbAxis::Tint] {
            for anchor in [-200.0, -195.0, -140.0, -35.25, 0.0, 42.5, 196.0, 200.0] {
                let untouched = apply_fine_offset_to_slider(anchor, 0.0, axis);
                assert_eq!(untouched.to_bits(), anchor.to_bits(), "{axis:?} anchor={anchor}");
                assert_eq!(fine_offset_from_slider(anchor, anchor, axis), 0.0);
            }
            // Equal fine offsets yield equal log-gain delta regardless of anchor slope.
            let (c1, c2, _) = axis.params();
            let d0 = ir_slider_to_log(apply_fine_offset_to_slider(0.0, 5.0, axis), c1, c2) - ir_slider_to_log(0.0, c1, c2);
            let d1 = ir_slider_to_log(apply_fine_offset_to_slider(-140.0, 5.0, axis), c1, c2) - ir_slider_to_log(-140.0, c1, c2);
            assert!((d0 - d1).abs() < 1e-12, "{axis:?}: d0={d0} d1={d1}");

            let moved = apply_fine_offset_to_slider(-80.0, -7.5, axis);
            let back = fine_offset_from_slider(-80.0, moved, axis);
            assert!((back - (-7.5)).abs() < 1e-9, "{axis:?}: back={back}");
        }
    }

    #[test]
    fn available_range_reports_headroom_at_edges_without_clipping_anchor() {
        let (lo_hi, hi_hi) = available_fine_range(199.5, 10.0, IrWbAxis::Temp);
        assert!((lo_hi - (-10.0)).abs() < 1e-9, "lo={lo_hi}");
        assert!(hi_hi > 0.0 && hi_hi < 10.0, "hi should show clamped headroom near +200: {hi_hi}");

        let (lo_max, hi_max) = available_fine_range(200.0, 10.0, IrWbAxis::Tint);
        assert!((lo_max - (-10.0)).abs() < 1e-9);
        assert!(hi_max.abs() < 1e-9);

        let (lo_neg, hi_neg) = available_fine_range(-200.0, 5.0, IrWbAxis::Temp);
        assert!(lo_neg.abs() < 1e-9);
        assert!((hi_neg - 5.0).abs() < 1e-9);
        // Existing extreme edit -195 is untouched when offset is 0.
        assert_eq!(apply_fine_offset_to_slider(-195.0, 0.0, IrWbAxis::Temp), -195.0);
    }
}
