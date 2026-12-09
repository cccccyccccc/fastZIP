param(
    [switch]$InstallLlvmTools
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
    $sysroot = (& rustc --print sysroot).Trim()
    $hostTuple = (& rustc -vV | Select-String '^host:\s+(.+)$').Matches.Groups[1].Value.Trim()
    $llvmBin = Join-Path $sysroot "lib\rustlib\$hostTuple\bin"
    $llvmProfdata = Join-Path $llvmBin "llvm-profdata.exe"
    if (-not (Test-Path $llvmProfdata)) {
        $llvmProfdataCmd = Get-Command llvm-profdata -ErrorAction SilentlyContinue
        if ($llvmProfdataCmd) {
            $llvmProfdata = $llvmProfdataCmd.Source
        } elseif ($InstallLlvmTools) {
            Write-Host "Installing llvm-tools-preview..." -ForegroundColor Cyan
            & rustup component add llvm-tools-preview
        } else {
            throw "llvm-profdata not found. Run: rustup component add llvm-tools-preview (or pass -InstallLlvmTools)."
        }
    }
    if (-not (Test-Path $llvmProfdata)) {
        throw "Unable to locate llvm-profdata after component check."
    }

    $pgoDir = Join-Path ([System.IO.Path]::GetTempPath()) ("fastzip-pgo-" + [System.Guid]::NewGuid().ToString("N"))
    $profRawDir = Join-Path $pgoDir "raw"
    $corpusDir = Join-Path $pgoDir "corpus"
    $smallDir = Join-Path $pgoDir "small"
    $outDir = Join-Path $pgoDir "archives"
    $extractDir = Join-Path $pgoDir "extracted"
    New-Item -ItemType Directory -Force -Path $profRawDir, $corpusDir, $smallDir, $outDir, $extractDir | Out-Null

    try {
        Write-Host "[1/4] Building instrumented CLI binary (profile-generate)..." -ForegroundColor Cyan
        $env:RUSTFLAGS = "-Cprofile-generate=$profRawDir"
        & cargo build --release --no-default-features --bin fastzip-cli
        if ($LASTEXITCODE -ne 0) { throw "Instrumented build failed." }

        Write-Host "[2/4] Generating representative archive corpus & collecting profile data..." -ForegroundColor Cyan
        $sampleText = ("FastZIP PGO training payload line with structured fields and repetitive entropy.`r`n" * 6000)
        for ($i = 0; $i -lt 48; $i++) {
            [System.IO.File]::WriteAllText((Join-Path $corpusDir "doc_$i.txt"), $sampleText)
        }
        [System.IO.File]::WriteAllText((Join-Path $corpusDir "clone_a.rs"), $sampleText)
        [System.IO.File]::WriteAllText((Join-Path $corpusDir "renamed_clone.cfg"), $sampleText + "// v2")

        $smallJson = "{""id"":1,""engine"":""fastzip"",""status"":""ok""}`r`n" * 64
        for ($i = 0; $i -lt 96; $i++) {
            [System.IO.File]::WriteAllText((Join-Path $smallDir "item_$i.json"), $smallJson)
        }

        $exeBytes = New-Object byte[] (512 * 1024)
        $rng = [System.Random]::new(42)
        $rng.NextBytes($exeBytes)
        for ($off = 0; $off + 5 -le $exeBytes.Length; $off += 13) {
            $exeBytes[$off] = if ($off % 2 -eq 0) { 0xE8 } else { 0xE9 }
            $exeBytes[$off + 1] = [byte]($off -band 0xFF)
            $exeBytes[$off + 2] = [byte](($off -shr 8) -band 0x7F)
            $exeBytes[$off + 3] = 0
            $exeBytes[$off + 4] = 0
        }
        [System.IO.File]::WriteAllBytes((Join-Path $corpusDir "sample.exe"), $exeBytes)

        $bigLog = Join-Path $pgoDir "big.log"
        [System.IO.File]::WriteAllText($bigLog, ("2026-12-09T18:00:00Z INFO codec=deflate_turbo status=200 bytes=4096`r`n" * 180000))

        $cli = Join-Path $repoRoot "target\release\fastzip-cli.exe"
        foreach ($lvl in @("fastest", "normal")) {
            foreach ($fmt in @("zip", "7z", "tar", "tar.gz", "tar.zst", "tar.lz4", "tar.bz2", "tar.xz")) {
                $arc = Join-Path $outDir "train_$lvl.$fmt"
                & $cli compress --level $lvl $corpusDir -o $arc | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO training compress failed for $fmt ($lvl)" }
                & $cli test $arc | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO training test failed for $fmt ($lvl)" }
                $subExtract = Join-Path $extractDir "${lvl}_${fmt}"
                New-Item -ItemType Directory -Force -Path $subExtract | Out-Null
                & $cli extract $arc -o $subExtract --overwrite overwrite | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO training extract failed for $fmt ($lvl)" }
            }
            foreach ($sfmt in @("gz", "xz", "zst", "lz4", "bz2")) {
                $arc = Join-Path $outDir "big_$lvl.$sfmt"
                & $cli compress --level $lvl $bigLog -o $arc | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO single compress failed for $sfmt ($lvl)" }
                & $cli test $arc | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO single test failed for $sfmt ($lvl)" }
                $subExtract = Join-Path $extractDir "single_${lvl}_${sfmt}"
                New-Item -ItemType Directory -Force -Path $subExtract | Out-Null
                & $cli extract $arc -o $subExtract --overwrite overwrite | Out-Null
                if ($LASTEXITCODE -ne 0) { throw "PGO single extract failed for $sfmt ($lvl)" }
            }
        }

        $maxZip = Join-Path $outDir "maximum_big.zip"
        & $cli compress --level maximum $bigLog -o $maxZip | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Maximum optimal-DEFLATE ZIP failed" }
        & $cli test $maxZip | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Maximum optimal-DEFLATE test failed" }

        $ultraZip = Join-Path $outDir "ultra_small.zip"
        & $cli compress --level ultra $smallDir -o $ultraZip | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Ultra Zopfli ZIP failed" }
        & $cli test $ultraZip | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Ultra Zopfli test failed" }

        $zdict = Join-Path $outDir "small.zdict"
        & $cli train-dict $smallDir -o $zdict | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Zstd train-dict failed" }
        $dictArc = Join-Path $outDir "small_dict.tar.zst"
        & $cli compress --zstd-dict $zdict $smallDir -o $dictArc | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Zstd dict compress failed" }
        & $cli test --zstd-dict $zdict $dictArc | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Zstd dict test failed" }
        $dictOut = Join-Path $extractDir "small_dict"
        New-Item -ItemType Directory -Force -Path $dictOut | Out-Null
        & $cli extract --zstd-dict $zdict $dictArc -o $dictOut --overwrite overwrite | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PGO Zstd dict extract failed" }

        $py = Get-Command python -ErrorAction SilentlyContinue
        if ($py) {
            $extGz = Join-Path $outDir "ext_std.log.gz"
            $extZip = Join-Path $outDir "ext_std.zip"
            & $py.Source -c "import gzip, zipfile; d=open(r'$bigLog','rb').read(); gzip.open(r'$extGz','wb',compresslevel=6).write(d); zf=zipfile.ZipFile(r'$extZip','w',zipfile.ZIP_DEFLATED,compresslevel=6); zf.writestr('big.log', d); zf.close()"
            foreach ($extArc in @($extGz, $extZip)) {
                & $cli test $extArc | Out-Null
                $subExt = Join-Path $extractDir ([System.IO.Path]::GetFileNameWithoutExtension($extArc))
                New-Item -ItemType Directory -Force -Path $subExt | Out-Null
                & $cli extract $extArc -o $subExt --overwrite overwrite | Out-Null
            }
        }

        Write-Host "[3/4] Merging raw profile data..." -ForegroundColor Cyan
        $profData = Join-Path $pgoDir "merged.profdata"
        $rawFiles = Get-ChildItem -Path $profRawDir -Filter "*.profraw" | Select-Object -ExpandProperty FullName
        if (-not $rawFiles) { throw "No .profraw files produced during training." }
        & $llvmProfdata merge -o $profData @rawFiles
        if ($LASTEXITCODE -ne 0) { throw "llvm-profdata merge failed." }

        Write-Host "[4/4] Building PGO-optimized release workspace binaries..." -ForegroundColor Cyan
        $env:RUSTFLAGS = "-Cprofile-use=$profData -Cllvm-args=-pgo-warn-missing-function"
        & cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) { throw "PGO final build failed." }

        Write-Host "PGO release build complete: target\release\fastzip.exe and target\release\fastzip-cli.exe" -ForegroundColor Green
    } finally {
        Remove-Item Env:\RUSTFLAGS -ErrorAction SilentlyContinue
        if (Test-Path $pgoDir) {
            Remove-Item -Recurse -Force $pgoDir -ErrorAction SilentlyContinue
        }
    }
} finally {
    Pop-Location
}
