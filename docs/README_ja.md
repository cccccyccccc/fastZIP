<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**高速・静粛・広告ゼロのオープンソース圧縮・解凍ツール。**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**最新版をダウンロード**](https://github.com/cccccyccccc/fastZIP/releases) · [ベンチマーク](#ベンチマーク) · [対応フォーマット](#対応フォーマット)

[English](../README.md) · [简体中文](README_zh.md) · **日本語** · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP は、ネイティブマルチコア Rust エンジンで動作する軽量・広告なしのデスクトップアーカイブマネージャです。巨大アーカイブを瞬時に開き、`Space` キーで解凍せず中身をプレビュー、フォルダを散らかさずにスマート展開し、**Windows / macOS / Linux** でフルハードウェア速度の圧縮を実現します。

| ストリーム展開ピーク（512 MB ZST / ZIP） | 整合性検証ピーク（512 MB ZST / ZIP） | 公式 Silesia ZIP 展開（202.12 MiB） | 外部 `7z` 製 `.gz` 並列展開 |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`**（`6.48×` 7-Zip 26.06 · `7.56×` Bandizip） | **`1,257.9 MB/s`**（`3.14×` 7-Zip 26.06） |

<sub>計測環境：Windows 11 · AMD Ryzen 9 7940HX（16C/32T）· NVMe、実ディスク書き込みおよび SHA-256 / ツリー検証込み（`fastzip-cli`）。詳細テーブルと 3 OS CI 結果は下記の [ベンチマーク](#ベンチマーク) をご覧ください。</sub>

---

## 主な特徴

- **ミニマルな 2 モードワークスペース** — ヘッダーには **「ブラウズ」** と **「パック」** のみを配置。煩雑なメニューや広告はなく、OS に連動するライト / ダークのクリアな外観を備えています。
- **全フォーマットで全コアフル稼働** — ZIP、7Z（x86 実行ファイル自動フィルタ対応）、Zstandard、GZIP、BZip2、XZ、LZ4 で並列圧縮・展開・整合性検証に対応し、単一の大きな `.zip` や `.gz` でもマルチコア分割並列処理を行います。
- **スマート展開（フォルダ散乱ゼロ）** — 書庫内の単一ルートフォルダ構造を自動判定し、デスクトップやダウンロードフォルダにファイルが散らばるのを防ぎます。
- **Space キーで即座に QuickLook** — 解凍せずに中身を直接閲覧でき、ソースコード・テキスト・画像・バイナリ Hex をメモリ上でプレビュー（`↑` / `↓` でライブ切替）し、選択ファイルのみの抽出にも対応します。
- **文字化けワンクリック修正** — 他地域の古い書庫を開いた際も、`Auto` / `UTF-8` / `GBK` / `Shift-JIS` / `EUC-KR` / `Windows-1251` をツールバーから即座に切り替えられます。
- **クリーン展開（OS 不要ファイル除外）** — `__MACOSX`、`.DS_Store`、`Thumbs.db`、`desktop.ini` などの不要メタデータを自動検出し、展開時にきれいにスキップします。
- **日常の必須機能を網羅** — AES 暗号化（7Z ファイル名暗号化対応）、分割ボリューム作成＆結合不要の `*.001` 直接読み取り、整合性テスト、シングルパス高速 `BLAKE3` / `SHA-256` / `CRC-32` ハッシュ計算、Windows Defender AMSI スキャン（任意）、設定画面からの **Windows 右クリックメニューワンクリック登録**（管理者権限不要）に対応。

---

## ベンチマーク

最新リファレンスツール（**7-Zip 26.06**、**zstd v1.6.0**、**lz4 v1.11.1**、**pigz 2.8**、**Bandizip 7.19**）と同一条件で計測。公式標準コーパス（**Silesia** `202.12 MiB` / 12 ファイル + `silesia.tar` `202.15 MiB`、**enwik8** `95.37 MiB`）、**2,000 小ファイル**（`8.21 MiB`）、**512 MiB** ストリームを対象に、すべて実ディスクへ書き込み SHA-256 / ディレクトリダイジェストを検証しています。

### 1. デスクトップワークステーション（`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`）

#### A. 公式コーパス（`Silesia` · `enwik8`）および小ファイル — 速度 × 圧縮率

| ワークロード | テスト項目 | FastZIP（特記ない限り `normal`） | 比較対象（`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`） | 速度比 |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir**（202.12 MiB, 12 ファイル） | ZIP 圧縮 | **629.1 ms**（`321.3 MB/s`, 66.74 MB / `33.02%`） | 7z `mx=5`: 6,766.2 ms（`30.97%`）· bz: 903.5 ms（`32.64%`） | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir**（202.12 MiB, 12 ファイル） | ZIP 展開 | **157.5 ms**（`1,283.6 MB/s`） | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir**（202.12 MiB, 12 ファイル） | 外部 ZIP（`7z` 製）展開 | **208.1 ms**（`971.1 MB/s`） | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir**（202.12 MiB, 12 ファイル） | 7Z 圧縮 / 展開 | 23,978.5 ms（`25.40%`） / **769.8 ms**（`262.6 MB/s`） | 7z `mx=5`: 23,497.9 ms（`23.40%`） / 1,145.1 ms | 圧縮 `0.98×` · 展開 **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir**（202.12 MiB, 12 ファイル） | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` 展開 | **232.8 / 221.4 / 769.6 ms** | —（`29.00%` / `37.04%` / `23.50%`） | `TAR.XZ` は `7z` と同等圧縮率（`23.50%` vs `23.40%`） |
| **`silesia.tar`**（202.15 MiB） | ZIP 圧縮 / 展開 | **529.5 ms**（`32.53%`） / **165.0 ms**（`1,225.2 MB/s`） | 7z `mx=5`: 14,804.4 ms（`30.96%`） / 771.4 ms | 圧縮 **27.96×** · 展開 **4.68×** 7-Zip |
| **`silesia.tar`**（202.15 MiB） | 外部 `.gz` / 外部 `.zip`（`7z` 製）展開 | **200.1 ms**（`1,010.0 MB/s`） / **247.5 ms**（`816.8 MB/s`） | 7z `mx=5`: 762.8 ms（GZ） / 771.4 ms（ZIP） | **3.81×**（GZ） · **3.12×**（ZIP）7-Zip |
| **`silesia.tar`**（202.15 MiB） | `BZ2` / `XZ` 展開 | **618.9 ms**（`25.90%`） / **527.5 ms**（`23.51%`） | 7z `mx=5`: 1,971.7 ms（`25.76%`） / 806.8 ms（`23.40%`） | **3.19×**（BZ2） · **1.53×**（XZ）7-Zip |
| **`silesia.tar`**（202.15 MiB） | `ZST (fastest)` / `LZ4 (normal)` 展開 | 168.5 ms（`34.59%`） / 149.4 ms（`37.03%`） | `zstd -T0 -1`: 161.0 ms（`34.56%`） · `lz4 -9`: 91.1 ms | 単一 TAR ではネイティブ `zstd` / `lz4` が高速 |
| **`enwik8`**（95.37 MiB） | ZIP 圧縮 / 展開 | **156.6 ms**（`36.90%`） / **70.8 ms**（`1,347.4 MB/s`） | 7z `mx=5`: 8,043.0 ms（`35.19%`） / 449.1 ms | 圧縮 **51.36×** · 展開 **6.34×** 7-Zip |
| **`enwik8`**（95.37 MiB） | 外部 `.gz`（`7z` 製）展開 | **124.3 ms**（`767.2 MB/s`） | 7z `mx=5`: 450.7 ms（`211.6 MB/s`） | **3.63×** 7-Zip |
| **`enwik8`**（95.37 MiB） | `7Z` / `BZ2` / `XZ` 展開 | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2,000 小ファイル**（8.21 MiB） | ZIP / 7Z / `TAR.GZ` 展開 | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. 512 MiB ストリームおよびハッシュ検証（同一環境）

| ワークロード | 形式 / アルゴリズム | 圧縮 / ハッシュ計算 | ディスク展開 | 整合性検証 (`test`) | 比較対象 |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **512 MiB ストリーム** | `ZST`（`normal` / `fastest` 検証） | **159.4 ms**（`3,211.9 MB/s`, `0.57%`） | **158.7 ms**（`3,226.7 MB/s`） | **107.2 ms**（`4,775.0 MB/s`） / **83.8 ms**（`6,106.7 MB/s`） | 展開が `zstd -T0 -3`（`274.4 ms`, `0.09%`）比 **1.73×** |
| **512 MiB ストリーム** | `ZIP`（`normal`） | **361.8 ms**（`1,415.3 MB/s`, `22.85%`） | **220.5 ms**（`2,322.5 MB/s`） | **123.7 ms**（`4,138.8 MB/s`） | — |
| **512 MiB ストリーム** | `GZ`（`normal`） | **418.2 ms**（`1,224.4 MB/s`, `22.85%`） | **233.4 ms**（`2,193.4 MB/s`） | **125.5 ms**（`4,078.8 MB/s`） | — |
| **512 MiB ストリーム** | `LZ4`（`fastest` / `normal`） | **281.2 ms**（`1,820.8 MB/s`） / 556.3 ms | **180.1 ms** / **174.5 ms**（`2,933.7 MB/s`） | **104.6 ms**（`4,892.9 MB/s`） | 展開が `lz4 -1`（`271.5 ms`）比 **1.56×** |
| **512 MiB ストリーム** | 外部 `.gz`（`7z` 製・推測ウィンドウ並列） | — | **407.0 ms**（`1,257.9 MB/s`） | **292.1 ms**（`1,752.6 MB/s`） | 展開 **3.14×** · 検証 **3.91×** vs `7z`（`1,278.0 / 1,141.0 ms`） |
| **512 MiB ストリーム** | 外部 `.zip`（`7z` 製・推測ウィンドウ並列） | — | **576.8 ms**（`887.7 MB/s`） | **297.5 ms**（`1,721.1 MB/s`） | 展開 **2.20×** · 検証 **3.82×** vs `7z`（`1,268.3 / 1,135.4 ms`） |
| **512 MiB ストリーム** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **公平なトレードオフについて：** FastZIP はマルチコア処理性能と高速展開を最優先しています。既定の `normal` 設定では **7-Zip 26.06** の方がわずかに高い圧縮率を保つ場面（例：`Silesia Dir` の `.7z` は `23.40%` vs `25.40%`、`.zip` は `30.97%` vs `33.02%`）がありますが、`TAR.XZ`（`23.50%`）ではほぼ同等です。また `silesia.tar` / `enwik8` 単一ファイル圧縮では専用の `zstd -T0` / `lz4` CLI が高速です。一方 FastZIP は並列 `.zip`、外部 `.gz`/`.zip` の推測並列展開、`.7z`/`.tar.xz`/`.tar.bz2` 展開、多ファイル小ファイル展開で大きな優位を持ちます。

### 2. GitHub Actions 3 OS クロスプラットフォーム CI（`Linux` · `macOS` · `Windows`）

公開ワークフロー Run [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) 上で最新 **7-Zip 26.06**、**zstd v1.6.0**、**lz4 v1.10.0 / v1.11.1**、**pigz 2.8**、システム **gzip** と比較：

| ワークロード | 項目（特記ない限り `normal`） | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir**（202.12 MiB） | `ZIP` 圧縮 | **940.0 ms**（`8.49×` 7z） | **1,805.9 ms**（`5.88×` 7z） | **789.2 ms**（`9.09×` 7z） |
| **Silesia Dir**（202.12 MiB） | `ZIP` 展開 | **125.7 ms**（`1,608.2 MB/s`, `6.52×` 7z） | **329.3 ms**（`613.8 MB/s`, `3.21×` 7z） | **168.3 ms**（`1,200.8 MB/s`, `4.88×` 7z） |
| **Silesia Dir**（202.12 MiB） | 外部 `ZIP`（`7z` 製）展開 | **133.2 ms**（`1,517.2 MB/s`, `6.15×` 7z） | **203.0 ms**（`995.5 MB/s`, `5.20×` 7z） | **198.4 ms**（`1,018.9 MB/s`, `4.14×` 7z） |
| **Silesia Dir**（202.12 MiB） | `TAR.ZST (fastest)` / `TAR.LZ4` 展開 | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`**（202.15 MiB） | 外部 `.gz`（`7z` 製）展開 | **300.4 ms**（`1.96×` pigz · `2.73×` 7z） | 557.2 ms（`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip） | **306.6 ms**（`2.42×` 7z · `2.44×` gzip） |
| **`silesia.tar`**（202.15 MiB） | `ZST (fastest)` vs `zstd -T0 -1` 展開 | **82.4 ms**（`2,453.6 MB/s`, `2.23×` zstd） | **121.5 ms**（`1,663.3 MB/s`, `2.09×` zstd） | **153.0 ms**（`1,321.0 MB/s`, `1.03×` zstd） |
| **`silesia.tar`**（202.15 MiB） | `LZ4 (normal)` vs `lz4 -9` 展開 | **48.9 ms**（`4,132.4 MB/s`, `1.99×` lz4） | **100.5 ms**（`2,011.5 MB/s`, `2.30×` lz4） | 101.4 ms（`1,993.6 MB/s`, `0.96×` lz4） |
| **`enwik8`**（95.37 MiB） | `ZIP` 展開 | **77.6 ms**（`1,228.2 MB/s`, `6.33×` 7z） | **188.0 ms**（`507.4 MB/s`, `2.96×` 7z） | **78.1 ms**（`1,221.0 MB/s`, `5.60×` 7z） |
| **`enwik8`**（95.37 MiB） | 外部 `.gz`（`7z` 製）展開 | **171.1 ms**（`2.11×` pigz · `2.89×` 7z） | 218.0 ms（`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip） | **173.8 ms**（`2.57×` 7z · `2.36×` gzip） |
| **2,000 小ファイル**（8.21 MiB） | `ZIP` / `7Z` 展開 | **51.0 / 38.1 ms**（`1.61× / 1.80×` 7z） | **255.3 / 153.9 ms**（`1.30× / 2.07×` 7z） | **349.2 / 452.7 ms**（`2.13× / 2.49×` 7z） |

<sub>完全な生データテーブルは [英語版 README の Benchmarks セクション](../README.md#benchmarks) を参照してください。再現スクリプト：[`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · 3 OS CI 定義：[`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml)。</sub>

---

## 対応フォーマット

| フォーマット | 拡張子 | 圧縮 | 展開 | パスワード / 暗号化 | 分割ボリューム |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | 対応 | 対応 | 対応 (AES) | 対応 |
| **7-Zip** | `.7z` | 対応 | 対応 | 対応 (AES + ファイル名) | 対応 |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | 対応 | 対応 | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | 対応 | 対応 | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | 対応 | 対応 | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | 対応 | 対応 | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | 対応 | 対応 | — | — |
| **Tar** | `.tar` | 対応 | 対応 | — | — |
| **ISO 9660** | `.iso` | — | 対応 | — | — |
| **WIM** | `.wim` | — | 一覧のみ | — | — |
| **RAR** | `.rar` | — | 対応¹ | 対応¹ | 対応¹ |

> ¹ RAR の展開にはシステムにインストール済みの `unrar` / `rar` を利用します。

---

## ダウンロードとクイックスタート

1. [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases) から **Windows / macOS / Linux** 向けの最新インストーラまたはポータブル版をダウンロードします。
2. 書庫をウィンドウにドラッグ＆ドロップして閲覧・展開、またはファイル／フォルダをドロップして圧縮します。
3. *（Windows 向け任意設定）* **設定 (`Ctrl+,`)** を開き、管理者権限なしでワンクリックで **Windows 右クリックメニュー** を有効にすると、エクスプローラーに **スマート展開** と **FastZIP で圧縮** が追加されます。

| ショートカット | 動作 |
| :--- | :--- |
| `Space` | QuickLook プレビューの開閉 |
| `↑` / `↓` | 選択項目の移動（プレビュー表示中はリアルタイム更新） |
| `Ctrl+K` | コマンドパレットを開く |
| `Ctrl+,` | 設定画面を開く |

<details>
<summary>CLI ツールのクイックリファレンス（<code>fastzip-cli</code>）</summary>

GUI 不要なサーバー・スクリプト・自動化向けに、高速なスタンドアロン CLI（`fastzip-cli`）も同梱しています。

```bash
# 書庫の一覧表示・整合性テスト
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# スマート展開（旧コードページ対応）とハッシュ計算
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# マルチコア圧縮（暗号化・7Z ファイル名隠蔽・Zstd 辞書学習対応）
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# 内蔵ハードウェアコーデックベンチマーク
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>ソースからのビルド</summary>

**Rust**（Edition 2024）、**Node.js 22+**、**pnpm 10+** が必要です。

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

ヘッドレスサーバー／コンテナ向け（CLI のみ・GUI 依存なし）：

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## 貢献とライセンス

- **変更履歴:** [CHANGELOG.md](../CHANGELOG.md)
- **貢献ガイド:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **セキュリティポリシー:** [SECURITY.md](../SECURITY.md)
- **ライセンス:** [GNU General Public License v3.0](../LICENSE)
