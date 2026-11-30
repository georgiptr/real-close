use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::{
    CloseHandle, FALSE, GetLastError, HANDLE, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
    GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetMessageW, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE, IsIconic, IsWindowVisible, KillTimer,
    MSG, OBJID_WINDOW, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW, SetTimer,
    TranslateMessage, UnregisterClassW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE,
    WM_DESTROY, WM_QUIT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_EX_TOOLWINDOW, WS_SYSMENU,
    WS_THICKFRAME,
};

use crate::cli::RunMode;
use crate::config::{AppList, normalize_exe_entry};
use crate::logging::Logger;
use crate::paths::AppPaths;
use crate::watcher_policy::{
    CloseAction, GRACEFUL_EXIT_TIMEOUT_MS, WatcherState, WindowEventKind, select_pids_to_terminate,
};
use crate::win_instance::{to_wide_null, watcher_window_class};

const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x0016;
const EVENT_OBJECT_DESTROY: u32 = 0x8001;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_HIDE: u32 = 0x8003;

const TIMER_POLL_PENDING: usize = 1;
const TIMER_RELOAD_CONFIG: usize = 2;
const TIMER_SMOKE_EXIT: usize = 3;

const POLL_PENDING_INTERVAL_MS: u32 = 50;
const RELOAD_CONFIG_INTERVAL_MS: u32 = 2_000;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned Win32 kernel handle.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct WinEventHookGuard(HWINEVENTHOOK);

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `SetWinEventHook` on this thread.
            unsafe {
                UnhookWinEvent(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct WatcherRuntime {
    mode: RunMode,
    config_path: PathBuf,
    last_config_mtime: Option<SystemTime>,
    apps: AppList,
    state: WatcherState,
    started_at: Instant,
    logger: Logger,
    pending_timer_active: bool,
    hwnd: HWND,
}

impl WatcherRuntime {
    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    fn sync_pending_timer(&mut self) {
        let should_run = self.state.has_pending_checks();
        if should_run && !self.pending_timer_active {
            // SAFETY: `self.hwnd` is our thread's message-only window.
            unsafe {
                SetTimer(
                    self.hwnd,
                    TIMER_POLL_PENDING,
                    POLL_PENDING_INTERVAL_MS,
                    None,
                );
            }
            self.pending_timer_active = true;
        } else if !should_run && self.pending_timer_active {
            // SAFETY: `self.hwnd` is our thread's message-only window.
            unsafe {
                KillTimer(self.hwnd, TIMER_POLL_PENDING);
            }
            self.pending_timer_active = false;
        }
    }

    fn reload_config_if_changed(&mut self) {
        let mtime = fs::metadata(&self.config_path)
            .and_then(|m| m.modified())
            .ok();
        if mtime == self.last_config_mtime {
            return;
        }
        self.last_config_mtime = mtime;
        match AppList::load_from_file(&self.config_path) {
            Ok(new_apps) => {
                if new_apps != self.apps {
                    self.logger.info(&format!(
                        "Reloaded apps.txt: {} app(s) configured ({})",
                        new_apps.len(),
                        new_apps.entries().join(", ")
                    ));
                    self.apps = new_apps;
                    self.state.prune_unconfigured(&self.apps);
                    seed_existing_windows(&mut self.state, &self.apps);
                    self.sync_pending_timer();
                }
            }
            Err(err) => {
                self.logger
                    .warn(&format!("Could not reload config file: {err}"));
            }
        }
    }
}

thread_local! {
    static RUNTIME: RefCell<Option<WatcherRuntime>> = const { RefCell::new(None) };
}

pub fn run_watcher(
    mode: RunMode,
    paths: &AppPaths,
    logger: &Logger,
    smoke_ms: Option<u64>,
) -> Result<(), String> {
    if let Err(err) = paths.ensure_default_config() {
        logger.warn(&format!("Could not ensure starter apps.txt: {err}"));
    }

    let apps = AppList::load_from_file(&paths.config_file).unwrap_or_default();
    let mtime = fs::metadata(&paths.config_file)
        .and_then(|m| m.modified())
        .ok();

    logger.info(&format!(
        "Watcher starting ({:?} mode), {} app(s) configured from '{}'",
        mode,
        apps.len(),
        paths.config_file.display()
    ));

    let class_name = watcher_window_class(mode);
    let class_w = to_wide_null(class_name);
    // SAFETY: null retrieves the current executable module handle.
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(watcher_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    // SAFETY: `wc` has valid pointers and callback.
    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "RegisterClassW failed for watcher window (Win32 error {code})"
        ));
    }

    // SAFETY: creates a hidden message-only window (`HWND_MESSAGE`) with no taskbar button.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            class_w.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        let code = unsafe { GetLastError() };
        unsafe {
            UnregisterClassW(class_w.as_ptr(), hinstance);
        }
        return Err(format!(
            "CreateWindowExW failed for watcher window (Win32 error {code})"
        ));
    }

    let mut state = WatcherState::new();
    seed_existing_windows(&mut state, &apps);

    RUNTIME.with(|slot| {
        *slot.borrow_mut() = Some(WatcherRuntime {
            mode,
            config_path: paths.config_file.clone(),
            last_config_mtime: mtime,
            apps,
            state,
            started_at: Instant::now(),
            logger: logger.clone(),
            pending_timer_active: false,
            hwnd,
        });
    });

    // Install two WinEvent hooks: minimize start + object show/hide/destroy.
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    // SAFETY: out-of-context hooks invoke `win_event_proc` on this thread's message loop.
    let hook_min = WinEventHookGuard(unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZESTART,
            ptr::null_mut(),
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    });
    let hook_obj = WinEventHookGuard(unsafe {
        SetWinEventHook(
            EVENT_OBJECT_DESTROY,
            EVENT_OBJECT_HIDE,
            ptr::null_mut(),
            Some(win_event_proc),
            0,
            0,
            flags,
        )
    });

    if hook_min.0.is_null() || hook_obj.0.is_null() {
        let code = unsafe { GetLastError() };
        RUNTIME.with(|slot| {
            *slot.borrow_mut() = None;
        });
        unsafe {
            DestroyWindow(hwnd);
            UnregisterClassW(class_w.as_ptr(), hinstance);
        }
        return Err(format!("SetWinEventHook failed (Win32 error {code})"));
    }

    // SAFETY: timers bound to our message-only window.
    unsafe {
        SetTimer(hwnd, TIMER_RELOAD_CONFIG, RELOAD_CONFIG_INTERVAL_MS, None);
        if let Some(ms) = smoke_ms {
            SetTimer(hwnd, TIMER_SMOKE_EXIT, ms as u32, None);
        }
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: standard Win32 message loop.
        let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    drop(hook_obj);
    drop(hook_min);
    RUNTIME.with(|slot| {
        *slot.borrow_mut() = None;
    });
    unsafe {
        UnregisterClassW(class_w.as_ptr(), hinstance);
    }
    logger.info("Watcher stopped cleanly.");
    Ok(())
}

unsafe extern "system" fn watcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            match wparam {
                TIMER_POLL_PENDING => handle_poll_pending(),
                TIMER_RELOAD_CONFIG => {
                    RUNTIME.with(|slot| {
                        if let Some(rt) = slot.borrow_mut().as_mut() {
                            rt.reload_config_if_changed();
                        }
                    });
                }
                TIMER_SMOKE_EXIT => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 || hwnd.is_null() {
        return;
    }

    let kind = match event {
        EVENT_OBJECT_SHOW => WindowEventKind::Shown,
        EVENT_OBJECT_HIDE => WindowEventKind::Hidden,
        EVENT_OBJECT_DESTROY => WindowEventKind::Destroyed,
        EVENT_SYSTEM_MINIMIZESTART => WindowEventKind::Minimized,
        _ => return,
    };

    let pid = window_pid(hwnd);
    let exe_name = if pid != 0 {
        process_exe_name(pid)
    } else {
        None
    };
    let is_minimized = unsafe { IsIconic(hwnd) != FALSE };
    let is_visible_app = kind == WindowEventKind::Shown && is_visible_main_app_window(hwnd);

    RUNTIME.with(|slot| {
        if let Some(rt) = slot.borrow_mut().as_mut() {
            let now_ms = rt.now_ms();
            rt.state.on_window_event(
                kind,
                hwnd as usize,
                pid,
                exe_name.as_deref(),
                is_visible_app,
                is_minimized,
                now_ms,
                &rt.apps,
            );
            rt.sync_pending_timer();
        }
    });
}

fn handle_poll_pending() {
    let actions_and_ctx = RUNTIME.with(|slot| {
        let mut guard = slot.borrow_mut();
        let rt = guard.as_mut()?;
        let now_ms = rt.now_ms();
        let actions = rt
            .state
            .poll_due_checks(now_ms, app_has_visible_or_minimized_window);
        rt.sync_pending_timer();
        Some((rt.mode, rt.logger.clone(), actions))
    });

    if let Some((mode, logger, actions)) = actions_and_ctx {
        for action in actions {
            execute_close_action(mode, action, logger.clone());
        }
    }
}

fn execute_close_action(mode: RunMode, action: CloseAction, logger: Logger) {
    if mode == RunMode::Development {
        logger.info(&format!(
            "[DRY-RUN] Would close '{}' (trigger pid={}, hwnd=0x{:x})",
            action.exe_key, action.trigger_pid, action.trigger_hwnd
        ));
        return;
    }

    // Run the graceful-wait + terminate fallback on a short-lived worker thread
    // so the WinEvent message loop never blocks.
    thread::spawn(move || {
        close_app_processes(&action, &logger);
    });
}

fn close_app_processes(action: &CloseAction, logger: &Logger) {
    let self_pid = unsafe { GetCurrentProcessId() };
    let all = snapshot_current_session_processes(self_pid);
    let target_pids = select_pids_to_terminate(&all, &action.exe_key, self_pid);
    if target_pids.is_empty() {
        logger.info(&format!(
            "'{}' already exited before RealClose acted.",
            action.exe_key
        ));
        return;
    }

    logger.info(&format!(
        "Closing '{}' (pids: {:?}): posting WM_QUIT...",
        action.exe_key, target_pids
    ));

    // Step 1: Post WM_QUIT to trigger window's thread and any GUI threads of target PIDs.
    let mut posted_threads = HashSet::new();
    let trigger_hwnd = action.trigger_hwnd as HWND;
    if !trigger_hwnd.is_null() {
        let tid = unsafe { GetWindowThreadProcessId(trigger_hwnd, ptr::null_mut()) };
        if tid != 0 && posted_threads.insert(tid) {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        unsafe {
            PostMessageW(trigger_hwnd, WM_QUIT, 0, 0);
        }
    }

    let pid_set: HashSet<u32> = target_pids.iter().copied().collect();
    for (hwnd, tid) in collect_windows_for_pids(&pid_set) {
        if tid != 0 && posted_threads.insert(tid) {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        unsafe {
            PostMessageW(hwnd, WM_QUIT, 0, 0);
        }
    }

    // Step 2: Wait up to GRACEFUL_EXIT_TIMEOUT_MS for matching processes to exit cleanly.
    let deadline = Instant::now() + Duration::from_millis(GRACEFUL_EXIT_TIMEOUT_MS);
    while Instant::now() < deadline {
        if !target_pids.iter().any(|&pid| is_process_alive(pid)) {
            logger.info(&format!(
                "'{}' exited cleanly after WM_QUIT.",
                action.exe_key
            ));
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }

    // Step 3: Fallback to TerminateProcess for any still-running processes of this EXE.
    let remaining_snapshot = snapshot_current_session_processes(self_pid);
    let remaining_pids = select_pids_to_terminate(&remaining_snapshot, &action.exe_key, self_pid);
    if remaining_pids.is_empty() {
        logger.info(&format!("'{}' exited during grace period.", action.exe_key));
        return;
    }

    let mut terminated = 0usize;
    let mut failed = 0usize;
    for pid in &remaining_pids {
        // SAFETY: opening target process strictly for termination.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, FALSE, *pid) };
        if handle.is_null() {
            failed += 1;
            continue;
        }
        let owned = OwnedHandle(handle);
        let ok = unsafe { TerminateProcess(owned.0, 0) != FALSE };
        if ok {
            terminated += 1;
        } else {
            failed += 1;
        }
    }

    if failed == 0 {
        logger.info(&format!(
            "Terminated {terminated} remaining process(es) for '{}'.",
            action.exe_key
        ));
    } else {
        logger.warn(&format!(
            "Terminated {terminated} process(es) for '{}', {failed} failed (may be elevated/protected).",
            action.exe_key
        ));
    }
}

fn is_process_alive(pid: u32) -> bool {
    // SAFETY: opens process with SYNCHRONIZE only to test exit status with 0ms wait.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, FALSE, pid) };
    if handle.is_null() {
        return false;
    }
    let owned = OwnedHandle(handle);
    // WAIT_TIMEOUT (258) means still alive.
    let wait = unsafe { WaitForSingleObject(owned.0, 0) };
    wait == 258
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    // SAFETY: `GetWindowThreadProcessId` handles any HWND safely.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

fn is_visible_main_app_window(hwnd: HWND) -> bool {
    unsafe {
        if IsWindowVisible(hwnd) == FALSE || IsIconic(hwnd) != FALSE {
            return false;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW) != 0 {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let has_frame_or_menu = (style & (WS_CAPTION | WS_SYSMENU | WS_THICKFRAME)) != 0;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == FALSE {
            return false;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        has_frame_or_menu && width > 50 && height > 50
    }
}

fn seed_existing_windows(state: &mut WatcherState, apps: &AppList) {
    struct SeedCtx<'a> {
        state: &'a mut WatcherState,
        apps: &'a AppList,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        if is_visible_main_app_window(hwnd) {
            let pid = window_pid(hwnd);
            if let Some(exe) = process_exe_name(pid) {
                let ctx = unsafe { &mut *(lparam as *mut SeedCtx<'_>) };
                ctx.state
                    .seed_visible_window(hwnd as usize, pid, &exe, ctx.apps);
            }
        }
        TRUE
    }

    let mut ctx = SeedCtx { state, apps };
    // SAFETY: `ctx` lives for the duration of synchronous `EnumWindows`.
    unsafe {
        EnumWindows(Some(enum_cb), (&raw mut ctx) as LPARAM);
    }
}

fn app_has_visible_or_minimized_window(target_exe_key: &str) -> bool {
    struct CheckCtx<'a> {
        target_exe_key: &'a str,
        found: bool,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        let is_candidate = unsafe {
            if IsWindowVisible(hwnd) == FALSE
                || GetAncestor(hwnd, GA_ROOT) != hwnd
                || !GetWindow(hwnd, GW_OWNER).is_null()
            {
                false
            } else {
                let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                if (ex_style & WS_EX_TOOLWINDOW) != 0 {
                    false
                } else if IsIconic(hwnd) != FALSE {
                    true
                } else {
                    is_visible_main_app_window(hwnd)
                }
            }
        };

        if is_candidate {
            let pid = window_pid(hwnd);
            if let Some(exe) = process_exe_name(pid)
                && let Some((_, norm)) = normalize_exe_entry(&exe)
            {
                let ctx = unsafe { &mut *(lparam as *mut CheckCtx<'_>) };
                if norm == ctx.target_exe_key {
                    ctx.found = true;
                    return FALSE;
                }
            }
        }
        TRUE
    }

    let mut ctx = CheckCtx {
        target_exe_key,
        found: false,
    };
    unsafe {
        EnumWindows(Some(enum_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.found
}

fn collect_windows_for_pids(pids: &HashSet<u32>) -> Vec<(HWND, u32)> {
    struct CollectCtx<'a> {
        pids: &'a HashSet<u32>,
        out: Vec<(HWND, u32)>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        let mut pid: u32 = 0;
        let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let ctx = unsafe { &mut *(lparam as *mut CollectCtx<'_>) };
        if ctx.pids.contains(&pid) {
            ctx.out.push((hwnd, tid));
        }
        TRUE
    }

    let mut ctx = CollectCtx {
        pids,
        out: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), (&raw mut ctx) as LPARAM);
    }
    ctx.out
}

fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `PROCESS_QUERY_LIMITED_INFORMATION` is read-only metadata access.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
    if handle.is_null() {
        return None;
    }
    let owned = OwnedHandle(handle);
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(owned.0, 0, buf.as_mut_ptr(), &mut len) };
    if ok == FALSE || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let name = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_owned();
    Some(name)
}

fn snapshot_current_session_processes(self_pid: u32) -> Vec<(u32, String)> {
    let mut my_session: u32 = 0;
    let has_session = unsafe { ProcessIdToSessionId(self_pid, &mut my_session) != FALSE };

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == (-1isize as *mut c_void) {
        return Vec::new();
    }
    let owned = OwnedHandle(snap);

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut out = Vec::new();
    let mut has_row = unsafe { Process32FirstW(owned.0, &mut entry) != FALSE };
    while has_row {
        let pid = entry.th32ProcessID;
        let same_session = if has_session {
            let mut proc_session: u32 = 0;
            let ok = unsafe { ProcessIdToSessionId(pid, &mut proc_session) != FALSE };
            ok && proc_session == my_session
        } else {
            true
        };

        if same_session {
            let nul_pos = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..nul_pos]);
            out.push((pid, name));
        }

        has_row = unsafe { Process32NextW(owned.0, &mut entry) != FALSE };
    }
    out
}
