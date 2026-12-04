//! The index of a linked folder, kept between runs in `<app data>/code-index/`: a file whose size
//! and modification time did not change is not read again. The app and xdiagram-mcp share it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::adapters::RawModel;
use super::CodeUsage;
use crate::drafts::fnv1a64;
use crate::fsutil::atomic_write;

/// Bumped when what is found in a file changes, so older caches are read again.
pub const VERSION: u32 = 3;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    pub version: u32,
    pub root: String,
    /// The schema's and the models' fingerprint the usages were found with.
    pub fingerprint: u64,
    pub files: HashMap<String, Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub size: u64,
    pub mtime: u64,
    pub models: Vec<RawModel>,
    pub usages: Vec<CodeUsage>,
}

/// The cache file of a database (its key) and a folder.
pub fn path(dir: &Path, key: &str, root: &str) -> PathBuf {
    dir.join(format!("{:016x}.json", fnv1a64(&format!("{key}\n{root}"))))
}

impl Cache {
    /// The cache for `root`, or an empty one (missing, unreadable, older format, other folder).
    pub fn load(path: &Path, root: &str) -> Cache {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Cache>(&b).ok())
            .filter(|c| c.version == VERSION && c.root == root)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        atomic_write(path, &serde_json::to_vec(self)?)
    }
}
