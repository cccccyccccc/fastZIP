<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Un archiveur open source rapide, discret et conçu pour ne pas vous gêner.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Télécharger la dernière version**](https://github.com/cccccyccccc/fastZIP/releases) · [Performances](#performances) · [Formats pris en charge](#formats-pris-en-charge)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · **Français** · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP est un gestionnaire d'archives léger et sans publicité animé par un moteur Rust natif multi-cœurs. Ouvrez instantanément d'énormes archives, prévisualisez les fichiers d'une simple pression sur `Espace`, extrayez proprement sans encombrer vos dossiers et compressez à pleine vitesse matérielle sur **Windows, macOS et Linux**.

| Extraction flux crête (512 Mo ZST / ZIP) | Vérification crête (512 Mo ZST / ZIP) | Extraction Silesia ZIP (202,12 Mio) | Extraction parallèle `.gz` externe (`7z`) |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Mesuré sous Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, écriture disque réelle avec vérification SHA-256 (`fastzip-cli`). Voir les [tableaux complets et résultats CI 3 OS](#performances) ci-dessous.</sub>

---

## Pourquoi FastZIP ?

- **Espace de travail minimal à 2 modes** — Uniquement **Parcourir** et **Compresser** dans l'en-tête, zéro menu superflu, zéro publicité et thème clair/sombre adaptatif.
- **Vitesse multi-cœurs sur toute la ligne** — Compression, décompression et vérification parallèles pour ZIP, 7Z (filtrage exécutables x86), Zstandard, GZIP, BZip2, XZ et LZ4, même pour un seul gros fichier `.zip` ou `.gz`.
- **Extraction intelligente** — Détecte automatiquement les dossiers racines uniques afin d'éviter d'éparpiller des centaines de fichiers sur votre Bureau ou dans Téléchargements.
- **Aperçu instantané via `Espace`** — Inspectez code source, texte, images ou hexadécimal directement en mémoire (navigation en direct avec `↑` / `↓`) et n'extrayez que les éléments voulus.
- **Correction d'encodage en un clic** — Basculez entre `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` et `Windows-1251` pour corriger les noms de fichiers corrompus.
- **Extraction propre (filtre OS)** — Repère automatiquement `__MACOSX`, `.DS_Store`, `Thumbs.db` et `desktop.ini` pour les ignorer proprement.
- **Fonctions essentielles incluses** — Chiffrement AES (dont masquage des noms 7Z), création et lecture directe de volumes fractionnés `*.001`, test d'intégrité, sommes `BLAKE3` / `SHA-256` / `CRC-32` en un passage, analyse optionnelle Windows Defender AMSI et **menu contextuel Windows en 1 clic** (sans droits administrateur).

---

## Performances

Évalué face aux derniers outils de référence (**7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8**, **Bandizip 7.19**) sur les corpus officiels (**Silesia** `202,12 Mio` / 12 fichiers + `silesia.tar` `202,15 Mio`, **enwik8** `95,37 Mio`), **2 000 petits fichiers** (`8,21 Mio`) et un flux de **512 Mio** — avec écriture réelle sur disque et contrôle SHA-256.

### 1. Station de travail (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Corpus officiels (`Silesia` · `enwik8`) et petits fichiers

| Charge | Opération | FastZIP (`normal` sauf mention) | Référence (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Gain de vitesse |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 Mio, 12 fichiers) | Compression ZIP | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 Mio, 12 fichiers) | Extraction ZIP | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 Mio, 12 fichiers) | Ext. ZIP (`7z`) Extraction | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 Mio, 12 fichiers) | 7Z Comp. / Ext. | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Comp. `0.98×` · Ext. **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 Mio, 12 fichiers) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Ext. | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` égale `7z` (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 Mio) | ZIP Comp. / Ext. | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Comp. **27.96×** · Ext. **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 Mio) | Ext. `.gz` / `.zip` (`7z`) Extraction | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 Mio) | `BZ2` / `XZ` Extraction | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 Mio) | `ZST (fastest)` / `LZ4 (normal)` Ext. | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | `zstd` / `lz4` natifs plus rapides sur TAR simple |
| **`enwik8`** (95,37 Mio) | ZIP Comp. / Ext. | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Comp. **51.36×** · Ext. **6.34×** 7-Zip |
| **`enwik8`** (95,37 Mio) | Ext. `.gz` (`7z`) Extraction | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 Mio) | `7Z` / `BZ2` / `XZ` Extraction | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2 000 petits fichiers** (8,21 Mio) | ZIP / 7Z / `TAR.GZ` Extraction | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. Flux 512 Mio et sommes de contrôle (même station)

| Charge | Format / Algo | Comp. / Hash | Extraction disque | Test d'intégrité | Comparaison |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **Flux 512 Mio** | `ZST` (`normal` / test `fastest`) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | **1.73×** vs `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **Flux 512 Mio** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **Flux 512 Mio** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **Flux 512 Mio** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | **1.56×** vs `lz4 -1` (`271.5 ms`) |
| **Flux 512 Mio** | Ext. `.gz` (`7z`, parallèle spéculatif) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Ext. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **Flux 512 Mio** | Ext. `.zip` (`7z`, parallèle spéculatif) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Ext. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **Flux 512 Mio** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Compromis assumés :** FastZIP privilégie le débit multi-cœurs et l'extraction rapide. Par défaut (`normal`), **7-Zip 26.06** conserve un léger avantage de compacité (`23.40%` vs `25.40%` en `.7z` sur `Silesia Dir`, `30.97%` vs `33.02%` en `.zip`), mais `TAR.XZ` (`23.50%`) comble l'écart. En mono-flux, `zstd -T0` et `lz4` restent plus rapides en compression simple (et `lz4` en extraction d'un `.lz4` unique sous NVMe Windows), tandis que FastZIP domine sur `.zip` multi-cœurs, l'extraction spéculative de `.gz`/`.zip` externes, `.7z`/`.tar.xz`/`.tar.bz2` et les dossiers à milliers de petits fichiers.

### 2. GitHub Actions CI multiplateforme (`Linux` · `macOS` · `Windows`)

Exécution publique [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) face à **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** et **gzip** :

| Charge | Cas (`normal` sauf mention) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 Mio) | Compression `ZIP` | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 Mio) | Extraction `ZIP` | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 Mio) | Ext. `ZIP` (`7z`) Extraction | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 Mio) | `TAR.ZST (fastest)` / `TAR.LZ4` Ext. | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 Mio) | Ext. `.gz` (`7z`) Extraction | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 Mio) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 Mio) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 Mio) | Extraction `ZIP` | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 Mio) | Ext. `.gz` (`7z`) Extraction | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2 000 petits fichiers** (8,21 Mio) | Extraction `ZIP` / `7Z` | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Tableaux bruts complets dans la [section Benchmarks du README anglais](../README.md#benchmarks). Script reproductible : [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · Workflow CI 3 OS : [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Formats pris en charge

| Format | Extensions | Compression | Extraction | Mot de passe / Chiffrement | Volumes fractionnés |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Oui | Oui | Oui (AES) | Oui |
| **7-Zip** | `.7z` | Oui | Oui | Oui (AES + noms) | Oui |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Oui | Oui | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Oui | Oui | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Oui | Oui | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Oui | Oui | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Oui | Oui | — | — |
| **Tar** | `.tar` | Oui | Oui | — | — |
| **ISO 9660** | `.iso` | Non | Oui | — | — |
| **WIM** | `.wim` | Non | Liste | — | — |
| **RAR** | `.rar` | Non | Oui¹ | Oui¹ | Oui¹ |

> ¹ L'extraction RAR s'appuie sur `unrar` / `rar` installé sur le système.

---

## Téléchargement et démarrage rapide

1. Téléchargez l'installateur ou l'archive portable pour **Windows, macOS ou Linux** depuis [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. Glissez-déposez une archive dans la fenêtre pour l'inspecter/extraire, ou des fichiers et dossiers pour les compresser.
3. *(Optionnel sur Windows)* Dans **Paramètres (`Ctrl+,`)**, activez le **Menu contextuel Windows** en 1 clic (sans élévation) pour ajouter **Extraction intelligente** et **Compresser avec FastZIP** à l'Explorateur.

| Raccourci | Action |
| :--- | :--- |
| `Space` | Ouvrir / fermer l'aperçu QuickLook |
| `↑` / `↓` | Changer de fichier (aperçu mis à jour en direct) |
| `Ctrl+K` | Ouvrir la palette de commandes |
| `Ctrl+,` | Ouvrir les paramètres |

<details>
<summary>Référence rapide CLI (<code>fastzip-cli</code>)</summary>

FastZIP fournit aussi un binaire en ligne de commande autonome (`fastzip-cli`) sans dépendance graphique :

```bash
# Lister le contenu et tester l'intégrité
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Extraction intelligente (dont anciens encodages) et empreintes
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Compression multi-cœurs avec chiffrement ou dictionnaire Zstd
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Benchmark matériel intégré
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Compiler depuis les sources</summary>

Requiert **Rust** (Edition 2024), **Node.js 22+** et **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Pour serveurs ou conteneurs sans interface graphique (CLI uniquement) :

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Contribution et licence

- **Historique :** [CHANGELOG.md](../CHANGELOG.md)
- **Contribuer :** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Sécurité :** [SECURITY.md](../SECURITY.md)
- **Licence :** [GNU General Public License v3.0](../LICENSE)
