use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::archive::{
    ArchiveService, CompressionFormat, CompressionLevel, CompressionOptions, ZipCompressionMethod,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataKind {
    Compressible,
    Incompressible,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkEntry {
    pub format: CompressionFormat,
    pub level: CompressionLevel,
    pub data_kind: DataKind,
    pub input_bytes: u64,
    pub output_bytes: u64,
    #[serde(with = "crate::serde_helpers::serde_duration")]
    pub elapsed: std::time::Duration,
}

impl BenchmarkEntry {
    pub fn compression_ratio(&self) -> f64 {
        if self.input_bytes == 0 {
            return 0.0;
        }
        self.output_bytes as f64 / self.input_bytes as f64
    }

    pub fn throughput_mbps(&self) -> f64 {
        let secs = self.elapsed.as_secs_f64();
        if secs == 0.0 {
            return 0.0;
        }
        (self.input_bytes as f64 / secs) / (1024.0 * 1024.0)
    }
}

pub fn total_benchmark_cases() -> usize {
    benchmark_cases().len()
}

fn benchmark_cases() -> Vec<(CompressionFormat, &'static str, DataKind, CompressionLevel)> {
    let formats: &[(CompressionFormat, &str, DataKind)] = &[
        (
            CompressionFormat::Zip,
            "compressible.zip",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Zip,
            "incompressible.zip",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::SevenZip,
            "compressible.7z",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::SevenZip,
            "incompressible.7z",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::TarGz,
            "compressible.tar.gz",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::TarGz,
            "incompressible.tar.gz",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::TarBz2,
            "compressible.tar.bz2",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::TarBz2,
            "incompressible.tar.bz2",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::TarXz,
            "compressible.tar.xz",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::TarXz,
            "incompressible.tar.xz",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::TarZst,
            "compressible.tar.zst",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::TarZst,
            "incompressible.tar.zst",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::TarLz4,
            "compressible.tar.lz4",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::TarLz4,
            "incompressible.tar.lz4",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::Gz,
            "compressible.gz",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Gz,
            "incompressible.gz",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::Bz2,
            "compressible.bz2",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Bz2,
            "incompressible.bz2",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::Xz,
            "compressible.xz",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Xz,
            "incompressible.xz",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::Zst,
            "compressible.zst",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Zst,
            "incompressible.zst",
            DataKind::Incompressible,
        ),
        (
            CompressionFormat::Lz4,
            "compressible.lz4",
            DataKind::Compressible,
        ),
        (
            CompressionFormat::Lz4,
            "incompressible.lz4",
            DataKind::Incompressible,
        ),
    ];

    let levels = &[
        CompressionLevel::Fastest,
        CompressionLevel::Normal,
        CompressionLevel::Maximum,
    ];

    let mut cases = Vec::new();
    for &(format, filename, data_kind) in formats {
        for &level in levels {
            if matches!(format, CompressionFormat::Lz4) && level == CompressionLevel::Maximum {
                continue;
            }
            cases.push((format, filename, data_kind, level));
        }
    }
    cases
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BenchmarkConfig {
    pub thread_count: u32,
    pub payload_bytes: usize,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4)
            .clamp(1, 32);
        Self {
            thread_count: threads,
            payload_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Run a full benchmark suite across all format/level combinations.
pub fn run_benchmark(out_dir: &Path) -> Result<Vec<BenchmarkEntry>> {
    run_benchmark_with_config(
        Some(out_dir),
        BenchmarkConfig::default(),
        &mut |_, _, _| {},
        &mut || false,
    )
}

/// Run the benchmark suite with streaming progress and cancellation support.
/// When `out_dir` is `None`, an isolated temporary directory is used and cleaned up automatically.
pub fn run_benchmark_with_progress<F, C>(
    out_dir: Option<&Path>,
    progress: &mut F,
    should_cancel: &mut C,
) -> Result<Vec<BenchmarkEntry>>
where
    F: FnMut(usize, usize, &BenchmarkEntry),
    C: FnMut() -> bool,
{
    run_benchmark_with_config(out_dir, BenchmarkConfig::default(), progress, should_cancel)
}

/// Run the benchmark suite with explicit thread count and payload size configuration.
pub fn run_benchmark_with_config<F, C>(
    out_dir: Option<&Path>,
    config: BenchmarkConfig,
    progress: &mut F,
    should_cancel: &mut C,
) -> Result<Vec<BenchmarkEntry>>
where
    F: FnMut(usize, usize, &BenchmarkEntry),
    C: FnMut() -> bool,
{
    let service = ArchiveService::new();
    let cases = benchmark_cases();
    let total = cases.len();
    let mut results = Vec::with_capacity(total);

    let payload_size = config.payload_bytes.clamp(64 * 1024, 64 * 1024 * 1024);
    let thread_count = config.thread_count.clamp(1, 32);
    let compressible = generate_compressible_data(payload_size);
    let incompressible = generate_incompressible_data(payload_size);

    let temp_dir = tempfile::tempdir().context("Failed to create benchmark temp dir")?;
    let comp_src = temp_dir.path().join("compressible.dat");
    let incomp_src = temp_dir.path().join("incompressible.dat");
    std::fs::write(&comp_src, &compressible)?;
    std::fs::write(&incomp_src, &incompressible)?;

    let effective_out_dir = match out_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("Failed to create benchmark dir: {}", dir.display()))?;
            dir.to_path_buf()
        }
        None => temp_dir.path().join("outputs"),
    };
    if out_dir.is_none() {
        std::fs::create_dir_all(&effective_out_dir)?;
    }

    for (idx, (format, filename, data_kind, level)) in cases.into_iter().enumerate() {
        if should_cancel() {
            return Err(anyhow!("Benchmark canceled"));
        }

        let src = match data_kind {
            DataKind::Compressible => &comp_src,
            DataKind::Incompressible => &incomp_src,
        };

        let output = effective_out_dir.join(format!("{}_{}", level_name(level), filename));
        let _ = std::fs::remove_file(&output);

        let options = CompressionOptions {
            format,
            level,
            zip_method: ZipCompressionMethod::Deflate,
            thread_count,
            password: None,
            encrypt_file_names: false,
            split_volume_size: None,
            sfx: false,
            modern_7z: false,
            zstd_dict: None,
        };

        let started = Instant::now();
        let report = service.compress_with_options(std::slice::from_ref(src), &output, options)?;
        let elapsed = started.elapsed();

        if out_dir.is_none() {
            let _ = std::fs::remove_file(&output);
        }

        let entry = BenchmarkEntry {
            format,
            level,
            data_kind,
            input_bytes: report.input_bytes,
            output_bytes: report.output_bytes,
            elapsed,
        };

        progress(idx + 1, total, &entry);
        results.push(entry);
    }

    Ok(results)
}

fn level_name(level: CompressionLevel) -> &'static str {
    match level {
        CompressionLevel::Fastest => "fastest",
        CompressionLevel::Fast => "fast",
        CompressionLevel::Normal => "normal",
        CompressionLevel::Maximum => "maximum",
        CompressionLevel::Ultra => "ultra",
    }
}

fn generate_compressible_data(size: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(size);
    let pattern =
        b"Hello, FastZIP benchmark! This text repeats to produce highly compressible data.\n";
    while data.len() < size {
        let remaining = size - data.len();
        let chunk = pattern.len().min(remaining);
        data.extend_from_slice(&pattern[..chunk]);
    }
    data
}

fn generate_incompressible_data(size: usize) -> Vec<u8> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut data = Vec::with_capacity(size);
    let mut state = 42u64;
    while data.len() < size {
        let mut hasher = DefaultHasher::new();
        state.hash(&mut hasher);
        let hash = hasher.finish();
        data.extend_from_slice(&hash.to_le_bytes());
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
    }
    data.truncate(size);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_cancel_aborts_cleanly() {
        let err = run_benchmark_with_progress(None, &mut |_, _, _| {}, &mut || true).unwrap_err();
        assert!(err.to_string().contains("canceled"));
    }
}
