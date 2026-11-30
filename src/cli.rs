#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Normal,
    Development,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchAction {
    ControlWindow,
    Watch,
    PrintVersion,
    PrintHelp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliOptions {
    pub mode: RunMode,
    pub action: LaunchAction,
    pub quiet_smoke_ms: Option<u64>,
}

pub fn help_text() -> &'static str {
    "RealClose - really close configured Windows apps when you click X\n\
     \n\
     Usage:\n\
       real-close.exe [OPTIONS]\n\
     \n\
     Options:\n\
       --watch             Run the headless background watcher (no window, no tray)\n\
       --development       Run in isolated development mode (dev-data/, dry-run close)\n\
       --version, -V       Print version and exit\n\
       --help, -h          Print this help and exit\n\
       --smoke-ms <MS>     Quiet off-screen smoke run that exits after <MS> ms (max 30000)\n"
}

pub fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut mode = RunMode::Normal;
    let mut watch = false;
    let mut print_version = false;
    let mut print_help = false;
    let mut quiet_smoke_ms: Option<u64> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--watch" => watch = true,
            "--development" => mode = RunMode::Development,
            "--version" | "-V" => print_version = true,
            "--help" | "-h" => print_help = true,
            "--smoke-ms" => {
                idx += 1;
                let Some(raw) = args.get(idx) else {
                    return Err("--smoke-ms requires a millisecond value".to_owned());
                };
                let ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --smoke-ms value '{raw}': expected integer"))?;
                if ms == 0 || ms > 30_000 {
                    return Err(format!(
                        "invalid --smoke-ms value {ms}: must be between 1 and 30000"
                    ));
                }
                quiet_smoke_ms = Some(ms);
            }
            unknown => {
                return Err(format!(
                    "unknown argument '{unknown}' (run with --help for usage)"
                ));
            }
        }
        idx += 1;
    }

    let action = if print_help {
        LaunchAction::PrintHelp
    } else if print_version {
        LaunchAction::PrintVersion
    } else if watch {
        LaunchAction::Watch
    } else {
        LaunchAction::ControlWindow
    };

    Ok(CliOptions {
        mode,
        action,
        quiet_smoke_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn defaults_to_normal_control_window() {
        let opts = parse_args(&[]).expect("empty args should parse");
        assert_eq!(opts.mode, RunMode::Normal);
        assert_eq!(opts.action, LaunchAction::ControlWindow);
        assert_eq!(opts.quiet_smoke_ms, None);
    }

    #[test]
    fn parses_watch_and_development_flags() {
        let opts = parse_args(&vec_s(&["--development", "--watch"])).expect("flags should parse");
        assert_eq!(opts.mode, RunMode::Development);
        assert_eq!(opts.action, LaunchAction::Watch);
    }

    #[test]
    fn version_and_help_precedence() {
        let ver = parse_args(&vec_s(&["--watch", "--version"])).expect("version should parse");
        assert_eq!(ver.action, LaunchAction::PrintVersion);

        let short_ver = parse_args(&vec_s(&["-V"])).expect("-V should parse");
        assert_eq!(short_ver.action, LaunchAction::PrintVersion);

        let help = parse_args(&vec_s(&["--version", "-h"])).expect("help should parse");
        assert_eq!(help.action, LaunchAction::PrintHelp);
        assert!(help_text().contains("--watch"));
    }

    #[test]
    fn parses_and_validates_smoke_ms() {
        let ok = parse_args(&vec_s(&["--development", "--smoke-ms", "250"]))
            .expect("valid smoke should parse");
        assert_eq!(ok.quiet_smoke_ms, Some(250));

        assert!(parse_args(&vec_s(&["--smoke-ms"])).is_err());
        assert!(parse_args(&vec_s(&["--smoke-ms", "abc"])).is_err());
        assert!(parse_args(&vec_s(&["--smoke-ms", "0"])).is_err());
        assert!(parse_args(&vec_s(&["--smoke-ms", "60000"])).is_err());
    }

    #[test]
    fn rejects_unknown_arguments() {
        let err = parse_args(&vec_s(&["--bogus"])).expect_err("unknown arg must fail");
        assert!(err.contains("--bogus"));
    }
}
