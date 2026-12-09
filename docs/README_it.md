<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Un gestore di archivi open source veloce, silenzioso ed essenziale.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Scarica l'ultima versione**](https://github.com/cccccyccccc/fastZIP/releases) · [Benchmark](#benchmark) · [Formati supportati](#formati-supportati)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · **Italiano** · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP è un gestore di archivi leggero e senza pubblicità basato su un motore Rust nativo multi-core. Apri archivi enormi in un istante, visualizza l'anteprima premendo `Spazio`, estrai in modo ordinato senza riempire le cartelle e comprimi alla massima velocità hardware su **Windows, macOS e Linux**.

| Picco estrazione stream (512 MB ZST / ZIP) | Picco verifica (512 MB ZST / ZIP) | Estrazione Silesia ZIP (202,12 MiB) | Estrazione parallela `.gz` esterno (`7z`) |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Misurato su Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, scrittura reale su disco con verifica SHA-256 (`fastzip-cli`). Vedi [tabelle complete e risultati CI su 3 OS](#benchmark) qui sotto.</sub>

---

## Perché FastZIP?

- **Spazio di lavoro minimale a 2 modalità** — Solo **Sfoglia** e **Comprimi** nell'intestazione, zero menu superflui, zero pubblicità e tema chiaro/scuro automatico in linea con il sistema.
- **Massima velocità multi-core** — Compressione, estrazione e verifica parallele per ZIP, 7Z (con filtraggio nativo x86 per eseguibili), Zstandard, GZIP, BZip2, XZ e LZ4, anche su singoli file `.zip` e `.gz` di grandi dimensioni.
- **Estrazione intelligente** — Rileva automaticamente se un archivio racchiude i file in una singola cartella radice, mantenendo ordinati Desktop e Download.
- **Anteprima istantanea QuickLook (`Spazio`)** — Ispeziona codice, testo, immagini o dump esadecimali direttamente in memoria (`↑` / `↓` aggiorna dal vivo) ed estrai solo i file selezionati.
- **Correzione codifica in un clic** — Passa facilmente tra `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` e `Windows-1251` per risolvere nomi di file illeggibili.
- **Estrazione pulita** — Rileva e ignora automaticamente file di sistema superflui come `__MACOSX`, `.DS_Store`, `Thumbs.db` e `desktop.ini`.
- **Funzioni essenziali integrate** — Crittografia AES (incluso occultamento nomi in 7Z), volumi divisi `*.001` senza copie temporanee, test di integrità, checksum single-pass `BLAKE3` / `SHA-256` / `CRC-32`, scansione opzionale Windows Defender AMSI e **menu contestuale Windows in 1 clic** (senza permessi di amministratore).

---

## Benchmark

Valutato rispetto a **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8** e **Bandizip 7.19** sui corpus ufficiali (**Silesia** `202,12 MiB` / 12 file + `silesia.tar` `202,15 MiB`, **enwik8** `95,37 MiB`), **2.000 file piccoli** (`8,21 MiB`) e uno stream da **512 MiB**, sempre con scrittura reale su disco e verifica SHA-256.

### 1. Workstation Desktop (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Corpus ufficiali (`Silesia` · `enwik8`) e file piccoli

| Carico | Operazione | FastZIP (`normal` salvo diversa nota) | Riferimento (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Rapporto |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 MiB, 12 file) | Compressione ZIP | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 file) | Estrazione ZIP | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 file) | Est. ZIP (`7z`) Estrazione | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 MiB, 12 file) | 7Z Comp. / Est. | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Comp. `0.98×` · Est. **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 MiB, 12 file) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Est. | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` eguaglia `7z` (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 MiB) | ZIP Comp. / Est. | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Comp. **27.96×** · Est. **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 MiB) | Est. `.gz` / `.zip` (`7z`) Estrazione | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `BZ2` / `XZ` Estrazione | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` / `LZ4 (normal)` Est. | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | CLI `zstd` / `lz4` più rapidi su singolo TAR |
| **`enwik8`** (95,37 MiB) | ZIP Comp. / Est. | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Comp. **51.36×** · Est. **6.34×** 7-Zip |
| **`enwik8`** (95,37 MiB) | Est. `.gz` (`7z`) Estrazione | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 MiB) | `7Z` / `BZ2` / `XZ` Estrazione | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2.000 file piccoli** (8,21 MiB) | ZIP / 7Z / `TAR.GZ` Estrazione | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. Stream 512 MiB e checksum (stessa workstation)

| Carico | Formato / Algo | Comp. / Hash | Estrazione disco | Test integrità | Confronto |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **Stream 512 MiB** | `ZST` (`normal` / test `fastest`) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | **1.73×** più veloce di `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **Stream 512 MiB** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **Stream 512 MiB** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **Stream 512 MiB** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | **1.56×** più veloce di `lz4 -1` (`271.5 ms`) |
| **Stream 512 MiB** | Est. `.gz` (`7z`, parallelo speculativo) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Est. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **Stream 512 MiB** | Est. `.zip` (`7z`, parallelo speculativo) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Est. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **Stream 512 MiB** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Bilancio trasparente:** FastZIP privilegia throughput multi-core ed estrazione rapida. Nel profilo predefinito `normal`, **7-Zip 26.06** mantiene rapporti di compressione leggermente più spinti (`23.40%` vs `25.40%` in `.7z` su `Silesia Dir`, `30.97%` vs `33.02%` in `.zip`), mentre `TAR.XZ` (`23.50%`) colma il divario. Sui singoli file, i tool dedicati `zstd -T0` e `lz4` comprimono più velocemente (e `lz4` estrae più rapidamente un singolo `.lz4` su NVMe Windows); FastZIP guida su `.zip` multi-core, estrazione speculativa parallela di `.gz`/`.zip` esterni, `.7z`/`.tar.xz`/`.tar.bz2` e cartelle con migliaia di file piccoli.

### 2. GitHub Actions CI multipiattaforma (`Linux` · `macOS` · `Windows`)

Run pubblico [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) contro **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** e **gzip**:

| Carico | Caso (`normal` salvo nota) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 MiB) | Compressione `ZIP` | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 MiB) | Estrazione `ZIP` | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 MiB) | Est. `ZIP` (`7z`) Estrazione | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` Est. | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 MiB) | Est. `.gz` (`7z`) Estrazione | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 MiB) | Estrazione `ZIP` | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 MiB) | Est. `.gz` (`7z`) Estrazione | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2.000 file piccoli** (8,21 MiB) | Estrazione `ZIP` / `7Z` | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Tabelle complete nella [sezione Benchmarks del README inglese](../README.md#benchmarks). Script: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · Workflow CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Formati supportati

| Formato | Estensioni | Compressione | Estrazione | Password / Crittografia | Volumi divisi |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Sì | Sì | Sì (AES) | Sì |
| **7-Zip** | `.7z` | Sì | Sì | Sì (AES + nomi) | Sì |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Sì | Sì | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Sì | Sì | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Sì | Sì | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Sì | Sì | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Sì | Sì | — | — |
| **Tar** | `.tar` | Sì | Sì | — | — |
| **ISO 9660** | `.iso` | No | Sì | — | — |
| **WIM** | `.wim` | No | Elenco | — | — |
| **RAR** | `.rar` | No | Sì¹ | Sì¹ | Sì¹ |

> ¹ L'estrazione RAR utilizza `unrar` / `rar` installato sul sistema.

---

## Download e avvio rapido

1. Scarica il programma di installazione o il pacchetto portatile per **Windows, macOS o Linux** da [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. Trascina un archivio nella finestra per esplorarlo o estrarlo, oppure file e cartelle per comprimerli.
3. *(Opzionale su Windows)* Apri **Impostazioni (`Ctrl+,`)** e attiva con un clic il **Menu contestuale di Windows** (senza privilegi di amministratore) per aggiungere **Estrazione intelligente** e **Comprimi con FastZIP**.

| Scorciatoia | Azione |
| :--- | :--- |
| `Space` | Apri / chiudi anteprima QuickLook |
| `↑` / `↓` | Sposta selezione (aggiorna QuickLook dal vivo) |
| `Ctrl+K` | Apri palette dei comandi |
| `Ctrl+,` | Apri impostazioni |

<details>
<summary>Riferimento rapido CLI (<code>fastzip-cli</code>)</summary>

Per script, server e benchmark è disponibile anche l'eseguibile autonomo `fastzip-cli` senza dipendenze grafiche:

```bash
# Elenca il contenuto e verifica l'integrità
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Estrazione intelligente (inclusi codepage) e checksum
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Compressione multi-core con crittografia o dizionario Zstd
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Benchmark hardware integrato
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Compilare dai sorgenti</summary>

Richiede **Rust** (Edition 2024), **Node.js 22+** e **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Solo CLI per server o container senza interfaccia grafica:

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Contributi e licenza

- **Changelog:** [CHANGELOG.md](../CHANGELOG.md)
- **Contribuire:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Sicurezza:** [SECURITY.md](../SECURITY.md)
- **Licenza:** [GNU General Public License v3.0](../LICENSE)
