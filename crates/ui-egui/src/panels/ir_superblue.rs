//! Fork (irchrome/lightcraft, infrared): dedicated `IR-SUPERBLUE` section in `Edit`.
//!
//! Native dual-band SuperBlue (BG3) workflow without an incompatible `R<->B` channel swap:
//! camera-bound DCP profiles, 1300 K WB & neutral pickers, primary sky bases (`SB Snow Cobalt`
//! and `SB Vivid Gold` plus 5 additional clean-room bases), native OkLCh foliage colour chips
//! (`Base | Yellow | Orange | Red | Pink`), subtractive monochrome mixes, and sky/foliage HSL.

use egui::{CornerRadius, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{MediaKind, PhotoId};
use lightcraft_develop::DevelopSettings;
use lightcraft_engine::cmd::dcp_profiles::is_dcp_id;
use lightcraft_pipeline::ir_superblue::{SuperBlueBase, SuperBlueFoliage, active_superblue_look, preview_superblue_look};
use lightcraft_pipeline::ir_swap::active_hub_ir_mix;
use lightcraft_pipeline::ir_swap::catalog::{HUB_IR_MIXES, HubIrMixSpec};
use serde_json::json;

use super::edit::{control, sub_title};
use super::ir_edit::{
    IrWbContext, is_chrome_profile, legacy_dcp_profile_block, picker_bar_with_wb_tip, pure_mono_guard_banner, raw_channel_clip_banner, wb_controls,
};
use super::ir_mix::{render_group, run};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{flyout_row, one_line, register, text_button};
use crate::{HoverPreview, LightcraftApp};

fn superblue_base_tip(base: SuperBlueBase) -> &'static str {
    match base {
        SuperBlueBase::SnowCobalt => "Crisp white infrared foliage with deep cobalt-blue sky; click again to toggle off",
        SuperBlueBase::VividGold => "Rich golden-amber infrared foliage against vivid cobalt sky; click again to toggle off",
        SuperBlueBase::CobaltGold => "Balanced warm gold foliage with saturated royal-blue sky; click again to toggle off",
        SuperBlueBase::VividOrange => "Punchy warm orange foliage paired with deep blue sky; click again to toggle off",
        SuperBlueBase::AutumnAmber => "Earthy autumn-bronze foliage with natural sky separation; click again to toggle off",
        SuperBlueBase::CoralAzure => "Warm coral-tinted foliage against bright azure sky; click again to toggle off",
        SuperBlueBase::NeutralFilm => "Restrained film-like contrast with gentle gold foliage and clean neutrals; click again to toggle off",
    }
}

fn superblue_foliage_tip(foliage: SuperBlueFoliage) -> &'static str {
    match foliage {
        SuperBlueFoliage::Base => "Keep the selected Sky Base's native foliage tone without additional hue rotation",
        SuperBlueFoliage::BrightYellow => "Shift dual-band infrared foliage to bright sunlit yellow while keeping blue skies untouched",
        SuperBlueFoliage::BrightOrange => "Shift dual-band infrared foliage to warm vivid orange while keeping blue skies untouched",
        SuperBlueFoliage::BrightRed => "Shift dual-band infrared foliage to deep crimson-red while keeping blue skies untouched",
        SuperBlueFoliage::BrightPink => "Shift dual-band infrared foliage to vibrant magenta-pink while keeping blue skies untouched",
    }
}

fn base_row(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    d: &DevelopSettings,
    base: SuperBlueBase,
    current_foliage: SuperBlueFoliage,
    active: bool,
    prominent: bool,
) {
    let t = Tokens::get(ui.ctx());
    let row_w = ui.available_width().max(40.0);
    let label = crate::i18n::tr(base.label());
    let height = if prominent { 26.0 } else { 24.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, height), Sense::click());
    crate::widgets::announce_selected(&resp, label.to_string(), active);
    register(ui, format!("irSbBase:{}", base.id()), r);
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
        && let Ok(preview) = preview_superblue_look(d, base, current_foliage)
    {
        app.hover_preview = Some(HoverPreview { label: format!("SuperBlue: {}", base.label()), settings: preview });
    }
    let resp = resp.on_hover_text(format!("{label}\n{}", crate::i18n::tr(superblue_base_tip(base))));
    if resp.clicked() {
        run(app, ui, "develop.superBlueLook", json!({"base": base.id(), "foliage": current_foliage.id()}));
    }
}

/// Body of the `IR-SUPERBLUE` section in `Edit`.
pub fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, develops_raw: bool, raw_kelvin: bool) {
    let t = Tokens::get(ui.ctx());
    pure_mono_guard_banner(app, ui, id, d);
    raw_channel_clip_banner(app, ui, id, "irSb");

    let tag_status = lightcraft_engine::cmd::ir::verify_superblue_tagging(&app.session, id);
    if tag_status["confirmed"] != serde_json::Value::Bool(true) {
        let why = tag_status["reason"].as_str().unwrap_or("Unconfirmed SuperBlue camera/filter tagging.");
        egui::Frame::NONE
            .fill(t.inset)
            .stroke(Stroke::new(1.0, t.button_border))
            .corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .outer_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 })
            .show(ui, |ui| {
                let r = ui.add(egui::Label::new(egui::RichText::new(format!("▲ {why}")).size(11.0).color(t.text_label)).wrap());
                register(ui, "notice:irSbTagStatus", r.rect);
            });
    }

    if lightcraft_pipeline::ir_chrome::active_or_recorded_chrome_style(d).is_some() || d.ir_style.is_some() {
        egui::Frame::NONE
            .fill(t.inset)
            .stroke(Stroke::new(1.0, t.accent))
            .corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .outer_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 })
            .show(ui, |ui| {
                let r = ui.add(
                    egui::Label::new(
                        egui::RichText::new(crate::i18n::tr("▲ Active style/grain from another mode is still applied to this photo."))
                            .size(11.0)
                            .color(t.accent),
                    )
                    .wrap(),
                );
                register(ui, "notice:irSbForeignStyle", r.rect);
                crate::widgets::announce_live(&r);
                if text_button(ui, "irSbClearForeignStyle", "Clear Foreign Style", false).clicked()
                    && let Err(e) = app.run("develop.irClearStyle", json!({"scope": "auto"}))
                {
                    app.toast_error(ui.ctx(), e);
                }
            });
    }

    let ir_dcps: Vec<(String, String)> = if app.ui.legacy_dcp_selection {
        app.session
            .imported_profiles_for(Some(id))
            .into_iter()
            .filter(|(pid, name, _)| is_dcp_id(pid) && !is_chrome_profile(pid, name))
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
        "Camera Profile",
        "irSb",
        &ir_dcps,
        "No IR camera profiles for this camera yet.",
        "Import custom camera colour profiles (.dcp) or 3D LUTs from disk",
        false,
    );

    sub_title(ui, "White Balance");
    picker_bar_with_wb_tip(
        app,
        ui,
        "irSbWbPicker",
        "irSbMixerPicker",
        "irSbResetMixer",
        "White Balance Selector (W) — pick white clouds or neutral grey (not foliage)",
    );
    wb_controls(app, ui, d, develops_raw, raw_kelvin, IrWbContext::SuperBlue);
    control(app, ui, d, "light.exposure", true);

    let active_look = active_superblue_look(d);
    let active_base = active_look.map(|(b, _)| b);
    let current_foliage = active_look.map(|(_, f)| f).unwrap_or(SuperBlueFoliage::Base);

    sub_title(ui, "Sky Base");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for base in SuperBlueBase::PRIMARY {
            base_row(app, ui, d, base, current_foliage, active_base == Some(base), true);
        }
    });

    let more_id = egui::Id::unique("irSbMoreBasesOpen");
    let more_open: bool = ui.data(|m| m.get_temp(more_id)).unwrap_or(false);
    if flyout_row(ui, "irSbMoreBases", "More Sky Bases", Icon::Sliders, more_open)
        .on_hover_text(crate::i18n::tr("Show or hide additional dual-band sky and foliage base matrices"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(more_id, !more_open));
    }
    if more_open {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for base in SuperBlueBase::EXTRA {
                base_row(app, ui, d, base, current_foliage, active_base == Some(base), false);
            }
        });
    }

    sub_title(ui, "Foliage Color");
    let target_base = active_base.unwrap_or(SuperBlueBase::SnowCobalt);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for foliage in SuperBlueFoliage::ALL {
                let active = active_look.is_some_and(|(_, f)| f == foliage);
                let resp = text_button(ui, &format!("irSbFoliage:{}", foliage.id()), foliage.label(), active)
                    .on_hover_text(crate::i18n::tr(superblue_foliage_tip(foliage)));
                if resp.hovered()
                    && !active
                    && let Ok(preview) = preview_superblue_look(d, target_base, foliage)
                {
                    app.hover_preview = Some(HoverPreview { label: format!("SuperBlue: {}", foliage.label()), settings: preview });
                }
                if resp.clicked() {
                    run(app, ui, "develop.superBlueLook", json!({"base": target_base.id(), "foliage": foliage.id()}));
                }
            }
        });
    });

    let active_mix_id = active_hub_ir_mix(d).map(|s| s.id);
    let sb_monos: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(|s| s.family == "mono" && s.filters.contains(&"superblue")).collect();
    if !sb_monos.is_empty() {
        sub_title(ui, "SuperBlue Mono");
        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            render_group(app, ui, d, active_mix_id, None, "irSbMono", &sb_monos);
        });
    }

    control(app, ui, d, "color.vibrance", true);
    control(app, ui, d, "color.saturation", true);
    ui.add_space(4.0);

    let hsl_id = egui::Id::unique("irSbHslOpen");
    let hsl_open: bool = ui.data(|m| m.get_temp(hsl_id)).unwrap_or(false);
    if flyout_row(ui, "irSbHsl", "Foliage & Sky HSL", Icon::Radial, hsl_open)
        .on_hover_text(crate::i18n::tr("Fine-tune hue, saturation, and luminance of foliage and sky colour bands"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(hsl_id, !hsl_open));
    }
    if hsl_open {
        for (title, band) in [("Red", "red"), ("Orange", "orange"), ("Yellow", "yellow"), ("Blue", "blue"), ("Purple", "purple")] {
            sub_title(ui, title);
            for attr in ["hue", "sat", "lum"] {
                control(app, ui, d, &format!("mixer.{band}.{attr}"), true);
            }
        }
    }
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    use lightcraft_engine::Session;
    use lightcraft_pipeline::ir_superblue::{SuperBlueBase, SuperBlueFoliage, active_superblue_look};
    use serde_json::json;

    use crate::headless::Headless;
    use crate::state::{RIGHT_WIDTH, RightPanel, ViewMode};
    use crate::{LightcraftApp, Services};

    const T: Duration = Duration::from_secs(20);
    const SETTLE: Duration = Duration::from_secs(60);

    fn app_with_olympus_raw(tag: &str) -> (Headless, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lc-ir-sb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let mut ph =
            Photo::new(pid, Source::File { path: dir.join("PB160010.ORF").to_string_lossy().into() }, "PB160010.ORF", "ORF", 600, 400, "2026-12-01");
        ph.kind = MediaKind::Raw;
        ph.meta.make = "OLYMPUS CORPORATION".into();
        ph.meta.camera = "OLYMPUS CORPORATION E-M1MarkII".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        app.ui.open_sections.clear();
        let mut h = Headless::new(app, [1200.0, 2200.0], 1.0);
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
    fn ir_superblue_section_fits_previews_and_applies_base_and_foliage() {
        let (mut h, dir) = app_with_olympus_raw("section");
        let sb = widget(&h, "section:irSuperBlue").expect("irSuperBlue");
        let aero = widget(&h, "section:irAerochrome").expect("irAerochrome");
        let light = widget(&h, "section:light").expect("light");
        assert!(aero.bottom() <= sb.top() + 2.0 && sb.bottom() <= light.top() + 2.0, "IR-SUPERBLUE must sit above Light");

        h.request("ui.set", json!({"rightWidth": RIGHT_WIDTH.min}), T);
        h.settle(SETTLE);
        let panel = widget(&h, "panel:right_panel").expect("right panel");

        h.app.run("section.irSuperBlue", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "button:irFcSwapRB").is_none(), "Swap R<->B must not appear in IR-SUPERBLUE");
        assert!(widget(&h, "button:irSbImportDcp").is_none(), "legacy DCP controls must stay hidden by default");
        assert_fits(
            &h,
            panel,
            &[
                "notice:irSbTagStatus",
                "check:irSbLegacyDcp",
                "icon:irSbWbPicker",
                "icon:irSbMixerPicker",
                "button:irSbResetMixer",
                "slider:light.exposure",
                "irSbBase:sb-snow-cobalt",
                "irSbBase:sb-vivid-gold",
                "flyout:irSbMoreBases",
                "button:irSbFoliage:base",
                "button:irSbFoliage:yellow",
                "button:irSbFoliage:orange",
                "button:irSbFoliage:red",
                "button:irSbFoliage:pink",
                "irSbMono:sb-mono-wood",
                "irSbMono:sb-mono-soft",
                "flyout:irSbHsl",
            ],
        );

        assert_eq!(h.request("ui.clickWidget", json!({"id": "check:irSbLegacyDcp"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_fits(&h, panel, &["irSbProfile:lc.color", "button:irSbImportDcp", "button:irSbBrowseProfiles"]);

        // Expand More Sky Bases & HSL flyout and check fit
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irSbMoreBases"}), T)["ok"], true);
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irSbHsl"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_fits(&h, panel, &["irSbBase:sb-vivid-orange", "irSbBase:sb-neutral-tame", "slider:mixer.purple.hue"]);

        // Hover preview on SB Vivid Gold
        assert_eq!(h.request("ui.hoverWidget", json!({"id": "irSbBase:sb-vivid-gold"}), T)["ok"], true);
        let preview = h.app.hover_preview.as_ref().expect("hover preview");
        assert_eq!(active_superblue_look(&preview.settings), Some((SuperBlueBase::VividGold, SuperBlueFoliage::Base)));

        // Click Snow Cobalt -> hover Red -> click Red -> switch to Vivid Gold (keeps Red) -> click Red again (back to Base) -> Undo
        assert_eq!(h.request("ui.clickWidget", json!({"id": "irSbBase:sb-snow-cobalt"}), T)["ok"], true);
        h.settle(SETTLE);
        let pid = h.app.session.active().unwrap();
        assert_eq!(active_superblue_look(&h.app.session.develop_of(pid).unwrap()), Some((SuperBlueBase::SnowCobalt, SuperBlueFoliage::Base)));

        assert_eq!(h.request("ui.hoverWidget", json!({"id": "button:irSbFoliage:red"}), T)["ok"], true);
        let preview_red = h.app.hover_preview.as_ref().expect("hover preview red");
        assert_eq!(active_superblue_look(&preview_red.settings), Some((SuperBlueBase::SnowCobalt, SuperBlueFoliage::BrightRed)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irSbFoliage:red"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_superblue_look(&h.app.session.develop_of(pid).unwrap()), Some((SuperBlueBase::SnowCobalt, SuperBlueFoliage::BrightRed)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irSbBase:sb-vivid-gold"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_superblue_look(&h.app.session.develop_of(pid).unwrap()), Some((SuperBlueBase::VividGold, SuperBlueFoliage::BrightRed)));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irSbFoliage:red"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(active_superblue_look(&h.app.session.develop_of(pid).unwrap()), Some((SuperBlueBase::VividGold, SuperBlueFoliage::Base)));

        h.app.run("edit.undo", json!({})).unwrap();
        h.settle(SETTLE);
        assert_eq!(active_superblue_look(&h.app.session.develop_of(pid).unwrap()), Some((SuperBlueBase::VividGold, SuperBlueFoliage::BrightRed)));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
