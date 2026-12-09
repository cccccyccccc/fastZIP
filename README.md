<div align="center">

<img src="assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**A fast, quiet, open-source archive manager — built to stay out of your way.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Download Latest Release**](https://github.com/cccccyccccc/fastZIP/releases) · [Benchmarks](#benchmarks) · [Supported Formats](#supported-formats)

**English** · [简体中文](docs/README_zh.md) · [日本語](docs/README_ja.md) · [한국어](docs/README_ko.md) · [Français](docs/README_fr.md) · [Deutsch](docs/README_de.md) · [Español](docs/README_es.md) · [Italiano](docs/README_it.md) · [Português](docs/README_pt-BR.md) · [Русский](docs/README_ru.md) · [العربية](docs/README_ar.md) · [Türkçe](docs/README_tr.md)

</div>

---

FastZIP is a lightweight, ad-free desktop archiver powered by a native multi-core Rust engine. Open huge archives in an instant, preview files with a tap of the Spacebar, extract cleanly without littering your folders, and compress at full hardware speed — with zero bloat, zero nag screens, and a calm native interface across **Windows, macOS, and Linux**.

| Peak Stream Extract (512 MB ZST / ZIP) | Peak Stream Verify (512 MB ZST / ZIP) | Official Silesia ZIP Extract (202.12 MiB) | External `7z`-Made `.gz` Parallel Extract |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Measured on Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, full disk I/O with SHA-256 verification (`fastzip-cli`). See [full tables & 3-OS CI results](#benchmarks) below.</sub>

---

## Why FastZIP?

- **Minimal Two-Mode Workspace** — Only **Browse** & **Pack** in the header, zero cluttered sidebars, zero ads, and automatic Light / Dark glass appearance matching your OS.
- **Full Multi-Core Speed Everywhere** — Parallel compression, decompression, and integrity checking across ZIP, 7Z (with native x86 executable filtering), Zstandard, GZIP, BZip2, XZ, and LZ4 — even for single large `.zip` and `.gz` files.
- **Smart Extract (Zero Folder Mess)** — Automatically detects whether an archive wraps its contents in a single root folder so your Desktop or Downloads folder never explodes with loose files.
- **Instant Spacebar QuickLook** — Inspect source code, text, images, or binary hex dumps directly in memory (navigate live with `↑` / `↓`), and extract only the files you want.
- **One-Click Garbled Filename Fix** — Switch effortlessly between `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR`, and `Windows-1251` when opening cross-region archives.
- **Clean Extract (Skip OS Junk)** — Automatically spots `__MACOSX`, `.DS_Store`, `Thumbs.db`, and `desktop.ini` clutter and skips them on extraction.
- **Everyday Essentials Included** — Password-protected AES encryption (including 7Z filename hiding), split-volume creation & seamless `*.001` reading without temp copies, integrity testing, fast single-pass `BLAKE3` / `SHA-256` / `CRC-32` checksums, optional Windows Defender AMSI scanning, and a **1-click Windows Explorer right-click menu** toggle in Settings.

---

## Benchmarks

Evaluated with latest reference tools (**7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8**, and **Bandizip 7.19**) across official standardized corpora (**Silesia** `202.12 MiB` / 12 files + `silesia.tar` `202.15 MiB`, **enwik8** `95.37 MiB`), **2,000 Small Files** (`8.21 MiB`), and a **512 MiB** telemetry stream — all writing real files to disk and verifying SHA-256 / tree digests.

### 1. Desktop Workstation (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Official Corpora (`Silesia` · `enwik8`) & Small Files — Speed × Compression Ratio

| Workload | Task | FastZIP (`normal` unless noted) | Competitor (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Speedup vs. Competitor |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202.12 MiB, 12 files) | ZIP Compress | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12 files) | ZIP Extract | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12 files) | Ext ZIP Extract (`7z`-made) | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202.12 MiB, 12 files) | 7Z Compress / Extract | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Comp `0.98×` · Ext **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202.12 MiB, 12 files) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Ext | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` matches `7z` `23.50%` vs `23.40%` |
| **`silesia.tar`** (202.15 MiB) | ZIP Compress / Extract | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | **27.96×** comp · **4.68×** ext 7-Zip |
| **`silesia.tar`** (202.15 MiB) | Ext `.gz` / Ext `.zip` (`7z`-made) Ext | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | `BZ2` / `XZ` Extract | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` / `LZ4 (normal)` Ext | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | Native `zstd` / `lz4` faster on single-file TAR |
| **`enwik8`** (95.37 MiB) | ZIP Compress / Extract | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | **51.36×** comp · **6.34×** ext 7-Zip |
| **`enwik8`** (95.37 MiB) | Ext `.gz` Extract (`7z`-made) | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95.37 MiB) | `7Z` / `BZ2` / `XZ` Extract | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2,000 Small Files** (8.21 MiB) | ZIP / 7Z / `TAR.GZ` Extract | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. 512 MiB Telemetry Stream & Checksums (Same Workstation)

| Workload | Format / Algorithm | Compress / Hash | Disk Extract | Integrity Test | vs. Competitor |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **512 MiB Stream** | `ZST` (`normal` / `fastest` test) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | Disk extract **1.73×** faster than `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **512 MiB Stream** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **512 MiB Stream** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **512 MiB Stream** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | Disk extract **1.56×** faster than `lz4 -1` (`271.5 ms`) |
| **512 MiB Stream** | Ext `.gz` (`7z`-made, speculative parallel) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Extract **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **512 MiB Stream** | Ext `.zip` (`7z`-made, speculative parallel) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Extract **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **512 MiB Stream** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Honest Trade-Offs Note:** FastZIP prioritizes multi-core throughput and rapid extraction. On default `normal` settings, **7-Zip 26.06** still achieves slightly tighter compression ratios (for example, `23.40%` vs `25.40%` for `.7z` on `Silesia Dir`, and `30.97%` vs `33.02%` for `.zip`), while **`TAR.XZ` (`23.50%`)** closes that gap. On single-stream compression of `silesia.tar` / `enwik8`, dedicated **`zstd -T0`** and **`lz4`** CLIs also compress faster than FastZIP's multi-frame wrappers (and `lz4` CLI extracts a single-file `.lz4` faster on Windows NVMe), whereas FastZIP leads on multi-core `.zip`, speculative parallel extraction of external `.gz`/`.zip`, `.7z`/`.tar.xz`/`.tar.bz2` extraction, and small-file directory workloads.

---

### 2. Cross-Platform GitHub Actions CI (`Linux` · `macOS` · `Windows`)

Measured in public workflow run [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) against freshly installed **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8**, and system **gzip**:

| Workload | Case (`normal` unless noted) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202.12 MiB) | `ZIP` Compress | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202.12 MiB) | `ZIP` Extract | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202.12 MiB) | Ext `ZIP` (`7z`-made) Extract | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202.12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` Ext | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202.15 MiB) | Ext `.gz` (`7z`-made) Extract | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` Ext | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202.15 MiB) | `LZ4 (normal)` vs `lz4 -9` Ext | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95.37 MiB) | `ZIP` Extract | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95.37 MiB) | Ext `.gz` (`7z`-made) Extract | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2,000 Small Files** (8.21 MiB) | `ZIP` / `7Z` Extract | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<details>
<summary>Full Raw Benchmark Tables (16C/32T Workstation & 3-OS GitHub Actions CI Run 48333146829)</summary>

#### 1. Desktop Workstation (`Windows 11 AMD64 · Ryzen 9 7940HX 32T · NVMe`)

- `ENV: OS=Windows 11 AMD64 threads=32 cli=D:\Codes_Works\Projects\fastZIP\target\release\fastzip-cli.exe`
- Corpora: `Silesia Dir` (`202.12 MiB`, 12 files), `silesia.tar` (`202.15 MiB`), `enwik8` (`95.37 MiB`), `Small 2K` (`8.21 MiB`, 2,000 files), `512M Stream` (`512.00 MiB`)

| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |
| :--- | :--- | :--- | ---: | ---: | :--- |
| Silesia Dir | ZIP (fastest) compress | `fastzip` | 220.8 | 915.5 | 91.58 MB (45.31%) |
| Silesia Dir | ZIP (fastest) extract | `fastzip` | 160.0 | 1263.3 | — |
| Silesia Dir | ZIP (normal) compress | `fastzip` | 629.1 | 321.3 | 66.74 MB (33.02%) |
| Silesia Dir | ZIP (normal) extract | `fastzip` | 157.5 | 1283.6 | — |
| Silesia Dir | ZIP (ultra) compress | `fastzip` | 9690.3 | 20.9 | 64.29 MB (31.81%) |
| Silesia Dir | ZIP (ultra) extract | `fastzip` | 170.1 | 1188.5 | — |
| Silesia Dir | 7Z (fastest) compress | `fastzip` | 1072.0 | 188.6 | 58.10 MB (28.74%) |
| Silesia Dir | 7Z (fastest) extract | `fastzip` | 372.6 | 542.4 | — |
| Silesia Dir | 7Z (normal) compress | `fastzip` | 23978.5 | 8.4 | 51.33 MB (25.40%) |
| Silesia Dir | 7Z (normal) extract | `fastzip` | 769.8 | 262.6 | — |
| Silesia Dir | 7Z (normal) test | `fastzip` | 705.3 | 286.6 | — |
| Silesia Dir | TAR.ZST (fastest) compress | `fastzip` | 336.9 | 599.9 | 69.93 MB (34.60%) |
| Silesia Dir | TAR.ZST (fastest) extract | `fastzip` | 221.8 | 911.4 | — |
| Silesia Dir | TAR.ZST (normal) compress | `fastzip` | 810.8 | 249.3 | 58.61 MB (29.00%) |
| Silesia Dir | TAR.ZST (normal) extract | `fastzip` | 232.8 | 868.3 | — |
| Silesia Dir | TAR.LZ4 (fastest) compress | `fastzip` | 318.2 | 635.2 | 104.04 MB (51.47%) |
| Silesia Dir | TAR.LZ4 (fastest) extract | `fastzip` | 227.6 | 888.2 | — |
| Silesia Dir | TAR.LZ4 (normal) compress | `fastzip` | 762.5 | 265.1 | 74.86 MB (37.04%) |
| Silesia Dir | TAR.LZ4 (normal) extract | `fastzip` | 221.4 | 913.1 | — |
| Silesia Dir | TAR.GZ (fastest) compress | `fastzip` | 316.1 | 639.4 | 91.46 MB (45.25%) |
| Silesia Dir | TAR.GZ (fastest) extract | `fastzip` | 300.6 | 672.3 | — |
| Silesia Dir | TAR.GZ (normal) compress | `fastzip` | 703.1 | 287.5 | 65.80 MB (32.55%) |
| Silesia Dir | TAR.GZ (normal) extract | `fastzip` | 333.0 | 607.0 | — |
| Silesia Dir | TAR.BZ2 (normal) compress | `fastzip` | 2709.1 | 74.6 | 52.35 MB (25.90%) |
| Silesia Dir | TAR.BZ2 (normal) extract | `fastzip` | 520.5 | 388.4 | — |
| Silesia Dir | TAR.XZ (normal) compress | `fastzip` | 21784.6 | 9.3 | 47.49 MB (23.50%) |
| Silesia Dir | TAR.XZ (normal) extract | `fastzip` | 769.6 | 262.6 | — |
| Silesia Dir | ZIP (mx=5) compress | `7z` | 6766.2 | 29.9 | 62.60 MB (30.97%) |
| Silesia Dir | ZIP (mx=5) extract | `7z` | 1020.3 | 198.1 | — |
| Silesia Dir | ZIP (mx=5) test | `7z` | 983.1 | 205.6 | — |
| Silesia Dir | 7Z (mx=5) compress | `7z` | 23497.9 | 8.6 | 47.30 MB (23.40%) |
| Silesia Dir | 7Z (mx=5) extract | `7z` | 1145.1 | 176.5 | — |
| Silesia Dir | 7Z (mx=5) test | `7z` | 1090.1 | 185.4 | — |
| Silesia Dir | Ext ZIP (7z-made) extract | `fastzip` | 208.1 | 971.1 | — |
| Silesia Dir | Ext ZIP (7z-made) test | `fastzip` | 180.9 | 1117.2 | — |
| Silesia Dir | Ext 7Z (7z-made) extract | `fastzip` | 1202.9 | 168.0 | — |
| Silesia Dir | Ext 7Z (7z-made) test | `fastzip` | 1127.5 | 179.3 | — |
| Silesia Dir | ZIP (normal) compress | `bz` | 903.5 | 223.7 | 65.97 MB (32.64%) |
| Silesia Dir | ZIP (normal) extract | `bz` | 1190.5 | 169.8 | — |
| Silesia Dir | ZIP (normal) test | `bz` | 748.0 | 270.2 | — |
| Silesia Dir | 7Z (normal) compress | `bz` | 22630.5 | 8.9 | 47.48 MB (23.49%) |
| Silesia Dir | 7Z (normal) extract | `bz` | 1415.3 | 142.8 | — |
| Silesia Dir | 7Z (normal) test | `bz` | 778.7 | 259.6 | — |
| silesia.tar | ZIP (fastest) compress | `fastzip` | 299.6 | 674.6 | 91.45 MB (45.24%) |
| silesia.tar | ZIP (fastest) extract | `fastzip` | 166.4 | 1214.7 | — |
| silesia.tar | ZIP (fastest) test | `fastzip` | 173.7 | 1163.7 | — |
| silesia.tar | ZIP (normal) compress | `fastzip` | 529.5 | 381.8 | 65.75 MB (32.53%) |
| silesia.tar | ZIP (normal) extract | `fastzip` | 165.0 | 1225.2 | — |
| silesia.tar | ZIP (normal) test | `fastzip` | 147.3 | 1372.6 | — |
| silesia.tar | GZ (fastest) compress | `fastzip` | 351.8 | 574.7 | 91.46 MB (45.25%) |
| silesia.tar | GZ (fastest) extract | `fastzip` | 199.4 | 1013.8 | — |
| silesia.tar | GZ (fastest) test | `fastzip` | 181.2 | 1115.4 | — |
| silesia.tar | GZ (normal) compress | `fastzip` | 527.9 | 382.9 | 65.81 MB (32.55%) |
| silesia.tar | GZ (normal) extract | `fastzip` | 161.7 | 1250.5 | — |
| silesia.tar | GZ (normal) test | `fastzip` | 203.0 | 996.0 | — |
| silesia.tar | ZST (fastest) compress | `fastzip` | 286.1 | 706.5 | 69.91 MB (34.59%) |
| silesia.tar | ZST (fastest) extract | `fastzip` | 168.5 | 1199.9 | — |
| silesia.tar | ZST (fastest) test | `fastzip` | 183.3 | 1102.6 | — |
| silesia.tar | ZST (normal) compress | `fastzip` | 1016.8 | 198.8 | 58.60 MB (28.99%) |
| silesia.tar | ZST (normal) extract | `fastzip` | 190.5 | 1060.9 | — |
| silesia.tar | ZST (normal) test | `fastzip` | 160.0 | 1263.4 | — |
| silesia.tar | LZ4 (fastest) compress | `fastzip` | 187.2 | 1079.7 | 104.05 MB (51.47%) |
| silesia.tar | LZ4 (fastest) extract | `fastzip` | 144.1 | 1402.8 | — |
| silesia.tar | LZ4 (fastest) test | `fastzip` | 106.1 | 1904.5 | — |
| silesia.tar | LZ4 (normal) compress | `fastzip` | 704.5 | 286.9 | 74.86 MB (37.03%) |
| silesia.tar | LZ4 (normal) extract | `fastzip` | 149.4 | 1353.2 | — |
| silesia.tar | LZ4 (normal) test | `fastzip` | 138.2 | 1462.7 | — |
| silesia.tar | BZ2 (normal) compress | `fastzip` | 2388.2 | 84.6 | 52.35 MB (25.90%) |
| silesia.tar | BZ2 (normal) extract | `fastzip` | 618.9 | 326.6 | — |
| silesia.tar | BZ2 (normal) test | `fastzip` | 681.8 | 296.5 | — |
| silesia.tar | XZ (normal) compress | `fastzip` | 16586.5 | 12.2 | 47.53 MB (23.51%) |
| silesia.tar | XZ (normal) extract | `fastzip` | 527.5 | 383.2 | — |
| silesia.tar | XZ (normal) test | `fastzip` | 529.0 | 382.1 | — |
| silesia.tar | ZIP (mx=5) compress | `7z` | 14804.4 | 13.7 | 62.59 MB (30.96%) |
| silesia.tar | ZIP (mx=5) extract | `7z` | 771.4 | 262.1 | — |
| silesia.tar | ZIP (mx=5) test | `7z` | 742.8 | 272.1 | — |
| silesia.tar | GZ (mx=5) compress | `7z` | 14378.9 | 14.1 | 62.59 MB (30.96%) |
| silesia.tar | GZ (mx=5) extract | `7z` | 762.8 | 265.0 | — |
| silesia.tar | GZ (mx=5) test | `7z` | 703.1 | 287.5 | — |
| silesia.tar | BZ2 (mx=5) compress | `7z` | 2280.1 | 88.7 | 52.07 MB (25.76%) |
| silesia.tar | BZ2 (mx=5) extract | `7z` | 1971.7 | 102.5 | — |
| silesia.tar | BZ2 (mx=5) test | `7z` | 1891.5 | 106.9 | — |
| silesia.tar | XZ (mx=5) compress | `7z` | 18767.8 | 10.8 | 47.31 MB (23.40%) |
| silesia.tar | XZ (mx=5) extract | `7z` | 806.8 | 250.6 | — |
| silesia.tar | XZ (mx=5) test | `7z` | 753.3 | 268.4 | — |
| silesia.tar | Ext .zip (7z-made) extract | `fastzip` | 247.5 | 816.8 | — |
| silesia.tar | Ext .zip (7z-made) test | `fastzip` | 146.8 | 1377.2 | — |
| silesia.tar | Ext .gz (7z-made) extract | `fastzip` | 200.1 | 1010.0 | — |
| silesia.tar | Ext .gz (7z-made) test | `fastzip` | 140.3 | 1441.1 | — |
| silesia.tar | ZST (-T0 -1) compress | `zstd` | 93.0 | 2172.7 | 69.86 MB (34.56%) |
| silesia.tar | ZST (-T0 -1) extract | `zstd` | 161.0 | 1255.3 | — |
| silesia.tar | ZST (-T0 -1) test | `zstd` | 152.8 | 1322.6 | — |
| silesia.tar | ZST (-T0 -3) compress | `zstd` | 131.6 | 1536.6 | 63.15 MB (31.24%) |
| silesia.tar | ZST (-T0 -3) extract | `zstd` | 185.8 | 1087.8 | — |
| silesia.tar | ZST (-T0 -3) test | `zstd` | 175.0 | 1155.3 | — |
| silesia.tar | ZST (-T0 -6) compress | `zstd` | 261.4 | 773.3 | 58.51 MB (28.94%) |
| silesia.tar | ZST (-T0 -6) extract | `zstd` | 176.2 | 1147.5 | — |
| silesia.tar | ZST (-T0 -6) test | `zstd` | 167.9 | 1203.9 | — |
| silesia.tar | LZ4 (-1) compress | `lz4` | 110.3 | 1832.8 | 95.72 MB (47.35%) |
| silesia.tar | LZ4 (-1) extract | `lz4` | 92.5 | 2185.6 | — |
| silesia.tar | LZ4 (-1) test | `lz4` | 82.5 | 2451.4 | — |
| silesia.tar | LZ4 (-9 HC) compress | `lz4` | 426.0 | 474.5 | 74.39 MB (36.80%) |
| silesia.tar | LZ4 (-9 HC) extract | `lz4` | 91.1 | 2220.0 | — |
| silesia.tar | LZ4 (-9 HC) test | `lz4` | 85.7 | 2358.0 | — |
| enwik8 | ZIP (fastest) compress | `fastzip` | 98.0 | 973.1 | 50.78 MB (53.24%) |
| enwik8 | ZIP (fastest) extract | `fastzip` | 74.8 | 1275.3 | — |
| enwik8 | ZIP (fastest) test | `fastzip` | 66.6 | 1431.7 | — |
| enwik8 | ZIP (normal) compress | `fastzip` | 156.6 | 608.9 | 35.19 MB (36.90%) |
| enwik8 | ZIP (normal) extract | `fastzip` | 70.8 | 1347.4 | — |
| enwik8 | ZIP (normal) test | `fastzip` | 66.3 | 1438.4 | — |
| enwik8 | ZIP (ultra) compress | `fastzip` | 237.2 | 402.0 | 34.80 MB (36.49%) |
| enwik8 | ZIP (ultra) extract | `fastzip` | 394.9 | 241.5 | — |
| enwik8 | ZIP (ultra) test | `fastzip` | 89.0 | 1072.1 | — |
| enwik8 | GZ (fastest) compress | `fastzip` | 95.5 | 998.8 | 50.79 MB (53.26%) |
| enwik8 | GZ (fastest) extract | `fastzip` | 88.6 | 1076.8 | — |
| enwik8 | GZ (fastest) test | `fastzip` | 77.5 | 1230.0 | — |
| enwik8 | GZ (normal) compress | `fastzip` | 151.1 | 631.3 | 35.22 MB (36.93%) |
| enwik8 | GZ (normal) extract | `fastzip` | 82.0 | 1163.4 | — |
| enwik8 | GZ (normal) test | `fastzip` | 70.6 | 1350.8 | — |
| enwik8 | ZST (fastest) compress | `fastzip` | 99.7 | 956.7 | 38.81 MB (40.69%) |
| enwik8 | ZST (fastest) extract | `fastzip` | 71.7 | 1329.7 | — |
| enwik8 | ZST (fastest) test | `fastzip` | 70.5 | 1352.0 | — |
| enwik8 | ZST (normal) compress | `fastzip` | 273.7 | 348.4 | 31.23 MB (32.75%) |
| enwik8 | ZST (normal) extract | `fastzip` | 82.5 | 1156.0 | — |
| enwik8 | ZST (normal) test | `fastzip` | 76.1 | 1253.0 | — |
| enwik8 | LZ4 (fastest) compress | `fastzip` | 98.0 | 973.2 | 63.39 MB (66.47%) |
| enwik8 | LZ4 (fastest) extract | `fastzip` | 83.9 | 1136.7 | — |
| enwik8 | LZ4 (fastest) test | `fastzip` | 73.8 | 1291.7 | — |
| enwik8 | LZ4 (normal) compress | `fastzip` | 208.2 | 458.1 | 40.44 MB (42.41%) |
| enwik8 | LZ4 (normal) extract | `fastzip` | 81.4 | 1172.0 | — |
| enwik8 | LZ4 (normal) test | `fastzip` | 72.2 | 1320.3 | — |
| enwik8 | 7Z (normal) compress | `fastzip` | 23205.7 | 4.1 | 24.87 MB (26.08%) |
| enwik8 | 7Z (normal) extract | `fastzip` | 486.5 | 196.0 | — |
| enwik8 | 7Z (normal) test | `fastzip` | 504.9 | 188.9 | — |
| enwik8 | XZ (normal) compress | `fastzip` | 18189.3 | 5.2 | 24.87 MB (26.08%) |
| enwik8 | XZ (normal) extract | `fastzip` | 391.2 | 243.8 | — |
| enwik8 | XZ (normal) test | `fastzip` | 368.3 | 258.9 | — |
| enwik8 | BZ2 (normal) compress | `fastzip` | 408.7 | 233.4 | 27.87 MB (29.22%) |
| enwik8 | BZ2 (normal) extract | `fastzip` | 234.3 | 407.1 | — |
| enwik8 | BZ2 (normal) test | `fastzip` | 205.0 | 465.2 | — |
| enwik8 | ZIP (mx=5) compress | `7z` | 8043.0 | 11.9 | 33.56 MB (35.19%) |
| enwik8 | ZIP (mx=5) extract | `7z` | 449.1 | 212.3 | — |
| enwik8 | ZIP (mx=5) test | `7z` | 423.5 | 225.2 | — |
| enwik8 | 7Z (mx=5) compress | `7z` | 38124.5 | 2.5 | 24.22 MB (25.40%) |
| enwik8 | 7Z (mx=5) extract | `7z` | 720.4 | 132.4 | — |
| enwik8 | 7Z (mx=5) test | `7z` | 732.8 | 130.1 | — |
| enwik8 | GZ (mx=5) compress | `7z` | 7979.6 | 12.0 | 33.56 MB (35.19%) |
| enwik8 | GZ (mx=5) extract | `7z` | 450.7 | 211.6 | — |
| enwik8 | GZ (mx=5) test | `7z` | 422.6 | 225.7 | — |
| enwik8 | BZ2 (mx=5) compress | `7z` | 540.6 | 176.4 | 27.67 MB (29.01%) |
| enwik8 | BZ2 (mx=5) extract | `7z` | 1090.0 | 87.5 | — |
| enwik8 | BZ2 (mx=5) test | `7z` | 964.6 | 98.9 | — |
| enwik8 | XZ (mx=5) compress | `7z` | 38908.3 | 2.5 | 24.22 MB (25.40%) |
| enwik8 | XZ (mx=5) extract | `7z` | 694.6 | 137.3 | — |
| enwik8 | XZ (mx=5) test | `7z` | 663.6 | 143.7 | — |
| enwik8 | Ext 7Z (7z-made) extract | `fastzip` | 702.9 | 135.7 | — |
| enwik8 | Ext 7Z (7z-made) test | `fastzip` | 697.2 | 136.8 | — |
| enwik8 | Ext .gz (7z-made) extract | `fastzip` | 124.3 | 767.2 | — |
| enwik8 | Ext .gz (7z-made) test | `fastzip` | 95.9 | 994.1 | — |
| enwik8 | ZST (-T0 -1) compress | `zstd` | 67.2 | 1419.0 | 38.79 MB (40.68%) |
| enwik8 | ZST (-T0 -1) extract | `zstd` | 94.4 | 1010.2 | — |
| enwik8 | ZST (-T0 -1) test | `zstd` | 89.5 | 1065.6 | — |
| enwik8 | ZST (-T0 -3) compress | `zstd` | 88.6 | 1076.3 | 33.80 MB (35.45%) |
| enwik8 | ZST (-T0 -3) extract | `zstd` | 115.7 | 824.4 | — |
| enwik8 | ZST (-T0 -3) test | `zstd` | 108.0 | 883.1 | — |
| enwik8 | ZST (-T0 -6) compress | `zstd` | 165.5 | 576.2 | 31.16 MB (32.67%) |
| enwik8 | ZST (-T0 -6) extract | `zstd` | 113.5 | 840.4 | — |
| enwik8 | ZST (-T0 -6) test | `zstd` | 115.0 | 828.9 | — |
| enwik8 | LZ4 (-1) compress | `lz4` | 72.2 | 1321.7 | 54.36 MB (57.00%) |
| enwik8 | LZ4 (-1) extract | `lz4` | 55.6 | 1715.4 | — |
| enwik8 | LZ4 (-1) test | `lz4` | 49.8 | 1916.2 | — |
| enwik8 | LZ4 (-9 HC) compress | `lz4` | 226.7 | 420.6 | 40.32 MB (42.28%) |
| enwik8 | LZ4 (-9 HC) extract | `lz4` | 58.0 | 1643.9 | — |
| enwik8 | LZ4 (-9 HC) test | `lz4` | 54.2 | 1758.1 | — |
| Small 2K | ZIP (normal) compress | `fastzip` | 74.7 | 109.9 | 1.00 MB (12.15%) |
| Small 2K | ZIP (normal) extract | `fastzip` | 320.7 | 25.6 | — |
| Small 2K | ZIP (normal) test | `fastzip` | 49.2 | 166.8 | — |
| Small 2K | 7Z (normal) compress | `fastzip` | 188.7 | 43.5 | 0.12 MB (1.51%) |
| Small 2K | 7Z (normal) extract | `fastzip` | 260.6 | 31.5 | — |
| Small 2K | 7Z (normal) test | `fastzip` | 59.1 | 139.0 | — |
| Small 2K | TAR.GZ (normal) compress | `fastzip` | 133.1 | 61.7 | 0.63 MB (7.70%) |
| Small 2K | TAR.GZ (normal) extract | `fastzip` | 275.6 | 29.8 | — |
| Small 2K | TAR.GZ (normal) test | `fastzip` | 53.5 | 153.4 | — |
| Small 2K | TAR.ZST (normal) compress | `fastzip` | 129.2 | 63.6 | 0.23 MB (2.84%) |
| Small 2K | TAR.ZST (normal) extract | `fastzip` | 265.3 | 31.0 | — |
| Small 2K | TAR.ZST (normal) test | `fastzip` | 50.2 | 163.5 | — |
| Small 2K | TAR (store) compress | `fastzip` | 125.7 | 65.3 | 9.69 MB (117.97%) |
| Small 2K | TAR (store) extract | `fastzip` | 419.3 | 19.6 | — |
| Small 2K | TAR (store) test | `fastzip` | 48.9 | 167.9 | — |
| Small 2K | ZIP (mx=5) compress | `7z` | 170.2 | 48.2 | 1.11 MB (13.49%) |
| Small 2K | ZIP (mx=5) extract | `7z` | 1172.5 | 7.0 | — |
| Small 2K | 7Z (mx=5) compress | `7z` | 164.2 | 50.0 | 0.10 MB (1.25%) |
| Small 2K | 7Z (mx=5) extract | `7z` | 983.1 | 8.4 | — |
| Small 2K | ZIP (normal) compress | `bz` | 278.3 | 29.5 | 1.07 MB (12.99%) |
| Small 2K | ZIP (normal) extract | `bz` | 886.9 | 9.3 | — |
| 512M Stream | ZIP (fastest) compress | `fastzip` | 321.1 | 1594.8 | 171.22 MB (33.44%) |
| 512M Stream | ZIP (fastest) extract | `fastzip` | 244.9 | 2090.8 | — |
| 512M Stream | ZIP (fastest) test | `fastzip` | 126.7 | 4041.6 | — |
| 512M Stream | ZIP (normal) compress | `fastzip` | 361.8 | 1415.3 | 116.97 MB (22.85%) |
| 512M Stream | ZIP (normal) extract | `fastzip` | 220.5 | 2322.5 | — |
| 512M Stream | ZIP (normal) test | `fastzip` | 123.7 | 4138.8 | — |
| 512M Stream | GZ (fastest) compress | `fastzip` | 598.7 | 855.2 | 171.25 MB (33.45%) |
| 512M Stream | GZ (fastest) extract | `fastzip` | 272.2 | 1881.1 | — |
| 512M Stream | GZ (fastest) test | `fastzip` | 193.4 | 2647.7 | — |
| 512M Stream | GZ (normal) compress | `fastzip` | 418.2 | 1224.4 | 117.01 MB (22.85%) |
| 512M Stream | GZ (normal) extract | `fastzip` | 233.4 | 2193.4 | — |
| 512M Stream | GZ (normal) test | `fastzip` | 125.5 | 4078.8 | — |
| 512M Stream | ZST (fastest) compress | `fastzip` | 157.5 | 3251.4 | 5.67 MB (1.11%) |
| 512M Stream | ZST (fastest) extract | `fastzip` | 168.3 | 3042.1 | — |
| 512M Stream | ZST (fastest) test | `fastzip` | 83.8 | 6106.7 | — |
| 512M Stream | ZST (normal) compress | `fastzip` | 159.4 | 3211.9 | 2.94 MB (0.57%) |
| 512M Stream | ZST (normal) extract | `fastzip` | 158.7 | 3226.7 | — |
| 512M Stream | ZST (normal) test | `fastzip` | 107.2 | 4775.0 | — |
| 512M Stream | LZ4 (fastest) compress | `fastzip` | 281.2 | 1820.8 | 181.37 MB (35.42%) |
| 512M Stream | LZ4 (fastest) extract | `fastzip` | 180.1 | 2842.2 | — |
| 512M Stream | LZ4 (fastest) test | `fastzip` | 108.0 | 4740.5 | — |
| 512M Stream | LZ4 (normal) compress | `fastzip` | 556.3 | 920.4 | 151.49 MB (29.59%) |
| 512M Stream | LZ4 (normal) extract | `fastzip` | 174.5 | 2933.7 | — |
| 512M Stream | LZ4 (normal) test | `fastzip` | 104.6 | 4892.9 | — |
| 512M Stream | Checksum BLAKE3 | `fastzip` | 159.9 | 3201.1 | — |
| 512M Stream | Checksum SHA256 | `fastzip` | 300.9 | 1701.4 | — |
| 512M Stream | Checksum CRC32 | `fastzip` | 148.8 | 3441.1 | — |
| 512M Stream | Ext .gz (7z-made) extract | `fastzip` | 407.0 | 1257.9 | — |
| 512M Stream | Ext .gz (7z-made) test | `fastzip` | 292.1 | 1752.6 | — |
| 512M Stream | Ext .gz (7z-made) extract | `7z` | 1278.0 | 400.6 | — |
| 512M Stream | Ext .gz (7z-made) test | `7z` | 1141.0 | 448.7 | — |
| 512M Stream | Ext .zip (7z-made) extract | `fastzip` | 576.8 | 887.7 | — |
| 512M Stream | Ext .zip (7z-made) test | `fastzip` | 297.5 | 1721.1 | — |
| 512M Stream | Ext .zip (7z-made) extract | `7z` | 1268.3 | 403.7 | — |
| 512M Stream | Ext .zip (7z-made) test | `7z` | 1135.4 | 451.0 | — |
| 512M Stream | ZST (-T0 -3) compress | `zstd` | 154.4 | 3315.6 | 0.45 MB (0.09%) |
| 512M Stream | ZST (-T0 -3) extract | `zstd` | 274.4 | 1866.2 | — |
| 512M Stream | ZST (-T0 -3) test | `zstd` | 76.7 | 6674.9 | — |
| 512M Stream | LZ4 (-1) compress | `lz4` | 336.2 | 1523.1 | 180.80 MB (35.31%) |
| 512M Stream | LZ4 (-1) extract | `lz4` | 271.5 | 1885.5 | — |
| 512M Stream | LZ4 (-1) test | `lz4` | 184.0 | 2782.6 | — |

#### 2. GitHub Actions CI — Linux (`ubuntu-latest` · `x86_64`, 4T)

- `ENV: OS=Linux 7.0.0-1020-azure x86_64 threads=4 cli=/home/runner/work/fastZIP/fastZIP/target/release/fastzip-cli`

| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |
| :--- | :--- | :--- | ---: | ---: | :--- |
| Silesia Dir | ZIP (fastest) compress | `fastzip` | 268.5 | 752.8 | 91.58 MB (45.31%) |
| Silesia Dir | ZIP (fastest) extract | `fastzip` | 125.3 | 1613.3 | — |
| Silesia Dir | ZIP (normal) compress | `fastzip` | 940.0 | 215.0 | 66.74 MB (33.02%) |
| Silesia Dir | ZIP (normal) extract | `fastzip` | 125.7 | 1608.2 | — |
| Silesia Dir | ZIP (ultra) compress | `fastzip` | 13411.0 | 15.1 | 64.29 MB (31.81%) |
| Silesia Dir | ZIP (ultra) extract | `fastzip` | 136.1 | 1485.2 | — |
| Silesia Dir | 7Z (fastest) compress | `fastzip` | 3392.6 | 59.6 | 58.10 MB (28.74%) |
| Silesia Dir | 7Z (fastest) extract | `fastzip` | 839.7 | 240.7 | — |
| Silesia Dir | 7Z (normal) compress | `fastzip` | 22719.6 | 8.9 | 51.33 MB (25.40%) |
| Silesia Dir | 7Z (normal) extract | `fastzip` | 800.9 | 252.4 | — |
| Silesia Dir | 7Z (normal) test | `fastzip` | 701.6 | 288.1 | — |
| Silesia Dir | TAR.ZST (fastest) compress | `fastzip` | 209.3 | 965.5 | 69.93 MB (34.60%) |
| Silesia Dir | TAR.ZST (fastest) extract | `fastzip` | 92.4 | 2186.7 | — |
| Silesia Dir | TAR.ZST (normal) compress | `fastzip` | 845.5 | 239.0 | 58.61 MB (29.00%) |
| Silesia Dir | TAR.ZST (normal) extract | `fastzip` | 100.2 | 2016.9 | — |
| Silesia Dir | TAR.LZ4 (fastest) compress | `fastzip` | 133.5 | 1514.5 | 104.04 MB (51.47%) |
| Silesia Dir | TAR.LZ4 (fastest) extract | `fastzip` | 99.5 | 2031.4 | — |
| Silesia Dir | TAR.LZ4 (normal) compress | `fastzip` | 1341.0 | 150.7 | 74.86 MB (37.04%) |
| Silesia Dir | TAR.LZ4 (normal) extract | `fastzip` | 95.0 | 2126.5 | — |
| Silesia Dir | TAR.GZ (fastest) compress | `fastzip` | 229.1 | 882.4 | 91.46 MB (45.25%) |
| Silesia Dir | TAR.GZ (fastest) extract | `fastzip` | 143.4 | 1409.3 | — |
| Silesia Dir | TAR.GZ (normal) compress | `fastzip` | 954.8 | 211.7 | 65.80 MB (32.55%) |
| Silesia Dir | TAR.GZ (normal) extract | `fastzip` | 130.6 | 1548.2 | — |
| Silesia Dir | TAR.BZ2 (normal) compress | `fastzip` | 3285.2 | 61.5 | 52.35 MB (25.90%) |
| Silesia Dir | TAR.BZ2 (normal) extract | `fastzip` | 387.3 | 521.9 | — |
| Silesia Dir | TAR.XZ (normal) compress | `fastzip` | 29416.3 | 6.9 | 47.50 MB (23.50%) |
| Silesia Dir | TAR.XZ (normal) extract | `fastzip` | 642.7 | 314.5 | — |
| Silesia Dir | ZIP (mx=5) compress | `7z` | 7977.6 | 25.3 | 62.60 MB (30.97%) |
| Silesia Dir | ZIP (mx=5) extract | `7z` | 819.7 | 246.6 | — |
| Silesia Dir | ZIP (mx=5) test | `7z` | 757.7 | 266.8 | — |
| Silesia Dir | 7Z (mx=5) compress | `7z` | 26599.0 | 7.6 | 47.30 MB (23.40%) |
| Silesia Dir | 7Z (mx=5) extract | `7z` | 1100.5 | 183.7 | — |
| Silesia Dir | 7Z (mx=5) test | `7z` | 1058.3 | 191.0 | — |
| Silesia Dir | Ext ZIP (7z-made) extract | `fastzip` | 133.2 | 1517.2 | — |
| Silesia Dir | Ext ZIP (7z-made) test | `fastzip` | 112.2 | 1800.7 | — |
| Silesia Dir | Ext 7Z (7z-made) extract | `fastzip` | 989.4 | 204.3 | — |
| Silesia Dir | Ext 7Z (7z-made) test | `fastzip` | 954.7 | 211.7 | — |
| silesia.tar | ZIP (fastest) compress | `fastzip` | 235.8 | 857.1 | 91.43 MB (45.23%) |
| silesia.tar | ZIP (fastest) extract | `fastzip` | 137.9 | 1466.2 | — |
| silesia.tar | ZIP (fastest) test | `fastzip` | 128.4 | 1574.8 | — |
| silesia.tar | ZIP (normal) compress | `fastzip` | 1001.7 | 201.8 | 65.74 MB (32.52%) |
| silesia.tar | ZIP (normal) extract | `fastzip` | 120.8 | 1674.0 | — |
| silesia.tar | ZIP (normal) test | `fastzip` | 110.6 | 1828.3 | — |
| silesia.tar | GZ (fastest) compress | `fastzip` | 230.2 | 878.0 | 91.46 MB (45.25%) |
| silesia.tar | GZ (fastest) extract | `fastzip` | 132.2 | 1528.9 | — |
| silesia.tar | GZ (fastest) test | `fastzip` | 128.0 | 1579.3 | — |
| silesia.tar | GZ (normal) compress | `fastzip` | 955.3 | 211.6 | 65.81 MB (32.55%) |
| silesia.tar | GZ (normal) extract | `fastzip` | 120.0 | 1684.6 | — |
| silesia.tar | GZ (normal) test | `fastzip` | 109.3 | 1849.6 | — |
| silesia.tar | ZST (fastest) compress | `fastzip` | 213.7 | 945.9 | 69.92 MB (34.59%) |
| silesia.tar | ZST (fastest) extract | `fastzip` | 82.4 | 2453.6 | — |
| silesia.tar | ZST (fastest) test | `fastzip` | 75.6 | 2675.3 | — |
| silesia.tar | ZST (normal) compress | `fastzip` | 862.3 | 234.4 | 58.60 MB (28.99%) |
| silesia.tar | ZST (normal) extract | `fastzip` | 95.7 | 2112.3 | — |
| silesia.tar | ZST (normal) test | `fastzip` | 85.4 | 2367.6 | — |
| silesia.tar | LZ4 (fastest) compress | `fastzip` | 129.6 | 1560.2 | 104.05 MB (51.47%) |
| silesia.tar | LZ4 (fastest) extract | `fastzip` | 50.9 | 3969.3 | — |
| silesia.tar | LZ4 (fastest) test | `fastzip` | 35.2 | 5749.5 | — |
| silesia.tar | LZ4 (normal) compress | `fastzip` | 1368.4 | 147.7 | 74.87 MB (37.03%) |
| silesia.tar | LZ4 (normal) extract | `fastzip` | 48.9 | 4132.4 | — |
| silesia.tar | LZ4 (normal) test | `fastzip` | 32.2 | 6274.3 | — |
| silesia.tar | BZ2 (normal) compress | `fastzip` | 3093.6 | 65.3 | 52.35 MB (25.90%) |
| silesia.tar | BZ2 (normal) extract | `fastzip` | 373.5 | 541.2 | — |
| silesia.tar | BZ2 (normal) test | `fastzip` | 360.9 | 560.1 | — |
| silesia.tar | XZ (normal) compress | `fastzip` | 26371.2 | 7.7 | 47.54 MB (23.52%) |
| silesia.tar | XZ (normal) extract | `fastzip` | 548.7 | 368.4 | — |
| silesia.tar | XZ (normal) test | `fastzip` | 535.5 | 377.5 | — |
| silesia.tar | ZIP (mx=5) compress | `7z` | 17541.7 | 11.5 | 62.60 MB (30.97%) |
| silesia.tar | ZIP (mx=5) extract | `7z` | 823.0 | 245.6 | — |
| silesia.tar | ZIP (mx=5) test | `7z` | 760.5 | 265.8 | — |
| silesia.tar | GZ (mx=5) compress | `7z` | 17561.3 | 11.5 | 62.60 MB (30.97%) |
| silesia.tar | GZ (mx=5) extract | `7z` | 821.4 | 246.1 | — |
| silesia.tar | GZ (mx=5) test | `7z` | 762.0 | 265.3 | — |
| silesia.tar | BZ2 (mx=5) compress | `7z` | 5414.3 | 37.3 | 52.07 MB (25.76%) |
| silesia.tar | BZ2 (mx=5) extract | `7z` | 2188.3 | 92.4 | — |
| silesia.tar | BZ2 (mx=5) test | `7z` | 2148.3 | 94.1 | — |
| silesia.tar | XZ (mx=5) compress | `7z` | 26693.4 | 7.6 | 47.31 MB (23.40%) |
| silesia.tar | XZ (mx=5) extract | `7z` | 1053.6 | 191.9 | — |
| silesia.tar | XZ (mx=5) test | `7z` | 1020.8 | 198.0 | — |
| silesia.tar | Ext .zip (7z-made) extract | `fastzip` | 1205.5 | 167.7 | — |
| silesia.tar | Ext .zip (7z-made) test | `fastzip` | 276.7 | 730.6 | — |
| silesia.tar | Ext .gz (7z-made) extract | `fastzip` | 300.4 | 672.9 | — |
| silesia.tar | Ext .gz (7z-made) test | `fastzip` | 276.1 | 732.2 | — |
| silesia.tar | ZST (-T0 -1) compress | `zstd` | 266.8 | 757.8 | 69.86 MB (34.56%) |
| silesia.tar | ZST (-T0 -1) extract | `zstd` | 184.0 | 1098.5 | — |
| silesia.tar | ZST (-T0 -1) test | `zstd` | 169.3 | 1193.9 | — |
| silesia.tar | ZST (-T0 -3) compress | `zstd` | 440.3 | 459.1 | 63.15 MB (31.24%) |
| silesia.tar | ZST (-T0 -3) extract | `zstd` | 197.4 | 1024.1 | — |
| silesia.tar | ZST (-T0 -3) test | `zstd` | 185.5 | 1090.0 | — |
| silesia.tar | ZST (-T0 -6) compress | `zstd` | 1112.7 | 181.7 | 58.51 MB (28.94%) |
| silesia.tar | ZST (-T0 -6) extract | `zstd` | 195.9 | 1031.7 | — |
| silesia.tar | ZST (-T0 -6) test | `zstd` | 180.8 | 1117.8 | — |
| silesia.tar | LZ4 (-1) compress | `lz4` | 168.8 | 1197.5 | 96.25 MB (47.62%) |
| silesia.tar | LZ4 (-1) extract | `lz4` | 103.0 | 1963.3 | — |
| silesia.tar | LZ4 (-1) test | `lz4` | 93.3 | 2166.4 | — |
| silesia.tar | LZ4 (-9 HC) compress | `lz4` | 2390.4 | 84.6 | 74.39 MB (36.80%) |
| silesia.tar | LZ4 (-9 HC) extract | `lz4` | 97.2 | 2078.8 | — |
| silesia.tar | LZ4 (-9 HC) test | `lz4` | 95.3 | 2121.1 | — |
| silesia.tar | GZ (-6) compress | `pigz` | 2104.8 | 96.0 | 65.08 MB (32.20%) |
| silesia.tar | GZ (-6) extract | `pigz` | 601.6 | 336.0 | — |
| silesia.tar | GZ (-6) test | `pigz` | 590.7 | 342.2 | — |
| silesia.tar | GZ (-6) compress | `gzip` | 6918.5 | 29.2 | 65.08 MB (32.19%) |
| silesia.tar | GZ (-6) extract | `gzip` | 639.0 | 316.3 | — |
| silesia.tar | GZ (-6) test | `gzip` | 575.3 | 351.4 | — |
| silesia.tar | Ext .gz (7z-made) extract | `pigz` | 588.8 | 343.3 | — |
| silesia.tar | Ext .gz (7z-made) extract | `gzip` | 640.8 | 315.5 | — |
| enwik8 | ZIP (fastest) compress | `fastzip` | 148.7 | 641.3 | 50.77 MB (53.24%) |
| enwik8 | ZIP (fastest) extract | `fastzip` | 94.6 | 1007.6 | — |
| enwik8 | ZIP (fastest) test | `fastzip` | 89.7 | 1062.8 | — |
| enwik8 | ZIP (normal) compress | `fastzip` | 531.4 | 179.5 | 35.18 MB (36.89%) |
| enwik8 | ZIP (normal) extract | `fastzip` | 77.6 | 1228.2 | — |
| enwik8 | ZIP (normal) test | `fastzip` | 73.6 | 1295.8 | — |
| enwik8 | ZIP (ultra) compress | `fastzip` | 1027.6 | 92.8 | 34.80 MB (36.49%) |
| enwik8 | ZIP (ultra) extract | `fastzip` | 524.1 | 182.0 | — |
| enwik8 | ZIP (ultra) test | `fastzip` | 163.1 | 584.9 | — |
| enwik8 | GZ (fastest) compress | `fastzip` | 142.7 | 668.1 | 50.79 MB (53.26%) |
| enwik8 | GZ (fastest) extract | `fastzip` | 87.9 | 1085.4 | — |
| enwik8 | GZ (fastest) test | `fastzip` | 85.4 | 1116.4 | — |
| enwik8 | GZ (normal) compress | `fastzip` | 525.7 | 181.4 | 35.22 MB (36.93%) |
| enwik8 | GZ (normal) extract | `fastzip` | 75.5 | 1262.3 | — |
| enwik8 | GZ (normal) test | `fastzip` | 72.1 | 1322.1 | — |
| enwik8 | ZST (fastest) compress | `fastzip` | 134.7 | 708.1 | 38.81 MB (40.69%) |
| enwik8 | ZST (fastest) extract | `fastzip` | 50.9 | 1873.3 | — |
| enwik8 | ZST (fastest) test | `fastzip` | 42.3 | 2255.7 | — |
| enwik8 | ZST (normal) compress | `fastzip` | 510.9 | 186.7 | 31.23 MB (32.75%) |
| enwik8 | ZST (normal) extract | `fastzip` | 62.2 | 1533.4 | — |
| enwik8 | ZST (normal) test | `fastzip` | 54.9 | 1737.7 | — |
| enwik8 | LZ4 (fastest) compress | `fastzip` | 80.7 | 1181.6 | 63.39 MB (66.47%) |
| enwik8 | LZ4 (fastest) extract | `fastzip` | 31.4 | 3041.7 | — |
| enwik8 | LZ4 (fastest) test | `fastzip` | 20.5 | 4660.1 | — |
| enwik8 | LZ4 (normal) compress | `fastzip` | 818.7 | 116.5 | 40.44 MB (42.41%) |
| enwik8 | LZ4 (normal) extract | `fastzip` | 29.8 | 3195.0 | — |
| enwik8 | LZ4 (normal) test | `fastzip` | 21.4 | 4462.8 | — |
| enwik8 | 7Z (normal) compress | `fastzip` | 28778.4 | 3.3 | 24.87 MB (26.08%) |
| enwik8 | 7Z (normal) extract | `fastzip` | 576.8 | 165.3 | — |
| enwik8 | 7Z (normal) test | `fastzip` | 524.9 | 181.7 | — |
| enwik8 | XZ (normal) compress | `fastzip` | 22248.8 | 4.3 | 24.87 MB (26.08%) |
| enwik8 | XZ (normal) extract | `fastzip` | 418.8 | 227.7 | — |
| enwik8 | XZ (normal) test | `fastzip` | 394.2 | 242.0 | — |
| enwik8 | BZ2 (normal) compress | `fastzip` | 1666.3 | 57.2 | 27.87 MB (29.22%) |
| enwik8 | BZ2 (normal) extract | `fastzip` | 172.7 | 552.2 | — |
| enwik8 | BZ2 (normal) test | `fastzip` | 170.5 | 559.5 | — |
| enwik8 | ZIP (mx=5) compress | `7z` | 9583.0 | 10.0 | 33.56 MB (35.19%) |
| enwik8 | ZIP (mx=5) extract | `7z` | 491.3 | 194.1 | — |
| enwik8 | ZIP (mx=5) test | `7z` | 461.8 | 206.5 | — |
| enwik8 | 7Z (mx=5) compress | `7z` | 45406.6 | 2.1 | 24.22 MB (25.40%) |
| enwik8 | 7Z (mx=5) extract | `7z` | 868.4 | 109.8 | — |
| enwik8 | 7Z (mx=5) test | `7z` | 878.6 | 108.5 | — |
| enwik8 | GZ (mx=5) compress | `7z` | 9613.2 | 9.9 | 33.56 MB (35.19%) |
| enwik8 | GZ (mx=5) extract | `7z` | 494.2 | 193.0 | — |
| enwik8 | GZ (mx=5) test | `7z` | 462.1 | 206.4 | — |
| enwik8 | BZ2 (mx=5) compress | `7z` | 2424.5 | 39.3 | 27.67 MB (29.01%) |
| enwik8 | BZ2 (mx=5) extract | `7z` | 1058.8 | 90.1 | — |
| enwik8 | BZ2 (mx=5) test | `7z` | 1042.4 | 91.5 | — |
| enwik8 | XZ (mx=5) compress | `7z` | 50315.7 | 1.9 | 24.22 MB (25.40%) |
| enwik8 | XZ (mx=5) extract | `7z` | 904.9 | 105.4 | — |
| enwik8 | XZ (mx=5) test | `7z` | 849.0 | 112.3 | — |
| enwik8 | Ext 7Z (7z-made) extract | `fastzip` | 846.4 | 112.7 | — |
| enwik8 | Ext 7Z (7z-made) test | `fastzip` | 789.2 | 120.8 | — |
| enwik8 | Ext .gz (7z-made) extract | `fastzip` | 171.1 | 557.3 | — |
| enwik8 | Ext .gz (7z-made) test | `fastzip` | 162.0 | 588.7 | — |
| enwik8 | ZST (-T0 -1) compress | `zstd` | 165.6 | 576.0 | 38.79 MB (40.68%) |
| enwik8 | ZST (-T0 -1) extract | `zstd` | 91.3 | 1044.1 | — |
| enwik8 | ZST (-T0 -1) test | `zstd` | 83.2 | 1146.6 | — |
| enwik8 | ZST (-T0 -3) compress | `zstd` | 286.3 | 333.1 | 33.80 MB (35.45%) |
| enwik8 | ZST (-T0 -3) extract | `zstd` | 111.7 | 854.0 | — |
| enwik8 | ZST (-T0 -3) test | `zstd` | 100.2 | 952.2 | — |
| enwik8 | ZST (-T0 -6) compress | `zstd` | 653.5 | 145.9 | 31.16 MB (32.67%) |
| enwik8 | ZST (-T0 -6) extract | `zstd` | 107.0 | 891.1 | — |
| enwik8 | ZST (-T0 -6) test | `zstd` | 99.0 | 963.5 | — |
| enwik8 | LZ4 (-1) compress | `lz4` | 105.9 | 900.3 | 54.63 MB (57.29%) |
| enwik8 | LZ4 (-1) extract | `lz4` | 52.2 | 1827.2 | — |
| enwik8 | LZ4 (-1) test | `lz4` | 51.4 | 1855.1 | — |
| enwik8 | LZ4 (-9 HC) compress | `lz4` | 1213.5 | 78.6 | 40.32 MB (42.28%) |
| enwik8 | LZ4 (-9 HC) extract | `lz4` | 59.9 | 1593.1 | — |
| enwik8 | LZ4 (-9 HC) test | `lz4` | 53.7 | 1776.0 | — |
| enwik8 | GZ (-6) compress | `pigz` | 1286.9 | 74.1 | 34.87 MB (36.56%) |
| enwik8 | GZ (-6) extract | `pigz` | 360.7 | 264.4 | — |
| enwik8 | GZ (-6) test | `pigz` | 349.2 | 273.1 | — |
| enwik8 | GZ (-6) compress | `gzip` | 4248.3 | 22.4 | 34.83 MB (36.52%) |
| enwik8 | GZ (-6) extract | `gzip` | 371.2 | 256.9 | — |
| enwik8 | GZ (-6) test | `gzip` | 335.9 | 283.9 | — |
| Small 2K | ZIP (normal) compress | `fastzip` | 38.3 | 214.7 | 1.00 MB (12.15%) |
| Small 2K | ZIP (normal) extract | `fastzip` | 51.0 | 160.9 | — |
| Small 2K | ZIP (normal) test | `fastzip` | 6.8 | 1204.8 | — |
| Small 2K | 7Z (normal) compress | `fastzip` | 125.3 | 65.6 | 0.13 MB (1.57%) |
| Small 2K | 7Z (normal) extract | `fastzip` | 38.1 | 215.3 | — |
| Small 2K | 7Z (normal) test | `fastzip` | 13.5 | 608.4 | — |
| Small 2K | TAR.GZ (normal) compress | `fastzip` | 72.8 | 112.9 | 0.63 MB (7.68%) |
| Small 2K | TAR.GZ (normal) extract | `fastzip` | 34.8 | 236.3 | — |
| Small 2K | TAR.GZ (normal) test | `fastzip` | 7.3 | 1131.1 | — |
| Small 2K | TAR.ZST (normal) compress | `fastzip` | 77.9 | 105.5 | 0.23 MB (2.83%) |
| Small 2K | TAR.ZST (normal) extract | `fastzip` | 29.4 | 279.1 | — |
| Small 2K | TAR.ZST (normal) test | `fastzip` | 7.1 | 1156.1 | — |
| Small 2K | TAR (store) compress | `fastzip` | 29.1 | 282.6 | 9.69 MB (117.97%) |
| Small 2K | TAR (store) extract | `fastzip` | 42.9 | 191.6 | — |
| Small 2K | TAR (store) test | `fastzip` | 4.1 | 1989.9 | — |
| Small 2K | ZIP (mx=5) compress | `7z` | 151.2 | 54.3 | 1.11 MB (13.49%) |
| Small 2K | ZIP (mx=5) extract | `7z` | 82.1 | 100.0 | — |
| Small 2K | 7Z (mx=5) compress | `7z` | 98.9 | 83.0 | 0.10 MB (1.26%) |
| Small 2K | 7Z (mx=5) extract | `7z` | 68.7 | 119.6 | — |

#### 3. GitHub Actions CI — macOS (`macos-latest` · `Apple Silicon arm64`, 3T)

- `ENV: OS=Darwin 25.6.0 arm64 threads=3 cli=/Users/runner/work/fastZIP/fastZIP/target/release/fastzip-cli`

| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |
| :--- | :--- | :--- | ---: | ---: | :--- |
| Silesia Dir | ZIP (fastest) compress | `fastzip` | 603.9 | 334.7 | 91.58 MB (45.31%) |
| Silesia Dir | ZIP (fastest) extract | `fastzip` | 672.7 | 300.5 | — |
| Silesia Dir | ZIP (normal) compress | `fastzip` | 1805.9 | 111.9 | 66.74 MB (33.02%) |
| Silesia Dir | ZIP (normal) extract | `fastzip` | 329.3 | 613.8 | — |
| Silesia Dir | ZIP (ultra) compress | `fastzip` | 20027.0 | 10.1 | 64.29 MB (31.81%) |
| Silesia Dir | ZIP (ultra) extract | `fastzip` | 321.9 | 627.9 | — |
| Silesia Dir | 7Z (fastest) compress | `fastzip` | 5890.2 | 34.3 | 58.10 MB (28.74%) |
| Silesia Dir | 7Z (fastest) extract | `fastzip` | 2171.2 | 93.1 | — |
| Silesia Dir | 7Z (normal) compress | `fastzip` | 47606.8 | 4.2 | 51.33 MB (25.40%) |
| Silesia Dir | 7Z (normal) extract | `fastzip` | 1942.4 | 104.1 | — |
| Silesia Dir | 7Z (normal) test | `fastzip` | 986.3 | 204.9 | — |
| Silesia Dir | TAR.ZST (fastest) compress | `fastzip` | 232.1 | 870.8 | 69.93 MB (34.60%) |
| Silesia Dir | TAR.ZST (fastest) extract | `fastzip` | 122.0 | 1657.3 | — |
| Silesia Dir | TAR.ZST (normal) compress | `fastzip` | 948.9 | 213.0 | 58.61 MB (29.00%) |
| Silesia Dir | TAR.ZST (normal) extract | `fastzip` | 224.6 | 899.7 | — |
| Silesia Dir | TAR.LZ4 (fastest) compress | `fastzip` | 164.0 | 1232.8 | 104.04 MB (51.47%) |
| Silesia Dir | TAR.LZ4 (fastest) extract | `fastzip` | 206.7 | 978.1 | — |
| Silesia Dir | TAR.LZ4 (normal) compress | `fastzip` | 2053.5 | 98.4 | 74.86 MB (37.04%) |
| Silesia Dir | TAR.LZ4 (normal) extract | `fastzip` | 155.5 | 1300.2 | — |
| Silesia Dir | TAR.GZ (fastest) compress | `fastzip` | 288.3 | 701.0 | 91.46 MB (45.25%) |
| Silesia Dir | TAR.GZ (fastest) extract | `fastzip` | 210.7 | 959.4 | — |
| Silesia Dir | TAR.GZ (normal) compress | `fastzip` | 1160.6 | 174.2 | 65.80 MB (32.55%) |
| Silesia Dir | TAR.GZ (normal) extract | `fastzip` | 249.3 | 810.8 | — |
| Silesia Dir | TAR.BZ2 (normal) compress | `fastzip` | 3859.7 | 52.4 | 52.35 MB (25.90%) |
| Silesia Dir | TAR.BZ2 (normal) extract | `fastzip` | 1054.4 | 191.7 | — |
| Silesia Dir | TAR.XZ (normal) compress | `fastzip` | 45071.6 | 4.5 | 47.50 MB (23.50%) |
| Silesia Dir | TAR.XZ (normal) extract | `fastzip` | 1085.3 | 186.2 | — |
| Silesia Dir | ZIP (mx=5) compress | `7z` | 10625.6 | 19.0 | 62.60 MB (30.97%) |
| Silesia Dir | ZIP (mx=5) extract | `7z` | 1056.2 | 191.4 | — |
| Silesia Dir | ZIP (mx=5) test | `7z` | 748.1 | 270.2 | — |
| Silesia Dir | 7Z (mx=5) compress | `7z` | 57988.3 | 3.5 | 47.28 MB (23.39%) |
| Silesia Dir | 7Z (mx=5) extract | `7z` | 2033.0 | 99.4 | — |
| Silesia Dir | 7Z (mx=5) test | `7z` | 1864.2 | 108.4 | — |
| Silesia Dir | Ext ZIP (7z-made) extract | `fastzip` | 203.0 | 995.5 | — |
| Silesia Dir | Ext ZIP (7z-made) test | `fastzip` | 114.0 | 1772.2 | — |
| Silesia Dir | Ext 7Z (7z-made) extract | `fastzip` | 2263.2 | 89.3 | — |
| Silesia Dir | Ext 7Z (7z-made) test | `fastzip` | 1759.4 | 114.9 | — |
| silesia.tar | ZIP (fastest) compress | `fastzip` | 280.5 | 720.6 | 91.43 MB (45.23%) |
| silesia.tar | ZIP (fastest) extract | `fastzip` | 492.3 | 410.6 | — |
| silesia.tar | ZIP (fastest) test | `fastzip` | 180.4 | 1120.8 | — |
| silesia.tar | ZIP (normal) compress | `fastzip` | 1270.4 | 159.1 | 65.74 MB (32.52%) |
| silesia.tar | ZIP (normal) extract | `fastzip` | 295.9 | 683.1 | — |
| silesia.tar | ZIP (normal) test | `fastzip` | 154.2 | 1311.3 | — |
| silesia.tar | GZ (fastest) compress | `fastzip` | 313.7 | 644.5 | 91.46 MB (45.25%) |
| silesia.tar | GZ (fastest) extract | `fastzip` | 296.7 | 681.2 | — |
| silesia.tar | GZ (fastest) test | `fastzip` | 185.1 | 1092.0 | — |
| silesia.tar | GZ (normal) compress | `fastzip` | 1409.9 | 143.4 | 65.81 MB (32.55%) |
| silesia.tar | GZ (normal) extract | `fastzip` | 379.0 | 533.4 | — |
| silesia.tar | GZ (normal) test | `fastzip` | 155.4 | 1301.2 | — |
| silesia.tar | ZST (fastest) compress | `fastzip` | 260.1 | 777.3 | 69.92 MB (34.59%) |
| silesia.tar | ZST (fastest) extract | `fastzip` | 121.5 | 1663.3 | — |
| silesia.tar | ZST (fastest) test | `fastzip` | 75.7 | 2670.0 | — |
| silesia.tar | ZST (normal) compress | `fastzip` | 955.3 | 211.6 | 58.60 MB (28.99%) |
| silesia.tar | ZST (normal) extract | `fastzip` | 235.5 | 858.3 | — |
| silesia.tar | ZST (normal) test | `fastzip` | 85.8 | 2357.0 | — |
| silesia.tar | LZ4 (fastest) compress | `fastzip` | 176.2 | 1147.2 | 104.05 MB (51.47%) |
| silesia.tar | LZ4 (fastest) extract | `fastzip` | 298.2 | 677.9 | — |
| silesia.tar | LZ4 (fastest) test | `fastzip` | 52.8 | 3827.9 | — |
| silesia.tar | LZ4 (normal) compress | `fastzip` | 1473.8 | 137.2 | 74.87 MB (37.03%) |
| silesia.tar | LZ4 (normal) extract | `fastzip` | 100.5 | 2011.5 | — |
| silesia.tar | LZ4 (normal) test | `fastzip` | 38.4 | 5261.5 | — |
| silesia.tar | BZ2 (normal) compress | `fastzip` | 3718.6 | 54.4 | 52.35 MB (25.90%) |
| silesia.tar | BZ2 (normal) extract | `fastzip` | 957.5 | 211.1 | — |
| silesia.tar | BZ2 (normal) test | `fastzip` | 917.7 | 220.3 | — |
| silesia.tar | XZ (normal) compress | `fastzip` | 50516.0 | 4.0 | 47.54 MB (23.52%) |
| silesia.tar | XZ (normal) extract | `fastzip` | 1213.7 | 166.6 | — |
| silesia.tar | XZ (normal) test | `fastzip` | 945.4 | 213.8 | — |
| silesia.tar | ZIP (mx=5) compress | `7z` | 21731.4 | 9.3 | 62.59 MB (30.96%) |
| silesia.tar | ZIP (mx=5) extract | `7z` | 1182.2 | 171.0 | — |
| silesia.tar | ZIP (mx=5) test | `7z` | 935.0 | 216.2 | — |
| silesia.tar | GZ (mx=5) compress | `7z` | 19982.3 | 10.1 | 62.59 MB (30.96%) |
| silesia.tar | GZ (mx=5) extract | `7z` | 933.6 | 216.5 | — |
| silesia.tar | GZ (mx=5) test | `7z` | 729.7 | 277.0 | — |
| silesia.tar | BZ2 (mx=5) compress | `7z` | 8538.4 | 23.7 | 52.07 MB (25.76%) |
| silesia.tar | BZ2 (mx=5) extract | `7z` | 2862.1 | 70.6 | — |
| silesia.tar | BZ2 (mx=5) test | `7z` | 3008.3 | 67.2 | — |
| silesia.tar | XZ (mx=5) compress | `7z` | 64777.0 | 3.1 | 47.28 MB (23.39%) |
| silesia.tar | XZ (mx=5) extract | `7z` | 2324.1 | 87.0 | — |
| silesia.tar | XZ (mx=5) test | `7z` | 2219.0 | 91.1 | — |
| silesia.tar | Ext .zip (7z-made) extract | `fastzip` | 595.2 | 339.6 | — |
| silesia.tar | Ext .zip (7z-made) test | `fastzip` | 416.3 | 485.5 | — |
| silesia.tar | Ext .gz (7z-made) extract | `fastzip` | 557.2 | 362.8 | — |
| silesia.tar | Ext .gz (7z-made) test | `fastzip` | 411.4 | 491.3 | — |
| silesia.tar | ZST (-T0 -1) compress | `zstd` | 253.8 | 796.5 | 69.86 MB (34.56%) |
| silesia.tar | ZST (-T0 -1) extract | `zstd` | 254.3 | 795.0 | — |
| silesia.tar | ZST (-T0 -1) test | `zstd` | 260.0 | 777.5 | — |
| silesia.tar | ZST (-T0 -3) compress | `zstd` | 471.3 | 428.9 | 63.15 MB (31.24%) |
| silesia.tar | ZST (-T0 -3) extract | `zstd` | 356.8 | 566.6 | — |
| silesia.tar | ZST (-T0 -3) test | `zstd` | 271.2 | 745.4 | — |
| silesia.tar | ZST (-T0 -6) compress | `zstd` | 1080.6 | 187.1 | 58.51 MB (28.94%) |
| silesia.tar | ZST (-T0 -6) extract | `zstd` | 386.8 | 522.6 | — |
| silesia.tar | ZST (-T0 -6) test | `zstd` | 287.7 | 702.6 | — |
| silesia.tar | LZ4 (-1) compress | `lz4` | 244.3 | 827.5 | 95.72 MB (47.35%) |
| silesia.tar | LZ4 (-1) extract | `lz4` | 156.6 | 1291.0 | — |
| silesia.tar | LZ4 (-1) test | `lz4` | 143.8 | 1405.9 | — |
| silesia.tar | LZ4 (-9 HC) compress | `lz4` | 3889.8 | 52.0 | 74.39 MB (36.80%) |
| silesia.tar | LZ4 (-9 HC) extract | `lz4` | 230.9 | 875.3 | — |
| silesia.tar | LZ4 (-9 HC) test | `lz4` | 151.3 | 1336.3 | — |
| silesia.tar | GZ (-6) compress | `pigz` | 3070.8 | 65.8 | 65.08 MB (32.20%) |
| silesia.tar | GZ (-6) extract | `pigz` | 754.4 | 268.0 | — |
| silesia.tar | GZ (-6) test | `pigz` | 546.0 | 370.3 | — |
| silesia.tar | GZ (-6) compress | `gzip` | 7210.0 | 28.0 | 65.07 MB (32.19%) |
| silesia.tar | GZ (-6) extract | `gzip` | 442.5 | 456.8 | — |
| silesia.tar | GZ (-6) test | `gzip` | 342.8 | 589.7 | — |
| silesia.tar | Ext .gz (7z-made) extract | `pigz` | 667.9 | 302.7 | — |
| silesia.tar | Ext .gz (7z-made) extract | `gzip` | 536.7 | 376.6 | — |
| enwik8 | ZIP (fastest) compress | `fastzip` | 219.7 | 434.2 | 50.77 MB (53.24%) |
| enwik8 | ZIP (fastest) extract | `fastzip` | 255.1 | 373.8 | — |
| enwik8 | ZIP (fastest) test | `fastzip` | 156.6 | 609.0 | — |
| enwik8 | ZIP (normal) compress | `fastzip` | 680.2 | 140.2 | 35.18 MB (36.89%) |
| enwik8 | ZIP (normal) extract | `fastzip` | 188.0 | 507.4 | — |
| enwik8 | ZIP (normal) test | `fastzip` | 88.9 | 1072.5 | — |
| enwik8 | ZIP (ultra) compress | `fastzip` | 1485.7 | 64.2 | 34.80 MB (36.49%) |
| enwik8 | ZIP (ultra) extract | `fastzip` | 403.5 | 236.4 | — |
| enwik8 | ZIP (ultra) test | `fastzip` | 242.0 | 394.0 | — |
| enwik8 | GZ (fastest) compress | `fastzip` | 162.3 | 587.4 | 50.79 MB (53.26%) |
| enwik8 | GZ (fastest) extract | `fastzip` | 230.0 | 414.7 | — |
| enwik8 | GZ (fastest) test | `fastzip` | 110.7 | 861.2 | — |
| enwik8 | GZ (normal) compress | `fastzip` | 683.8 | 139.5 | 35.22 MB (36.93%) |
| enwik8 | GZ (normal) extract | `fastzip` | 200.6 | 475.5 | — |
| enwik8 | GZ (normal) test | `fastzip` | 91.1 | 1046.6 | — |
| enwik8 | ZST (fastest) compress | `fastzip` | 171.0 | 557.7 | 38.81 MB (40.69%) |
| enwik8 | ZST (fastest) extract | `fastzip` | 68.7 | 1389.0 | — |
| enwik8 | ZST (fastest) test | `fastzip` | 48.5 | 1966.7 | — |
| enwik8 | ZST (normal) compress | `fastzip` | 749.8 | 127.2 | 31.23 MB (32.75%) |
| enwik8 | ZST (normal) extract | `fastzip` | 92.0 | 1036.9 | — |
| enwik8 | ZST (normal) test | `fastzip` | 65.9 | 1448.1 | — |
| enwik8 | LZ4 (fastest) compress | `fastzip` | 148.4 | 642.6 | 63.39 MB (66.47%) |
| enwik8 | LZ4 (fastest) extract | `fastzip` | 55.6 | 1715.3 | — |
| enwik8 | LZ4 (fastest) test | `fastzip` | 26.6 | 3581.0 | — |
| enwik8 | LZ4 (normal) compress | `fastzip` | 867.8 | 109.9 | 40.44 MB (42.41%) |
| enwik8 | LZ4 (normal) extract | `fastzip` | 42.9 | 2224.8 | — |
| enwik8 | LZ4 (normal) test | `fastzip` | 23.6 | 4046.9 | — |
| enwik8 | 7Z (normal) compress | `fastzip` | 52066.2 | 1.8 | 24.87 MB (26.08%) |
| enwik8 | 7Z (normal) extract | `fastzip` | 866.0 | 110.1 | — |
| enwik8 | 7Z (normal) test | `fastzip` | 872.3 | 109.3 | — |
| enwik8 | XZ (normal) compress | `fastzip` | 41510.8 | 2.3 | 24.87 MB (26.08%) |
| enwik8 | XZ (normal) extract | `fastzip` | 664.3 | 143.6 | — |
| enwik8 | XZ (normal) test | `fastzip` | 560.8 | 170.0 | — |
| enwik8 | BZ2 (normal) compress | `fastzip` | 2159.0 | 44.2 | 27.87 MB (29.22%) |
| enwik8 | BZ2 (normal) extract | `fastzip` | 836.8 | 114.0 | — |
| enwik8 | BZ2 (normal) test | `fastzip` | 605.8 | 157.4 | — |
| enwik8 | ZIP (mx=5) compress | `7z` | 10566.6 | 9.0 | 33.56 MB (35.19%) |
| enwik8 | ZIP (mx=5) extract | `7z` | 557.3 | 171.1 | — |
| enwik8 | ZIP (mx=5) test | `7z` | 449.5 | 212.2 | — |
| enwik8 | 7Z (mx=5) compress | `7z` | 78294.7 | 1.2 | 24.22 MB (25.40%) |
| enwik8 | 7Z (mx=5) extract | `7z` | 1158.0 | 82.4 | — |
| enwik8 | 7Z (mx=5) test | `7z` | 959.3 | 99.4 | — |
| enwik8 | GZ (mx=5) compress | `7z` | 11357.3 | 8.4 | 33.56 MB (35.19%) |
| enwik8 | GZ (mx=5) extract | `7z` | 565.6 | 168.6 | — |
| enwik8 | GZ (mx=5) test | `7z` | 486.0 | 196.2 | — |
| enwik8 | BZ2 (mx=5) compress | `7z` | 4113.4 | 23.2 | 27.67 MB (29.01%) |
| enwik8 | BZ2 (mx=5) extract | `7z` | 2062.0 | 46.3 | — |
| enwik8 | BZ2 (mx=5) test | `7z` | 1715.4 | 55.6 | — |
| enwik8 | XZ (mx=5) compress | `7z` | 73869.7 | 1.3 | 24.22 MB (25.40%) |
| enwik8 | XZ (mx=5) extract | `7z` | 1067.5 | 89.3 | — |
| enwik8 | XZ (mx=5) test | `7z` | 1012.2 | 94.2 | — |
| enwik8 | Ext 7Z (7z-made) extract | `fastzip` | 869.0 | 109.7 | — |
| enwik8 | Ext 7Z (7z-made) test | `fastzip` | 884.5 | 107.8 | — |
| enwik8 | Ext .gz (7z-made) extract | `fastzip` | 218.0 | 437.4 | — |
| enwik8 | Ext .gz (7z-made) test | `fastzip` | 201.6 | 473.2 | — |
| enwik8 | ZST (-T0 -1) compress | `zstd` | 182.3 | 523.0 | 38.79 MB (40.68%) |
| enwik8 | ZST (-T0 -1) extract | `zstd` | 125.8 | 758.2 | — |
| enwik8 | ZST (-T0 -1) test | `zstd` | 111.8 | 852.7 | — |
| enwik8 | ZST (-T0 -3) compress | `zstd` | 253.9 | 375.6 | 33.80 MB (35.45%) |
| enwik8 | ZST (-T0 -3) extract | `zstd` | 171.4 | 556.5 | — |
| enwik8 | ZST (-T0 -3) test | `zstd` | 145.3 | 656.3 | — |
| enwik8 | ZST (-T0 -6) compress | `zstd` | 708.0 | 134.7 | 31.16 MB (32.67%) |
| enwik8 | ZST (-T0 -6) extract | `zstd` | 174.8 | 545.5 | — |
| enwik8 | ZST (-T0 -6) test | `zstd` | 150.7 | 632.7 | — |
| enwik8 | LZ4 (-1) compress | `lz4` | 142.9 | 667.4 | 54.36 MB (57.00%) |
| enwik8 | LZ4 (-1) extract | `lz4` | 78.1 | 1220.6 | — |
| enwik8 | LZ4 (-1) test | `lz4` | 66.5 | 1434.3 | — |
| enwik8 | LZ4 (-9 HC) compress | `lz4` | 1487.7 | 64.1 | 40.32 MB (42.28%) |
| enwik8 | LZ4 (-9 HC) extract | `lz4` | 141.8 | 672.8 | — |
| enwik8 | LZ4 (-9 HC) test | `lz4` | 69.4 | 1374.3 | — |
| enwik8 | GZ (-6) compress | `pigz` | 1559.1 | 61.2 | 34.87 MB (36.56%) |
| enwik8 | GZ (-6) extract | `pigz` | 297.6 | 320.4 | — |
| enwik8 | GZ (-6) test | `pigz` | 342.7 | 278.3 | — |
| enwik8 | GZ (-6) compress | `gzip` | 4161.8 | 22.9 | 34.86 MB (36.55%) |
| enwik8 | GZ (-6) extract | `gzip` | 209.8 | 454.5 | — |
| enwik8 | GZ (-6) test | `gzip` | 190.7 | 500.0 | — |
| Small 2K | ZIP (normal) compress | `fastzip` | 67.6 | 121.5 | 1.00 MB (12.15%) |
| Small 2K | ZIP (normal) extract | `fastzip` | 255.3 | 32.2 | — |
| Small 2K | ZIP (normal) test | `fastzip` | 11.0 | 749.8 | — |
| Small 2K | 7Z (normal) compress | `fastzip` | 186.1 | 44.1 | 0.13 MB (1.64%) |
| Small 2K | 7Z (normal) extract | `fastzip` | 153.9 | 53.3 | — |
| Small 2K | 7Z (normal) test | `fastzip` | 20.1 | 408.8 | — |
| Small 2K | TAR.GZ (normal) compress | `fastzip` | 143.5 | 57.2 | 0.63 MB (7.70%) |
| Small 2K | TAR.GZ (normal) extract | `fastzip` | 209.9 | 39.1 | — |
| Small 2K | TAR.GZ (normal) test | `fastzip` | 10.6 | 774.5 | — |
| Small 2K | TAR.ZST (normal) compress | `fastzip` | 117.0 | 70.2 | 0.23 MB (2.84%) |
| Small 2K | TAR.ZST (normal) extract | `fastzip` | 179.2 | 45.8 | — |
| Small 2K | TAR.ZST (normal) test | `fastzip` | 10.3 | 800.0 | — |
| Small 2K | TAR (store) compress | `fastzip` | 55.5 | 148.0 | 9.69 MB (117.97%) |
| Small 2K | TAR (store) extract | `fastzip` | 225.8 | 36.4 | — |
| Small 2K | TAR (store) test | `fastzip` | 6.8 | 1207.2 | — |
| Small 2K | ZIP (mx=5) compress | `7z` | 201.6 | 40.7 | 1.11 MB (13.49%) |
| Small 2K | ZIP (mx=5) extract | `7z` | 332.7 | 24.7 | — |
| Small 2K | 7Z (mx=5) compress | `7z` | 179.0 | 45.9 | 0.10 MB (1.26%) |
| Small 2K | 7Z (mx=5) extract | `7z` | 318.1 | 25.8 | — |

#### 4. GitHub Actions CI — Windows (`windows-latest` · `Server 2025 AMD64`, 4T)

- `ENV: OS=Windows 2025Server AMD64 threads=4 cli=D:\a\fastZIP\fastZIP\target\release\fastzip-cli.exe`

| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |
| :--- | :--- | :--- | ---: | ---: | :--- |
| Silesia Dir | ZIP (fastest) compress | `fastzip` | 387.7 | 521.3 | 91.58 MB (45.31%) |
| Silesia Dir | ZIP (fastest) extract | `fastzip` | 162.1 | 1246.9 | — |
| Silesia Dir | ZIP (normal) compress | `fastzip` | 789.2 | 256.1 | 66.74 MB (33.02%) |
| Silesia Dir | ZIP (normal) extract | `fastzip` | 168.3 | 1200.8 | — |
| Silesia Dir | ZIP (ultra) compress | `fastzip` | 11877.2 | 17.0 | 64.29 MB (31.81%) |
| Silesia Dir | ZIP (ultra) extract | `fastzip` | 152.1 | 1328.8 | — |
| Silesia Dir | 7Z (fastest) compress | `fastzip` | 3802.7 | 53.2 | 58.10 MB (28.74%) |
| Silesia Dir | 7Z (fastest) extract | `fastzip` | 799.2 | 252.9 | — |
| Silesia Dir | 7Z (normal) compress | `fastzip` | 26037.5 | 7.8 | 51.33 MB (25.40%) |
| Silesia Dir | 7Z (normal) extract | `fastzip` | 934.5 | 216.3 | — |
| Silesia Dir | 7Z (normal) test | `fastzip` | 646.9 | 312.5 | — |
| Silesia Dir | TAR.ZST (fastest) compress | `fastzip` | 221.3 | 913.4 | 69.93 MB (34.60%) |
| Silesia Dir | TAR.ZST (fastest) extract | `fastzip` | 167.7 | 1205.5 | — |
| Silesia Dir | TAR.ZST (normal) compress | `fastzip` | 961.8 | 210.1 | 58.61 MB (29.00%) |
| Silesia Dir | TAR.ZST (normal) extract | `fastzip` | 230.9 | 875.5 | — |
| Silesia Dir | TAR.LZ4 (fastest) compress | `fastzip` | 214.0 | 944.3 | 104.04 MB (51.47%) |
| Silesia Dir | TAR.LZ4 (fastest) extract | `fastzip` | 364.1 | 555.1 | — |
| Silesia Dir | TAR.LZ4 (normal) compress | `fastzip` | 1117.3 | 180.9 | 74.86 MB (37.04%) |
| Silesia Dir | TAR.LZ4 (normal) extract | `fastzip` | 127.1 | 1590.4 | — |
| Silesia Dir | TAR.GZ (fastest) compress | `fastzip` | 217.0 | 931.3 | 91.46 MB (45.25%) |
| Silesia Dir | TAR.GZ (fastest) extract | `fastzip` | 191.1 | 1057.7 | — |
| Silesia Dir | TAR.GZ (normal) compress | `fastzip` | 855.2 | 236.4 | 65.80 MB (32.55%) |
| Silesia Dir | TAR.GZ (normal) extract | `fastzip` | 208.6 | 969.0 | — |
| Silesia Dir | TAR.BZ2 (normal) compress | `fastzip` | 2624.8 | 77.0 | 52.35 MB (25.90%) |
| Silesia Dir | TAR.BZ2 (normal) extract | `fastzip` | 337.5 | 598.8 | — |
| Silesia Dir | TAR.XZ (normal) compress | `fastzip` | 29122.4 | 6.9 | 47.50 MB (23.50%) |
| Silesia Dir | TAR.XZ (normal) extract | `fastzip` | 658.7 | 306.9 | — |
| Silesia Dir | ZIP (mx=5) compress | `7z` | 7176.6 | 28.2 | 62.60 MB (30.97%) |
| Silesia Dir | ZIP (mx=5) extract | `7z` | 820.5 | 246.3 | — |
| Silesia Dir | ZIP (mx=5) test | `7z` | 745.2 | 271.2 | — |
| Silesia Dir | 7Z (mx=5) compress | `7z` | 27860.4 | 7.3 | 47.30 MB (23.40%) |
| Silesia Dir | 7Z (mx=5) extract | `7z` | 1089.7 | 185.5 | — |
| Silesia Dir | 7Z (mx=5) test | `7z` | 986.8 | 204.8 | — |
| Silesia Dir | Ext ZIP (7z-made) extract | `fastzip` | 198.4 | 1018.9 | — |
| Silesia Dir | Ext ZIP (7z-made) test | `fastzip` | 160.3 | 1260.5 | — |
| Silesia Dir | Ext 7Z (7z-made) extract | `fastzip` | 1076.8 | 187.7 | — |
| Silesia Dir | Ext 7Z (7z-made) test | `fastzip` | 1010.2 | 200.1 | — |
| silesia.tar | ZIP (fastest) compress | `fastzip` | 293.6 | 688.5 | 91.43 MB (45.23%) |
| silesia.tar | ZIP (fastest) extract | `fastzip` | 204.1 | 990.5 | — |
| silesia.tar | ZIP (fastest) test | `fastzip` | 171.5 | 1178.4 | — |
| silesia.tar | ZIP (normal) compress | `fastzip` | 1121.6 | 180.2 | 65.74 MB (32.52%) |
| silesia.tar | ZIP (normal) extract | `fastzip` | 172.3 | 1173.5 | — |
| silesia.tar | ZIP (normal) test | `fastzip` | 134.0 | 1508.8 | — |
| silesia.tar | GZ (fastest) compress | `fastzip` | 277.6 | 728.2 | 91.46 MB (45.25%) |
| silesia.tar | GZ (fastest) extract | `fastzip` | 207.7 | 973.1 | — |
| silesia.tar | GZ (fastest) test | `fastzip` | 178.6 | 1132.0 | — |
| silesia.tar | GZ (normal) compress | `fastzip` | 1068.2 | 189.2 | 65.81 MB (32.55%) |
| silesia.tar | GZ (normal) extract | `fastzip` | 184.5 | 1095.9 | — |
| silesia.tar | GZ (normal) test | `fastzip` | 146.8 | 1377.4 | — |
| silesia.tar | ZST (fastest) compress | `fastzip` | 297.7 | 678.9 | 69.91 MB (34.59%) |
| silesia.tar | ZST (fastest) extract | `fastzip` | 153.0 | 1321.0 | — |
| silesia.tar | ZST (fastest) test | `fastzip` | 97.2 | 2078.8 | — |
| silesia.tar | ZST (normal) compress | `fastzip` | 1022.3 | 197.7 | 58.60 MB (28.99%) |
| silesia.tar | ZST (normal) extract | `fastzip` | 172.5 | 1171.9 | — |
| silesia.tar | ZST (normal) test | `fastzip` | 140.3 | 1441.3 | — |
| silesia.tar | LZ4 (fastest) compress | `fastzip` | 201.2 | 1004.6 | 104.05 MB (51.47%) |
| silesia.tar | LZ4 (fastest) extract | `fastzip` | 112.4 | 1799.1 | — |
| silesia.tar | LZ4 (fastest) test | `fastzip` | 62.7 | 3222.8 | — |
| silesia.tar | LZ4 (normal) compress | `fastzip` | 1580.9 | 127.9 | 74.86 MB (37.03%) |
| silesia.tar | LZ4 (normal) extract | `fastzip` | 101.4 | 1993.6 | — |
| silesia.tar | LZ4 (normal) test | `fastzip` | 47.6 | 4247.1 | — |
| silesia.tar | BZ2 (normal) compress | `fastzip` | 2603.1 | 77.7 | 52.35 MB (25.90%) |
| silesia.tar | BZ2 (normal) extract | `fastzip` | 573.3 | 352.6 | — |
| silesia.tar | BZ2 (normal) test | `fastzip` | 512.2 | 394.7 | — |
| silesia.tar | XZ (normal) compress | `fastzip` | 21677.3 | 9.3 | 47.53 MB (23.51%) |
| silesia.tar | XZ (normal) extract | `fastzip` | 475.5 | 425.1 | — |
| silesia.tar | XZ (normal) test | `fastzip` | 423.4 | 477.5 | — |
| silesia.tar | ZIP (mx=5) compress | `7z` | 15014.6 | 13.5 | 62.59 MB (30.96%) |
| silesia.tar | ZIP (mx=5) extract | `7z` | 777.8 | 259.9 | — |
| silesia.tar | ZIP (mx=5) test | `7z` | 709.7 | 284.8 | — |
| silesia.tar | GZ (mx=5) compress | `7z` | 14690.3 | 13.8 | 62.59 MB (30.96%) |
| silesia.tar | GZ (mx=5) extract | `7z` | 742.1 | 272.4 | — |
| silesia.tar | GZ (mx=5) test | `7z` | 692.6 | 291.9 | — |
| silesia.tar | BZ2 (mx=5) compress | `7z` | 4640.8 | 43.6 | 52.07 MB (25.76%) |
| silesia.tar | BZ2 (mx=5) extract | `7z` | 2054.6 | 98.4 | — |
| silesia.tar | BZ2 (mx=5) test | `7z` | 1992.2 | 101.5 | — |
| silesia.tar | XZ (mx=5) compress | `7z` | 23606.3 | 8.6 | 47.31 MB (23.40%) |
| silesia.tar | XZ (mx=5) extract | `7z` | 940.1 | 215.0 | — |
| silesia.tar | XZ (mx=5) test | `7z` | 851.7 | 237.3 | — |
| silesia.tar | Ext .zip (7z-made) extract | `fastzip` | 1488.8 | 135.8 | — |
| silesia.tar | Ext .zip (7z-made) test | `fastzip` | 290.3 | 696.2 | — |
| silesia.tar | Ext .gz (7z-made) extract | `fastzip` | 306.6 | 659.4 | — |
| silesia.tar | Ext .gz (7z-made) test | `fastzip` | 290.5 | 695.9 | — |
| silesia.tar | ZST (-T0 -1) compress | `zstd` | 218.8 | 923.8 | 69.86 MB (34.56%) |
| silesia.tar | ZST (-T0 -1) extract | `zstd` | 157.1 | 1286.8 | — |
| silesia.tar | ZST (-T0 -1) test | `zstd` | 153.3 | 1318.4 | — |
| silesia.tar | ZST (-T0 -3) compress | `zstd` | 350.0 | 577.5 | 63.15 MB (31.24%) |
| silesia.tar | ZST (-T0 -3) extract | `zstd` | 173.3 | 1166.7 | — |
| silesia.tar | ZST (-T0 -3) test | `zstd` | 173.8 | 1163.4 | — |
| silesia.tar | ZST (-T0 -6) compress | `zstd` | 843.4 | 239.7 | 58.51 MB (28.94%) |
| silesia.tar | ZST (-T0 -6) extract | `zstd` | 169.2 | 1194.4 | — |
| silesia.tar | ZST (-T0 -6) test | `zstd` | 171.3 | 1180.3 | — |
| silesia.tar | LZ4 (-1) compress | `lz4` | 134.6 | 1502.3 | 95.72 MB (47.35%) |
| silesia.tar | LZ4 (-1) extract | `lz4` | 97.5 | 2073.4 | — |
| silesia.tar | LZ4 (-1) test | `lz4` | 75.0 | 2695.7 | — |
| silesia.tar | LZ4 (-9 HC) compress | `lz4` | 1934.5 | 104.5 | 74.39 MB (36.80%) |
| silesia.tar | LZ4 (-9 HC) extract | `lz4` | 97.7 | 2068.8 | — |
| silesia.tar | LZ4 (-9 HC) test | `lz4` | 74.0 | 2732.0 | — |
| silesia.tar | GZ (-6) compress | `gzip` | 5754.7 | 35.1 | 65.08 MB (32.19%) |
| silesia.tar | GZ (-6) extract | `gzip` | 733.0 | 275.8 | — |
| silesia.tar | GZ (-6) test | `gzip` | 637.1 | 317.3 | — |
| silesia.tar | Ext .gz (7z-made) extract | `gzip` | 747.6 | 270.4 | — |
| enwik8 | ZIP (fastest) compress | `fastzip` | 142.1 | 671.1 | 50.77 MB (53.24%) |
| enwik8 | ZIP (fastest) extract | `fastzip` | 98.7 | 966.4 | — |
| enwik8 | ZIP (fastest) test | `fastzip` | 77.8 | 1225.5 | — |
| enwik8 | ZIP (normal) compress | `fastzip` | 474.3 | 201.1 | 35.18 MB (36.89%) |
| enwik8 | ZIP (normal) extract | `fastzip` | 78.1 | 1221.0 | — |
| enwik8 | ZIP (normal) test | `fastzip` | 64.9 | 1468.6 | — |
| enwik8 | ZIP (ultra) compress | `fastzip` | 884.1 | 107.9 | 34.80 MB (36.49%) |
| enwik8 | ZIP (ultra) extract | `fastzip` | 695.5 | 137.1 | — |
| enwik8 | ZIP (ultra) test | `fastzip` | 153.3 | 622.2 | — |
| enwik8 | GZ (fastest) compress | `fastzip` | 139.2 | 684.9 | 50.79 MB (53.26%) |
| enwik8 | GZ (fastest) extract | `fastzip` | 110.6 | 862.1 | — |
| enwik8 | GZ (fastest) test | `fastzip` | 90.6 | 1053.1 | — |
| enwik8 | GZ (normal) compress | `fastzip` | 461.9 | 206.5 | 35.22 MB (36.93%) |
| enwik8 | GZ (normal) extract | `fastzip` | 88.4 | 1078.2 | — |
| enwik8 | GZ (normal) test | `fastzip` | 86.6 | 1101.5 | — |
| enwik8 | ZST (fastest) compress | `fastzip` | 141.0 | 676.5 | 38.81 MB (40.69%) |
| enwik8 | ZST (fastest) extract | `fastzip` | 63.5 | 1501.0 | — |
| enwik8 | ZST (fastest) test | `fastzip` | 51.5 | 1851.2 | — |
| enwik8 | ZST (normal) compress | `fastzip` | 466.6 | 204.4 | 31.23 MB (32.75%) |
| enwik8 | ZST (normal) extract | `fastzip` | 74.8 | 1275.5 | — |
| enwik8 | ZST (normal) test | `fastzip` | 55.9 | 1705.4 | — |
| enwik8 | LZ4 (fastest) compress | `fastzip` | 93.9 | 1016.0 | 63.39 MB (66.47%) |
| enwik8 | LZ4 (fastest) extract | `fastzip` | 52.2 | 1826.8 | — |
| enwik8 | LZ4 (fastest) test | `fastzip` | 32.5 | 2930.6 | — |
| enwik8 | LZ4 (normal) compress | `fastzip` | 641.3 | 148.7 | 40.44 MB (42.41%) |
| enwik8 | LZ4 (normal) extract | `fastzip` | 51.4 | 1854.8 | — |
| enwik8 | LZ4 (normal) test | `fastzip` | 28.0 | 3400.9 | — |
| enwik8 | 7Z (normal) compress | `fastzip` | 30311.9 | 3.1 | 24.87 MB (26.08%) |
| enwik8 | 7Z (normal) extract | `fastzip` | 455.5 | 209.4 | — |
| enwik8 | 7Z (normal) test | `fastzip` | 428.2 | 222.7 | — |
| enwik8 | XZ (normal) compress | `fastzip` | 21329.9 | 4.5 | 24.87 MB (26.08%) |
| enwik8 | XZ (normal) extract | `fastzip` | 347.3 | 274.6 | — |
| enwik8 | XZ (normal) test | `fastzip` | 312.4 | 305.3 | — |
| enwik8 | BZ2 (normal) compress | `fastzip` | 1313.9 | 72.6 | 27.87 MB (29.22%) |
| enwik8 | BZ2 (normal) extract | `fastzip` | 242.7 | 393.0 | — |
| enwik8 | BZ2 (normal) test | `fastzip` | 229.7 | 415.2 | — |
| enwik8 | ZIP (mx=5) compress | `7z` | 8197.0 | 11.6 | 33.56 MB (35.19%) |
| enwik8 | ZIP (mx=5) extract | `7z` | 437.0 | 218.3 | — |
| enwik8 | ZIP (mx=5) test | `7z` | 403.0 | 236.6 | — |
| enwik8 | 7Z (mx=5) compress | `7z` | 47521.9 | 2.0 | 24.22 MB (25.40%) |
| enwik8 | 7Z (mx=5) extract | `7z` | 724.8 | 131.6 | — |
| enwik8 | 7Z (mx=5) test | `7z` | 602.3 | 158.3 | — |
| enwik8 | GZ (mx=5) compress | `7z` | 8342.6 | 11.4 | 33.56 MB (35.19%) |
| enwik8 | GZ (mx=5) extract | `7z` | 446.8 | 213.5 | — |
| enwik8 | GZ (mx=5) test | `7z` | 407.7 | 233.9 | — |
| enwik8 | BZ2 (mx=5) compress | `7z` | 2009.2 | 47.5 | 27.67 MB (29.01%) |
| enwik8 | BZ2 (mx=5) extract | `7z` | 971.2 | 98.2 | — |
| enwik8 | BZ2 (mx=5) test | `7z` | 1002.6 | 95.1 | — |
| enwik8 | XZ (mx=5) compress | `7z` | 46608.6 | 2.0 | 24.22 MB (25.40%) |
| enwik8 | XZ (mx=5) extract | `7z` | 726.7 | 131.2 | — |
| enwik8 | XZ (mx=5) test | `7z` | 642.7 | 148.4 | — |
| enwik8 | Ext 7Z (7z-made) extract | `fastzip` | 719.3 | 132.6 | — |
| enwik8 | Ext 7Z (7z-made) test | `fastzip` | 632.9 | 150.7 | — |
| enwik8 | Ext .gz (7z-made) extract | `fastzip` | 173.8 | 548.7 | — |
| enwik8 | Ext .gz (7z-made) test | `fastzip` | 153.4 | 621.6 | — |
| enwik8 | ZST (-T0 -1) compress | `zstd` | 134.9 | 707.0 | 38.79 MB (40.68%) |
| enwik8 | ZST (-T0 -1) extract | `zstd` | 84.2 | 1132.1 | — |
| enwik8 | ZST (-T0 -1) test | `zstd` | 81.7 | 1167.8 | — |
| enwik8 | ZST (-T0 -3) compress | `zstd` | 237.2 | 402.1 | 33.80 MB (35.45%) |
| enwik8 | ZST (-T0 -3) extract | `zstd` | 99.6 | 957.8 | — |
| enwik8 | ZST (-T0 -3) test | `zstd` | 96.6 | 987.2 | — |
| enwik8 | ZST (-T0 -6) compress | `zstd` | 532.0 | 179.3 | 31.16 MB (32.67%) |
| enwik8 | ZST (-T0 -6) extract | `zstd` | 103.3 | 923.3 | — |
| enwik8 | ZST (-T0 -6) test | `zstd` | 100.9 | 945.0 | — |
| enwik8 | LZ4 (-1) compress | `lz4` | 93.1 | 1023.9 | 54.36 MB (57.00%) |
| enwik8 | LZ4 (-1) extract | `lz4` | 52.2 | 1825.2 | — |
| enwik8 | LZ4 (-1) test | `lz4` | 43.0 | 2220.4 | — |
| enwik8 | LZ4 (-9 HC) compress | `lz4` | 968.1 | 98.5 | 40.32 MB (42.28%) |
| enwik8 | LZ4 (-9 HC) extract | `lz4` | 49.1 | 1940.9 | — |
| enwik8 | LZ4 (-9 HC) test | `lz4` | 43.8 | 2175.1 | — |
| enwik8 | GZ (-6) compress | `gzip` | 3350.8 | 28.5 | 34.83 MB (36.52%) |
| enwik8 | GZ (-6) extract | `gzip` | 409.6 | 232.8 | — |
| enwik8 | GZ (-6) test | `gzip` | 365.3 | 261.1 | — |
| Small 2K | ZIP (normal) compress | `fastzip` | 45.0 | 182.6 | 1.00 MB (12.15%) |
| Small 2K | ZIP (normal) extract | `fastzip` | 349.2 | 23.5 | — |
| Small 2K | ZIP (normal) test | `fastzip` | 10.9 | 752.2 | — |
| Small 2K | 7Z (normal) compress | `fastzip` | 147.6 | 55.6 | 0.12 MB (1.49%) |
| Small 2K | 7Z (normal) extract | `fastzip` | 452.7 | 18.1 | — |
| Small 2K | 7Z (normal) test | `fastzip` | 16.2 | 507.0 | — |
| Small 2K | TAR.GZ (normal) compress | `fastzip` | 93.5 | 87.9 | 0.63 MB (7.69%) |
| Small 2K | TAR.GZ (normal) extract | `fastzip` | 546.3 | 15.0 | — |
| Small 2K | TAR.GZ (normal) test | `fastzip` | 12.0 | 681.9 | — |
| Small 2K | TAR.ZST (normal) compress | `fastzip` | 90.4 | 90.8 | 0.23 MB (2.84%) |
| Small 2K | TAR.ZST (normal) extract | `fastzip` | 428.8 | 19.2 | — |
| Small 2K | TAR.ZST (normal) test | `fastzip` | 11.3 | 725.8 | — |
| Small 2K | TAR (store) compress | `fastzip` | 53.5 | 153.4 | 9.69 MB (117.97%) |
| Small 2K | TAR (store) extract | `fastzip` | 553.7 | 14.8 | — |
| Small 2K | TAR (store) test | `fastzip` | 10.2 | 808.6 | — |
| Small 2K | ZIP (mx=5) compress | `7z` | 93.3 | 88.0 | 1.11 MB (13.49%) |
| Small 2K | ZIP (mx=5) extract | `7z` | 745.1 | 11.0 | — |
| Small 2K | 7Z (mx=5) compress | `7z` | 117.0 | 70.2 | 0.10 MB (1.23%) |
| Small 2K | 7Z (mx=5) extract | `7z` | 1128.9 | 7.3 | — |

</details>

**Methodology & Reproducibility:** Every benchmark executes 1 untimed warmup followed by the median of 2 timed runs (capped to 1 timed run when warmup `>= 5.0 s`), writing full output to disk and verifying directory tree digests or SHA-256 checksums on every extract. Official corpora can be reproduced locally via `python tools/benchmark-frontier.py --download-official --suites silesia,enwik8,small2000,stream512 --runs 2`. Runner script: [`tools/benchmark-frontier.py`](tools/benchmark-frontier.py); 3-OS CI workflow: [`.github/workflows/benchmark.yml`](.github/workflows/benchmark.yml).

---

## Supported Formats

| Format | Extensions | Compress | Extract | Password / Encryption | Split Volumes |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Yes | Yes | Yes (AES) | Yes |
| **7-Zip** | `.7z` | Yes | Yes | Yes (AES + filenames) | Yes |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Yes | Yes | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Yes | Yes | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Yes | Yes | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Yes | Yes | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Yes | Yes | — | — |
| **Tar** | `.tar` | Yes | Yes | — | — |
| **ISO 9660** | `.iso` | No | Yes | — | — |
| **WIM** | `.wim` | No | List | — | — |
| **RAR** | `.rar` | No | Yes¹ | Yes¹ | Yes¹ |

> ¹ RAR extraction uses an existing `unrar` / `rar` executable on your system if installed.

---

## Download & Quick Start

1. Download the latest installer or portable archive for **Windows**, **macOS**, or **Linux** from [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. Drag and drop any archive onto the window to inspect or extract, or drop files and folders to pack them.
3. *(Optional on Windows)* Open **Settings (`Ctrl+,`)** and enable **Windows Context Menu** in one click — no administrator prompt required — to add **Smart Extract** and **Compress with FastZIP** directly in File Explorer.

| Shortcut | Action |
| :--- | :--- |
| `Space` | Open / close QuickLook preview |
| `↑` / `↓` | Move selection (updates open QuickLook live) |
| `Ctrl+K` | Open Command Palette |
| `Ctrl+,` | Open Settings |

<details>
<summary>Standalone CLI Quick Reference (<code>fastzip-cli</code>)</summary>

FastZIP also ships a fast, zero-GUI command-line binary (`fastzip-cli`) for scripts, servers, and benchmarks:

```bash
# List archive contents and test integrity
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Smart extract (including legacy codepages) or compute checksums
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Multi-core compress with optional encryption or Zstd dictionary training
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Built-in hardware codec benchmark
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Build from Source</summary>

Requires **Rust** (Edition 2024), **Node.js 22+**, and **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

For headless servers or containers (CLI only, no GUI dependencies):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Contributing & License

- **Changelog:** [CHANGELOG.md](CHANGELOG.md)
- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md)
- **Security Policy:** [SECURITY.md](SECURITY.md)
- **License:** [GNU General Public License v3.0](LICENSE)
