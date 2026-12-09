<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**Hızlı, sade ve yolunuza çıkmayan açık kaynak arşiv yöneticisi.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**Son Sürümü İndir**](https://github.com/cccccyccccc/fastZIP/releases) · [Performans Testleri](#performans-testleri) · [Desteklenen Biçimler](#desteklenen-biçimler)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · [العربية](README_ar.md) · **Türkçe**

</div>

---

FastZIP, yerel çok çekirdekli Rust motoruyla çalışan hafif ve reklamsız bir masaüstü arşiv yöneticisidir. Dev arşivleri anında açın, `Space` tuşuna basarak içerikleri çıkartmadan önizleyin, klasörleri dağıtmadan akıllıca çıkartın ve **Windows, macOS ve Linux** üzerinde tam donanım hızında sıkıştırın.

| Akış Çıkartma Zirvesi (512 MB ZST / ZIP) | Doğrulama Zirvesi (512 MB ZST / ZIP) | Resmi Silesia ZIP Çıkartma (202,12 MiB) | Harici `7z` `.gz` Paralel Çıkartma |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>Ölçüm ortamı: Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe, diske gerçek yazma ve SHA-256 doğrulaması dahil (`fastzip-cli`). Ayrıntılar için aşağıdaki [Performans Testleri](#performans-testleri) bölümüne bakın.</sub>

---

## Neden FastZIP?

- **Minimal İki Modlu Çalışma Alanı** — Üst çubukta yalnızca **Gözat** ve **Paketle**, karmaşık menü ve reklam yok; sistem temasına otomatik uyum sağlayan açık/koyu cam tasarım.
- **Her Biçimde Tam Çok Çekirdek Hızı** — ZIP, 7Z (yerel x86 çalıştırılabilir dosya filtresiyle), Zstandard, GZIP, BZip2, XZ ve LZ4 için paralel sıkıştırma, çıkartma ve bütünlük kontrolü; tek bir büyük `.zip` veya `.gz` dosyasında bile çok çekirdekli hız.
- **Akıllı Çıkartma** — Arşivin tek bir kök klasör içerip içermediğini otomatik algılar, Masaüstü veya İndirilenler klasörünü dağıtmaz.
- **`Space` ile Anında QuickLook** — Kaynak kodu, metin, görsel veya ikili hex dökümlerini doğrudan bellekten önizleyin (`↑` / `↓` ile canlı geçiş) ve yalnızca seçili dosyaları çıkartın.
- **Tek Tıkla Karakter Kodlaması Düzeltme** — Bozuk dosya adları için araç çubuğundan `Auto`, `UTF-8`, `GBK`, `Shift-JIS`, `EUC-KR` ve `Windows-1251` arasında geçiş yapın.
- **Temiz Çıkartma** — `__MACOSX`, `.DS_Store`, `Thumbs.db` ve `desktop.ini` kalıntılarını otomatik tanıyıp atlar.
- **Günlük Araçlar Dahil** — AES şifreleme (7Z dosya adı gizleme dahil), geçici kopyasız `*.001` bölünmüş arşiv oluşturma ve okuma, bütünlük testi, tek geçişli `BLAKE3` / `SHA-256` / `CRC-32` özetleri, isteğe bağlı Windows Defender AMSI taraması ve **yönetici izni gerektirmeyen 1 tık Windows sağ tık menüsü**.

---

## Performans Testleri

En güncel referans araçlarla (**7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.11.1**, **pigz 2.8**, **Bandizip 7.19**) resmi veri setleri (**Silesia** `202,12 MiB` / 12 dosya + `silesia.tar` `202,15 MiB`, **enwik8** `95,37 MiB`), **2.000 küçük dosya** (`8,21 MiB`) ve **512 MiB** akış üzerinde diske yazma + SHA-256 doğrulamalı ölçümler:

### 1. Masaüstü İş İstasyonu (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### A. Resmi Veri Setleri (`Silesia` · `enwik8`) ve Küçük Dosyalar

| İş Yükü | Görev | FastZIP (aksi belirtilmedikçe `normal`) | Rakip (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | Hız Oranı |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202,12 MiB, 12 d.) | ZIP Sıkıştırma | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 d.) | ZIP Çıkartma | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202,12 MiB, 12 d.) | Harici ZIP (`7z`) Çıkartma | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202,12 MiB, 12 d.) | 7Z Sık. / Çık. | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | Sık. `0.98×` · Çık. **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202,12 MiB, 12 d.) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ`, `7z` oranına denk (`23.50%` vs `23.40%`) |
| **`silesia.tar`** (202,15 MiB) | ZIP Sık. / Çık. | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | Sık. **27.96×** · Çık. **4.68×** 7-Zip |
| **`silesia.tar`** (202,15 MiB) | Harici `.gz` / `.zip` (`7z`) Çık. | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `BZ2` / `XZ` Çıkartma | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` / `LZ4 (normal)` | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | Yerel `zstd`/`lz4` tek TAR'da daha hızlı |
| **`enwik8`** (95,37 MiB) | ZIP Sık. / Çık. | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | Sık. **51.36×** · Çık. **6.34×** 7-Zip |
| **`enwik8`** (95,37 MiB) | Harici `.gz` (`7z`) Çıkartma | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95,37 MiB) | `7Z` / `BZ2` / `XZ` Çıkartma | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2.000 küçük dosya** (8,21 MiB) | ZIP / 7Z / `TAR.GZ` Çıkartma | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### B. 512 MiB Akış ve Doğrulama Özetleri (Aynı İş İstasyonu)

| İş Yükü | Biçim / Algoritma | Sıkıştırma / Özet | Diske Çıkartma | Bütünlük Testi | Karşılaştırma |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **512 MiB Akış** | `ZST` (`normal` / `fastest` test) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | `zstd -T0 -3` (`274.4 ms`, `0.09%`) karşısında **1.73×** hızlı |
| **512 MiB Akış** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **512 MiB Akış** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **512 MiB Akış** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | `lz4 -1` (`271.5 ms`) karşısında **1.56×** hızlı |
| **512 MiB Akış** | Harici `.gz` (`7z`, tahmini paralel) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | Çık. **3.14×** · Test **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **512 MiB Akış** | Harici `.zip` (`7z`, tahmini paralel) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | Çık. **2.20×** · Test **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **512 MiB Akış** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **Dürüst Denge Notu:** FastZIP çok çekirdekli veri akışını ve hızlı çıkartmayı önceliklendirir. Varsayılan `normal` ayarda **7-Zip 26.06** biraz daha yüksek sıkıştırma oranı sunar (`Silesia Dir` üzerinde `.7z` için `23.40%` vs `25.40%`, `.zip` için `30.97%` vs `33.02%`), `TAR.XZ` (`23.50%`) ise farkı kapatır. Tekli akış sıkıştırmada `zstd -T0` ve `lz4` CLI daha hızlıdır (ayrıca Windows NVMe'de tek `.lz4` çıkartmada `lz4` öndedir); FastZIP çok çekirdekli `.zip`, harici `.gz`/`.zip` tahmini paralel çıkartma, `.7z`/`.tar.xz`/`.tar.bz2` ve binlerce küçük dosya çıkartmada belirgin şekilde öndedir.

### 2. Çoklu Platform GitHub Actions CI (`Linux` · `macOS` · `Windows`)

Herkese açık [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) çalışması; **7-Zip 26.06**, **zstd v1.6.0**, **lz4 v1.10.0 / v1.11.1**, **pigz 2.8** ve sistem **gzip** ile:

| İş Yükü | Durum (aksi yoksa `normal`) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202,12 MiB) | `ZIP` Sıkıştırma | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202,12 MiB) | `ZIP` Çıkartma | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202,12 MiB) | Harici `ZIP` (`7z`) Çıkartma | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202,12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202,15 MiB) | Harici `.gz` (`7z`) Çıkartma | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202,15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202,15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95,37 MiB) | `ZIP` Çıkartma | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95,37 MiB) | Harici `.gz` (`7z`) Çıkartma | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2.000 küçük dosya** (8,21 MiB) | `ZIP` / `7Z` Çıkartma | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>Tüm ham tablolar için [İngilizce README Benchmarks bölümüne](../README.md#benchmarks) bakın. Betik: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · 3 OS CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## Desteklenen Biçimler

| Biçim | Uzantılar | Sıkıştırma | Çıkartma | Parola / Şifreleme | Bölünmüş Ciltler |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | Evet | Evet | Evet (AES) | Evet |
| **7-Zip** | `.7z` | Evet | Evet | Evet (AES + adlar) | Evet |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | Evet | Evet | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | Evet | Evet | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | Evet | Evet | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | Evet | Evet | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | Evet | Evet | — | — |
| **Tar** | `.tar` | Evet | Evet | — | — |
| **ISO 9660** | `.iso` | Hayır | Evet | — | — |
| **WIM** | `.wim` | Hayır | Listele | — | — |
| **RAR** | `.rar` | Hayır | Evet¹ | Evet¹ | Evet¹ |

> ¹ RAR çıkartma, sistemde kurulu `unrar` / `rar` aracını kullanır.

---

## İndirme ve Hızlı Başlangıç

1. [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases) üzerinden **Windows, macOS veya Linux** için yükleyiciyi ya da taşınabilir sürümü indirin.
2. İncelemek veya çıkartmak için bir arşivi, sıkıştırmak için dosya ve klasörleri pencereye sürükleyip bırakın.
3. *(Windows'ta isteğe bağlı)* **Ayarlar (`Ctrl+,`)** içinden yönetici izni olmadan tek tıkla **Windows Sağ Tık Menüsü** seçeneğini etkinleştirerek Dosya Gezgini'ne **Akıllı Çıkart** ve **FastZIP ile Sıkıştır** ekleyin.

| Kısayol | İşlev |
| :--- | :--- |
| `Space` | QuickLook önizlemesini aç / kapat |
| `↑` / `↓` | Seçimi taşı (QuickLook canlı güncellenir) |
| `Ctrl+K` | Komut Paletini aç |
| `Ctrl+,` | Ayarları aç |

<details>
<summary>Hızlı CLI Başvurusu (<code>fastzip-cli</code>)</summary>

Betikler, sunucular ve ölçümler için grafik arayüz bağımlılığı olmayan `fastzip-cli` de dahildir:

```bash
# İçeriği listeleme ve bütünlük testi
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# Akıllı çıkartma (kod sayfası dahil) ve özet hesaplama
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# Şifreleme veya Zstd sözlüğü ile çok çekirdekli sıkıştırma
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# Yerleşik donanım kodek kıyaslaması
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>Kaynaktan Derleme</summary>

**Rust** (Edition 2024), **Node.js 22+** ve **pnpm 10+** gerektirir.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

Arayüzsüz sunucular / konteynerler için (yalnızca CLI):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## Katkı ve Lisans

- **Değişiklik Günlüğü:** [CHANGELOG.md](../CHANGELOG.md)
- **Katkı Rehberi:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **Güvenlik Politikası:** [SECURITY.md](../SECURITY.md)
- **Lisans:** [GNU General Public License v3.0](../LICENSE)
