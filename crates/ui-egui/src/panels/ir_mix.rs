//! Fork (irchrome/lightcraft, infrared): the Channel Mixer's infrared mixes and shared helpers for `ir_edit.rs`.
//! One call from `edit.rs` keeps the fork's footprint in upstream files small.

use egui::{CornerRadius, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use lightcraft_develop::DevelopSettings;
use lightcraft_pipeline::ir_swap::catalog::HubIrMixSpec;
use lightcraft_pipeline::ir_swap::{IrMix, active_hub_ir_mix, choose_hub_ir_mix};
use serde_json::json;

use crate::theme::Tokens;
use crate::widgets::{one_line, register, text_button};
use crate::{HoverPreview, LightcraftApp};

/// Run one fork mix command and say when the mix had to be scaled into ±200 % (the photo is darker).
pub(crate) fn run(app: &mut LightcraftApp, ui: &Ui, command: &str, params: serde_json::Value) {
    match app.run(command, params) {
        Ok(r) => {
            let darker = r["darker"].as_f64().unwrap_or(0.0);
            if darker >= 0.05 {
                app.toast(ui.ctx(), crate::i18n::tr_format!("Darker by {ev:.1} EV to fit the mix in range: raise Exposure if needed", ev = darker));
            }
        }
        Err(e) => app.toast(ui.ctx(), e),
    }
}

/// Clear any active IR swap/mixer/SuperBlue foliage/Chrome finish when previewing a different profile so hover matches click.
pub(crate) fn reset_swap_preview(s: &mut DevelopSettings) {
    if lightcraft_pipeline::ir_superblue::active_superblue_base(s).is_some() {
        lightcraft_pipeline::ir_superblue::clear_superblue_foliage(s);
    }
    if lightcraft_pipeline::ir_chrome::active_chrome_base(s).is_some() {
        lightcraft_pipeline::ir_chrome::clear_chrome_finish(s);
    }
    s.channel_mixer = lightcraft_develop::ChannelMixer::default();
    s.ir_mix = None;
}

fn mix_family_tip(spec: &HubIrMixSpec) -> String {
    let fam = match spec.family {
        "swap" => crate::i18n::tr("Neutral-preserving sRGB false-colour channel swap"),
        "swap-variant" => crate::i18n::tr("Neutral-preserving sRGB partial or cyclic swap variation"),
        "creative" => crate::i18n::tr("Neutral-preserving creative false-colour infrared matrix"),
        "fit" => crate::i18n::tr("Neutral-preserving fitted foliage-and-sky infrared matrix"),
        "mono" => crate::i18n::tr("Neutral-preserving infrared monochrome channel mix"),
        "chrome" => crate::i18n::tr("Neutral-preserving dual-band infrared colour matrix (no R↔B swap)"),
        _ => crate::i18n::tr("Neutral-preserving sRGB 3×3 infrared channel mix"),
    };
    let bands: Vec<&str> = spec.filters.iter().copied().filter(|f| f.chars().all(|c| c.is_ascii_digit())).collect();
    let toggle = crate::i18n::tr("Click to apply; click again when active to return to the base mixer.");
    if bands.is_empty() { format!("{}\n{fam}. {toggle}", spec.name) } else { format!("{}\n{fam} ({} nm). {toggle}", spec.name, bands.join(" / ")) }
}

/// The sRGB swap, a toggle for the other infrared mixes, and those mixes when open (state per session). The IR mix
/// that is on is drawn selected: clicking it again turns it off, clicking another replaces it.
pub fn buttons(app: &mut LightcraftApp, ui: &mut Ui) {
    let open_id = egui::Id::unique("irMixesOpen");
    let open: bool = ui.data(|m| m.get_temp(open_id)).unwrap_or(false);
    let on = app.session.active().and_then(|id| app.session.develop_of(id)).and_then(|d| active_hub_ir_mix(&d));
    ui.horizontal_wrapped(|ui| {
        if text_button(ui, "mixerSwapRBsRGB", "Swap Red and Blue (sRGB)", on.is_some_and(|s| s.ir_mix_id == Some("swapRB")))
            .on_hover_text(crate::i18n::tr("Swap Red and Blue between sRGB primaries for classic false-colour infrared (click again to turn off)"))
            .clicked()
        {
            run(app, ui, "develop.mixerSwapRBsRGB", json!({}));
        }
        if text_button(ui, "irMixes", "More IR mixes", open)
            .on_hover_text(crate::i18n::tr("Show or hide additional sRGB infrared channel permutations and partial swaps"))
            .clicked()
        {
            ui.data_mut(|m| m.insert_temp(open_id, !open));
        }
    });
    if open {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // the sRGB red/blue swap has its own button above
            for (mix, id, label) in IrMix::ALL {
                if mix == IrMix::SwapRB {
                    continue;
                }
                let tip = match mix {
                    IrMix::SwapRB => "Swap Red and Blue between sRGB primaries",
                    IrMix::SwapRG => "Swap Red and Green between sRGB primaries (click again to turn off)",
                    IrMix::SwapGB => "Swap Green and Blue between sRGB primaries (click again to turn off)",
                    IrMix::RotateRGB => "Cycle Red → Green → Blue between sRGB primaries (click again to turn off)",
                    IrMix::RotateRBG => "Cycle Red → Blue → Green between sRGB primaries (click again to turn off)",
                    IrMix::SwapRB70 => "70 % Red ↔ Blue sRGB swap for softer pastel foliage and sky (click again to turn off)",
                    IrMix::SwapRB30 => "30 % Red ↔ Blue sRGB swap keeping warm rust-red foliage (click again to turn off)",
                    IrMix::MonoRed => "Monochrome mix from the infrared-carrying Red channel (click again to turn off)",
                };
                if text_button(ui, &format!("irMix:{id}"), label, on.is_some_and(|s| s.ir_mix_id == Some(id)))
                    .on_hover_text(crate::i18n::tr(tip))
                    .clicked()
                {
                    run(app, ui, "develop.mixerIrMix", json!({"mix": id}));
                }
            }
        });
    }
}

pub(crate) fn mix_row(app: &mut LightcraftApp, ui: &mut Ui, d: &DevelopSettings, spec: &HubIrMixSpec, widget_id: &str, active: bool) {
    let t = Tokens::get(ui.ctx());
    let row_w = ui.available_width().max(40.0);
    let (r, resp) = ui.allocate_exact_size(vec2(row_w, 24.0), Sense::click());
    crate::widgets::announce_selected(&resp, spec.name.to_string(), active);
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
    let galley = one_line(p, spec.name, t.font(12.0), text_c, (row_w - 14.0).max(16.0));
    p.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, text_c);
    if resp.hovered() && !active {
        let mut s = d.clone();
        if choose_hub_ir_mix(&mut s, spec).is_ok() {
            if !s.section_enabled("channelMixer") {
                s.set_section_enabled("channelMixer", true);
            }
            app.hover_preview = Some(HoverPreview { label: format!("IR Mix: {}", spec.name), settings: s });
        }
    }
    let resp = resp.on_hover_ui(|ui| {
        ui.label(mix_family_tip(spec));
    });
    if resp.clicked() {
        run(app, ui, "develop.mixerIrMix", json!({"mix": spec.ir_mix_id.unwrap_or(spec.id)}));
    }
}

pub(crate) fn render_group(
    app: &mut LightcraftApp,
    ui: &mut Ui,
    d: &DevelopSettings,
    active_id: Option<&str>,
    heading: Option<&str>,
    id_prefix: &str,
    specs: &[&HubIrMixSpec],
) {
    if specs.is_empty() {
        return;
    }
    if let Some(title) = heading {
        ui.add_space(2.0);
        let t = Tokens::get(ui.ctx());
        ui.label(egui::RichText::new(crate::i18n::tr(title)).font(t.semibold(11.0)).color(t.text_dim));
    }
    for spec in specs {
        let active = active_id == Some(spec.id);
        let cmd_id = spec.ir_mix_id.unwrap_or(spec.id);
        mix_row(app, ui, d, spec, &format!("{id_prefix}:{cmd_id}"), active);
    }
}
