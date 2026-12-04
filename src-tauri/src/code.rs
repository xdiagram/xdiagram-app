//! Linked code folders: choosing one, indexing it against the open database's tables, and
//! opening a file of it at a line in the user's editor. The folder comes from the saved profile
//! and must be one the user chose in the dialog (`code::folders`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use xdiagram_core::code::lookup::{SchemaNames, TableNames};
use xdiagram_core::code::{CodeIndex, flows, folders, index_names};
use xdiagram_core::profiles::{ConnectionProfile, database_key, load_profiles};

use crate::error::AppError;
use crate::ops::{self, Interrupt};

fn data_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    app.path().app_data_dir().map_err(|e| AppError::Invalid(format!("No app data folder: {e}")))
}

/// The saved profile and its linked folder (canonical), if the user chose that folder here.
fn linked(app: &AppHandle, profile_id: &str) -> Result<(ConnectionProfile, PathBuf, PathBuf), AppError> {
    let data = data_dir(app)?;
    let profile = load_profiles(&data)?
        .into_iter()
        .find(|p| p.id == profile_id)
        .ok_or_else(|| AppError::Invalid("Save the connection first: the code folder is part of it".into()))?;
    let root = folders::allowed(&data, &profile.code_path)?;
    Ok((profile, root, data))
}

/// Chooses a code folder in the native dialog; it becomes one xdiagram may read.
#[tauri::command]
pub async fn pick_code_folder(app: AppHandle) -> Result<Option<String>, AppError> {
    let dialog = app.clone();
    let picked = tokio::task::spawn_blocking(move || dialog.dialog().file().set_title("Code folder for this database").blocking_pick_folder())
        .await
        .map_err(|e| AppError::Invalid(e.to_string()))?;
    let Some(picked) = picked else { return Ok(None) };
    let path = picked.into_path().map_err(|e| AppError::Invalid(e.to_string()))?;
    Ok(Some(folders::allow(&data_dir(&app)?, &path)?.to_string_lossy().into_owned()))
}

/// Indexes the profile's code folder against `tables`; cancellable with `op_id`.
#[tauri::command]
pub async fn index_code(app: AppHandle, profile_id: String, tables: Vec<TableNames>, op_id: Option<String>) -> Result<CodeIndex, AppError> {
    let (profile, root, data) = linked(&app, &profile_id)?;
    let key = database_key(&profile);
    ops::cancellable(op_id, async move {
        let stop = Arc::new(AtomicBool::new(false));
        ops::register(Interrupt::Flag(stop.clone()));
        tokio::task::spawn_blocking(move || {
            let cache = data.join("code-index");
            index_names(&root, SchemaNames::from_tables(&tables), Some(&cache), &key, &|| stop.load(Ordering::Relaxed))
        })
        .await
        .map_err(|e| AppError::Invalid(e.to_string()))?
    })
    .await
}

/// Percent-encodes a path for an editor URL (`/` and `:` kept, backslashes made `/`).
fn url_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/:-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.starts_with('/') { out } else { format!("/{out}") }
}

/// Opens a file of the profile's code folder: at the line in VS Code or a JetBrains IDE, or with
/// the system's default app.
/// The action flows saved in the linked folder's `docs/flows/`.
#[tauri::command]
pub async fn list_flows(app: AppHandle, profile_id: String) -> Result<Vec<flows::FlowInfo>, AppError> {
    let (_, root, _) = linked(&app, &profile_id)?;
    tokio::task::spawn_blocking(move || flows::list(&root)).await.map_err(|e| AppError::Invalid(e.to_string()))?
}

#[tauri::command]
pub async fn read_flow(app: AppHandle, profile_id: String, name: String) -> Result<flows::Flow, AppError> {
    let (_, root, _) = linked(&app, &profile_id)?;
    tokio::task::spawn_blocking(move || flows::read(&root, &name)).await.map_err(|e| AppError::Invalid(e.to_string()))?
}

#[tauri::command]
pub async fn open_code(app: AppHandle, profile_id: String, file: String, line: u32, col: u32, editor: String) -> Result<(), AppError> {
    let (_, root, _) = linked(&app, &profile_id)?;
    let full = folders::inside(&root, &file)?;
    let opener = app.opener();
    let result = match editor.as_str() {
        "vscode" => opener.open_url(format!("vscode://file{}:{line}:{col}", url_path(&full)), None::<&str>),
        "jetbrains" => opener.open_url(format!("idea://open?file={}&line={line}", url_path(&full)), None::<&str>),
        _ => opener.open_path(full.to_string_lossy(), None::<&str>),
    };
    result.map_err(|e| AppError::Invalid(format!("Could not open {file}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::url_path;
    use std::path::Path;

    #[test]
    fn editor_urls() {
        assert_eq!(url_path(Path::new("/home/me/my app/src/a#1.ts")), "/home/me/my%20app/src/a%231.ts");
        assert_eq!(url_path(Path::new("C:\\code\\x.cs")), "/C:/code/x.cs");
    }
}
