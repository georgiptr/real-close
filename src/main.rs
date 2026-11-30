#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod config;
mod logging;
mod paths;
mod startup_policy;
mod version;
mod watcher_policy;
mod win_instance;
mod win_startup;
mod win_ui;
mod win_watcher;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

use crate::cli::{LaunchAction, parse_args};
use crate::logging::Logger;
use crate::paths::AppPaths;
use crate::version::version_output;
use crate::win_instance::{InstanceRole, acquire_instance, focus_existing_control_window};

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let opts = match parse_args(&raw_args) {
        Ok(opts) => opts,
        Err(err) => {
            attach_parent_console();
            let _ = writeln!(io::stderr(), "real-close error: {err}");
            return ExitCode::from(2);
        }
    };

    match opts.action {
        LaunchAction::PrintHelp => {
            attach_parent_console();
            let _ = write!(io::stdout(), "{}", cli::help_text());
            return ExitCode::SUCCESS;
        }
        LaunchAction::PrintVersion => {
            attach_parent_console();
            let _ = writeln!(io::stdout(), "{}", version_output(opts.mode));
            return ExitCode::SUCCESS;
        }
        LaunchAction::Watch | LaunchAction::ControlWindow => {}
    }

    let exe_path = match env::current_exe() {
        Ok(p) => p,
        Err(err) => {
            attach_parent_console();
            let _ = writeln!(io::stderr(), "failed to resolve executable path: {err}");
            return ExitCode::FAILURE;
        }
    };

    let paths = match AppPaths::from_exe_path(&exe_path, opts.mode) {
        Ok(p) => p,
        Err(err) => {
            attach_parent_console();
            let _ = writeln!(io::stderr(), "failed to resolve portable paths: {err}");
            return ExitCode::FAILURE;
        }
    };

    let logger = Logger::new(paths.log_file.clone());

    match opts.action {
        LaunchAction::Watch => {
            let _guard = match acquire_instance(InstanceRole::Watcher, opts.mode) {
                Ok(Some(g)) => g,
                Ok(None) => return ExitCode::SUCCESS,
                Err(err) => {
                    logger.error(&format!("Failed to acquire watcher instance lock: {err}"));
                    return ExitCode::FAILURE;
                }
            };
            if let Err(err) =
                win_watcher::run_watcher(opts.mode, &paths, &logger, opts.quiet_smoke_ms)
            {
                logger.error(&format!("Watcher exited with error: {err}"));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        LaunchAction::ControlWindow => {
            let _guard = match acquire_instance(InstanceRole::ControlWindow, opts.mode) {
                Ok(Some(g)) => g,
                Ok(None) => {
                    let _ = focus_existing_control_window(opts.mode);
                    return ExitCode::SUCCESS;
                }
                Err(err) => {
                    logger.error(&format!(
                        "Failed to acquire control window instance lock: {err}"
                    ));
                    return ExitCode::FAILURE;
                }
            };
            if let Err(err) = win_ui::run_control_window(
                opts.mode,
                &exe_path,
                &paths,
                &logger,
                opts.quiet_smoke_ms,
            ) {
                logger.error(&format!("Control window failed: {err}"));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        LaunchAction::PrintHelp | LaunchAction::PrintVersion => unreachable!(),
    }
}

fn attach_parent_console() {
    // SAFETY: safe to call in GUI-subsystem apps; ignored if no parent console exists.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(test)]
mod architecture_tests {
    use std::fs;
    use std::path::Path;

    /// PURE_CORE boundary guard: core decision/policy modules must not import `windows_sys`.
    #[test]
    fn pure_core_does_not_import_windows_sys() {
        let core_files = [
            "src/cli.rs",
            "src/config.rs",
            "src/paths.rs",
            "src/startup_policy.rs",
            "src/version.rs",
            "src/watcher_policy.rs",
        ];
        for file in core_files {
            let content = fs::read_to_string(Path::new(file))
                .unwrap_or_else(|e| panic!("failed to read {file}: {e}"));
            assert!(
                !content.contains("windows_sys"),
                "PURE_CORE violation: {file} must not import windows_sys"
            );
        }
    }
}
