#!/usr/bin/env python3
"""
FastZIP Frontier Pareto Benchmark (Speed x Compression Ratio)
Compares FastZIP (Fastest / Normal / Ultra) against installed 7-Zip, Bandizip, zstd, lz4, and gzip
on either a custom standard corpus (--corpus-dir, e.g. Silesia / enwik8) or a built-in Silesia-style
multi-domain corpus + 512 MiB stream + external 7z-produced archives, with full SHA-256 verification.
"""

import argparse
import hashlib
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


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


def build_builtin_silesia_style_corpus(dest: Path, fz_cli: Path) -> None:
    dest.mkdir(parents=True, exist_ok=True)
    # 1. Source code & multi-version clones across directories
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

    # 2. XML / JSON structured data (16 MiB)
    xml_lines = [
        f'<record id="{i}" svc="fastzip::codecs" status="ok" latency_us="{(i * 37) % 900}">payload_alpha_{i:06x}</record>\n'
        for i in range(180000)
    ]
    (dest / "events.xml").write_text("".join(xml_lines), encoding="utf-8")

    # 3. English prose & web markup (~12 MiB)
    prose = (
        "Compression algorithms explore redundancy across sliding LZ77 windows, Huffman prefixes, "
        "arithmetic coding, and content-defined chunking while balancing CPU cache locality.\n"
    ) * 75000
    (dest / "dickens_style.txt").write_text(prose, encoding="utf-8")

    # 4. Executable binary (copy of fastzip-cli binary itself)
    bin_name = "fastzip-cli.exe" if platform.system() == "Windows" else "fastzip-cli"
    shutil.copy2(fz_cli, dest / bin_name)

    # 5. Incompressible random asset (4 MiB)
    rng_chunks = []
    seed = hashlib.sha256(b"frontier-bench-noise").digest()
    for _ in range(128):
        blk = bytearray()
        for _ in range(1024):
            seed = hashlib.sha256(seed).digest()
            blk.extend(seed)
        rng_chunks.append(bytes(blk))
    (dest / "entropy.bin").write_bytes(b"".join(rng_chunks))


def find_single_extracted_file(out_dir: Path) -> Path:
    files = [p for p in out_dir.rglob("*") if p.is_file()]
    if len(files) != 1:
        raise RuntimeError(f"Expected 1 extracted file in {out_dir}, found {len(files)}: {files}")
    return files[0]


def main() -> int:
    parser = argparse.ArgumentParser(description="FastZIP Frontier Pareto Benchmark")
    parser.add_argument("--cli", type=Path, help="Path to fastzip-cli binary")
    parser.add_argument("--corpus-dir", type=Path, help="Optional directory (e.g. Silesia corpus)")
    parser.add_argument("--stream-mb", type=int, default=512, help="Single-stream benchmark size in MiB (default: 512)")
    parser.add_argument("--runs", type=int, default=2, help="Timed iterations per case after warmup (default: 2)")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    exe_name = "fastzip-cli.exe" if platform.system() == "Windows" else "fastzip-cli"
    fz = args.cli or (repo_root / "target" / "release" / exe_name)
    if not fz.exists():
        print(f"Error: fastzip-cli not found at {fz}. Run cargo build --release --bin fastzip-cli", file=sys.stderr)
        return 1
    fz = fz.resolve()

    z7 = shutil.which("7zz") or shutil.which("7z")
    if not z7 and platform.system() == "Windows":
        w7 = Path(r"C:\Program Files\7-Zip\7z.exe")
        if w7.exists():
            z7 = str(w7)

    bz = shutil.which("bz")
    if not bz and platform.system() == "Windows":
        wbz = Path(r"C:\Program Files\Bandizip\bz.exe")
        if wbz.exists():
            bz = str(wbz)

    zstd_bin = shutil.which("zstd")
    lz4_bin = shutil.which("lz4")
    gzip_bin = shutil.which("gzip")

    threads = str(os.cpu_count() or 4)
    print(f"ENV: OS={platform.system()} {platform.machine()} threads={threads} cli={fz}")
    print(f"External tools: 7z={z7 or 'none'}, bz={bz or 'none'}, zstd={zstd_bin or 'none'}, lz4={lz4_bin or 'none'}, gzip={gzip_bin or 'none'}\n")

    root = Path(tempfile.mkdtemp(prefix="fastzip-frontier-"))
    rows: list[tuple[str, str, str, float, float, str]] = []

    try:
        corpus = args.corpus_dir.resolve() if args.corpus_dir else (root / "silesia_corpus")
        if not args.corpus_dir:
            build_builtin_silesia_style_corpus(corpus, fz)

        n_files, c_bytes, c_digest = dir_stats(corpus)
        c_mb = c_bytes / (1024 * 1024)
        print(f"Corpus: {corpus} -> {n_files} files, {c_mb:.2f} MiB\n")

        work = root / "work"
        work.mkdir()
        out_dir = work / "out"

        def bench_dir_case(scenario: str, label: str, tool: str, arc: Path, comp_cmd: list[str] | None, ext_cmd: list[str] | None, test_cmd: list[str] | None, record_test: bool = False) -> None:
            if comp_cmd:
                if arc.exists():
                    arc.unlink()
                run_timed(comp_cmd)
                comp_times = []
                for _ in range(args.runs):
                    if arc.exists():
                        arc.unlink()
                    comp_times.append(run_timed(comp_cmd))
                c_ms = statistics.median(comp_times) * 1000.0
                out_sz = arc.stat().st_size
                ratio = (out_sz / c_bytes) * 100.0
                rows.append((scenario, f"{label} compress", tool, c_ms, c_mb / max(c_ms / 1000.0, 1e-6), f"{out_sz/(1024*1024):.2f} MB ({ratio:.2f}%)"))

            if ext_cmd:
                shutil.rmtree(out_dir, ignore_errors=True)
                out_dir.mkdir(parents=True, exist_ok=True)
                run_timed(ext_cmd)
                ext_times = []
                for _ in range(args.runs):
                    shutil.rmtree(out_dir, ignore_errors=True)
                    out_dir.mkdir(parents=True, exist_ok=True)
                    ext_times.append(run_timed(ext_cmd))
                # Verify extracted tree hash for FastZIP directory extracts when single-root matches
                sub = out_dir / corpus.name
                target_check = sub if sub.is_dir() else out_dir
                en, eb, ed = dir_stats(target_check)
                if (en, eb, ed) != (n_files, c_bytes, c_digest):
                    raise RuntimeError(f"Directory hash mismatch on {label} ({tool}): ({en},{eb}) vs ({n_files},{c_bytes})")
                e_ms = statistics.median(ext_times) * 1000.0
                rows.append((scenario, f"{label} extract", tool, e_ms, c_mb / max(e_ms / 1000.0, 1e-6), "—"))

            if test_cmd:
                run_timed(test_cmd)
                if record_test:
                    t_times = [run_timed(test_cmd) for _ in range(args.runs)]
                    t_ms = statistics.median(t_times) * 1000.0
                    rows.append((scenario, f"{label} test", tool, t_ms, c_mb / max(t_ms / 1000.0, 1e-6), "—"))

        # S1: Multi-domain Corpus Pareto (Fastest / Normal / Ultra)
        for lvl in ["fastest", "normal", "ultra"]:
            zip_arc = work / f"corpus_{lvl}.zip"
            bench_dir_case(
                "Corpus",
                f"ZIP ({lvl})",
                "fastzip",
                zip_arc,
                [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(zip_arc), str(corpus)],
                [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(zip_arc)],
                [z7, "t", str(zip_arc)] if z7 else [str(fz), "test", str(zip_arc)],
            )
            if bz and lvl == "ultra":
                run_timed([bz, "t", str(zip_arc)])

        for lvl in ["fastest", "normal", "ultra"]:
            sz_arc = work / f"corpus_{lvl}.7z"
            bench_dir_case(
                "Corpus",
                f"7Z ({lvl})",
                "fastzip",
                sz_arc,
                [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(sz_arc), str(corpus)],
                [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(sz_arc)],
                [z7, "t", str(sz_arc)] if z7 else [str(fz), "test", str(sz_arc)],
            )

        for ext, fmt in [("tar.zst", "TAR.ZST"), ("tar.lz4", "TAR.LZ4"), ("tar.gz", "TAR.GZ")]:
            arc = work / f"corpus_normal.{ext}"
            bench_dir_case(
                "Corpus",
                f"{fmt} (normal)",
                "fastzip",
                arc,
                [str(fz), "compress", "--level", "normal", "--threads", threads, "-o", str(arc), str(corpus)],
                [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(arc)],
                [str(fz), "test", str(arc)],
            )

        if z7:
            for fmt, tflag, ext in [("ZIP (mx=5)", "-tzip", ".zip"), ("7Z (mx=5)", "-t7z", ".7z")]:
                zarc = work / f"z7_corpus{ext}"
                bench_dir_case(
                    "Corpus",
                    fmt,
                    "7z",
                    zarc,
                    [z7, "a", "-y", tflag, "-mx=5", "-mmt=on", str(zarc), str(corpus)],
                    [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(zarc)],
                    [z7, "t", str(zarc)],
                    record_test=(ext == ".7z"),
                )
            z7_solid = work / "z7_corpus.7z"
            bench_dir_case(
                "Corpus",
                "Ext 7Z (7z-made)",
                "fastzip",
                z7_solid,
                None,
                [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(z7_solid)],
                [str(fz), "test", str(z7_solid)],
                record_test=True,
            )

        # S2: Large Stream (default 512 MiB) + External 7z .gz / .zip RapidGzip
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
        s_mb = float(args.stream_mb)

        def bench_stream(label: str, tool: str, arc: Path, comp_cmd: list[str] | None, ext_cmd: list[str], test_cmd: list[str] | None) -> None:
            if comp_cmd:
                if arc.exists():
                    arc.unlink()
                run_timed(comp_cmd)
                ct = []
                for _ in range(args.runs):
                    if arc.exists():
                        arc.unlink()
                    ct.append(run_timed(comp_cmd))
                cms = statistics.median(ct) * 1000.0
                asz = arc.stat().st_size
                rows.append((f"{args.stream_mb}M Stream", f"{label} compress", tool, cms, s_mb / max(cms / 1000.0, 1e-6), f"{asz/(1024*1024):.2f} MB ({(asz/target_stream_bytes)*100:.2f}%)"))

            shutil.rmtree(out_dir, ignore_errors=True)
            out_dir.mkdir(parents=True, exist_ok=True)
            run_timed(ext_cmd)
            et = []
            for _ in range(args.runs):
                shutil.rmtree(out_dir, ignore_errors=True)
                out_dir.mkdir(parents=True, exist_ok=True)
                et.append(run_timed(ext_cmd))
            exf = find_single_extracted_file(out_dir)
            if sha256_file(exf) != stream_sha:
                raise RuntimeError(f"SHA256 mismatch extracting {arc} with {tool}!")
            ems = statistics.median(et) * 1000.0
            rows.append((f"{args.stream_mb}M Stream", f"{label} extract", tool, ems, s_mb / max(ems / 1000.0, 1e-6), "—"))

            if test_cmd:
                run_timed(test_cmd)
                tt = [run_timed(test_cmd) for _ in range(args.runs)]
                tms = statistics.median(tt) * 1000.0
                rows.append((f"{args.stream_mb}M Stream", f"{label} test", tool, tms, s_mb / max(tms / 1000.0, 1e-6), "—"))

        for fmt_ext, fmt_name, lvls in [
            (".zip", "ZIP", ["fastest", "normal"]),
            (".gz", "GZ", ["fastest", "normal"]),
            (".zst", "ZST", ["fastest", "normal"]),
            (".lz4", "LZ4", ["fastest", "normal"]),
        ]:
            for lvl in lvls:
                arc = work / f"stream_{lvl}{fmt_ext}"
                bench_stream(
                    f"{fmt_name} ({lvl})",
                    "fastzip",
                    arc,
                    [str(fz), "compress", "--level", lvl, "--threads", threads, "-o", str(arc), str(stream_path)],
                    [str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(arc)],
                    [str(fz), "test", str(arc)],
                )

        if z7:
            ext_gz = work / "ext_7z.gz"
            run_timed([z7, "a", "-y", "-tgzip", "-mx=5", str(ext_gz), str(stream_path)])
            bench_stream(
                "Ext .gz (7z-made)",
                "fastzip",
                ext_gz,
                None,
                [str(fz), "extract", "--overwrite", "overwrite", "-o", str(out_dir), str(ext_gz)],
                [str(fz), "test", str(ext_gz)],
            )
            bench_stream(
                "Ext .gz (7z-made)",
                "7z",
                ext_gz,
                None,
                [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(ext_gz)],
                [z7, "t", str(ext_gz)],
            )

            ext_zip = work / "ext_7z.zip"
            run_timed([z7, "a", "-y", "-tzip", "-mx=5", str(ext_zip), str(stream_path)])
            bench_stream(
                "Ext .zip (7z-made)",
                "fastzip",
                ext_zip,
                None,
                [str(fz), "extract", "--overwrite", "overwrite", "--flat", "-o", str(out_dir), str(ext_zip)],
                [str(fz), "test", str(ext_zip)],
            )
            bench_stream(
                "Ext .zip (7z-made)",
                "7z",
                ext_zip,
                None,
                [z7, "x", "-y", "-aoa", f"-o{out_dir}", str(ext_zip)],
                [z7, "t", str(ext_zip)],
            )

        if zstd_bin:
            zarc = work / "cli_zstd.zst"
            bench_stream(
                "ZST (-T0)",
                "zstd",
                zarc,
                [zstd_bin, "-T0", "-3", "-f", str(stream_path), "-o", str(zarc)],
                [zstd_bin, "-d", "-T0", "-f", str(zarc), "-o", str(out_dir / "out.log")],
                [zstd_bin, "-t", "-T0", str(zarc)],
            )
        if lz4_bin:
            larc = work / "cli_lz4.lz4"
            bench_stream(
                "LZ4 (-1)",
                "lz4",
                larc,
                [lz4_bin, "-1", "-f", str(stream_path), str(larc)],
                [lz4_bin, "-d", "-f", str(larc), str(out_dir / "out.log")],
                [lz4_bin, "-t", str(larc)],
            )

        print("| Scenario | Case | Tool | Median (ms) | Throughput (MB/s) | Output |")
        print("| :--- | :--- | :--- | ---: | ---: | :--- |")
        for sc, cs, tl, ms, mbps, out_col in rows:
            print(f"| {sc} | {cs} | `{tl}` | {ms:.1f} | {mbps:.1f} | {out_col} |")
        return 0
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
