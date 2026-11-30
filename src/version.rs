use crate::cli::RunMode;

pub const APP_NAME: &str = "RealClose";
/// Semver from Cargo.toml, the single source of the app version.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const STARTUP_VALUE_NAME: &str = "RealClose";

pub fn window_title(mode: RunMode) -> String {
    match mode {
        RunMode::Normal => format!("{APP_NAME} {APP_VERSION}"),
        RunMode::Development => format!("{APP_NAME} {APP_VERSION} [DEV]"),
    }
}

pub fn version_output(mode: RunMode) -> String {
    match mode {
        RunMode::Normal => format!("{APP_NAME} {APP_VERSION}"),
        RunMode::Development => format!("{APP_NAME} {APP_VERSION} (development)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_version_is_cargo_semver_in_titles_and_cli() {
        let parts: Vec<&str> = APP_VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "version must be MAJOR.MINOR.PATCH");
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
        assert_eq!(
            window_title(RunMode::Normal),
            format!("RealClose {APP_VERSION}")
        );
        assert_eq!(
            window_title(RunMode::Development),
            format!("RealClose {APP_VERSION} [DEV]")
        );
        assert_eq!(
            version_output(RunMode::Normal),
            format!("RealClose {APP_VERSION}")
        );
        assert_eq!(
            version_output(RunMode::Development),
            format!("RealClose {APP_VERSION} (development)")
        );
    }
}
