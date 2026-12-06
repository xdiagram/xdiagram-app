//! The source files of a linked folder: `.gitignore` honoured, dependencies and build output
//! skipped, only the languages the indexer reads.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ignore::WalkBuilder;

use super::text::Lang;
use crate::error::AppError;

/// Folders never read, ignored or not.
const SKIP_DIRS: [&str; 15] = ["node_modules", "vendor", "dist", "build", "target", "bin", "obj", "out", "coverage", "__pycache__", "venv", ".venv", "bower_components", "site-packages", "packages"];

/// Files larger than this are generated or data, not code someone wrote.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// A folder with more source files than this is read only up to here.
pub const MAX_FILES: usize = 50_000;

pub struct SourceFile {
    /// Relative to the folder, `/`-separated.
    pub rel: String,
    pub abs: PathBuf,
    pub lang: Lang,
    pub size: u64,
    /// Nanoseconds since the epoch.
    pub mtime: u64,
}

/// The folder's source files, sorted by path, and whether there were more than [`MAX_FILES`].
pub fn walk(root: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Result<(Vec<SourceFile>, bool), AppError> {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(true).git_ignore(true).git_exclude(true).git_global(false).require_git(false).parents(false).follow_links(false);
    builder.filter_entry(|e| !(e.file_type().is_some_and(|t| t.is_dir()) && e.depth() > 0 && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())));
    let mut files = Vec::new();
    let mut truncated = false;
    for entry in builder.build() {
        if stop() {
            return Err(AppError::Cancelled);
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else { continue };
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let Some(lang) = Lang::of(&rel) else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        if files.len() >= MAX_FILES {
            truncated = true;
            break;
        }
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        files.push(SourceFile { rel, abs: entry.path().to_path_buf(), lang, size: meta.len(), mtime });
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((files, truncated))
}

/// A file's text, or None for a binary or unreadable one. Windows line ends (`\r\n`) become `\n`,
/// so the adapters, which look for `\n` (a blank line is `\n\n`), read CRLF files like the others;
/// lines and columns stay where they were.
pub fn read(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    Some(if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text })
}
