# Builds the speed-optimized release executable target\release\real-close.exe.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
# Environment rustflags replace the .cargo/config.toml rustflags, so repeat the
# static CRT and x86-64-v2 CPU baseline here, plus any caller-supplied flags.
$flags = @('-C', 'target-feature=+crt-static', '-C', 'target-cpu=x86-64-v2')
if ($previousFlags) {
    $flags += $previousFlags.Split([char]31)
} elseif ($env:RUSTFLAGS) {
    $flags += $env:RUSTFLAGS -split '\s+' | Where-Object { $_ }
}
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
# Remap local source paths out of the binary. More specific mappings come last;
# both Windows path spellings can appear in panic locations.
foreach ($mapping in @(
    @($env:USERPROFILE, '/user'),
    @($cargoHome, '/cargo'),
    @($rustupHome, '/rustup'),
    @($repoRoot, '/build')
)) {
    if ($mapping[0]) {
        $path = [IO.Path]::GetFullPath($mapping[0]).TrimEnd('\', '/')
        $flags += "--remap-path-prefix=$path=$($mapping[1])"
        $flags += "--remap-path-prefix=$($path.Replace('\', '/'))=$($mapping[1])"
    }
}
Push-Location -LiteralPath $repoRoot
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $arguments = @('build', '--release', '--locked')
    if ($Offline) { $arguments += '--offline' }
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    Pop-Location
}
