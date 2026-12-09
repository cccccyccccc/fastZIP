<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**빠르고 조용하며 군더더기 없는 오픈소스 압축 유틸리티.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**최신 버전 다운로드**](https://github.com/cccccyccccc/fastZIP/releases) · [벤치마크](#벤치마크) · [지원 포맷](#지원-포맷)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · **한국어** · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP은 네이티브 멀티코어 Rust 엔진으로 구동되는 가볍고 광고 없는 데스크톱 압축 관리자입니다. 대용량 아카이브를 즉시 열어보고 `Space` 키로 압축 해제 없이 미리보기하며, 폴더를 어지럽히지 않는 스마트 해제와 풀 하드웨어 속도의 압축을 **Windows, macOS, Linux**에서 제공합니다.

| 스트림 압축 해제 피크 (512 MB ZST / ZIP) | 무결성 검증 피크 (512 MB ZST / ZIP) | 공식 Silesia ZIP 해제 (202.12 MiB) | 외부 `7z` 생성 `.gz` 병렬 해제 |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>측정 환경: Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, 실제 디스크 기록 및 SHA-256 / 트리 검증 포함 (`fastzip-cli`). 전체 결과와 3대 OS CI 표는 아래 [벤치마크](#벤치마크)를 참고하세요.</sub>

---

## 핵심 기능

- **미니멀한 2모드 작업 공간** — 상단에는 **탐색(Browse)** 과 **압축(Pack)** 두 모드만 배치하여 복잡한 메뉴와 광고를 없앴으며, 시스템 설정에 맞춘 깔끔한 라이트/다크 글래스 테마를 지원합니다.
- **모든 포맷에서 멀티코어 풀 가동** — ZIP, 7Z(x86 실행 파일 필터링), Zstandard, GZIP, BZip2, XZ, LZ4 전 포맷에서 병렬 압축·해제·검증을 지원하며 단일 대용량 `.zip` 및 `.gz` 파일까지 멀티코어 분할 병렬 처리합니다.
- **스마트 압축 해제 (폴더 어지럽힘 제로)** — 아카이브 내부의 단일 루트 폴더 구조를 자동 판별하여 바탕화면이나 다운로드 폴더에 파일이 흩어지지 않게 정리합니다.
- **Space 키 QuickLook 즉시 미리보기** — 압축을 풀지 않고 내부 소스 코드, 텍스트, 이미지, 16진수 덤프를 메모리에서 바로 확인하고(`↑` / `↓` 실시간 전환) 선택한 파일만 추출할 수 있습니다.
- **원클릭 파일명 인코딩 복구** — 타 지역 레거시 아카이브의 글자 깨짐을 `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR`, `Windows-1251` 전환으로 즉시 복원합니다.
- **클린 추출 (OS 불필요 파일 자동 제외)** — `__MACOSX`, `.DS_Store`, `Thumbs.db`, `desktop.ini` 등을 자동 인식해 해제 시 깔끔하게 건너뜁니다.
- **실용적인 필수 도구 내장** — AES 암호화(7Z 파일명 암호화 포함), 분할 압축 생성 및 임시 병합 없는 `*.001` 직접 읽기, 무결성 테스트, 단일 패스 고속 `BLAKE3` / `SHA-256` / `CRC-32` 체크섬, Windows Defender AMSI 검사(선택), 설정 내 **관리자 권한 없는 원클릭 Windows 탐색기 우클릭 메뉴** 등록 지원.

---

## 벤치마크

최신 레퍼런스 도구(**7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8**, **Bandizip 7.19**)와 동일 조건으로 공식 코퍼스(**Silesia** `202.12 MiB` / 12파일 + `silesia.tar` `202.15 MiB`, **enwik8** `95.37 MiB`), **소형 파일 2,000개**(`8.21 MiB`), **512 MiB** 스트림을 실제 디스크 쓰기 + SHA-256 검증까지 포함해 측정했습니다.

### 1. 데스크톱 워크스테이션 (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. 공식 코퍼스 (`Silesia` · `enwik8`) 및 소형 파일 — 속도 × 압축률

| 워크로드 | 작업 | FastZIP (별도 표기 없으면 `normal`) | 비교 대상 (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | 속도 배율 |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202.12 MiB, 12파일) | ZIP 압축 | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12파일) | ZIP 해제 | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12파일) | 외부 ZIP (`7z` 생성) 해제 | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202.12 MiB, 12파일) | 7Z 압축 / 해제 | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | 압축 `0.98×` · 해제 **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202.12 MiB, 12파일) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` 해제 | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ`는 `7z`와 동급 압축률 (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202.15 MiB) | ZIP 압축 / 해제 | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | 압축 **27.96×** · 해제 **4.68×** 7-Zip |
| **`silesia.tar`** (202.15 MiB) | 외부 `.gz` / 외부 `.zip` (`7z` 생성) 해제 | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | `BZ2` / `XZ` 해제 | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` / `LZ4 (normal)` 해제 | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | 단일 TAR에서는 네이티브 `zstd` / `lz4`가 우위 |
| **`enwik8`** (95.37 MiB) | ZIP 압축 / 해제 | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | 압축 **51.36×** · 해제 **6.34×** 7-Zip |
| **`enwik8`** (95.37 MiB) | 외부 `.gz` (`7z` 생성) 해제 | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95.37 MiB) | `7Z` / `BZ2` / `XZ` 해제 | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **소형 파일 2,000개** (8.21 MiB) | ZIP / 7Z / `TAR.GZ` 해제 | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. 512 MiB 스트림 및 체크섬 (동일 환경)

| 워크로드 | 포맷 / 알고리즘 | 압축 / 해시 | 디스크 해제 | 무결성 테스트 (`test`) | 비교 대상 |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **512 MiB 스트림** | `ZST` (`normal` / `fastest` 테스트) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | 디스크 해제가 `zstd -T0 -3` (`274.4 ms`, `0.09%`) 대비 **1.73×** |
| **512 MiB 스트림** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **512 MiB 스트림** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **512 MiB 스트림** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | 디스크 해제가 `lz4 -1` (`271.5 ms`) 대비 **1.56×** |
| **512 MiB 스트림** | 외부 `.gz` (`7z` 생성, 추측 창 병렬) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | 해제 **3.14×** · 테스트 **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **512 MiB 스트림** | 외부 `.zip` (`7z` 생성, 추측 창 병렬) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | 해제 **2.20×** · 테스트 **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **512 MiB 스트림** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **객관적 트레이드오프:** FastZIP은 멀티코어 처리량과 빠른 압축 해제를 우선합니다. 기본 `normal` 설정에서 **7-Zip 26.06**은 `.7z`(`23.40%` vs `25.40%`)과 `.zip`(`30.97%` vs `33.02%`)에서 다소 높은 압축률을 보이지만 `TAR.XZ`(`23.50%`)는 사실상 동일합니다. 단일 스트림 압축과 Windows 단일 `.lz4` 파일 해제에서는 전용 `zstd -T0` / `lz4` CLI가 빠르며, FastZIP은 멀티코어 `.zip`, 외부 `.gz`/`.zip` 추측 병렬 해제, `.7z`/`.tar.xz`/`.tar.bz2` 및 다수 소형 파일 해제에서 큰 우위를 가집니다.

### 2. GitHub Actions 3대 OS 크로스 플랫폼 CI (`Linux` · `macOS` · `Windows`)

공개 워크플로 실행 [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829)에서 최신 **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8**, 시스템 **gzip**과 비교한 결과입니다:

| 워크로드 | 항목 (별도 표기 없으면 `normal`) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202.12 MiB) | `ZIP` 압축 | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202.12 MiB) | `ZIP` 해제 | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202.12 MiB) | 외부 `ZIP` (`7z` 생성) 해제 | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202.12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` 해제 | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202.15 MiB) | 외부 `.gz` (`7z` 생성) 해제 | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` 해제 | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202.15 MiB) | `LZ4 (normal)` vs `lz4 -9` 해제 | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95.37 MiB) | `ZIP` 해제 | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95.37 MiB) | 외부 `.gz` (`7z` 생성) 해제 | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **소형 파일 2,000개** (8.21 MiB) | `ZIP` / `7Z` 해제 | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>전체 원시 벤치마크 표는 [영문 README Benchmarks 섹션](../README.md#benchmarks)을 확인하세요. 재현 스크립트: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · 3 OS CI 워크플로: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## 지원 포맷

| 포맷 | 확장자 | 압축 | 해제 | 암호 / 암호화 | 분할 볼륨 |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | 지원 | 지원 | 지원 (AES) | 지원 |
| **7-Zip** | `.7z` | 지원 | 지원 | 지원 (AES + 파일명) | 지원 |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | 지원 | 지원 | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | 지원 | 지원 | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | 지원 | 지원 | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | 지원 | 지원 | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | 지원 | 지원 | — | — |
| **Tar** | `.tar` | 지원 | 지원 | — | — |
| **ISO 9660** | `.iso` | — | 지원 | — | — |
| **WIM** | `.wim` | — | 목록만 | — | — |
| **RAR** | `.rar` | — | 지원¹ | 지원¹ | 지원¹ |

> ¹ RAR 압축 해제는 시스템에 설치된 `unrar` / `rar` 실행 파일을 사용합니다.

---

## 다운로드 및 빠른 시작

1. [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases)에서 **Windows, macOS, Linux**용 최신 설치 파일 또는 포터블 빌드를 다운로드합니다.
2. 아카이브를 창에 끌어다 놓아 내용을 보거나 해제하고, 파일/폴더를 놓아 압축합니다.
3. *(Windows 선택 기능)* **설정 (`Ctrl+,`)** 에서 관리자 권한 없이 원클릭으로 **Windows 컨텍스트 메뉴**를 활성화하면 파일 탐색기 우클릭에 **스마트 해제**와 **FastZIP으로 압축**이 추가됩니다.

| 단축키 | 동작 |
| :--- | :--- |
| `Space` | QuickLook 미리보기 열기/닫기 |
| `↑` / `↓` | 항목 이동 (미리보기 창 실시간 갱신) |
| `Ctrl+K` | 명령 팔레트 열기 |
| `Ctrl+,` | 설정 열기 |

<details>
<summary>독립형 CLI 빠른 참조 (<code>fastzip-cli</code>)</summary>

스크립트·서버·벤치마크용 GUI 없는 초경량 명령줄 도구 `fastzip-cli`를 함께 제공합니다.

```bash
# 아카이브 목록 조회 및 무결성 검사
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# 스마트 해제(코드페이지 지정 포함) 및 체크섬 계산
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 949
fastzip-cli checksum payload.bin --algo blake3

# 멀티코어 압축(암호화·7Z 파일명 숨김·Zstd 사전 학습)
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# 내장 하드웨어 코덱 벤치마크
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>소스에서 빌드하기</summary>

**Rust** (Edition 2024), **Node.js 22+**, **pnpm 10+** 가 필요합니다.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

헤드리스 서버/컨테이너용 CLI 단독 빌드:

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## 기여 및 라이선스

- **변경 내역:** [CHANGELOG.md](../CHANGELOG.md)
- **기여 가이드:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **보안 정책:** [SECURITY.md](../SECURITY.md)
- **라이선스:** [GNU General Public License v3.0](../LICENSE)
