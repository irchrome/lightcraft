//! IR fork: what the About dialog says about this build (fork-owned file; one call in `dialogs.rs`).

use crate::LightcraftApp;
use crate::theme::Tokens;

/// The fork's public repository.
pub const FORK_GITHUB: &str = "https://github.com/irchrome/lightcraft";
/// The fork author's English CV.
pub const FORK_AUTHOR_CV: &str = "https://cv.irchrome.art/";
/// Default fork version shown when `LIGHTCRAFT_IR_VERSION` is not set at compile time.
pub const FORK_VERSION: &str = "0.22.0-ir.1-beta.3";

/// Returns the LightCraft IR fork version embedded at compile time or [`FORK_VERSION`].
pub fn fork_version() -> &'static str {
    option_env!("LIGHTCRAFT_IR_VERSION").filter(|v| !v.is_empty()).unwrap_or(FORK_VERSION)
}

/// Shown under the version line: this build is the infrared fork, what it adds, and where its source lives.
pub fn about_ui(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(crate::i18n::tr("LightCraft IR — a fork for infrared photography.")).font(t.semibold(15.0)).color(t.accent));
    let version_line = if lightcraft_engine::HAS_NIKON_HE {
        format!("LightCraft IR {} (Nikon HE)", fork_version())
    } else {
        format!("LightCraft IR {}", fork_version())
    };
    ui.label(egui::RichText::new(version_line).font(t.semibold(13.0)).color(t.text));
    ui.label(crate::i18n::tr(
        "Adds dedicated Infrared Edit sections, red/blue swaps and infrared channel mixes in sRGB, soft IR gamut compression, camera-bound DCP profiles with Lightroom camera recovery, and optional Nikon High Efficiency NEF support.",
    ));
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("Maintained by"));
        let cv = ui.link("Alexandr Korolev").on_hover_text(FORK_AUTHOR_CV);
        if cv.clicked() {
            let _ = crate::links::open(app, FORK_AUTHOR_CV);
        }
        ui.label("·");
        let r = ui.link(crate::i18n::tr("IR fork on GitHub")).on_hover_text(FORK_GITHUB);
        if r.clicked() {
            let _ = crate::links::open(app, FORK_GITHUB);
        }
    });
    ui.add_space(4.0);
}
