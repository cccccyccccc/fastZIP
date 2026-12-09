# CLAUDE.md

This file provides guidance when working in the FastZIP repository.

## Build and Test Commands

```powershell
cargo build                                  # debug workspace build (lib + CLI + SFX stub + Tauri)
cargo test --workspace                       # run all workspace unit tests
cargo fmt -- --check                         # verify formatting
cargo check --no-default-features --bin fastzip-cli
cargo check --benches --no-default-features

# Frontend
cd frontend
pnpm install --frozen-lockfile               # install deps
pnpm build                                   # tsc + vite build
pnpm dev                                     # Vite dev server at :1420

# Tauri Desktop GUI (embeds frontend/dist in release)
cargo tauri dev
cargo build --release -p fastzip-tauri --bin fastzip

# Slim CLI (no Tauri/GUI deps)
cargo build --release --no-default-features --bin fastzip-cli
cargo run --no-default-features --bin fastzip-cli -- extract <archive> -o <dir>
cargo run --no-default-features --bin fastzip-cli -- compress <input> -o <output>

# Local PGO & Benchmark Suite
powershell -File tools/build-pgo.ps1
python tools/benchmark-frontier.py --download-official --suites silesia,enwik8,small2000,stream512
```

Workspace edition is Rust 2024. Members: `.` (`fastzip` lib, `fastzip-cli`, `sfx-stub`) and `src-tauri` (`fastzip-tauri-lib` + `fastzip` GUI binary). Both `fastzip-cli` and `sfx-stub` import `fastzip::` directly.

## Architecture

### Core Engine (`src/`)

- **`src/lib.rs`** — Core modules: `archive`, `tauri_commands` (`gui` feature), `localization`, `settings`, `encoding`, `hash`, `update`, `benchmark`, `amsi`, `serde_helpers`.
- **`src/bin/fastzip-cli.rs`** — Slim CLI (`clap` derive) supporting `test`, `list`, `extract`, `compress`, `train-dict`, `formats`, `backends`, `checksum`, and `benchmark`.
- **`src/bin/sfx-stub.rs`** — Self-extracting archive stub.

### Archive Pipeline (`src/archive/`)

- **`mod.rs`** — Core options/types, zero-copy `mmap` + `libdeflater`/`deflate_turbo`/`deflate_optimal`/`zopfli_zip` parallel ZIP pipelines, `sevenz-turbo` ASM 7Z encoding/decoding with MIH/SimHash solid clustering, statistical Shannon-entropy multi-stride `Delta` detection, PE/ELF/Mach-O executable filters (`BCJ2`, optional `modern_7z` ARM64/RISC-V), Zstd LDM + dictionary encoding, atomic/rollback output commit, and TAR pipelines.
- **`platform/`** — OS-specific I/O & CPU topology (`windows.rs`, `linux.rs`, `macos.rs`, `mod.rs`): Windows `\\?\` paths, `SetFileInformationByHandle` preallocation, `DeferredFileCloser`, and `MmapMut`; Linux `io_uring` small-file `SmallFileBatchWriter` (`OpenAt -> Write -> Close`), `io_uring` large-file `write_chunk_uring` (`Write -> Fadvise`), `DirFdCache`, `copy_file_range`, `madvise`, `POSIX_FADV_DONTNEED`, and `mimalloc`; macOS Apple Silicon P-core QoS sizing, `F_RDAHEAD`, `F_PREALLOCATE`, and `F_NOCACHE`.
- **`codecs/`** — Format/algorithm kernels:
  - `deflate_turbo.rs`: CRC32C-hash + AVX2 match-extension fast Deflate encoder
  - `deflate_rapid.rs`: `rapidgzip`-style two-stage speculative-window parallel Inflate with branchless 64-bit refill, double-literal 11-bit LUT, `u128` wildcopy, SIMD window resolution, byte-budget backpressure, and zero-page elision
  - `deflate_optimal.rs`: Parallel Viterbi shortest-path DAG Deflate encoder with 32 KiB cross-block sliding dict and Package-Merge Huffman (`Maximum` / large `Ultra` ZIP)
  - `zopfli_zip.rs`: Multi-core `Zopfli` encoder (`Ultra` ZIP entries `<= 4 MiB`)
  - `solid_cluster.rs`: Directed 4-band MIH + anchor dictionary-reuse solid file clustering (7Z / TAR)
  - `zstd_dict.rs`: Zstd dictionary trainer (`train-dict`) & optional dictionary loader (`--zstd-dict`)
  - `lz4_native.rs`: Native C `liblz4` + `LZ4-HC` FFI bindings
  - `xz_parallel.rs`, `bz2_parallel.rs`, `tar_mmap.rs`: Multi-block parallel `.xz`, `.bz2`, and `mmap` `.tar` extract/test paths
- **`parallel_stream.rs`** — Parallel `mmap` & streaming encoders/readers for GZIP (`pigz`-style `FZ` + 32 KiB cross-chunk dict), BZip2 (`bzip2-turbo` + `mibz2`), Zstd (multi-frame + optional dict + LDM), and LZ4 (`lz4-sys` + `B.Checksum`).
- **`native.rs` / `service.rs` / `rar.rs` / `iso.rs` / `wim.rs` / `diff.rs` / `preview.rs` / `test.rs` / `sfx.rs` / `split_reader.rs`** — Backend orchestration, external `unrar.exe`/`rar.exe` adapter (`FASTZIP_RAR_TOOL`), parallel ISO 9660 extraction, WIM listing, in-memory archive diff/preview/test, SFX builder, and split-volume `*.001` reader.

### Desktop GUI (`src-tauri/` & `frontend/src/` & `src/tauri_commands/`)

- **Frontend**: Minimal two-mode Feishu/Lark-styled Tauri v2 + React 18 + TypeScript + Tailwind workspace (`ExplorerPage`, `CompressPage`, `TitleBar`, `StatusBar`, `CommandPalette`, `SettingsModal`, `HashModal`, `UpdateDialog`, `TaskPill`, `DragDropOverlay`, `ExtractModal`, `PasswordPromptModal`, `PreviewDrawer`; Zustand stores: `uiStore`, `settingsStore`, `taskStore`, `explorerStore`, `compressStore`).
- **IPC Commands (`src/tauri_commands/`)**: `archive_commands` (`take_launch_intent`, `get_system_info`, `inspect_archive`, `list_archive`, `test_archive`, `preview_archive_entry`, `get_suggested_output_dir`, `get_backend_statuses`, `start_extract`, `start_compress`, `cancel_archive_task`), `file_manager_commands` (`stat_paths`, `reveal_in_explorer`), `hash_commands` (`calculate_all_checksums`), `settings_commands`, `update_commands`.
- **Localization & Settings**: 12 locales in `locales/*.tsv` loaded via `src/localization.rs`; settings stored in `%LOCALAPPDATA%\FastZIP\settings.ini` (`src/settings.rs`), including HKCU Windows context-menu integration (`shell-extract`).

## Key Dependencies

- **Compression & Hashing**: `libdeflater`, `flate2` (`zlib-rs`), `zopfli`, `sevenz-turbo`, `lzma-turbo`, `bzip2-turbo`, `mibz2`, `lz4-sys`, `lz4_flex`, `zstd` (`zstdmt`), `zip`, `tar`, `iso9660_simple`, `wim-parser`, `memchr`, `memmap2`, `rayon`, `twox-hash`, `blake3` (`rayon`), `crc32fast`, `sha2`
- **OS & GUI**: `windows-sys` (Win32 I/O, AMSI, registry), `io-uring` + `mimalloc` (Linux), `libc` (Unix), `tauri` v2, `clap` 4.5
