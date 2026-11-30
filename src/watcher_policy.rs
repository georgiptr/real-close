use std::collections::{HashMap, HashSet};

use crate::config::{AppList, normalize_exe_entry};

/// Delay after a main window hides/destroys before verifying no visible main window remains.
/// Avoids false positives during splash-to-main transitions or minimize animations.
pub const CLOSE_DEBOUNCE_MS: u64 = 150;

/// Cooldown after issuing a close for an app so rapid destroy cascades do not double-fire.
pub const CLOSE_COOLDOWN_MS: u64 = 2_000;

/// Grace period to wait after posting WM_QUIT before falling back to TerminateProcess.
pub const GRACEFUL_EXIT_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedWindow {
    pub hwnd: usize,
    pub pid: u32,
    pub exe_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEventKind {
    Shown,
    Hidden,
    Destroyed,
    Minimized,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCheck {
    pub exe_key: String,
    pub trigger_pid: u32,
    pub trigger_hwnd: usize,
    pub due_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseAction {
    pub exe_key: String,
    pub trigger_pid: u32,
    pub trigger_hwnd: usize,
}

/// Pure decision state for tracking configured apps' visible top-level windows and deciding
/// when an X-button hide/close should trigger a real application close.
#[derive(Debug, Default)]
pub struct WatcherState {
    tracked: HashMap<usize, TrackedWindow>,
    pending: HashMap<String, PendingCheck>,
    minimized_exes: HashSet<String>,
    last_closed_ms: HashMap<String, u64>,
}

impl WatcherState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds currently visible top-level main windows belonging to configured apps.
    pub fn seed_visible_window(&mut self, hwnd: usize, pid: u32, exe_name: &str, apps: &AppList) {
        let Some((_, exe_key)) = normalize_exe_entry(exe_name) else {
            return;
        };
        if !apps.matches_exe(&exe_key) {
            return;
        }
        self.minimized_exes.remove(&exe_key);
        self.tracked
            .insert(hwnd, TrackedWindow { hwnd, pid, exe_key });
    }

    /// Drops tracked windows and pending checks for apps removed from `apps.txt`.
    pub fn prune_unconfigured(&mut self, apps: &AppList) {
        self.tracked.retain(|_, w| apps.matches_exe(&w.exe_key));
        self.pending.retain(|exe, _| apps.matches_exe(exe));
        self.minimized_exes.retain(|exe| apps.matches_exe(exe));
    }

    pub fn has_pending_checks(&self) -> bool {
        !self.pending.is_empty()
    }

    #[cfg(test)]
    pub fn tracked_count(&self) -> usize {
        self.tracked.len()
    }

    /// Processes a desktop window event.
    ///
    /// - `is_visible_app_window`: true when `hwnd` is currently a visible, non-minimized,
    ///   top-level app window (not a tool/owned/child window).
    /// - `is_minimized`: true when `IsIconic(hwnd)` is true.
    /// - `exe_name`: process executable name if known (may be `None` on `Destroyed`).
    #[allow(clippy::too_many_arguments)]
    pub fn on_window_event(
        &mut self,
        kind: WindowEventKind,
        hwnd: usize,
        pid: u32,
        exe_name: Option<&str>,
        is_visible_app_window: bool,
        is_minimized: bool,
        now_ms: u64,
        apps: &AppList,
    ) {
        match kind {
            WindowEventKind::Shown => {
                if !is_visible_app_window || is_minimized {
                    return;
                }
                let Some(raw_exe) = exe_name else {
                    return;
                };
                let Some((_, exe_key)) = normalize_exe_entry(raw_exe) else {
                    return;
                };
                if !apps.matches_exe(&exe_key) {
                    return;
                }
                self.minimized_exes.remove(&exe_key);
                self.pending.remove(&exe_key);
                self.tracked
                    .insert(hwnd, TrackedWindow { hwnd, pid, exe_key });
            }
            WindowEventKind::Minimized => {
                if let Some(tracked) = self.tracked.get(&hwnd) {
                    let exe_key = tracked.exe_key.clone();
                    self.pending.remove(&exe_key);
                    self.minimized_exes.insert(exe_key);
                } else if let Some(raw_exe) = exe_name
                    && let Some((_, exe_key)) = normalize_exe_entry(raw_exe)
                    && apps.matches_exe(&exe_key)
                {
                    self.pending.remove(&exe_key);
                    self.minimized_exes.insert(exe_key);
                }
            }
            WindowEventKind::Hidden => {
                let Some(tracked) = self.tracked.remove(&hwnd) else {
                    return;
                };
                if is_minimized || self.minimized_exes.contains(&tracked.exe_key) {
                    return;
                }
                if !apps.matches_exe(&tracked.exe_key) {
                    return;
                }
                self.schedule_check(tracked, now_ms);
            }
            WindowEventKind::Destroyed => {
                let Some(tracked) = self.tracked.remove(&hwnd) else {
                    return;
                };
                if self.minimized_exes.contains(&tracked.exe_key) {
                    return;
                }
                if !apps.matches_exe(&tracked.exe_key) {
                    return;
                }
                self.schedule_check(tracked, now_ms);
            }
        }
    }

    fn schedule_check(&mut self, tracked: TrackedWindow, now_ms: u64) {
        if let Some(&last) = self.last_closed_ms.get(&tracked.exe_key)
            && now_ms.saturating_sub(last) < CLOSE_COOLDOWN_MS
        {
            return;
        }
        self.pending.insert(
            tracked.exe_key.clone(),
            PendingCheck {
                exe_key: tracked.exe_key,
                trigger_pid: tracked.pid,
                trigger_hwnd: tracked.hwnd,
                due_ms: now_ms.saturating_add(CLOSE_DEBOUNCE_MS),
            },
        );
    }

    /// Evaluates due pending checks. `has_visible_or_minimized_app_window(exe_key)` queries the OS
    /// whether the target app still has any visible or minimized top-level main window.
    pub fn poll_due_checks<F>(
        &mut self,
        now_ms: u64,
        mut has_visible_or_minimized_app_window: F,
    ) -> Vec<CloseAction>
    where
        F: FnMut(&str) -> bool,
    {
        let due_keys: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, check)| check.due_ms <= now_ms)
            .map(|(k, _)| k.clone())
            .collect();

        let mut actions = Vec::new();
        for key in due_keys {
            let Some(check) = self.pending.remove(&key) else {
                continue;
            };
            if self.minimized_exes.contains(&check.exe_key) {
                continue;
            }
            if has_visible_or_minimized_app_window(&check.exe_key) {
                continue;
            }
            self.last_closed_ms.insert(check.exe_key.clone(), now_ms);
            actions.push(CloseAction {
                exe_key: check.exe_key,
                trigger_pid: check.trigger_pid,
                trigger_hwnd: check.trigger_hwnd,
            });
        }
        actions
    }
}

/// Filters a process snapshot `(pid, exe_name)` for processes matching `target_exe_key`,
/// always excluding `self_pid` and system pseudo-PIDs (0, 4).
pub fn select_pids_to_terminate(
    all_processes: &[(u32, String)],
    target_exe_key: &str,
    self_pid: u32,
) -> Vec<u32> {
    let Some((_, target_norm)) = normalize_exe_entry(target_exe_key) else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    for (pid, exe_name) in all_processes {
        if *pid == 0 || *pid == 4 || *pid == self_pid {
            continue;
        }
        if let Some((_, norm)) = normalize_exe_entry(exe_name)
            && norm == target_norm
            && !pids.contains(pid)
        {
            pids.push(*pid);
        }
    }
    pids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_apps() -> AppList {
        AppList::parse("Viber.exe\nChatGPT.exe\nBionic.exe\n")
    }

    #[test]
    fn hides_tracked_main_window_triggers_close_after_debounce() {
        let apps = sample_apps();
        let mut state = WatcherState::new();
        state.seed_visible_window(100, 4242, "Viber.exe", &apps);
        assert_eq!(state.tracked_count(), 1);

        state.on_window_event(
            WindowEventKind::Hidden,
            100,
            4242,
            Some("Viber.exe"),
            false,
            false,
            1_000,
            &apps,
        );
        assert!(state.has_pending_checks());

        // Not due yet at 1100ms
        assert!(state.poll_due_checks(1_100, |_| false).is_empty());

        // Due at 1150ms and no visible window remains -> close!
        let actions = state.poll_due_checks(1_150, |_| false);
        assert_eq!(
            actions,
            vec![CloseAction {
                exe_key: "viber.exe".to_owned(),
                trigger_pid: 4242,
                trigger_hwnd: 100,
            }]
        );
        assert!(!state.has_pending_checks());
    }

    #[test]
    fn minimizing_window_does_not_trigger_close() {
        let apps = sample_apps();
        let mut state = WatcherState::new();
        state.seed_visible_window(200, 5000, "ChatGPT.exe", &apps);

        state.on_window_event(
            WindowEventKind::Minimized,
            200,
            5000,
            Some("ChatGPT.exe"),
            true,
            true,
            1_000,
            &apps,
        );
        state.on_window_event(
            WindowEventKind::Hidden,
            200,
            5000,
            Some("ChatGPT.exe"),
            false,
            true,
            1_010,
            &apps,
        );
        assert!(!state.has_pending_checks());
        assert!(state.poll_due_checks(2_000, |_| false).is_empty());

        // Restoring the window clears minimized state and allows a later X-close to work.
        state.on_window_event(
            WindowEventKind::Shown,
            200,
            5000,
            Some("ChatGPT.exe"),
            true,
            false,
            3_000,
            &apps,
        );
        state.on_window_event(
            WindowEventKind::Destroyed,
            200,
            5000,
            None,
            false,
            false,
            3_500,
            &apps,
        );
        let actions = state.poll_due_checks(3_700, |_| false);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].exe_key, "chatgpt.exe");
    }

    #[test]
    fn second_window_remaining_visible_cancels_close() {
        let apps = sample_apps();
        let mut state = WatcherState::new();
        state.seed_visible_window(301, 6000, "Bionic.exe", &apps);
        state.seed_visible_window(302, 6000, "Bionic.exe", &apps);

        state.on_window_event(
            WindowEventKind::Destroyed,
            301,
            6000,
            Some("Bionic.exe"),
            false,
            false,
            1_000,
            &apps,
        );
        // App still has window 302 visible -> no close action.
        let actions = state.poll_due_checks(1_200, |exe| exe == "bionic.exe");
        assert!(actions.is_empty());
    }

    #[test]
    fn cooldown_prevents_duplicate_close_cascades() {
        let apps = sample_apps();
        let mut state = WatcherState::new();
        state.seed_visible_window(401, 7000, "Viber.exe", &apps);
        state.seed_visible_window(402, 7000, "Viber.exe", &apps);

        state.on_window_event(
            WindowEventKind::Hidden,
            401,
            7000,
            Some("Viber.exe"),
            false,
            false,
            1_000,
            &apps,
        );
        assert_eq!(state.poll_due_checks(1_200, |_| false).len(), 1);

        // Second window destroyed 100ms later is inside cooldown window -> ignored.
        state.on_window_event(
            WindowEventKind::Destroyed,
            402,
            7000,
            Some("Viber.exe"),
            false,
            false,
            1_300,
            &apps,
        );
        assert!(!state.has_pending_checks());
    }

    #[test]
    fn ignores_unconfigured_apps_and_prunes_on_config_reload() {
        let apps = sample_apps();
        let mut state = WatcherState::new();
        state.seed_visible_window(500, 8000, "notepad.exe", &apps);
        state.on_window_event(
            WindowEventKind::Shown,
            501,
            8001,
            Some("notepad.exe"),
            true,
            false,
            1_000,
            &apps,
        );
        assert_eq!(state.tracked_count(), 0);

        state.seed_visible_window(502, 8002, "Viber.exe", &apps);
        assert_eq!(state.tracked_count(), 1);
        let smaller = AppList::parse("ChatGPT.exe\n");
        state.prune_unconfigured(&smaller);
        assert_eq!(state.tracked_count(), 0);
    }

    #[test]
    fn selects_same_exe_pids_and_never_includes_self_or_system() {
        let snapshot = vec![
            (0, "System Idle Process".to_owned()),
            (4, "System".to_owned()),
            (100, "real-close.exe".to_owned()),
            (201, "ChatGPT.exe".to_owned()),
            (202, "chatgpt.exe".to_owned()),
            (202, "chatgpt.exe".to_owned()),
            (300, "explorer.exe".to_owned()),
        ];

        assert_eq!(
            select_pids_to_terminate(&snapshot, "chatgpt.exe", 100),
            vec![201, 202]
        );
        assert!(select_pids_to_terminate(&snapshot, "real-close.exe", 100).is_empty());
        assert!(select_pids_to_terminate(&snapshot, "", 100).is_empty());
    }

    #[test]
    fn handles_untracked_and_malformed_window_events_safely() {
        let apps = sample_apps();
        let mut state = WatcherState::new();

        // Empty exe name is ignored everywhere.
        state.seed_visible_window(1, 10, "", &apps);
        state.on_window_event(WindowEventKind::Shown, 2, 10, None, true, false, 100, &apps);
        state.on_window_event(
            WindowEventKind::Shown,
            2,
            10,
            Some(""),
            true,
            false,
            100,
            &apps,
        );
        state.on_window_event(
            WindowEventKind::Shown,
            2,
            10,
            Some("Viber.exe"),
            false,
            false,
            100,
            &apps,
        );
        // Untracked hide/destroy do not schedule checks.
        state.on_window_event(
            WindowEventKind::Hidden,
            999,
            10,
            Some("Viber.exe"),
            false,
            false,
            100,
            &apps,
        );
        state.on_window_event(
            WindowEventKind::Destroyed,
            999,
            10,
            None,
            false,
            false,
            100,
            &apps,
        );
        assert_eq!(state.tracked_count(), 0);
        assert!(!state.has_pending_checks());

        // Minimizing an untracked window of a configured app marks it minimized.
        state.on_window_event(
            WindowEventKind::Minimized,
            777,
            20,
            Some("Viber.exe"),
            true,
            true,
            200,
            &apps,
        );
        // Destroying a tracked window while app is minimized or unconfigured does not close.
        state.seed_visible_window(778, 20, "Viber.exe", &apps);
        state.on_window_event(
            WindowEventKind::Minimized,
            778,
            20,
            Some("Viber.exe"),
            true,
            true,
            210,
            &apps,
        );
        state.on_window_event(
            WindowEventKind::Destroyed,
            778,
            20,
            None,
            false,
            false,
            220,
            &apps,
        );
        assert!(!state.has_pending_checks());

        // Hidden/destroyed after app is removed from config does not schedule close.
        state.seed_visible_window(779, 21, "Bionic.exe", &apps);
        state.seed_visible_window(780, 21, "Bionic.exe", &apps);
        let empty = AppList::parse("");
        state.on_window_event(
            WindowEventKind::Hidden,
            779,
            21,
            Some("Bionic.exe"),
            false,
            false,
            300,
            &empty,
        );
        state.on_window_event(
            WindowEventKind::Destroyed,
            780,
            21,
            Some("Bionic.exe"),
            false,
            false,
            310,
            &empty,
        );
        assert!(!state.has_pending_checks());
    }
}
