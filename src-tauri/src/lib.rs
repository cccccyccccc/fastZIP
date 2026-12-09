use std::path::PathBuf;

use fastzip::archive::{ArchiveFormat, CompressionFormat};
use fastzip::tauri_commands::archive_commands::LaunchIntent;
use fastzip::tauri_commands::{
    archive_commands, file_manager_commands, hash_commands, settings_commands, update_commands,
};

fn parse_launch_intent_from_args<I, S>(args: I) -> Option<LaunchIntent>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    if items.is_empty() {
        return None;
    }

    if items.first().is_some_and(|s| s == "shell-extract") {
        for arg in items.iter().skip(1) {
            if !arg.starts_with('-') {
                let p = PathBuf::from(arg);
                if p.exists() {
                    return Some(LaunchIntent::Extract { path: p });
                }
            }
        }
        return None;
    }

    if items.first().is_some_and(|s| s == "shell-compress") {
        let mut format: Option<CompressionFormat> = None;
        let mut sources: Vec<PathBuf> = Vec::new();
        let mut idx = 1;
        while idx < items.len() {
            let arg = &items[idx];
            if arg == "--format" && idx + 1 < items.len() {
                format = parse_cli_compression_format(&items[idx + 1]);
                idx += 2;
                continue;
            }
            if let Some(val) = arg.strip_prefix("--format=") {
                format = parse_cli_compression_format(val);
                idx += 1;
                continue;
            }
            let p = PathBuf::from(arg);
            if p.exists() {
                sources.push(p);
            }
            idx += 1;
        }
        if !sources.is_empty() {
            return Some(LaunchIntent::Compress { sources, format });
        }
        return None;
    }

    let mut idx = 0;
    while idx < items.len() {
        let arg = &items[idx];
        if arg == "gui" {
            idx += 1;
            continue;
        }
        if arg == "--archive" && idx + 1 < items.len() {
            let p = PathBuf::from(&items[idx + 1]);
            return Some(LaunchIntent::OpenArchive { path: p });
        }
        if let Some(val) = arg.strip_prefix("--archive=") {
            return Some(LaunchIntent::OpenArchive {
                path: PathBuf::from(val),
            });
        }
        if !arg.starts_with('-') {
            let p = PathBuf::from(arg);
            if p.is_file() && ArchiveFormat::detect(&p).is_ok() {
                return Some(LaunchIntent::OpenArchive { path: p });
            }
        }
        idx += 1;
    }

    None
}

fn parse_cli_compression_format(raw: &str) -> Option<CompressionFormat> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "zip" => Some(CompressionFormat::Zip),
        "7z" | "seven_zip" => Some(CompressionFormat::SevenZip),
        "tar" => Some(CompressionFormat::Tar),
        "tar.gz" | "tgz" | "tar_gz" => Some(CompressionFormat::TarGz),
        "tar.bz2" | "tbz2" | "tar_bz2" => Some(CompressionFormat::TarBz2),
        "tar.xz" | "txz" | "tar_xz" => Some(CompressionFormat::TarXz),
        "tar.zst" | "tzst" | "tar_zst" => Some(CompressionFormat::TarZst),
        "tar.lz4" | "tlz4" | "tar_lz4" => Some(CompressionFormat::TarLz4),
        "gz" => Some(CompressionFormat::Gz),
        "bz2" => Some(CompressionFormat::Bz2),
        "xz" => Some(CompressionFormat::Xz),
        "zst" => Some(CompressionFormat::Zst),
        "lz4" => Some(CompressionFormat::Lz4),
        _ => None,
    }
}

pub fn run() {
    let launch_intent = parse_launch_intent_from_args(std::env::args().skip(1));

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(move |app| {
            archive_commands::init_app_state_with_intent(app, launch_intent.clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            archive_commands::take_launch_intent,
            archive_commands::get_system_info,
            archive_commands::inspect_archive,
            archive_commands::list_archive,
            archive_commands::test_archive,
            archive_commands::preview_archive_entry,
            archive_commands::get_suggested_output_dir,
            archive_commands::get_backend_statuses,
            archive_commands::start_extract,
            archive_commands::start_compress,
            archive_commands::cancel_archive_task,
            settings_commands::get_language,
            settings_commands::set_language,
            settings_commands::get_supported_locales,
            settings_commands::get_theme,
            settings_commands::set_theme,
            settings_commands::get_autostart_enabled,
            settings_commands::set_autostart_enabled,
            settings_commands::get_shell_menu_enabled,
            settings_commands::set_shell_menu_enabled,
            settings_commands::get_auto_update_enabled,
            settings_commands::set_auto_update_enabled,
            settings_commands::get_app_preferences,
            settings_commands::set_app_preferences,
            settings_commands::list_presets,
            settings_commands::load_preset,
            settings_commands::save_preset,
            settings_commands::delete_preset,
            settings_commands::encode_preset_value,
            settings_commands::decode_preset_value,
            settings_commands::get_translations,
            hash_commands::calculate_all_checksums,
            update_commands::check_for_updates,
            file_manager_commands::stat_paths,
            file_manager_commands::reveal_in_explorer,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FastZIP");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_archive_and_shell_compress_launch_args() {
        let dir = std::env::temp_dir().join(format!("fastzip-arg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file_a = dir.join("hello.txt");
        let arc_z = dir.join("demo.zip");
        std::fs::write(&file_a, b"hi").unwrap();
        std::fs::write(&arc_z, b"PK").unwrap();

        let open_intent =
            parse_launch_intent_from_args(["--archive", arc_z.to_str().unwrap()]).unwrap();
        assert!(matches!(open_intent, LaunchIntent::OpenArchive { .. }));

        let pos_intent = parse_launch_intent_from_args([arc_z.to_str().unwrap()]).unwrap();
        assert!(matches!(pos_intent, LaunchIntent::OpenArchive { .. }));

        let ext_intent =
            parse_launch_intent_from_args(["shell-extract", arc_z.to_str().unwrap()]).unwrap();
        match ext_intent {
            LaunchIntent::Extract { path } => assert_eq!(path, arc_z),
            _ => panic!("expected Extract launch intent"),
        }

        let comp_intent = parse_launch_intent_from_args([
            "shell-compress",
            "--format",
            "7z",
            file_a.to_str().unwrap(),
        ])
        .unwrap();
        match comp_intent {
            LaunchIntent::Compress { sources, format } => {
                assert_eq!(sources, vec![file_a]);
                assert_eq!(format, Some(CompressionFormat::SevenZip));
            }
            _ => panic!("expected Compress launch intent"),
        }

        assert!(parse_launch_intent_from_args(["gui"]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
