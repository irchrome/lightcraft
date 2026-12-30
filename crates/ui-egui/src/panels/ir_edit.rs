//! Fork (irchrome/lightcraft, infrared): dedicated infrared sections inside the `Edit` panel:
//! - `IR-FALSE-COLOR`: neutral pickers, WB, sRGB false-color mixes (built-in + hub catalog), vibrance/saturation
//! - `IR-MONO`: neutral pickers, infrared monochrome mixes, tone & contrast controls
//! - `AEROCHROME`: camera-bound Chrome/80A DCP profiles, WB, clean-room IR Chrome (Classic E-6) & 80A looks, HSL & calibration
//! - `IR-SUPERBLUE`: dual-band SuperBlue sky bases, native OkLCh foliage palette, and mono mixes

use egui::{CornerRadius, Sense, Stroke, StrokeKind, pos2, vec2};
use lightcraft_catalog::{MediaKind, PhotoId};
use lightcraft_develop::DevelopSettings;
use lightcraft_engine::cmd::dcp_profiles::is_dcp_id;
use lightcraft_pipeline::ir_swap::catalog::{HUB_IR_MIXES, HubIrMixSpec};
use lightcraft_pipeline::ir_swap::{active_hub_ir_mix, choose_hub_ir_mix};
use serde_json::json;

use super::edit::{REL_TEMP, REL_TINT, apply_slider_out, control, k_to_rel, rel_to_k, sub_title};
use super::ir_mix::{render_group, reset_swap_preview, run};
use crate::icons::Icon;
use crate::ir_keywords::{Section, follow_photo};
use crate::theme::Tokens;
use crate::widgets::{HitArea, HitAreaOutput, divider, icon_button, one_line, register, text_button};
use crate::{HoverPreview, LightcraftApp};

const FALSE_COLOR_FAMILIES: &[(&str, &str)] = &[
    ("all", "All"),
    ("swap", "Swaps"),
    ("swap-variant", "Swap Variants"),
    ("creative", "Creative"),
    ("fit", "Fitted Looks"),
    ("builtin", "Built-in"),
];

pub(super) fn is_chrome_profile(pid: &str, name: &str) -> bool {
    let p = pid.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    p.contains("chrome") || p.contains("aero") || p.contains("80a") || n.contains("chrome") || n.contains("aero") || n.contains("80a")
}

/// True when `(pid, name)` is a legacy Adobe-workaround `Infrared Temp` `.dcp` profile
/// (superseded by built-in `Color` + wide `wb.irTemp` / `wb.irTint`).
pub(crate) fn is_legacy_infrared_temp_dcp(pid: &str, name: &str) -> bool {
    if !is_dcp_id(pid) {
        return false;
    }
    let has_marker = |s: &str| {
        s.contains("infrared temp") || s.contains("infrrared temp") || s.contains("infrared -") || s.contains("infrared +") || s.contains("ir temp")
    };
    has_marker(&pid.to_ascii_lowercase()) || has_marker(&name.to_ascii_lowercase())
}

fn ir_section_tip(id: &str) -> &'static str {
    match id {
        "monoDebayer" => "Monochrome sensor debayering, 2×2 phase equalization, defect repair, and monochrome film looks (⌥-click for Solo Mode)",
        "irFalseColor" => {
            "550–850 nm false-colour infrared workflow: camera profile, wide IR white balance, and sRGB channel swaps (⌥-click for Solo Mode)"
        }
        "irMono" => "High-contrast infrared monochrome mixes, monochrome film curves, print toners, and tone controls (⌥-click for Solo Mode)",
        "irAerochrome" => {
            "Dual-band IR Chrome (Classic E-6) and 80A cooling filter looks with zero R↔B swap, neutral WB anchor, and highlight roll-off (⌥-click for Solo Mode)"
        }
        "irSuperBlue" => {
            "Dual-band SuperBlue sky base matrices, OkLab foliage colour palette, and subtractive monochrome mixes (⌥-click for Solo Mode)"
        }
        _ => "Click to expand or collapse section (⌥-click for Solo Mode)",
    }
}

fn family_filter_tip(key: &str) -> &'static str {
    match key {
        "all" => "Show all clean-room false-colour infrared channel mixes",
        "swap" => "Show full channel swaps and primary false-colour infrared mixes",
        "swap-variant" => "Show partial, cyclic, and minus-blue channel swap variations",
        "creative" => "Show stylized two-strip and creative false-colour infrared mixes",
        "fit" => "Show calibrated foliage-and-sky fitted 3×3 infrared matrices",
        "builtin" => "Show core built-in sRGB channel permutations and partial swaps",
        _ => "Filter infrared channel mixes by family",
    }
}

fn ir_section_header(ui: &mut egui::Ui, id: &str, title: &str, open: bool) -> HitAreaOutput {
    let title = crate::i18n::tr(title);
    let t = Tokens::get(ui.ctx());
    let font = Tokens::role(ui, craft::theme::TypeRole::BodyStrong);
    let w = ui.available_width();
    let h = if open { 34.0 } else { 24.0 };
    let (_, r) = ui.allocate_space(vec2(w, h));
    let resp = HitArea::new(title.to_string(), ui.scope_id().with(("section", id))).widget(format!("section:{id}")).expanded(open).show_at(ui, r);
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

fn ir_section(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    section: Section,
    title: &str,
    reveal: Option<Section>,
    body: impl FnOnce(&mut LightcraftApp, &mut egui::Ui),
) {
    let id = section.edit_id();
    let open = app.ui.section_open(id);
    let resp = ir_section_header(ui, id, title, open);
    let resp = resp.on_hover_text(crate::i18n::tr(ir_section_tip(id)));
    if reveal == Some(section) {
        resp.scroll_to_me(Some(egui::Align::TOP));
    }
    if resp.clicked() {
        let solo = ui.input(|i| i.modifiers.alt);
        if let Err(e) = app.run(&format!("section.{id}"), json!({"solo": solo})) {
            app.toast(ui.ctx(), e);
        }
    }
    super::edit::solo_context_menu(app, ui, &resp, id, title);
    if open {
        if app.ui.ir_keyword_navigation.section == Some(section) {
            let label = crate::i18n::tr_format!("Opened {section} from keywords", section = crate::i18n::tr(title));
            let response = ui.label(egui::RichText::new(label).color(Tokens::get(ui.ctx()).text_dim));
            crate::widgets::announce_live(&response);
        }
        ui.push_id(("irSection", id), |ui| body(app, ui));
        divider(ui);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IrWbContext {
    Aerochrome,
    SuperBlue,
    FalseColor,
    GeneralColor,
}

impl IrWbContext {
    fn presets(self) -> &'static [lightcraft_develop::ir_wb::IrWbScalePreset] {
        use lightcraft_develop::ir_wb::IrWbScalePreset as P;
        match self {
            Self::Aerochrome => &[P::AerochromeFine, P::AerochromeUltraFine, P::Full],
            Self::SuperBlue => &[P::SuperBlueFine, P::Full],
            Self::FalseColor | Self::GeneralColor => &[P::FalseColorFine, P::Full],
        }
    }

    fn default_preset(self, d: &DevelopSettings) -> lightcraft_develop::ir_wb::IrWbScalePreset {
        use lightcraft_develop::ir_wb::{IrWbAxis, IrWbScalePreset as P, fine_offset_from_slider};
        use lightcraft_pipeline::local::{active_channel_permutation, ir_wb_to_display};
        let perm = active_channel_permutation(d);
        let anchor = d.wb.ir_anchor.unwrap_or([d.wb.ir_temp, d.wb.ir_tint]);
        let (anc_t, anc_ti) = ir_wb_to_display(anchor[0], anchor[1], perm);
        let (disp_t, disp_ti) = ir_wb_to_display(d.wb.ir_temp, d.wb.ir_tint, perm);
        let off_t = fine_offset_from_slider(anc_t, disp_t, IrWbAxis::Temp).abs();
        let off_ti = fine_offset_from_slider(anc_ti, disp_ti, IrWbAxis::Tint).abs();
        match self {
            Self::Aerochrome => {
                if off_t <= 10.0 + 1e-6 && off_ti <= 5.0 + 1e-6 {
                    P::AerochromeFine
                } else {
                    P::Full
                }
            }
            Self::SuperBlue => {
                if off_t <= 20.0 + 1e-6 && off_ti <= 10.0 + 1e-6 {
                    P::SuperBlueFine
                } else {
                    P::Full
                }
            }
            Self::FalseColor | Self::GeneralColor => {
                if d.wb.ir_anchor.is_some() && off_t <= 40.0 + 1e-6 && off_ti <= 20.0 + 1e-6 {
                    P::FalseColorFine
                } else {
                    P::Full
                }
            }
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Aerochrome => "aerochrome",
            Self::SuperBlue => "superBlue",
            Self::FalseColor => "falseColor",
            Self::GeneralColor => "generalColor",
        }
    }
}

pub(crate) fn ir_wb_sliders(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings) {
    ir_wb_sliders_for(app, ui, d, IrWbContext::GeneralColor);
}

pub(crate) fn ir_wb_sliders_for(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, ctx_kind: IrWbContext) {
    use lightcraft_develop::controls::{self, ControlSpec, Section as CtrlSec, Track};
    use lightcraft_develop::ir_wb::{IrWbAxis, IrWbScalePreset, available_fine_range, fine_offset_from_slider};
    use lightcraft_pipeline::local::{active_channel_permutation, ir_wb_from_display, ir_wb_to_display};

    let t = Tokens::get(ui.ctx());
    let mode_key = egui::Id::unique(("irWbScaleMode", ctx_kind.key(), app.session.active(), d.wb.ir_anchor.is_some()));
    let selected: IrWbScalePreset = ui.data(|m| m.get_temp(mode_key)).unwrap_or_else(|| ctx_kind.default_preset(d));
    let perm = active_channel_permutation(d);
    let anchor = d.wb.ir_anchor.unwrap_or([d.wb.ir_temp, d.wb.ir_tint]);
    let (anc_t, anc_ti) = ir_wb_to_display(anchor[0], anchor[1], perm);
    let (disp_t, disp_ti) = ir_wb_to_display(d.wb.ir_temp, d.wb.ir_tint, perm);
    let off_t = fine_offset_from_slider(anc_t, disp_t, IrWbAxis::Temp);
    let off_ti = fine_offset_from_slider(anc_ti, disp_ti, IrWbAxis::Tint);

    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 2 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for &preset in ctx_kind.presets() {
                if text_button(ui, &format!("irWbScale:{}:{}", ctx_kind.key(), preset.label()), preset.label(), selected == preset)
                    .on_hover_text(crate::i18n::tr("Switch between anchored log-gain fine trim and full ±200 IR white-balance scale"))
                    .clicked()
                {
                    ui.data_mut(|m| m.insert_temp(mode_key, preset));
                }
            }
        });
    });

    if selected == IrWbScalePreset::Full {
        if perm == [0, 1, 2] {
            control(app, ui, d, "wb.irTemp", true);
            control(app, ui, d, "wb.irTint", true);
        } else {
            if let Some(spec_t) = controls::find("wb.irTemp") {
                let out_t = crate::widgets::slider(ui, spec_t, disp_t, true, None);
                apply_slider_out(app, spec_t, out_t, |app, v| {
                    let (ir_t, ir_ti) = ir_wb_from_display(v, disp_ti, perm);
                    app.run("develop.set", json!({"values": {"wb.irTemp": ir_t, "wb.irTint": ir_ti}}))
                });
            }
            if let Some(spec_ti) = controls::find("wb.irTint") {
                let out_ti = crate::widgets::slider(ui, spec_ti, disp_ti, true, None);
                apply_slider_out(app, spec_ti, out_ti, |app, v| {
                    let (ir_t, ir_ti) = ir_wb_from_display(disp_t, v, perm);
                    app.run("develop.set", json!({"values": {"wb.irTemp": ir_t, "wb.irTint": ir_ti}}))
                });
            }
        }
    } else {
        let win_t = selected.window_temp();
        let win_ti = selected.window_tint();
        let (lo_t, hi_t) = available_fine_range(anc_t, win_t, IrWbAxis::Temp);
        let (lo_ti, hi_ti) = available_fine_range(anc_ti, win_ti, IrWbAxis::Tint);
        let base_text = if d.wb.ir_anchor.is_some() {
            crate::i18n::tr_format!("Base: Temp {temp:+.1} · Tint {tint:+.1}", temp = anc_t, tint = anc_ti)
        } else {
            crate::i18n::tr_format!("Base: Current ({temp:+.1} · {tint:+.1})", temp = anc_t, tint = anc_ti)
        };
        egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 2 }).show(ui, |ui| {
            ui.label(egui::RichText::new(base_text).size(11.0).color(t.text_dim));
        });
        let fine_temp_spec = ControlSpec {
            id: "wb.irFineTemp",
            label: "Fine Temp",
            section: CtrlSec::Color,
            min: -win_t,
            max: win_t,
            default: 0.0,
            step: selected.step(),
            decimals: 1,
            track: Track::Temp,
        };
        let fine_tint_spec = ControlSpec {
            id: "wb.irFineTint",
            label: "Fine Tint",
            section: CtrlSec::Color,
            min: -win_ti,
            max: win_ti,
            default: 0.0,
            step: selected.step(),
            decimals: 1,
            track: Track::Tint,
        };
        let out_of_window = off_t.abs() > win_t + 1e-3 || off_ti.abs() > win_ti + 1e-3;
        let out_t = crate::widgets::slider(ui, &fine_temp_spec, off_t.clamp(-win_t, win_t), !out_of_window, None);
        apply_slider_out(app, &fine_temp_spec, out_t, |app, v| app.run("develop.irWbTrim", json!({"tempOffset": v, "windowTemp": win_t})));
        let out_ti = crate::widgets::slider(ui, &fine_tint_spec, off_ti.clamp(-win_ti, win_ti), !out_of_window, None);
        apply_slider_out(app, &fine_tint_spec, out_ti, |app, v| app.run("develop.irWbTrim", json!({"tintOffset": v, "windowTint": win_ti})));

        if out_of_window {
            let msg = crate::i18n::tr_format!(
                "Current offset ({ot:+.1} / {oti:+.1}) exceeds {label} — switch scale or Set Current as Base",
                ot = off_t,
                oti = off_ti,
                label = selected.label()
            );
            egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 2 }).show(ui, |ui| {
                let r = ui.label(egui::RichText::new(msg).size(11.0).color(t.accent));
                register(ui, "notice:irWbOutOfWindow", r.rect);
                crate::widgets::announce_live(&r);
            });
        }

        let temp_limited = lo_t > -win_t + 1e-3 || hi_t < win_t - 1e-3;
        let tint_limited = lo_ti > -win_ti + 1e-3 || hi_ti < win_ti - 1e-3;
        if temp_limited || tint_limited {
            let msg = if temp_limited && tint_limited {
                crate::i18n::tr_format!(
                    "▲ ±200 limit: Temp {tl:+.1}..{th:+.1} · Tint {il:+.1}..{ih:+.1}",
                    tl = lo_t,
                    th = hi_t,
                    il = lo_ti,
                    ih = hi_ti
                )
            } else if temp_limited {
                crate::i18n::tr_format!("▲ ±200 limit: Temp {tl:+.1}..{th:+.1}", tl = lo_t, th = hi_t)
            } else {
                crate::i18n::tr_format!("▲ ±200 limit: Tint {il:+.1}..{ih:+.1}", il = lo_ti, ih = hi_ti)
            };
            egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 2 }).show(ui, |ui| {
                let r = ui.label(egui::RichText::new(msg).size(11.0).color(t.accent));
                register(ui, "notice:irWbLimit", r.rect);
                crate::widgets::announce_live(&r);
            });
        }
    }

    let has_offset = d.wb.ir_anchor.is_some() && (off_t.abs() > 0.01 || off_ti.abs() > 0.01);
    let can_set_anchor =
        (d.wb.ir_temp.abs() > 1e-6 || d.wb.ir_tint.abs() > 1e-6) && (d.wb.ir_anchor.is_none() || off_t.abs() > 0.01 || off_ti.abs() > 0.01);
    let has_base =
        d.wb.mode != lightcraft_develop::WbMode::AsShot || d.wb.ir_temp.abs() > 1e-6 || d.wb.ir_tint.abs() > 1e-6 || d.wb.ir_anchor.is_some();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add_enabled_ui(can_set_anchor, |ui| {
            if text_button(ui, "irWbSetAnchor", "Set Current as Base", false)
                .on_hover_text(crate::i18n::tr("Save the current wide IR WB values as the fine-trim base anchor"))
                .clicked()
            {
                run(app, ui, "develop.irWbTrim", json!({"setAnchor": true}));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_enabled_ui(has_offset, |ui| {
                if text_button(ui, "irWbClearOffset", "Clear Offset", false)
                    .on_hover_text(crate::i18n::tr(
                        "Return to the saved WB anchor (zero fine offset only; keeps Exposure, Contrast, Channel Mixer, and Style)",
                    ))
                    .clicked()
                {
                    run(app, ui, "develop.irWbClearOffset", json!({}));
                }
            });
            ui.add_enabled_ui(has_base, |ui| {
                if text_button(ui, "irWbResetBase", "Reset Base", false)
                    .on_hover_text(crate::i18n::tr(
                        "Reset White Balance and fine anchor to As Shot without touching Channel Mixer, Exposure, Contrast, or Style",
                    ))
                    .clicked()
                {
                    run(app, ui, "develop.irWbResetBase", json!({}));
                }
            });
        });
    });
}

pub(super) fn wb_controls(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    d: &DevelopSettings,
    develops_raw: bool,
    raw_kelvin: bool,
    ctx_kind: IrWbContext,
) {
    if develops_raw && !is_dcp_id(&d.profile.id) {
        ir_wb_sliders_for(app, ui, d, ctx_kind);
    } else if raw_kelvin {
        control(app, ui, d, "wb.temp", true);
        control(app, ui, d, "wb.tint", true);
    } else {
        let out = crate::widgets::slider(ui, &REL_TEMP, k_to_rel(d.wb.temp), true, None);
        apply_slider_out(app, &REL_TEMP, out, |app, v| app.run("develop.set", json!({"control": "wb.temp", "value": rel_to_k(v)})));
        let out = crate::widgets::slider(ui, &REL_TINT, d.wb.tint.clamp(-100.0, 100.0), true, None);
        apply_slider_out(app, &REL_TINT, out, |app, v| app.run("develop.set", json!({"control": "wb.tint", "value": v})));
    }
}

pub(super) fn picker_bar_with_wb_tip(app: &mut LightcraftApp, ui: &mut egui::Ui, wb_id: &str, mixer_id: &str, reset_id: &str, wb_tip: &str) {
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal_wrapped(|ui| {
            let wb_active = app.ui.tool == "wbPicker";
            if icon_button(ui, wb_id, Icon::Picker, vec2(28.0, 28.0), wb_active, true, wb_tip).clicked() {
                if wb_active {
                    app.ui.tool.clear();
                } else if let Err(e) = app.run("tool.wbPicker", json!({})) {
                    app.toast(ui.ctx(), e);
                }
            }
            ui.label(egui::RichText::new(crate::i18n::tr("Source Neutral (WB)")).size(11.0).color(t.text_label))
                .on_hover_text(crate::i18n::tr(wb_tip));
        });
        ui.horizontal_wrapped(|ui| {
            let mix_active = app.ui.tool == "mixerPicker";
            let mix_tip = "Post-Mix Grey (Mixer) — samples white-balanced signal and adjusts Channel Mixer to neutralize grey after mixing (leaves WB & Exposure untouched)";
            if icon_button(ui, mixer_id, Icon::Target, vec2(28.0, 28.0), mix_active, true, mix_tip).clicked() {
                if mix_active {
                    app.ui.tool.clear();
                } else if let Err(e) = app.run("tool.mixerPicker", json!({})) {
                    app.toast(ui.ctx(), e);
                }
            }
            ui.label(egui::RichText::new(crate::i18n::tr("Post-Mix Grey (Mixer)")).size(11.0).color(t.text_label))
                .on_hover_text(crate::i18n::tr(mix_tip));
        });
        ui.horizontal_wrapped(|ui| {
            if text_button(ui, reset_id, "Reset WB & Mix", false)
                .on_hover_text(crate::i18n::tr(
                    "Reset ONLY White Balance (to As Shot, clearing fine anchor), Channel Mixer, active IR mix, and Chrome E-6 finish/roll-off; preserves manual Contrast, Exposure, Vibrance, Saturation, Curves, Grain, and Look Presets",
                ))
                .clicked()
            {
                let _ = app.run("develop.irReset", json!({}));
            }
        });
    });
}

pub(super) fn picker_bar(app: &mut LightcraftApp, ui: &mut egui::Ui, wb_id: &str, mixer_id: &str, reset_id: &str) {
    picker_bar_with_wb_tip(
        app,
        ui,
        wb_id,
        mixer_id,
        reset_id,
        "White Balance Selector (W) — pick foliage or grey to neutralize (works with Color or an IR DCP)",
    );
}

fn swap_rb_primary_row(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, active: bool) {
    let t = Tokens::get(ui.ctx());
    let row_w = ui.available_width().max(40.0);
    let label = crate::i18n::tr("Swap Red and Blue (sRGB)");
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, 26.0), Sense::click());
    crate::widgets::announce_selected(&resp, label.to_string(), active);
    register(ui, "button:irFcSwapRB", r);
    let fill = if active {
        t.tool_active
    } else if resp.hovered() {
        t.hover
    } else {
        t.button
    };
    let border = if active { t.accent } else { t.button_border };
    let p = ui.painter();
    p.rect(r, CornerRadius::same(4), fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let galley = one_line(p, label, t.semibold(12.0), t.text, (row_w - 14.0).max(16.0));
    p.galley(r.center() - galley.size() / 2.0, galley, t.text);
    if resp.hovered()
        && !active
        && let Some(spec) = HUB_IR_MIXES.iter().find(|s| s.ir_mix_id == Some("swapRB"))
    {
        let mut s = d.clone();
        if choose_hub_ir_mix(&mut s, spec).is_ok() {
            if !s.section_enabled("channelMixer") {
                s.set_section_enabled("channelMixer", true);
            }
            app.hover_preview = Some(HoverPreview { label: format!("IR Mix: {}", spec.name), settings: s });
        }
    }
    let resp = resp.on_hover_text(crate::i18n::tr(
        "Swap Red and Blue between sRGB primaries for classic false-colour infrared (turns amber sky azure while keeping white neutral; click again to turn off)",
    ));
    if resp.clicked() {
        run(app, ui, "develop.mixerSwapRBsRGB", json!({}));
    }
}

pub(super) fn preview_only_dcp_notice(app: &LightcraftApp, ui: &mut egui::Ui, id: PhotoId, is_raw: bool, widget_id: &str, t: &Tokens) {
    let preview_only_raw = is_raw && (app.session.catalog.photo(id).is_some_and(|p| p.preview_only.is_some()) || !app.session.source_info(id).raw);
    if preview_only_raw {
        ui.add_space(2.0);
        let r = ui.label(
            egui::RichText::new(crate::i18n::tr(
                "Embedded JPEG preview only — camera DCP profiles need raw decoding (use a Nikon HE build for Nikon HE NEF, or convert to DNG).",
            ))
            .size(11.5)
            .color(t.accent),
        );
        register(ui, widget_id, r.rect);
    }
}

/// Shared camera-profile selector block for IR Edit sections.
///
/// Built-in `Color` + wide `wb.irTemp`/`wb.irTint` is the primary workflow, so legacy `.dcp`
/// selection is hidden behind `Enable DCP selection (legacy)` (`UiState::legacy_dcp_selection`).
/// If the active photo already uses a `.dcp` profile while the toggle is off, the active `.dcp`
/// and `Color` stay visible so the user can always return to `Color` in one click.
#[allow(clippy::too_many_arguments)]
pub(super) fn legacy_dcp_profile_block(
    app: &mut LightcraftApp,
    ui: &mut egui::Ui,
    d: &DevelopSettings,
    id: PhotoId,
    is_raw: bool,
    section_title: &str,
    prefix: &str,
    dcps: &[(String, String)],
    empty_msg: &str,
    import_tip: &str,
    show_preview_notice: bool,
) {
    let t = Tokens::get(ui.ctx());
    let profile_prefix = format!("{prefix}Profile");
    sub_title(ui, section_title);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let mut enabled = app.ui.legacy_dcp_selection;
        let cb = ui
            .checkbox(&mut enabled, crate::i18n::tr("Enable DCP selection (legacy)"))
            .on_hover_text(crate::i18n::tr(
                "Show legacy camera .dcp profiles (such as Infrared Temp -50/-100) and DCP import; off by default because Color uses native wide-range IR white balance",
            ));
        register(ui, format!("check:{prefix}LegacyDcp"), cb.rect);
        if cb.changed()
            && let Err(e) = app.run("view.legacyDcpSelection", json!({"on": enabled}))
        {
            app.toast(ui.ctx(), e);
        }

        if app.ui.legacy_dcp_selection {
            let color_label = crate::i18n::tr("Color").to_string();
            profile_row(app, ui, d, &profile_prefix, "lc.color", &color_label);
            for (pid, name) in dcps {
                profile_row(app, ui, d, &profile_prefix, pid, name);
            }
            if is_raw && dcps.is_empty() {
                ui.add_space(2.0);
                ui.label(egui::RichText::new(crate::i18n::tr(empty_msg)).size(11.5).color(t.text_dim));
            }
            if show_preview_notice {
                preview_only_dcp_notice(app, ui, id, is_raw, &format!("{prefix}PreviewOnly"), &t);
            }
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                if text_button(ui, &format!("{prefix}ImportDcp"), "Import DCP…", false)
                    .on_hover_text(crate::i18n::tr(import_tip))
                    .clicked()
                {
                    let _ = app.run("file.importPresets", json!({}));
                }
                if text_button(ui, &format!("{prefix}BrowseProfiles"), "Browse Profiles", false)
                    .on_hover_text(crate::i18n::tr("Open the full Profiles browser to inspect and favourite profiles"))
                    .clicked()
                {
                    let _ = app.run("panel.profiles", json!({}));
                }
            });
        } else {
            if is_dcp_id(&d.profile.id) {
                let color_label = crate::i18n::tr("Color").to_string();
                profile_row(app, ui, d, &profile_prefix, "lc.color", &color_label);
                let active_name = app.session.profile_info(&d.profile.id).map(|(n, _)| n.to_string()).unwrap_or_else(|| d.profile.id.clone());
                profile_row(app, ui, d, &profile_prefix, &d.profile.id, &active_name);
            }
            if show_preview_notice {
                preview_only_dcp_notice(app, ui, id, is_raw, &format!("{prefix}PreviewOnly"), &t);
            }
        }
    });
    if d.profile.id != "lc.color" && !is_dcp_id(&d.profile.id) {
        control(app, ui, d, "profile.amount", true);
        ui.add_space(4.0);
    }
}

/// Pre-WB per-channel saturation warning banner shared across IR Edit sections (`IR-15`).
pub(super) fn raw_channel_clip_banner(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, prefix: &str) {
    let t = Tokens::get(ui.ctx());
    let cached = app.session.media.channel_clip(id).or_else(|| app.session.source_info(id).channel_clip);
    match cached {
        Some(cc) => {
            let clipped = cc.clipped_channels(0.001);
            let non_raw = !matches!(
                cc.measured_on,
                lightcraft_pipeline::ChannelClipMeasuredOn::RawSensor | lightcraft_pipeline::ChannelClipMeasuredOn::MonoSensor
            );
            if clipped.is_empty() && !non_raw {
                return;
            }
            let stroke_c = if clipped.is_empty() { t.button_border } else { t.accent };
            egui::Frame::NONE
                .fill(t.inset)
                .stroke(Stroke::new(1.0, stroke_c))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .outer_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 })
                .show(ui, |ui| {
                    let prefix_sym = if clipped.is_empty() { "" } else { "▲ " };
                    let heading = format!("{prefix_sym}{}", cc.summary());
                    let r = ui.add(egui::Label::new(egui::RichText::new(heading).size(11.0).color(if clipped.is_empty() { t.text_label } else { t.accent })).wrap());
                    register(ui, format!("notice:{prefix}ChannelClip"), r.rect);
                    if !clipped.is_empty() {
                        crate::widgets::announce_live(&r);
                        ui.label(
                            egui::RichText::new(crate::i18n::tr(
                                "Saturated source channels lost detail before white balance and channel mixing; WB picker cannot recover clipped highlights.",
                            ))
                            .size(10.5)
                            .color(t.text_dim),
                        );
                    }
                });
        }
        None => {
            egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 2 }).show(ui, |ui| {
                if text_button(ui, &format!("{prefix}InspectClip"), "Check Channel Clipping", false)
                    .on_hover_text(crate::i18n::tr("Measure pre-WB saturation per sensor channel (or rendered/preview source)"))
                    .clicked()
                {
                    match app.run("photo.channelClip", json!({"id": id.0})) {
                        Ok(v) => {
                            if let Some(summary) = v["summary"].as_str() {
                                app.toast(ui.ctx(), summary.to_string());
                            }
                        }
                        Err(e) => app.toast_error(ui.ctx(), e),
                    }
                }
            });
        }
    }
}

/// Warning banner shown when a pure monochrome sensor RAW is opened in a colour IR section (`IR-13`).
pub(super) fn pure_mono_guard_banner(app: &LightcraftApp, ui: &mut egui::Ui, id: PhotoId, d: &DevelopSettings) {
    if !super::edit::is_pure_mono_photo(app, id, d) {
        return;
    }
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE
        .fill(t.inset)
        .stroke(Stroke::new(1.0, t.accent))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .outer_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 })
        .show(ui, |ui| {
            let r = ui.add(
                egui::Label::new(
                    egui::RichText::new(crate::i18n::tr(
                        "▲ Pure monochrome sensor RAW — open in LightCraft MONO. Colour channel swaps and colour IR presets do not apply.",
                    ))
                    .size(11.0)
                    .color(t.accent),
                )
                .wrap(),
            );
            register(ui, "notice:irPureMonoGuard", r.rect);
            crate::widgets::announce_live(&r);
        });
}

/// Global IR channel-mix `Strength` (`0..=100%`) and `Preserve Luminance` controls (`IR-17`).
fn mix_strength_controls(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, prefix: &str) {
    use lightcraft_develop::controls::{ControlSpec, Section as CtrlSec, Track};
    let active = active_hub_ir_mix(d).is_some();
    let strength = d.ir_mix.as_ref().map(|st| st.strength).unwrap_or(100.0);
    let preserve = d.ir_mix.as_ref().is_some_and(|st| st.preserve_luminance);
    let spec = ControlSpec {
        id: "irMix.strength",
        label: "Mix Strength",
        section: CtrlSec::Color,
        min: 0.0,
        max: 100.0,
        default: 100.0,
        step: 1.0,
        decimals: 0,
        track: Track::Plain,
    };
    let out = crate::widgets::slider(ui, &spec, strength, active, None);
    apply_slider_out(app, &spec, out, |app, v| app.run("develop.irMixParams", json!({"strength": v})));
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 0, bottom: 4 }).show(ui, |ui| {
        ui.add_enabled_ui(active, |ui| {
            let mut next = preserve;
            let cb = ui.checkbox(&mut next, crate::i18n::tr("Preserve Luminance")).on_hover_text(crate::i18n::tr(
                "Scale the mixed result to match the pre-mix base luminance in linear Rec.2020 before gamut compression",
            ));
            register(ui, format!("check:{prefix}PreserveLuma"), cb.rect);
            if cb.changed() {
                run(app, ui, "develop.irMixParams", json!({"preserveLuminance": next}));
            }
        });
    });
}

/// Portable `lcir:` XMP metadata editor, preview, conflict-safe save, and import (`IR-18`).
fn ir_xmp_metadata_block(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, prefix: &str) {
    let t = Tokens::get(ui.ctx());
    let draft_key = egui::Id::unique(("irXmpFilterDraft", id));
    let layer_key = egui::Id::unique(("irXmpLayerDraft", id));
    let preview_key = egui::Id::unique(("irXmpPreviewJson", id));
    let mut filter_text: String =
        ui.data(|m| m.get_temp(draft_key)).unwrap_or_else(|| d.ir_meta.as_ref().map(|m| m.filter.clone()).unwrap_or_default());
    let mut layers_text: String =
        ui.data(|m| m.get_temp(layer_key)).unwrap_or_else(|| d.ir_meta.as_ref().map(|m| m.layer_order.join(", ")).unwrap_or_default());
    let preview_val: Option<serde_json::Value> = ui.data(|m| m.get_temp(preview_key));

    sub_title(ui, "IR Filter Metadata (XMP)");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let fr = crate::text_field::TextField::singleline(&format!("{prefix}XmpFilter"), &mut filter_text)
            .label(crate::i18n::tr("Filter"))
            .hint(crate::i18n::tr("e.g. Hoya R72 / OG590"))
            .show(ui);
        if fr.committed() {
            let layers: Vec<String> = layers_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let _ = app.run("photo.setIrMeta", json!({"id": id.0, "filter": filter_text.trim(), "layerOrder": layers}));
        }
        let lr = crate::text_field::TextField::singleline(&format!("{prefix}XmpLayers"), &mut layers_text)
            .label(crate::i18n::tr("Layers"))
            .hint(crate::i18n::tr("Comma-separated order"))
            .show(ui);
        if lr.committed() {
            let layers: Vec<String> = layers_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let _ = app.run("photo.setIrMeta", json!({"id": id.0, "filter": filter_text.trim(), "layerOrder": layers}));
        }
        ui.data_mut(|m| {
            m.insert_temp(draft_key, filter_text.clone());
            m.insert_temp(layer_key, layers_text.clone());
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if text_button(ui, &format!("{prefix}XmpPreview"), "Preview XMP", false)
                .on_hover_text(crate::i18n::tr("Read lcir: filter metadata from sidecar without overwriting anything"))
                .clicked()
            {
                match app.run("photo.previewIrXmp", json!({"id": id.0})) {
                    Ok(v) => {
                        ui.data_mut(|m| m.insert_temp(preview_key, v));
                    }
                    Err(e) => app.toast_error(ui.ctx(), e),
                }
            }
            if text_button(ui, &format!("{prefix}XmpSave"), "Save IR XMP", false)
                .on_hover_text(crate::i18n::tr("Write only lcir: fields into sidecar (keeps dc:description and crs: untouched)"))
                .clicked()
            {
                let layers: Vec<String> = layers_text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                if let Err(e) = app.run("photo.setIrMeta", json!({"id": id.0, "filter": filter_text.trim(), "layerOrder": layers})) {
                    app.toast_error(ui.ctx(), e);
                } else {
                    match app.run("photo.writeIrXmp", json!({"id": id.0})) {
                        Ok(_) => app.toast(ui.ctx(), crate::i18n::tr("Saved lcir: metadata to XMP sidecar")),
                        Err(e) => app.toast_error(ui.ctx(), e),
                    }
                }
            }
        });
        if let Some(pv) = preview_val {
            let summary = if pv["canImport"].as_bool() == Some(true) {
                let inc_f = pv["incoming"]["filter"].as_str().unwrap_or("—");
                let n_conf = pv["conflicts"].as_array().map_or(0, Vec::len);
                if n_conf > 0 {
                    crate::i18n::tr_format!("Preview: filter '{f}' ({n} conflict(s))", f = inc_f, n = n_conf)
                } else {
                    crate::i18n::tr_format!("Preview: filter '{f}' (ready to import)", f = inc_f)
                }
            } else {
                pv["refusalReason"].as_str().unwrap_or("No portable IR metadata in XMP").to_string()
            };
            let sr = ui.add(egui::Label::new(egui::RichText::new(summary).size(11.0).color(t.text_dim)).wrap());
            register(ui, format!("notice:{prefix}XmpPreviewStatus"), sr.rect);
            crate::widgets::announce_live(&sr);
            if pv["canImport"].as_bool() == Some(true) {
                ui.horizontal_wrapped(|ui| {
                    if text_button(ui, &format!("{prefix}XmpImportApply"), "Import Previewed", false).clicked() {
                        match app.run("photo.importIrXmp", json!({"id": id.0, "onConflict": "acceptIncoming"})) {
                            Ok(_) => {
                                ui.data_mut(|m| {
                                    m.remove::<serde_json::Value>(preview_key);
                                    m.remove::<String>(draft_key);
                                    m.remove::<String>(layer_key);
                                });
                                app.toast(ui.ctx(), crate::i18n::tr("Imported lcir: metadata"));
                            }
                            Err(e) => app.toast_error(ui.ctx(), e),
                        }
                    }
                    if text_button(ui, &format!("{prefix}XmpImportCancel"), "Cancel", false).clicked() {
                        ui.data_mut(|m| m.remove::<serde_json::Value>(preview_key));
                    }
                });
            }
        }
    });
}

/// 3D `.cube` LUT export audit preview disclosing limitations before saving (`IR-23`).
fn cube_export_audit_block(app: &mut LightcraftApp, ui: &mut egui::Ui, id: PhotoId, prefix: &str) {
    let t = Tokens::get(ui.ctx());
    let audit_key = egui::Id::unique(("irCubeAudit", id));
    let audit: Option<serde_json::Value> = ui.data(|m| m.get_temp(audit_key));
    sub_title(ui, "3D LUT (.cube) Export Audit");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        if text_button(ui, &format!("{prefix}CubeAuditBtn"), "Audit .cube Equivalence", false)
            .on_hover_text(crate::i18n::tr(
                "Compare direct render against re-applying a 33^3 sRGB .cube LUT and list excluded local/spatial ops before saving",
            ))
            .clicked()
        {
            match app.run("export.irCubePreview", json!({"id": id.0, "size": 33})) {
                Ok(v) => {
                    ui.data_mut(|m| m.insert_temp(audit_key, v));
                }
                Err(e) => app.toast_error(ui.ctx(), e),
            }
        }
        if let Some(rep) = audit {
            let notice = rep["limitationNotice"].as_str().unwrap_or("Limitations available").to_string();
            let ok = rep["withinTolerance"].as_bool() == Some(true);
            let nr = ui.add(egui::Label::new(egui::RichText::new(notice).size(10.5).color(if ok { t.text_label } else { t.accent })).wrap());
            register(ui, format!("notice:{prefix}CubeAudit"), nr.rect);
            crate::widgets::announce_live(&nr);
            if text_button(ui, &format!("{prefix}CubeSaveBtn"), "Export .cube…", false).clicked() {
                let req = crate::pick::PickRequest::save(
                    crate::i18n::tr("Export 3D LUT (.cube)"),
                    crate::i18n::tr("CUBE 3D LUT"),
                    &["cube"],
                    "lightcraft-ir.cube",
                );
                match crate::pick::ask(app, "export.irCube", &json!({"id": id.0, "size": 33, "acknowledgeLimitations": true}), "path", req, |_| None)
                {
                    crate::pick::Picked::Now(paths) => {
                        if let Some(p) = paths.first()
                            && let Err(e) = app.run("export.irCube", json!({"id": id.0, "path": p, "size": 33, "acknowledgeLimitations": true}))
                        {
                            app.toast_error(ui.ctx(), e);
                        }
                    }
                    crate::pick::Picked::Later => {}
                    crate::pick::Picked::Unavailable => app.toast(ui.ctx(), crate::i18n::tr("No file save dialog available")),
                    crate::pick::Picked::Failed(e) => app.toast_error(ui.ctx(), e),
                }
            }
        }
    });
}

fn false_color_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, develops_raw: bool, raw_kelvin: bool) {
    pure_mono_guard_banner(app, ui, id, d);
    raw_channel_clip_banner(app, ui, id, "irFc");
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
        "irFc",
        &ir_dcps,
        "No IR camera profiles for this camera yet.",
        "Import custom camera colour profiles (.dcp) or 3D LUTs from disk",
        true,
    );

    sub_title(ui, "White Balance");
    picker_bar(app, ui, "irFcWbPicker", "irFcMixerPicker", "irFcResetMixer");
    wb_controls(app, ui, d, develops_raw, raw_kelvin, IrWbContext::FalseColor);
    control(app, ui, d, "light.exposure", true);

    let active_spec = active_hub_ir_mix(d);
    let active_id = active_spec.map(|s| s.id);
    let fam_id = egui::Id::unique("irFcFamily");
    let selected: &'static str = ui.data(|m| m.get_temp(fam_id)).unwrap_or("all");

    sub_title(ui, "False-Color Mixes");
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        swap_rb_primary_row(app, ui, d, active_spec.is_some_and(|s| s.ir_mix_id == Some("swapRB")));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (key, label) in FALSE_COLOR_FAMILIES {
                if text_button(ui, &format!("irFcFilter:{key}"), label, selected == *key)
                    .on_hover_text(crate::i18n::tr(family_filter_tip(key)))
                    .clicked()
                {
                    ui.data_mut(|m| m.insert_temp(fam_id, *key));
                }
            }
        });
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        let is_fc_builtin = |s: &&HubIrMixSpec| {
            s.ir_mix_id.is_some() && s.ir_mix_id != Some("swapRB") && !matches!(s.family, "mono" | "chrome") && !s.filters.contains(&"superblue")
        };
        let is_fc_extended = |s: &&HubIrMixSpec| s.ir_mix_id.is_none() && !matches!(s.family, "mono" | "chrome") && !s.filters.contains(&"superblue");
        let extended_groups = &FALSE_COLOR_FAMILIES[1..5];
        if selected == "all" {
            for (key, label) in extended_groups {
                let group: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(|s| is_fc_extended(s) && s.family == *key).collect();
                render_group(app, ui, d, active_id, Some(label), "irFcMix", &group);
            }
            let other: Vec<&HubIrMixSpec> =
                HUB_IR_MIXES.iter().filter(|s| is_fc_extended(s) && !extended_groups.iter().any(|(k, _)| *k == s.family)).collect();
            render_group(app, ui, d, active_id, Some("Other"), "irFcMix", &other);
            let builtins: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(is_fc_builtin).collect();
            render_group(app, ui, d, active_id, Some("Other Built-in"), "irFcMix", &builtins);
        } else if selected == "builtin" {
            let builtins: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(is_fc_builtin).collect();
            render_group(app, ui, d, active_id, None, "irFcMix", &builtins);
        } else {
            let filtered: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(|s| is_fc_extended(s) && s.family == selected).collect();
            render_group(app, ui, d, active_id, None, "irFcMix", &filtered);
        }
    });

    mix_strength_controls(app, ui, d, "irFc");
    control(app, ui, d, "color.vibrance", true);
    control(app, ui, d, "color.saturation", true);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        if text_button(ui, "irFcVirtualCopy", "New Virtual Copy", false)
            .on_hover_text(crate::i18n::tr("Create an independent virtual copy (e.g. to edit BWIR and False Color side by side from one RAW)"))
            .clicked()
            && let Err(e) = app.run("photo.virtualCopy", json!({}))
        {
            app.toast_error(ui.ctx(), e);
        }
    });
    ir_xmp_metadata_block(app, ui, d, id, "irFc");
    cube_export_audit_block(app, ui, id, "irFc");
    ui.add_space(8.0);
}

fn mono_section(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, develops_raw: bool, raw_kelvin: bool) {
    pure_mono_guard_banner(app, ui, id, d);
    raw_channel_clip_banner(app, ui, id, "irMono");
    sub_title(ui, "White Balance");
    picker_bar(app, ui, "irMonoWbPicker", "irMonoMixerPicker", "irMonoResetMixer");
    wb_controls(app, ui, d, develops_raw, raw_kelvin, IrWbContext::FalseColor);

    let active_spec = active_hub_ir_mix(d);
    let active_id = active_spec.map(|s| s.id);
    let monos: Vec<&HubIrMixSpec> = HUB_IR_MIXES.iter().filter(|s| s.family == "mono" && !s.filters.contains(&"superblue")).collect();
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        render_group(app, ui, d, active_id, None, "irMonoMix", &monos);
        let weights = if let Some(spec) = active_spec {
            let r = spec.rows_unit[0];
            crate::i18n::tr_format!(
                "Channel weights (sRGB): R {r:+.0}% · G {g:+.0}% · B {b:+.0}%",
                r = r[0] * 100.0,
                g = r[1] * 100.0,
                b = r[2] * 100.0
            )
        } else {
            let r = d.channel_mixer.red;
            crate::i18n::tr_format!("Channel weights (mixer): R {r:+.0}% · G {g:+.0}% · B {b:+.0}%", r = r.red, g = r.green, b = r.blue)
        };
        let wr = ui.add(egui::Label::new(egui::RichText::new(weights).size(11.0).color(Tokens::get(ui.ctx()).text_dim)).wrap());
        register(ui, "label:irMonoWeights", wr.rect);
    });
    mix_strength_controls(app, ui, d, "irMono");

    sub_title(ui, "Mono Film Presets");
    super::mono_looks::show(app, ui, d, "irMonoFilm");

    sub_title(ui, "Tone & Contrast");
    for c in ["light.exposure", "light.contrast", "light.whites", "light.blacks", "effects.clarity", "effects.dehaze"] {
        control(app, ui, d, c, true);
    }
    egui::Frame::NONE.inner_margin(egui::Margin { left: 24, right: 22, top: 2, bottom: 4 }).show(ui, |ui| {
        if text_button(ui, "irMonoVirtualCopy", "New Virtual Copy", false)
            .on_hover_text(crate::i18n::tr("Create an independent virtual copy (e.g. to edit BWIR and False Color side by side from one RAW)"))
            .clicked()
            && let Err(e) = app.run("photo.virtualCopy", json!({}))
        {
            app.toast_error(ui.ctx(), e);
        }
    });
    ir_xmp_metadata_block(app, ui, d, id, "irMono");
    cube_export_audit_block(app, ui, id, "irMono");
    ui.add_space(8.0);
}

pub(super) fn profile_row(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, prefix: &str, pid: &str, label: &str) {
    let t = Tokens::get(ui.ctx());
    let active = d.profile.id == pid;
    let row_w = ui.available_width().max(40.0);
    let fav = app.session.profile_favorites.iter().any(|f| f == pid);
    let shown = if fav { format!("★ {label}") } else { label.to_string() };
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, 24.0), Sense::click());
    crate::widgets::announce_selected(&resp, shown.clone(), active);
    register(ui, format!("{prefix}:{pid}"), r);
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
    let galley = one_line(p, &shown, t.font(12.0), text_c, (row_w - 14.0).max(16.0));
    p.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    if resp.hovered() && !active {
        let mut s = d.clone();
        s.profile.id = pid.to_string();
        s.profile.amount = 100.0;
        reset_swap_preview(&mut s);
        if is_dcp_id(&d.profile.id) != is_dcp_id(pid) {
            s.wb.mode = lightcraft_develop::WbMode::AsShot;
            s.wb.ir_temp = 0.0;
            s.wb.ir_tint = 0.0;
        }
        app.hover_preview = Some(HoverPreview { label: crate::i18n::tr_format!("Profile: {}", crate::i18n::profile_label(pid, label)), settings: s });
    }
    let profile_tip = if pid == "lc.color" {
        crate::i18n::tr("Standard camera colour with wide-range DCP-free infrared white balance").to_string()
    } else {
        format!("{shown}\n{}", crate::i18n::tr("Imported camera colour profile (.dcp); unlocks Kelvin white balance calibrated for this camera"))
    };
    let resp = resp.on_hover_text(profile_tip);
    if resp.clicked()
        && !active
        && let Err(e) = app.run("develop.profile", json!({"id": pid}))
    {
        app.toast(ui.ctx(), e);
    }
}

fn hidden_adjustments_banner(app: &mut LightcraftApp, ui: &mut egui::Ui, edition: lightcraft_engine::ir_edition::IrEdition, d: &DevelopSettings) {
    let hidden = lightcraft_engine::ir_edition::detect_hidden_adjustments(edition, d);
    if hidden.is_empty() {
        return;
    }
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE
        .fill(t.inset)
        .stroke(Stroke::new(1.0, t.accent))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .outer_margin(egui::Margin { left: 16, right: 16, top: 6, bottom: 6 })
        .show(ui, |ui| {
            let heading =
                ui.label(egui::RichText::new(crate::i18n::tr("▲ Active adjustments from another mode")).font(t.semibold(12.0)).color(t.text));
            register(ui, "notice:irHiddenAdjustments", heading.rect);
            crate::widgets::announce_live(&heading);
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    "Rendered faithfully from saved edits. Open a copy in LightCraft IR to edit every mode, or clear an item below:",
                ))
                .size(11.0)
                .color(t.text_dim),
            );
            ui.add_space(4.0);
            for (idx, item) in hidden.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(format!("• {} — {}", item.label, item.detail)).size(11.0).color(t.text_label));
                    if text_button(ui, &format!("irHiddenClear:{}:{idx}", item.kind), item.action_label, false).clicked() {
                        let params = match (item.action_command, item.action_scope) {
                            ("develop.resetSection", Some(sec)) => json!({"section": sec}),
                            ("develop.irClearStyle", Some(sc)) => json!({"scope": sc}),
                            ("develop.uvPreDemosaic", Some("uvPreReset")) => json!({"reset": true}),
                            _ => json!({}),
                        };
                        if let Err(e) = app.run(item.action_command, params) {
                            app.toast(ui.ctx(), e);
                        }
                    }
                });
            }
        });
}

/// Dedicated infrared (or ultraviolet in `edition: "uv"`) workflow sections prepended at the top
/// of the `Edit` panel (`RightPanel::Edit`).
pub fn sections(app: &mut LightcraftApp, ui: &mut egui::Ui, d: &DevelopSettings, id: PhotoId, develops_raw: bool, raw_kelvin: bool) {
    use lightcraft_engine::ir_edition::{IrEdition, IrWorkspace};
    let edition = IrEdition::current();
    hidden_adjustments_banner(app, ui, edition, d);

    if edition == IrEdition::Uv {
        super::uv_edit::sections(app, ui, d, id);
        return;
    }

    if !app.ui.auto_opened_edition_section {
        app.ui.auto_opened_edition_section = true;
        if let [only_ws] = edition.allowed_workspaces() {
            let sec_id = only_ws.id();
            if !app.ui.open_sections.iter().any(|s| s == sec_id) {
                app.ui.open_sections.push(sec_id.to_owned());
            }
        }
    }

    let updated = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) && follow_photo(app, id);
    if app.ui.ir_keyword_navigation.conflict() {
        let response = ui.label(crate::i18n::tr("Keywords match multiple IR sections. Open a section below."));
        if updated {
            response.scroll_to_me(Some(egui::Align::TOP));
        }
        crate::widgets::announce_live(&response);
    }
    let reveal = if updated { app.ui.ir_keyword_navigation.section } else { None };
    if edition.allows(IrWorkspace::MonoDebayer) {
        ir_section(app, ui, Section::Debayer, "MONO / DEBAYER", reveal, |app, ui| super::debayer::section_body(app, ui, id));
    }
    if edition.allows(IrWorkspace::IrFalseColor) {
        ir_section(app, ui, Section::FalseColor, "IR-FALSE-COLOR", reveal, |app, ui| false_color_section(app, ui, d, id, develops_raw, raw_kelvin));
    }
    if edition.allows(IrWorkspace::IrMono) {
        ir_section(app, ui, Section::Mono, "IR-MONO", reveal, |app, ui| mono_section(app, ui, d, id, develops_raw, raw_kelvin));
    }
    if edition.allows(IrWorkspace::IrChrome) {
        ir_section(app, ui, Section::Aerochrome, "AEROCHROME", reveal, |app, ui| super::ir_chrome::body(app, ui, d, id, develops_raw, raw_kelvin));
    }
    if edition.allows(IrWorkspace::IrSuperBlue) {
        ir_section(app, ui, Section::SuperBlue, "IR-SUPERBLUE", reveal, |app, ui| {
            super::ir_superblue::body(app, ui, d, id, develops_raw, raw_kelvin)
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lightcraft_catalog::{MediaKind, Op, Photo, Source};
    use lightcraft_engine::Session;
    use serde_json::json;

    use crate::headless::Headless;
    use crate::state::{RIGHT_WIDTH, RightPanel, ViewMode};
    use crate::{LightcraftApp, Services};

    const T: Duration = Duration::from_secs(20);
    const SETTLE: Duration = Duration::from_secs(60);

    #[test]
    fn ir_keywords_follow_the_active_photo_and_respect_manual_sections() {
        let mut session = Session::new();
        let mut ids = Vec::new();
        for (name, keywords) in [
            ("Chrome", &["IR_Chrome"][..]),
            ("Swap", &["colour-swap"][..]),
            ("Both", &["aerochrome", "ir_mono"][..]),
            ("Ordinary", &["not-irchrome"][..]),
        ] {
            let id = session.catalog.alloc_photo_id();
            let mut photo = Photo::new(id, Source::Demo { scene: 0 }, name, "JPEG", 600, 400, "2026-11-27");
            photo.meta.keywords = keywords.iter().map(|keyword| keyword.to_string()).collect();
            session.catalog.apply(Op::AddPhoto { photo: Box::new(photo) }).unwrap();
            ids.push(id);
        }
        let mut app = LightcraftApp::new(session, Services { png: None, ..Default::default() });
        app.ui.right = RightPanel::Keywords;
        app.ui.histogram = false;
        app.run("library.select", json!({"ids": [ids[0]]})).unwrap();
        app.run("develop.set", json!({"values": {"light.exposure": 0.5}})).unwrap();
        let before = app.session.develop_of(ids[0]).unwrap();
        let commits = app.session.commits();
        let mut h = Headless::new(app, [1200.0, 1000.0], 1.0);
        h.step();

        h.app.run("panel.edit", json!({})).unwrap();
        h.step();
        assert!(h.app.ui.section_open("irAerochrome"));
        assert!(h.app.ui.section_open("light"));
        h.app.run("section.irAerochrome", json!({})).unwrap();
        h.step();
        assert!(!h.app.ui.section_open("irAerochrome"), "a manual close lasts on this photo");
        h.app.run("panel.keywords", json!({})).unwrap();
        h.app.run("section.light", json!({"solo": true})).unwrap();
        h.step();
        assert!(h.app.ui.section_open("light"));
        assert!(!h.app.ui.section_open("irAerochrome"), "a shortcut to an explicit section takes precedence");

        h.app.run("library.select", json!({"ids": [ids[1]]})).unwrap();
        h.step();
        assert!(h.app.ui.section_open("irFalseColor"));
        assert!(!h.app.ui.section_open("irAerochrome"));

        h.app.run("library.select", json!({"ids": [ids[2]]})).unwrap();
        h.step();
        assert!(h.app.ui.ir_keyword_navigation.conflict());
        assert!(!h.app.ui.section_open("irFalseColor"));
        assert!(!h.app.ui.section_open("irMono"));

        h.app.run("library.select", json!({"ids": [ids[3]]})).unwrap();
        h.step();
        assert!(!h.app.ui.ir_keyword_navigation.conflict());
        assert!(!h.app.ui.section_open("irAerochrome"));
        assert!(h.app.ui.section_open("light"));

        h.app.run("view.irKeywordSections", json!({"rules": "not_irchrome=superblue"})).unwrap();
        h.step();
        assert!(h.app.ui.section_open("irSuperBlue"), "the user's alias takes effect on the active photo");
        h.app.run("view.irKeywordSections", json!({"on": false})).unwrap();
        h.step();
        assert!(!h.app.ui.section_open("irSuperBlue"));
        assert_eq!(h.app.session.commits(), commits);
        assert_eq!(h.app.session.develop_of(ids[0]).unwrap(), before);
        h.settle(SETTLE);
    }

    fn minimal_dcp(name: &str, camera: &str) -> Vec<u8> {
        let mut cam = camera.as_bytes().to_vec();
        cam.push(0);
        let mut pname = name.as_bytes().to_vec();
        pname.push(0);

        let ifd_offset = 8usize;
        let entries = 4usize;
        let data_start = ifd_offset + 2 + entries * 12 + 4;
        let mut out = vec![0u8; data_start];
        out[0..4].copy_from_slice(b"IIRC");
        out[4..8].copy_from_slice(&(ifd_offset as u32).to_le_bytes());
        out[ifd_offset..ifd_offset + 2].copy_from_slice(&(entries as u16).to_le_bytes());

        fn push_entry(out: &mut [u8], ifd_offset: usize, idx: usize, tag: u16, typ: u16, count: u32, val: [u8; 4]) {
            let p = ifd_offset + 2 + idx * 12;
            out[p..p + 2].copy_from_slice(&tag.to_le_bytes());
            out[p + 2..p + 4].copy_from_slice(&typ.to_le_bytes());
            out[p + 4..p + 8].copy_from_slice(&count.to_le_bytes());
            out[p + 8..p + 12].copy_from_slice(&val);
        }

        let cam_off = out.len() as u32;
        out.extend_from_slice(&cam);
        if cam.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..cam.len()].copy_from_slice(&cam);
            push_entry(&mut out, ifd_offset, 0, 0xC614, 2, cam.len() as u32, inline);
        } else {
            push_entry(&mut out, ifd_offset, 0, 0xC614, 2, cam.len() as u32, cam_off.to_le_bytes());
        }

        let mat_off = out.len() as u32;
        let identity = [1000i32, 1000, 0, 1000, 0, 1000, 0, 1000, 1000, 1000, 0, 1000, 0, 1000, 0, 1000, 1000, 1000];
        for v in identity {
            out.extend_from_slice(&v.to_le_bytes());
        }
        push_entry(&mut out, ifd_offset, 1, 0xC621, 10, 9, mat_off.to_le_bytes());
        push_entry(&mut out, ifd_offset, 2, 0xC65A, 3, 1, [21, 0, 0, 0]);

        let name_off = out.len() as u32;
        out.extend_from_slice(&pname);
        if pname.len() <= 4 {
            let mut inline = [0u8; 4];
            inline[..pname.len()].copy_from_slice(&pname);
            push_entry(&mut out, ifd_offset, 3, 0xC6F8, 2, pname.len() as u32, inline);
        } else {
            push_entry(&mut out, ifd_offset, 3, 0xC6F8, 2, pname.len() as u32, name_off.to_le_bytes());
        }
        out
    }

    fn app_with_nikon_raw_and_dcps(tag: &str) -> (Headless, String, String, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lc-ir-edit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ir_dcp_path = dir.join("zf-ir100.dcp");
        let chrome_dcp_path = dir.join("zf-chrome.dcp");
        let eighty_a_dcp_path = dir.join("zf-80a.dcp");
        std::fs::write(&ir_dcp_path, minimal_dcp("Nikon Z f Infrared -100", "Nikon Z f")).unwrap();
        std::fs::write(&chrome_dcp_path, minimal_dcp("Nikon Z f Chrome", "Nikon Z f")).unwrap();
        std::fs::write(&eighty_a_dcp_path, minimal_dcp("Nikon Z f 80A E6 Match", "Nikon Z f")).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let mut ph =
            Photo::new(pid, Source::File { path: dir.join("DSC_0001.NEF").to_string_lossy().into() }, "DSC_0001.NEF", "NEF", 600, 400, "2026-11-27");
        ph.kind = MediaKind::Raw;
        ph.meta.make = "NIKON CORPORATION".into();
        ph.meta.camera = "NIKON CORPORATION NIKON Z f".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();

        let ir_r = s.execute("profile.import", &json!({"paths": [ir_dcp_path.to_string_lossy()]})).unwrap();
        let ir_id = ir_r["imported"][0]["id"].as_str().unwrap().to_string();
        let chrome_r = s.execute("profile.import", &json!({"paths": [chrome_dcp_path.to_string_lossy()]})).unwrap();
        let chrome_id = chrome_r["imported"][0]["id"].as_str().unwrap().to_string();
        let eighty_a_r = s.execute("profile.import", &json!({"paths": [eighty_a_dcp_path.to_string_lossy()]})).unwrap();
        let eighty_a_id = eighty_a_r["imported"][0]["id"].as_str().unwrap().to_string();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        app.ui.open_sections.clear();
        let mut h = Headless::new(app, [1200.0, 2200.0], 1.0);
        h.settle(SETTLE);
        (h, ir_id, chrome_id, eighty_a_id, dir)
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

    fn assert_ir_fc_profile_switch_and_toggle(h: &mut Headless, pid: lightcraft_catalog::PhotoId, ir_id: &str, ir_widget: &str) {
        assert_eq!(h.request("ui.hoverWidget", json!({"id": ir_widget}), T)["ok"], true);
        let preview = h.app.hover_preview.as_ref().expect("hover preview");
        assert_eq!(preview.settings.profile.id, ir_id);
        assert!(preview.settings.ir_mix.is_none());
        assert!(preview.settings.channel_mixer.is_identity());

        assert_eq!(h.request("ui.clickWidget", json!({"id": ir_widget}), T)["ok"], true);
        h.settle(SETTLE);
        let d = h.app.session.develop_of(pid).unwrap();
        assert_eq!(d.profile.id, ir_id);
        assert!(d.ir_mix.is_none(), "swap must auto-reset on profile change");
        assert!(d.channel_mixer.is_identity(), "channel mixer must auto-reset on profile change");
        assert!(widget(h, "slider:profile.amount").is_none(), "DCP profiles should not show a dead Amount slider");

        // Turning legacy DCP selection back off while a DCP is active keeps the active DCP and Color reachable
        h.app.run("view.legacyDcpSelection", json!({"on": false})).unwrap();
        h.settle(SETTLE);
        assert!(widget(h, ir_widget).is_some(), "active DCP must stay visible when toggle is turned off");
        assert!(widget(h, "irFcProfile:lc.color").is_some(), "Color must stay reachable to leave an active DCP");
        assert!(widget(h, "button:irFcImportDcp").is_none());
    }

    #[test]
    fn ir_false_color_and_ir_mono_sections_fit_and_apply_mixes() {
        let (mut h, ir_id, chrome_id, eighty_a_id, dir) = app_with_nikon_raw_and_dcps("fc-mono");
        assert!(widget(&h, "tab:edit").is_none(), "legacy Edit/Infrared tab bar must be removed");
        assert!(widget(&h, "tab:infrared").is_none(), "legacy Infrared tab button must be removed");
        let fc = widget(&h, "section:irFalseColor").expect("irFalseColor");
        let _mono = widget(&h, "section:irMono").expect("irMono");
        let aero = widget(&h, "section:irAerochrome").expect("irAerochrome");
        let sb = widget(&h, "section:irSuperBlue").expect("irSuperBlue");
        let light = widget(&h, "section:light").expect("light");
        assert!(fc.bottom() <= aero.top() + 2.0 && sb.bottom() <= light.top() + 2.0, "IR sections must appear above Light");

        h.request("ui.set", json!({"rightWidth": RIGHT_WIDTH.min}), T);
        h.settle(SETTLE);
        let panel = widget(&h, "panel:right_panel").expect("right panel");
        assert!((panel.width() - RIGHT_WIDTH.min).abs() < 1.0, "{panel:?}");

        h.app.run("section.irFalseColor", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        let ir_widget = format!("irFcProfile:{ir_id}");
        let chrome_widget = format!("irFcProfile:{chrome_id}");
        let eighty_a_widget = format!("irFcProfile:{eighty_a_id}");
        // Legacy DCP selection is hidden by default behind the opt-in checkbox
        assert!(!h.app.ui.legacy_dcp_selection);
        assert!(widget(&h, &ir_widget).is_none(), "legacy IR DCP must be hidden by default");
        assert!(widget(&h, "button:irFcImportDcp").is_none(), "legacy Import DCP button must be hidden by default");
        assert_fits(&h, panel, &["check:irFcLegacyDcp", "button:irFcSwapRB"]);

        // Ticking Enable DCP selection (legacy) reveals camera-bound IR DCPs and import controls
        assert_eq!(h.request("ui.clickWidget", json!({"id": "check:irFcLegacyDcp"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(h.app.ui.legacy_dcp_selection);
        assert!(widget(&h, &ir_widget).is_some(), "missing IR DCP in IR-FALSE-COLOR once legacy DCP selection is enabled");
        assert!(widget(&h, &chrome_widget).is_none(), "Chrome DCP must not appear in IR-FALSE-COLOR");
        assert!(widget(&h, &eighty_a_widget).is_none(), "80A DCP must not appear in IR-FALSE-COLOR");
        assert!(widget(&h, "irFcMix:own-swap-amber").is_some());
        assert!(widget(&h, "irFcMix:sb-snow-cobalt").is_none(), "SuperBlue mixes must be hidden from IR-FALSE-COLOR");
        assert!(widget(&h, "irFcMix:sb-vivid-gold").is_none(), "SuperBlue mixes must be hidden from IR-FALSE-COLOR");
        assert!(widget(&h, "irFcMix:own-aerochrome-e6-standard").is_none(), "Chrome mixes must be hidden from IR-FALSE-COLOR");
        assert!(widget(&h, "irFcMix:own-80a-aerochrome-match").is_none(), "80A mixes must be hidden from IR-FALSE-COLOR");
        assert!(widget(&h, "irFcMix:course-mono-swap").is_none());
        assert_fits(
            &h,
            panel,
            &[
                "check:irFcLegacyDcp",
                "irFcProfile:lc.color",
                &ir_widget,
                "button:irFcImportDcp",
                "button:irFcBrowseProfiles",
                "icon:irFcWbPicker",
                "icon:irFcMixerPicker",
                "button:irFcResetMixer",
                "slider:light.exposure",
                "slider:irMix.strength",
                "check:irFcPreserveLuma",
                "button:irFcVirtualCopy",
                "button:irFcSwapRB",
                "button:irFcFilter:all",
                "button:irFcFilter:builtin",
                "irFcMix:own-swap-amber",
            ],
        );
        assert_eq!(h.request("ui.hoverWidget", json!({"id": "button:irFcSwapRB"}), T)["ok"], true);
        assert_eq!(h.app.hover_preview.as_ref().and_then(|p| p.settings.ir_mix.as_ref()).map(|m| m.mix.as_str()), Some("swapRB"));
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irFcSwapRB"}), T)["ok"], true);
        h.settle(SETTLE);
        let pid = h.app.session.active().unwrap();
        assert_eq!(h.app.session.develop_of(pid).unwrap().ir_mix.as_ref().map(|m| m.mix.as_str()), Some("swapRB"));

        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irFcFilter:swap"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(h.request("ui.clickWidget", json!({"id": "irFcMix:own-swap-amber"}), T)["ok"], true);
        h.settle(SETTLE);
        assert_eq!(h.app.session.develop_of(pid).unwrap().ir_mix.as_ref().map(|m| m.mix.as_str()), Some("own-swap-amber"));

        assert_ir_fc_profile_switch_and_toggle(&mut h, pid, &ir_id, &ir_widget);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ir_mono_section_fits_and_applies_mixes() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("mono");
        h.request("ui.set", json!({"rightWidth": RIGHT_WIDTH.min}), T);
        h.settle(SETTLE);
        let panel = widget(&h, "panel:right_panel").expect("right panel");

        h.app.run("section.irMono", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "irMonoMix:monoRed").is_some());
        assert!(widget(&h, "irMonoMix:course-mono-swap").is_some());
        assert!(widget(&h, "irMonoMix:own-swap-amber").is_none());
        assert!(widget(&h, "irMonoMix:sb-mono-wood").is_none(), "SuperBlue mono mixes live in IR-SUPERBLUE");
        assert_fits(
            &h,
            panel,
            &[
                "icon:irMonoWbPicker",
                "icon:irMonoMixerPicker",
                "button:irMonoResetMixer",
                "irMonoMix:course-mono-swap",
                "label:irMonoWeights",
                "slider:irMix.strength",
                "check:irMonoPreserveLuma",
                "slider:light.exposure",
                "button:irMonoVirtualCopy",
            ],
        );
        assert_eq!(h.request("ui.clickWidget", json!({"id": "irMonoMix:course-mono-swap"}), T)["ok"], true);
        h.settle(SETTLE);
        let pid = h.app.session.active().unwrap();
        assert_eq!(h.app.session.develop_of(pid).unwrap().ir_mix.as_ref().map(|m| m.mix.as_str()), Some("course-mono-swap"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aerochrome_section_filters_chrome_dcps_and_resets_swap_on_hover_and_click() {
        let (mut h, ir_id, chrome_id, eighty_a_id, dir) = app_with_nikon_raw_and_dcps("aero");
        h.request("ui.set", json!({"rightWidth": RIGHT_WIDTH.min}), T);
        h.settle(SETTLE);
        let panel = widget(&h, "panel:right_panel").expect("right panel");

        h.app.run("develop.mixerSwapRBsRGB", json!({})).unwrap();
        h.app.run("section.irAerochrome", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        let chrome_widget = format!("irAeroProfile:{chrome_id}");
        let eighty_a_widget = format!("irAeroProfile:{eighty_a_id}");
        let non_chrome_widget = format!("irAeroProfile:{ir_id}");
        assert!(widget(&h, &chrome_widget).is_none(), "Chrome DCP must be hidden by default behind legacy toggle");
        assert_eq!(h.request("ui.clickWidget", json!({"id": "check:irAeroLegacyDcp"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, &chrome_widget).is_some(), "missing Chrome DCP");
        assert!(widget(&h, &eighty_a_widget).is_some(), "missing 80A DCP");
        assert!(widget(&h, &non_chrome_widget).is_none(), "non-Chrome DCP must not appear in AEROCHROME");

        assert_eq!(h.request("ui.hoverWidget", json!({"id": chrome_widget}), T)["ok"], true);
        let preview = h.app.hover_preview.as_ref().expect("hover preview");
        assert_eq!(preview.settings.profile.id, chrome_id);
        assert!(preview.settings.ir_mix.is_none());
        assert!(preview.settings.channel_mixer.is_identity());

        assert_eq!(h.request("ui.clickWidget", json!({"id": chrome_widget}), T)["ok"], true);
        h.settle(SETTLE);
        let pid = h.app.session.active().unwrap();
        let d = h.app.session.develop_of(pid).unwrap();
        assert_eq!(d.profile.id, chrome_id);
        assert!(d.ir_mix.is_none(), "swap must auto-reset on profile change");
        assert!(d.channel_mixer.is_identity(), "channel mixer must auto-reset on profile change");

        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irAeroCalib"}), T)["ok"], true);
        assert_eq!(h.request("ui.clickWidget", json!({"id": "flyout:irAeroHsl"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "slider:profile.amount").is_none(), "Chrome DCP should not show a dead Amount slider");
        assert_fits(
            &h,
            panel,
            &["irAeroProfile:lc.color", "button:irAeroImportDcp", "slider:light.exposure", "flyout:irAeroHsl", "flyout:irAeroCalib"],
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unmeasured_raw_switches_wb_slider_from_relative_to_kelvin_with_ir_dcp() {
        let dir = std::env::temp_dir().join(format!("lc-ir-edit-em1ii-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ir_dcp_path = dir.join("em1ii-ir.dcp");
        std::fs::write(&ir_dcp_path, minimal_dcp("E-M1 II Infrared -100", "E-M1MarkII")).unwrap();

        let mut s = Session::new().with_fs();
        s.open_library(dir.join("lib"), false).unwrap();
        let pid = s.catalog.alloc_photo_id();
        let mut ph =
            Photo::new(pid, Source::File { path: dir.join("P1000001.ORF").to_string_lossy().into() }, "P1000001.ORF", "ORF", 600, 400, "2026-12-01");
        ph.kind = MediaKind::Raw;
        ph.meta.make = "OLYMPUS CORPORATION".into();
        ph.meta.camera = "OLYMPUS CORPORATION E-M1MarkII".into();
        s.catalog.apply(Op::AddPhoto { photo: Box::new(ph) }).unwrap();

        let ir_r = s.execute("profile.import", &json!({"paths": [ir_dcp_path.to_string_lossy()]})).unwrap();
        let ir_id = ir_r["imported"][0]["id"].as_str().unwrap().to_string();
        s.execute("library.select", &json!({"ids": [pid.0]})).unwrap();

        let mut app = LightcraftApp::new(s, Services { png: None, ..Default::default() });
        app.ui.view = ViewMode::Detail;
        app.ui.right = RightPanel::Edit;
        app.ui.histogram = false;
        app.ui.open_sections.clear();
        let mut h = Headless::new(app, [1200.0, 1800.0], 1.0);
        h.settle(SETTLE);

        h.app.run("section.irFalseColor", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irTemp").is_some(), "unmeasured ORF on lc.color must use wide IR Temp slider");
        assert!(widget(&h, "slider:wb.irTint").is_some(), "unmeasured ORF on lc.color must use wide IR Tint slider");
        assert!(widget(&h, "slider:wb.tempRel").is_none());
        assert!(widget(&h, "slider:wb.temp").is_none());

        h.app.run("view.legacyDcpSelection", json!({"on": true})).unwrap();
        h.settle(SETTLE);
        let ir_widget = format!("irFcProfile:{ir_id}");
        assert_eq!(h.request("ui.clickWidget", json!({"id": ir_widget}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.temp").is_some(), "selecting matrix DCP must unlock Kelvin Temp slider");
        assert!(widget(&h, "slider:wb.irTemp").is_none());
        assert!(widget(&h, "slider:wb.tempRel").is_none());

        assert_eq!(h.request("ui.clickWidget", json!({"id": "irFcProfile:lc.color"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irTemp").is_some(), "reverting to lc.color must restore wide IR Temp slider");
        assert!(widget(&h, "slider:wb.irTint").is_some(), "reverting to lc.color must restore wide IR Tint slider");
        assert!(widget(&h, "slider:wb.tempRel").is_none());
        assert!(widget(&h, "slider:wb.temp").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_only_raw_shows_dcp_notice_in_ir_false_color_and_hides_it_when_decodable() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("preview-only-notice");
        h.app.run("section.irFalseColor", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "irFcPreviewOnly").is_none(), "decodable raw must not show preview-only notice");

        let pid = h.app.session.active().unwrap();
        let p = h.app.session.catalog.photo(pid).unwrap().clone();
        h.app
            .session
            .catalog
            .apply(Op::SetContent {
                id: pid,
                width: p.width,
                height: p.height,
                file_size: p.file_size,
                content_hash: p.content_hash.clone(),
                preview_only: Some("Nikon High Efficiency NEF".into()),
                preview_checked: "0.22.0-no-nikon-he".into(),
            })
            .unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "irFcPreviewOnly").is_some(), "preview-only raw must warn that DCP needs raw decoding");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nikon_raw_on_color_exposes_ir_wb_sliders_in_ir_false_color() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("nikon-ir-wb");
        h.app.run("section.irFalseColor", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irTemp").is_some(), "Nikon RAW on lc.color must expose IR Temp slider");
        assert!(widget(&h, "slider:wb.irTint").is_some(), "Nikon RAW on lc.color must expose IR Tint slider");
        assert!(widget(&h, "slider:wb.temp").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_infrared_temp_dcp_matcher_distinguishes_legacy_temp_dcps_from_other_profiles() {
        use super::is_legacy_infrared_temp_dcp;
        assert!(is_legacy_infrared_temp_dcp("dcp:zf-ir50", "Z f - Infrared Temp -50"));
        assert!(is_legacy_infrared_temp_dcp("dcp:ep5-ir100", "Infrrared Temp -100"));
        assert!(is_legacy_infrared_temp_dcp("dcp:em1ii-ir", "E-M1 II Infrared -100"));
        assert!(!is_legacy_infrared_temp_dcp("lc.color", "Infrared Temp -50"));
        assert!(!is_legacy_infrared_temp_dcp("dcp:zf-chrome", "Nikon Z f Chrome"));
        assert!(!is_legacy_infrared_temp_dcp("dcp:studio", "Nikon Z f ColorChecker"));
    }

    #[test]
    fn profiles_browser_hides_legacy_infrared_temp_dcps_until_toggle_enabled() {
        let (mut h, ir_id, chrome_id, _, dir) = app_with_nikon_raw_and_dcps("profiles-browser");
        h.app.run("panel.profiles", json!({})).unwrap();
        h.settle(SETTLE);
        let ir_cell = format!("profileCell:{ir_id}");
        let chrome_cell = format!("profileCell:{chrome_id}");
        assert!(widget(&h, &ir_cell).is_none(), "legacy Infrared Temp DCP must be hidden in Profiles browser by default");
        assert!(widget(&h, &chrome_cell).is_some(), "non-Infrared-Temp DCP remains reachable in Profiles browser");

        h.app.run("view.legacyDcpSelection", json!({"on": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, &ir_cell).is_some(), "legacy Infrared Temp DCP must appear once Enable DCP selection (legacy) is on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_adjustment_banner_and_fine_wb_controls_work_via_commands() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("fine-wb-banner");
        let pid = h.app.session.active().unwrap();
        // Cross-mode conflict: apply SuperBlue + Chrome style + B&W treatment.
        h.app.run("develop.superBlueLook", json!({"base": "sb-snow-cobalt"})).unwrap();
        h.app.run("develop.irChromeStyle", json!({"style": "true-crimson", "amount": 100.0})).unwrap();
        h.app.run("develop.treatment", json!({"bw": true})).unwrap();
        h.app.run("section.irSuperBlue", json!({"solo": true})).unwrap();
        h.settle(SETTLE);

        assert!(widget(&h, "notice:irHiddenAdjustments").is_some(), "cross-mode banner must be visible");
        assert!(widget(&h, "slider:wb.irFineTemp").is_some(), "SuperBlue defaults to Fine WB slider");
        assert!(widget(&h, "slider:wb.irFineTint").is_some());
        assert!(widget(&h, "button:irWbClearOffset").is_some());
        assert!(widget(&h, "button:irWbResetBase").is_some());

        // Switching to Full ±200 exposes the raw wide IR WB sliders.
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irWbScale:superBlue:Full ±200"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irTemp").is_some());

        // One-click clear removes Chrome style and leaves SuperBlue base intact.
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irHiddenClear:chromeStyle:0"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(h.app.session.develop_of(pid).unwrap().ir_style.is_none());
        assert!(h.app.session.develop_of(pid).unwrap().ir_mix.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aerochrome_fine_wb_reentry_and_reanchor_prevent_clamping() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("aero-reentry");
        let pid = h.app.session.active().unwrap();
        h.app.run("develop.irWbTrim", json!({"setAnchor": true})).unwrap();
        h.app.run("develop.irWbTrim", json!({"tempOffset": 14.0, "tintOffset": 0.0})).unwrap();
        h.app.run("section.irAerochrome", json!({"solo": true})).unwrap();
        h.settle(SETTLE);

        // Out-of-window offset on re-entry must open in Full ±200 instead of clamping.
        assert!(widget(&h, "slider:wb.irTemp").is_some(), "offset +14 must open Aerochrome WB in Full ±200");
        assert!(widget(&h, "button:irWbSetAnchor").is_some());

        // Clicking a narrower scale warns without clamping or modifying the photo.
        let before_t = h.app.session.develop_of(pid).unwrap().wb.ir_temp;
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irWbScale:aerochrome:Fine ±5/±2.5"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "notice:irWbOutOfWindow").is_some(), "narrower scale must warn when offset exceeds window");
        assert_eq!(h.app.session.develop_of(pid).unwrap().wb.ir_temp.to_bits(), before_t.to_bits());

        // Clicking Set Current as Base re-anchors to the current WB and clears the warning.
        assert_eq!(h.request("ui.clickWidget", json!({"id": "button:irWbSetAnchor"}), T)["ok"], true);
        h.settle(SETTLE);
        assert!(widget(&h, "notice:irWbOutOfWindow").is_none(), "re-anchoring must clear out-of-window warning");
        let anc = h.app.session.develop_of(pid).unwrap().wb.ir_anchor.expect("anchor saved");
        assert!((anc[0] - before_t).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn false_color_wb_scale_defaults_full_before_anchor_and_fine_after_anchor() {
        let (mut h, _, _, _, dir) = app_with_nikon_raw_and_dcps("fc-wb-scale");
        h.app.run("section.irFalseColor", json!({"solo": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irTemp").is_some(), "before anchor False Color starts on Full ±200");
        assert!(widget(&h, "slider:wb.irFineTemp").is_none());

        h.app.run("develop.irWbTrim", json!({"setAnchor": true})).unwrap();
        h.settle(SETTLE);
        assert!(widget(&h, "slider:wb.irFineTemp").is_some(), "after anchor False Color switches to Fine ±40/±20");
        assert!(widget(&h, "slider:wb.irFineTint").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
