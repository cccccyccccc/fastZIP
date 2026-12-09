use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};

pub const DEFAULT_ZSTD_DICT_BYTES: usize = 112 * 1024;
const MAX_DICT_TRAIN_FILES: usize = 4096;
const MAX_DICT_TRAIN_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_DICT_SAMPLE_PER_FILE: usize = 64 * 1024;
const MIN_DICT_SAMPLE_FILES: usize = 8;
const MIN_DICT_SAMPLE_TOTAL_BYTES: usize = 1024;

/// Loads an optional Zstd dictionary file once into a shared byte buffer.
pub(crate) fn load_optional_zstd_dict(path: Option<&Path>) -> Result<Option<Arc<Vec<u8>>>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let bytes = fs::read(path)
        .with_context(|| format!("Failed to read Zstd dictionary {}", path.display()))?;
    if bytes.is_empty() {
        bail!("Zstd dictionary {} is empty", path.display());
    }
    Ok(Some(Arc::new(bytes)))
}

fn collect_training_samples(
    root: &Path,
    samples: &mut Vec<Vec<u8>>,
    total_bytes: &mut usize,
) -> Result<()> {
    if samples.len() >= MAX_DICT_TRAIN_FILES || *total_bytes >= MAX_DICT_TRAIN_TOTAL_BYTES {
        return Ok(());
    }
    let meta = fs::symlink_metadata(root)
        .with_context(|| format!("Failed to inspect dictionary sample {}", root.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        let mut children: Vec<PathBuf> = fs::read_dir(root)
            .with_context(|| format!("Failed to read directory {}", root.display()))?
            .filter_map(|e| e.ok().map(|entry| entry.path()))
            .collect();
        children.sort();
        for child in children {
            collect_training_samples(&child, samples, total_bytes)?;
            if samples.len() >= MAX_DICT_TRAIN_FILES || *total_bytes >= MAX_DICT_TRAIN_TOTAL_BYTES {
                break;
            }
        }
        return Ok(());
    }
    if !meta.is_file() || meta.len() == 0 {
        return Ok(());
    }

    let remaining_budget = MAX_DICT_TRAIN_TOTAL_BYTES.saturating_sub(*total_bytes);
    let to_read = (meta.len() as usize)
        .min(MAX_DICT_SAMPLE_PER_FILE)
        .min(remaining_budget);
    if to_read == 0 {
        return Ok(());
    }

    let mut file = fs::File::open(root)
        .with_context(|| format!("Failed to open sample file {}", root.display()))?;
    let mut buf = vec![0u8; to_read];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    if !buf.is_empty() {
        *total_bytes += buf.len();
        samples.push(buf);
    }
    Ok(())
}

/// Trains a Zstd dictionary (up to `max_dict_bytes`) from representative small files or folders.
pub fn train_zstd_dictionary_from_paths(
    inputs: &[PathBuf],
    max_dict_bytes: usize,
) -> Result<Vec<u8>> {
    if inputs.is_empty() {
        bail!("At least one input file or directory is required to train a Zstd dictionary");
    }
    let mut samples = Vec::new();
    let mut total_bytes = 0usize;
    for input in inputs {
        if !input.exists() {
            bail!("Dictionary training source not found: {}", input.display());
        }
        collect_training_samples(input, &mut samples, &mut total_bytes)?;
    }
    if samples.len() < MIN_DICT_SAMPLE_FILES {
        bail!(
            "Zstd dictionary training requires at least {MIN_DICT_SAMPLE_FILES} non-empty sample files (found {})",
            samples.len()
        );
    }
    if total_bytes < MIN_DICT_SAMPLE_TOTAL_BYTES {
        bail!(
            "Zstd dictionary training requires at least {MIN_DICT_SAMPLE_TOTAL_BYTES} total sample bytes (found {total_bytes})"
        );
    }
    let target_size = max_dict_bytes.clamp(1024, 1024 * 1024);
    let dict = zstd::dict::from_samples(&samples, target_size)
        .with_context(|| "Failed to train Zstd dictionary from sample corpus")?;
    Ok(dict)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{
        ArchiveService, CompressionFormat, CompressionLevel, CompressionOptions, ExtractOptions,
        OverwriteMode,
    };
    use tempfile::tempdir;

    #[test]
    fn trains_zstd_dict_shrinks_small_json_tar_zst_and_enforces_dict_on_test() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("json_records");
        fs::create_dir_all(&src).unwrap();

        let mut single_concat = Vec::new();
        for i in 0..150u32 {
            let rec = format!(
                "{{\"schema\":\"org.fastzip.telemetry.v3\",\"region\":\"ap-southeast-1\",\
\"service\":\"archive-engine-worker\",\"node\":{},\"shard\":{},\"healthy\":true,\
\"flags\":[\"mmap\",\"simd\",\"zstd-dict\"],\"seq\":{i}}}\n",
                i % 12,
                i % 7
            );
            fs::write(src.join(format!("rec_{i:03}.json")), rec.as_bytes()).unwrap();
            single_concat.extend_from_slice(rec.as_bytes());
        }
        // Also test a small single-file .zst slice where dictionary improves compression ratio sharply.
        let single_small_file = dir.path().join("tiny_record.json");
        fs::write(&single_small_file, &single_concat[..512]).unwrap();

        let dict = train_zstd_dictionary_from_paths(&[src.clone()], DEFAULT_ZSTD_DICT_BYTES)
            .expect("train zstd dictionary");
        assert!(!dict.is_empty());
        let dict_path = dir.path().join("records.zdict");
        fs::write(&dict_path, &dict).unwrap();

        let service = ArchiveService::new();
        let plain_tar_zst = dir.path().join("plain.tar.zst");
        let dict_tar_zst = dir.path().join("with_dict.tar.zst");
        for (out_path, use_dict) in [(&plain_tar_zst, false), (&dict_tar_zst, true)] {
            service
                .compress_with_options(
                    &[src.clone()],
                    out_path,
                    CompressionOptions {
                        format: CompressionFormat::TarZst,
                        level: CompressionLevel::Normal,
                        thread_count: 4,
                        zstd_dict: use_dict.then(|| dict_path.clone()),
                        ..CompressionOptions::default()
                    },
                )
                .unwrap();
        }
        let plain_tar_sz = fs::metadata(&plain_tar_zst).unwrap().len();
        let dict_tar_sz = fs::metadata(&dict_tar_zst).unwrap().len();
        assert!(
            dict_tar_sz < plain_tar_sz,
            "expected dict tar.zst ({dict_tar_sz}) < plain tar.zst ({plain_tar_sz})"
        );

        let plain_zst = dir.path().join("plain.zst");
        let dict_zst = dir.path().join("with_dict.zst");
        for (out_path, use_dict) in [(&plain_zst, false), (&dict_zst, true)] {
            service
                .compress_with_options(
                    &[single_small_file.clone()],
                    out_path,
                    CompressionOptions {
                        format: CompressionFormat::Zst,
                        level: CompressionLevel::Normal,
                        thread_count: 2,
                        zstd_dict: use_dict.then(|| dict_path.clone()),
                        ..CompressionOptions::default()
                    },
                )
                .unwrap();
        }
        let plain_single_sz = fs::metadata(&plain_zst).unwrap().len();
        let dict_single_sz = fs::metadata(&dict_zst).unwrap().len();
        assert!(
            dict_single_sz < plain_single_sz,
            "expected dict .zst ({dict_single_sz}) < plain .zst ({plain_single_sz})"
        );

        // Testing & extracting WITH matching dict succeeds and roundtrips byte-for-byte.
        assert!(
            service
                .test_archive_with_dict(&dict_tar_zst, None, None, Some(&dict_path))
                .unwrap()
                .is_healthy()
        );
        assert!(
            service
                .test_archive_with_dict(&dict_zst, None, None, Some(&dict_path))
                .unwrap()
                .is_healthy()
        );

        let ext_dir = dir.path().join("extracted");
        service
            .extract_archive(
                &dict_tar_zst,
                &ExtractOptions {
                    output_dir: ext_dir.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    zstd_dict: Some(dict_path.clone()),
                    ..ExtractOptions::default()
                },
            )
            .unwrap();
        for i in 0..150u32 {
            let orig = fs::read(src.join(format!("rec_{i:03}.json"))).unwrap();
            let got = fs::read(ext_dir.join(format!("json_records/rec_{i:03}.json"))).unwrap();
            assert_eq!(got, orig);
        }

        let ext_single = dir.path().join("extracted_single");
        service
            .extract_archive(
                &dict_zst,
                &ExtractOptions {
                    output_dir: ext_single.clone(),
                    overwrite_mode: OverwriteMode::Overwrite,
                    zstd_dict: Some(dict_path),
                    ..ExtractOptions::default()
                },
            )
            .unwrap();
        let recovered_name = fs::read_dir(&ext_single)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(recovered_name).unwrap(), &single_concat[..512]);

        // Testing WITHOUT dictionary must reject the dictionary-compressed archives cleanly.
        let no_dict_tar = service.test_archive(&dict_tar_zst);
        assert!(
            no_dict_tar.is_err() || !no_dict_tar.unwrap().is_healthy(),
            "expected dict tar.zst test without dictionary to fail"
        );
        let no_dict_single = service.test_archive(&dict_zst);
        assert!(
            no_dict_single.is_err() || !no_dict_single.unwrap().is_healthy(),
            "expected dict .zst test without dictionary to fail"
        );
    }
}
