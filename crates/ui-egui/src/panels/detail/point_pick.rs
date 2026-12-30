//! The pickers that choose one point on the photo (the White Balance selector, the Channel Mixer's
//! Neutral pick, Point Color's sampler, Convert Negative's Film Base and Gray Point selectors). A click on the photo and the keyboard cursor
//! ([`cursor`]) both end in [`pick_at`], so the lens and perspective mapping and each picker's
//! follow-up are the same for both.
//!
//! The cursor is a stand-in on the canvas (`canvas_keys`) while a picker is armed: Tab reaches it,
//! the arrows move it from the photo's center (Shift: further), Return picks at it, and Escape
//! puts the picker away as before. Focus is not moved when the picker is armed, as no other
//! stand-in takes it when its tool opens; the user Tabs to the cursor. Once the picker ends, by a
//! pick or by Escape, focus goes back to the button that armed it ([`restore_focus`]). The White
//! Balance Selector with Close after a pick off stays armed after a pick, its cursor where it was.

use super::{CanvasMap, LightcraftApp, Point, Pos2, Rect, json, pos2, vec2};

/// A point picker: the tool's name (`LightcraftApp::ui.tool`), the automation name of the button
/// that arms it (`icon:<button>`), and what a screen reader calls its cursor (English key).
struct Picker {
    tool: &'static str,
    button: &'static str,
    cursor: &'static str,
}

/// The point pickers. A new picker is a row here and an arm in [`pick_at`].
const POINT_PICKERS: &[Picker] = &[
    Picker { tool: "wbPicker", button: "wbPicker", cursor: "White Balance selector point" },
    Picker { tool: "mixerPicker", button: "mixerPicker", cursor: "Channel Mixer neutral pick point" },
    Picker { tool: "pointColor", button: "pointColorPicker", cursor: "Point Color sample point" },
    Picker { tool: "negBase", button: "negBase", cursor: "Film Base selector point" },
    Picker { tool: "negGray", button: "negGray", cursor: "Gray Point selector point" },
];

fn picker(tool: &str) -> Option<&'static Picker> {
    POINT_PICKERS.iter().find(|p| p.tool == tool)
}

/// Whether `tool` is a point picker that [`pick_at`] and [`cursor`] serve.
pub(super) fn is_picker(tool: &str) -> bool {
    picker(tool).is_some()
}

/// The stand-in's key on the canvas (`canvas_keys::id`).
const CURSOR_KEY: &str = "pick";

/// The cursor's place (normalized on the displayed frame) with the tool it belongs to, so a
/// picker armed after another starts at the center again.
fn place_key() -> egui::Id {
    egui::Id::unique("lc-point-pick-place")
}

/// The tool whose cursor held the keyboard focus in the last pass.
fn focused_key() -> egui::Id {
    egui::Id::unique("lc-point-pick-focused")
}

/// The keyboard cursor of the armed picker: one stand-in on the photo, announced as the picker's
/// "... point" with its position. Return picks at it through [`pick_at`]. `visible` is the part
/// of the displayed photo that shows on the canvas: the cursor stays inside it.
pub(super) fn cursor(app: &mut LightcraftApp, ui: &mut egui::Ui, map: &CanvasMap, visible: Rect) {
    let Some(p) = picker(&app.ui.tool) else { return };
    let (tool, key) = (p.tool, place_key());
    // the displayed photo's rectangle; the place is a fraction of it, so crop and flips are
    // already in it and `pick_at` maps the screen point back through them
    let shown = map.rect;
    if !(shown.is_positive() && visible.is_positive()) {
        return;
    }
    let frac = |q: Pos2| ((q.x - shown.left()) / shown.width(), (q.y - shown.top()) / shown.height());
    let (lo, hi) = (frac(visible.min), frac(visible.max));
    let (lo, hi) = ((lo.0 as f64, lo.1 as f64), (hi.0 as f64, hi.1 as f64));
    let (x, y) = match ui.data(|d| d.get_temp::<(String, f64, f64)>(key)) {
        Some((t, x, y)) if t == tool => (x, y),
        // the photo's center, or the visible part's when the zoom has moved the center out of view
        _ => {
            let c = frac(visible.center());
            if visible.contains(shown.center()) { (0.5, 0.5) } else { (c.0 as f64, c.1 as f64) }
        }
    };
    let (x, y) = (x.clamp(lo.0, hi.0), y.clamp(lo.1, hi.1));
    let screen = |x: f64, y: f64| pos2(shown.left() + x as f32 * shown.width(), shown.top() + y as f32 * shown.height());
    // read the keys first: the stand-in (accessible value, ring) and the crosshair show the moved place
    let keys = crate::canvas_keys::read_keys(ui, CURSOR_KEY);
    let (x, y) = match keys.delta {
        Some((dx, dy)) => ((x + dx).clamp(lo.0, hi.0), (y + dy).clamp(lo.1, hi.1)),
        None => (x, y),
    };
    // after the move, so a move and Return in one frame pick where the cursor ends up
    let at = screen(x, y);
    crate::canvas_keys::show(ui, CURSOR_KEY, crate::i18n::tr(p.cursor), crate::canvas_keys::position_text(x, y), at);
    ui.data_mut(|d| d.insert_temp(key, (tool.to_string(), x, y)));
    if ui.memory(|m| m.has_focus(crate::canvas_keys::id(CURSOR_KEY))) {
        // the arrows move the cursor: egui must not also take an unshifted arrow to move the
        // focus to the nearest widget in that direction
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                crate::canvas_keys::id(CURSOR_KEY),
                egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false },
            );
        });
        // a crosshair through the ring `canvas_keys::handle` paints, so the point shows exactly
        let stroke = egui::Stroke::new(1.5, crate::theme::Tokens::get(ui.ctx()).accent);
        for d in [vec2(16.0, 0.0), vec2(0.0, 16.0)] {
            ui.painter().line_segment([at - d, at + d], stroke);
        }
        ui.data_mut(|d| d.insert_temp(focused_key(), tool.to_string()));
    } else {
        ui.data_mut(|d| d.remove_temp::<String>(focused_key()));
    }
    if keys.activated {
        pick_at(app, ui, map, at);
    }
}

/// Where the armed picker's keyboard cursor is while it has the focus: on screen, and as the
/// fraction of the displayed photo.
pub(super) fn focused_point(ui: &egui::Ui, map: &CanvasMap) -> Option<(Pos2, (f64, f64))> {
    if !ui.memory(|m| m.has_focus(crate::canvas_keys::id(CURSOR_KEY))) {
        return None;
    }
    let (_, x, y) = ui.data(|d| d.get_temp::<(String, f64, f64)>(place_key()))?;
    let shown = map.rect;
    Some((pos2(shown.left() + x as f32 * shown.width(), shown.top() + y as f32 * shown.height()), (x, y)))
}

/// The photo's interaction ran for something other than a picker: forget the cursor's focus, so a
/// picker that ended under another tool's overlay (Crop opened by R) does not move the focus when
/// the Edit panel comes back.
pub(super) fn forget_focus(ui: &egui::Ui) {
    ui.data_mut(|d| d.remove_temp::<(String, f64, f64)>(place_key()));
    ui.data_mut(|d| d.remove_temp::<String>(focused_key()));
}

/// After the picker whose cursor had the focus has ended (a pick, or Escape), focus goes back to
/// the button that armed it, where a keyboard user can go on. Called each pass while no picker
/// is armed.
pub(super) fn restore_focus(app: &LightcraftApp, ui: &egui::Ui) {
    // an unarmed picker's next session starts at the center again
    ui.data_mut(|d| d.remove_temp::<(String, f64, f64)>(place_key()));
    // the button may be laid out again by the pick itself (a Clear button appears beside the
    // Film Base row), which gives it another id: the request is made again for a few passes, with
    // the id the button has by then, until the focus is on it
    const TRIES: u8 = 3;
    let (tool, left) = match ui.data_mut(|d| d.remove_temp::<String>(focused_key())) {
        Some(tool) => (tool, TRIES),
        None => match ui.data_mut(|d| d.get_temp::<(String, u8)>(retry_key())) {
            Some((tool, left)) if left > 0 => (tool, left),
            _ => return,
        },
    };
    ui.data_mut(|d| d.remove_temp::<(String, u8)>(retry_key()));
    let focused = ui.memory(|m| m.focused());
    if focused.is_some_and(|f| f != crate::canvas_keys::id(CURSOR_KEY)) {
        return;
    }
    let button = picker(&tool).and_then(|p| crate::control::widget_hit(app, &format!("icon:{}", p.button)));
    let Some(hit) = button else { return };
    if focused == Some(hit.id) {
        return;
    }
    // Return or Space still held from the pick: its key repeats would press the button and arm the
    // picker again, so the focus waits for the release
    if ui.input(|i| i.key_down(egui::Key::Enter) || i.key_down(egui::Key::Space)) {
        ui.data_mut(|d| d.insert_temp(retry_key(), (tool, left)));
        return;
    }
    crate::text_field::focus_id(ui.ctx(), hit.id);
    ui.data_mut(|d| d.insert_temp(retry_key(), (tool, left - 1)));
}

/// The picker whose button the focus is still being returned to, with the passes left to try.
fn retry_key() -> egui::Id {
    egui::Id::unique("lc-point-pick-retry")
}

/// Minimum drag distance (points) before the UV WB eyedropper switches from point pick to marquee.
const UV_WB_MARQUEE_MIN_PX: f32 = 5.0;

fn uv_wb_area_press() -> egui::Id {
    egui::Id::unique("lc-uv-wb-area-press")
}

/// Forget a pending UV WB marquee press so a later release does not sample a stale rectangle.
pub(crate) fn forget_uv_wb_area_press(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<(lightcraft_catalog::PhotoId, Pos2)>(uv_wb_area_press()));
}

/// UV edition WB eyedropper interaction: click picks a point/square, drag draws a marquee rectangle
/// over PTFE or neutral grey and calls `develop.uvWbPick {x0, y0, x1, y1, safeHighlights}`.
/// Returns `true` while a marquee drag is active so the pixel loupe stays out of the way.
pub(super) fn uv_wb_pick(app: &mut LightcraftApp, ui: &egui::Ui, resp: &egui::Response, map: &CanvasMap, clip: Rect) -> bool {
    let Some(photo) = app.session.active() else { return false };
    if let Some(super::Gesture::UvWbArea { photo: of, .. }) = app.gesture
        && (of != photo || !(ui.input(|i| i.pointer.primary_down()) || resp.drag_stopped()))
    {
        app.gesture = None;
        forget_uv_wb_area_press(ui.ctx());
    }

    let released = ui.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => Some(*pos),
            _ => None,
        })
    });
    let ended: Option<(lightcraft_catalog::PhotoId, Pos2)> = released.and_then(|_| ui.data(|d| d.get_temp(uv_wb_area_press())));
    if released.is_some() {
        forget_uv_wb_area_press(ui.ctx());
    }

    let same_frame_press = ui.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => Some(*pos),
            _ => None,
        })
    });
    if ui.input(|i| i.pointer.primary_pressed()) {
        let at = same_frame_press.or_else(|| ui.input(|i| i.pointer.press_origin())).filter(|q| {
            clip.contains(*q)
                && (resp.is_pointer_button_down_on()
                    || ui.ctx().widgets_at(ui.ctx().viewport_id(), *q).is_some_and(|(_, _, drag)| drag == Some(resp.id)))
        });
        ui.data_mut(|d| match at {
            Some(q) => {
                d.insert_temp(uv_wb_area_press(), (photo, q));
            }
            None => {
                d.remove::<(lightcraft_catalog::PhotoId, Pos2)>(uv_wb_area_press());
            }
        });
    }

    // Check active marquee drag or start one once pointer moves past the point-pick threshold.
    let pending = ui.data(|d| d.get_temp::<(lightcraft_catalog::PhotoId, Pos2)>(uv_wb_area_press())).filter(|(of, _)| *of == photo);
    if (resp.drag_started_by(egui::PointerButton::Primary) || ui.input(|i| i.pointer.primary_down()))
        && let Some((_, start)) = pending
        && let Some(cur) = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()))
        && start.distance(cur) >= UV_WB_MARQUEE_MIN_PX
    {
        app.gesture = Some(super::Gesture::UvWbArea { photo, start });
    }

    if let Some(super::Gesture::UvWbArea { start, .. }) = app.gesture {
        if let Some(end) = released {
            app.gesture = None;
            if start.distance(end) >= UV_WB_MARQUEE_MIN_PX {
                dispatch_uv_wb_marquee(app, ui, map, clip.clamp(start), clip.clamp(end));
            } else {
                pick_at(app, ui, map, end);
            }
            return false;
        }
        if let Some(cur) = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())) {
            let t = crate::theme::Tokens::get(ui.ctx());
            let p = ui.painter_at(clip);
            let area = Rect::from_two_pos(clip.clamp(start), clip.clamp(cur));
            p.rect_filled(area, 0.0, t.accent.gamma_multiply(0.16));
            p.rect_stroke(area, 0.0, egui::Stroke::new(3.0, t.shade(165)), egui::StrokeKind::Middle);
            p.rect_stroke(area, 0.0, egui::Stroke::new(1.5, t.photo_mark), egui::StrokeKind::Middle);
            return true;
        }
    } else if let Some(end) = released {
        let start = ended.filter(|(of, _)| *of == photo).map(|(_, s)| s).or_else(|| same_frame_press.filter(|s| clip.contains(*s)));
        if let Some(start) = start {
            if start.distance(end) >= UV_WB_MARQUEE_MIN_PX {
                dispatch_uv_wb_marquee(app, ui, map, clip.clamp(start), clip.clamp(end));
            } else {
                pick_at(app, ui, map, end);
            }
            return false;
        }
    }

    if resp.clicked()
        && let Some(q) = released.or_else(|| resp.interact_pointer_pos())
    {
        pick_at(app, ui, map, q);
    }
    false
}

fn dispatch_uv_wb_marquee(app: &mut LightcraftApp, ui: &egui::Ui, map: &CanvasMap, a: Pos2, b: Pos2) {
    let rect = Rect::from_two_pos(a, b);
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].map(|c| map.photo_point(c));
    let x0 = corners.iter().map(|p| p.x).fold(1.0_f64, f64::min).clamp(0.0, 1.0);
    let y0 = corners.iter().map(|p| p.y).fold(1.0_f64, f64::min).clamp(0.0, 1.0);
    let x1 = corners.iter().map(|p| p.x).fold(0.0_f64, f64::max).clamp(0.0, 1.0);
    let y1 = corners.iter().map(|p| p.y).fold(0.0_f64, f64::max).clamp(0.0, 1.0);
    let safe_highlights = app
        .session
        .active()
        .and_then(|id| app.session.develop_of(id))
        .is_none_or(|d| if d.wb.ir_temp != 0.0 || d.wb.ir_tint != 0.0 { d.wb.uv_safe_highlights } else { true });
    match app.run("develop.uvWbPick", json!({"x0": x0, "y0": y0, "x1": x1, "y1": y1, "safeHighlights": safe_highlights})) {
        Ok(v) => {
            if let Some(w) = v.get("warning").and_then(serde_json::Value::as_str) {
                app.toast_for(ui.ctx(), crate::i18n::tr(w), crate::ERROR_TOAST_SECONDS);
            }
        }
        Err(e) => app.toast_error(ui.ctx(), e),
    }
    if app.ui.settings.wb_close_after_pick {
        app.ui.tool.clear();
    }
}

/// Pick at the screen point `q` of the photo, as a click there does, and end the tool unless the
/// picker is to stay armed: for another try, or the White Balance Selector with Close after a pick off.
pub(super) fn pick_at(app: &mut LightcraftApp, ui: &egui::Ui, map: &CanvasMap, q: Pos2) {
    match app.ui.tool.as_str() {
        "wbPicker" => {
            // the selector samples the photo's own pixels, so the point clicked goes back through
            // lens and perspective correction to the pixel shown under the pointer
            let n = map.photo_point(q);
            let size = app.ui.settings.wb_sample_size();
            let wb_cmd = if crate::ir_fork::is_uv_edition() { "develop.uvWbPick" } else { "develop.wbPick" };
            match app.run(wb_cmd, json!({"x": n.x, "y": n.y, "size": size})) {
                Ok(v) => {
                    if let Some(w) = v.get("warning").and_then(serde_json::Value::as_str) {
                        app.toast_for(ui.ctx(), crate::i18n::tr(w), crate::ERROR_TOAST_SECONDS);
                    }
                }
                Err(e) => app.toast_error(ui.ctx(), e),
            }
            if app.ui.settings.wb_close_after_pick {
                app.ui.tool.clear();
            }
        }
        "mixerPicker" => mixer_pick(app, ui, map.photo_point(q)),
        "pointColor" => {
            let n = map.norm(q);
            match app.run("pointColor.pick", json!({"x": n.x, "y": n.y})) {
                Ok(r) => app.ui.point_color = r["index"].as_u64().unwrap_or(0) as usize,
                Err(e) => app.toast_error(ui.ctx(), e),
            }
            app.ui.tool.clear();
        }
        tool @ ("negBase" | "negGray") => {
            // (a point of the scan itself, before a lens or perspective warp moved it)
            let n = map.for_mask(true).norm(q);
            let target = if tool == "negBase" { "base" } else { "gray" };
            if let Err(e) = app.run("develop.negativePick", json!({"x": n.x, "y": n.y, "target": target})) {
                app.toast_error(ui.ctx(), e);
            }
            app.ui.tool.clear();
        }
        _ => {}
    }
}

/// The Channel Mixer's Neutral pick at the photo's own point `n` (before lens and perspective
/// correction, where the pick samples pixels).
fn mixer_pick(app: &mut LightcraftApp, ui: &egui::Ui, n: Point) {
    // a spot the maths refuses (too dark, too saturated) says why; a mixer scaled down to
    // fit the sliders left the photo darker, and says by how much (Exposure is the
    // photographer's: the picker never changes it)
    let mut pick_again = false;
    match app.run_typed("develop.mixerNeutralPick", json!({"x": n.x, "y": n.y})) {
        Ok(r) => {
            let darker = r["darker"].as_f64().unwrap_or(0.0);
            if let Some(w) = r.get("warning").and_then(serde_json::Value::as_str) {
                app.toast(ui.ctx(), crate::i18n::tr(w));
            } else if darker >= 0.05 {
                app.toast(ui.ctx(), crate::i18n::tr_format!("Darker by {ev:.1} EV to fit the mix in range: raise Exposure if needed", ev = darker));
            }
        }
        Err(e) => {
            // the maths' refusals (bad parameters) show the picker's advice — a mixer no
            // spot can fix its own, spot-dependent one the plain advice; anything else (a
            // source that could not be loaded) says its own message
            if e.kind == lightcraft_engine::ErrorKind::BadParams {
                if e.message.contains(lightcraft_engine::pipeline::colorops::MIXER_IMPOSSIBLE_ERROR) {
                    app.toast_error(
                        ui.ctx(),
                        crate::i18n::tr(
                            "The Channel Mixer's current mix can't be made neutral at any spot: change or reset the mixer, then pick again",
                        ),
                    );
                } else {
                    app.toast_error(ui.ctx(), crate::i18n::tr("This spot can't be made neutral: pick a brighter, less saturated area"));
                    // the advice is to pick another spot: the eyedropper stays armed for it
                    pick_again = true;
                }
            } else {
                app.toast_error(ui.ctx(), e.message);
            }
        }
    }
    if !pick_again {
        app.ui.tool.clear();
    }
}
