<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Un archivador de código abierto rápido, silencioso y diseñado para no estorbar.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Descargar última versión**](https://github.com/cccccyccccc/fastZIP/releases) · [Benchmarks](#benchmarks) · [Formatos compatibles](#formatos-compatibles)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · **Español** · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

FastZIP es un gestor de archivos comprimidos ligero y sin anuncios impulsado por un motor Rust multinúcleo nativo. Abre archivos enormes al instante, previsualiza con solo pulsar `Espacio`, extrae de forma inteligente sin desordenar tus carpetas y comprime al máximo rendimiento en **Windows, macOS y Linux**.

| Pico extracción stream (512 MB ZST / ZIP) | Pico verificación (512 MB ZST / ZIP) | Extracción Silesia ZIP (202,12 MiB) | Extracción paralela `.gz` externo (`7z`) |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Medido en Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, escritura real en disco con verificación SHA-256 (`fastzip-cli`). Consulta las [tablas completas y resultados CI en 3 SO](#benchmarks) más abajo.</sub>

---

## ¿Por qué FastZIP?

- **Interfaz minimalista en 2 modos** — Solo **Explorar** y **Empaquetar** en la barra superior, sin menús sobrecargados ni anuncios, con apariencia translúcida clara/oscura automática según tu sistema.
- **Velocidad multinúcleo total** — Compresión, descompresión y verificación paralelas en ZIP, 7Z (con filtrado nativo x86 de ejecutables), Zstandard, GZIP, BZip2, XZ y LZ4, incluso dentro de un único archivo `.zip` o `.gz` grande.
- **Extracción inteligente (sin desorden)** — Detecta automáticamente si un archivo envuelve su contenido en una carpeta raíz única para no llenar tu Escritorio o Descargas de archivos sueltos.
- **Vista rápida QuickLook con `Espacio`** — Inspecciona código, texto, imágenes o volcado hexadecimal directamente en memoria (`↑` / `↓` actualiza en vivo) y extrae solo los elementos elegidos.
- **Corrección de codificación en un clic** — Cambia al vuelo entre `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` y `Windows-1251` para arreglar nombres de archivo con caracteres corruptos.
- **Extracción limpia** — Detecta y omite automáticamente archivos basura del sistema como `__MACOSX`, `.DS_Store`, `Thumbs.db` y `desktop.ini`.
- **Herramientas diarias incluidas** — Cifrado AES (incluido ocultamiento de nombres en 7Z), volúmenes divididos `*.001` sin copias temporales, prueba de integridad, sumas `BLAKE3` / `SHA-256` / `CRC-32` en una sola pasada, escaneo opcional con Windows Defender AMSI y **menú contextual en Windows en 1 clic** (sin permisos de administrador).

---

## Benchmarks

Evaluado frente a **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8** y **Bandizip 7.19** sobre los corpus oficiales (**Silesia** `202,12 MiB` / 12 archivos + `silesia.tar` `202,15 MiB`, **enwik8** `95,37 MiB`), **2.000 archivos pequeños** (`8,21 MiB`) y un flujo de **512 MiB**, siempre con escritura real en disco y validación SHA-256.

### 1. Estación de trabajo (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Corpus oficiales (`Silesia` · `enwik8`) y archivos pequeños

| Carga | Tarea | FastZIP (`normal` salvo indicación) | Competidor (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Aceleración |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 MiB, 12 arch.) | Comprimir ZIP | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 arch.) | Extraer ZIP | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 arch.) | Ext. ZIP (`7z`) Extraer | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 MiB, 12 arch.) | 7Z Comp. / Ext. | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Comp. `0.98×` · Ext. **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 MiB, 12 arch.) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Ext. | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` iguala a `7z` (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 MiB) | ZIP Comp. / Ext. | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Comp. **27.96×** · Ext. **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` / `.zip` (`7z`) Extraer | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `BZ2` / `XZ` Extraer | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` / `LZ4 (normal)` Ext. | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | `zstd` / `lz4` nativos más rápidos en TAR único |
| **`enwik8`** (95,37 MiB) | ZIP Comp. / Ext. | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Comp. **51.36×** · Ext. **6.34×** 7-Zip |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Extraer | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 MiB) | `7Z` / `BZ2` / `XZ` Extraer | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2.000 arch. pequeños** (8,21 MiB) | ZIP / 7Z / `TAR.GZ` Extraer | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. Flujo de 512 MiB y sumas de verificación (misma estación)

| Carga | Formato / Algo | Comp. / Hash | Extracción disco | Prueba integridad | Referencia |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **Flujo 512 MiB** | `ZST` (`normal` / test `fastest`) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | **1.73×** más rápido que `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **Flujo 512 MiB** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **Flujo 512 MiB** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **Flujo 512 MiB** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | **1.56×** más rápido que `lz4 -1` (`271.5 ms`) |
| **Flujo 512 MiB** | Ext. `.gz` (`7z`, paralelo especulativo) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Ext. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **Flujo 512 MiB** | Ext. `.zip` (`7z`, paralelo especulativo) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Ext. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **Flujo 512 MiB** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Equilibrio honesto:** FastZIP prioriza el rendimiento multinúcleo y la descompresión veloz. En `normal`, **7-Zip 26.06** mantiene una ligera ventaja de tamaño (`23.40%` vs `25.40%` en `.7z`, `30.97%` vs `33.02%` en `.zip` sobre `Silesia Dir`), mientras `TAR.XZ` (`23.50%`) empata. En compresión monohilo/única, `zstd -T0` y `lz4` CLI siguen siendo más rápidos (y `lz4` extrae antes un `.lz4` único en NVMe Windows), mientras FastZIP lidera en `.zip` multinúcleo, extracción especulativa de `.gz`/`.zip` externos, `.7z`/`.tar.xz`/`.tar.bz2` y directorios con miles de archivos pequeños.

### 2. CI multiplataforma en GitHub Actions (`Linux` · `macOS` · `Windows`)

Ejecución pública [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) frente a **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** y **gzip**:

| Carga | Caso (`normal` salvo indicación) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 MiB) | Compresión `ZIP` | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 MiB) | Extracción `ZIP` | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 MiB) | Ext. `ZIP` (`7z`) Extraer | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` Ext. | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` (`7z`) Extraer | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 MiB) | Extracción `ZIP` | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Extraer | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2.000 arch. pequeños** (8,21 MiB) | Extracción `ZIP` / `7Z` | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Consulta las tablas completas sin resumir en la [sección Benchmarks del README en inglés](../README.md#benchmarks). Script: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · Workflow CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Formatos compatibles

| Formato | Extensiones | Comprimir | Extraer | Contraseña / Cifrado | Volúmenes divididos |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Sí | Sí | Sí (AES) | Sí |
| **7-Zip** | `.7z` | Sí | Sí | Sí (AES + nombres) | Sí |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Sí | Sí | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Sí | Sí | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Sí | Sí | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Sí | Sí | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Sí | Sí | — | — |
| **Tar** | `.tar` | Sí | Sí | — | — |
| **ISO 9660** | `.iso` | No | Sí | — | — |
| **WIM** | `.wim` | No | Listar | — | — |
| **RAR** | `.rar` | No | Sí¹ | Sí¹ | Sí¹ |

> ¹ La extracción RAR utiliza `unrar` / `rar` instalado previamente en el sistema.

---

## Descarga e inicio rápido

1. Descarga el instalador o archivo portátil para **Windows, macOS o Linux** en [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. Arrastra un archivo comprimido a la ventana para explorarlo/extraerlo, o archivos y carpetas para comprimirlos.
3. *(Opcional en Windows)* Abre **Ajustes (`Ctrl+,`)** y activa el **Menú contextual de Windows** en 1 clic (sin permisos de administrador) para añadir **Extracción inteligente** y **Comprimir con FastZIP** al Explorador.

| Atajo | Acción |
| :--- | :--- |
| `Space` | Abrir / cerrar vista previa QuickLook |
| `↑` / `↓` | Mover selección (actualiza QuickLook en vivo) |
| `Ctrl+K` | Abrir paleta de comandos |
| `Ctrl+,` | Abrir ajustes |

<details>
<summary>Referencia rápida CLI (<code>fastzip-cli</code>)</summary>

FastZIP incluye además `fastzip-cli`, un binario sin interfaz gráfica pensado para scripts, servidores y benchmarks:

```bash
# Listar contenido y verificar integridad
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Extracción inteligente (incluye códigos de página) y hashes
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Compresión multinúcleo con cifrado o diccionario Zstd
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Benchmark integrado de códecs
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Compilar desde el código fuente</summary>

Requiere **Rust** (Edition 2024), **Node.js 22+** y **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Para servidores sin entorno gráfico (solo CLI):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Contribuir y licencia

- **Registro de cambios:** [CHANGELOG.md](../CHANGELOG.md)
- **Guía de contribución:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Política de seguridad:** [SECURITY.md](../SECURITY.md)
- **Licencia:** [GNU General Public License v3.0](../LICENSE)
