<div align="center">

<img src="../assets/fastzip-icon.png" width="96" height="96" alt="FastZIP" />

# FastZIP

**أداة أرشفة مفتوحة المصدر سريعة وهادئة وبلا إعلانات.**

[![CI](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/ci.yml)
[![Release](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml/badge.svg)](https://github.com/cccccyccccc/fastZIP/actions/workflows/release.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-2968f5.svg)](../LICENSE)
![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-18181b.svg)

[**تنزيل أحدث إصدار**](https://github.com/cccccyccccc/fastZIP/releases) · [اختبارات الأداء](#اختبارات-الأداء) · [الصيغ المدعومة](#الصيغ-المدعومة)

[English](../README.md) · [简体中文](README_zh.md) · [日本語](README_ja.md) · [한국어](README_ko.md) · [Français](README_fr.md) · [Deutsch](README_de.md) · [Español](README_es.md) · [Italiano](README_it.md) · [Português](README_pt-BR.md) · [Русский](README_ru.md) · **العربية** · [Türkçe](README_tr.md)

</div>

---

FastZIP هو مدير أرشيف خفيف وخالٍ من الإعلانات يعمل بمحرك Rust أصلي متعدد الأنوية. يفتح الأرشيفات الضخمة فوراً، ويعاين الملفات بضغطة على مفتاح المسافة `Space`، ويفك الضغط بذكاء دون إغراق مجلداتك بالملفات، ويضغط بأقصى سرعة عتادية على **Windows وmacOS وLinux**.

| ذروة فك البث (512 MB ZST / ZIP) | ذروة التحقق (512 MB ZST / ZIP) | فك Silesia ZIP الرسمي (202.12 MiB) | فك `.gz` خارجي (`7z`) بالتوازي |
| :---: | :---: | :---: | :---: |
| **`3,226.7 MB/s`** · **`2,322.5 MB/s`** | **`6,106.7 MB/s`** · **`4,138.8 MB/s`** | **`1,283.6 MB/s`** (`6.48×` 7-Zip 26.06 · `7.56×` Bandizip) | **`1,257.9 MB/s`** (`3.14×` 7-Zip 26.06) |

<sub>تم القياس على Windows 11 · AMD Ryzen 9 7940HX (16C/32T) · NVMe، مع الكتابة الفعلية على القرص والتحقق من SHA-256 (`fastzip-cli`). راجع [الجداول الكاملة ونتائج CI لأنظمة التشغيل الثلاثة](#اختبارات-الأداء) أدناه.</sub>

---

## لماذا FastZIP؟

- **واجهة بسيطة بوضعين فقط** — **تصفح** و**ضغط** فقط في الشريط العلوي، دون قوائم مزدحمة أو إعلانات، مع مظهر زجاجي فاتح/داكن يتبع النظام تلقائياً.
- **سرعة متعددة الأنوية في كل الصيغ** — ضغط وفك ضغط وتحقق متوازٍ لصيغ ZIP و7Z (مع تصفية تنفيذية x86) وZstandard وGZIP وBZip2 وXZ وLZ4، حتى للملفات المفردة الكبيرة `.zip` و`.gz`.
- **فك ضغط ذكي بلا فوضى** — يكتشف تلقائياً ما إذا كان الأرشيف يغلف محتوياته داخل مجلد جذر واحد حتى لا تتبعثر الملفات في سطح المكتب أو التنزيلات.
- **معاينة فورية QuickLook بمفتاح `Space`** — تصفح الشيفرة البرمجية أو النصوص أو الصور أو العرض الست عشري مباشرة من الذاكرة (`↑` / `↓` للتنقل الحي) واستخرج الملفات المحددة فقط.
- **إصلاح الترميز بنقرة واحدة** — بدّل بين `Auto` و`UTF-8` و`GBK` و`Shift-JIS` و`EUC-KR` و`Windows-1251` لإصلاح أسماء الملفات ذات الأحرف المشوهة.
- **استخراج نظيف** — يتعرف تلقائياً على مخلفات النظام مثل `__MACOSX` و`.DS_Store` و`Thumbs.db` و`desktop.ini` ويتجاوزها عند الفك.
- **أدوات يومية متكاملة** — تشفير AES (بما في ذلك إخفاء الأسماء في 7Z)، أجزاء مقسمة `*.001` دون نسخ مؤقت، اختبار السلامة، حساب تجزئة سريع بتمريرة واحدة (`BLAKE3` / `SHA-256` / `CRC-32`)، فحص اختياري عبر Windows Defender AMSI، و**قائمة سياق Windows بنقرة واحدة** دون صلاحيات المسؤول.

---

## اختبارات الأداء

تمت المقارنة مع أحدث الأدوات المرجعية (**7-Zip 26.06** و**zstd v1.6.0** و**lz4 v1.11.1** و**pigz 2.8** و**Bandizip 7.19**) على المجموعات الرسمية (**Silesia** `202.12 MiB` / 12 ملفاً + `silesia.tar` `202.15 MiB`، و**enwik8** `95.37 MiB`) و**2,000 ملف صغير** (`8.21 MiB`) وبث **512 MiB**، مع الكتابة الفعلية على القرص والتحقق من SHA-256.

### 1. محطة العمل المكتبية (`Windows 11 · AMD Ryzen 9 7940HX 16C/32T · NVMe`)

#### أ. المجموعات الرسمية (`Silesia` · `enwik8`) والملفات الصغيرة

| حمل العمل | المهمة | FastZIP (وضع `normal` ما لم يُذكر خلاف ذلك) | المنافس (`7-Zip 26.06` / `Bandizip` / `zstd` / `lz4`) | مضاعف السرعة |
| :--- | :--- | ---: | ---: | :--- |
| **Silesia Dir** (202.12 MiB, 12 ملف) | ضغط ZIP | **629.1 ms** (`321.3 MB/s`, 66.74 MB / `33.02%`) | 7z `mx=5`: 6,766.2 ms (`30.97%`) · bz: 903.5 ms (`32.64%`) | **10.76×** 7-Zip · **1.44×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12 ملف) | فك ZIP | **157.5 ms** (`1,283.6 MB/s`) | 7z `mx=5`: 1,020.3 ms · bz: 1,190.5 ms | **6.48×** 7-Zip · **7.56×** Bandizip |
| **Silesia Dir** (202.12 MiB, 12 ملف) | فك ZIP خارجي (`7z`) | **208.1 ms** (`971.1 MB/s`) | 7z `mx=5`: 1,020.3 ms | **4.90×** 7-Zip |
| **Silesia Dir** (202.12 MiB, 12 ملف) | 7Z ضغط / فك | 23,978.5 ms (`25.40%`) / **769.8 ms** (`262.6 MB/s`) | 7z `mx=5`: 23,497.9 ms (`23.40%`) / 1,145.1 ms | ضغط `0.98×` · فك **1.49×** 7-Zip · **1.84×** bz |
| **Silesia Dir** (202.12 MiB, 12 ملف) | `TAR.ZST` / `TAR.LZ4` / `TAR.XZ` | **232.8 / 221.4 / 769.6 ms** | — (`29.00%` / `37.04%` / `23.50%`) | `TAR.XZ` يطابق `7z` (`23.50%` مقابل `23.40%`) |
| **`silesia.tar`** (202.15 MiB) | ZIP ضغط / فك | **529.5 ms** (`32.53%`) / **165.0 ms** (`1,225.2 MB/s`) | 7z `mx=5`: 14,804.4 ms (`30.96%`) / 771.4 ms | ضغط **27.96×** · فك **4.68×** 7-Zip |
| **`silesia.tar`** (202.15 MiB) | فك `.gz` / `.zip` خارجي (`7z`) | **200.1 ms** (`1,010.0 MB/s`) / **247.5 ms** (`816.8 MB/s`) | 7z `mx=5`: 762.8 ms (GZ) / 771.4 ms (ZIP) | **3.81×** (GZ) · **3.12×** (ZIP) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | فك `BZ2` / `XZ` | **618.9 ms** (`25.90%`) / **527.5 ms** (`23.51%`) | 7z `mx=5`: 1,971.7 ms (`25.76%`) / 806.8 ms (`23.40%`) | **3.19×** (BZ2) · **1.53×** (XZ) 7-Zip |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` / `LZ4 (normal)` | 168.5 ms (`34.59%`) / 149.4 ms (`37.03%`) | `zstd -T0 -1`: 161.0 ms (`34.56%`) · `lz4 -9`: 91.1 ms | أدوات `zstd` / `lz4` الأصلية أسرع على TAR مفرد |
| **`enwik8`** (95.37 MiB) | ZIP ضغط / فك | **156.6 ms** (`36.90%`) / **70.8 ms** (`1,347.4 MB/s`) | 7z `mx=5`: 8,043.0 ms (`35.19%`) / 449.1 ms | ضغط **51.36×** · فك **6.34×** 7-Zip |
| **`enwik8`** (95.37 MiB) | فك `.gz` خارجي (`7z`) | **124.3 ms** (`767.2 MB/s`) | 7z `mx=5`: 450.7 ms (`211.6 MB/s`) | **3.63×** 7-Zip |
| **`enwik8`** (95.37 MiB) | فك `7Z` / `BZ2` / `XZ` | **486.5 / 234.3 / 391.2 ms** | 7z `mx=5`: 720.4 / 1,090.0 / 694.6 ms | **1.48× / 4.65× / 1.78×** 7-Zip |
| **2,000 ملف صغير** (8.21 MiB) | فك ZIP / 7Z / `TAR.GZ` | **320.7 / 260.6 / 275.6 ms** | 7z: 1,172.5 (ZIP) / 983.1 (7Z) · bz: 886.9 ms (ZIP) | **3.66×** 7z ZIP · **3.77×** 7z 7Z · **2.77×** bz ZIP |

#### ب. بث 512 MiB ومجاميع التحقق (نفس الجهاز)

| حمل العمل | الصيغة / الخوارزمية | الضغط / التجزئة | الفك على القرص | اختبار السلامة | المقارنة |
| :--- | :--- | ---: | ---: | ---: | :--- |
| **بث 512 MiB** | `ZST` (`normal` / اختبار `fastest`) | **159.4 ms** (`3,211.9 MB/s`, `0.57%`) | **158.7 ms** (`3,226.7 MB/s`) | **107.2 ms** (`4,775.0 MB/s`) / **83.8 ms** (`6,106.7 MB/s`) | أسرع **1.73×** من `zstd -T0 -3` (`274.4 ms`, `0.09%`) |
| **بث 512 MiB** | `ZIP` (`normal`) | **361.8 ms** (`1,415.3 MB/s`, `22.85%`) | **220.5 ms** (`2,322.5 MB/s`) | **123.7 ms** (`4,138.8 MB/s`) | — |
| **بث 512 MiB** | `GZ` (`normal`) | **418.2 ms** (`1,224.4 MB/s`, `22.85%`) | **233.4 ms** (`2,193.4 MB/s`) | **125.5 ms** (`4,078.8 MB/s`) | — |
| **بث 512 MiB** | `LZ4` (`fastest` / `normal`) | **281.2 ms** (`1,820.8 MB/s`) / 556.3 ms | **180.1 ms** / **174.5 ms** (`2,933.7 MB/s`) | **104.6 ms** (`4,892.9 MB/s`) | أسرع **1.56×** من `lz4 -1` (`271.5 ms`) |
| **بث 512 MiB** | `.gz` خارجي (`7z`، توازي تخميني) | — | **407.0 ms** (`1,257.9 MB/s`) | **292.1 ms** (`1,752.6 MB/s`) | فك **3.14×** · اختبار **3.91×** vs `7z` (`1,278.0 / 1,141.0 ms`) |
| **بث 512 MiB** | `.zip` خارجي (`7z`، توازي تخميني) | — | **576.8 ms** (`887.7 MB/s`) | **297.5 ms** (`1,721.1 MB/s`) | فك **2.20×** · اختبار **3.82×** vs `7z` (`1,268.3 / 1,135.4 ms`) |
| **بث 512 MiB** | `BLAKE3` / `SHA-256` / `CRC-32` | **159.9 / 300.9 / 148.8 ms** | **3,201.1 / 1,701.4 / 3,441.1 MB/s** | — | — |

> **توازن صريح:** يركز FastZIP على الإنتاجية متعددة الأنوية وسرعة فك الضغط. في الوضع الافتراضي `normal`، يحقق **7-Zip 26.06** حجماً أصغر قليلاً (`23.40%` مقابل `25.40%` لـ `.7z`، و`30.97%` مقابل `33.02%` لـ `.zip` على `Silesia Dir`) بينما يتعادل `TAR.XZ` (`23.50%`). وفي البث المفرد تضغط أدوات `zstd -T0` و`lz4` أسرع، بينما يتفوق FastZIP في `.zip` متعدد الأنوية وفك `.gz`/`.zip` الخارجي بالتوازي و`.7z`/`.tar.xz`/`.tar.bz2` وآلاف الملفات الصغيرة.

### 2. GitHub Actions CI عبر الأنظمة الثلاثة (`Linux` · `macOS` · `Windows`)

التشغيل العام [`48333146829`](https://github.com/cccccyccccc/fastZIP/actions/runs/48333146829) مقارنةً بـ **7-Zip 26.06** و**zstd v1.6.0** و**lz4 v1.10.0 / v1.11.1** و**pigz 2.8** و**gzip**:

| حمل العمل | الحالة (`normal` ما لم يُذكر) | Linux x86_64 (4T) | macOS arm64 (3T) | Windows AMD64 (4T) |
| :--- | :--- | ---: | ---: | ---: |
| **Silesia Dir** (202.12 MiB) | ضغط `ZIP` | **940.0 ms** (`8.49×` 7z) | **1,805.9 ms** (`5.88×` 7z) | **789.2 ms** (`9.09×` 7z) |
| **Silesia Dir** (202.12 MiB) | فك `ZIP` | **125.7 ms** (`1,608.2 MB/s`, `6.52×` 7z) | **329.3 ms** (`613.8 MB/s`, `3.21×` 7z) | **168.3 ms** (`1,200.8 MB/s`, `4.88×` 7z) |
| **Silesia Dir** (202.12 MiB) | فك `ZIP` خارجي (`7z`) | **133.2 ms** (`1,517.2 MB/s`, `6.15×` 7z) | **203.0 ms** (`995.5 MB/s`, `5.20×` 7z) | **198.4 ms** (`1,018.9 MB/s`, `4.14×` 7z) |
| **Silesia Dir** (202.12 MiB) | `TAR.ZST (fastest)` / `TAR.LZ4` | **2,186.7 / 2,126.5 MB/s** | **1,657.3 / 1,300.2 MB/s** | **1,205.5 / 1,590.4 MB/s** |
| **`silesia.tar`** (202.15 MiB) | فك `.gz` خارجي (`7z`) | **300.4 ms** (`1.96×` pigz · `2.73×` 7z) | 557.2 ms (`1.20×` pigz · `1.68×` 7z · `0.96×` Apple gzip) | **306.6 ms** (`2.42×` 7z · `2.44×` gzip) |
| **`silesia.tar`** (202.15 MiB) | `ZST (fastest)` vs `zstd -T0 -1` | **82.4 ms** (`2,453.6 MB/s`, `2.23×` zstd) | **121.5 ms** (`1,663.3 MB/s`, `2.09×` zstd) | **153.0 ms** (`1,321.0 MB/s`, `1.03×` zstd) |
| **`silesia.tar`** (202.15 MiB) | `LZ4 (normal)` vs `lz4 -9` | **48.9 ms** (`4,132.4 MB/s`, `1.99×` lz4) | **100.5 ms** (`2,011.5 MB/s`, `2.30×` lz4) | 101.4 ms (`1,993.6 MB/s`, `0.96×` lz4) |
| **`enwik8`** (95.37 MiB) | فك `ZIP` | **77.6 ms** (`1,228.2 MB/s`, `6.33×` 7z) | **188.0 ms** (`507.4 MB/s`, `2.96×` 7z) | **78.1 ms** (`1,221.0 MB/s`, `5.60×` 7z) |
| **`enwik8`** (95.37 MiB) | فك `.gz` خارجي (`7z`) | **171.1 ms** (`2.11×` pigz · `2.89×` 7z) | 218.0 ms (`1.37×` pigz · `2.59×` 7z · `0.96×` Apple gzip) | **173.8 ms** (`2.57×` 7z · `2.36×` gzip) |
| **2,000 ملف صغير** (8.21 MiB) | فك `ZIP` / `7Z` | **51.0 / 38.1 ms** (`1.61× / 1.80×` 7z) | **255.3 / 153.9 ms** (`1.30× / 2.07×` 7z) | **349.2 / 452.7 ms** (`2.13× / 2.49×` 7z) |

<sub>الجداول الكاملة متاحة في [قسم Benchmarks من الملف الإنجليزي](../README.md#benchmarks). السكربت: [`tools/benchmark-frontier.py`](../tools/benchmark-frontier.py) · مسار CI: [`.github/workflows/benchmark.yml`](../.github/workflows/benchmark.yml).</sub>

---

## الصيغ المدعومة

| الصيغة | الامتدادات | ضغط | استخراج | كلمة مرور / تشفير | أجزاء مقسمة |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **ZIP** | `.zip` | نعم | نعم | نعم (AES) | نعم |
| **7-Zip** | `.7z` | نعم | نعم | نعم (AES + الأسماء) | نعم |
| **Zstandard** | `.tar.zst`, `.tzst`, `.zst` | نعم | نعم | — | — |
| **Gzip** | `.tar.gz`, `.tgz`, `.gz` | نعم | نعم | — | — |
| **Bzip2** | `.tar.bz2`, `.tbz2`, `.bz2` | نعم | نعم | — | — |
| **XZ** | `.tar.xz`, `.txz`, `.xz` | نعم | نعم | — | — |
| **LZ4** | `.tar.lz4`, `.tlz4`, `.lz4` | نعم | نعم | — | — |
| **Tar** | `.tar` | نعم | نعم | — | — |
| **ISO 9660** | `.iso` | لا | نعم | — | — |
| **WIM** | `.wim` | لا | عرض فقط | — | — |
| **RAR** | `.rar` | لا | نعم¹ | نعم¹ | نعم¹ |

> ¹ يعتمد فك ضغط RAR على وجود أداة `unrar` / `rar` مثبتة على النظام.

---

## التنزيل والبدء السريع

1. نزّل المثبّت أو النسخة المحمولة لأنظمة **Windows وmacOS وLinux** من [**GitHub Releases**](https://github.com/cccccyccccc/fastZIP/releases).
2. اسحب أي أرشيف وأفلته في النافذة للاستعراض أو الفك، أو اسحب ملفات ومجلدات لضغطها.
3. *(اختياري على Windows)* افتح **الإعدادات (`Ctrl+,`)** وفعّل **قائمة السياق في Windows** بنقرة واحدة (دون صلاحيات المسؤول) لإضافة **فك ذكي** و**ضغط بواسطة FastZIP**.

| الاختصار | الإجراء |
| :--- | :--- |
| `Space` | فتح / إغلاق معاينة QuickLook |
| `↑` / `↓` | تحريك التحديد (تحديث المعاينة مباشرة) |
| `Ctrl+K` | فتح لوحة الأوامر |
| `Ctrl+,` | فتح الإعدادات |

<details>
<summary>مرجع سطر الأوامر السريع (<code>fastzip-cli</code>)</summary>

يتضمن FastZIP أداة سطر أوامر مستقلة (`fastzip-cli`) دون أي واجهة رسومية للخوادم والسكربتات:

```bash
# عرض محتويات الأرشيف واختبار السلامة
fastzip-cli list archive.zip
fastzip-cli test archive.7z --password secret

# فك ذكي (بما في ذلك ترميزات قديمة) وحساب التجزئة
fastzip-cli extract archive.zip -o ./output
fastzip-cli extract legacy.zip -o ./output --codepage 932
fastzip-cli checksum payload.bin --algo blake3

# ضغط متعدد الأنوية مع تشفير أو تدريب قاموس Zstd
fastzip-cli compress ./folder -o output.zip
fastzip-cli compress ./folder -o output.7z --level maximum --password secret --encrypt-file-names
fastzip-cli compress ./folder -o backup.tar.zst --threads 16
fastzip-cli train-dict ./logs -o logs.zdict
fastzip-cli compress ./logs -o logs.tar.zst --zstd-dict logs.zdict

# اختبار أداء الترميز المدمج
fastzip-cli benchmark -o ./results
```

</details>

<details>
<summary>البناء من الشيفرة المصدرية</summary>

يتطلب **Rust** (Edition 2024) و**Node.js 22+** و**pnpm 10+**.

```bash
git clone https://github.com/cccccyccccc/fastZIP.git
cd fastZIP

cd frontend && pnpm install --frozen-lockfile && pnpm build && cd ..
cargo build --release --workspace
```

للخوادم أو الحاويات دون واجهة رسومية (CLI فقط):

```bash
cargo build --release --no-default-features --bin fastzip-cli
```

</details>

## المساهمة والترخيص

- **سجل التغييرات:** [CHANGELOG.md](../CHANGELOG.md)
- **دليل المساهمة:** [CONTRIBUTING.md](../CONTRIBUTING.md)
- **سياسة الأمان:** [SECURITY.md](../SECURITY.md)
- **الترخيص:** [GNU General Public License v3.0](../LICENSE)
