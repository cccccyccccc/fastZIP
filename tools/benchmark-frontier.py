#!/usr/bin/env python3
"""
FastZIP Frontier Pareto Benchmark (Speed x Compression Ratio)
Supports:
  - Official Silesia corpus (202.12 MiB / 12 files + silesia.tar stream)
  - Official enwik8 corpus (95.37 MiB)
  - 2,000 Small Files NTFS/APFS/io_uring stress corpus
  - 512 MiB Peak Log Stream + Checksums
  - Built-in synthetic corpus mode (--corpus-dir or legacy default)

Compares FastZIP against installed / portable 7-Zip, zstd, lz4, pigz, gzip, and Bandizip
with full SHA-256 verification on every single extraction.
"""

import argparse
import hashlib
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
import zipfile
from pathlib import Path

SILESIA_URL = "https://sun.aei.polsl.pl/~sdeor/corpus/silesia.zip"
SILESIA_FILES = 12
SILESIA_BYTES = 211_938_580

ENWIK8_URL = "https://mattmahoney.net/dc/enwik8.zip"
ENWIK8_BYTES = 100_000_000


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            b = f.read(1024 * 1024)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def dir_stats(root: Path) -> tuple[int, int, str]:
    files = sorted([p for p in root.rglob("*") if p.is_file()])
    h = hashlib.sha256()
    total = 0
    for p in files:
        rel = p.relative_to(root).as_posix().encode()
        h.update(rel + b"\0")
        sz = p.stat().st_size
        total += sz
        with p.open("rb") as f:
            while True:
                b = f.read(1024 * 1024)
                if not b:
                    break
                h.update(b)
    return len(files), total, h.hexdigest()


def clean_dir(path: Path) -> None:
    for attempt in range(5):
        if path.exists():
            shutil.rmtree(path, ignore_errors=(attempt < 4))
        if not path.exists():
            break
        time.sleep(0.05)
    path.mkdir(parents=True, exist_ok=True)


def run_timed(cmd: list[str]) -> float:
    t0 = time.perf_counter()
    res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    dt = time.perf_counter() - t0
    if res.returncode != 0:
        raise RuntimeError(
            f"Command failed ({res.returncode}): {' '.join(cmd)}\n"
            f"STDOUT:\n{res.stdout.decode(errors='replace')[-400:]}\n"
            f"STDERR:\n{res.stderr.decode(errors='replace')[-400:]}"
        )
    return dt


def run_timed_stdout_to_file(cmd: list[str], out_path: Path) -> float:
    t0 = time.perf_counter()
    with out_path.open("wb") as fout:
        res = subprocess.run(cmd, stdout=fout, stderr=subprocess.PIPE)
        fout.flush()
    dt = time.perf_counter() - t0
    if res.returncode != 0:
        raise RuntimeError(
            f"Command failed ({res.returncode}): {' '.join(cmd)} > {out_path}\n"
            f"STDERR:\n{res.stderr.decode(errors='replace')[-400:]}"
        )
    return dt


def probe_version(cmd: list[str]) -> str:
    try:
        res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
        text = (res.stdout + b"\n" + res.stderr).decode(errors="replace")
        for line in text.splitlines():
            s = line.strip().strip("*")
            s = s.strip()
            if s:
                return s
    except Exception:
        pass
    return "unknown"


def find_tool(names: list[str], tools_dir: Path | None, extra_paths: list[Path] | None = None) -> str | None:
    if tools_dir and tools_dir.is_dir():
        for name in names:
            for ext in ([".exe", ""] if platform.system() == "Windows" else [""]):
                cand = tools_dir / f"{name}{ext}"
                if cand.is_file():
                    return str(cand.resolve())
                # Also check 1 level down (e.g., x64/7za.exe)
                for match in tools_dir.rglob(f"{name}{ext}"):
                    if match.is_file():
                        return str(match.resolve())
    for name in names:
        found = shutil.which(name)
        if found:
            return found
    if extra_paths:
        for p in extra_paths:
            if p.is_file():
                return str(p)
    return None


def download_file(url: str, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": "FastZIP-Benchmark/1.0"})
    with urllib.request.urlopen(req, timeout=120) as resp, tmp.open("wb") as f:
        shutil.copyfileobj(resp, f, length=1024 * 1024)
    tmp.replace(dest)


def ensure_official_corpora(cache_dir: Path, need_silesia: bool, need_enwik8: bool) -> tuple[Path | None, Path | None]:
    cache_dir.mkdir(parents=True, exist_ok=True)
    dl_dir = cache_dir / "_archives"
    silesia_dir = cache_dir / "silesia"
    enwik8_dir = cache_dir / "enwik8"

    if need_silesia:
        ok = False
        if silesia_dir.is_dir():
            files = [p for p in silesia_dir.iterdir() if p.is_file()]
            if len(files) == SILESIA_FILES and sum(p.stat().st_size for p in files) == SILESIA_BYTES:
                ok = True
        if not ok:
            arc = dl_dir / "silesia.zip"
            if not arc.is_file() or arc.stat().st_size < 50_000_000:
                print(f"Downloading official Silesia corpus from {SILESIA_URL} ...", flush=True)
                download_file(SILESIA_URL, arc)
            clean_dir(silesia_dir)
            with zipfile.ZipFile(arc, "r") as zf:
                for info in zf.infolist():
                    if info.is_dir():
                        continue
                    target = silesia_dir / Path(info.filename).name
                    with zf.open(info) as src, target.open("wb") as dst:
                        shutil.copyfileobj(src, dst, length=1024 * 1024)
            files = [p for p in silesia_dir.iterdir() if p.is_file()]
            total_b = sum(p.stat().st_size for p in files)
            if len(files) != SILESIA_FILES or total_b != SILESIA_BYTES:
                raise RuntimeError(
                    f"Silesia verification failed: got {len(files)} files / {total_b} bytes, "
                    f"expected {SILESIA_FILES} / {SILESIA_BYTES}"
                )

    if need_enwik8:
        enwik8_file = enwik8_dir / "enwik8"
        if not (enwik8_file.is_file() and enwik8_file.stat().st_size == ENWIK8_BYTES):
            arc = dl_dir / "enwik8.zip"
            if not arc.is_file() or arc.stat().st_size < 30_000_000:
                print(f"Downloading official enwik8 corpus from {ENWIK8_URL} ...", flush=True)
                download_file(ENWIK8_URL, arc)
            clean_dir(enwik8_dir)
            with zipfile.ZipFile(arc, "r") as zf:
                for info in zf.infolist():
                    if info.is_dir():
                        continue
                    target = enwik8_dir / Path(info.filename).name
                    with zf.open(info) as src, target.open("wb") as dst:
                        shutil.copyfileobj(src, dst, length=1024 * 1024)
            if not enwik8_file.is_file() or enwik8_file.stat().st_size != ENWIK8_BYTES:
                raise RuntimeError(f"enwik8 verification failed at {enwik8_file}")

    return (silesia_dir if need_silesia else None), (enwik8_dir / "enwik8" if need_enwik8 else None)


def build_builtin_silesia_style_corpus(dest: Path, fz_cli: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    src_a = dest / "code_v1"
    src_b = dest / "code_v2"
    src_a.mkdir()
    src_b.mkdir()
    rust_block = (
        b"pub fn decode_parallel_block(idx: usize, slice: &[u8], out: &mut Vec<u8>) -> usize {\n"
        b"    let mut acc = idx.wrapping_mul(0x9E37_79B9_7F4A_7C15);\n"
        b"    for &b in slice { acc = acc.rotate_left(7) ^ (b as usize); }\n"
        b"    out.extend_from_slice(slice);\n    acc\n}\n"
    )
    for i in range(12):
        body = (f"// unit_{i:02d}\n".encode() + rust_block) * 900
        (src_a / f"mod_{i:02d}.rs").write_bytes(body)
        if i < 6:
            (src_b / f"backup_{i:02d}.txt").write_bytes(body + b"// cloned patch v2\n")

    xml_lines = [
        f'<record id="{i}" svc="fastzip::codecs" status="ok" latency_us="{(i * 37) % 900}">payload_alpha_{i:06x}</record>\n'
        for i in range(180000)
    ]
    (dest / "events.xml").write_text("".join(xml_lines), encoding="utf-8")

    prose = (
        "Compression algorithms explore redundancy across sliding LZ77 windows, Huffman prefixes, "
        "arithmetic coding, and content-defined chunking while balancing CPU cache locality.\n"
    ) * 75000
    (dest / "dickens_style.txt").write_text(prose, encoding="utf-8")

    bin_name = "fastzip-cli.exe" if platform.system() == "Windows" else "fastzip-cli"
    shutil.copy2(fz_cli, dest / bin_name)

    rng_chunks = []
    seed = hashlib.sha256(b"frontier-bench-noise").digest()
    for _ in range(128):
        blk = bytearray()
        for _ in range(1024):
            seed = hashlib.sha256(seed).digest()
            blk.extend(seed)
        rng_chunks.append(bytes(blk))
    (dest / "entropy.bin").write_bytes(b"".join(rng_chunks))


def build_small2000_corpus(dest: Path) -> None:
    clean_dir(dest)
    noise_pool = bytearray()
    seed = hashlib.sha256(b"small2000-noise").digest()
    while len(noise_pool) < 65536:
        seed = hashlib.sha256(seed).digest()
        noise_pool.extend(seed)

    for i in range(2000):
        sub = dest / f"d_{i // 50:02d}"
        sub.mkdir(exist_ok=True)
        lines = 15 + (i % 75)
        body = bytearray(f"# small_file_{i:04d}\n".encode())
        body.extend(
            (f"entry_{i:04d}=value_{i*13:06d} payload=fastzip_frontier_small_bench_0123456789abcdef\n".encode())
            * lines
        )
        off = (i * 73) % (len(noise_pool) - 256)
        body.extend(noise_pool[off : off + 256])
        (sub / f"f_{i:04d}.txt").write_bytes(bytes(body))


def find_single_extracted_file(out_dir: Path) -> Path:
    files = [p for p in out_dir.rglob("*") if p.is_file()]
    if len(files) != 1:
        raise RuntimeError(f"Expected 1 extracted file in {out_dir}, found {len(files)}: {files}")
    return files[0]


def main() -> int:
    parser = argparse.ArgumentParser(description="FastZIP Frontier Pareto Benchmark")
    parser.add_argument("--cli", type=Path, help="Path to fastzip-cli binary")
    parser.add_argument("--corpus-dir", type=Path, help="Optional custom directory for legacy Corpus suite")
    parser.add_argument("--download-official", action="store_true", help="Download/verify official Silesia & enwik8 corpora")
    parser.add_argument("--cache-dir", type=Path, help="Directory to store downloaded official corpora")
    parser.add_argument("--tools-dir", type=Path, help="Directory checked first for 7zz/7za, zstd, lz4, pigz, gzip")
    parser.add_argument(
        "--suites",
        type=str,
        default="",
        help="Comma-separated suites: silesia,enwik8,small2000,stream512,corpus",
    )
    parser.add_argument("--include-ultra", action="store_true", help="Also run slow 7Z/ZST Ultra levels")
    parser.add_argument("--stream-mb", type=int, default=512, help="Single-stream benchmark size in MiB (default: 512)")
    parser.add_argument("--runs", type=int, default=2, help="Timed iterations per case after warmup (default: 2)")
    parser.add_argument("--markdown-out", type=Path, help="Optional file path to write full Markdown report")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    exe_name = "fastzip-cli.exe" if platform.system() == "Windows" else "fastzip-cli"
    fz = args.cli or (repo_root / "target" / "release" / exe_name)
    if not fz.exists():
        print(f"Error: fastzip-cli not found at {fz}. Run cargo build --release --bin fastzip-cli", file=sys.stderr)
        return 1
    fz = fz.resolve()

    z7 = find_tool(
        ["7zz", "7za", "7z"],
        args.tools_dir,
        [Path(r"C:\Program Files\7-Zip\7z.exe")] if platform.system() == "Windows" else None,
    )
    bz = find_tool(
        ["bz"],
        args.tools_dir,
        [Path(r"C:\Program Files\Bandizip\bz.exe")] if platform.system() == "Windows" else None,
    )
    zstd_bin = find_tool(["zstd"], args.tools_dir)
    lz4_bin = find_tool(["lz4"], args.tools_dir)
    pigz_bin = find_tool(["pigz"], args.tools_dir)
    gzip_bin = find_tool(["gzip"], args.tools_dir)

    if args.suites.strip():
        suites = [s.strip().lower() for s in args.suites.split(",") if s.strip()]
    elif args.download_official:
        suites = ["silesia", "enwik8", "small2000"]
    else:
        suites = ["corpus", "stream512"]

    threads = str(os.cpu_count() or 4)
    z7_ver = probe_version([z7, "i"]) if z7 else "none"
    zstd_ver = probe_version([zstd_bin, "--version"]) if zstd_bin else "none"
    lz4_ver = probe_version([lz4_bin, "--version"]) if lz4_bin else "none"
    pigz_ver = probe_version([pigz_bin, "--version"]) if pigz_bin else "none"
    gzip_ver = probe_version([gzip_bin, "--version"]) if gzip_bin else "none"
    bz_ver = probe_version([bz]) if bz else "none"

    header_lines = [
        f"ENV: OS={platform.system()} {platform.release()} {platform.machine()} threads={threads} cli={fz}",
        f"- 7z: `{z7_ver}` ({z7 or 'none'})",
        f"- zstd: `{zstd_ver}` ({zstd_bin or 'none'})",
        f"- lz4: `{lz4_ver}` ({lz4_bin or 'none'})",
        f"- pigz: `{pigz_ver}` ({pigz_bin or 'none'})",
        f"- gzip: `{gzip_ver}` ({gzip_bin or 'none'})",
        f"- bz: `{bz_ver}` ({bz or 'none'})",
    ]
    for line in header_lines:
        print(line, flush=True)

    need_silesia = "silesia" in suites
    need_enwik8 = "enwik8" in suites
    cache_dir = (
        args.cache_dir.resolve()
        if args.cache_dir
        else Path(tempfile.gettempdir()) / "fastzip-official-corpora"
    )
    silesia_dir, enwik8_file = (None, None)
    if need_silesia or need_enwik8:
        silesia_dir, enwik8_file = ensure_official_corpora(cache_dir, need_silesia, need_enwik8)

    root = Path(tempfile.mkdtemp(prefix="fastzip-frontier-"))
    rows: list[tuple[str, str, str, float, float, str]] = []
    suite_notes: list[str] = []

    try:
        work = root / "work"
        work.mkdir(parents=True)
        out_dir = work / "out"

        def record_row(sc: str, cs: str, tl: str, ms: float, mbps: float, out_col: str) -> None:
            rows.append((sc, cs, tl, ms, mbps, out_col))
            print(f"[{sc}] {cs:<26} {tl:<8} {ms:8.1f} ms  {mbps:7.1f} MB/s  {out_col}", flush=True)

        def timed_runs(fn, warmup_runs: int = 1) -> tuple[float, float]:
            for _ in range(warmup_runs):
                fn()
            samples = [fn() for _ in range(args.runs)]
            med_ms = statistics.median(samples) * 1000.0
            return med_ms, samples[-1]

        def timed_count(warmup_secs: float) -> int:
            return 1 if warmup_secs >= 5.0 else args.runs

        def bench_dir_case(
            scenario: str,
            label: str,
            tool: str,
            src_dir: Path,
            n_files: int,
            src_bytes: int,
            src_digest: str,
            arc: Path,
            comp_cmd: list[str] | None,
            ext_cmd: list[str] | None,
            test_cmd: list[str] | None,
            record_test: bool = False,
        ) -> None:
            mb = src_bytes / (1024 * 1024)
            if comp_cmd:
                if arc.exists():
                    arc.unlink()
                w = run_timed(comp_cmd)
                comp_times = []
                for _ in range(timed_count(w)):
                    if arc.exists():
                        arc.unlink()
                    comp_times.append(run_timed(comp_cmd))
                c_ms = statistics.median(comp_times) * 1000.0
                out_sz = arc.stat().st_size
                ratio = (out_sz / src_bytes) * 100.0
                record_row(
                    scenario,
                    f"{label} compress",
                    tool,
                    c_ms,
                    mb / max(c_ms / 1000.0, 1e-6),
                    f"{out_sz / (1024 * 1024):.2f} MB ({ratio:.2f}%)",
                )

            if ext_cmd:
                clean_dir(out_dir)
                w = run_timed(ext_cmd)
                sub = out_dir / src_dir.name
                target_check = sub if sub.is_dir() else out_dir
                en, eb, ed = dir_stats(target_check)
                if (en, eb, ed) != (n_files, src_bytes, src_digest):
                    raise RuntimeError(
                        f"Directory hash mismatch on {scenario} {label} ({tool} warmup): "
                        f"({en},{eb},{ed[:12]}) vs ({n_files},{src_bytes},{src_digest[:12]})"
                    )
                ext_times = []
                for _ in range(timed_count(w)):
                    clean_dir(out_dir)
                    ext_times.append(run_timed(ext_cmd))
                    sub = out_dir / src_dir.name
                    target_check = sub if sub.is_dir() else out_dir
                    en, eb, ed = dir_stats(target_check)
                    if (en, eb, ed) != (n_files, src_bytes, src_digest):
                        raise RuntimeError(
                            f"Directory hash mismatch on {scenario} {label} ({tool}): "
                            f"({en},{eb},{ed[:12]}) vs ({n_files},{src_bytes},{src_digest[:12]})"
                        )
                e_ms = statistics.median(ext_times) * 1000.0
                record_row(scenario, f"{label} extract", tool, e_ms, mb / max(e_ms / 1000.0, 1e-6), "—")

            if test_cmd:
                w = run_timed(test_cmd)
                if record_test:
                    t_times = [run_timed(test_cmd) for _ in range(timed_count(w))]
                    t_ms = statistics.median(t_times) * 1000.0
                    record_row(scenario, f"{label} test", tool, t_ms, mb / max(t_ms / 1000.0, 1e-6), "—")

        def bench_file_case(
            scenario: str,
            label: str,
            tool: str,
            src_bytes: int,
            src_sha: str,
            arc: Path,
            comp_fn,
            ext_fn,
            test_fn,
            verify_ext_dir: bool = True,
        ) -> None:
            mb = src_bytes / (1024 * 1024)
            if comp_fn:
                if arc.exists():
                    arc.unlink()
                w = comp_fn()
                ct = []
                for _ in range(timed_count(w)):
                    if arc.exists():
                        arc.unlink()
                    ct.append(comp_fn())
                cms = statistics.median(ct) * 1000.0
                asz = arc.stat().st_size
                record_row(
                    scenario,
                    f"{label} compress",
                    tool,
                    cms,
                    mb / max(cms / 1000.0, 1e-6),
                    f"{asz / (1024 * 1024):.2f} MB ({(asz / src_bytes) * 100:.2f}%)",
                )

            if ext_fn:
                clean_dir(out_dir)
                w = ext_fn()
                exf = find_single_extracted_file(out_dir) if verify_ext_dir else (out_dir / "out.bin")
                if sha256_file(exf) != src_sha:
                    raise RuntimeError(f"SHA256 mismatch extracting {arc} with {tool} ({scenario} {label} warmup)!")
                et = []
                for _ in range(timed_count(w)):
                    clean_dir(out_dir)
                    et.append(ext_fn())
                    exf = find_single_extracted_file(out_dir) if verify_ext_dir else (out_dir / "out.bin")
                    if sha256_file(exf) != src_sha:
                        raise RuntimeError(f"SHA256 mismatch extracting {arc} with {tool} ({scenario} {label})!")
                ems = statistics.median(et) * 1000.0
                record_row(scenario, f"{label} extract", tool, ems, mb / max(ems / 1000.0, 1e-6), "—")

            if test_fn:
                w = test_fn()
                tt = [test_fn() for _ in range(timed_count(w))]
                tms = statistics.median(tt) * 1000.0
                record_row(scenario, f"{label} test", tool, tms, mb / max(tms / 1000.0, 1e-6), "—")

        # Suite 1: Legacy built-in corpus
        if "corpus" in suites:
            corpus = args.corpus_dir.resolve() if args.corpus_dir else (root / "silesia_corpus")
            if not args.corpus_dir:
                build_builtin_silesia_style_corpus(corpus, fz)
            n_files, c_bytes, c_digest = dir_stats(corpus)
            c_mb = c_bytes / (1024 * 1024)
            suite_notes.append(f"- **Corpus**: `{corpus.name}` -> {n_files} files, {c_mb:.2f} MiB")

            for lvl in ["fastest", "normal", "ultra"]:
                arc = work / f"corpus_{lvl}.zip"
                bench_dir_case(
                    "Corpus", f"ZIP ({lvl})", "fastzip", corpus, n_files, c_bytes, c_digest, arc,
                    [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(corpus)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [z7, "t", str(arc)] if z7 else [str(fz), "test", str(arc)],
                )
                if bz and lvl == "ultra":
                    run_timed([bz, "t", str(arc)])
            for lvl in ["fastest", "normal"] + (["ultra"] if args.include_ultra else []):
                arc = work / f"corpus_{lvl}.7z"
                bench_dir_case(
                    "Corpus", f"7Z ({lvl})", "fastzip", corpus, n_files, c_bytes, c_digest, arc,
                    [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(corpus)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [z7, "t", str(arc)] if z7 else [str(fz), "test", str(arc)],
                )
            for ext, fmt in [("tar.zst", "TAR.ZST"), ("tar.lz4", "TAR.LZ4"), ("tar.gz", "TAR.GZ")]:
                arc = work / f"corpus_normal.{ext}"
                bench_dir_case(
                    "Corpus", f"{fmt} (normal)", "fastzip", corpus, n_files, c_bytes, c_digest, arc,
                    [str(fz), "compress", "--level", "normal", "--threads", threads, "-o", str(arc), str(corpus)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [str(fz), "test", str(arc)],
                )
            if z7:
                for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("7Z (mx=5)", "-t7z", ".7z")]:
                    zarc = work / f"z7_corpus{ext}"
                    bench_dir_case(
                        "Corpus", fmt, "7z", corpus, n_files, c_bytes, c_digest, zarc,
                        [z7, "a", "-y", tflag, "-mx=5", "-mmt=on", str(zarc), str(corpus)],
                        [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(zarc)],
                        [z7, "t", str(zarc)],
                        record_test=(ext == ".7z"),
                    )
                z7_solid = work / "z7_corpus.7z"
                bench_dir_case(
                    "Corpus", "Ext 7Z (7z-made)", "fastzip", corpus, n_files, c_bytes, c_digest, z7_solid,
                    None,
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(z7_solid)],
                    [str(fz), "test", str(z7_solid)],
                    record_test=True,
                )

        # Suite 2: Official Silesia (12 files + silesia.tar)
        if "silesia" in suites and silesia_dir is not None:
            s_files, s_bytes, s_digest = dir_stats(silesia_dir)
            s_mb = s_bytes / (1024 * 1024)
            suite_notes.append(f"- **Silesia Dir**: {s_files} files, {s_mb:.2f} MiB (`{s_bytes}` bytes)")

            for lvl in ["fastest", "normal", "ultra"]:
                arc = work / f"silesia_{lvl}.zip"
                bench_dir_case(
                    "Silesia Dir", f"ZIP ({lvl})", "fastzip", silesia_dir, s_files, s_bytes, s_digest, arc,
                    [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(silesia_dir)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [z7, "t", str(arc)] if z7 else [str(fz), "test", str(arc)],
                )
            for lvl in ["fastest", "normal"] + (["ultra"] if args.include_ultra else []):
                arc = work / f"silesia_{lvl}.7z"
                bench_dir_case(
                    "Silesia Dir", f"7Z ({lvl})", "fastzip", silesia_dir, s_files, s_bytes, s_digest, arc,
                    [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(silesia_dir)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [z7, "t", str(arc)] if z7 else [str(fz), "test", str(arc)],
                    record_test=(lvl == "normal"),
                )
            for ext, fmt, lvls in [
                ("tar.zst", "TAR.ZST", ["fastest", "normal"]),
                ("tar.lz4", "TAR.LZ4", ["fastest", "normal"]),
                ("tar.gz", "TAR.GZ", ["fastest", "normal"]),
                ("tar.bz2", "TAR.BZ2", ["normal"]),
                ("tar.xz", "TAR.XZ", ["normal"]),
            ]:
                for lvl in lvls:
                    arc = work / f"silesia_{lvl}.{ext}"
                    bench_dir_case(
                        "Silesia Dir", f"{fmt} ({lvl})", "fastzip", silesia_dir, s_files, s_bytes, s_digest, arc,
                        [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(silesia_dir)],
                        [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                        [str(fz), "test", str(arc)],
                    )
            if z7:
                for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("7Z (mx=5)", "-t7z", ".7z")]:
                    zarc = work / f"z7_silesia{ext}"
                    bench_dir_case(
                        "Silesia Dir", fmt, "7z", silesia_dir, s_files, s_bytes, s_digest, zarc,
                        [z7, "a", "-y", tflag, "-mx=5", "-mmt=on", str(zarc), str(silesia_dir)],
                        [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(zarc)],
                        [z7, "t", str(zarc)],
                        record_test=True,
                    )
                for label, ext in [("Ext ZIP (7z-made)", ".zip"), ("Ext 7Z (7z-made)", ".7z")]:
                    zarc = work / f"z7_silesia{ext}"
                    bench_dir_case(
                        "Silesia Dir", label, "fastzip", silesia_dir, s_files, s_bytes, s_digest, zarc,
                        None,
                        [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(zarc)],
                        [str(fz), "test", str(zarc)],
                        record_test=True,
                    )
            if bz:
                for fmt, ext in [("ZIP (normal)", ".zip"), ("7Z (normal)", ".7z")]:
                    barc = work / f"bz_silesia{ext}"
                    bench_dir_case(
                        "Silesia Dir", fmt, "bz", silesia_dir, s_files, s_bytes, s_digest, barc,
                        [bz, "c", "-y", "-l:5", str(barc), str(silesia_dir)],
                        [bz, "x", "-y", "-aoa", f"-o:{out_dir}", str(barc)],
                        [bz, "t", str(barc)],
                        record_test=True,
                    )

            # silesia.tar stream
            silesia_tar = work / "silesia.tar"
            with tarfile.open(silesia_tar, "w") as tf:
                for p in sorted(silesia_dir.iterdir()):
                    if p.is_file():
                        tf.add(p, arcname=p.name)
            tar_bytes = silesia_tar.stat().st_size
            tar_sha = sha256_file(silesia_tar)
            suite_notes.append(f"- **silesia.tar**: {tar_bytes / (1024 * 1024):.2f} MiB (`{tar_bytes}` bytes)")

            for fmt_ext, fmt_name, lvls in [
                (".zip", "ZIP", ["fastest", "normal"]),
                (".gz", "GZ", ["fastest", "normal"]),
                (".zst", "ZST", ["fastest", "normal"]),
                (".lz4", "LZ4", ["fastest", "normal"]),
                (".bz2", "BZ2", ["normal"]),
                (".xz", "XZ", ["normal"]),
            ]:
                for lvl in lvls:
                    arc = work / f"silesia_tar_{lvl}{fmt_ext}"
                    bench_file_case(
                        "silesia.tar", f"{fmt_name} ({lvl})", "fastzip", tar_bytes, tar_sha, arc,
                        lambda a=arc, l=lvl: run_timed([str(fz), "compress", "--level", l, "--threads", threads, "-o", str(a), str(silesia_tar)]),
                        lambda a=arc: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                        lambda a=arc: run_timed([str(fz), "test", str(a)]),
                    )
            if z7:
                for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("GZ (mx=5)", "-tgzip", ".gz"), ("BZ2 (mx=5)", "-tbzip2", ".bz2"), ("XZ (mx=5)", "-txz", ".xz")]:
                    zarc = work / f"z7_silesia_tar{ext}"
                    bench_file_case(
                        "silesia.tar", fmt, "7z", tar_bytes, tar_sha, zarc,
                        lambda a=zarc, tf=tflag: run_timed([z7, "a", "-y", tf, "-mx=5", "-mmt=on", str(a), str(silesia_tar)]),
                        lambda a=zarc: run_timed([z7, "x", "-y", "-aoa", f"-o{out_dir}", str(a)]),
                        lambda a=zarc: run_timed([z7, "t", str(a)]),
                    )
                for label, ext in [("Ext .zip (7z-made)", ".zip"), ("Ext .gz (7z-made)", ".gz")]:
                    zarc = work / f"z7_silesia_tar{ext}"
                    bench_file_case(
                        "silesia.tar", label, "fastzip", tar_bytes, tar_sha, zarc,
                        None,
                        lambda a=zarc: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                        lambda a=zarc: run_timed([str(fz), "test", str(a)]),
                    )
            if zstd_bin:
                for lvl_arg in ["-1", "-3", "-6"]:
                    zarc = work / f"zstd_silesia_tar{lvl_arg}.zst"
                    bench_file_case(
                        "silesia.tar", f"ZST (-T0 {lvl_arg})", "zstd", tar_bytes, tar_sha, zarc,
                        lambda a=zarc, l=lvl_arg: run_timed([zstd_bin, "-T0", l, "-f", str(silesia_tar), "-o", str(a)]),
                        lambda a=zarc: run_timed([zstd_bin, "-d", "-T0", "-f", str(a), "-o", str(out_dir / "out.bin")]),
                        lambda a=zarc: run_timed([zstd_bin, "-t", "-T0", str(a)]),
                    )
            if lz4_bin:
                for lvl_arg, lbl in [("-1", "LZ4 (-1)"), ("-9", "LZ4 (-9 HC)")]:
                    larc = work / f"lz4_silesia_tar{lvl_arg}.lz4"
                    bench_file_case(
                        "silesia.tar", lbl, "lz4", tar_bytes, tar_sha, larc,
                        lambda a=larc, l=lvl_arg: run_timed([lz4_bin, l, "-f", str(silesia_tar), str(a)]),
                        lambda a=larc: run_timed([lz4_bin, "-d", "-f", str(a), str(out_dir / "out.bin")]),
                        lambda a=larc: run_timed([lz4_bin, "-t", str(a)]),
                    )
            if pigz_bin:
                parc = work / "pigz_silesia_tar.gz"
                bench_file_case(
                    "silesia.tar", "GZ (-6)", "pigz", tar_bytes, tar_sha, parc,
                    lambda a=parc: run_timed_stdout_to_file([pigz_bin, "-6", "-c", str(silesia_tar)], a),
                    lambda a=parc: run_timed_stdout_to_file([pigz_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                    lambda a=parc: run_timed([pigz_bin, "-t", str(a)]),
                )
            if gzip_bin:
                garc = work / "gzip_silesia_tar.gz"
                bench_file_case(
                    "silesia.tar", "GZ (-6)", "gzip", tar_bytes, tar_sha, garc,
                    lambda a=garc: run_timed_stdout_to_file([gzip_bin, "-6", "-c", str(silesia_tar)], a),
                    lambda a=garc: run_timed_stdout_to_file([gzip_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                    lambda a=garc: run_timed([gzip_bin, "-t", str(a)]),
                )
                if z7 and (work / "z7_silesia_tar.gz").is_file():
                    zgz = work / "z7_silesia_tar.gz"
                    if pigz_bin:
                        bench_file_case(
                            "silesia.tar", "Ext .gz (7z-made)", "pigz", tar_bytes, tar_sha, zgz,
                            None,
                            lambda a=zgz: run_timed_stdout_to_file([pigz_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                            None,
                        )
                    bench_file_case(
                        "silesia.tar", "Ext .gz (7z-made)", "gzip", tar_bytes, tar_sha, zgz,
                        None,
                        lambda a=zgz: run_timed_stdout_to_file([gzip_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                        None,
                    )

        # Suite 3: Official enwik8
        if "enwik8" in suites and enwik8_file is not None:
            e_bytes = enwik8_file.stat().st_size
            e_sha = sha256_file(enwik8_file)
            suite_notes.append(f"- **enwik8**: {e_bytes / (1024 * 1024):.2f} MiB (`{e_bytes}` bytes)")

            for fmt_ext, fmt_name, lvls in [
                (".zip", "ZIP", ["fastest", "normal", "ultra"]),
                (".gz", "GZ", ["fastest", "normal"]),
                (".zst", "ZST", ["fastest", "normal"] + (["ultra"] if args.include_ultra else [])),
                (".lz4", "LZ4", ["fastest", "normal"]),
                (".7z", "7Z", ["normal"] + (["ultra"] if args.include_ultra else [])),
                (".xz", "XZ", ["normal"]),
                (".bz2", "BZ2", ["normal"]),
            ]:
                for lvl in lvls:
                    arc = work / f"enwik8_{lvl}{fmt_ext}"
                    bench_file_case(
                        "enwik8", f"{fmt_name} ({lvl})", "fastzip", e_bytes, e_sha, arc,
                        lambda a=arc, l=lvl: run_timed([str(fz), "compress", "--level", l, "--threads", threads, "-o", str(a), str(enwik8_file)]),
                        lambda a=arc: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                        lambda a=arc: run_timed([str(fz), "test", str(a)]),
                    )
            if z7:
                for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("7Z (mx=5)", "-t7z", ".7z"), ("GZ (mx=5)", "-tgzip", ".gz"), ("BZ2 (mx=5)", "-tbzip2", ".bz2"), ("XZ (mx=5)", "-txz", ".xz")]:
                    zarc = work / f"z7_enwik8{ext}"
                    bench_file_case(
                        "enwik8", fmt, "7z", e_bytes, e_sha, zarc,
                        lambda a=zarc, tf=tflag: run_timed([z7, "a", "-y", tf, "-mx=5", "-mmt=on", str(a), str(enwik8_file)]),
                        lambda a=zarc: run_timed([z7, "x", "-y", "-aoa", f"-o{out_dir}", str(a)]),
                        lambda a=zarc: run_timed([z7, "t", str(a)]),
                    )
                for label, ext in [("Ext 7Z (7z-made)", ".7z"), ("Ext .gz (7z-made)", ".gz")]:
                    zarc = work / f"z7_enwik8{ext}"
                    bench_file_case(
                        "enwik8", label, "fastzip", e_bytes, e_sha, zarc,
                        None,
                        lambda a=zarc: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                        lambda a=zarc: run_timed([str(fz), "test", str(a)]),
                    )
            if zstd_bin:
                for lvl_arg in ["-1", "-3", "-6"]:
                    zarc = work / f"zstd_enwik8{lvl_arg}.zst"
                    bench_file_case(
                        "enwik8", f"ZST (-T0 {lvl_arg})", "zstd", e_bytes, e_sha, zarc,
                        lambda a=zarc, l=lvl_arg: run_timed([zstd_bin, "-T0", l, "-f", str(enwik8_file), "-o", str(a)]),
                        lambda a=zarc: run_timed([zstd_bin, "-d", "-T0", "-f", str(a), "-o", str(out_dir / "out.bin")]),
                        lambda a=zarc: run_timed([zstd_bin, "-t", "-T0", str(a)]),
                    )
            if lz4_bin:
                for lvl_arg, lbl in [("-1", "LZ4 (-1)"), ("-9", "LZ4 (-9 HC)")]:
                    larc = work / f"lz4_enwik8{lvl_arg}.lz4"
                    bench_file_case(
                        "enwik8", lbl, "lz4", e_bytes, e_sha, larc,
                        lambda a=larc, l=lvl_arg: run_timed([lz4_bin, l, "-f", str(enwik8_file), str(a)]),
                        lambda a=larc: run_timed([lz4_bin, "-d", "-f", str(a), str(out_dir / "out.bin")]),
                        lambda a=larc: run_timed([lz4_bin, "-t", str(a)]),
                    )
            if pigz_bin:
                parc = work / "pigz_enwik8.gz"
                bench_file_case(
                    "enwik8", "GZ (-6)", "pigz", e_bytes, e_sha, parc,
                    lambda a=parc: run_timed_stdout_to_file([pigz_bin, "-6", "-c", str(enwik8_file)], a),
                    lambda a=parc: run_timed_stdout_to_file([pigz_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                    lambda a=parc: run_timed([pigz_bin, "-t", str(a)]),
                )
            if gzip_bin:
                garc = work / "gzip_enwik8.gz"
                bench_file_case(
                    "enwik8", "GZ (-6)", "gzip", e_bytes, e_sha, garc,
                    lambda a=garc: run_timed_stdout_to_file([gzip_bin, "-6", "-c", str(enwik8_file)], a),
                    lambda a=garc: run_timed_stdout_to_file([gzip_bin, "-d", "-c", str(a)], out_dir / "out.bin"),
                    lambda a=garc: run_timed([gzip_bin, "-t", str(a)]),
                )

        # Suite 4: 2,000 Small Files
        if "small2000" in suites:
            small_dir = work / "small2000"
            build_small2000_corpus(small_dir)
            sm_n, sm_b, sm_d = dir_stats(small_dir)
            suite_notes.append(f"- **2,000 Small Files**: {sm_n} files, {sm_b / (1024 * 1024):.2f} MiB")

            for ext, fmt in [(".zip", "ZIP (normal)"), (".7z", "7Z (normal)"), (".tar.gz", "TAR.GZ (normal)"), (".tar.zst", "TAR.ZST (normal)"), (".tar", "TAR (store)")]:
                arc = work / f"small2000{ext}"
                bench_dir_case(
                    "Small 2K", fmt, "fastzip", small_dir, sm_n, sm_b, sm_d, arc,
                    [str(fz), "compress", "--level", "normal", "--threads", threads, "-o", str(arc), str(small_dir)],
                    [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                    [str(fz), "test", str(arc)],
                    record_test=True,
                )
            if z7:
                for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("7Z (mx=5)", "-t7z", ".7z")]:
                    zarc = work / f"z7_small2000{ext}"
                    bench_dir_case(
                        "Small 2K", fmt, "7z", small_dir, sm_n, sm_b, sm_d, zarc,
                        [z7, "a", "-y", tflag, "-mx=5", "-mmt=on", str(zarc), str(small_dir)],
                        [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(zarc)],
                        None,
                    )
            if bz:
                barc = work / "bz_small2000.zip"
                bench_dir_case(
                    "Small 2K", "ZIP (normal)", "bz", small_dir, sm_n, sm_b, sm_d, barc,
                    [bz, "c", "-y", "-l:5", str(barc), str(small_dir)],
                    [bz, "x", "-y", "-aoa", f"-o:{out_dir}", str(barc)],
                    None,
                )

        # Suite 5: 512 MiB Log Stream + Checksums
        if "stream512" in suites:
            stream_path = work / f"stream_{args.stream_mb}m.log"
            sample_chunk = (
                "".join(
                    f"2026-12-09T18:{i%60:02d}:{(i//60)%60:02d}.{(i*7)%1000:03d}Z INFO worker={i%32:02d} req={i:06d} hex={((i*2654435761)&0xFFFFFFFF):08X} ok=true\n"
                    for i in range(4096)
                )
            ).encode("utf-8")
            target_stream_bytes = args.stream_mb * 1024 * 1024
            with stream_path.open("wb") as f:
                pos = 0
                while pos + len(sample_chunk) <= target_stream_bytes:
                    f.write(sample_chunk)
                    pos += len(sample_chunk)
                if pos < target_stream_bytes:
                    f.write(sample_chunk[: target_stream_bytes - pos])
            stream_sha = sha256_file(stream_path)
            sc_name = f"{args.stream_mb}M Stream"
            suite_notes.append(f"- **{sc_name}**: {args.stream_mb}.00 MiB synthetic structured telemetry")

            for fmt_ext, fmt_name, lvls in [
                (".zip", "ZIP", ["fastest", "normal"]),
                (".gz", "GZ", ["fastest", "normal"]),
                (".zst", "ZST", ["fastest", "normal"]),
                (".lz4", "LZ4", ["fastest", "normal"]),
            ]:
                for lvl in lvls:
                    arc = work / f"stream_{lvl}{fmt_ext}"
                    bench_file_case(
                        sc_name, f"{fmt_name} ({lvl})", "fastzip", target_stream_bytes, stream_sha, arc,
                        lambda a=arc, l=lvl: run_timed([str(fz), "compress", "--level", l, "--threads", threads, "-o", str(a), str(stream_path)]),
                        lambda a=arc: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                        lambda a=arc: run_timed([str(fz), "test", str(a)]),
                    )

            for algo in ["blake3", "sha256", "crc32"]:
                fn = lambda al=algo: run_timed([str(fz), "checksum", "--algo", al, str(stream_path)])
                fn()
                ct = [fn() for _ in range(args.runs)]
                cms = statistics.median(ct) * 1000.0
                record_row(sc_name, f"Checksum {algo.upper()}", "fastzip", cms, args.stream_mb / max(cms / 1000.0, 1e-6), "—")

            if z7:
                ext_gz = work / "ext_7z.gz"
                run_timed([z7, "a", "-y", "-tgzip", "-mx=5", str(ext_gz), str(stream_path)])
                bench_file_case(
                    sc_name, "Ext .gz (7z-made)", "fastzip", target_stream_bytes, stream_sha, ext_gz, None,
                    lambda a=ext_gz: run_timed([str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(a)]),
                    lambda a=ext_gz: run_timed([str(fz), "test", str(a)]),
                )
                bench_file_case(
                    sc_name, "Ext .gz (7z-made)", "7z", target_stream_bytes, stream_sha, ext_gz, None,
                    lambda a=ext_gz: run_timed([z7, "x", "-y", "-aoa", f"-o{out_dir}", str(a)]),
                    lambda a=ext_gz: run_timed([z7, "t", str(a)]),
                )

                ext_zip = work / "ext_7z.zip"
                run_timed([z7, "a", "-y", "-tzip", "-mx=5", str(ext_zip), str(stream_path)])
                bench_file_case(
                    sc_name, "Ext .zip (7z-made)", "fastzip", target_stream_bytes, stream_sha, ext_zip, None,
                    lambda a=ext_zip: run_timed([str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(a)]),
                    lambda a=ext_zip: run_timed([str(fz), "test", str(a)]),
                )
                bench_file_case(
                    sc_name, "Ext .zip (7z-made)", "7z", target_stream_bytes, stream_sha, ext_zip, None,
                    lambda a=ext_zip: run_timed([z7, "x", "-y", "-aoa", f"-o{out_dir}", str(a)]),
                    lambda a=ext_zip: run_timed([z7, "t", str(a)]),
                )

            if zstd_bin:
                zarc = work / "cli_zstd.zst"
                bench_file_case(
                    sc_name, "ZST (-T0 -3)", "zstd", target_stream_bytes, stream_sha, zarc,
                    lambda a=zarc: run_timed([zstd_bin, "-T0", "-3", "-f", str(stream_path), "-o", str(a)]),
                    lambda a=zarc: run_timed([zstd_bin, "-d", "-T0", "-f", str(a), "-o", str(out_dir / "out.bin")]),
                    lambda a=zarc: run_timed([zstd_bin, "-t", "-T0", str(a)]),
                )
            if lz4_bin:
                larc = work / "cli_lz4.lz4"
                bench_file_case(
                    sc_name, "LZ4 (-1)", "lz4", target_stream_bytes, stream_sha, larc,
                    lambda a=larc: run_timed([lz4_bin, "-1", "-f", str(stream_path), str(a)]),
                    lambda a=larc: run_timed([lz4_bin, "-d", "-f", str(a), str(out_dir / "out.bin")]),
                    lambda a=larc: run_timed([lz4_bin, "-t", str(a)]),
                )

        md_parts = []
        md_parts.extend(header_lines)
        md_parts.append("")
        md_parts.extend(suite_notes)
        md_parts.append("")
        md_parts.append("| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |")
        md_parts.append("| :--- | :--- | :--- | ---: | ---: | :--- |")
        for sc, cs, tl, ms, mbps, out_col in rows:
            md_parts.append(f"| {sc} | {cs} | `{tl}` | {ms:.1f} | {mbps:.1f} | {out_col} |")
        md_text = "\n".join(md_parts) + "\n"

        print("\n" + md_text, flush=True)
        if args.markdown_out:
            args.markdown_out.parent.mkdir(parents=True, exist_ok=True)
            args.markdown_out.write_text(md_text, encoding="utf-8")
            print(f"Wrote Markdown report to {args.markdown_out}", flush=True)
        return 0
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
