use std::path::Path;

use crate::cli::RunMode;

pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const STARTUP_APPROVED_KEY_PATH: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
pub const MAX_RUN_COMMAND_CHARS: usize = 260;

/// Capability token proving the process is in normal mode and allowed to read/write
/// Windows startup registration. Cannot be constructed in `--development` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupAccess(());

impl StartupAccess {
    pub fn for_mode(mode: RunMode) -> Option<Self> {
        match mode {
            RunMode::Normal => Some(Self(())),
            RunMode::Development => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupState {
    Installed,
    DisabledInTaskManager,
    OwnedByOtherCopy(String),
    NotInstalled,
}

impl StartupState {
    #[cfg(test)]
    pub fn is_effective_on(&self) -> bool {
        matches!(self, Self::Installed)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Installed => "Installed (starts with Windows)",
            Self::DisabledInTaskManager => "Off (disabled in Task Manager)",
            Self::OwnedByOtherCopy(_) => "Off (registered to another copy)",
            Self::NotInstalled => "Not installed",
        }
    }
}

/// Builds `"<abs_exe_path>" --watch` and validates Windows Run key constraints.
pub fn build_watcher_command(exe_path: &Path) -> Result<String, String> {
    if !exe_path.is_absolute() {
        return Err(format!(
            "cannot register relative executable path '{}'",
            exe_path.display()
        ));
    }
    let Some(path_str) = exe_path.to_str() else {
        return Err("executable path is not valid UTF-8".to_owned());
    };
    if path_str.contains('"') || path_str.contains('\0') {
        return Err("executable path contains invalid characters ('\"' or NUL)".to_owned());
    }
    let command = format!("\"{path_str}\" --watch");
    let utf16_len = command.encode_utf16().count();
    if utf16_len > MAX_RUN_COMMAND_CHARS {
        return Err(format!(
            "startup command length ({utf16_len}) exceeds Windows {MAX_RUN_COMMAND_CHARS}-character limit"
        ));
    }
    Ok(command)
}

/// Compares a stored Run value against this copy's expected command:
/// strips trailing NULs and compares uppercase (no other path normalization).
pub fn commands_match(stored: &str, expected: &str) -> bool {
    let a = stored.trim_end_matches('\0').to_uppercase();
    let b = expected.trim_end_matches('\0').to_uppercase();
    a == b
}

/// Task Manager writes an odd first byte (e.g. `0x03`) under `StartupApproved\Run` when disabled.
/// A missing value or an even first byte means enabled.
pub fn is_startup_approved_enabled(bytes: Option<&[u8]>) -> bool {
    match bytes {
        None => true,
        Some([]) => true,
        Some([first, ..]) => (first & 1) == 0,
    }
}

pub fn evaluate_startup_state(
    run_value: Option<&str>,
    approved_bytes: Option<&[u8]>,
    expected_command: &str,
) -> StartupState {
    let Some(raw) = run_value else {
        return StartupState::NotInstalled;
    };
    let trimmed = raw.trim_end_matches('\0');
    if trimmed.is_empty() {
        return StartupState::NotInstalled;
    }
    if !commands_match(trimmed, expected_command) {
        return StartupState::OwnedByOtherCopy(trimmed.to_owned());
    }
    if is_startup_approved_enabled(approved_bytes) {
        StartupState::Installed
    } else {
        StartupState::DisabledInTaskManager
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_development_cannot_construct_startup_access() {
        assert!(StartupAccess::for_mode(RunMode::Normal).is_some());
        assert!(StartupAccess::for_mode(RunMode::Development).is_none());
    }

    #[test]
    fn builds_and_validates_watcher_run_command() {
        let exe = Path::new(r"C:\Apps\RealClose\real-close.exe");
        let cmd = build_watcher_command(exe).expect("valid absolute path");
        assert_eq!(cmd, r#""C:\Apps\RealClose\real-close.exe" --watch"#);

        assert!(build_watcher_command(Path::new(r"relative\real-close.exe")).is_err());
        assert!(build_watcher_command(Path::new(r#"C:\bad"dir\real-close.exe"#)).is_err());

        let long_dir = "a".repeat(250);
        let long_path = format!(r"C:\{long_dir}\real-close.exe");
        assert!(build_watcher_command(Path::new(&long_path)).is_err());
    }

    #[test]
    fn evaluates_startup_state_including_task_manager_and_other_copy() {
        let expected = r#""C:\Apps\RealClose\real-close.exe" --watch"#;

        assert_eq!(
            evaluate_startup_state(None, None, expected),
            StartupState::NotInstalled
        );
        assert_eq!(
            evaluate_startup_state(Some("\0\0"), None, expected),
            StartupState::NotInstalled
        );

        let installed = evaluate_startup_state(
            Some(r#""c:\apps\realclose\real-close.exe" --watch"#),
            None,
            expected,
        );
        assert_eq!(installed, StartupState::Installed);
        assert!(installed.is_effective_on());
        assert_eq!(installed.label(), "Installed (starts with Windows)");

        let enabled_even = evaluate_startup_state(
            Some(expected),
            Some(&[
                0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ]),
            expected,
        );
        assert_eq!(enabled_even, StartupState::Installed);

        let enabled_empty = evaluate_startup_state(Some(expected), Some(&[]), expected);
        assert_eq!(enabled_empty, StartupState::Installed);

        let disabled_tm = evaluate_startup_state(
            Some(expected),
            Some(&[
                0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ]),
            expected,
        );
        assert_eq!(disabled_tm, StartupState::DisabledInTaskManager);
        assert!(!disabled_tm.is_effective_on());
        assert_eq!(disabled_tm.label(), "Off (disabled in Task Manager)");

        let other =
            evaluate_startup_state(Some(r#""D:\Other\real-close.exe" --watch"#), None, expected);
        assert_eq!(
            other,
            StartupState::OwnedByOtherCopy(r#""D:\Other\real-close.exe" --watch"#.to_owned())
        );
        assert!(!other.is_effective_on());
        assert_eq!(other.label(), "Off (registered to another copy)");
        assert_eq!(StartupState::NotInstalled.label(), "Not installed");
    }
}
