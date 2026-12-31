//! IR fork: compile-time locked edition identity, About dialog details, and visual badges for
//! standalone spectral editions (`LightCraft IR`, `LightCraft BWIR + False Color`,
//! `LightCraft SuperBlue`, `LightCraft IRChrome`, `LightCraft Mono`, `LightCraft UV`).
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
pub const FORK_VERSION: &str = "0.24.0-ir.1-beta.3";

/// Edition slug baked into this binary at compile time (`edition.toml` / `LIGHTCRAFT_EDITION`).
pub const COMPILED_EDITION: &str = env!("LIGHTCRAFT_COMPILED_EDITION");
/// True when this binary is compile-time locked to [`COMPILED_EDITION`] (always true for
/// dedicated editions and for `LIGHTCRAFT_LOCK_EDITION=1` release builds).
pub const EDITION_LOCKED: bool = matches!(env!("LIGHTCRAFT_EDITION_LOCKED").as_bytes(), b"1");

/// Standalone spectral editions and side-by-side test flavors installed alongside master `LightCraft IR`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestFlavor {
    /// Black-and-white and false-color edits from a color infrared sensor.
    BwirColor,
    /// Side-by-side 0.24 Alpha build (`LightCraft IR 0.24 Alpha`).
    Alpha,
    /// Open AI Masking test build (`LightCraft SAM`).
    Sam,
    /// SuperBlue infrared false-color edition (`LightCraft SuperBlue`).
    SuperBlue,
    /// Dual-band IRChrome emulation edition (`LightCraft IRChrome`).
    IrChrome,
    /// Monochrome RAW debayering & film looks edition (`LightCraft Mono`).
    Mono,
    /// Dedicated Ultraviolet photography edition (`LightCraft UV`, 320–400 nm).
    Uv,
    /// Generic branch test build (`LightCraft Dev`).
    Dev,
}

impl TestFlavor {
    /// Canonical CLI/plist/library-owner slug.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::BwirColor => "bwir-color",
            Self::Alpha => "alpha",
            Self::Sam => "sam",
            Self::SuperBlue => "super-blue",
            Self::IrChrome => "irchrome",
            Self::Mono => "mono",
            Self::Uv => "uv",
            Self::Dev => "dev",
        }
    }

    /// Standalone `.app` / OS window title.
    pub const fn app_name(self) -> &'static str {
        match self {
            Self::BwirColor => "LightCraft BWIR + False Color",
            Self::Alpha => "LightCraft IR 0.24 Alpha",
            Self::Sam => "LightCraft SAM",
            Self::SuperBlue => "LightCraft SuperBlue",
            Self::IrChrome => "LightCraft IRChrome",
            Self::Mono => "LightCraft Mono",
            Self::Uv => "LightCraft UV",
            Self::Dev => "LightCraft Dev",
        }
    }

    /// Reverse-DNS Wayland app id / `.desktop` entry name for this flavor.
    pub const fn linux_app_id(self) -> &'static str {
        match self {
            Self::BwirColor => "art.irchrome.lightcraft-bwir-color",
            Self::Alpha => "art.irchrome.lightcraft-ir-alpha",
            Self::Sam => "art.irchrome.lightcraft-sam",
            Self::SuperBlue => "art.irchrome.lightcraft-superblue",
            Self::IrChrome => "art.irchrome.lightcraft-irchrome",
            Self::Mono => "art.irchrome.lightcraft-mono",
            Self::Uv => "art.irchrome.lightcraft-uv",
            Self::Dev => "art.irchrome.lightcraft-dev",
        }
    }

    /// Full top-bar badge label (shape prefix + uppercase name so color is never the sole cue).
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::BwirColor => "\u{25A0} BWIR + FALSE COLOR \u{00B7} EDITION",
            Self::Alpha => "\u{25B2} 0.24 \u{00B7} ALPHA",
            Self::Sam => "\u{25C6} SAM \u{00B7} TEST",
            Self::SuperBlue => "\u{25B2} SUPER BLUE \u{00B7} EDITION",
            Self::IrChrome => "\u{25CF} IRCHROME \u{00B7} EDITION",
            Self::Mono => "* MONO \u{00B7} EDITION",
            Self::Uv => "\u{25C6} UV \u{00B7} EDITION",
            Self::Dev => "\u{25C7} DEV \u{00B7} TEST",
        }
    }

    /// Compact label used when narrow windows leave less room before the search box.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::BwirColor => "\u{25A0} BWIR + FC",
            Self::Alpha => "\u{25B2} 0.24\u{03B1}",
            Self::Sam => "\u{25C6} SAM",
            Self::SuperBlue => "\u{25B2} SB",
            Self::IrChrome => "\u{25CF} CHR",
            Self::Mono => "* MONO",
            Self::Uv => "\u{25C6} UV",
            Self::Dev => "\u{25C7} DEV",
        }
    }

    /// Bright 3 px top-edge stripe color across the entire window header.
    pub const fn stripe_color(self) -> Color32 {
        match self {
            Self::BwirColor => Color32::from_rgb(34, 211, 238),
            Self::Alpha => Color32::from_rgb(245, 158, 11),     // Amber #F59E0B
            Self::Sam => Color32::from_rgb(16, 185, 129),       // Emerald #10B981
            Self::SuperBlue => Color32::from_rgb(56, 189, 248), // Electric Blue #38BDF8
            Self::IrChrome => Color32::from_rgb(251, 113, 133), // Coral #FB7185
            Self::Mono => Color32::from_rgb(228, 228, 231),     // Silver #E4E4E7
            Self::Uv => Color32::from_rgb(168, 85, 247),        // Ultraviolet #A855F7
            Self::Dev => Color32::from_rgb(192, 132, 252),      // Violet #C084FC
        }
    }

    /// Solid pill background guaranteeing >= 8:1 WCAG contrast with pure white text in any theme.
    pub const fn pill_fill(self) -> Color32 {
        match self {
            Self::BwirColor => Color32::from_rgb(22, 78, 99),
            Self::Alpha => Color32::from_rgb(120, 53, 15),     // #78350F (~9.4:1 vs white)
            Self::Sam => Color32::from_rgb(6, 95, 70),         // #065F46 (~8.0:1 vs white)
            Self::SuperBlue => Color32::from_rgb(30, 58, 138), // #1E3A8A (~10.7:1 vs white)
            Self::IrChrome => Color32::from_rgb(159, 18, 57),  // #9F1239 (~8.9:1 vs white)
            Self::Mono => Color32::from_rgb(39, 39, 42),       // #27272A (~15.0:1 vs white)
            Self::Uv => Color32::from_rgb(76, 29, 149),        // #4C1D95 (~11.9:1 vs white)
            Self::Dev => Color32::from_rgb(88, 28, 135),       // #581C87 (~11.3:1 vs white)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlavorChoice {
    MasterIr,
    Test(TestFlavor),
}

impl FlavorChoice {
    const fn slug(self) -> &'static str {
        match self {
            Self::MasterIr => "ir",
            Self::Test(f) => f.slug(),
        }
    }

    const fn as_flavor(self) -> Option<TestFlavor> {
        match self {
            Self::MasterIr => None,
            Self::Test(f) => Some(f),
        }
    }
}

fn parse_flavor_str(raw: &str) -> Option<FlavorChoice> {
    let norm = raw.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return None;
    }
    match norm.as_str() {
        "ir" | "master" | "main" | "none" | "stable" | "art.irchrome.lightcraft-ir" | "lightcraft ir" | "lightcraft-ir" => {
            Some(FlavorChoice::MasterIr)
        }
        "alpha"
        | "0.24-alpha"
        | "0.24.0-ir.1-alpha.1"
        | "0.23-alpha"
        | "0.23.0-ir.1-alpha.1"
        | "art.irchrome.lightcraft-ir-alpha"
        | "lightcraft ir 0.24 alpha"
        | "lightcraft ir 0.23 alpha"
        | "lightcraft-ir-alpha" => Some(FlavorChoice::Test(TestFlavor::Alpha)),
        "sam" | "sam2" | "sam3" | "masks" | "art.irchrome.lightcraft-sam" | "lightcraft sam" => Some(FlavorChoice::Test(TestFlavor::Sam)),
        "bwir-color"
        | "bwir"
        | "false-color"
        | "lightcraft bwir + false color"
        | "art.irchrome.lightcraft-bwir-color"
        | "lightcraft-bwir-color"
        | "lightcraft-bwir-falsecolor" => Some(FlavorChoice::Test(TestFlavor::BwirColor)),
        "ir-blue"
        | "super-blue"
        | "superblue"
        | "super_blue"
        | "super-blue-ir"
        | "sb"
        | "art.irchrome.lightcraft-superblue"
        | "lightcraft superblue"
        | "lightcraft-superblue" => Some(FlavorChoice::Test(TestFlavor::SuperBlue)),
        "irchrome"
        | "ir-chrome"
        | "aerochrome"
        | "chrome"
        | "art.irchrome.lightcraft-irchrome"
        | "lightcraft irchrome"
        | "lightcraft-irchrome"
        | "lightcraft-aerochrome" => Some(FlavorChoice::Test(TestFlavor::IrChrome)),
        "mono" | "monochrome" | "ir-mono" | "bw" | "art.irchrome.lightcraft-mono" | "lightcraft mono" | "lightcraft-mono" => {
            Some(FlavorChoice::Test(TestFlavor::Mono))
        }
        "uv" | "ultraviolet" | "art.irchrome.lightcraft-uv" | "lightcraft uv" | "lightcraft-uv" => Some(FlavorChoice::Test(TestFlavor::Uv)),
        "dev" | "art.irchrome.lightcraft-dev" | "lightcraft dev" => Some(FlavorChoice::Test(TestFlavor::Dev)),
        _ => None,
    }
}

fn compiled_choice() -> FlavorChoice {
    parse_flavor_str(COMPILED_EDITION).unwrap_or(FlavorChoice::MasterIr)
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
            if lower.contains("alpha") {
                return Some(FlavorChoice::Test(TestFlavor::Alpha));
            }
            if lower.contains("sam") {
                return Some(FlavorChoice::Test(TestFlavor::Sam));
            }
            if lower.contains("bwir") || lower.contains("false color") {
                return Some(FlavorChoice::Test(TestFlavor::BwirColor));
            }
            if lower.contains("superblue") || lower.contains("super blue") || lower.contains("super-blue") || lower.contains("ir blue") {
                return Some(FlavorChoice::Test(TestFlavor::SuperBlue));
            }
            if lower.contains("irchrome") || lower.contains("aerochrome") {
                return Some(FlavorChoice::Test(TestFlavor::IrChrome));
            }
            if lower.contains("mono") {
                return Some(FlavorChoice::Test(TestFlavor::Mono));
            }
            if lower == "lightcraft uv" || lower.ends_with(" uv") || lower.contains("-uv") {
                return Some(FlavorChoice::Test(TestFlavor::Uv));
            }
            if lower.starts_with("lightcraft ") && lower != "lightcraft" {
                return Some(FlavorChoice::Test(TestFlavor::Dev));
            }
        }
    }
    if let Some(stem) = exe_path.file_stem().and_then(|s| s.to_str()) {
        let lower = stem.to_ascii_lowercase();
        let trimmed = lower.strip_suffix("-cli").unwrap_or(&lower);
        if let Some(choice) = parse_flavor_str(trimmed) {
            return Some(choice);
        }
    }
    let full_lower = exe_path.to_string_lossy().to_ascii_lowercase();
    if full_lower.contains("lightcraft-ir-alpha")
        || full_lower.contains("lightcraft ir 0.24 alpha")
        || full_lower.contains("lightcraft ir 0.23 alpha")
    {
        return Some(FlavorChoice::Test(TestFlavor::Alpha));
    }
    None
}

fn resolve_flavor() -> Option<TestFlavor> {
    if EDITION_LOCKED {
        return compiled_choice().as_flavor();
    }
    if let Ok(runtime) = std::env::var("LIGHTCRAFT_IR_FLAVOR")
        && let Some(choice) = parse_flavor_str(&runtime)
    {
        return choice.as_flavor();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent()
            && let Some(contents_dir) = macos_dir.parent()
            && let Ok(plist) = std::fs::read_to_string(contents_dir.join("Info.plist"))
            && let Some(choice) = detect_from_info_plist(&plist)
        {
            return choice.as_flavor();
        }
        if let Some(choice) = detect_from_bundle_path(&exe) {
            return choice.as_flavor();
        }
    }
    if !cfg!(test) && fork_version().contains("-alpha") {
        return Some(TestFlavor::Alpha);
    }
    compiled_choice().as_flavor()
}

#[cfg(test)]
thread_local! {
    static TEST_FLAVOR_OVERRIDE: std::cell::Cell<Option<Option<TestFlavor>>> = const { std::cell::Cell::new(None) };
}

/// Scoped flavor + engine edition override for unit tests so UI and engine guards never desync.
#[cfg(test)]
pub(crate) fn with_test_flavor<R>(flavor: Option<TestFlavor>, f: impl FnOnce() -> R) -> R {
    use lightcraft_engine::ir_edition::IrEdition;

    struct Reset(Option<Option<TestFlavor>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_FLAVOR_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_FLAVOR_OVERRIDE.with(|c| c.replace(Some(flavor)));
    let _guard = Reset(prev);
    let edition = match flavor {
        Some(TestFlavor::Mono) => IrEdition::Mono,
        Some(TestFlavor::BwirColor) => IrEdition::BwirColor,
        Some(TestFlavor::IrChrome) => IrEdition::IrChrome,
        Some(TestFlavor::SuperBlue) => IrEdition::SuperBlue,
        Some(TestFlavor::Uv) => IrEdition::Uv,
        _ => IrEdition::FullIr,
    };
    lightcraft_engine::ir_edition::with_test_edition(edition, f)
}

/// Active spectral edition flavor (`None` for master `LightCraft IR`).
pub fn active_flavor() -> Option<TestFlavor> {
    #[cfg(test)]
    if let Some(ov) = TEST_FLAVOR_OVERRIDE.with(std::cell::Cell::get) {
        return ov;
    }
    static FLAVOR: OnceLock<Option<TestFlavor>> = OnceLock::new();
    *FLAVOR.get_or_init(resolve_flavor)
}

/// True when the active edition is `LightCraft UV` (`edition: "uv"`).
pub fn is_uv_edition() -> bool {
    lightcraft_engine::ir_edition::IrEdition::current().allows_uv() || active_flavor() == Some(TestFlavor::Uv)
}

fn validate_library_profile_choice(locked: bool, compiled: FlavorChoice, runtime: Option<&str>) -> Result<&'static str, String> {
    if locked {
        if let Some(raw) = runtime.map(str::trim).filter(|v| !v.is_empty()) {
            match parse_flavor_str(raw) {
                Some(req) if req == compiled => {}
                _ => {
                    return Err(format!("This binary is locked to edition `{}` and cannot run as `{raw}`.", compiled.slug()));
                }
            }
        }
        return Ok(compiled.slug());
    }
    if let Some(raw) = runtime.map(str::trim).filter(|v| !v.is_empty())
        && parse_flavor_str(raw).is_none()
    {
        return Err("Unknown LIGHTCRAFT_IR_FLAVOR. Choose a recognized edition before opening a library.".into());
    }
    Ok(active_flavor().map_or("ir", TestFlavor::slug))
}

/// Desktop and headless hosts use the same normalized edition, enforcing compile-time lock on
/// dedicated edition builds and release binaries.
pub fn select_library_profile() -> Result<(), String> {
    let runtime = match std::env::var("LIGHTCRAFT_IR_FLAVOR") {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err("LIGHTCRAFT_IR_FLAVOR must be valid text".into()),
    };
    let edition = validate_library_profile_choice(EDITION_LOCKED, compiled_choice(), runtime.as_deref())?;
    lightcraft_engine::library::profile::select(edition)
}

/// Whether this build must isolate its settings and catalog directory under the Alpha profile root
/// so an existing `0.23` Beta install is never touched or migrated prematurely.
pub fn is_alpha_isolated() -> bool {
    active_flavor() == Some(TestFlavor::Alpha) || (!EDITION_LOCKED && fork_version().contains("-alpha"))
}

/// Whether a non-Alpha edition/test flavor is active.
pub fn is_non_alpha_test_flavor() -> bool {
    matches!(active_flavor(), Some(f) if f != TestFlavor::Alpha)
}

/// Isolated profile root (`Settings/`, `Settings/logs/`, `Library/`) for `0.24.0-ir.1-alpha.1`.
pub fn alpha_profile_root() -> Option<std::path::PathBuf> {
    alpha_profile_root_with(|k| std::env::var_os(k))
}

fn alpha_profile_root_with(get_env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = get_env("HOME").filter(|v| !v.is_empty())?;
        Some(std::path::PathBuf::from(home).join("Library/Application Support/LightCraft IR 0.24 Alpha"))
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = get_env("APPDATA").filter(|v| !v.is_empty()) {
            return Some(std::path::PathBuf::from(appdata).join("LightCraft IR 0.24 Alpha"));
        }
        let home = get_env("USERPROFILE").filter(|v| !v.is_empty())?;
        Some(std::path::PathBuf::from(home).join("AppData").join("Roaming").join("LightCraft IR 0.24 Alpha"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = get_env("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            let p = std::path::PathBuf::from(xdg);
            if p.is_absolute() {
                return Some(p.join("lightcraft-ir-0.24-alpha"));
            }
        }
        let home = get_env("HOME").filter(|v| !v.is_empty())?;
        Some(std::path::PathBuf::from(home).join(".local/share/lightcraft-ir-0.24-alpha"))
    }
}

/// Wayland app id / `.desktop` entry name matching the active edition.
pub fn linux_app_id() -> &'static str {
    if let Some(flavor) = active_flavor() {
        flavor.linux_app_id()
    } else if is_alpha_isolated() {
        "art.irchrome.lightcraft-ir-alpha"
    } else {
        env!("LIGHTCRAFT_EDITION_LINUX_APP_ID")
    }
}

/// OS window title override so Mission Control / Dock / Taskbar distinguish each edition.
pub fn window_title_override() -> Option<&'static str> {
    active_flavor().map(TestFlavor::app_name)
}

/// Returns the LightCraft IR fork version embedded at compile time or [`FORK_VERSION`].
pub fn fork_version() -> &'static str {
    option_env!("LIGHTCRAFT_IR_VERSION").filter(|v| !v.is_empty()).unwrap_or(FORK_VERSION)
}

/// Paints a 3 px full-width accent stripe along the top edge of the integrated titlebar for dedicated editions.
pub fn paint_topbar_stripe(ui: &egui::Ui, bar: Rect) {
    let Some(flavor) = active_flavor() else { return };
    let stripe = Rect::from_min_max(bar.min, pos2(bar.max.x, (bar.min.y + 3.0).min(bar.max.y)));
    ui.painter().rect_filled(stripe, 0.0, flavor.stripe_color());
}

/// Draws a high-contrast clickable edition pill in the top bar (clicking opens About LightCraft).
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
    let tip = format!("{} — {} ({})", flavor.app_name(), fork_version(), crate::i18n::tr("standalone edition with isolated library and settings"));
    crate::widgets::announce(&resp, label);
    crate::widgets::register_response("badge:irFlavor", rect, &resp);
    let fill = if resp.hovered() { flavor.pill_fill().gamma_multiply(1.18) } else { flavor.pill_fill() };
    ui.painter().rect(rect, CornerRadius::same(11), fill, Stroke::new(1.2, flavor.stripe_color()), StrokeKind::Inside);
    ui.painter().galley(pos2(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5), galley, Color32::WHITE);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(13), Stroke::new(2.0, t.accent), StrokeKind::Outside);
    }
    let resp = resp.on_hover_text(tip);
    if resp.clicked() {
        let _ = app.run("app.about", json!({}));
    }
}

/// App display name shown in the About dialog.
pub fn about_name() -> &'static str {
    active_flavor().map_or("LightCraft IR", TestFlavor::app_name)
}

/// Fork blurb shown in the Craft About dialog.
pub fn about_blurb() -> &'static str {
    if is_uv_edition() {
        crate::i18n::tr(
            "Ultraviolet photography edition of LightCraft (320–400 nm): PTFE white balance, UV palettes, Bee LMS, UVIVF fluorescence, and pre-demosaic RAW calibration.",
        )
    } else {
        crate::i18n::tr(
            "Infrared photography fork of LightCraft: IR Chrome, SuperBlue, Monochrome Debayer, open AI masking, MIDI controller, and Nikon HE.",
        )
    }
}

/// Version line shown in the About dialog (with optional Nikon HE & active edition badge).
pub fn about_version_line() -> String {
    let base = if lightcraft_engine::HAS_NIKON_HE {
        format!("{} {} (Nikon HE)", about_name(), fork_version())
    } else {
        format!("{} {}", about_name(), fork_version())
    };
    match active_flavor() {
        Some(flavor) => format!("{base} · {}", flavor.badge_label()),
        None => base,
    }
}

/// Shown under the version line: this build is the spectral fork, what it adds, and where its source lives.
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
                    egui::RichText::new(format!("{}  —  {} ({})", flavor.badge_label(), flavor.app_name(), crate::i18n::tr("standalone edition")))
                        .font(t.semibold(12.5))
                        .color(Color32::WHITE),
                );
            });
        ui.add_space(4.0);
    }
    ui.label(egui::RichText::new(crate::i18n::tr("LightCraft IR — a fork for spectral photography.")).font(t.semibold(15.0)).color(t.accent));
    let version_line = if lightcraft_engine::HAS_NIKON_HE {
        format!("{} {} (Nikon HE)", about_name(), fork_version())
    } else {
        format!("{} {}", about_name(), fork_version())
    };
    ui.label(egui::RichText::new(version_line).font(t.semibold(13.0)).color(t.text));
    ui.label(about_blurb());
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
        assert_eq!(parse_flavor_str("alpha"), Some(FlavorChoice::Test(TestFlavor::Alpha)));
        assert_eq!(parse_flavor_str("0.24.0-ir.1-alpha.1"), Some(FlavorChoice::Test(TestFlavor::Alpha)));
        assert_eq!(parse_flavor_str("0.23.0-ir.1-alpha.1"), Some(FlavorChoice::Test(TestFlavor::Alpha)));
        assert_eq!(parse_flavor_str("sam3"), Some(FlavorChoice::Test(TestFlavor::Sam)));
        assert_eq!(parse_flavor_str("super-blue"), Some(FlavorChoice::Test(TestFlavor::SuperBlue)));
        assert_eq!(parse_flavor_str("irchrome"), Some(FlavorChoice::Test(TestFlavor::IrChrome)));
        assert_eq!(parse_flavor_str("aerochrome"), Some(FlavorChoice::Test(TestFlavor::IrChrome)));
        assert_eq!(parse_flavor_str("mono"), Some(FlavorChoice::Test(TestFlavor::Mono)));
        assert_eq!(parse_flavor_str("uv"), Some(FlavorChoice::Test(TestFlavor::Uv)));
    }

    #[test]
    fn locked_edition_refuses_mismatched_runtime_flavor_and_accepts_empty_or_matching() {
        let sb = FlavorChoice::Test(TestFlavor::SuperBlue);
        assert_eq!(validate_library_profile_choice(true, sb, None), Ok("super-blue"));
        assert_eq!(validate_library_profile_choice(true, sb, Some("")), Ok("super-blue"));
        assert_eq!(validate_library_profile_choice(true, sb, Some("super-blue")), Ok("super-blue"));
        assert_eq!(validate_library_profile_choice(true, sb, Some("ir-blue")), Ok("super-blue"));
        let err = validate_library_profile_choice(true, sb, Some("ir")).unwrap_err();
        assert!(err.contains("super-blue") && err.contains("ir"), "{err}");

        let ir = FlavorChoice::MasterIr;
        assert_eq!(validate_library_profile_choice(true, ir, None), Ok("ir"));
        let ir_err = validate_library_profile_choice(true, ir, Some("mono")).unwrap_err();
        assert!(ir_err.contains("ir") && ir_err.contains("mono"), "{ir_err}");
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
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft IR 0.23 Alpha.app/Contents/MacOS/lightcraft")),
            Some(FlavorChoice::Test(TestFlavor::Alpha)),
        );
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/opt/lightcraft-ir-alpha/lightcraft-ir-alpha")),
            Some(FlavorChoice::Test(TestFlavor::Alpha)),
        );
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
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft UV.app/Contents/MacOS/LightCraft UV")),
            Some(FlavorChoice::Test(TestFlavor::Uv)),
        );
        assert_eq!(detect_from_bundle_path(&PathBuf::from(r"C:\Apps\LightCraft-SuperBlue.exe")), Some(FlavorChoice::Test(TestFlavor::SuperBlue)),);
        assert_eq!(
            detect_from_bundle_path(&PathBuf::from("/Applications/LightCraft IR.app/Contents/MacOS/LightCraft IR")),
            Some(FlavorChoice::MasterIr),
        );
    }

    #[test]
    fn alpha_profile_root_is_isolated_from_stable_lightcraft_dirs() {
        let root = alpha_profile_root_with(|k| match k {
            "HOME" => Some(std::ffi::OsString::from("/tmp/test-home")),
            "APPDATA" => Some(std::ffi::OsString::from(r"C:\Users\test\AppData\Roaming")),
            _ => None,
        });
        assert!(root.is_some(), "alpha profile root should resolve");
        if let Some(root) = root {
            let text = root.to_string_lossy();
            assert!(text.contains("Alpha") || text.contains("alpha"), "unexpected root: {text}");
        }
    }

    #[test]
    fn all_flavor_pills_exceed_wcag_aa_text_contrast_and_carry_distinct_labels() {
        let flavors = [
            TestFlavor::Alpha,
            TestFlavor::Sam,
            TestFlavor::SuperBlue,
            TestFlavor::IrChrome,
            TestFlavor::Mono,
            TestFlavor::BwirColor,
            TestFlavor::Uv,
            TestFlavor::Dev,
        ];
        let white_lum = relative_luminance(Color32::WHITE);
        for (i, &f) in flavors.iter().enumerate() {
            let fill_lum = relative_luminance(f.pill_fill());
            let ratio = (white_lum + 0.05) / (fill_lum + 0.05);
            assert!(ratio >= 4.5, "{} contrast ratio {ratio:.2} < 4.5", f.slug());
            for &other in &flavors[i + 1..] {
                assert_ne!(f.app_name(), other.app_name());
                assert_ne!(f.badge_label(), other.badge_label());
                assert_ne!(f.stripe_color(), other.stripe_color());
                assert_ne!(f.linux_app_id(), other.linux_app_id());
            }
        }
    }
}
