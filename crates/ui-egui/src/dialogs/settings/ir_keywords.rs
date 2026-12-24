use serde_json::json;

use super::{check, heading, hint};
use crate::LightcraftApp;
use crate::i18n::tr;
use crate::ir_keywords::Rules;
use crate::text_field::TextField;
use crate::theme::Tokens;
use crate::widgets::{announce_live, text_button};

pub(super) fn show(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    let label = "Keyword rules";
    heading(ui, t, label);
    let mut on = app.ui.settings.ir_keyword_sections;
    if check(ui, "irKeywordSections", &mut on, "Open IR sections from keywords")
        && let Err(error) = app.run("view.irKeywordSections", json!({"on": on}))
    {
        app.toast_error(ui.ctx(), error);
    }
    hint(ui, t, "Enter one keyword=section rule per line. Matching ignores case, spaces, hyphens, and underscores.");
    hint(ui, t, "Use aerochrome, debayer, falsecolor, irmono, or superblue as the section.");

    let key = egui::Id::unique("ir-keyword-rules-draft");
    let pass = ui.ctx().cumulative_pass_nr();
    let stored = app.ui.settings.ir_keyword_rules.text();
    let draft: Option<(u64, String)> = ui.data(|data| data.get_temp(key));
    let mut text =
        draft.filter(|(previous, _)| *previous == pass || previous.checked_add(1) == Some(pass)).map_or_else(|| stored.to_owned(), |(_, text)| text);
    TextField::multiline("field:irKeywordRules", &mut text).label(tr(label)).rows(9).width(f32::INFINITY).show(ui);
    let changed = text != stored;
    let built_in = Rules::default();
    let invalid = changed.then(|| Rules::try_from(text.clone()).err()).flatten();
    if let Some(error) = &invalid {
        let response = ui.label(egui::RichText::new(error).color(t.reject));
        announce_live(&response);
    }
    let (save, restore) = ui
        .horizontal_wrapped(|ui| {
            let save =
                ui.add_enabled_ui(changed && invalid.is_none(), |ui| text_button(ui, "irKeywordRulesSave", "Save Rules", false).clicked()).inner;
            let restore = ui
                .add_enabled_ui(text != built_in.text() || stored != built_in.text(), |ui| {
                    text_button(ui, "irKeywordRulesRestore", "Restore Default Rules", false).clicked()
                })
                .inner;
            (save, restore)
        })
        .inner;
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    let mut changed = changed;
    if save || restore {
        let rules = if restore { built_in.text() } else { &text };
        match app.run("view.irKeywordSections", json!({"rules": rules})) {
            Ok(_) => {
                app.toast(ui.ctx(), tr("Keyword rules saved"));
                changed = false;
            }
            Err(error) => app.toast_error(ui.ctx(), error),
        }
    }
    ui.data_mut(|data| {
        if changed {
            data.insert_temp(key, (pass, text));
        } else {
            data.remove_temp::<(u64, String)>(key);
        }
    });
}
