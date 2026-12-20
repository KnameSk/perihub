//! Carries the app data of PeriHub over to MonoHub once.
//!
//! Tauri names the local data folder after the bundle identifier in `tauri.conf.json`, and the
//! identifier changed from `io.github.hexdump.perihub` to `com.namesk.monohub`. The web view keeps
//! its localStorage there (theme, language, profile names, save test history, unfinished save
//! tests, and more), so MonoHub copies the old folder the first time it starts, before any window
//! is created. The old folder is left untouched: PeriHub can still be installed next to it.

use std::fs;
use std::path::Path;

/// The old and new bundle identifiers, as in `tauri.conf.json` and `logfile.rs`.
pub const OLD_IDENTIFIER: &str = "io.github.hexdump.perihub";
pub const NEW_IDENTIFIER: &str = "com.namesk.monohub";

/// Copies PeriHub's web view data into MonoHub's folder before a window is created.
pub fn migrate() -> Option<String> {
    let Some(base) = dirs::data_local_dir() else {
        log::warn!("no local data folder: the PeriHub web view data cannot be migrated");
        return Some(FAILED_WARNING.to_string());
    };
    migrate_in(&base)
}

/// The part that does not need the environment, so tests can use a folder of their own.
pub fn migrate_in(base: &Path) -> Option<String> {
    let old = base.join(OLD_IDENTIFIER);
    let new = base.join(NEW_IDENTIFIER);
    if !old.is_dir() {
        return None;
    }
    if cfg!(windows) {
        if new.join("EBWebView").exists() || !old.join("EBWebView").is_dir() {
            return None;
        }
        if migrate_windows_layout(&old, &new) { None } else { Some(FAILED_WARNING.to_string()) }
    } else {
        if new.exists() {
            return None;
        }
        if migrate_unix_layout(&old, &new) { None } else { Some(FAILED_WARNING.to_string()) }
    }
}

/// Shown in the window when the old app data exists but could not be copied (PeriHub still
/// running, say). The next start tries again; the old folder is left in place.
const FAILED_WARNING: &str = "MonoHub could not copy the local web view data of PeriHub (theme, language, \
profile names and similar local settings). It will try again the next time it starts; the old data is left in place.";

/// Windows: WebView2 keeps everything its browser data holds in `EBWebView`, next to the `logs`
/// folder the new app may already have created. Copy that folder as one piece, so a failed copy
/// leaves nothing half-written behind.
pub fn migrate_windows_layout(old: &Path, new: &Path) -> bool {
    let from = old.join("EBWebView");
    let to = new.join("EBWebView");
    if to.exists() || !from.is_dir() {
        return false;
    }
    let tmp = new.join(format!("EBWebView.migrating-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    if let Err(e) = copy_tree(&from, &tmp) {
        log::warn!("cannot copy the PeriHub web view data: {e}");
        let _ = fs::remove_dir_all(&tmp);
        return false;
    }
    if let Err(e) = fs::create_dir_all(new).and_then(|()| fs::rename(&tmp, &to)) {
        log::warn!("cannot move the copied PeriHub web view data into place: {e}");
        let _ = fs::remove_dir_all(&tmp);
        return false;
    }
    // Not silent: the migration is logged, like the settings copy in perihub-core.
    log::info!("copied the PeriHub web view data into MonoHub's folder (the old folder stays)");
    true
}

/// Linux and macOS: the whole old identifier folder is the web view's data folder.
pub fn migrate_unix_layout(old: &Path, new: &Path) -> bool {
    if new.exists() {
        return false;
    }
    let tmp = new.with_file_name(format!("{NEW_IDENTIFIER}.migrating-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    if let Err(e) = copy_tree(old, &tmp) {
        log::warn!("cannot copy the PeriHub web view data: {e}");
        let _ = fs::remove_dir_all(&tmp);
        return false;
    }
    if let Err(e) = fs::rename(&tmp, new) {
        log::warn!("cannot move the copied PeriHub web view data into place: {e}");
        let _ = fs::remove_dir_all(&tmp);
        return false;
    }
    log::info!("copied the PeriHub web view data into MonoHub's folder (the old folder stays)");
    true
}

/// Copies a folder with its contents, file by file. A file that cannot be read (a web view that
/// is still running, say) fails the whole copy; the caller then removes the partial copy.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("monohub-migration-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn the_web_view_data_is_copied_from_the_old_identifier_folder() {
        let base = root("data");
        let old = base.join(OLD_IDENTIFIER);
        let new = base.join(NEW_IDENTIFIER);
        // Windows copies only EBWebView; Linux and macOS copy the whole identifier folder.
        let browser = if cfg!(windows) { old.join("EBWebView") } else { old.clone() };
        let new_browser = if cfg!(windows) { new.join("EBWebView") } else { new.clone() };
        fs::create_dir_all(browser.join("Default/Local Storage/leveldb")).unwrap();
        fs::write(browser.join("Default/Local Storage/leveldb/000003.log"), b"theme=dark").unwrap();
        fs::write(old.join("top-level"), b"x").unwrap();

        assert!(migrate_in(&base).is_none());

        assert_eq!(fs::read(new_browser.join("Default/Local Storage/leveldb/000003.log")).unwrap(), b"theme=dark");
        if !cfg!(windows) {
            assert_eq!(fs::read(new.join("top-level")).unwrap(), b"x");
        }
        // The old folder stays as it was.
        assert_eq!(fs::read(old.join("top-level")).unwrap(), b"x");

        // A second start, after MonoHub saved its own data, changes nothing.
        fs::write(new_browser.join("top-level"), b"new").unwrap();
        assert!(migrate_in(&base).is_none());
        assert_eq!(fs::read(new_browser.join("top-level")).unwrap(), b"new");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn windows_webview_data_is_copied_next_to_the_new_log_folder() {
        let base = root("windows");
        let old = base.join(OLD_IDENTIFIER);
        let new = base.join(NEW_IDENTIFIER);
        fs::create_dir_all(old.join("EBWebView/Default/Local Storage/leveldb")).unwrap();
        fs::write(old.join("EBWebView/Default/Local Storage/leveldb/000003.log"), b"theme=dark").unwrap();
        fs::create_dir_all(new.join("logs")).unwrap();
        fs::write(new.join("logs/perihub.log"), b"log").unwrap();

        assert!(migrate_windows_layout(&old, &new));
        assert_eq!(fs::read(new.join("EBWebView/Default/Local Storage/leveldb/000003.log")).unwrap(), b"theme=dark");
        // The log folder the new app already made is left alone, and the old folder stays.
        assert_eq!(fs::read(new.join("logs/perihub.log")).unwrap(), b"log");
        assert!(old.join("EBWebView").is_dir());
        // A second run does not overwrite MonoHub's own web view data.
        fs::write(new.join("EBWebView/Default/Local Storage/leveldb/000003.log"), b"new").unwrap();
        assert!(!migrate_windows_layout(&old, &new));
        assert_eq!(fs::read(new.join("EBWebView/Default/Local Storage/leveldb/000003.log")).unwrap(), b"new");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn without_an_old_folder_nothing_is_created() {
        let base = root("none");
        assert!(migrate_in(&base).is_none());
        assert!(!base.join(NEW_IDENTIFIER).exists());
        fs::remove_dir_all(base).unwrap();
    }
}
