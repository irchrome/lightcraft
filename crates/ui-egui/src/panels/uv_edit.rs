//! Fork (`edition: "uv"`): dedicated Ultraviolet photography sections inside the `Edit` panel:
//! - `UV-REFLECTED`: Exposure-safe PTFE WB, Fine Trim + dual reset (`IR-08`), Temporary B&W Tone
//!   Check, UV palettes (`Standard PTFE`, `R↔B (BGR)`, `Soft BGR`, `UV Mono Red/Green/Luma`),
//!   and UV haze/tone controls.
//! - `UV-BG / BEE`: Single-shot `UV+Blue+Green` (`UG5 / U-330 / ZWB3 + S8612 / TSN575`) workflow
//!   with 1-click toggle between `-120°` LMS Wavelength Order (with `Preserve Luminance`) and No-Swap.
//! - `UV-FLUORESCENCE`: UVIVF / UVIIRF emission WB presets (without PTFE), active ACES gamut
//!   compression for narrowband neon colours, and quick spot/lint healing.

use egui::{CornerRadius, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_develop::DevelopSettings;
use lightcraft_pipeline::uv_mix::{UvPalette, active_uv_palette, apply_uv_palette};
use serde_json::json;

use super::edit::{control, sub_title};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{HitArea, HitAreaOutput, divider, icon_button, one_line, register, text_button};
use crate::{HoverPreview, LightcraftApp};

fn uv_section_tip(id: &str) -> &'static str {
    match id {
        "uvReflected" => {
            "Reflected UV (320–400 nm): PTFE white balance that keeps clouds intact, Temporary B&W tone check, UV colour swaps, and UV haze removal (⌥-click for Solo Mode)"
        }
        "uvBgBee" => {
            "Single-shot UV+Blue+Green (UG5 / U-330 / ZWB3 + S8612 / TSN575): Bee/Bug -120° LMS wavelength rotation with luminance protection (⌥-click for Solo Mode)"
        }
        "uvFluorescence" => {
            "UV-induced visible fluorescence (UVIVF): emission white balance presets without PTFE, ACES neon gamut protection, and dust/lint cleanup (⌥-click for Solo Mode)"
        }
        "uvCalibration" => {
            "Pre-demosaic linear RAW calibration: diffused PTFE flat-fielding (removes dichroic green corners), PDAF horizontal line suppression, and Dark/Ambient/IR frame subtraction (⌥-click for Solo Mode)"
        }
        _ => "Click to expand or collapse section (⌥-click for Solo Mode)",
    }
}

fn uv_section_header(ui: &mut egui::Ui, id: &str, title: &str, open: bool) -> HitAreaOutput {
    let title = crate::i18n::tr(title);
    let t = Tokens::get(ui.ctx());
    let font = Tokens::role(ui, craft::theme::TypeRole::BodyStrong);
    let w = ui.available_width();
    let h = if open { 34.0 } else { 24.0 };
    let (_, r) = ui.allocate_space(vec2(w, h));
    let resp = HitArea::new(title.to_string(), ui.scope_id().with(("uvSection", id))).widget(format!("section:{id}")).expanded(open).show_at(ui, r);
    let p = ui.painter();
    if ui.rect_contains_pointer(r) {
        p.rect_filled(r, 0.0, t.chrome.gamma_multiply(1.06));
    }
    let chev = egui::Rect::from_center_size(pos2(r.left() + 30.0, r.center().y), vec2(14.0, 14.0));
    crate::icons::paint(p, chev, if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.text_label);
    p.text(pos2(r.left() + 44.0, r.center().y), egui::Align2::LEFT_CENTER, title, font, if open { t.text } else { t.text_label });
    if !open {
        p.line_segment([pos2(r.left() + 16.0, r.bottom() - 0.5), pos2(r.right() - 16.0, r.bottom() - 0.5)], Stroke::new(1.0, t.divider));
    }
    resp.face_under_ring();
    resp
}

fn uv_section(app: &mut LightcraftApp, ui: &mut egui::Ui, id: &str, title: &str, body: impl FnOnce(&mut LightcraftApp, &mut egui::Ui)) {
    let open = app.ui.section_open(id);
    let resp = uv_section_header(ui, id, title, open);
    let resp = resp.on_hover_text(crate::i18n::tr(uv_section_tip(id)));
    if resp.clicked() {
        let solo = ui.input(|i| i.modifiers.alt);
        if let Err(e) = app.run(&format!("section.{id}"), json!({"solo": solo})) {
            app.toast(ui.ctx(), e);
        }
    }
    super::edit::solo_context_menu(app, ui, &resp, id, title);
    if open {
        ui.push_id(("uvSectionBody", id), |ui| body(app, ui));
        divider(ui);
    }
}

fn uv_wb_block(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, prefix: &str, wb_tip: &str) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let wb_active = app.ui.tool == "wbPicker";
            if icon_button(ui, &format!("{prefix}WbPicker"), Icon::Picker, vec2(28.0, 28.0), wb_active, true, wb_tip).clicked() {
                if wb_active {
                    app.ui.tool.clear();
                } else if let Err(e) = app.run("tool.wbPicker", json!({})) {
                    app.toast(ui.ctx(), e);
                }
            }
            let bw_on = app.ui.uv_temp_bw;
            let bw_label = if bw_on { "B&W Tone Check: ON" } else { "B&W Tone Check" };
            let bw_btn = crate::button::Button::new(bw_label)
                .kind(if bw_on { crate::button::Kind::Primary } else { crate::button::Kind::Secondary })
                .small()
                .widget(format!("button:{prefix}TempBw"))
                .tooltip("Temporarily view luminance B&W while adjusting exposure, haze, and contrast without changing colour settings")
                .show(ui);
            if bw_btn.clicked()
                && let Err(e) = app.run("view.uvTempBw", json!({}))
            {
                app.toast(ui.ctx(), e);
            }
        });
        ui.add_space(4.0);
        let mut safe = d.wb.uv_safe_highlights;
        let chk = ui.checkbox(&mut safe, crate::i18n::tr("Keep UV sky / clouds safe")).on_hover_text(crate::i18n::tr(
            "Normalizes UV white balance by attenuating R/B instead of boosting weak green past 1.0, keeping clouds unclipped",
        ));
        if chk.changed()
            && let Err(e) = app.run("develop.uvSafeHighlights", json!({"on": safe}))
        {
            app.toast(ui.ctx(), e);
        }
        if d.wb.ir_temp != 0.0 || d.wb.ir_tint != 0.0 {
            ui.label(
                egui::RichText::new(format!("PTFE Anchor: Temp {:+.1} · Tint {:+.1}", d.wb.ir_temp, d.wb.ir_tint))
                    .font(t.font(11.0))
                    .color(t.text_dim),
            );
        }
        ui.horizontal_wrapped(|ui| {
            let has_trim = d.wb.uv_trim_temp != 0.0 || d.wb.uv_trim_tint != 0.0;
            ui.add_enabled_ui(has_trim, |ui| {
                if text_button(ui, &format!("{prefix}ResetTrim"), "Reset Trim", false)
                    .on_hover_text(crate::i18n::tr("Zeroes fine Temp/Tint trim while keeping the PTFE base anchor"))
                    .clicked()
                    && let Err(e) = app.run("develop.uvResetTrim", json!({}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
            let has_base = d.wb.ir_temp != 0.0 || d.wb.ir_tint != 0.0 || d.wb.uv_safe_highlights;
            ui.add_enabled_ui(has_base, |ui| {
                if text_button(ui, &format!("{prefix}ResetBase"), "Reset WB Base", false)
                    .on_hover_text(crate::i18n::tr("Resets the PTFE base anchor and trim to As Shot without changing tone or palette"))
                    .clicked()
                    && let Err(e) = app.run("develop.uvResetWbBase", json!({}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        });
    });

    sub_title(ui, "Fine WB Trim");
    control(app, ui, d, "wb.uvTrimTemp", true);
    control(app, ui, d, "wb.uvTrimTint", true);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.collapsing(crate::i18n::tr("Full WB Anchor (±200)"), |ui| {
            super::ir_edit::ir_wb_sliders(app, ui, d);
        });
    });
}

fn palette_chip(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, prefix: &str, palette: UvPalette, active: bool) {
    let t = Tokens::get(ui.ctx());
    let row_w = ui.available_width().max(40.0);
    let label = crate::i18n::tr(palette.label());
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, 25.0), Sense::click());
    crate::widgets::announce_selected(&resp, label.to_string(), active);
    register(ui, format!("{prefix}:{}", palette.id()), r);
    let fill = if active {
        t.tool_active
    } else if resp.hovered() {
        t.hover
    } else {
        t.inset
    };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, if active { t.accent } else { t.button_border }), StrokeKind::Inside);
    let text_c = if active { t.text } else { t.text_label };
    let galley = one_line(p, label, t.font(12.0), text_c, (row_w - 14.0).max(16.0));
    p.galley(pos2(r.left() + 8.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    if resp.hovered() && !active {
        let mut preview = d.clone();
        let pl = palette.default_preserve_luminance();
        if apply_uv_palette(&mut preview, palette, 100.0, pl).is_ok() {
            preview.set_section_enabled("channelMixer", true);
            app.hover_preview = Some(HoverPreview { label: format!("UV: {label}"), settings: preview });
        }
    }
    let resp = resp.on_hover_text(crate::i18n::tr(palette.tip()));
    if resp.clicked() {
        let next_palette = if active && !matches!(palette, UvPalette::Standard | UvPalette::UvBgNoSwap) { UvPalette::Standard } else { palette };
        let next_pl = next_palette.default_preserve_luminance();
        if let Err(e) = app.run(
            "develop.uvPalette",
            json!({
                "palette": next_palette.id(),
                "strength": 100.0,
                "preserveLuminance": next_pl,
            }),
        ) {
            app.toast(ui.ctx(), e);
        }
    }
}

fn reflected_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings) {
    uv_wb_block(app, ui, d, "uvReflected", "Pick UV white balance on PTFE, grey stone, or asphalt (ignores clipped R pixels and keeps clouds safe)");

    sub_title(ui, "UV Palettes");
    let current = active_uv_palette(d);
    let active_p = current.map_or(UvPalette::Standard, |(p, _, _)| p);
    let active_strength = current.map_or(100.0, |(_, s, _)| s);
    let active_pl = current.is_some_and(|(_, _, pl)| pl);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for &palette in &UvPalette::REFLECTED {
            let is_on = if palette == UvPalette::Standard { current.is_none() } else { active_p == palette };
            palette_chip(app, ui, d, "uvReflectedPal", palette, is_on);
        }
        if let Some((pal, _, _)) = current
            && !pal.is_mono()
        {
            ui.add_space(4.0);
            let mut pl = active_pl;
            if ui
                .checkbox(&mut pl, crate::i18n::tr("Preserve Luminance"))
                .on_hover_text(crate::i18n::tr("Keep original brightness across channel swaps to prevent grain amplification"))
                .changed()
                && let Err(e) = app.run("develop.uvPalette", json!({"palette": pal.id(), "strength": active_strength, "preserveLuminance": pl}))
            {
                app.toast(ui.ctx(), e);
            }
        }
    });

    sub_title(ui, "Tone & UV Haze");
    for c in ["light.exposure", "light.highlights", "light.shadows", "light.blacks", "effects.dehaze", "effects.clarity"] {
        control(app, ui, d, c, true);
    }
    ui.add_space(6.0);
}

fn bee_bug_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings) {
    uv_wb_block(app, ui, d, "uvBg", "Pick UV+B+G white balance on PTFE or neutral grey (UG5 / U-330 / ZWB3 + S8612 / TSN575)");

    sub_title(ui, "UV+Blue+Green Mapping");
    let current = active_uv_palette(d);
    let active_p = current.map_or(UvPalette::UvBgNoSwap, |(p, _, _)| p);
    let active_strength = current.map_or(100.0, |(_, s, _)| s);
    let active_pl = current.is_none_or(|(_, _, pl)| pl);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for &palette in &UvPalette::BEE_BUG {
            let is_on = if palette == UvPalette::UvBgNoSwap { current.is_none() } else { active_p == palette };
            palette_chip(app, ui, d, "uvBgPal", palette, is_on);
        }
        if active_p == UvPalette::UvBgLms {
            ui.add_space(4.0);
            let mut pl = active_pl;
            if ui
                .checkbox(&mut pl, crate::i18n::tr("Preserve Luminance (anti-grain)"))
                .on_hover_text(crate::i18n::tr("Recommended for -120° LMS rotation: prevents 6× apparent grain jump when Blue moves to Green"))
                .changed()
                && let Err(e) =
                    app.run("develop.uvPalette", json!({"palette": UvPalette::UvBgLms.id(), "strength": active_strength, "preserveLuminance": pl}))
            {
                app.toast(ui.ctx(), e);
            }
        }
    });

    sub_title(ui, "Vibrance & Tone");
    for c in ["light.exposure", "light.highlights", "color.vibrance", "color.saturation"] {
        control(app, ui, d, c, true);
    }
    ui.add_space(6.0);
}

fn fluorescence_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings) {
    let t = Tokens::get(ui.ctx());
    sub_title(ui, "Emission White Balance (Do Not Use PTFE)");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for (pid, label, target_k, tip) in [
            ("daylight", "Daylight D65 (5500 K)", 5500.0_f64, "Neutral visible-emission baseline for clean 365 nm UVIVF"),
            ("highK", "High-K (12000 K)", 12000.0_f64, "Warmer emission balance matching UV-Grey fluorescence targets on some sensors"),
            ("barrier2A", "Yellow Barrier 2A (2600 K)", 2600.0_f64, "Compensates warm cast from yellow UV-blocking filters (Wratten 2A / 2E / X0)"),
        ] {
            let is_active = d.wb.uv_safe_highlights && d.wb.ir_temp == 0.0 && d.wb.ir_tint == 0.0 && (d.wb.temp - target_k).abs() < 1.0;
            if text_button(ui, &format!("uvFluor:{pid}"), label, is_active).on_hover_text(crate::i18n::tr(tip)).clicked()
                && let Err(e) = app.run("develop.uvFluorescencePreset", json!({"preset": pid}))
            {
                app.toast(ui.ctx(), e);
            }
        }
        ui.add_space(4.0);
        let gamut_on = lightcraft_pipeline::ir_gamut::active(d);
        let status = if gamut_on {
            crate::i18n::tr("ACES neon gamut protection: Active")
        } else {
            crate::i18n::tr("ACES neon gamut protection: Select an emission preset above")
        };
        ui.label(egui::RichText::new(status).font(t.font(11.0)).color(t.text_dim));
        ui.add_space(4.0);
        let lint_active = app.ui.tool == "remove";
        if text_button(ui, "uvFluorLint", "Remove Glowing Lint / Dust", lint_active)
            .on_hover_text(crate::i18n::tr("Activate spot heal tool to clean fluorescent dust and fibres"))
            .clicked()
            && let Err(e) = app.run("tool.remove", json!({}))
        {
            app.toast(ui.ctx(), e);
        }
    });

    sub_title(ui, "Emission Colour & Shadows");
    for c in ["wb.temp", "wb.tint", "light.exposure", "light.blacks", "color.vibrance", "color.saturation"] {
        control(app, ui, d, c, true);
    }
    ui.add_space(6.0);
}

fn short_filename(path: Option<&str>) -> Option<String> {
    let p = path.map(str::trim).filter(|s| !s.is_empty())?;
    std::path::Path::new(p).file_name().and_then(|n| n.to_str()).map(str::to_owned).or_else(|| Some(p.to_owned()))
}

fn filmstrip_raw_candidates(app: &mut LightcraftApp, active_id: PhotoId) -> Vec<(u64, String, String)> {
    let (_, vis) = app.session.visible_shared();
    let active_pos = vis.iter().position(|p| *p == active_id);
    let mut ordered: Vec<(Option<&'static str>, PhotoId)> = Vec::new();
    if let Some(pos) = active_pos {
        if let Some(prev) = pos.checked_sub(1).and_then(|i| vis.get(i)) {
            ordered.push((Some("← Previous"), *prev));
        }
        if let Some(next) = vis.get(pos + 1) {
            ordered.push((Some("Next →"), *next));
        }
        let lo = pos.saturating_sub(12);
        let hi = (pos + 13).min(vis.len());
        for &cid in &vis[lo..hi] {
            if cid != active_id && !ordered.iter().any(|(_, existing)| *existing == cid) {
                ordered.push((None, cid));
            }
        }
    } else {
        for &cid in vis.iter().take(24) {
            if cid != active_id {
                ordered.push((None, cid));
            }
        }
    }
    ordered
        .into_iter()
        .filter_map(|(tag, cid)| {
            let photo = app.session.catalog.photo(cid)?;
            if photo.deleted || photo.kind != lightcraft_catalog::MediaKind::Raw {
                return None;
            }
            let lightcraft_catalog::Source::File { path } = &photo.source else {
                return None;
            };
            let trimmed = path.trim();
            if trimmed.is_empty() {
                return None;
            }
            let label = match tag {
                Some(prefix) => format!("{prefix}: {}", photo.file_name),
                None => photo.file_name.clone(),
            };
            Some((cid.0, label, trimmed.to_owned()))
        })
        .take(24)
        .collect()
}

fn calibration_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, active_id: PhotoId) {
    let t = Tokens::get(ui.ctx());
    let has_picker = app.services.pick_files.is_some();
    let candidates = filmstrip_raw_candidates(app, active_id);
    let matched_flat = lightcraft_engine::cmd::uv::matching_uv_flat(&app.session, active_id)
        .filter(|r| d.uv_pre.flat_field_path.as_deref() != Some(r.path.as_str()))
        .map(|r| r.path.clone());

    sub_title(ui, "Flat-Field (Dichroic Corners & Vignetting)");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        let flat_name = short_filename(d.uv_pre.flat_field_path.as_deref());
        let status = match &flat_name {
            Some(name) => format!("{}: {name}", crate::i18n::tr("Flat RAW")),
            None => crate::i18n::tr("No diffused PTFE flat-field RAW selected").to_owned(),
        };
        ui.label(egui::RichText::new(status).font(t.font(11.0)).color(if flat_name.is_some() { t.text } else { t.text_dim }));
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(has_picker, |ui| {
                if text_button(ui, "uvCalPickFlat", "Choose Flat RAW…", false)
                    .on_hover_text(crate::i18n::tr("Pick a diffused PTFE flat-field RAW taken with the same camera, lens, filter, and aperture"))
                    .clicked()
                    && let Some(path) = app.services.pick_files.as_mut().and_then(|pick| pick().into_iter().next())
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"flatFieldPath": path}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
            if !candidates.is_empty() {
                let mut picked_flat: Option<u64> = None;
                let current_flat = d.uv_pre.flat_field_path.as_deref();
                crate::widgets::dropdown_menu_sized(
                    ui,
                    "uvCalCatalogFlat",
                    crate::i18n::tr("Pick flat-field RAW from filmstrip"),
                    crate::i18n::tr("From Filmstrip"),
                    None,
                    craft::theme::ControlSize::Sm,
                    |ui| {
                        for (cid, label, path) in &candidates {
                            let checked = current_flat == Some(path.as_str());
                            if crate::widgets::menu_row(
                                ui,
                                ("uvCalFlatItem", *cid),
                                Some(&format!("uvCalFlatItem:{cid}")),
                                label,
                                Some(path),
                                checked,
                                true,
                            ) {
                                picked_flat = Some(*cid);
                            }
                        }
                    },
                );
                if let Some(cid) = picked_flat
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"flatFieldPhotoId": cid}))
                {
                    app.toast(ui.ctx(), e);
                }
            }
            ui.add_enabled_ui(flat_name.is_some(), |ui| {
                if text_button(ui, "uvCalClearFlat", "Clear", false).on_hover_text(crate::i18n::tr("Remove the flat-field calibration RAW")).clicked()
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"flatFieldPath": null}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        });
        if let Some(match_path) = matched_flat {
            ui.add_space(3.0);
            let short = short_filename(Some(&match_path)).unwrap_or(match_path);
            let btn_label = crate::i18n::tr_format!("Apply Matched Flat ({name})", name = short);
            if text_button(ui, "uvCalAutoFlat", &btn_label, false)
                .on_hover_text(crate::i18n::tr("Apply the last flat-field RAW used with this camera, lens, and aperture"))
                .clicked()
                && let Err(e) = app.run("develop.uvPreDemosaic", json!({"autoMatchFlat": true}))
            {
                app.toast(ui.ctx(), e);
            }
        }
        if flat_name.is_some() {
            ui.add_space(4.0);
            let mut color_only = d.uv_pre.flat_color_only;
            if ui
                .checkbox(&mut color_only, crate::i18n::tr("Colour cast only (keep vignetting)"))
                .on_hover_text(crate::i18n::tr("Removes green/cyan dichroic corner tint without lifting dark corner brightness or noise"))
                .changed()
                && let Err(e) = app.run("develop.uvPreDemosaic", json!({"flatColorOnly": color_only}))
            {
                app.toast(ui.ctx(), e);
            }
        }
    });
    if d.uv_pre.flat_field_path.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        control(app, ui, d, "uvPre.flatStrength", true);
    }

    sub_title(ui, "PDAF Horizontal Banding");
    control(app, ui, d, "uvPre.pdafStrength", true);

    sub_title(ui, "Linear Frame Subtraction (Dark / Ambient / IR)");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        let sub_name = short_filename(d.uv_pre.subtract_path.as_deref());
        let status = match &sub_name {
            Some(name) => format!("{}: {name}", crate::i18n::tr("Ref RAW")),
            None => crate::i18n::tr("No Dark / Ambient / IR reference RAW selected").to_owned(),
        };
        ui.label(egui::RichText::new(status).font(t.font(11.0)).color(if sub_name.is_some() { t.text } else { t.text_dim }));
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(has_picker, |ui| {
                if text_button(ui, "uvCalPickSub", "Choose Ref RAW…", false)
                    .on_hover_text(crate::i18n::tr(
                        "Pick a matched Dark, UVIVF ambient-light, or IR-leakage reference RAW to subtract before demosaicing",
                    ))
                    .clicked()
                    && let Some(path) = app.services.pick_files.as_mut().and_then(|pick| pick().into_iter().next())
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"subtractPath": path}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
            if !candidates.is_empty() {
                let mut picked_sub: Option<u64> = None;
                let current_sub = d.uv_pre.subtract_path.as_deref();
                crate::widgets::dropdown_menu_sized(
                    ui,
                    "uvCalCatalogSub",
                    crate::i18n::tr("Pick reference RAW from filmstrip"),
                    crate::i18n::tr("From Filmstrip"),
                    None,
                    craft::theme::ControlSize::Sm,
                    |ui| {
                        for (cid, label, path) in &candidates {
                            let checked = current_sub == Some(path.as_str());
                            if crate::widgets::menu_row(
                                ui,
                                ("uvCalSubItem", *cid),
                                Some(&format!("uvCalSubItem:{cid}")),
                                label,
                                Some(path),
                                checked,
                                true,
                            ) {
                                picked_sub = Some(*cid);
                            }
                        }
                    },
                );
                if let Some(cid) = picked_sub
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"subtractPhotoId": cid}))
                {
                    app.toast(ui.ctx(), e);
                }
            }
            ui.add_enabled_ui(sub_name.is_some(), |ui| {
                if text_button(ui, "uvCalClearSub", "Clear", false)
                    .on_hover_text(crate::i18n::tr("Remove the linear subtraction reference RAW"))
                    .clicked()
                    && let Err(e) = app.run("develop.uvPreDemosaic", json!({"subtractPath": null}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        });
    });
    if d.uv_pre.subtract_path.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        control(app, ui, d, "uvPre.subtractWeight", true);
    }

    if d.uv_pre.is_active() {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 4, bottom: 6 }).show(ui, |ui| {
            if text_button(ui, "uvCalReset", "Reset UV Calibration", false)
                .on_hover_text(crate::i18n::tr("Clear flat-field, PDAF suppression, and frame subtraction"))
                .clicked()
                && let Err(e) = app.run("develop.uvPreDemosaic", json!({"reset": true}))
            {
                app.toast(ui.ctx(), e);
            }
        });
    }
    ui.add_space(6.0);
}

/// Dedicated Ultraviolet sections shown at the top of `Edit` in `LightCraft UV` (`edition: "uv"`).
pub fn sections(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId) {
    if !app.ui.auto_opened_edition_section {
        app.ui.auto_opened_edition_section = true;
        let any_uv_open = ["uvReflected", "uvBgBee", "uvFluorescence", "uvCalibration"].iter().any(|s| app.ui.section_open(s));
        if !any_uv_open && !app.ui.open_sections.iter().any(|s| s == "uvReflected") {
            app.ui.open_sections.push("uvReflected".to_owned());
        }
    }
    uv_section(app, ui, "uvReflected", "UV-REFLECTED", |app, ui| reflected_section(app, ui, d));
    uv_section(app, ui, "uvBgBee", "UV-BG / BEE", |app, ui| bee_bug_section(app, ui, d));
    uv_section(app, ui, "uvFluorescence", "UV-FLUORESCENCE", |app, ui| fluorescence_section(app, ui, d));
    uv_section(app, ui, "uvCalibration", "UV-CALIBRATION", |app, ui| calibration_section(app, ui, d, id));
}

#[cfg(test)]
mod tests {
    use lightcraft_catalog::{Op, Photo, Source};
    use lightcraft_engine::Session;
    use serde_json::json;

    use crate::headless::Headless;
    use crate::state::{RightPanel, ViewMode};
    use crate::{LightcraftApp, Services};

    fn step_with(h: &mut Headless, events: Vec<egui::Event>) {
        h.events.extend(events);
        h.step();
    }

    #[test]
    fn uv_temp_bw_toggles_non_destructively_without_mutating_develop() {
        crate::ir_fork::with_test_flavor(Some(crate::ir_fork::TestFlavor::Uv), || {
            let mut s = Session::new();
            let id = s.catalog.alloc_photo_id();
            let photo = Photo::new(id, Source::Demo { scene: 0 }, "uv-flower.nef", "NEF", 600, 400, "2026-12-29");
            s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            s.execute("library.select", &json!({"ids": [id.0]})).unwrap();

            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            app.ui.view = ViewMode::Detail;
            app.ui.right = RightPanel::Edit;
            let commits_before = app.session.commits();
            let dev_before = app.session.develop_of(id).unwrap();

            let mut h = Headless::new(app, [1200.0, 900.0], 1.0);
            h.step();
            assert!(!h.app.ui.uv_temp_bw);
            h.app.run("view.uvTempBw", json!({})).unwrap();
            assert!(h.app.ui.uv_temp_bw);
            h.step();
            // Saved photo settings and commit count remain completely untouched.
            assert_eq!(h.app.session.commits(), commits_before);
            assert_eq!(h.app.session.develop_of(id).unwrap(), dev_before);
            h.app.run("view.uvTempBw", json!({"on": false})).unwrap();
            assert!(!h.app.ui.uv_temp_bw);
        });
    }

    #[test]
    fn uv_temp_bw_clears_on_pill_reset_photo_switch_and_escape() {
        crate::ir_fork::with_test_flavor(Some(crate::ir_fork::TestFlavor::Uv), || {
            let mut s = Session::new();
            let id1 = s.catalog.alloc_photo_id();
            let id2 = s.catalog.alloc_photo_id();
            s.catalog
                .apply(Op::AddPhoto { photo: Box::new(Photo::new(id1, Source::Demo { scene: 0 }, "uv-1.nef", "NEF", 600, 400, "2026-12-29")) })
                .unwrap();
            s.catalog
                .apply(Op::AddPhoto { photo: Box::new(Photo::new(id2, Source::Demo { scene: 1 }, "uv-2.nef", "NEF", 600, 400, "2026-12-29")) })
                .unwrap();
            s.execute("library.select", &json!({"ids": [id1.0]})).unwrap();

            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            app.ui.view = ViewMode::Detail;
            app.ui.right = RightPanel::Edit;

            let mut h = Headless::new(app, [1200.0, 900.0], 1.0);
            h.step();

            // 1. Turning B&W Tone Check ON registers the clickable canvas pill; clicking it exits.
            h.app.run("view.uvTempBw", json!({"on": true})).unwrap();
            h.step();
            let pill_rect = h.app.widgets.iter().find(|(k, _)| k == "loupe:uvTempBw").map(|(_, r)| *r).expect("uvTempBw pill must be rendered");
            let center = pill_rect.center();
            step_with(
                &mut h,
                vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton { pos: center, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                ],
            );
            step_with(
                &mut h,
                vec![egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            h.step();
            assert!(!h.app.ui.uv_temp_bw, "clicking the canvas pill must exit B&W Tone Check");

            // 2. develop.reset clears uv_temp_bw.
            h.app.run("view.uvTempBw", json!({"on": true})).unwrap();
            h.app.run("develop.reset", json!({})).unwrap();
            assert!(!h.app.ui.uv_temp_bw, "develop.reset must clear B&W Tone Check");

            // 3. Switching active photo clears uv_temp_bw.
            h.app.run("view.uvTempBw", json!({"on": true})).unwrap();
            h.app.run("library.select", json!({"ids": [id2.0]})).unwrap();
            assert!(!h.app.ui.uv_temp_bw, "switching photos must clear B&W Tone Check");

            // 4. Escape (view.back) clears uv_temp_bw without leaving Detail view.
            h.app.run("view.uvTempBw", json!({"on": true})).unwrap();
            h.app.run("view.back", json!({})).unwrap();
            assert!(!h.app.ui.uv_temp_bw, "Escape must exit B&W Tone Check");
            assert_eq!(h.app.ui.view, ViewMode::Detail, "Escape from B&W Tone Check must stay in Detail");
        });
    }

    #[test]
    fn uv_wb_marquee_drag_and_point_pick_surface_clip_warning() {
        use std::sync::Arc;

        crate::ir_fork::with_test_flavor(Some(crate::ir_fork::TestFlavor::Uv), || {
            let mut s = Session::new();
            // Return an image with R >= 0.98 across all pixels so develop.uvWbPick warns about >80% clipping.
            s.media.file_loader = Some(Arc::new(|_, _, _| {
                let mut img = lightcraft_raster::Rgb32f::new(40, 30);
                img.data.fill([1.0, 0.25, 0.8]);
                Ok((img, lightcraft_engine::pipeline::SourceInfo { raw: true, as_shot_temp: 5500.0, as_shot_tint: 0.0, ..Default::default() }))
            }));
            let id = s.catalog.alloc_photo_id();
            let mut photo = Photo::new(id, Source::File { path: "ptfe_clip.nef".into() }, "ptfe_clip.nef", "NEF", 600, 400, "2026-12-29");
            photo.kind = lightcraft_catalog::MediaKind::Raw;
            s.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            s.execute("library.select", &json!({"ids": [id.0]})).unwrap();

            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            app.ui.view = ViewMode::Detail;
            app.ui.right = RightPanel::Edit;
            app.ui.settings.wb_close_after_pick = false;
            app.run("tool.wbPicker", json!({})).unwrap();

            let mut h = Headless::new(app, [1200.0, 900.0], 1.0);
            h.settle(std::time::Duration::from_secs(20));
            let img_rect = h.app.widgets.iter().find(|(k, _)| k == "canvas:image").map(|(_, r)| *r).expect("canvas:image registered");
            let a = img_rect.center() - egui::vec2(50.0, 30.0);
            let b = img_rect.center() + egui::vec2(50.0, 30.0);

            // Pressing Escape while dragging cancels only the marquee rectangle and keeps wbPicker armed.
            step_with(
                &mut h,
                vec![
                    egui::Event::PointerMoved(a),
                    egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                ],
            );
            step_with(&mut h, vec![egui::Event::PointerMoved(b)]);
            assert!(
                matches!(h.app.gesture, Some(crate::panels::detail::Gesture::UvWbArea { .. })),
                "dragging with UV WB picker must enter UvWbArea gesture"
            );
            step_with(
                &mut h,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: Some(egui::Key::Escape),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            step_with(
                &mut h,
                vec![egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
            );
            assert!(h.app.gesture.is_none(), "Escape during marquee drag must cancel the active marquee gesture");
            assert_eq!(h.app.ui.tool, "wbPicker", "Escape during marquee drag must keep wbPicker armed");
            assert_eq!(h.app.ui.view, ViewMode::Detail, "Escape during marquee drag must stay in Detail view");

            // Drag marquee rectangle over canvas.
            step_with(
                &mut h,
                vec![
                    egui::Event::PointerMoved(a),
                    egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                ],
            );
            step_with(&mut h, vec![egui::Event::PointerMoved(b)]);
            assert!(
                matches!(h.app.gesture, Some(crate::panels::detail::Gesture::UvWbArea { .. })),
                "dragging with UV WB picker must enter UvWbArea gesture"
            );
            step_with(
                &mut h,
                vec![egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
            );
            h.step();

            let d = h.app.session.develop_of(id).unwrap();
            assert!(d.wb.uv_safe_highlights, "marquee pick must enable uv_safe_highlights");
            assert!(d.wb.ir_temp != 0.0 || d.wb.ir_tint != 0.0, "marquee pick must update UV WB anchor");
            assert!(
                h.app.ui.toast.as_ref().is_some_and(|(msg, _, _)| msg.contains("80%")),
                "clipped PTFE marquee pick must surface warning toast, got {:?}",
                h.app.ui.toast
            );

            // Single click (< 5 pt) still performs a point pick cleanly.
            h.app.ui.toast = None;
            let p = img_rect.center();
            step_with(
                &mut h,
                vec![
                    egui::Event::PointerMoved(p),
                    egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                ],
            );
            step_with(
                &mut h,
                vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
            );
            h.step();
            assert!(
                h.app.ui.toast.as_ref().is_some_and(|(msg, _, _)| msg.contains("80%")),
                "single-click UV WB point pick must still run develop.uvWbPick"
            );
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn uv_calibration_renders_filmstrip_picker_and_matched_flat_action() {
        let dir = std::env::temp_dir().join(format!("lc-uv-ui-cal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let flat_path = dir.join("flat.dng");
        let sci1_path = dir.join("sci1.dng");
        let sci2_path = dir.join("sci2.dng");
        for p in [&flat_path, &sci1_path, &sci2_path] {
            std::fs::write(p, b"stub-raw").unwrap();
        }

        crate::ir_fork::with_test_flavor(Some(crate::ir_fork::TestFlavor::Uv), || {
            let mut s = Session::new();
            let add_raw = |s: &mut Session, path: &std::path::Path, name: &str| {
                let id = s.catalog.alloc_photo_id();
                let mut p = Photo::new(id, Source::File { path: path.to_string_lossy().into_owned() }, name, "DNG", 600, 400, "2026-12-30");
                p.kind = lightcraft_catalog::MediaKind::Raw;
                p.meta.camera = "Fujifilm GFX 50R".into();
                p.meta.lens = "UV-Nikkor 105mm".into();
                p.meta.aperture = Some(8.0);
                s.catalog.apply(Op::AddPhoto { photo: Box::new(p) }).unwrap();
                id
            };
            let flat_id = add_raw(&mut s, &flat_path, "flat.dng");
            let sci1_id = add_raw(&mut s, &sci1_path, "sci1.dng");
            let sci2_id = add_raw(&mut s, &sci2_path, "sci2.dng");
            s.execute("library.select", &json!({"ids": [sci1_id.0]})).unwrap();

            let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
            app.ui.view = ViewMode::Detail;
            app.ui.right = RightPanel::Edit;
            app.ui.open_sections = vec!["uvCalibration".to_string()];
            app.run("develop.uvPreDemosaic", json!({"flatFieldPhotoId": flat_id.0})).unwrap();

            let mut h = Headless::new(app, [1200.0, 900.0], 1.0);
            for _ in 0..3 {
                h.step();
            }
            assert!(h.app.widgets.iter().any(|(k, _)| k == "uvCalCatalogFlat"), "filmstrip flat dropdown must render; widgets={:?}", h.app.widgets);
            assert!(h.app.widgets.iter().any(|(k, _)| k == "uvCalCatalogSub"), "filmstrip ref dropdown must render; widgets={:?}", h.app.widgets);

            // Switch to sci2 (matching camera/lens/aperture) and confirm matched-flat button appears.
            h.app.run("library.select", json!({"ids": [sci2_id.0]})).unwrap();
            for _ in 0..3 {
                h.step();
            }
            assert!(
                h.app.widgets.iter().any(|(k, _)| k == "button:uvCalAutoFlat"),
                "matched flat button must render for matching series frame; widgets={:?}",
                h.app.widgets
            );
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
