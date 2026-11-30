use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 512 * 1024;

#[derive(Clone)]
pub struct Logger {
    path: Arc<PathBuf>,
    lock: Arc<Mutex<()>>,
}

impl Logger {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path: Arc::new(path),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn info(&self, message: &str) {
        self.write_line("INFO", message);
    }

    pub fn warn(&self, message: &str) {
        self.write_line("WARN", message);
    }

    pub fn error(&self, message: &str) {
        self.write_line("ERROR", message);
    }

    fn write_line(&self, level: &str, message: &str) {
        let Ok(_guard) = self.lock.lock() else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&*self.path)
            && meta.len() > MAX_LOG_BYTES
        {
            let _ = fs::write(&*self.path, "");
        }
        let timestamp = utc_timestamp_now();
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&*self.path)
        {
            let _ = writeln!(file, "{timestamp} [{level}] {message}");
        }
    }
}

fn utc_timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_seconds(secs)
}

fn format_utc_seconds(total_secs: u64) -> String {
    let days = (total_secs / 86_400) as i64;
    let rem = total_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (Gregorian UTC).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_utc_timestamps() {
        assert_eq!(format_utc_seconds(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_seconds(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn writes_log_entries_to_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "realclose-log-test-{}-{nanos}.log",
            std::process::id()
        ));
        let logger = Logger::new(path.clone());
        logger.info("started");
        logger.warn("warning");
        logger.error("boom");

        let content = fs::read_to_string(&path).expect("read log");
        assert!(content.contains("[INFO] started"));
        assert!(content.contains("[WARN] warning"));
        assert!(content.contains("[ERROR] boom"));
        let _ = fs::remove_file(&path);
    }
}
