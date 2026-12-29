//! One desktop per user, across installed versions, portable copies and IR flavors.
//! A catalog lock still protects a library from older programs and command-line writers.

use lightcraft_ui_egui::i18n::tr;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

/// Keep the same empty file between starts. Unlinking it could let two owners lock different files.
/// Ownership belongs to the open handle, so a crash requires no stale PID check or manual cleanup.
pub(crate) struct Desktop(File);

impl Drop for Desktop {
    fn drop(&mut self) {
        // Release even if a forked helper still has a copy of the descriptor.
        let _ = self.0.unlock();
    }
}

fn acquire(path: &Path) -> Result<Desktop, TryLockError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err(TryLockError::Error(io::Error::other("expected a regular desktop lock file"))),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(TryLockError::Error(e)),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(3); // FILE_SHARE_READ | FILE_SHARE_WRITE, no deletion while in use
    }
    let file = options.open(path).map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(Desktop(file))
}

pub(crate) fn refuse(message: &str, code: i32) -> ! {
    eprintln!("LightCraft: {message}");
    if std::env::var_os("LIGHTCRAFT_NO_PREFS").is_none() {
        // rfd cannot run a macOS modal before the AppKit event loop. Pass the text as data.
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv", "-e", "display alert \"LightCraft\" message (item 1 of argv)", "-e", "end run", "--", message])
            .status();
        #[cfg(not(target_os = "macos"))]
        if cfg!(windows) || ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
            let _ = rfd::MessageDialog::new()
                .set_title("LightCraft")
                .set_description(message)
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
    }
    std::process::exit(code)
}

pub(crate) fn acquire_or_exit() -> Desktop {
    // A profile, library or executable directory would give each edition a different lock.
    let result = std::env::home_dir()
        .filter(|home| home.is_absolute())
        .ok_or_else(|| TryLockError::Error(io::Error::other("no user home directory")))
        .and_then(|home| acquire(&home.join(".lightcraft-desktop.lock")));
    match result {
        Ok(desktop) => desktop,
        Err(TryLockError::WouldBlock) => {
            refuse(tr("LightCraft is already running. Your first window is still open. Close it before switching versions."), 3)
        }
        Err(TryLockError::Error(error)) => refuse(&format!("{} {error}", tr("LightCraft could not check for another running copy.")), 1),
    }
}

/// Only a deliberate shortcut to the original desktop executable, never a shell or a file association.
pub(crate) fn original_path(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    let name = if cfg!(windows) { "lightcraft.exe" } else { "lightcraft" };
    if path.is_absolute() && path.file_name().is_some_and(|leaf| leaf.eq_ignore_ascii_case(name)) {
        Ok(path)
    } else {
        Err(format!("--launch-original requires the absolute path to the original {name} executable"))
    }
}

pub(crate) fn run_original(path: &Path) -> ! {
    let desktop = acquire_or_exit();
    if let Some(library) = std::env::var_os("LIGHTCRAFT_LIBRARY").filter(|p| !p.is_empty())
        && let Err(reason) = lightcraft_engine::library::profile::check_original(Path::new(&library))
    {
        refuse(&reason.to_string(), 1);
    }
    let status = std::process::Command::new(path).status();
    drop(desktop);
    match status {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => refuse(&format!("{} {error}", tr("The original LightCraft application could not start.")), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_direct_stable_shortcut_can_start_an_external_editor() {
        let name = if cfg!(windows) { r"C:\Program Files\LightCraft\LightCraft.exe" } else { "/opt/lightcraft" };
        let args = ["--launch-original".to_string(), name.to_string()];
        assert_eq!(crate::app_command(&args, false).unwrap(), crate::AppCommand::Original(PathBuf::from(name)));
        assert!(crate::app_command(&args, true).is_err());
        assert!(original_path("lightcraft").is_err());
        assert!(original_path(&format!("{name}.cmd")).is_err());
        let forwarded = ["--".to_string(), args[0].clone(), args[1].clone()];
        for nightly in [false, true] {
            let crate::AppCommand::Start(options) = crate::app_command(&forwarded, nightly).unwrap() else { panic!("expected files") };
            assert_eq!(options.files, args);
        }
    }

    #[test]
    fn another_process_can_start_only_after_the_desktop_exits() {
        const CHILD: &str = "LIGHTCRAFT_TEST_DESKTOP_LOCK_PATH";
        if let Some(path) = std::env::var_os(CHILD) {
            match acquire(Path::new(&path)) {
                Ok(_guard) => std::process::exit(0), // no Drop, like an abrupt process exit
                Err(TryLockError::WouldBlock) => std::process::exit(3),
                Err(e) => panic!("unexpected error: {e}"),
            }
        }
        let dir = std::env::temp_dir().join(format!("lightcraft-desktop-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("desktop.lock");
        let child = || {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "desktop_lock::tests::another_process_can_start_only_after_the_desktop_exits"])
                .env(CHILD, &path)
                .status()
                .unwrap()
                .code()
        };
        let first = acquire(&path).unwrap();
        assert_eq!(child(), Some(3));
        drop(first);
        assert_eq!(child(), Some(0));
        drop(acquire(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_bad_lock_path_is_an_error_not_an_unlocked_session() {
        assert!(matches!(acquire(&std::env::temp_dir()), Err(TryLockError::Error(_))));
    }
}
