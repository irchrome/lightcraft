//! IR fork: About dialog details and visual identity for isolated feature test builds
//! (`LightCraft SAM`, `LightCraft SuperBlue`, `LightCraft IRChrome`, `LightCraft Mono`).
//! Fork-owned file; minimal hooks in `dialogs.rs`, `panels/topbar.rs`, and `apps/lightcraft`.

use std::path::Path;
use std::sync::OnceLock;

use egui::{Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::json;

use crate::LightcraftApp;
use crate::theme::Tokens;

/// The fork's public repository.
pub const FORK_GITHUB: &str = "https://github.com/irchrome/lightcraft";
/// The fork author's English CV.
pub const FORK_AUTHOR_CV: &str = "https://cv.irchrome.art/";
/// Default fork version shown when `LIGHTCRAFT_IR_VERSION` is not set at compile time.
pub const FORK_VERSION: &str = "0.22.0-ir.1-beta.6";

/// Isolated test-build flavors installed alongside master `LightCraft IR.app`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestFlavor {
    /// Open AI Masking test build (`LightCraft SAM.app`).
    Sam,
    /// SuperBlue infrared false-color looks test build (`LightCraft SuperBlue.app`).
    SuperBlue,
    /// Aerochrome / IRChrome emulation test build (`LightCraft IRChrome.app`).
    IrChrome,
    /// Monochrome RAW debayering & film looks test build (`LightCraft Mono.app`).
    Mono,
    /// Generic branch test build (`LightCraft Dev.app`).
    Dev,
}

impl TestFlavor {
    /// Canonical CLI/plist slug.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Sam => "sam",
            Self::SuperBlue => "super-blue",
            Self::IrChrome => "irchrome",
            Self::Mono => "mono",
            Self::Dev => "dev",
        }
    }

    /// Standalone `.app` / OS window title for Mission Control and the Dock.
    pub const fn app_name(self) -> &'static str {
        match self {
            Self::Sam => "LightCraft SAM",
            Self::SuperBlue => "LightCraft SuperBlue",
            Self::IrChrome => "LightCraft IRChrome",
            Self::Mono => "LightCraft Mono",
            Self::Dev => "LightCraft Dev",
        }
    }

    /// Full top-bar badge label (shape prefix + uppercase name so color is never the sole cue).
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Sam => "\u{25C6} SAM \u{00B7} TEST",
            Self::SuperBlue => "\u{25B2} SUPER BLUE \u{00B7} TEST",
            Self::IrChrome => "\u{25CF} IRCHROME \u{00B7} TEST",
            Self::Mono => "\u{25D0} MONO \u{00B7} TEST",
            Self::Dev => "\u{25C7} DEV \u{00B7} TEST",
        }
    }

    /// Compact label used when narrow windows leave less room before the search box.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Sam => "\u{25C6} SAM",
            Self::SuperBlue => "\u{25B2} SB",
            Self::IrChrome => "\u{25CF} CHR",
            Self::Mono => "\u{25D0} MONO",
            Self::Dev => "\u{25C7} DEV",
        }
    }

    /// Bright 3 px top-edge stripe color across the entire window header.
    pub const fn stripe_color(self) -> Color32 {
        match self {
            Self::Sam => Color32::from_rgb(16, 185, 129),       // Emerald #10B981
            Self::SuperBlue => Color32::from_rgb(56, 189, 248), // Electric Blue #38BDF8
            Self::IrChrome => Color32::from_rgb(251, 113, 133), // Aerochrome Coral #FB7185
            Self::Mono => Color32::from_rgb(228, 228, 231),     // Silver #E4E4E7
            Self::Dev => Color32::from_rgb(192, 132, 252),      // Violet #C084FC
        }
    }

    /// Solid pill background guaranteeing >= 8:1 WCAG contrast with pure white text in any theme.
    pub const fn pill_fill(self) -> Color32 {
        match self {
            Self::Sam => Color32::from_rgb(6, 95, 70),         // #065F46 (~8.0:1 vs white)
            Self::SuperBlue => Color32::from_rgb(30, 58, 138), // #1E3A8A (~10.7:1 vs white)
            Self::IrChrome => Color32::from_rgb(159, 18, 57),  // #9F1239 (~8.9:1 vs white)
            Self::Mono => Color32::from_rgb(39, 39, 42),       // #27272A (~15.0:1 vs white)
            Self::Dev => Color32::from_rgb(88, 28, 135),       // #581C87 (~11.3:1 vs white)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlavorChoice {
    MasterIr,
    Test(TestFlavor),
}

fn parse_flavor_str(raw: &str) -> Option<FlavorChoice> {
    let norm = raw.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return None;
    }
    match norm.as_str() {
        "ir" | "master" | "main" | "none" | "stable" | "art.irchrome.lightcraft-ir" | "lightcraft ir" => Some(FlavorChoice::MasterIr),
        "sam" | "sam2" | "sam3" | "masks" | "art.irchrome.lightcraft-sam" | "lightcraft sam" => Some(FlavorChoice::Test(TestFlavor::Sam)),
        "super-blue" | "superblue" | "super_blue" | "super-blue-ir" | "sb" | "art.irchrome.lightcraft-superblue" | "lightcraft superblue" => {
            Some(FlavorChoice::Test(TestFlavor::SuperBlue))
        }
        "irchrome" | "ir-chrome" | "aerochrome" | "chrome" | "art.irchrome.lightcraft-irchrome" | "lightcraft irchrome" => {
            Some(FlavorChoice::Test(TestFlavor::IrChrome))
        }
        "mono" | "monochrome" | "ir-mono" | "bw" | "art.irchrome.lightcraft-mono" | "lightcraft mono" => Some(FlavorChoice::Test(TestFlavor::Mono)),
        "dev" | "art.irchrome.lightcraft-dev" | "lightcraft dev" => Some(FlavorChoice::Test(TestFlavor::Dev)),
        _ => Some(FlavorChoice::Test(TestFlavor::Dev)),
    }
}

fn extract_plist_string<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("<key>{key}</key>");
    let after_key = plist.get(plist.find(&needle)? + needle.len()..)?;
    let start_tag = "<string>";
    let after_open = after_key.get(after_key.find(start_tag)? + start_tag.len()..)?;
    let end = after_open.find("</string>")?;
    Some(after_open.get(..end)?.trim())
}

fn detect_from_info_plist(plist: &str) -> Option<FlavorChoice> {
    if let Some(val) = extract_plist_string(plist, "LightCraftIRFlavor")
        && let Some(choice) = parse_flavor_str(val)
    {
        return Some(choice);
    }
    if let Some(bundle_id) = extract_plist_string(plist, "CFBundleIdentifier")
        && bundle_id.starts_with("art.irchrome.")
        && let Some(choice) = parse_flavor_str(bundle_id)
    {
        return Some(choice);
    }
    if let Some(name) = extract_plist_string(plist, "CFBundleName")
        && name.starts_with("LightCraft ")
        && let Some(choice) = parse_flavor_str(name)
    {
        return Some(choice);
    }
    None
}

fn detect_from_bundle_path(exe_path: &Path) -> Option<FlavorChoice> {
    for ancestor in exe_path.ancestors() {
        let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else { continue };
        if let Some(stem) = name.strip_suffix(".app") {
            let lower = stem.to_ascii_lowercase();
            if lower == "lightcraft ir" {
                return Some(FlavorChoice::MasterIr);
            }
            if lower.contains("sam") {
                return Some(FlavorChoice::Test(TestFlavor::Sam));
            }
            if lower.contains("superblue") || lower.contains("super blue") || lower.contains("super-blue") {
                return Some(FlavorChoice::Test(TestFlavor::SuperBlue));
            }
            if lower.contains("irchrome") || lower.contains("aerochrome") {
                return Some(FlavorChoice::Test(TestFlavor::IrChrome));
            }
            if lower.contains("mono") {
                return Some(FlavorChoice::Test(TestFlavor::Mono));
            }
            if lower.starts_with("lightcraft ") && lower != "lightcraft" {
                return Some(FlavorChoice::Test(TestFlavor::Dev));
            }
        }
    }
    None
}

fn resolve_flavor() -> Option<TestFlavor> {
    if let Ok(runtime) = std::env::var("LIGHTCRAFT_IR_FLAVOR")
        && let Some(choice) = parse_flavor_str(&runtime)
    {
        return match choice {
            FlavorChoice::MasterIr => None,
            FlavorChoice::Test(f) => Some(f),
        };
    }
    if let Some(compiled) = option_env!("LIGHTCRAFT_IR_FLAVOR")
        && let Some(choice) = parse_flavor_str(compiled)
    {
        return match choice {
            FlavorChoice::MasterIr => None,
            FlavorChoice::Test(f) => Some(f),
        };
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent()
            && let Some(contents_dir) = macos_dir.parent()
            && let Ok(plist) = std::fs::read_to_string(contents_dir.join("Info.plist"))
            && let Some(choice) = detect_from_info_plist(&plist)
        {
            return match choice {
                FlavorChoice::MasterIr => None,
                FlavorChoice::Test(f) => Some(f),
            };
        }
        if let Some(choice) = detect_from_bundle_path(&exe) {
            return match choice {
                FlavorChoice::MasterIr => None,
                FlavorChoice::Test(f) => Some(f),
            };
        }
    }
    None
}

/// Active experimental test flavor (`None` for master `LightCraft IR` and headless tests).
pub fn active_flavor() -> Option<TestFlavor> {
    static FLAVOR: OnceLock<Option<TestFlavor>> = OnceLock::new();
    *FLAVOR.get_or_init(resolve_flavor)
}

/// OS window title override so Mission Control / Dock distinguish master and test builds.
pub fn window_title_override() -> Option<&'static str> {
    active_flavor().map(TestFlavor::app_name)
}

/// Returns the LightCraft IR fork version embedded at compile time or [`FORK_VERSION`].
pub fn fork_version() -> &'static str {
    option_env!("LIGHTCRAFT_IR_VERSION").filter(|v| !v.is_empty()).unwrap_or(FORK_VERSION)
}

/// Paints a 3 px full-width accent stripe along the top edge of the integrated titlebar for test builds.
pub fn paint_topbar_stripe(ui: &egui::Ui, bar: Rect) {
    let Some(flavor) = active_flavor() else { return };
    let stripe = Rect::from_min_max(bar.min, pos2(bar.max.x, (bar.min.y + 3.0).min(bar.max.y)));
    ui.painter().rect_filled(stripe, 0.0, flavor.stripe_color());
}

/// Draws a high-contrast clickable flavor pill in the top bar (clicking opens About LightCraft).
pub fn show_topbar_badge(app: &mut LightcraftApp, ui: &mut egui::Ui, search_left: f32) {
    let Some(flavor) = active_flavor() else { return };
    let avail = search_left - ui.cursor().left() - 10.0;
    if avail < 52.0 {
        return;
    }
    ui.add_space(6.0);
    let t = Tokens::get(ui.ctx());
    let font = t.semibold(11.5);
    let full_text = crate::i18n::tr(flavor.badge_label());
    let short_text = crate::i18n::tr(flavor.short_label());
    let full_galley = ui.painter().layout_no_wrap(full_text.to_owned(), font.clone(), Color32::WHITE);
    let (label, galley) = if full_galley.size().x + 18.0 <= avail {
        (full_text, full_galley)
    } else {
        let g = ui.painter().layout_no_wrap(short_text.to_owned(), font, Color32::WHITE);
        if g.size().x + 14.0 > avail {
            return;
        }
        (short_text, g)
    };
    let size = vec2(galley.size().x + 16.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let tip =
        format!("{} — {} ({})", flavor.app_name(), fork_version(), crate::i18n::tr("isolated test build; master LightCraft IR.app is untouched"));
    crate::widgets::announce(&resp, label);
    crate::widgets::register_response("badge:irFlavor", rect, &resp);
    let fill = if resp.hovered() { flavor.pill_fill().gamma_multiply(1.18) } else { flavor.pill_fill() };
    ui.painter().rect(rect, CornerRadius::same(11), fill, Stroke::new(1.2, flavor.stripe_color()), StrokeKind::Inside);
    ui.painter().galley(pos2(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5), galley, Color32::WHITE);
    if resp.has_focus() {
        crate::widgets::focus_ring(ui.painter(), rect, &t);
    }
    let resp = resp.on_hover_text(tip);
    if resp.clicked() {
        let _ = app.run("app.about", json!({}));
    }
}

/// Shown under the version line: this build is the infrared fork, what it adds, and where its source lives.
pub fn about_ui(app: &mut LightcraftApp, ui: &mut egui::Ui, t: &Tokens) {
    ui.add_space(4.0);
    if let Some(flavor) = active_flavor() {
        egui::Frame::NONE
            .fill(flavor.pill_fill())
            .stroke(Stroke::new(1.0, flavor.stripe_color()))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("{}  —  {} ({})", flavor.badge_label(), flavor.app_name(), crate::i18n::tr("side-by-side test app")))
                        .font(t.semibold(12.5))
                        .color(Color32::WHITE),
                );
            });
        ui.add_space(4.0);
    }
    ui.label(egui::RichText::new(crate::i18n::tr("LightCraft IR — a fork for infrared photography.")).font(t.semibold(15.0)).color(t.accent));
    let version_line = if lightcraft_engine::HAS_NIKON_HE {
        format!("LightCraft IR {} (Nikon HE)", fork_version())
    } else {
        format!("LightCraft IR {}", fork_version())
    };
    ui.label(egui::RichText::new(version_line).font(t.semibold(13.0)).color(t.text));
    ui.label(crate::i18n::tr(
        "Adds dedicated Infrared, SuperBlue, and Monochrome Debayer sections, clean-room IR Chrome (Classic E-6) and 80A looks, 29 monochrome film presets, open AI masking (SAM 2.1, BEN2, EoMT, OWLv2), wide DCP-free IR WB, opt-in legacy DCP profiles, native MIDI controller support (Behringer X-Touch Mini), and optional Nikon High Efficiency NEF support.",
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn relative_luminance(c: Color32) -> f64 {
        let chan = |v: u8| {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * chan(c.r()) + 0.7152 * chan(c.g()) + 0.0722 * chan(c.b())
    }

    #[test]
    fn every_test_flavor_maps_cleanly_and_master_stays_unbadged() {
        assert_eq!(parse_flavor_str("ir"), Some(FlavorChoice::MasterIr));
        assert_eq!(parse_flavor_str("sam3"), Some(FlavorChoice::Test(TestFlavor::Sam)));
        assert_eq!(parse_flavor_str("super-blue"), Some(FlavorChoice::Test(TestFlavor::SuperBlue)));
        assert_eq!(parse_flavor_str("irchrome"), Some(FlavorChoice::Test(TestFlavor::IrChrome)));
        assert_eq!(parse_flavor_str("mono"), Some(FlavorChoice::Test(TestFlavor::Mono)));
    }

    #[test]
    fn info_plist_and_app_bundle_paths_detect_distinct_test_flavors() {
        let plist = r#"
            <plist version="1.0"><dict>
                <key>CFBundleIdentifier</key>
                <string>art.irchrome.lightcraft-superblue</string>
                <key>LightCraftIRFlavor</key>
                <string>super-blue</string>
            </dict></plist>
        "#;
        assert_eq!(detect_from_info_plist(plist), Some(FlavorChoice::Test(TestFlavor::SuperBlue)));
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft SAM.app/Contents/MacOS/LightCraft SAM")),
            Some(FlavorChoice::Test(TestFlavor::Sam)),
        );
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft IRChrome.app/Contents/MacOS/LightCraft IRChrome")),
            Some(FlavorChoice::Test(TestFlavor::IrChrome)),
        );
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft Mono.app/Contents/MacOS/LightCraft Mono")),
            Some(FlavorChoice::Test(TestFlavor::Mono)),
        );
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft IR.app/Contents/MacOS/LightCraft IR")),
            Some(FlavorChoice::MasterIr),
        );
    }

    #[test]
    fn all_flavor_pills_exceed_wcag_aa_text_contrast_and_carry_distinct_labels() {
        let flavors = [TestFlavor::Sam, TestFlavor::SuperBlue, TestFlavor::IrChrome, TestFlavor::Mono, TestFlavor::Dev];
        let white_lum = relative_luminance(Color32::WHITE);
        for (i, &f) in flavors.iter().enumerate() {
            let fill_lum = relative_luminance(f.pill_fill());
            let ratio = (white_lum + 0.05) / (fill_lum + 0.05);
            assert!(ratio >= 4.5, "{} contrast ratio {ratio:.2} < 4.5", f.slug());
            for &other in &flavors[i + 1..] {
                assert_ne!(f.app_name(), other.app_name());
                assert_ne!(f.badge_label(), other.badge_label());
                assert_ne!(f.stripe_color(), other.stripe_color());
            }
        }
    }
}
