//! Code folders the user chose in a dialog, remembered in `<app data>/code-folders.json`. Only a
//! remembered folder is indexed (by the app or xdiagram-mcp), and files are only ever opened inside
//! one, so a profile edited by hand cannot point the indexer anywhere else.

use std::path::{Component, Path, PathBuf};

use crate::error::AppError;
use crate::fsutil::atomic_write;

const FILE: &str = "code-folders.json";
/// How many folders are remembered (the most recent ones).
const REMEMBERED: usize = 100;

fn read(data_dir: &Path) -> Vec<PathBuf> {
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok()).unwrap_or_default()
}

/// Remembers a folder the user chose; returns its canonical path.
pub fn allow(data_dir: &Path, folder: &Path) -> Result<PathBuf, AppError> {
    let folder = folder.canonicalize()?;
    if !folder.is_dir() {
        return Err(AppError::Invalid(format!("{} is not a folder", folder.display())));
    }
    let mut list = read(data_dir);
    list.retain(|p| p != &folder);
    list.push(folder.clone());
    if list.len() > REMEMBERED {
        list.drain(..list.len() - REMEMBERED);
    }
    std::fs::create_dir_all(data_dir)?;
    atomic_write(&data_dir.join(FILE), &serde_json::to_vec_pretty(&list).map_err(|e| AppError::Invalid(e.to_string()))?)?;
    Ok(folder)
}

/// The canonical folder, if the user chose it in the app.
pub fn allowed(data_dir: &Path, folder: &str) -> Result<PathBuf, AppError> {
    if folder.trim().is_empty() {
        return Err(AppError::Invalid("No code folder is linked to this connection".into()));
    }
    let canonical = Path::new(folder).canonicalize().map_err(|e| AppError::Invalid(format!("The code folder {folder} cannot be opened: {e}")))?;
    if read(data_dir).contains(&canonical) {
        Ok(canonical)
    } else {
        Err(AppError::Invalid(format!("Choose the code folder {folder} again in the connection's settings: xdiagram only reads folders chosen there")))
    }
}

/// A file inside `root`, from a path relative to it: no `..`, no absolute path, and no link
/// leading out of the folder.
pub fn inside(root: &Path, rel: &str) -> Result<PathBuf, AppError> {
    let rel_path = Path::new(rel);
    if rel.is_empty() || rel_path.is_absolute() || rel_path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(AppError::Invalid(format!("{rel} is not a path inside the code folder")));
    }
    let full = root.join(rel_path).canonicalize()?;
    if !full.starts_with(root) {
        return Err(AppError::Invalid(format!("{rel} leads out of the code folder")));
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_chosen_folders_and_files_inside_them() {
        let base = std::env::temp_dir().join(format!("xdiagram-folders-{}", std::process::id()));
        let data = base.join("data");
        let code = base.join("code");
        std::fs::create_dir_all(code.join("src")).unwrap();
        std::fs::write(code.join("src/a.ts"), "").unwrap();
        std::fs::write(base.join("secret.txt"), "").unwrap();

        assert!(allowed(&data, code.to_str().unwrap()).is_err(), "not chosen yet");
        let root = allow(&data, &code).unwrap();
        assert_eq!(allowed(&data, code.to_str().unwrap()).unwrap(), root);
        assert!(allowed(&data, "").is_err());

        assert!(inside(&root, "src/a.ts").is_ok());
        for bad in ["../secret.txt", "/etc/passwd", "src/../../secret.txt", ""] {
            assert!(inside(&root, bad).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.txt"), code.join("link.txt")).unwrap();
            assert!(inside(&root, "link.txt").is_err(), "a link out of the folder");
        }
        let _ = std::fs::remove_dir_all(base);
    }
}
