# Builds the release executable and the portable ZIP in dist\. Never launches the app.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $repoRoot
try {
    & (Join-Path $PSScriptRoot 'build-release.ps1') -Offline:$Offline
    $metadataText = & cargo metadata --locked --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read locked dependency metadata.' }
    $metadata = $metadataText | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object { $_.name -eq 'real-close' }).version

    # License texts of every locked third-party crate. All of them are statically
    # linked or used as import libraries; no C library is bundled.
    $notices = [Collections.Generic.List[string]]::new()
    $notices.Add("RealClose $version includes code from the following crates.")
    foreach ($dep in $metadata.packages | Where-Object { $_.source } | Sort-Object name, version) {
        $notices.Add("==== $($dep.name) $($dep.version) - license: $($dep.license)")
        $folder = Split-Path -Parent $dep.manifest_path
        $licenseFiles = @(Get-ChildItem -LiteralPath $folder -File | Where-Object { $_.Name -match '^(LICENSE|COPYING|NOTICE|UNLICENSE)' } | Sort-Object Name)
        if (-not $licenseFiles) { throw "Missing license text for $($dep.name) $($dep.version)" }
        foreach ($file in $licenseFiles) {
            $notices.Add("--- $($file.Name) ---")
            $notices.Add([IO.File]::ReadAllText($file.FullName).TrimEnd())
        }
    }

    $dist = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $stage = Join-Path $repoRoot ('target\package\' + [Guid]::NewGuid().ToString() + "\RealClose-$version")
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath (Join-Path $repoRoot 'target\release\real-close.exe') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $repoRoot 'LICENSE') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $repoRoot 'README.md') -Destination $stage
    [IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY_LICENSES.txt'), ($notices -join "`r`n`r`n") + "`r`n", [Text.UTF8Encoding]::new($false))

    $zip = Join-Path $dist "RealClose-$version-windows-x64-portable.zip"
    Compress-Archive -LiteralPath $stage -DestinationPath $zip -Force
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output "Created $([IO.Path]::GetFileName($zip)) (SHA-256 $hash). Nothing was uploaded or launched."
} finally {
    Pop-Location
}
