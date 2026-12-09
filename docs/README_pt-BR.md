<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Um compactador open-source rápido, discreto e feito para não atrapalhar.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Baixar versão mais recente**](https://github.com/cccccyccccc/fastZIP/releases) · [Benchmarks](#benchmarks) · [Formatos suportados](#formatos-suportados)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · **Português** · [Русский](README_ru.md) · [العربية](README_ar.md) · [Türkçe](README_tr.md)

</div>

---

O FastZIP é um gerenciador de arquivos compactados leve e sem anúncios, impulsionado por um motor nativo em Rust multi-core. Abra arquivos gigantes instantaneamente, visualize conteúdos com um toque na `Barra de Espaço`, extraia sem bagunçar suas pastas e compacte na velocidade máxima do hardware em **Windows, macOS e Linux**.

| Pico extração stream (512 MB ZST / ZIP) | Pico verificação (512 MB ZST / ZIP) | Extração Silesia ZIP (202,12 MiB) | Extração paralela `.gz` externo (`7z`) |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Medido no Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, escrita real em disco com verificação SHA-256 (`fastzip-cli`). Veja [tabelas completas e resultados CI em 3 SOs](#benchmarks) abaixo.</sub>

---

## Por que o FastZIP?

- **Área de trabalho minimalista de 2 modos** — Apenas **Explorar** e **Empacotar** no cabeçalho, sem menus poluídos, sem anúncios e com tema claro/escuro automático acompanhando o sistema.
- **Velocidade multi-core completa** — Compactação, descompactação e verificação paralelas em ZIP, 7Z (com filtro nativo x86 para executáveis), Zstandard, GZIP, BZip2, XZ e LZ4 — inclusive em um único arquivo grande `.zip` ou `.gz`.
- **Extração inteligente (zero bagunça)** — Detecta automaticamente quando o arquivo contém uma única pasta raiz para manter Área de Trabalho e Downloads organizados.
- **QuickLook instantâneo com `Espaço`** — Visualize código-fonte, texto, imagens ou dump hexadecimal direto na memória (`↑` / `↓` atualiza ao vivo) e extraia apenas os itens selecionados.
- **Correção de codificação em 1 clique** — Alterne entre `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` e `Windows-1251` para corrigir nomes com caracteres quebrados.
- **Extração limpa** — Identifica e ignora automaticamente sobras de sistema como `__MACOSX`, `.DS_Store`, `Thumbs.db` e `desktop.ini`.
- **Recursos essenciais incluídos** — Criptografia AES (incluindo ocultação de nomes no 7Z), volumes divididos `*.001` sem cópias temporárias, teste de integridade, somas `BLAKE3` / `SHA-256` / `CRC-32` em passagem única, verificação opcional Windows Defender AMSI e **menu de contexto do Windows em 1 clique** (sem privilégios de administrador).

---

## Benchmarks

Avaliado frente a **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8** e **Bandizip 7.19** nos corpora oficiais (**Silesia** `202,12 MiB` / 12 arquivos + `silesia.tar` `202,15 MiB`, **enwik8** `95,37 MiB`), **2.000 arquivos pequenos** (`8,21 MiB`) e um fluxo de **512 MiB** — todos gravando em disco e validando SHA-256.

### 1. Estação Desktop (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Corpora oficiais (`Silesia` · `enwik8`) e arquivos pequenos

| Carga | Operação | FastZIP (`normal` salvo indicação) | Referência (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Ganho |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 MiB, 12 arq.) | Compactar ZIP | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 arq.) | Extrair ZIP | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 arq.) | Ext. ZIP (`7z`) Extrair | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 MiB, 12 arq.) | 7Z Comp. / Ext. | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Comp. `0.98×` · Ext. **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 MiB, 12 arq.) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` Ext. | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` empata com `7z` (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 MiB) | ZIP Comp. / Ext. | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Comp. **27.96×** · Ext. **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` / `.zip` (`7z`) Extrair | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `BZ2` / `XZ` Extrair | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` / `LZ4 (normal)` Ext. | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | CLIs `zstd` / `lz4` mais rápidos em TAR único |
| **`enwik8`** (95,37 MiB) | ZIP Comp. / Ext. | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Comp. **51.36×** · Ext. **6.34×** 7-Zip |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Extrair | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 MiB) | `7Z` / `BZ2` / `XZ` Extrair | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2.000 arq. pequenos** (8,21 MiB) | ZIP / 7Z / `TAR.GZ` Extrair | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. Fluxo de 512 MiB e checksums (mesma estação)

| Carga | Formato / Algo | Comp. / Hash | Extração em disco | Teste de integridade | Comparativo |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **Fluxo 512 MiB** | `ZST` (`normal` / teste `fastest`) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | **1.73×** mais rápido que `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **Fluxo 512 MiB** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **Fluxo 512 MiB** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **Fluxo 512 MiB** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | **1.56×** mais rápido que `lz4 -1` (`271.5 ms`) |
| **Fluxo 512 MiB** | Ext. `.gz` (`7z`, paralelo especulativo) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Ext. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **Fluxo 512 MiB** | Ext. `.zip` (`7z`, paralelo especulativo) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Ext. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **Fluxo 512 MiB** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Compromissos transparentes:** O FastZIP prioriza vazão multi-core e descompressão rápida. No padrão `normal`, o **7-Zip 26.06** obtém taxas ligeiramente menores (`23.40%` vs `25.40%` em `.7z` no `Silesia Dir`, `30.97%` vs `33.02%` em `.zip`), enquanto `TAR.XZ` (`23.50%`) empata. Em fluxos únicos, `zstd -T0` e `lz4` comprimem mais rápido (e `lz4` extrai um único `.lz4` mais rápido em NVMe no Windows), enquanto o FastZIP lidera em `.zip` multi-core, extração paralela especulativa de `.gz`/`.zip` externos, `.7z`/`.tar.xz`/`.tar.bz2` e pastas com milhares de arquivos pequenos.

### 2. GitHub Actions CI multiplataforma (`Linux` · `macOS` · `Windows`)

Execução pública [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) contra **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** e **gzip**:

| Carga | Caso (`normal` salvo indicação) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 MiB) | Compactação `ZIP` | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 MiB) | Extração `ZIP` | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 MiB) | Ext. `ZIP` (`7z`) Extrair | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` Ext. | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 MiB) | Ext. `.gz` (`7z`) Extrair | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 MiB) | Extração `ZIP` | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 MiB) | Ext. `.gz` (`7z`) Extrair | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2.000 arq. pequenos** (8,21 MiB) | Extração `ZIP` / `7Z` | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Tabelas completas disponíveis na [seção Benchmarks do README em inglês](../README.md#benchmarks). Script: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · Workflow CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Formatos suportados

| Formato | Extensões | Compactar | Extrair | Senha / Criptografia | Volumes divididos |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Sim | Sim | Sim (AES) | Sim |
| **7-Zip** | `.7z` | Sim | Sim | Sim (AES + nomes) | Sim |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Sim | Sim | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Sim | Sim | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Sim | Sim | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Sim | Sim | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Sim | Sim | — | — |
| **Tar** | `.tar` | Sim | Sim | — | — |
| **ISO 9660** | `.iso` | Não | Sim | — | — |
| **WIM** | `.wim` | Não | Listar | — | — |
| **RAR** | `.rar` | Não | Sim¹ | Sim¹ | Sim¹ |

> ¹ A extração RAR usa um binário `unrar` / `rar` instalado no sistema.

---

## Download e início rápido

1. Baixe o instalador ou versão portátil para **Windows, macOS ou Linux** em [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. Arraste um arquivo compactado para a janela para navegar ou extrair, ou arraste arquivos e pastas para compactar.
3. *(Opcional no Windows)* Abra **Configurações (`Ctrl+,`)** e ative com 1 clique o **Menu de contexto do Windows** (sem permissão de administrador) para adicionar **Extração inteligente** e **Compactar com FastZIP**.

| Atalho | Ação |
| :--- | :--- |
| `Space` | Abrir / fechar visualização QuickLook |
| `↑` / `↓` | Mover seleção (atualiza QuickLook ao vivo) |
| `Ctrl+K` | Abrir paleta de comandos |
| `Ctrl+,` | Abrir configurações |

<details>
<summary>Referência rápida da CLI (<code>fastzip-cli</code>)</summary>

O FastZIP também inclui `fastzip-cli`, um binário autônomo sem interface gráfica para scripts, servidores e benchmarks:

```bash
# Listar conteúdo e testar integridade
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Extração inteligente (incluindo codepages) e checksums
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Compactação multi-core com criptografia ou dicionário Zstd
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Benchmark de codecs integrado
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Compilar a partir do código-fonte</summary>

Requer **Rust** (Edition 2024), **Node.js 22+** e **pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Para servidores sem interface gráfica (somente CLI):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Contribuição e licença

- **Histórico:** [CHANGELOG.md](../CHANGELOG.md)
- **Contribuir:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Segurança:** [SECURITY.md](../SECURITY.md)
- **Licença:** [GNU General Public License v3.0](../LICENSE)
