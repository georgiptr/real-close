# Building and releasing RealClose

RealClose targets Windows 11 x64. The executable is `real-close.exe`; the source
and release package are MIT licensed.

## Build and package

1. Install rustup for Windows MSVC and the Visual C++ build tools with the
   Windows SDK (`rc.exe` embeds the icon, manifest and version resource).
   `rust-toolchain.toml` pins the Rust version with rustfmt, Clippy and
   llvm-tools; CI installs the same toolchain. Coverage needs `cargo-llvm-cov`.
2. Run `powershell -ExecutionPolicy Bypass -File scripts/check.ps1`: format
   check, strict Clippy, tests, the 95% core line coverage gate, release build,
   `--version` check and short isolated development smoke runs. `-Headless`
   skips the smoke runs that need an interactive desktop; hosted CI uses it.
3. Run `powershell -ExecutionPolicy Bypass -File scripts/package.ps1`. It
   rebuilds the release executable, collects the license texts of every locked
   dependency and writes `dist/RealClose-X.Y.Z-windows-x64-portable.zip`
   containing `RealClose-X.Y.Z/` with `real-close.exe`, `LICENSE`, `README.md`
   and `THIRD_PARTY_LICENSES.txt`. Packaging never launches the app.

`scripts/build-release.ps1` builds for runtime speed (opt-level 3, fat LTO, one
codegen unit, strip), keeps the static CRT and the x86-64-v2 CPU baseline that
Windows 11 24H2 requires, and remaps compiler source paths for the checkout,
profile and dependency caches so the binary does not contain local paths.

## Versioning

RealClose uses semver. The version in Cargo.toml is the only source: the window
title, `--version` and the Windows version resource (`X.Y.Z.0`) are derived from
it. Bump it only for a release (patch for fixes, minor for features, major for
breaking settings changes) and update Cargo.lock with
`cargo update -p real-close --offline`.

## GitHub workflow

`.github/workflows/release.yml` runs the headless check and packaging on
`windows-2025`. A manual dispatch uploads the ZIP as a workflow artifact. Pushing
a tag `vX.Y.Z` that matches Cargo.toml also creates a **draft** GitHub release
titled `RealClose X.Y.Z` with the ZIP. Review the draft before publishing:
download the ZIP, compare its SHA-256 with the digest GitHub reports, list its
contents and run only `real-close.exe --version` from the extracted copy.

Each release is a single commit titled `Release vX.Y.Z` with an annotated tag
`vX.Y.Z` (message `RealClose X.Y.Z`).

## Release notes

Replace the draft's placeholder text before publishing. Write for users: a
heading `## What's new in RealClose X.Y.Z` and a few bullets, one per change
people will notice, each a bold summary plus one sentence. Leave out internal
changes, build settings, tests, verification results, download instructions and
checksums.

The ZIP is unsigned. GitHub's asset digests detect changes but are not a
publisher signature.
