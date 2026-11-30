use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW, PROCESS_SYNCHRONIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, HWND_MESSAGE, PostMessageW, SW_RESTORE, SetForegroundWindow,
    ShowWindow, WM_CLOSE,
};

use crate::cli::RunMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceRole {
    ControlWindow,
    Watcher,
}

pub fn mutex_name(role: InstanceRole, mode: RunMode) -> &'static str {
    match (role, mode) {
        (InstanceRole::ControlWindow, RunMode::Normal) => r"Local\RealClose-Control-Normal",
        (InstanceRole::ControlWindow, RunMode::Development) => r"Local\RealClose-Control-Dev",
        (InstanceRole::Watcher, RunMode::Normal) => r"Local\RealClose-Watcher-Normal",
        (InstanceRole::Watcher, RunMode::Development) => r"Local\RealClose-Watcher-Dev",
    }
}

pub fn watcher_window_class(mode: RunMode) -> &'static str {
    match mode {
        RunMode::Normal => "RealCloseWatcherMsgNormal",
        RunMode::Development => "RealCloseWatcherMsgDev",
    }
}

pub fn control_window_class(mode: RunMode) -> &'static str {
    match mode {
        RunMode::Normal => "RealCloseControlWndNormal",
        RunMode::Development => "RealCloseControlWndDev",
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// RAII owner of a named Win32 mutex guarding a single process instance.
pub struct InstanceGuard {
    handle: HANDLE,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` is an owned mutex handle returned by `CreateMutexW`.
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

/// Acquires the single-instance mutex for `(role, mode)`.
/// Returns `Ok(Some(guard))` if this process is the sole owner, or `Ok(None)` if another
/// instance is already running.
pub fn acquire_instance(
    role: InstanceRole,
    mode: RunMode,
) -> Result<Option<InstanceGuard>, String> {
    acquire_named_mutex(mutex_name(role, mode))
}

fn acquire_named_mutex(name: &str) -> Result<Option<InstanceGuard>, String> {
    let wide = to_wide_null(name);
    // SAFETY: `wide` is NUL-terminated; null security attributes and bInitialOwner = 0 are valid.
    let handle = unsafe { CreateMutexW(ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "CreateMutexW failed for '{name}' (Win32 error {code})"
        ));
    }
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        // SAFETY: `handle` is valid and we are not taking ownership as the primary instance.
        unsafe {
            CloseHandle(handle);
        }
        return Ok(None);
    }
    Ok(Some(InstanceGuard { handle }))
}

pub fn is_watcher_running(mode: RunMode) -> bool {
    is_named_mutex_open(mutex_name(InstanceRole::Watcher, mode))
}

fn is_named_mutex_open(name: &str) -> bool {
    let wide = to_wide_null(name);
    // SAFETY: `wide` is NUL-terminated; returns null if mutex does not exist.
    let handle = unsafe { OpenMutexW(PROCESS_SYNCHRONIZE, 0, wide.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    // SAFETY: `handle` is valid and opened by `OpenMutexW`.
    unsafe {
        CloseHandle(handle);
    }
    true
}

pub fn focus_existing_control_window(mode: RunMode) -> bool {
    let class_w = to_wide_null(control_window_class(mode));
    // SAFETY: `class_w` is NUL-terminated.
    let hwnd = unsafe { FindWindowW(class_w.as_ptr(), ptr::null()) };
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: `hwnd` was returned by `FindWindowW`.
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
    }
    true
}

/// Sends `WM_CLOSE` to the running watcher's hidden message-only window and waits up to
/// `timeout_ms` for its mutex to disappear.
pub fn stop_running_watcher(mode: RunMode, timeout_ms: u64) -> bool {
    let class_w = to_wide_null(watcher_window_class(mode));
    // SAFETY: `HWND_MESSAGE` searches message-only windows; `class_w` is NUL-terminated.
    let hwnd =
        unsafe { FindWindowExW(HWND_MESSAGE, ptr::null_mut(), class_w.as_ptr(), ptr::null()) };
    if !hwnd.is_null() {
        // SAFETY: posting `WM_CLOSE` to an HWND is safe even if it closes concurrently.
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    } else if !is_watcher_running(mode) {
        return true;
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if !is_watcher_running(mode) {
            return true;
        }
        thread::sleep(Duration::from_millis(40));
    }
    !is_watcher_running(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn single_normal_instance_and_isolated_development_mutexes_are_distinct() {
        assert_ne!(
            mutex_name(InstanceRole::Watcher, RunMode::Normal),
            mutex_name(InstanceRole::Watcher, RunMode::Development)
        );
        assert_ne!(
            mutex_name(InstanceRole::ControlWindow, RunMode::Normal),
            mutex_name(InstanceRole::ControlWindow, RunMode::Development)
        );
        assert_ne!(
            watcher_window_class(RunMode::Normal),
            watcher_window_class(RunMode::Development)
        );
        assert_ne!(
            control_window_class(RunMode::Normal),
            control_window_class(RunMode::Development)
        );
    }

    #[test]
    fn duplicate_named_mutex_is_rejected_until_dropped() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let name = format!(r"Local\RealClose-TestMutex-{}-{nanos}", std::process::id());

        assert!(!is_named_mutex_open(&name));
        let first = acquire_named_mutex(&name)
            .expect("acquire first")
            .expect("first must succeed");
        assert!(is_named_mutex_open(&name));

        let second = acquire_named_mutex(&name).expect("acquire second");
        assert!(second.is_none(), "duplicate instance must be rejected");

        drop(first);
        assert!(!is_named_mutex_open(&name));
        let third = acquire_named_mutex(&name)
            .expect("acquire after drop")
            .expect("must succeed after drop");
        drop(third);
    }
}
