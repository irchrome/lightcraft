//! The Debayer panel (`RightPanel::Debayer`): monochrome/custom RAW debayering, 2×2 phase
//! diagnostics & equalization, camera/serial defaults, defect suppression, and inline Mono Film
//! presets + tone controls so monochrome shooting doesn't require tab switching.

use egui::{Align2, RichText, Sense, pos2, vec2};
use lightcraft_catalog::PhotoId;
use lightcraft_develop::{DebayerMode, EqualizeMethod};
use serde_json::json;

use crate::LightcraftApp;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{divider, flyout_row, register, text_button};

use super::edit::{control, sub_title};

fn debayer_mode_tip(mode: DebayerMode) -> &'static str {
    match mode {
        DebayerMode::Auto => {
            "Automatic: colour demosaic for standard Bayer/X-Trans RAWs, or Mono Raw when a native monochrome sensor or saved camera rule matches"
        }
        DebayerMode::MonoRaw => "Read every sensor photosite 1:1 as monochrome luminance without colour demosaicing",
        DebayerMode::MonoEqualized => "Read photosites 1:1 and equalize 2×2 sub-grid gains to remove microlens or stripped-CFA checkerboard",
        DebayerMode::MonoSuperpixel => {
            "Bin each 2×2 photosite quad into one monochrome pixel for half resolution, lower noise, and zero checkerboard"
        }
        DebayerMode::MonoChannelR => "Extract only red-filtered photosites and interpolate monochrome luminance from same-channel neighbours",
        DebayerMode::MonoChannelG => "Extract only green-filtered photosites and interpolate monochrome luminance from same-channel neighbours",
        DebayerMode::MonoChannelB => "Extract only blue-filtered photosites and interpolate monochrome luminance from same-channel neighbours",
        DebayerMode::ColorAhd => "Force adaptive homogeneity-directed colour demosaicing (useful for A/B comparison on converted sensors)",
        DebayerMode::ColorBilinear => "Force fast bilinear colour demosaicing",
    }
}

fn equalize_method_tip(eq: EqualizeMethod) -> &'static str {
    match eq {
        EqualizeMethod::Off => "Disable automatic 2×2 sub-grid phase equalization",
        EqualizeMethod::Global => "Apply one global 4-phase gain estimated from smooth regions across the frame",
        EqualizeMethod::Adaptive => "Fit a 2D optical surface plus local tile residuals to compensate radial microlens and corner shading",
    }
}

fn set_debayer(app: &mut LightcraftApp, ui: &egui::Ui, params: serde_json::Value) {
    if let Err(e) = app.run("debayer.set", params) {
        app.toast(ui.ctx(), e);
    }
}

pub fn show(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let t = Tokens::get(ui.ctx());
    let d = app.session.develop_of(id).unwrap_or_default();
    let photo = app.session.catalog.photo(id).cloned();

    // Header + Reset button
    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    ui.painter().text(pos2(hr.left() + 24.0, hr.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Debayer"), t.semibold(15.0), t.text);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            if let Some(cam) = photo.as_ref().and_then(|p| p.meta.camera_name()) {
                ui.add(egui::Label::new(RichText::new(cam).font(t.font(12.0)).color(t.text_dim)).truncate());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if text_button(ui, "debayerReset", "Reset", !d.debayer.is_default())
                    .on_hover_text(crate::i18n::tr("Reset debayer mode, phase equalization, and sensor repair settings to defaults"))
                    .clicked()
                {
                    let _ = app.run("develop.resetSection", json!({"section": "debayer"}));
                }
            });
        });
    });

    body(app, ui, id, "debayerMono", true);
}

/// Inline section body rendered inside `Edit` under `> MONO / DEBAYER` right above `IR-FALSE-COLOR`.
pub fn section_body(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId) {
    let d = app.session.develop_of(id).unwrap_or_default();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if text_button(ui, "editMonoDebayerReset", "Reset Debayer", !d.debayer.is_default())
                    .on_hover_text(crate::i18n::tr("Reset debayer mode, phase equalization, and sensor repair settings to defaults"))
                    .clicked()
                {
                    let _ = app.run("develop.resetSection", json!({"section": "debayer"}));
                }
            });
        });
    });
    body(app, ui, id, "editMonoDebayer", false);
}

fn body(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, mono_id_prefix: &str, include_tone_and_grain: bool) {
    let t = Tokens::get(ui.ctx());
    let d = app.session.develop_of(id).unwrap_or_default();
    let photo = app.session.catalog.photo(id).cloned();
    let eff = photo.as_ref().map(|p| app.session.media.effective_debayer(p)).unwrap_or(d.debayer);
    let rule = photo.as_ref().and_then(|p| app.session.media.matching_debayer_rule(p)).cloned();
    let facts = app.session.source_info(id);

    // Live sensor & 2x2 phase diagnostics
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 8 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let sensor_kind = if let Some(diag) = &facts.mono_diagnostics {
            if diag.native_mono {
                crate::i18n::tr("Native 1-Channel Monochrome Sensor")
            } else {
                crate::i18n::tr("Converted Monochrome Sensor (CFA Header)")
            }
        } else if facts.raw {
            crate::i18n::tr("Color CFA Sensor — use BWIR for colour-channel B&W")
        } else {
            crate::i18n::tr("Rendered Image (No Bayer Mosaic)")
        };
        ui.label(RichText::new(sensor_kind).font(t.semibold(12.0)).color(t.text_label));

        if let Some(diag) = &facts.mono_diagnostics {
            if diag.already_equalized {
                let r = ui.label(
                    RichText::new(crate::i18n::tr("Already equalized / single-channel — 2×2 phase correction skipped"))
                        .font(t.font(11.0))
                        .color(t.accent),
                );
                register(ui, "notice:debayerAlreadyEqualized", r.rect);
            }
            let [r00, r01, r10, r11] = diag.raw_phase_ratios;
            ui.label(RichText::new(format!("2×2 Raw Phases:  {r00:.3}  {r01:.3} / {r10:.3}  {r11:.3}")).font(t.font(11.5)).color(t.text_dim));
            ui.label(
                RichText::new(format!(
                    "Maze: {:.2}% → {:.2}% · Corners: {:.2}% → {:.2}%",
                    diag.maze_before_pct, diag.maze_after_pct, diag.corner_maze_before_pct, diag.corner_maze_after_pct
                ))
                .font(t.font(11.5))
                .color(t.text_dim),
            );
            ui.label(
                RichText::new(format!("Hot: {} · Dead: {}", diag.hot_pixels_fixed, diag.dead_pixels_fixed)).font(t.font(11.5)).color(t.text_dim),
            );
            if (diag.meter_gain - 1.0).abs() > 0.01 {
                ui.label(RichText::new(format!("Auto-meter: ×{:.2}", diag.meter_gain)).font(t.font(11.5)).color(t.accent));
            }
        }

        // Per-camera / per-serial default rule
        if let Some(p) = &photo
            && !p.meta.camera.trim().is_empty()
        {
            let serial_key = egui::Id::unique(("debayerMatchSerial", mono_id_prefix));
            let mut serial_only: bool = ui.data(|m| m.get_temp(serial_key)).unwrap_or(false);
            if !p.meta.serial_number.trim().is_empty() {
                let r = ui
                    .checkbox(&mut serial_only, crate::i18n::tr("Match Serial Number"))
                    .on_hover_text(crate::i18n::tr("Bind the saved debayer rule only to this specific camera body serial number"));
                register(ui, "check:debayerMatchSerial", r.rect);
                if r.changed() {
                    ui.data_mut(|m| m.insert_temp(serial_key, serial_only));
                }
            }
            ui.horizontal_wrapped(|ui| {
                if text_button(ui, "debayerRememberCamera", "Remember for Camera", rule.is_some())
                    .on_hover_text(crate::i18n::tr("Save the current debayer settings as the automatic default for photos from this camera"))
                    .clicked()
                {
                    match app.run("debayer.setCameraDefault", json!({"serialOnly": serial_only})) {
                        Ok(_) => app.toast(ui.ctx(), crate::i18n::tr("Saved camera debayer rule")),
                        Err(e) => app.toast(ui.ctx(), e),
                    }
                }
                if rule.is_some()
                    && text_button(ui, "debayerClearCamera", "Clear Rule", false)
                        .on_hover_text(crate::i18n::tr("Remove the saved automatic debayer rule for this camera"))
                        .clicked()
                {
                    let _ = app.run("debayer.clearCameraDefault", json!({}));
                }
            });
            if let Some(r) = &rule {
                ui.label(
                    RichText::new(crate::i18n::tr_format!("Camera rule: {}", crate::i18n::tr(r.debayer.mode.label())))
                        .font(t.font(11.0))
                        .color(t.accent),
                );
            }
        }
    });

    divider(ui);

    // Debayer Mode
    sub_title(ui, "Debayer Mode");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 8 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if text_button(ui, "debayerClipping", "Clipping Warnings (J)", app.ui.show_clipping)
                .on_hover_text(crate::i18n::tr("Toggle shadow and highlight clipping overlay (J)"))
                .clicked()
            {
                let _ = app.run("view.clipping", json!({}));
            }
        });
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        let is_native_mono = facts.mono_diagnostics.as_ref().is_some_and(|diag| diag.native_mono);
        ui.horizontal_wrapped(|ui| {
            for mode in DebayerMode::ALL {
                let is_cfa_channel = matches!(mode, DebayerMode::MonoChannelR | DebayerMode::MonoChannelG | DebayerMode::MonoChannelB);
                let label = if mode == DebayerMode::Auto && rule.is_some() { "Auto (Rule)" } else { mode.label() };
                ui.add_enabled_ui(!(is_native_mono && is_cfa_channel), |ui| {
                    if text_button(ui, &format!("debayerMode:{}", mode.as_str()), label, d.debayer.mode == mode)
                        .on_hover_text(crate::i18n::tr(debayer_mode_tip(mode)))
                        .clicked()
                    {
                        set_debayer(app, ui, json!({"mode": mode.as_str()}));
                    }
                });
            }
        });
    });

    // 2x2 Phase Equalization & Sensor Repair
    let is_native_mono = facts.mono_diagnostics.as_ref().is_some_and(|diag| diag.native_mono);
    sub_title(ui, "2×2 Phase Equalization");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.add_enabled_ui(!is_native_mono, |ui| {
            ui.horizontal_wrapped(|ui| {
                for eq in EqualizeMethod::ALL {
                    if text_button(ui, &format!("debayerEq:{}", eq.as_str()), eq.label(), eff.equalize == eq)
                        .on_hover_text(crate::i18n::tr(equalize_method_tip(eq)))
                        .clicked()
                    {
                        set_debayer(app, ui, json!({"equalize": eq.as_str()}));
                    }
                }
            });
        });
    });
    control(app, ui, &d, "debayer.equalizeStrength", !is_native_mono);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        let mut hot = d.debayer.mono_hot_pixels;
        let r_hot = ui
            .checkbox(&mut hot, crate::i18n::tr("Hot Pixels (Mono)"))
            .on_hover_text(crate::i18n::tr("Detect and replace isolated bright hot pixels during monochrome raw readout"));
        register(ui, "check:debayerHotPixels", r_hot.rect);
        if r_hot.changed() {
            set_debayer(app, ui, json!({"hotPixels": hot}));
        }

        let mut dead = d.debayer.mono_dead_pixels;
        let r_dead = ui
            .checkbox(&mut dead, crate::i18n::tr("Dead Pixels (Mono)"))
            .on_hover_text(crate::i18n::tr("Detect and replace isolated dark or dead photosites from stripped-sensor conversion"));
        register(ui, "check:debayerDeadPixels", r_dead.rect);
        if r_dead.changed() {
            set_debayer(app, ui, json!({"deadPixels": dead}));
        }

        let mut meter = d.debayer.auto_meter;
        let r_meter = ui
            .checkbox(&mut meter, crate::i18n::tr("Auto Meter (p99)"))
            .on_hover_text(crate::i18n::tr("Normalize monochrome raw exposure using the 99th-percentile highlight level"));
        register(ui, "check:debayerAutoMeter", r_meter.rect);
        if r_meter.changed() {
            set_debayer(app, ui, json!({"autoMeter": meter}));
        }
    });

    let gains_id = egui::Id::unique(("debayerPhaseGainsOpen", mono_id_prefix));
    let gains_open: bool = ui.data(|m| m.get_temp(gains_id)).unwrap_or(false);
    if flyout_row(ui, "debayerPhaseGains", "Manual Phase Gains", Icon::Sliders, gains_open)
        .on_hover_text(crate::i18n::tr("Manually trim multiplicative gains for each of the four (row%2, col%2) sensor phases"))
        .clicked()
    {
        ui.data_mut(|m| m.insert_temp(gains_id, !gains_open));
    }
    if gains_open {
        for c in ["debayer.phase00", "debayer.phase01", "debayer.phase10", "debayer.phase11"] {
            control(app, ui, &d, c, true);
        }
    }

    ui.add_space(4.0);
    divider(ui);

    // Inline Mono Film Presets (all 29 clean-room presets + Gamma + Film Look + Toners)
    sub_title(ui, "Mono Film Presets");
    super::mono_looks::show(app, ui, &d, mono_id_prefix);

    if include_tone_and_grain {
        ui.add_space(4.0);
        divider(ui);

        // Quick Tone & Grain controls so monochrome workflow stays on this single tab
        sub_title(ui, "Tone & Grain");
        for c in [
            "light.exposure",
            "light.contrast",
            "light.highlights",
            "light.shadows",
            "light.whites",
            "light.blacks",
            "effects.clarity",
            "grain.amount",
            "vignette.amount",
        ] {
            control(app, ui, &d, c, true);
        }
        ui.add_space(10.0);
    } else {
        control(app, ui, &d, "grain.amount", true);
        ui.add_space(6.0);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lightcraft_develop::{DebayerMode, Treatment};
    use lightcraft_engine::Session;
    use lightcraft_engine::mono_presets::MONO_PRESETS;
    use serde_json::json;

    use crate::headless::Headless;
    use crate::state::{RightPanel, ViewMode};
    use crate::{LightcraftApp, Services};

    const T: Duration = Duration::from_secs(20);
    const SETTLE: Duration = Duration::from_secs(60);

    fn widget(h: &Headless, id: &str) -> Option<egui::Rect> {
        h.app.widgets.iter().rev().find(|(w, _)| w == id).map(|(_, r)| *r)
    }

    #[test]
    fn debayer_tab_renders_controls_and_all_29_presets_and_preserves_mode() {
        let s = Session::with_demo();
        let pid = s.active().unwrap();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        let mut h = Headless::new(app, [1200.0, 2200.0], 1.0);
        h.settle(SETTLE);

        assert!(widget(&h, "icon:debayer").is_some(), "tool strip must show Debayer icon");
        h.app.run("panel.debayer", json!({})).unwrap();
        h.settle(SETTLE);
        assert_eq!(h.app.ui.right, RightPanel::Debayer);

        assert!(widget(&h, "button:debayerMode:monoEqualized").is_some());
        assert!(widget(&h, "button:debayerEq:adaptive").is_some());
        for spec in MONO_PRESETS {
            assert!(widget(&h, &format!("debayerMono:{}", spec.id)).is_some(), "missing {} in Debayer tab", spec.id);
        }

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:debayerMode:monoEqualized"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(h.app.session.develop_of(pid).unwrap().debayer.mode, DebayerMode::MonoEqualized);

        assert_eq!(h.request("ui.clickWidget", json!({"id": "debayerMono:mono-silver-halide"}), T)["ok"], true);
        h.settle(SETTLE);
        let d = h.app.session.develop_of(pid).unwrap();
        assert_eq!(d.debayer.mode, DebayerMode::MonoEqualized);
        assert_eq!(d.treatment, Treatment::Bw);
        assert!((d.mono.hd_curve_s - 2.0).abs() < 1e-6);
    }

    #[test]
    fn ir_mono_section_renders_all_29_mono_presets() {
        let s = Session::with_demo();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        let mut h = Headless::new(app, [1200.0, 2200.0], 1.0);
        h.settle(SETTLE);

        h.app.run("section.irMono", json!({"solo": true})).unwrap();
        h.settle(SETTLE);

        assert!(widget(&h, "irMonoMix:monoRed").is_some());
        for spec in MONO_PRESETS {
            assert!(widget(&h, &format!("irMonoFilm:{}", spec.id)).is_some(), "missing {} in IR-MONO section", spec.id);
        }
    }

    #[test]
    fn edit_panel_shows_mono_debayer_section_above_ir_sections() {
        let s = Session::with_demo();
        let pid = s.active().unwrap();
        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        let mut h = Headless::new(app, [1200.0, 2200.0], 1.0);
        h.settle(SETTLE);

        let sec = widget(&h, "section:monoDebayer").expect("section:monoDebayer in Edit panel");
        let ir = widget(&h, "section:irFalseColor").expect("section:irFalseColor");
        assert!(sec.bottom() <= ir.top() + 2.0, "MONO / DEBAYER should appear above IR-FALSE-COLOR");

        h.app.run("section.monoDebayer", json!({"solo": true})).unwrap();
        h.settle(SETTLE);

        assert!(widget(&h, "button:debayerMode:monoEqualized").is_some());
        assert!(widget(&h, "button:debayerEq:adaptive").is_some());
        for spec in MONO_PRESETS {
            assert!(widget(&h, &format!("editMonoDebayer:{}", spec.id)).is_some(), "missing {} in MONO / DEBAYER section", spec.id);
        }
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:debayerMode:monoEqualized"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(h.app.session.develop_of(pid).unwrap().debayer.mode, DebayerMode::MonoEqualized);
    }

    #[test]
    fn pure_mono_hides_colour_controls_and_keeps_tone_grain_and_clipping() {
        use lightcraft_catalog::{MediaKind, Op, Photo, Source};
        let dir = std::env::temp_dir().join(format!("lc-pure-mono-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Session::new();
        let pid = s.catalog.alloc_photo_id();
        let mut ph = Photo::new(
            pid,
            Source::File { path: dir.join("MONO_0001.DNG").to_string_lossy().into() },
            "MONO_0001.DNG",
            "DNG",
            600,
            400,
            "2026-12-29",
        );
        ph.kind = MediaKind::Raw;
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();
        s.execute("debayer.set", &json!({"mode": "monoEqualized"})).unwrap();

        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        app.ui.open_sections.clear();
        for sec in ["monoDebayer", "light", "effects", "detail", "optics"] {
            app.ui.open_sections.push(sec.into());
        }
        if !app.ui.flyout_open("curve") {
            app.ui.toggle_flyout("curve");
        }
        let mut h = Headless::new(app, [1200.0, 3200.0], 1.0);
        h.settle(SETTLE);

        // Colour-specific controls must stay hidden in pure monochrome sensor mode.
        assert!(widget(&h, "section:color").is_none());
        assert!(widget(&h, "section:calibration").is_none());
        assert!(widget(&h, "slider:detail.nrColor").is_none());
        assert!(widget(&h, "check:optics.removeCA").is_none());
        assert!(widget(&h, "flyout:defringe").is_none());
        assert!(widget(&h, "curveChannel:red").is_none());
        assert!(widget(&h, "button:bw").is_none());
        assert!(widget(&h, "button:fix").is_none());

        // Essential monochrome tone, detail, grain, and clipping controls remain reachable.
        assert!(widget(&h, "edit:monoSensorBadge").is_some());
        assert!(widget(&h, "button:monoClipping").is_some());
        assert!(widget(&h, "button:debayerClipping").is_some());
        assert!(widget(&h, "curveChannel:master").is_some());
        assert!(widget(&h, "slider:light.exposure").is_some());
        assert!(widget(&h, "slider:effects.clarity").is_some());
        assert!(widget(&h, "slider:detail.nrLuminance").is_some());
        assert!(widget(&h, "slider:grain.amount").is_some());

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:monoClipping"}), T)["ok"], true);
        assert!(h.app.ui.show_clipping);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
