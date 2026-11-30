use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::cli::RunMode;
use crate::config::STARTER_APPS_TXT;

pub const CONFIG_FILE_NAME: &str = "apps.txt";
pub const LOG_FILE_NAME: &str = "real-close.log";
pub const DEV_DATA_DIR_NAME: &str = "dev-data";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub config_file: PathBuf,
    pub log_file: PathBuf,
}

impl AppPaths {
    pub fn from_exe_path(exe_path: &Path, mode: RunMode) -> Result<Self, String> {
        let Some(exe_dir) = exe_path.parent() else {
            return Err(format!(
                "executable path '{}' has no parent directory",
                exe_path.display()
            ));
        };
        if exe_dir.as_os_str().is_empty() {
            return Err(format!(
                "executable path '{}' must include a directory",
                exe_path.display()
            ));
        }

        let data_dir = match mode {
            RunMode::Normal => exe_dir.to_path_buf(),
            RunMode::Development => exe_dir.join(DEV_DATA_DIR_NAME),
        };
        let config_file = data_dir.join(CONFIG_FILE_NAME);
        let log_file = data_dir.join(LOG_FILE_NAME);
        Ok(Self {
            data_dir,
            config_file,
            log_file,
        })
    }

    pub fn ensure_data_dir(&self) -> Result<(), String> {
        fs::create_dir_all(&self.data_dir).map_err(|e| {
            format!(
                "failed to create data directory '{}': {e}",
                self.data_dir.display()
            )
        })
    }

    /// Creates a starter `apps.txt` if it does not yet exist. Returns `true` if created.
    pub fn ensure_default_config(&self) -> Result<bool, String> {
        self.ensure_data_dir()?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.config_file)
        {
            Ok(mut file) => {
                file.write_all(STARTER_APPS_TXT.as_bytes()).map_err(|e| {
                    format!(
                        "failed to write starter config '{}': {e}",
                        self.config_file.display()
                    )
                })?;
                Ok(true)
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(err) => Err(format!(
                "failed to create config file '{}': {err}",
                self.config_file.display()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "realclose-paths-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn portable_and_isolated_development_paths_do_not_overlap() {
        let exe = Path::new(r"C:\Apps\RealClose\real-close.exe");
        let normal = AppPaths::from_exe_path(exe, RunMode::Normal).expect("normal paths");
        let dev = AppPaths::from_exe_path(exe, RunMode::Development).expect("dev paths");

        assert_eq!(normal.config_file, Path::new(r"C:\Apps\RealClose\apps.txt"));
        assert_eq!(
            normal.log_file,
            Path::new(r"C:\Apps\RealClose\real-close.log")
        );
        assert_eq!(
            dev.config_file,
            Path::new(r"C:\Apps\RealClose\dev-data\apps.txt")
        );
        assert_eq!(
            dev.log_file,
            Path::new(r"C:\Apps\RealClose\dev-data\real-close.log")
        );
        assert_ne!(normal.config_file, dev.config_file);
        assert_ne!(normal.log_file, dev.log_file);
    }

    #[test]
    fn rejects_exe_path_without_parent() {
        assert!(AppPaths::from_exe_path(Path::new("real-close.exe"), RunMode::Normal).is_err());
        assert!(AppPaths::from_exe_path(Path::new(""), RunMode::Normal).is_err());
    }

    #[test]
    fn isolated_development_creates_starter_config_without_overwriting_existing() {
        let root = temp_dir("starter");
        fs::create_dir_all(&root).expect("create root");
        let exe = root.join("real-close.exe");
        let dev_paths = AppPaths::from_exe_path(&exe, RunMode::Development).expect("dev paths");

        let created_first = dev_paths.ensure_default_config().expect("create starter");
        assert!(created_first);
        let content = fs::read_to_string(&dev_paths.config_file).expect("read starter");
        assert!(content.contains("Viber.exe"));

        fs::write(&dev_paths.config_file, "Custom.exe\n").expect("overwrite");
        let created_second = dev_paths.ensure_default_config().expect("second ensure");
        assert!(!created_second);
        let kept = fs::read_to_string(&dev_paths.config_file).expect("read kept");
        assert_eq!(kept, "Custom.exe\n");

        // Normal config must not have been touched by development mode.
        let normal_paths = AppPaths::from_exe_path(&exe, RunMode::Normal).expect("normal paths");
        assert!(!normal_paths.config_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_contextual_errors_when_paths_are_blocked() {
        let root = temp_dir("blocked");
        fs::create_dir_all(&root).expect("create root");

        // Block dev-data creation with an existing file.
        let blocking_file = root.join(DEV_DATA_DIR_NAME);
        fs::write(&blocking_file, "blocker").expect("write blocker");
        let exe = root.join("real-close.exe");
        let dev_paths = AppPaths::from_exe_path(&exe, RunMode::Development).expect("dev paths");
        assert!(dev_paths.ensure_data_dir().is_err());

        // Block config_file creation with an existing directory.
        let normal_paths = AppPaths::from_exe_path(&exe, RunMode::Normal).expect("normal paths");
        fs::create_dir_all(&normal_paths.config_file).expect("create dir at config_file");
        assert!(normal_paths.ensure_default_config().is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
