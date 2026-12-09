use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rayon::prelude::*;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PathStat {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub file_count: u64,
}

#[tauri::command]
pub async fn stat_paths(paths: Vec<PathBuf>) -> Vec<PathStat> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                let is_dir = p.is_dir();
                let (size, file_count) = compute_path_size_and_count(&p);
                PathStat {
                    path: p,
                    name,
                    is_dir,
                    size,
                    file_count,
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

pub(crate) fn compute_path_size_and_count(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    if meta.is_file() {
        return (meta.len(), 1);
    }
    if !meta.is_dir() {
        return (0, 0);
    }

    compute_dir_parallel(path)
}

fn compute_dir_parallel(dir: &Path) -> (u64, u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };
    let children: Vec<_> = entries.flatten().collect();
    if children.is_empty() {
        return (0, 0);
    }

    children
        .into_par_iter()
        .map(|entry| {
            let Ok(meta) = entry.metadata() else {
                return (0, 0);
            };
            if meta.is_dir() {
                compute_dir_parallel(&entry.path())
            } else if meta.is_file() {
                (meta.len(), 1)
            } else {
                (0, 0)
            }
        })
        .reduce(
            || (0, 0),
            |a, b| (a.0.saturating_add(b.0), a.1.saturating_add(b.1)),
        )
}

#[tauri::command]
pub async fn reveal_in_explorer(path: PathBuf) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || reveal_in_explorer_sync(&path))
        .await
        .map_err(|e| format!("Failed to reveal path: {e}"))?
}

fn reveal_in_explorer_sync(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if path.is_file() {
            Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn()
                .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        } else {
            let target = if path.exists() {
                path
            } else {
                path.parent().unwrap_or(path)
            };
            Command::new("explorer")
                .arg(target)
                .spawn()
                .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(path);
        } else {
            cmd.arg(path);
        }
        cmd.spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
        return Ok(());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
        Ok(())
    }
}
