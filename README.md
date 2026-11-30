# RealClose

RealClose is a tiny portable Windows utility that really closes the apps you
choose when you click their **X** button, instead of letting them keep running
hidden in the system tray.

## Requirements

Windows 11 x64. No installer, no admin rights, no runtime to install.

## Download

Get `RealClose-X.Y.Z-windows-x64-portable.zip` from the
[latest release](https://github.com/georgiptr/real-close/releases/latest),
extract the `RealClose-X.Y.Z` folder anywhere you can write to (for example a
folder in your user profile), and keep the files together.

## How to use it

1. Double-click `real-close.exe`. A small control window shows whether the
   background watcher is running and whether it starts with Windows.
2. Click **Open apps.txt** and list the programs RealClose should close, one EXE
   file name per line. Names are case-insensitive and lines starting with `#`
   are comments:
   ```text
   Viber.exe
   ChatGPT.exe
   ```
3. Click **Install**. RealClose starts its background watcher now and at every
   sign-in. The watcher has no window and no tray icon, and it reloads
   `apps.txt` automatically when you save it.

When the last visible window of a listed app is hidden or closed while it is not
minimized, RealClose asks the app to quit, waits up to 10 seconds, and then ends
any remaining processes with that EXE name in your session. Minimizing a window
never closes the app.

**Uninstall** in the control window stops the watcher and removes the startup
entry. To remove RealClose completely, click Uninstall and then delete its
folder.

## Where data lives

Everything stays beside `real-close.exe`:

- `apps.txt`: your list of apps (created on first launch, with commented-out examples only).
- `real-close.log`: what the watcher did and why.

Startup uses the per-user registry value
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\RealClose`, written only when
you click Install.

## Command line

```text
real-close.exe                 Open the control window
real-close.exe --watch         Run the background watcher (what Install registers)
real-close.exe --version       Print the version
real-close.exe --help          List all options
```

`--development` runs an isolated copy that keeps its own `dev-data` folder,
never closes anything (dry run) and cannot install itself.

## Build from source

Install [rustup](https://rustup.rs/) and the Visual Studio C++ build tools with
the Windows SDK. `rust-toolchain.toml` selects the Rust version.

```powershell
powershell -ExecutionPolicy Bypass -File scripts/check.ps1
```

This runs formatting, Clippy, the tests, a coverage gate, a release build and
short isolated smoke runs. `scripts/package.ps1` builds the portable ZIP in
`dist\`. See [docs/RELEASING.md](docs/RELEASING.md).

For development, `cargo dev` opens the isolated control window and
`cargo dev-watch` runs the isolated dry-run watcher.

## License

MIT. See [LICENSE](LICENSE). Third-party license texts are included in the
release ZIP as `THIRD_PARTY_LICENSES.txt`.
