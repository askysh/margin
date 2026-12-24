//! The one way to the Trash (DECISIONS.md D10).
//!
//! A debug build with `MARGIN_HOME` set is a sandbox: a test, the e2e pass or the developer
//! CLI. There the files go to `$MARGIN_HOME/trash`, so that no test fills the Trash of the
//! person who owns the computer. A unit test with no sandbox gets an error.

use std::path::{Path, PathBuf};

/// Files that the user deletes.
pub fn put(items: &[PathBuf]) -> Result<(), String> {
    match sandbox()? {
        Some(dir) => items.iter().try_for_each(|item| stand_in(&dir, item)),
        None => trash::delete_all(items).map_err(|e| e.to_string()),
    }
}

fn sandbox() -> Result<Option<PathBuf>, String> {
    let home = std::env::var_os("MARGIN_HOME").filter(|_| cfg!(debug_assertions));
    if home.is_none() && cfg!(test) {
        return Err("a test needs MARGIN_HOME, because it must not use the real Trash".into());
    }
    Ok(home.map(|home| PathBuf::from(home).join("trash")))
}

fn stand_in(dir: &Path, item: &Path) -> Result<(), String> {
    let name = item.file_name().ok_or("no file name")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut to = dir.join(name);
    for n in 2.. {
        if !to.exists() {
            break;
        }
        to = dir.join(format!("{n} {}", name.to_string_lossy()));
    }
    std::fs::rename(item, to).map_err(|e| e.to_string())
}
