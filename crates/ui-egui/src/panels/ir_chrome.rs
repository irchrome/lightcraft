//! Fork (irchrome/lightcraft, infrared): dedicated `AEROCHROME` section in `Edit` for
//! clean-room IR Chrome (Classic E-6) and 80A cooling filter workflows.
//!
//! Unlike 590/720 nm false-colour swaps, dual-band IR Chrome and 80A filters require **zero**
//! `R <-> B` channel swap: camera-bound Chrome/80A DCP profiles, 1300 K WB & neutral pickers,
//! camera-measured `Filter Neutral WB` anchor preset, 3x3 sRGB base matrices (`Standard`, `Lite`,
//! `Compatible`, `Portrait`, `Balanced Red-IR Band`, `High-Red Low-Blue Band`, `80A -> Aerochrome
//! E-6`, `80A Native Coral`), optional OkLCh `E-6 Finish` chips (`Matrix`, `Classic E-6`, `Portrait`,
//! `80A Coral`), highlight roll-off curve toggle, Color Grading, and HSL/Calibration flyouts.

use egui::{CornerRadius, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{MediaKind, PhotoId};
use lightcraft_develop::{ControlSpec, DevelopSettings, Section, Track};
use lightcraft_engine::cmd::dcp_profiles::is_dcp_id;
use lightcraft_pipeline::ir_chrome::{
    IrChromeBase, IrChromeFinish, IrChromeStyle, active_chrome_base, active_chrome_look, active_chrome_style_with_amount, has_e6_rolloff,
    preview_chrome_look, preview_chrome_style,
};
use serde_json::json;

use super::edit::{control, sub_title};
use super::ir_edit::{IrWbContext, is_chrome_profile, legacy_dcp_profile_block, picker_bar_with_wb_tip, wb_controls};
use super::ir_mix::run;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{flyout_row, one_line, register, slider, text_button};
use crate::{HoverPreview, LightcraftApp};

const STYLE_AMOUNT_SPEC: ControlSpec = ControlSpec {
    id: "irChromeStyleAmount",
    label: "Amount",
    section: Section::Color,
    min: 0.0,
    max: 150.0,
    default: 100.0,
    step: 1.0,
    decimals: 0,
    track: Track::Plain,
};

fn chrome_base_tip(base: IrChromeBase) -> &'static str {
    match base {
        IrChromeBase::Standard => "Balanced dual-band E-6 slide matrix with crimson foliage and crisp blue sky (click again to turn off)",
        IrChromeBase::DeepCrimson => {
            "High-separation dual-band E-6 linear matrix for DCP-free Color + IR WB: deepens sunlit orange foliage into rich crimson with crisp blue sky while keeping neutrals exact (click again to turn off)"
        }
        IrChromeBase::Lite => {
            "Dual-band E-6 separation matrix calibrated for lighter red-IR filters such as IR Chrome Lite (click again to turn off)"
        }
        IrChromeBase::Compat => "Stronger red-green separation for wide-pass dual-band IR filters (click again to turn off)",
        IrChromeBase::Portrait => "Portrait-friendly dual-band matrix protecting warm skin tones from magenta foliage (click again to turn off)",
        IrChromeBase::BalancedRedIr => "Balanced red-IR dual-band matrix for vintage glass filter passbands (click again to turn off)",
        IrChromeBase::HighRedLowBlue => "Dual-band matrix tuned for high-red, low-blue filter transmission (click again to turn off)",
        IrChromeBase::Cooling80AE6 => {
            "Full-spectrum + 80A cooling filter matrix separating foliage into deep crimson-magenta with cool cyan-blue E-6 sky (click again to turn off)"
        }
        IrChromeBase::Cooling80ANative => {
            "Full-spectrum + 80A cooling filter matrix rendering warm coral-terracotta foliage against natural cerulean sky (click again to turn off)"
        }
    }
}

fn chrome_finish_tip(finish: IrChromeFinish) -> &'static str {
    match finish {
        IrChromeFinish::MatrixOnly => "Pure 3×3 linear sRGB matrix with no OkLCh hue refinement",
        IrChromeFinish::ClassicE6 => "Rotate sunlit orange-red foliage into deep slide-film crimson while leaving sky and neutrals untouched",
        IrChromeFinish::PortraitSafe => "Rotate saturated foliage toward crimson while preserving a clean hue gap around skin tones",
        IrChromeFinish::CoralNative => "Subtle warm coral-rose foliage refinement tailored for 80A cooling filters",
    }
}

fn chrome_base_row(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    d: &DevelopSettings,
    base: IrChromeBase,
    current_finish: IrChromeFinish,
    current_rolloff: bool,
    prominent: bool,
) {
    let active = active_chrome_base(d) == Some(base);
    let t = Tokens::get(ui.ctx());
    let row_w = ui.available_width().max(40.0);
    let label = crate::i18n::tr(base.label());
    let height = if prominent { 26.0 } else { 24.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, height), Sense::click());
    crate::widgets::announce_selected(&resp, label.to_string(), active);
    register(ui, format!("irChromeBase:{}", base.id()), r);
    let fill = if active {
        t.tool_active
    } else if resp.hovered() {
        t.hover
    } else if prominent {
        t.button
    } else {
        t.inset
    };
    let border = if active { t.accent } else { t.button_border };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let text_c = if active || prominent { t.text } else { t.text_label };
    let font = if prominent { t.semibold(12.0) } else { t.font(12.0) };
    let galley = one_line(p, label, font, text_c, (row_w - 14.0).max(16.0));
    p.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    if resp.hovered()
        && !active
        && let Ok(preview) = preview_chrome_look(d, base, current_finish, current_rolloff)
    {
        app.hover_preview = Some(HoverPreview { label: format!("IR Chrome: {}", base.label()), settings: preview });
    }
    let resp = resp.on_hover_text(format!("{label}\n{}", crate::i18n::tr(chrome_base_tip(base))));
    if resp.clicked() {
        run(app, ui, "develop.irChromeLook", json!({"base": base.id(), "finish": current_finish.id(), "rolloff": current_rolloff}));
    }
}

fn chrome_finish_chip(ui: &mut egui::Ui, widget_id: &str, label: &str, active: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let text = crate::i18n::tr(label);
    let font = if active { t.semibold(11.5) } else { t.font(11.5) };
    let text_c = if active { t.text } else { t.text_label };
    let max_w = ui.available_width().max(36.0);
    let galley = one_line(ui.painter(), text, font, text_c, (max_w - 14.0).max(16.0));
    let w = (galley.size().x + 14.0).clamp(36.0, max_w);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    crate::widgets::announce_selected(&resp, text.to_string(), active);
    register(ui, format!("button:{widget_id}"), r);
    let fill = if active {
        t.tool_active
    } else if resp.hovered() {
        t.hover
    } else {
        t.inset
    };
    let border = if active { t.accent } else { t.button_border };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    p.galley(r.center() - galley.size() / 2.0, galley, text_c);
    resp
}

fn chrome_style_chip(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    d: &DevelopSettings,
    style: IrChromeStyle,
    active: bool,
    amount_pct: f64,
    width: f32,
) {
    let t = Tokens::get(ui.ctx());
    let label = crate::i18n::tr(style.label());
    let (r, resp) = ui.allocate_exact_size(vec2(width.max(36.0), 24.0), Sense::click());
    crate::widgets::announce_selected(&resp, label.to_string(), active);
    register(ui, format!("irChromeStyle:{}", style.id()), r);
    let fill = if active {
        t.tool_active
    } else if resp.hovered() {
        t.hover
    } else {
        t.inset
    };
    let border = if active { t.accent } else { t.button_border };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let text_c = if active { t.text } else { t.text_label };
    let galley = one_line(p, label, t.font(11.5), text_c, (r.width() - 10.0).max(16.0));
    p.galley(pos2(r.left() + 6.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    if resp.hovered() && !active {
        app.hover_preview = Some(HoverPreview {
            label: format!("{}: {}", crate::i18n::tr("Look Presets"), label),
            settings: preview_chrome_style(d, style, amount_pct / 100.0),
        });
    }
    let resp = resp.on_hover_text(format!("{label}\n{}", crate::i18n::tr(style.tip())));
    if resp.clicked() {
        run(app, ui, "develop.irChromeStyle", json!({"style": style.id(), "amount": amount_pct}));
    }
}

/// Body of the `AEROCHROME` section in `Edit`.
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, develops_raw: bool, raw_kelvin: bool) {
    let chrome_dcps: Vec<(String, String)> = if app.ui.legacy_dcp_selection {
        app.session
            .imported_profiles_for(Some(id))
            .into_iter()
            .filter(|(pid, name, _)| is_dcp_id(pid) && is_chrome_profile(pid, name))
            .map(|(pid, name, _)| (pid, name))
            .collect()
    } else {
        Vec::new()
    };
    let is_raw = app.session.catalog.photo(id).is_some_and(|p| p.kind == MediaKind::Raw);

    legacy_dcp_profile_block(
        app,
        ui,
        d,
        id,
        is_raw,
        "Chrome Profiles",
        "irAero",
        &chrome_dcps,
        "No Chrome camera profiles for this camera yet.",
        "Import custom Chrome or 80A camera colour profiles (.dcp) from disk",
        true,
    );

    sub_title(ui, "White Balance");
    picker_bar_with_wb_tip(
        app,
        ui,
        "irAeroWbPicker",
        "irAeroMixerPicker",
        "irAeroResetMixer",
        "White Balance Selector (W) — pick white clouds or neutral grey (not foliage)",
    );
    let active_look = active_chrome_look(d);
    let active_base = active_chrome_base(d);
    let current_finish = active_look.map(|(_, f, _)| f).unwrap_or(IrChromeFinish::MatrixOnly);
    let current_rolloff = active_look.map(|(_, _, r)| r).unwrap_or_else(|| has_e6_rolloff(d));
    let target_base = active_base.unwrap_or(IrChromeBase::Standard);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 4 }).show(ui, |ui| {
        ui.add_enabled_ui(is_raw, |ui| {
            if text_button(ui, "irAeroNeutralWb", "Filter Neutral WB", false)
                .on_hover_text(crate::i18n::tr(
                    "Set wide DCP-free IR white balance from measured camera-filter anchor (reaches beyond 2000 K on Color; uses Kelvin + residual mixer on legacy DCPs)",
                ))
                .clicked()
            {
                run(app, ui, "develop.irChromeNeutral", json!({"base": target_base.id()}));
            }
        });
    });
    wb_controls(app, ui, d, develops_raw, raw_kelvin, IrWbContext::Aerochrome);
    control(app, ui, d, "light.exposure", true);

    sub_title(ui, "IR Chrome (Classic E-6)");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for base in IrChromeBase::PRIMARY {
            chrome_base_row(app, ui, d, base, current_finish, current_rolloff, true);
        }
    });

    let more_id = egui::Id::unique("irChromeMoreBandsOpen");
    let more_open: bool = ui.data(|m| m.get_temp(more_id)).unwrap_or(false);
    if flyout_row(ui, "irChromeMoreBands", "More Filter Bands", Icon::Sliders, more_open)
        .on_hover_text(crate::i18n::tr("Show or hide additional dual-band red/IR glass filter matrices"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(more_id, !more_open));
    }
    if more_open {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for base in IrChromeBase::EXTRA_BANDS {
                chrome_base_row(app, ui, d, base, current_finish, current_rolloff, false);
            }
        });
    }

    sub_title(ui, "80A Cooling Filter");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for base in IrChromeBase::COOLING_80A {
            chrome_base_row(app, ui, d, base, current_finish, current_rolloff, false);
        }
    });

    sub_title(ui, "E-6 Finish");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for finish in IrChromeFinish::ALL {
                let active = active_look.is_some_and(|(_, f, _)| f == finish);
                let resp = chrome_finish_chip(ui, &format!("irChromeFinish:{}", finish.id()), finish.label(), active)
                    .on_hover_text(crate::i18n::tr(chrome_finish_tip(finish)));
                if resp.hovered()
                    && !active
                    && let Ok(preview) = preview_chrome_look(d, target_base, finish, current_rolloff)
                {
                    app.hover_preview = Some(HoverPreview { label: format!("E-6 Finish: {}", finish.label()), settings: preview });
                }
                if resp.clicked() {
                    run(app, ui, "develop.irChromeLook", json!({"base": target_base.id(), "finish": finish.id(), "rolloff": current_rolloff}));
                }
            }
        });
        ui.add_space(4.0);
        let roll_active = active_look.map(|(_, _, r)| r).unwrap_or(current_rolloff);
        let resp = chrome_finish_chip(ui, "irChromeRolloff", "Highlight Roll-off", roll_active).on_hover_text(crate::i18n::tr(
            "Apply filmic upper-highlight and red-channel shoulder roll-off to prevent blown red foliage while keeping clouds neutral",
        ));
        if resp.hovered()
            && let Ok(preview) = preview_chrome_look(d, target_base, current_finish, !roll_active)
        {
            app.hover_preview = Some(HoverPreview { label: crate::i18n::tr("Highlight Roll-off").to_string(), settings: preview });
        }
        if resp.clicked() {
            run(app, ui, "develop.irChromeLook", json!({"base": target_base.id(), "finish": current_finish.id(), "rolloff": !roll_active}));
        }
    });

    sub_title(ui, "Look Presets");
    let active_style = active_chrome_style_with_amount(d);
    let recorded_style = lightcraft_pipeline::ir_chrome::active_or_recorded_chrome_style(d);
    let amt_id = egui::Id::unique("irChromeStyleAmountPct");
    let drag_id = egui::Id::unique("irChromeStyleAmountDragging");
    let is_dragging: bool = ui.data(|m| m.get_temp(drag_id)).unwrap_or(false);
    let amount_pct: f64 = if is_dragging {
        ui.data(|m| m.get_temp(amt_id)).unwrap_or(100.0)
    } else if let Some((_, a)) = active_style {
        (a * 100.0).round()
    } else {
        ui.data(|m| m.get_temp(amt_id)).unwrap_or(100.0)
    };
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        let t = Tokens::get(ui.ctx());
        ui.label(
            egui::RichText::new(crate::i18n::tr("Replaces tone, curve, color, HSL, grading, calibration, effects, vignette, grain."))
                .size(10.5)
                .color(t.text_dim),
        );
        ui.spacing_mut().item_spacing.y = 4.0;
        let gap = 4.0;
        let col_w = ((ui.available_width() - gap) * 0.5).max(36.0);
        for pair in IrChromeStyle::ALL.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &style in pair {
                    let is_active = active_style.is_some_and(|(s, _)| s == style);
                    chrome_style_chip(app, ui, d, style, is_active, amount_pct, col_w);
                }
            });
        }
        ui.add_enabled_ui(recorded_style.is_some(), |ui| {
            if text_button(ui, "irChromeClearStyle", "Clear Style", false)
                .on_hover_text(crate::i18n::tr("Clear the active Look Preset (9 style sections; keeps Exposure, WB, and base matrix)"))
                .clicked()
            {
                run(app, ui, "develop.irClearStyle", json!({"scope": "chromeStyle"}));
            }
        });
    });
    let out = slider(ui, &STYLE_AMOUNT_SPEC, amount_pct, true, None);
    if out.drag_started {
        ui.data_mut(|m| m.insert_temp(drag_id, true));
    }
    if let Some(v) = out.value {
        ui.data_mut(|m| m.insert_temp(amt_id, v));
        if let Some((st, _)) = active_style {
            if out.drag_stopped {
                ui.data_mut(|m| m.insert_temp(drag_id, false));
                run(app, ui, "develop.irChromeStyle", json!({"style": st.id(), "amount": v}));
            } else {
                app.hover_preview = Some(HoverPreview {
                    label: format!("{}: {} ({:.0}%)", crate::i18n::tr("Look Presets"), crate::i18n::tr(st.label()), v),
                    settings: preview_chrome_style(d, st, v / 100.0),
                });
            }
        } else if out.drag_stopped {
            ui.data_mut(|m| m.insert_temp(drag_id, false));
        }
    } else if out.drag_stopped || out.cancelled {
        ui.data_mut(|m| m.insert_temp(drag_id, false));
    }

    sub_title(ui, "Color Grading");
    control(app, ui, d, "color.vibrance", true);
    control(app, ui, d, "color.saturation", true);
    ui.add_space(4.0);

    let hsl_id = egui::Id::unique("irAeroHslOpen");
    let hsl_open: bool = ui.data(|m| m.get_temp(hsl_id)).unwrap_or(false);
    if flyout_row(ui, "irAeroHsl", "Foliage & Sky HSL", Icon::Radial, hsl_open)
        .on_hover_text(crate::i18n::tr("Fine-tune Hue, Saturation, and Luminance for Red, Orange, Yellow foliage and Blue sky"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(hsl_id, !hsl_open));
    }
    if hsl_open {
        for (title, band) in [("Red", "red"), ("Orange", "orange"), ("Yellow", "yellow"), ("Blue", "blue")] {
            sub_title(ui, title);
            for attr in ["hue", "sat", "lum"] {
                control(app, ui, d, &format!("mixer.{band}.{attr}"), true);
            }
        }
    }

    let calib_id = egui::Id::unique("irAeroCalibOpen");
    let calib_open: bool = ui.data(|m| m.get_temp(calib_id)).unwrap_or(false);
    if flyout_row(ui, "irAeroCalib", "Primary Calibration", Icon::Sliders, calib_open)
        .on_hover_text(crate::i18n::tr("Adjust scene-linear Red, Green, and Blue primary hue and saturation"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(calib_id, !calib_open));
    }
    if calib_open {
        for (title, k) in [("Red Primary", "red"), ("Green Primary", "green"), ("Blue Primary", "blue")] {
            sub_title(ui, title);
            control(app, ui, d, &format!("calibration.{k}Hue"), true);
            control(app, ui, d, &format!("calibration.{k}Sat"), true);
        }
    }
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    use lightcraft_engine::Session;
    use lightcraft_pipeline::ir_chrome::{IrChromeBase, IrChromeFinish, IrChromeStyle, active_chrome_look, active_chrome_style};
    use serde_json::json;

    use crate::headless::Headless;
    use crate::state::{RIGHT_WIDTH, RightPanel, ViewMode};
    use crate::{LightcraftApp, Services};

    const T: Duration = Duration::from_secs(20);
    const SETTLE: Duration = Duration::from_secs(60);

    fn app_with_nikon_raw(tag: &str) -> (Headless, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lc-ir-chrome-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let mut ph =
            Photo::new(pid, Source::File { path: dir.join("DSC_1407.NEF").to_string_lossy().into() }, "DSC_1407.NEF", "NEF", 600, 400, "2026-12-02");
        ph.kind = MediaKind::Raw;
        ph.meta.make = "NIKON CORPORATION".into();
        ph.meta.camera = "NIKON CORPORATION NIKON Z f".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        app.ui.open_sections.clear();
        let mut h = Headless::new(app, [1200.0, 3000.0], 1.0);
        h.settle(SETTLE);
        (h, dir)
    }

    fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
        h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r)
    }

    fn assert_fits(h: &Headless, panel: egui::Rect, ids: &[&str]) {
        for id in ids {
            let r = widget(h, id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(r.left() >= panel.left() - 0.5 && r.right() <= panel.right() + 0.5, "{id} {r:?} overflows {panel:?}");
        }
    }

    #[test]
    fn aerochrome_section_fits_previews_and_applies_chrome_and_80a_looks() {
        let (mut h, dir) = app_with_nikon_raw("section");
        h.request("ui.set", json!({"rightWidth": RIGHT_WIDTH.min}), T);
        h.settle(SETTLE);
        let panel = widget(&h, "panel:right_panel").expect("right panel");

        h.app.run("section.irAerochrome", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "button:irFcSwapRB").is_none(), "Swap R<->B must not appear in AEROCHROME");
        assert!(widget(&h, "button:irAeroImportDcp").is_none(), "legacy DCP controls must stay hidden by default");
        assert_fits(
            &h,
            panel,
            &[
                "check:irAeroLegacyDcp",
                "icon:irAeroWbPicker",
                "icon:irAeroMixerPicker",
                "button:irAeroResetMixer",
                "button:irAeroNeutralWb",
                "slider:light.exposure",
                "irChromeBase:own-aerochrome-e6-standard",
                "irChromeBase:own-aerochrome-e6-deep",
                "irChromeBase:own-aerochrome-e6-lite",
                "irChromeBase:own-aerochrome-e6-compat",
                "irChromeBase:own-aerochrome-e6-portrait",
                "flyout:irChromeMoreBands",
                "irChromeBase:own-80a-aerochrome-match",
                "irChromeBase:own-80a-native",
                "button:irChromeFinish:base",
                "button:irChromeFinish:e6",
                "button:irChromeFinish:portrait",
                "button:irChromeFinish:coral",
                "button:irChromeRolloff",
                "irChromeStyle:true-crimson",
                "irChromeStyle:faded-vintage",
                "irChromeStyle:summer-vintage",
                "irChromeStyle:autumn-vintage",
                "irChromeStyle:deep-red-cobalt",
                "irChromeStyle:nuclear-magenta",
                "slider:irChromeStyleAmount",
                "flyout:irAeroHsl",
                "flyout:irAeroCalib",
            ],
        );

        assert_eq!(h.request("ui.clickWidget", json!({"id": "check:irAeroLegacyDcp"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_fits(&h, panel, &["irAeroProfile:lc.color", "button:irAeroImportDcp", "button:irAeroBrowseProfiles"]);

        // Expand More Filter Bands, HSL, and Calibration flyouts and check fit
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irChromeMoreBands"}), T)["ok"], true);
        h.step();
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irAeroHsl"}), T)["ok"], true);
        h.step();
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irAeroCalib"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_fits(
            &h,
            panel,
            &["irChromeBase:own-aerochrome-e6-soviet", "irChromeBase:own-aerochrome-e6-aerored", "slider:mixer.red.hue", "slider:calibration.redHue"],
        );

        // Hover preview on Standard base
        assert_eq!(h.request("ui.hoverWidget", json!({"id": "irChromeBase:own-aerochrome-e6-standard"}), T)["ok"], true);
        let preview = h.app.hover_preview.as_ref().expect("hover preview");
        assert_eq!(active_chrome_look(&preview.settings), Some((IrChromeBase::Standard, IrChromeFinish::MatrixOnly, false)));

        // Click Standard -> hover Classic E-6 finish -> click Classic E-6 -> click Highlight Roll-off -> switch to 80A Native -> toggle finish off -> undo
        assert_eq!(h.request("ui.clickWidget", json!({"id": "irChromeBase:own-aerochrome-e6-standard"}), T)["ok"], true);
        h.settle(SETTLE);
        let pid = h.app.session.active().unwrap();
        assert_eq!(active_chrome_look(&h.app.session.develop_of(pid).unwrap()), Some((IrChromeBase::Standard, IrChromeFinish::MatrixOnly, false)));

        assert_eq!(h.request("ui.hoverWidget", json!({"id": "button:irChromeFinish:e6"}), T)["ok"], true);
        let preview_e6 = h.app.hover_preview.as_ref().expect("hover preview e6");
        assert_eq!(active_chrome_look(&preview_e6.settings), Some((IrChromeBase::Standard, IrChromeFinish::ClassicE6, false)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irChromeFinish:e6"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_chrome_look(&h.app.session.develop_of(pid).unwrap()), Some((IrChromeBase::Standard, IrChromeFinish::ClassicE6, false)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irChromeRolloff"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_chrome_look(&h.app.session.develop_of(pid).unwrap()), Some((IrChromeBase::Standard, IrChromeFinish::ClassicE6, true)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irChromeBase:own-80a-native"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(
            active_chrome_look(&h.app.session.develop_of(pid).unwrap()),
            Some((IrChromeBase::Cooling80ANative, IrChromeFinish::ClassicE6, true))
        );

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irChromeFinish:e6"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(
            active_chrome_look(&h.app.session.develop_of(pid).unwrap()),
            Some((IrChromeBase::Cooling80ANative, IrChromeFinish::MatrixOnly, true))
        );

        h.app.run("edit.undo", json!({})).unwrap();
        h.settle(SETTLE);
        assert_eq!(
            active_chrome_look(&h.app.session.develop_of(pid).unwrap()),
            Some((IrChromeBase::Cooling80ANative, IrChromeFinish::ClassicE6, true))
        );

        assert_look_presets_preview_apply_and_undo(&mut h, pid);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn assert_look_presets_preview_apply_and_undo(h: &mut Headless, pid: lightcraft_catalog::PhotoId) {
        assert_eq!(h.request("ui.hoverWidget", json!({"id": "irChromeStyle:true-crimson"}), T)["ok"], true);
        let preview_style = h.app.hover_preview.as_ref().expect("hover preview style");
        assert_eq!(active_chrome_style(&preview_style.settings), Some(IrChromeStyle::TrueCrimson));
        assert_eq!(active_chrome_look(&preview_style.settings).map(|(_, f, _)| f), Some(IrChromeFinish::MatrixOnly));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irChromeStyle:true-crimson"}), T)["ok"], true);
        h.settle(SETTLE);
        let d_after = h.app.session.develop_of(pid).unwrap();
        assert_eq!(active_chrome_style(&d_after), Some(IrChromeStyle::TrueCrimson));
        assert_eq!(active_chrome_look(&d_after).map(|(_, f, _)| f), Some(IrChromeFinish::MatrixOnly));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irChromeStyle:nuclear-magenta"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_chrome_style(&h.app.session.develop_of(pid).unwrap()), Some(IrChromeStyle::NuclearMagenta));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irChromeStyle:nuclear-magenta"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_chrome_style(&h.app.session.develop_of(pid).unwrap()), None);

        h.app.run("edit.undo", json!({})).unwrap();
        h.settle(SETTLE);
        assert_eq!(active_chrome_style(&h.app.session.develop_of(pid).unwrap()), Some(IrChromeStyle::NuclearMagenta));
    }
}
