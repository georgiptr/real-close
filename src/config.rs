use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const STARTER_APPS_TXT: &str = "\
# RealClose - list one EXE filename per line (case-insensitive).
# Lines starting with # or ; are ignored.
# Save this file and the running watcher picks up changes automatically.
#
# Examples:
# Viber.exe
# ChatGPT.exe
# Bionic.exe
";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppList {
    entries: Vec<String>,
    lookup: HashSet<String>,
}

impl AppList {
    pub fn parse(content: &str) -> Self {
        let mut entries = Vec::new();
        let mut lookup = HashSet::new();

        let trimmed_bom = content.strip_prefix('\u{feff}').unwrap_or(content);
        for raw_line in trimmed_bom.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some((display, normalized)) = normalize_exe_entry(line)
                && lookup.insert(normalized)
            {
                entries.push(display);
            }
        }

        Self { entries, lookup }
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        Ok(Self::parse(&content))
    }

    pub fn matches_exe(&self, exe_name_or_path: &str) -> bool {
        let Some((_, normalized)) = normalize_exe_entry(exe_name_or_path) else {
            return false;
        };
        self.lookup.contains(&normalized)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }
}

/// Extracts a clean EXE filename from a raw line or path and returns `(display, lowercase_key)`.
pub fn normalize_exe_entry(raw: &str) -> Option<(String, String)> {
    let stripped = raw.trim().trim_matches('"').trim();
    if stripped.is_empty() {
        return None;
    }

    let file_part = stripped
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(stripped)
        .trim();
    if file_part.is_empty() {
        return None;
    }

    let lower = file_part.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        if file_part.len() <= 4 {
            return None;
        }
        Some((file_part.to_owned(), lower))
    } else if file_part.contains('.') {
        // Explicit non-.exe extension: keep as-is so we don't turn foo.dll into foo.dll.exe
        Some((file_part.to_owned(), lower))
    } else {
        Some((format!("{file_part}.exe"), format!("{lower}.exe")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn parses_comments_bom_paths_bare_names_and_deduplicates() {
        let raw = "\u{feff}# header\n\n  Viber.exe  \n; semicolon comment\nchatgpt\n\"C:\\Program Files\\Bionic\\Bionic.exe\"\nviber.EXE\n";
        let list = AppList::parse(raw);

        assert_eq!(list.len(), 3);
        assert!(!list.is_empty());
        assert_eq!(list.entries(), &["Viber.exe", "chatgpt.exe", "Bionic.exe"]);
        assert!(list.matches_exe("VIBER.EXE"));
        assert!(list.matches_exe(r"C:\Apps\Viber\Viber.exe"));
        assert!(list.matches_exe("ChatGPT.exe"));
        assert!(list.matches_exe("bionic.exe"));
        assert!(!list.matches_exe("notepad.exe"));
        assert!(!list.matches_exe(""));
    }

    #[test]
    fn starter_config_has_zero_active_entries() {
        let list = AppList::parse(STARTER_APPS_TXT);
        assert!(list.is_empty());
        assert_eq!(list.len(), 0);
    }

    #[test]
    fn handles_edge_case_entries() {
        assert_eq!(normalize_exe_entry(""), None);
        assert_eq!(normalize_exe_entry("   "), None);
        assert_eq!(normalize_exe_entry(".exe"), None);
        assert_eq!(normalize_exe_entry(r"C:\dir\"), None);
        assert_eq!(
            normalize_exe_entry("custom.app"),
            Some(("custom.app".to_owned(), "custom.app".to_owned()))
        );
    }

    #[test]
    fn loads_from_disk_and_reports_missing_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let file = std::env::temp_dir().join(format!(
            "realclose-config-test-{}-{nanos}.txt",
            std::process::id()
        ));
        assert!(AppList::load_from_file(&file).is_err());

        fs::write(&file, "Viber.exe\nChatGPT.exe\n").expect("write");
        let loaded = AppList::load_from_file(&file).expect("load");
        assert_eq!(loaded.len(), 2);
        assert!(loaded.matches_exe("viber.exe"));
        let _ = fs::remove_file(&file);
    }
}
