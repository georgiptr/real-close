# -Headless skips the smoke runs that need an interactive desktop (hosted CI).
param([switch]$Headless)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    Write-Host '=== 1. Format check ===' -ForegroundColor Cyan
    & cargo fmt --check
    if ($LASTEXITCODE -ne 0) { throw 'cargo fmt --check failed' }

    Write-Host '=== 2. Clippy (strict) ===' -ForegroundColor Cyan
    & cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'cargo clippy failed' }

    Write-Host '=== 3. Unit & quiet UI tests ===' -ForegroundColor Cyan
    & cargo test
    if ($LASTEXITCODE -ne 0) { throw 'cargo test failed' }

    Write-Host '=== 4. Core production line coverage gate (>= 95%, test bodies excluded) ===' -ForegroundColor Cyan
    $covJsonPath = Join-Path $repoRoot 'target\llvm-cov-full.json'
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $covJsonPath) | Out-Null
    & cargo llvm-cov --json --output-path $covJsonPath
    if ($LASTEXITCODE -ne 0) { throw 'cargo llvm-cov failed' }

    $cov = Get-Content -LiteralPath $covJsonPath -Raw | ConvertFrom-Json
    $coreFiles = @('cli.rs', 'config.rs', 'paths.rs', 'startup_policy.rs', 'version.rs', 'watcher_policy.rs')
    $coreCovered = 0
    $coreTotal = 0
    $adapterCovered = 0
    $adapterTotal = 0

    foreach ($file in $cov.data[0].files) {
        $filePath = [string]$file.filename
        $leaf = Split-Path -Leaf $filePath

        # Exclude #[cfg(test)] mod tests / architecture_tests bodies from the denominator.
        $srcLines = Get-Content -LiteralPath $filePath
        $testStartLine = [int]::MaxValue
        for ($i = 0; $i -lt $srcLines.Count; $i++) {
            if ($srcLines[$i] -match '^\s*mod\s+(tests|architecture_tests)\b') {
                $testStartLine = if ($i -gt 0 -and $srcLines[$i - 1] -match '^\s*#\[cfg\(test\)\]') { $i } else { $i + 1 }
                break
            }
        }

        $lineHits = @{}
        foreach ($seg in $file.segments) {
            $lineNo = [int]$seg[0]
            $count = [int64]$seg[2]
            $hasCount = [bool]$seg[3]
            $isEntry = [bool]$seg[4]
            if ($hasCount -and $isEntry -and $lineNo -lt $testStartLine) {
                if (-not $lineHits.ContainsKey($lineNo) -or $count -gt $lineHits[$lineNo]) {
                    $lineHits[$lineNo] = $count
                }
            }
        }

        $total = $lineHits.Count
        $covered = ($lineHits.Values | Where-Object { $_ -gt 0 } | Measure-Object).Count
        $pct = if ($total -gt 0) { ($covered * 100.0) / $total } else { 100.0 }

        if ($coreFiles -contains $leaf) {
            $coreCovered += $covered
            $coreTotal += $total
            Write-Host ("  [CORE]    {0,-20} {1,4}/{2,-4} ({3:N2}%)" -f $leaf, $covered, $total, $pct)
        } else {
            $adapterCovered += $covered
            $adapterTotal += $total
            Write-Host ("  [ADAPTER] {0,-20} {1,4}/{2,-4} ({3:N2}%)" -f $leaf, $covered, $total, $pct)
        }
    }

    if ($coreTotal -eq 0) { throw 'No core files found in coverage report.' }
    $corePct = ($coreCovered * 100.0) / $coreTotal
    $adapterPct = if ($adapterTotal -gt 0) { ($adapterCovered * 100.0) / $adapterTotal } else { 0.0 }
    Write-Host ("Core production line coverage:    {0}/{1} ({2:N2}%) [gate: >= 95.00%]" -f $coreCovered, $coreTotal, $corePct) -ForegroundColor Green
    Write-Host ("Adapter production line coverage: {0}/{1} ({2:N2}%)" -f $adapterCovered, $adapterTotal, $adapterPct)
    if ($corePct -lt 95.0) {
        throw ("Core production line coverage {0:N2}% is below the 95.00% gate." -f $corePct)
    }

    Write-Host '=== 5. Release build ===' -ForegroundColor Cyan
    & (Join-Path $PSScriptRoot 'build-release.ps1')

    $releaseExe = Join-Path $repoRoot 'target\release\real-close.exe'
    $sizeKb = [math]::Round((Get-Item -LiteralPath $releaseExe).Length / 1KB, 1)
    Write-Host ("Release binary: {0} ({1} KB)" -f $releaseExe, $sizeKb)

    Write-Host '=== 6. CLI & quiet isolated smoke checks ===' -ForegroundColor Cyan
    $cargoVersion = ((& cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages | Where-Object { $_.name -eq 'real-close' }).version
    $verOut = (& $releaseExe --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $verOut -ne "RealClose $cargoVersion") {
        throw "Unexpected --version output: '$verOut' (exit $LASTEXITCODE)"
    }
    Write-Host "  --version: $verOut"

    if ($Headless) {
        Write-Host '  Headless: skipped the development watcher and control window smoke runs.' -ForegroundColor Yellow
        Write-Host 'All headless checks passed!' -ForegroundColor Green
        return
    }

    # The release exe is a GUI-subsystem program: '&' would return before it
    # exits, so wait explicitly and check its real exit code.
    foreach ($smokeArgs in @(
        @('--development', '--watch', '--smoke-ms', '250'),
        @('--development', '--smoke-ms', '250')
    )) {
        $smoke = Start-Process -FilePath $releaseExe -ArgumentList $smokeArgs -Wait -PassThru -NoNewWindow
        if ($smoke.ExitCode -ne 0) { throw "Smoke run '$($smokeArgs -join ' ')' failed (exit $($smoke.ExitCode))" }
        Write-Host "  $($smokeArgs -join ' '): OK (exit 0)"
    }

    # Clean up smoke dev-data inside target\release so release folder stays clean
    $releaseDevData = Join-Path $repoRoot 'target\release\dev-data'
    if (Test-Path -LiteralPath $releaseDevData) {
        Remove-Item -LiteralPath $releaseDevData -Recurse -Force
    }

    Write-Host 'All checks passed!' -ForegroundColor Green
} finally {
    Pop-Location
}
