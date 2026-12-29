//! Clean-room monochrome film presets (29 looks) + film curve, halation, NR, base gamma, and quick toners.
//! Shared between the `Debayer` panel and the `IR-MONO` section inside `Edit`.

use egui::{CornerRadius, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use lightcraft_develop::{DevelopSettings, MonoGamma, MonoToner, Treatment, apply_partial};
use lightcraft_engine::mono_presets::{MONO_PRESETS, MonoPresetSpec};
use serde_json::json;

use crate::theme::Tokens;
use crate::widgets::{announce_selected, boxed_menu_dropdown, one_line, register, text_button};
use crate::{HoverPreview, LightcraftApp};

use super::edit::{control, sub_title};

const CATEGORIES: [&str; 5] = ["All", "Film", "Contrast", "Soft", "Tech"];

fn mono_category_tip(cat: &str) -> &'static str {
    match cat {
        "Film" => "Show classic silver-halide emulsion curves with balanced grain and tonal response",
        "Contrast" => "Show high-contrast dramatic monochrome presets for deep blacks and bright infrared foliage",
        "Soft" => "Show low-contrast, lifted-shadow, and atmospheric monochrome presets",
        "Tech" => "Show fine-grained, extended-latitude technical and architectural monochrome presets",
        _ => "Show all 29 monochrome film presets",
    }
}

fn mono_toner_tip(toner: MonoToner) -> &'static str {
    match toner {
        MonoToner::None => "Pure neutral black-and-white tones without split print tinting",
        MonoToner::Sepia => "Warm classic brown-amber darkroom sepia toning across midtones and shadows",
        MonoToner::WarmSilver => "Subtle warm-tone silver-gelatin fibre paper warmth",
        MonoToner::Selenium => "Cool plum-violet shadow depth with crisp neutral highlights",
        MonoToner::Platinum => "Smooth neutral-warm platinum-palladium tonal tint",
        MonoToner::Cyanotype => "Prussian-blue iron-salt print toning",
    }
}

fn preset_matches(d: &DevelopSettings, s: &MonoPresetSpec) -> bool {
    let eq = |a: f64, b: f64| (a - b).abs() < 0.15;
    d.treatment == Treatment::Bw
        && eq(d.light.exposure, (s.exposure * 0.02).clamp(-5.0, 5.0))
        && eq(d.light.contrast, (s.contrast * 1.15).clamp(-100.0, 100.0))
        && eq(d.light.highlights, -(s.highlights * 1.1).clamp(-100.0, 100.0))
        && eq(d.light.shadows, (s.shadows * 1.2).clamp(-100.0, 100.0))
        && eq(d.light.whites, (s.white_point * 2.2).clamp(-100.0, 100.0))
        && eq(d.light.blacks, -(s.black_point * 2.2).clamp(-100.0, 100.0))
        && eq(d.vignette.amount, -(s.vignette * 1.1).clamp(-100.0, 100.0))
        && eq(d.grain.amount, (s.grain * 1.1).clamp(0.0, 100.0))
        && eq(d.mono.nr_strength, s.nr_strength)
        && eq(d.mono.hd_curve_s, s.hd_curve_s)
        && eq(d.mono.halation_amount, s.halation_amount)
}

fn preset_row(app: &mut LightcraftApp, ui: &mut Ui, d: &DevelopSettings, spec: &MonoPresetSpec, widget_id: &str) {
    let t = Tokens::get(ui.ctx());
    let active = preset_matches(d, spec);
    let row_w = ui.available_width().max(40.0);
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, 24.0), Sense::click());
    announce_selected(&resp, crate::i18n::tr(spec.name), active);
    register(ui, widget_id, r);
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
    let galley = one_line(p, crate::i18n::tr(spec.name), t.font(12.0), text_c, (row_w - 58.0).max(16.0));
    p.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    let cat_text = crate::i18n::tr(spec.category);
    p.text(pos2(r.right() - 7.0, r.center().y), egui::Align2::RIGHT_CENTER, cat_text, t.font(10.5), t.text_dim);

    if resp.hovered() && !active {
        let mut s = apply_partial(d, &spec.settings(), 1.0);
        if !s.section_enabled("monoFilm") {
            s.set_section_enabled("monoFilm", true);
        }
        app.hover_preview = Some(HoverPreview { label: crate::i18n::tr_format!("Mono Film: {}", crate::i18n::tr(spec.name)), settings: s });
    }
    let tip = format!("{}\n{}", crate::i18n::tr(spec.name), crate::i18n::tr(spec.description));
    let resp = resp.on_hover_text(tip);
    if resp.clicked()
        && let Err(e) = app.run("mono.applyLook", json!({"id": spec.id}))
    {
        app.toast(ui.ctx(), e);
    }
}

/// Renders the 29 clean-room Mono Film presets (with category filter and hover preview),
/// base gamma curve selector, H&D / halation / NR sliders, and quick print toners.
pub fn show(app: &mut LightcraftApp, ui: &mut Ui, d: &DevelopSettings, id_prefix: &str) {
    let t = Tokens::get(ui.ctx());
    let cat_key = egui::Id::unique(("monoLookCat", id_prefix));
    let selected_cat: String = ui.data(|m| m.get_temp(cat_key)).unwrap_or_else(|| "All".to_string());

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.label(
            RichText::new(crate::i18n::tr("Replaces treatment (B&W), light, vignette, grain, mono film; keeps debayer, WB, and mixer."))
                .size(10.5)
                .color(t.text_dim),
        );
        ui.spacing_mut().item_spacing.y = 4.0;
        let has_mono_look = d.treatment == Treatment::Bw
            || !d.mono.is_default()
            || d.ir_style.as_ref().is_some_and(|st| st.kind == lightcraft_develop::IrStyleKind::MonoLook);
        ui.horizontal_wrapped(|ui| {
            for cat in CATEGORIES {
                if text_button(ui, &format!("{id_prefix}Cat:{cat}"), cat, selected_cat == cat)
                    .on_hover_text(crate::i18n::tr(mono_category_tip(cat)))
                    .clicked()
                {
                    ui.data_mut(|m| m.insert_temp(cat_key, cat.to_string()));
                }
            }
            ui.add_enabled_ui(has_mono_look, |ui| {
                if text_button(ui, &format!("{id_prefix}ClearLook"), "Clear Film Look", false)
                    .on_hover_text(crate::i18n::tr("Return treatment to Color and clear Mono film look settings"))
                    .clicked()
                    && let Err(e) = app.run("develop.irClearStyle", json!({"scope": "monoLook"}))
                {
                    app.toast(ui.ctx(), e);
                }
            });
        });
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        for spec in MONO_PRESETS {
            if selected_cat != "All" && spec.category != selected_cat {
                continue;
            }
            preset_row(app, ui, d, spec, &format!("{id_prefix}:{}", spec.id));
        }

        ui.add_space(6.0);
        ui.label(RichText::new(crate::i18n::tr("Base Gamma")).font(t.semibold(11.5)).color(t.text_dim));
        let items: Vec<(MonoGamma, &str, &str)> = MonoGamma::ALL.iter().map(|&g| (g, g.label(), g.as_str())).collect();
        let next_gamma = boxed_menu_dropdown(ui, &format!("{id_prefix}-gamma"), "Base Gamma", &items, d.mono.gamma, ui.available_width().max(120.0));
        if let Some(g) = next_gamma
            && let Err(e) = app.run("mono.setFilm", json!({"gamma": g.as_str()}))
        {
            app.toast(ui.ctx(), e);
        }

        ui.add_space(4.0);
        ui.label(RichText::new(crate::i18n::tr("Print Toner")).font(t.semibold(11.5)).color(t.text_dim));
        ui.horizontal_wrapped(|ui| {
            for toner in MonoToner::ALL {
                if text_button(ui, &format!("{id_prefix}Toner:{}", toner.as_str()), toner.label(), d.mono.toner == toner)
                    .on_hover_text(crate::i18n::tr(mono_toner_tip(toner)))
                    .clicked()
                    && let Err(e) = app.run("mono.setFilm", json!({"toner": toner.as_str()}))
                {
                    app.toast(ui.ctx(), e);
                }
            }
        });
    });

    if d.mono.toner != MonoToner::None {
        control(app, ui, d, "mono.tonerAmount", true);
    }
    sub_title(ui, "Film Look");
    control(app, ui, d, "mono.hdCurve", true);
    control(app, ui, d, "mono.halationAmount", true);
    control(app, ui, d, "mono.halationThreshold", true);
    control(app, ui, d, "mono.nrStrength", true);
}
