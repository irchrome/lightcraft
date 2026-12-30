//! Shared compile-time edition resolver for LightCraft IR build scripts
//! (`crates/engine/build.rs`, `crates/ui-egui/build.rs`, `apps/lightcraft/build.rs`).
//!
//! Resolves strictly from `LIGHTCRAFT_EDITION` (compile-time override) or root `edition.toml`.
//! Never reads `LIGHTCRAFT_IR_FLAVOR` at compile time so runtime/test flavor variables cannot
//! accidentally lock a build.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
pub struct EditionMeta {
    pub slug: &'static str,
    pub update_id: &'static str,
    pub product_name: &'static str,
    pub exe_name: &'static str,
    pub linux_app_id: &'static str,
}

const EDITIONS: &[EditionMeta] = &[
    EditionMeta {
        slug: "ir",
        update_id: "lightcraft-ir",
        product_name: "LightCraft IR",
        exe_name: "LightCraft-IR.exe",
        linux_app_id: "art.irchrome.lightcraft-ir",
    },
    EditionMeta {
        slug: "mono",
        update_id: "lightcraft-mono",
        product_name: "LightCraft Mono",
        exe_name: "LightCraft-Mono.exe",
        linux_app_id: "art.irchrome.lightcraft-mono",
    },
    EditionMeta {
        slug: "bwir-color",
        update_id: "lightcraft-bwir-color",
        product_name: "LightCraft BWIR + False Color",
        exe_name: "LightCraft-BWIR-FalseColor.exe",
        linux_app_id: "art.irchrome.lightcraft-bwir-color",
    },
    EditionMeta {
        slug: "irchrome",
        update_id: "lightcraft-irchrome",
        product_name: "LightCraft IRChrome",
        exe_name: "LightCraft-IRChrome.exe",
        linux_app_id: "art.irchrome.lightcraft-irchrome",
    },
    EditionMeta {
        slug: "super-blue",
        update_id: "lightcraft-superblue",
        product_name: "LightCraft SuperBlue",
        exe_name: "LightCraft-SuperBlue.exe",
        linux_app_id: "art.irchrome.lightcraft-superblue",
    },
    EditionMeta {
        slug: "uv",
        update_id: "lightcraft-uv",
        product_name: "LightCraft UV",
        exe_name: "LightCraft-UV.exe",
        linux_app_id: "art.irchrome.lightcraft-uv",
    },
    EditionMeta {
        slug: "alpha",
        update_id: "lightcraft-ir-alpha",
        product_name: "LightCraft IR 0.24 Alpha",
        exe_name: "LightCraft-IR-Alpha.exe",
        linux_app_id: "art.irchrome.lightcraft-ir-alpha",
    },
];

fn normalize_slug(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ir" | "master" => Some("ir"),
        "mono" | "monochrome" | "ir-mono" => Some("mono"),
        "bwir-color" | "bwir" | "false-color" => Some("bwir-color"),
        "irchrome" | "ir-chrome" | "aerochrome" | "chrome" => Some("irchrome"),
        "super-blue" | "superblue" | "super_blue" | "ir-blue" | "sb" => Some("super-blue"),
        "uv" | "ultraviolet" => Some("uv"),
        "alpha" | "0.24-alpha" | "lightcraft-ir-alpha" => Some("alpha"),
        _ => None,
    }
}

fn parse_edition_toml(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        let Some((key, val)) = line.split_once('=') else { continue };
        if key.trim() == "edition" {
            let trimmed = val.trim();
            if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                return Ok(inner.to_string());
            }
            return Err(format!("{}: `edition` must be a quoted string, got `{trimmed}`", path.display()));
        }
    }
    Err(format!("{}: missing `edition = \"...\"` entry", path.display()))
}

fn repo_root() -> PathBuf {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    PathBuf::from(manifest_dir).join("../..")
}

/// Resolve edition metadata, register Cargo rerun triggers, and emit `LIGHTCRAFT_*` compile-time envs.
pub fn emit() -> EditionMeta {
    let root = repo_root();
    let edition_path = root.join("edition.toml");
    let resolver_path = root.join("tools/edition_build.rs");
    println!("cargo:rerun-if-changed={}", edition_path.display());
    println!("cargo:rerun-if-changed={}", resolver_path.display());
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_EDITION");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_LOCK_EDITION");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_IR_VERSION");

    let raw = match std::env::var("LIGHTCRAFT_EDITION") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => match parse_edition_toml(&edition_path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("edition_build: {e}");
                std::process::exit(1);
            }
        },
    };
    let Some(slug) = normalize_slug(&raw) else {
        eprintln!("edition_build: unsupported edition `{raw}` (expected ir, mono, bwir-color, irchrome, super-blue, uv, or alpha)");
        std::process::exit(1);
    };
    let Some(meta) = EDITIONS.iter().copied().find(|e| e.slug == slug) else {
        eprintln!("edition_build: internal metadata missing for `{slug}`");
        std::process::exit(1);
    };
    let explicit_lock = matches!(std::env::var("LIGHTCRAFT_LOCK_EDITION").as_deref(), Ok("1" | "true" | "yes"));
    let locked = meta.slug != "ir" || explicit_lock;

    println!("cargo:rustc-env=LIGHTCRAFT_COMPILED_EDITION={}", meta.slug);
    println!("cargo:rustc-env=LIGHTCRAFT_EDITION_LOCKED={}", if locked { "1" } else { "0" });
    println!("cargo:rustc-env=LIGHTCRAFT_EDITION_UPDATE_ID={}", meta.update_id);
    println!("cargo:rustc-env=LIGHTCRAFT_EDITION_PRODUCT_NAME={}", meta.product_name);
    println!("cargo:rustc-env=LIGHTCRAFT_EDITION_EXE_NAME={}", meta.exe_name);
    println!("cargo:rustc-env=LIGHTCRAFT_EDITION_LINUX_APP_ID={}", meta.linux_app_id);
    meta
}
