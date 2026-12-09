use std::path::PathBuf;

use crate::hash::{self, ChecksumResult};

#[tauri::command]
pub async fn calculate_all_checksums(path: PathBuf) -> Result<Vec<ChecksumResult>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        hash::file_checksums(&path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Checksum task failed: {e}"))?
}
