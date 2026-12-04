//! Shared "last used" directory for every Save-As dialog.
//!
//! The webview relied on the native dialog remembering the last folder. GPUI's
//! `prompt_for_new_path` takes an explicit starting directory, so without this
//! every export opened wherever the process happened to be launched from.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static LAST_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<PathBuf>> {
    LAST_DIR.get_or_init(|| Mutex::new(None))
}

/// The folder a Save-As dialog should open in: the last folder the user
/// exported to, or the home directory on first use.
pub fn last_dir() -> PathBuf {
    if let Some(dir) = slot().lock().ok().and_then(|guard| guard.clone()) {
        return dir;
    }
    home().unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

/// Remember the folder a file was saved into so the next dialog opens there.
pub fn remember(path: &Path) {
    let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return;
    };
    if let Ok(mut guard) = slot().lock() {
        *guard = Some(parent.to_path_buf());
    }
}

fn home() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let key = "USERPROFILE";
    #[cfg(not(target_os = "windows"))]
    let key = "HOME";

    let home = std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())?;
    let downloads = home.join("Downloads");
    Some(if downloads.is_dir() { downloads } else { home })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_export_folder_is_remembered() {
        let before = last_dir();
        remember(Path::new("/tmp/postlite-export/report.json"));
        assert_eq!(last_dir(), PathBuf::from("/tmp/postlite-export"));

        remember(&before.join("restore"));
        assert_eq!(last_dir(), before);
    }

    #[test]
    fn a_bare_file_name_does_not_clear_the_remembered_folder() {
        remember(Path::new("/tmp/postlite-export/report.json"));
        remember(Path::new("report.json"));
        assert_eq!(last_dir(), PathBuf::from("/tmp/postlite-export"));
    }
}
