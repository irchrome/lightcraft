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
