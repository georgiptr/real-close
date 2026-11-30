# RealClose project rules

If `AGENTS.local.md` exists beside this file, read and follow it too. It holds
private rules for this checkout (such as deployment), is ignored by Git, and
wins on conflict.

## Product and implementation

**WEIGHT_FIRST.** This is a small native Windows Rust utility. Prioritize minimal dependencies,
RAM and idle CPU. Default to Win32/native controls and Direct2D where
useful. Ask explicitly before adding dependencies or choosing changes expected to
grow the app's weight. Explain the tradeoff. No bundled browser/heavy runtime.

**SPEED_RELEASE.** `rust-toolchain.toml` pins the exact Rust version; bump it
deliberately and rerun the full quality check. Release builds optimize for
runtime speed: opt-level 3, fat LTO, one codegen unit, strip, static CRT and
`target-cpu=x86-64-v2`. Anything that sets `RUSTFLAGS` repeats the crt-static and
target-cpu flags. Panics unwind.
Choose Rust module boundaries for this app, not a generic shared framework.

**PLAN_FIRST.** Explain consequential decisions, ask high-level questions, agree on a short plan,
then implement. Reuse settled decisions below rather than guessing or re-asking.

- Interface: No tray icon. Double-clicking real-close.exe opens a compact DPI-aware native Win32 control window with live watcher/startup status, apps.txt summary, Install/Uninstall buttons, Open apps.txt, and View Log. Background watcher (--watch) is completely headless.
- Windows startup: Managed via Install/Uninstall buttons in the config window (not a tray checkbox). Registers HKCU\Software\Microsoft\Windows\CurrentVersion\Run value 'RealClose' with '"<exe>" --watch' and clears StartupApproved\Run when installing; removes both on uninstall only if the Run value belongs to this copy. Default off; never written automatically on launch or in --development mode.
- State behavior: Two modes in one portable executable: (1) default GUI control window (Install, Uninstall, status, Open apps.txt, View Log; single-instance focuses existing window) and (2) headless background watcher (--watch; no window, no tray icon; single-instance). Watcher monitors apps.txt beside the executable (one case-insensitive EXE filename per line, # comments ignored) and reloads automatically on change. When a listed app's last visible top-level main window hides or is destroyed while not minimized (!IsIconic), after a 150ms re-check it posts WM_QUIT to the app's GUI thread(s), waits up to 10s, and falls back to TerminateProcess for remaining same-EXE processes in the current user session. In --development mode, watcher runs in dry-run mode and Install/Uninstall are disabled.
- Version policy: Semver starting at 1.0.0. Cargo.toml is the single source; src/version.rs reads it and build.rs derives the Windows version resource and manifest version (MAJOR.MINOR.PATCH.0). Shown in the window title ('RealClose 1.0.0', '[DEV]' in development) and --version output. Bump only in release commits.
- Executable: `real-close.exe`
- GitHub release: Released on GitHub as `georgiptr/real-close` (MIT, Georgi Petrov); portable ZIP `RealClose-X.Y.Z-windows-x64-portable.zip` (exe, LICENSE, README.md, THIRD_PARTY_LICENSES.txt) built by the tag-triggered draft workflow. See docs/RELEASING.md.

## Runtime and development

**PORTABLE_DATA.** Runtime settings, state and logs live beside the executable; paths are relative
to that executable, not the working directory. Ask about changes to state policy.
**SINGLE_NORMAL_INSTANCE.** Guard normal mode against duplicate instances before it starts workers or writes
runtime data.

**ISOLATED_DEVELOPMENT.** Include explicit `--development` mode with its own instance guard, identity,
settings/state/logs and simulated/dry-run external actions. It must run alongside
the last deployed normal instance without interfering. Disable development
startup registration and unrequested global shortcuts; real external integration
tests require deliberate opt-in. A debug build alone is not isolation.

**DEV_LABEL.** No tray icon. Mark development with `[DEV]` in the window title and
`(development)` in `--version`.

**SEMVER.** The version in Cargo.toml (`MAJOR.MINOR.PATCH`) is the single source.
Show it in tray status/tooltip and window titles where present, and provide
`--version` without starting app work. Bump it only when releasing: patch
for fixes, minor for features, major for breaking data/settings changes. Builds,
commits and local deploys do not bump it.

**DPI_AWARE.** Windows/dialogs must be DPI-aware. Themes, high-contrast features, keyboard
navigation enhancements and screenshot-review gates are not baseline scope.

## Named maintainability rules

Use this lean baseline; discuss app-specific exceptions during planning. Adapt
module boundaries to actual needs. The rules do not impose a framework, a fixed
folder count, arbitrary file/function length limits, or a trait for every type.

| Rule / principle | Required practice |
| --- | --- |
| **SIMPLE_DESIGN — KISS/YAGNI** | Implement the agreed need with few moving parts. Add abstractions, generic frameworks, dependencies and extension points for concrete needs. |
| **FOCUSED_MODULES — single responsibility (SRP)** | Give modules coherent responsibilities and reasons to change. Keep startup glue and window callbacks focused; split mixed-purpose modules when it improves ownership/readability. |
| **PURE_CORE** | Keep meaningful decisions testable without Windows, devices, networking or UI. Separate the OS/I/O glue from that core at boundaries the app actually needs. |
| **SINGLE_OWNER** | Give each mutable resource and state machine a clear owner. Use commands and read snapshots where concurrency exists; avoid a shared mutable whole-app object as the default. |
| **EXPLICIT_STATE** | Use meaningful types and invariants for state transitions. Keep user intent separate from observed connectivity, pending requests and confirmed outcomes. Use enums/newtypes where they prevent ambiguity. |
| **ONE_SOURCE_OF_TRUTH — DRY** | Define shared policy, validation and configuration knowledge once. Similar-looking code implementing different rules need not become a shared abstraction. |
| **NATIVE_LIFETIMES — RAII** | Keep unsafe/FFI boundaries small and documented. Own and release native resources on errors as well as normal exit; distinguish owned and borrowed handles. Avoid locks or mutable borrows across reentrant Win32 calls. |
| **EXPLICIT_FAILURES** | Return contextual errors for expected I/O, parse, settings and device failures. Do not silently swallow them or turn them into success-looking state. Panics/unwraps belong in tests or documented internal invariants, not ordinary recovery. |
| **BOUNDED_BACKGROUND_WORK** | Keep blocking work off UI callbacks. Bound queues/retries and make waits cancelable where applicable. Idle work should wait on events/timers rather than spin; introduce concurrency for actual needs. |
| **BEHAVIOR_TESTS** | Test observable behavior, invariants, edge cases and failures; inject time/I/O where useful. Add regressions for actual bugs. Coverage complements assertions and integration trials. |

Keep these names stable and use them in design/review discussions and relevant
test names. Add a few targeted architecture/behavior guards where they protect
real boundaries. Enforce judgment-based principles through review rather than
brittle wording checks. Definitions live here; do not create a second RULES.md
or annotate every function with a rule label.

## Quality

Quality command: `powershell -ExecutionPolicy Bypass -File scripts/check.ps1` (`-Headless` in CI skips the smoke runs that need a desktop)

**CORE_COVERAGE_95.** Run formatting, strict Clippy, meaningful tests, measured coverage and a release
build. Require at least 95% production line coverage of the documented core;
exclude test bodies and report Windows UI/adapters separately. Do not move core
behavior into exclusions or present a test count as coverage. Test restart/state
and normal/development isolation. Report actual native/integration test limits.
Use isolated development data and fake/dry-run actions for routine verification.

**QUIET_UI_TESTS.** Tests and smoke runs must not pop up windows or dialogs, take
focus, add taskbar buttons or move the pointer on the developer's screen. Each
native window test first moves its thread (and any dialog-answering helper
thread) to a private test desktop via a `#[cfg(test)]` helper, before creating
windows. Drive UI with synthetic messages, not real input. Runs that need the
visible desktop (tray registration, pixel screenshots) open windows beyond the
virtual screen without activating them, through one show/activate helper that
leaves normal launches unchanged. Document anything that still appears briefly.

## Commit and deploy

Deployment folder and command: see AGENTS.local.md.

**COMMIT_AND_DEPLOY.** After checks pass, commit the intended changes and deploy locally without waiting
for routine confirmation. Initialize/reuse local Git. Inspect staged changes;
exclude runtime files, credentials, logs, captures, development data and build
output. Do not publish, push, or create remote repositories unless requested.

**ONE_COMMIT_PER_RELEASE.** Local work may use separate commits. The remote only
receives releases: before each release, squash all commits since the previous
release tag into one commit titled exactly `Release vX.Y.Z`, with no body, and
push nothing between releases.

**NO_PRIVATE_DETAILS.** Tracked files, commit messages, tags, release notes and
binaries never contain local machine paths, usernames, email addresses, private
tooling or environment details. Keep those in AGENTS.local.md and `.local/`,
both ignored. Review staged changes and commit messages for them before
committing.

Follow the version policy above, not an assumed bump on every build or commit.
Stop only the intended deployed process, prefer graceful exit, copy the intended
release artifacts, and start/restart according to the agreed state/external-action
policy. No mandatory rollback/archive procedure. Discuss an actual data reset or
migration if needed. Report the deployed version and the verification/coverage results.

**SHARED_AGENT_RULES.** Keep durable rules in this AGENTS.md. Claude Code reads it natively, so there is
no CLAUDE.md; add one only for rules specific to Claude Code, starting with `@AGENTS.md`.
