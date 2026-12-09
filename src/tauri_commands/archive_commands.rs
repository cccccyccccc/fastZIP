use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::archive::service::ArchiveInspection;
use crate::archive::test::TestReport;
use crate::archive::{
    ArchiveEntry, ArchiveService, BackendStatus, CompressionFormat, CompressionOptions,
    EntryPreview, ExtractOptions, ExtractPathPlan, OverwriteMode, resolve_excluded_paths,
    suggested_extract_output_dir,
};
use crate::encoding::FilenameEncoding;

use super::file_manager_commands::compute_path_size_and_count;
use super::{cancel_task, register_task, unregister_task};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchIntent {
    OpenArchive {
        path: PathBuf,
    },
    Extract {
        path: PathBuf,
    },
    Compress {
        sources: Vec<PathBuf>,
        format: Option<CompressionFormat>,
    },
}

pub struct AppState {
    pub service: ArchiveService,
    pub launch_intent: Mutex<Option<LaunchIntent>>,
}

impl AppState {
    fn new(launch_intent: Option<LaunchIntent>) -> Self {
        Self {
            service: ArchiveService::new(),
            launch_intent: Mutex::new(launch_intent),
        }
    }
}

pub fn init_app_state_with_intent(app: &mut tauri::App, launch_intent: Option<LaunchIntent>) {
    app.manage(AppState::new(launch_intent));
}

#[tauri::command]
pub fn take_launch_intent(state: State<'_, AppState>) -> Option<LaunchIntent> {
    state.launch_intent.lock().ok().and_then(|mut g| g.take())
}

// ── System info ─────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SystemInfo {
    pub cpu_count: usize,
    pub os: String,
    pub version: String,
    pub sfx_available: bool,
    pub amsi_available: bool,
    #[serde(default)]
    pub engine_features: Vec<String>,
}

#[tauri::command]
pub fn get_system_info(state: State<'_, AppState>) -> SystemInfo {
    let cpu_count = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    SystemInfo {
        cpu_count,
        os: std::env::consts::OS.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        sfx_available: state.service.is_sfx_available(),
        amsi_available: cfg!(target_os = "windows"),
        engine_features: vec![
            "mmap".to_string(),
            "libdeflate".to_string(),
            "zstd-mt".to_string(),
            "lzma2-mt".to_string(),
            "blake3-rayon".to_string(),
            "parallel-gzip".to_string(),
            "parallel-bzip2".to_string(),
        ],
    }
}

// ── Progress event payloads ─────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TaskProgressEvent {
    pub task_id: u64,
    pub bytes_processed: u64,
    pub total_bytes: u64,
    #[serde(with = "crate::serde_helpers::serde_duration")]
    pub elapsed: Duration,
    pub speed_mbps: f64,
    pub eta_secs: Option<f64>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TaskCompletedEvent {
    pub task_id: u64,
    pub output_path: PathBuf,
    pub files_processed: usize,
    pub directories_created: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
    #[serde(with = "crate::serde_helpers::serde_duration")]
    pub elapsed: Duration,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TaskFailedEvent {
    pub task_id: u64,
    pub error: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TaskCanceledEvent {
    pub task_id: u64,
}

// ── Inspection & Preview ────────────────────────────────────────────

#[tauri::command]
pub async fn inspect_archive(
    state: State<'_, AppState>,
    path: PathBuf,
) -> Result<ArchiveInspection, String> {
    let service = state.service.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.inspect_archive(&path).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("Inspect task failed: {e}"))?
}

#[tauri::command]
pub async fn list_archive(
    state: State<'_, AppState>,
    path: PathBuf,
    password: Option<String>,
    encoding: Option<FilenameEncoding>,
) -> Result<Vec<ArchiveEntry>, String> {
    let service = state.service.clone();
    let encoding = encoding.unwrap_or(FilenameEncoding::Utf8);
    tauri::async_runtime::spawn_blocking(move || {
        service
            .list_archive_with_password_and_encoding(&path, password.as_deref(), encoding)
            .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("List task failed: {e}"))?
}

#[tauri::command]
pub async fn test_archive(
    state: State<'_, AppState>,
    path: PathBuf,
    password: Option<String>,
) -> Result<TestReport, String> {
    let service = state.service.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service
            .test_archive_with_password(&path, password.as_deref())
            .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("Test task failed: {e}"))?
}

#[tauri::command]
pub async fn preview_archive_entry(
    state: State<'_, AppState>,
    path: PathBuf,
    entry_path: PathBuf,
    password: Option<String>,
    encoding: Option<FilenameEncoding>,
) -> Result<EntryPreview, String> {
    let service = state.service.clone();
    let encoding = encoding.unwrap_or(FilenameEncoding::Utf8);
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_entry_preview(&path, &entry_path, password.as_deref(), encoding)
            .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| format!("Preview task failed: {e}"))?
}

#[tauri::command]
pub async fn get_suggested_output_dir(
    state: State<'_, AppState>,
    path: PathBuf,
    password: Option<String>,
    encoding: Option<FilenameEncoding>,
    keep_paths: Option<bool>,
) -> Result<PathBuf, String> {
    let service = state.service.clone();
    let encoding = encoding.unwrap_or(FilenameEncoding::Utf8);
    let keep = keep_paths.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let entries = service
            .list_archive_with_password_and_encoding(&path, password.as_deref(), encoding)
            .unwrap_or_default();
        Ok(suggested_extract_output_dir(&path, &entries, keep))
    })
    .await
    .map_err(|e| format!("Failed to compute suggested output dir: {e}"))?
}

#[tauri::command]
pub fn get_backend_statuses(state: State<'_, AppState>) -> Vec<BackendStatus> {
    state.service.backend_statuses()
}

// ── Extract (background task) ───────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExtractRequest {
    pub path: PathBuf,
    pub output_dir: Option<PathBuf>,
    pub overwrite_mode: OverwriteMode,
    pub keep_paths: bool,
    pub password: Option<String>,
    pub filename_encoding: FilenameEncoding,
    pub scan_files: bool,
    #[serde(default)]
    pub selected_entries: Option<Vec<PathBuf>>,
    #[serde(default)]
    pub smart_extract: bool,
    #[serde(default)]
    pub known_total_bytes: Option<u64>,
}

#[tauri::command]
pub fn start_extract(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ExtractRequest,
    task_id: u64,
) {
    let cancel_flag = register_task(task_id);
    let service = state.service.clone();

    thread::spawn(move || {
        let started = Instant::now();

        let detected_format = crate::archive::ArchiveFormat::detect(&request.path).ok();
        let has_selection = request
            .selected_entries
            .as_ref()
            .is_some_and(|s| !s.is_empty());
        let needs_smart_dir = request
            .output_dir
            .as_ref()
            .is_none_or(|d| d.as_os_str().is_empty())
            && request.smart_extract;
        let is_fast_central_dir = matches!(
            detected_format,
            Some(crate::archive::ArchiveFormat::Zip | crate::archive::ArchiveFormat::SevenZip)
        );
        let should_prelist = has_selection
            || needs_smart_dir
            || (request.known_total_bytes.is_none() && is_fast_central_dir);

        let listed_entries = if should_prelist {
            service
                .list_archive_with_password_and_encoding(
                    &request.path,
                    request.password.as_deref(),
                    request.filename_encoding,
                )
                .ok()
        } else {
            None
        };

        let plan = match (&listed_entries, &request.selected_entries) {
            (Some(entries), Some(selected)) if !selected.is_empty() => {
                ExtractPathPlan::from_selected_entries(entries, selected)
            }
            _ => ExtractPathPlan::default(),
        };

        let resolved_output_dir = match request.output_dir {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => {
                if request.smart_extract {
                    if let Some(entries) = &listed_entries {
                        suggested_extract_output_dir(&request.path, entries, request.keep_paths)
                    } else {
                        crate::archive::default_output_dir(&request.path)
                    }
                } else {
                    crate::archive::default_output_dir(&request.path)
                }
            }
        };

        let total_bytes: u64 = listed_entries
            .as_ref()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|e| !e.is_dir && !plan.should_skip(&e.path))
                    .filter_map(|e| e.uncompressed_size)
                    .sum::<u64>()
            })
            .filter(|&sum| sum > 0)
            .or(request.known_total_bytes.filter(|&v| v > 0))
            .unwrap_or_else(|| {
                std::fs::metadata(&request.path)
                    .map(|m| m.len())
                    .unwrap_or(0)
            });

        let options = ExtractOptions {
            output_dir: resolved_output_dir.clone(),
            overwrite_mode: request.overwrite_mode,
            keep_paths: request.keep_paths,
            password: request.password,
            filename_encoding: request.filename_encoding,
            scan_files: request.scan_files,
            zstd_dict: None,
        };

        let mut bytes_processed: u64 = 0;
        let mut last_emit = Instant::now() - Duration::from_millis(200);

        let result = service.extract_archive_with_progress_and_cancel_with_plan(
            &request.path,
            &options,
            &plan,
            &mut |delta| {
                bytes_processed = bytes_processed.saturating_add(delta);
                if cancel_flag.load(Ordering::SeqCst) {
                    return;
                }
                let now = Instant::now();
                if now.duration_since(last_emit) < Duration::from_millis(80) {
                    return;
                }
                last_emit = now;
                let elapsed = started.elapsed();
                let secs = elapsed.as_secs_f64();
                let speed = if secs > 0.0 {
                    (bytes_processed as f64 / secs) / (1024.0 * 1024.0)
                } else {
                    0.0
                };
                let eta_secs = compute_eta(bytes_processed, total_bytes, secs);
                let _ = app.emit(
                    "task-progress",
                    TaskProgressEvent {
                        task_id,
                        bytes_processed,
                        total_bytes,
                        elapsed,
                        speed_mbps: speed,
                        eta_secs,
                    },
                );
            },
            &mut || cancel_flag.load(Ordering::SeqCst),
        );

        unregister_task(task_id);

        if cancel_flag.load(Ordering::SeqCst) {
            let _ = app.emit("task-canceled", TaskCanceledEvent { task_id });
            return;
        }

        match result {
            Ok(report) => {
                let elapsed = started.elapsed();
                let _ = app.emit(
                    "task-completed",
                    TaskCompletedEvent {
                        task_id,
                        output_path: report.output_dir,
                        files_processed: report.files_written,
                        directories_created: report.directories_created,
                        input_bytes: total_bytes,
                        output_bytes: bytes_processed.max(total_bytes),
                        elapsed,
                    },
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "task-failed",
                    TaskFailedEvent {
                        task_id,
                        error: format!("{e:#}"),
                    },
                );
            }
        }
    });
}

// ── Compress (background task) ──────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CompressRequest {
    pub sources: Vec<PathBuf>,
    pub output_path: PathBuf,
    pub options: CompressionOptions,
    #[serde(default)]
    pub excluded_paths: Vec<PathBuf>,
    #[serde(default)]
    pub exclude_patterns: Vec<String>,
}

#[tauri::command]
pub fn start_compress(
    app: AppHandle,
    state: State<'_, AppState>,
    request: CompressRequest,
    task_id: u64,
) {
    let cancel_flag = register_task(task_id);
    let service = state.service.clone();

    thread::spawn(move || {
        let started = Instant::now();

        let mut all_excluded = request.excluded_paths;
        if !request.exclude_patterns.is_empty() {
            all_excluded.extend(resolve_excluded_paths(
                &request.sources,
                &request.exclude_patterns,
            ));
        }

        let total_bytes: u64 = request
            .sources
            .iter()
            .map(|p| compute_path_size_and_count(p).0)
            .sum();

        let mut bytes_processed: u64 = 0;
        let mut last_emit = Instant::now() - Duration::from_millis(200);

        let result = service.compress_with_options_and_exclusions_and_progress_and_cancel(
            &request.sources,
            &all_excluded,
            &request.output_path,
            request.options,
            &mut |delta| {
                bytes_processed = bytes_processed.saturating_add(delta);
                if cancel_flag.load(Ordering::SeqCst) {
                    return;
                }
                let now = Instant::now();
                if now.duration_since(last_emit) < Duration::from_millis(80) {
                    return;
                }
                last_emit = now;
                let elapsed = started.elapsed();
                let secs = elapsed.as_secs_f64();
                let speed = if secs > 0.0 {
                    (bytes_processed as f64 / secs) / (1024.0 * 1024.0)
                } else {
                    0.0
                };
                let eta_secs = compute_eta(bytes_processed, total_bytes, secs);
                let _ = app.emit(
                    "task-progress",
                    TaskProgressEvent {
                        task_id,
                        bytes_processed,
                        total_bytes,
                        elapsed,
                        speed_mbps: speed,
                        eta_secs,
                    },
                );
            },
            &mut || cancel_flag.load(Ordering::SeqCst),
        );

        unregister_task(task_id);

        if cancel_flag.load(Ordering::SeqCst) {
            let _ = app.emit("task-canceled", TaskCanceledEvent { task_id });
            return;
        }

        match result {
            Ok(report) => {
                let elapsed = started.elapsed();
                let _ = app.emit(
                    "task-completed",
                    TaskCompletedEvent {
                        task_id,
                        output_path: report.archive_path,
                        files_processed: report.files_added,
                        directories_created: report.directories_added,
                        input_bytes: report.input_bytes,
                        output_bytes: report.output_bytes,
                        elapsed,
                    },
                );
            }
            Err(e) => {
                let _ = app.emit(
                    "task-failed",
                    TaskFailedEvent {
                        task_id,
                        error: format!("{e:#}"),
                    },
                );
            }
        }
    });
}

fn compute_eta(processed: u64, total: u64, elapsed_secs: f64) -> Option<f64> {
    if total == 0 || processed == 0 || processed >= total || elapsed_secs <= 0.1 {
        return None;
    }
    let rate = processed as f64 / elapsed_secs;
    if rate <= 0.0 {
        return None;
    }
    Some((total - processed) as f64 / rate)
}

// ── Cancel ──────────────────────────────────────────────────────────

#[tauri::command]
pub fn cancel_archive_task(task_id: u64) -> bool {
    cancel_task(task_id)
}
