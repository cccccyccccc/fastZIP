<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Ein schneller, ruhiger Open-Source-Archivmanager ohne Ballast.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Neuestes Release herunterladen**](https://github.com/cccccyccccc/fastZIP/releases) · [Benchmarks](#benchmarks) · [Unterstützte Formate](#unterstützte-formate)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · **Deutsch** · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP ist ein schlanker, werbefreier Desktop-Archivmanager auf Basis einer nativen Multi-Core-Rust-Engine. Riesige Archive öffnen verzögerungsfrei, Dateien lassen sich per `Leertaste` direkt im Speicher ansehen, Smart-Entpacken verhindert unordentliche Ordner und die Komprimierung nutzt die volle Hardwareleistung unter **Windows, macOS und Linux**.

| Stream-Entpack-Spitze (512 MB ZST / ZIP) | Prüf-Spitze (512 MB ZST / ZIP) | Silesia ZIP Entpacken (202,12 MiB) | Paralleles Entpacken ext. `.gz` (`7z`) |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Gemessen unter Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, vollständige Datenträger-I/O inkl. SHA-256-Prüfung (`fastzip-cli`). Siehe [vollständige Ergebnisse & 3-OS-CI](#benchmarks).</sub>

---

## Warum FastZIP?

- **Minimaler Zwei-Modi-Arbeitsbereich** — Nur **Durchsuchen** und **Packen** in der Kopfzeile, keine überladenen Menüs, keine Werbung, automatisches Hell/Dunkel-Design passend zum Betriebssystem.
- **Volle Multi-Core-Leistung** — Paralleles Packen, Entpacken und Prüfen für ZIP, 7Z (mit nativer x86-Ausführungsfilterung), Zstandard, GZIP, BZip2, XZ und LZ4 — selbst bei einzelnen großen `.zip`- und `.gz`-Dateien.
- **Smart-Entpacken** — Erkennt automatisch einzelne Wurzelordner im Archiv, damit Desktop und Downloads stets aufgeräumt bleiben.
- **Sofortiges QuickLook per `Leertaste`** — Code, Text, Bilder oder Hex-Dumps direkt im Speicher prüfen (`↑` / `↓` wechselt live) und nur markierte Dateien extrahieren.
- **Ein-Klick-Zeichensatzkorrektur** — Nahtloser Wechsel zwischen `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` und `Windows-1251` bei fehlerhaft kodierten Archivnamen.
- **Sauberes Entpacken** — Erkennt `__MACOSX`, `.DS_Store`, `Thumbs.db` sowie `desktop.ini` automatisch und überspringt sie beim Entpacken.
- **Alltagstaugliche Extras** — AES-Verschlüsselung (inkl. 7Z-Dateinamenverschlüsselung), geteilte Archive (`*.001`) ohne temporäre Kopien, Integritätstest, Single-Pass-Prüfsummen (`BLAKE3` / `SHA-256` / `CRC-32`), optionaler Windows-Defender-AMSI-Scan und **1-Klick-Windows-Kontextmenü** ohne Admin-Rechte.

---

## Benchmarks

Verglichen mit **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8** und **Bandizip 7.19** auf offiziellen Korpora (**Silesia** `202,12 MiB` / 12 Dateien + `silesia.tar` `202,15 MiB`, **enwik8** `95,37 MiB`), **2.000 kleinen Dateien** (`8,21 MiB`) und einem **512-MiB-Datenstrom** — stets mit realem Schreiben und SHA-256-Validierung.

### 1. Desktop-Workstation (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Offizielle Korpora (`Silesia` · `enwik8`) & kleine Dateien

| Workload | Aufgabe | FastZIP (`normal` falls nicht anders vermerkt) | Referenz (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Faktor |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 MiB, 12 Dateien) | ZIP Packen | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 Dateien) | ZIP Entpacken | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 Dateien) | Ext. ZIP (`7z`) Entpacken | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 MiB, 12 Dateien) | 7Z Packen / Entpacken | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Packen `0.98×` · Entpacken **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 MiB, 12 Dateien) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Entp. | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` erreicht `7z`-Niveau (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 MiB) | ZIP Packen / Entpacken | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Packen **27.96×** · Entpacken **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` / `.zip` (`7z`) Entpacken | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `BZ2` / `XZ` Entpacken | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` / `LZ4 (normal)` Entp. | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | Natives `zstd` / `lz4` bei Einzel-TAR schneller |
| **`enwik8`** (95,37 MiB) | ZIP Packen / Entpacken | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Packen **51.36×** · Entpacken **6.34×** 7-Zip |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Entpacken | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 MiB) | `7Z` / `BZ2` / `XZ` Entpacken | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2.000 kleine Dateien** (8,21 MiB) | ZIP / 7Z / `TAR.GZ` Entpacken | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. 512-MiB-Datenstrom & Prüfsummen (gleiches System)

| Workload | Format / Algo | Packen / Hash | Datenträger-Entpacken | Integritätstest | Vergleich |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **512-MiB-Stream** | `ZST` (`normal` / `fastest`-Test) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | **1.73×** schneller als `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **512-MiB-Stream** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **512-MiB-Stream** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **512-MiB-Stream** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | **1.56×** schneller als `lz4 -1` (`271.5 ms`) |
| **512-MiB-Stream** | Ext. `.gz` (`7z`, spekulativ parallel) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Entp. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **512-MiB-Stream** | Ext. `.zip` (`7z`, spekulativ parallel) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Entp. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **512-MiB-Stream** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Faire Einordnung:** FastZIP optimiert auf Multi-Core-Durchsatz und schnelles Entpacken. Im Standardprofil `normal` packt **7-Zip 26.06** etwas kleiner (`23.40%` vs `25.40%` bei `.7z`, `30.97%` vs `33.02%` bei `.zip` auf `Silesia Dir`), während `TAR.XZ` (`23.50%`) gleichzieht. Bei Einzelstrom-Kompression liegen `zstd -T0` und `lz4` CLI vorn (sowie `lz4` beim Entpacken einer einzelnen `.lz4` auf Windows-NVMe); FastZIP führt klar bei parallelem `.zip`, spekulativ parallelem Entpacken externer `.gz`/`.zip`, `.7z`/`.tar.xz`/`.tar.bz2` sowie Verzeichnissen mit vielen kleinen Dateien.

### 2. GitHub Actions Multi-Plattform-CI (`Linux` · `macOS` · `Windows`)

Gemessen im öffentlichen Workflow Run [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) gegen **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** und **gzip**:

| Workload | Testfall (`normal` falls nicht vermerkt) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 MiB) | `ZIP` Packen | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 MiB) | `ZIP` Entpacken | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 MiB) | Ext. `ZIP` (`7z`) Entpacken | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` Entp. | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` (`7z`) Entpacken | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 MiB) | `ZIP` Entpacken | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Entpacken | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2.000 kleine Dateien** (8,21 MiB) | `ZIP` / `7Z` Entpacken | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Vollständige Rohdaten finden Sie in der [englischen README unter Benchmarks](../README.md#benchmarks). Skript: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · 3-OS-CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Unterstützte Formate

| Format | Endungen | Packen | Entpacken | Passwort / Verschlüsselung | Geteilte Archive |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Ja | Ja | Ja (AES) | Ja |
| **7-Zip** | `.7z` | Ja | Ja | Ja (AES + Dateinamen) | Ja |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Ja | Ja | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Ja | Ja | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Ja | Ja | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Ja | Ja | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Ja | Ja | — | — |
| **Tar** | `.tar` | Ja | Ja | — | — |
| **ISO 9660** | `.iso` | Nein | Ja | — | — |
| **WIM** | `.wim` | Nein | Auflisten | — | — |
| **RAR** | `.rar` | Nein | Ja¹ | Ja¹ | Ja¹ |

> ¹ RAR-Entpacken nutzt eine lokal installierte `unrar`- / `rar`-Binärdatei.

---

## Download & Schnellstart

1. Lade das neueste Installationsprogramm oder die portable Version für **Windows, macOS oder Linux** aus [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases) herunter.
2. Ziehe ein Archiv ins Fenster zum Durchsuchen/Entpacken oder Dateien und Ordner zum Komprimieren.
3. *(Optional unter Windows)* Öffne die **Einstellungen (`Ctrl+,`)** und aktiviere per 1-Klick ohne Admin-Rechte das **Windows-Kontextmenü** für **Smart-Entpacken** und **Mit FastZIP komprimieren**.

| Tastenkürzel | Aktion |
| :--- | :--- |
| `Space` | QuickLook-Vorschau öffnen / schließen |
| `↑` / `↓` | Auswahl bewegen (Vorschau aktualisiert sich live) |
| `Ctrl+K` | Befehlspalette öffnen |
| `Ctrl+,` | Einstellungen öffnen |

<details>
<summary>CLI-Kurzreferenz (<code>fastzip-cli</code>)</summary>

Für Skripte, Server und Benchmarks steht zudem `fastzip-cli` ohne GUI-Abhängigkeiten bereit:

```bash
# Inhalt auflisten und Integrität prüfen
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Smart-Entpacken (inkl. Codepage) und Prüfsummen berechnen
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Multi-Core-Komprimierung mit Verschlüsselung oder Zstd-Wörterbuch
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Eingebauter Hardware-Codec-Benchmark
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Aus dem Quellcode kompilieren</summary>

Benötigt **Rust** (Edition 2024), **Node.js 22+** und **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Nur CLI für Server oder Container (ohne GUI-Abhängigkeiten):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Mitwirken & Lizenz

- **Changelog:** [CHANGELOG.md](../CHANGELOG.md)
- **Mitwirken:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Sicherheit:** [SECURITY.md](../SECURITY.md)
- **Lizenz:** [GNU General Public License v3.0](../LICENSE)
