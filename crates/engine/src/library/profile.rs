//! A library belongs to one edition across application updates.
//! Native front ends select the profile once, before creating sessions. Browser stores
//! have their own storage boundary and never acquire a native library lock.

use super::{EngineError, OpenedFolder, Result};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(super) const FILE: &str = "lightcraft-library.json";
const SCHEMA: u32 = 1;
static CURRENT: OnceLock<Profile> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    schema: u32,
    edition: String,
}

/// Use short, stable identifiers in the file and in directory components. Never derive
/// ownership from a translated product title, the build number, or a filename extension.
fn identifier(value: &str) -> bool {
    (1..=48).contains(&value.len())
        && value.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Select the same library namespace in the desktop, CLI and automation hosts.
pub fn select(edition: &str) -> std::result::Result<(), String> {
    if !identifier(edition) {
        return Err("Invalid library edition. Use 1–48 letters a-z, digits, hyphens or underscores, starting with a letter or digit.".into());
    }
    let profile = Profile { schema: SCHEMA, edition: edition.into() };
    if CURRENT.get_or_init(|| profile.clone()) != &profile {
        return Err("The library edition cannot change during a session.".into());
    }
    Ok(())
}

/// The immutable edition identifier, for the window title and automation.
pub fn current() -> Option<&'static str> {
    CURRENT.get().map(|p| p.edition.as_str())
}

/// Keep recent and last-opened libraries separate per edition, including under a shared settings override.
pub fn settings_dir(base: &Path) -> PathBuf {
    CURRENT.get().map_or_else(|| base.to_owned(), |p| base.join("editions").join(format!("edition-{}", p.edition)))
}

pub(super) fn default_folder(base: &Path) -> Option<PathBuf> {
    CURRENT.get().map(|p| base.join("LightCraft IR Libraries").join(format!("edition-{}", p.edition)))
}

fn invalid(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("Cannot verify the LightCraft library owner ({reason}). Choose another library."))
}

/// `false` means a new library can be created. Neither this preflight nor the check in
/// the library chooser may create a file in a foreign or unrecognized library.
fn inspect(dir: &Path, expected: Option<&Profile>) -> Result<bool> {
    let path = dir.join(FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if !m.is_file() => return Err(invalid("invalid owner file")),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if expected.is_some() {
                for name in [lightcraft_catalog::journal::SNAPSHOT, lightcraft_catalog::journal::LOG, "prefs.json", "view.json", "presets.json"] {
                    match std::fs::symlink_metadata(dir.join(name)) {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(invalid(e)),
                        Ok(_) => {
                            return Err(invalid("untagged library, open it in its original edition or create a new library in a different folder"));
                        }
                    }
                }
            }
            return Ok(false);
        }
        Err(e) => return Err(invalid(e)),
    }
    let bytes = lightcraft_catalog::safe_file::read_regular(path, 1024).map_err(invalid)?;
    let owner: Profile = serde_json::from_slice(&bytes).map_err(invalid)?;
    if owner.schema != SCHEMA || !identifier(&owner.edition) {
        return Err(invalid("unknown library profile or format"));
    }
    if expected != Some(&owner) {
        let current = expected.map_or("original LightCraft", |p| p.edition.as_str());
        return Err(EngineError::Other(format!(
            "This library belongs to {}. Current edition: {current}. Open it in its own edition or choose another folder.",
            owner.edition
        )));
    }
    Ok(true)
}

pub(super) fn check(dir: &Path) -> Result<()> {
    inspect(dir, CURRENT.get()).map(|_| ())
}

/// An external copy cannot enforce ownership itself. Check an explicitly supplied launch
/// path without tagging an original library or taking a lock on behalf of the child.
pub fn check_original(path: &Path) -> Result<()> {
    inspect(&super::resolve_dir(path)?, None).map(|_| ())
}

/// Check again after taking the catalog lock. Use a no-replace publish so a
/// competing creator cannot overwrite an existing owner's declaration.
pub(super) fn bind(dir: &Path, folder: &OpenedFolder) -> Result<()> {
    let Some(profile) = CURRENT.get() else { return Ok(()) };
    folder.check().map_err(invalid)?;
    if !inspect(dir, Some(profile))? {
        let bytes = serde_json::to_vec_pretty(profile).map_err(invalid)?;
        folder.check().map_err(invalid)?;
        lightcraft_catalog::safe_file::write_new(&dir.join(FILE), &bytes).map_err(invalid)?;
        folder.check().map_err(invalid)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(edition: &str) -> Profile {
        Profile { schema: SCHEMA, edition: edition.into() }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lightcraft-profile-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn identifier_accepts_stable_slugs_and_rejects_unsafe_names() {
        for ok in ["mono", "bwir-color", "super-blue", "ir", "original", "uv_1"] {
            assert!(identifier(ok), "expected valid identifier: {ok}");
        }
        let too_long = "a".repeat(49);
        for bad in ["", "Mono", "../mono", "-mono", "_mono", "mono/ir", "mono ir", too_long.as_str()] {
            assert!(!identifier(bad), "expected invalid identifier: {bad}");
        }
    }

    #[test]
    fn inspect_enforces_edition_ownership_across_series_moves_and_legacy_folders() {
        let root = temp_dir("inspect");
        let series_a = root.join("series-a");
        let series_a_moved = root.join("series-a-moved");
        let series_b = root.join("series-b");
        let legacy = root.join("legacy");
        let broken = root.join("broken");
        let extra = root.join("extra-field");
        let future = root.join("future-schema");
        for dir in [&series_a, &series_b, &legacy, &broken, &extra, &future] {
            std::fs::create_dir_all(dir).unwrap();
        }

        let mono = profile("mono");
        let irchrome = profile("irchrome");

        // Empty folders can be initialized without writing anything during inspect.
        assert!(!inspect(&series_a, Some(&mono)).unwrap());
        assert!(!series_a.join(FILE).exists());

        // Matching edition opens multiple series folders and survives folder moves.
        let mono_bytes = serde_json::to_vec_pretty(&mono).unwrap();
        std::fs::write(series_a.join(FILE), &mono_bytes).unwrap();
        std::fs::write(series_b.join(FILE), &mono_bytes).unwrap();
        assert!(inspect(&series_a, Some(&mono)).unwrap());
        assert!(inspect(&series_b, Some(&mono)).unwrap());
        std::fs::rename(&series_a, &series_a_moved).unwrap();
        assert!(inspect(&series_a_moved, Some(&mono)).unwrap());

        // Foreign edition is refused with the owner edition named and no file changes.
        let err = inspect(&series_a_moved, Some(&irchrome)).unwrap_err().to_string();
        assert!(err.contains("mono") && err.contains("irchrome"), "{err}");
        assert_eq!(std::fs::read(series_a_moved.join(FILE)).unwrap(), mono_bytes);

        // Original LightCraft refuses edition-tagged libraries, allows untagged ones.
        let orig_err = check_original(&series_a_moved).unwrap_err().to_string();
        assert!(orig_err.contains("mono") && orig_err.contains("original LightCraft"), "{orig_err}");

        let snap = legacy.join(lightcraft_catalog::journal::SNAPSHOT);
        std::fs::write(&snap, b"legacy catalog").unwrap();
        check_original(&legacy).unwrap();
        let legacy_err = inspect(&legacy, Some(&mono)).unwrap_err().to_string();
        assert!(legacy_err.contains("untagged library"), "{legacy_err}");
        assert!(!legacy.join(FILE).exists());
        assert_eq!(std::fs::read(&snap).unwrap(), b"legacy catalog");

        // Corrupt JSON, stale extra fields (e.g. capture_group), and newer schemas are refused untouched.
        for (dir, raw) in
            [(&broken, "{"), (&extra, r#"{"schema":1,"edition":"mono","capture_group":"720nm"}"#), (&future, r#"{"schema":999,"edition":"mono"}"#)]
        {
            std::fs::write(dir.join(FILE), raw).unwrap();
            let err = inspect(dir, Some(&mono)).unwrap_err().to_string();
            assert!(err.contains("Cannot verify"), "{raw}: {err}");
            assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), raw);
        }

        std::fs::remove_dir_all(root).unwrap();
    }
}
