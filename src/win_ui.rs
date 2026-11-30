use std::cell::RefCell;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FALSE, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET,
    DEFAULT_PITCH, DeleteObject, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT, OUT_DEFAULT_PRECIS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetMessageW, GetSystemMetrics, GetWindowRect, IDC_ARROW, LoadCursorW,
    LoadIconW, MSG, PostQuitMessage, RegisterClassW, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SW_SHOW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, UnregisterClassW, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WM_TIMER,
    WNDCLASSW, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::cli::RunMode;
use crate::config::AppList;
use crate::logging::Logger;
use crate::paths::AppPaths;
use crate::startup_policy::StartupAccess;
use crate::version::window_title;
use crate::win_instance::{
    control_window_class, is_watcher_running, stop_running_watcher, to_wide_null,
};
use crate::win_startup::{install_startup, query_startup_state, uninstall_startup};

const ID_BTN_INSTALL: usize = 101;
const ID_BTN_UNINSTALL: usize = 102;
const ID_BTN_OPEN_CONFIG: usize = 103;
const ID_BTN_OPEN_LOG: usize = 104;

const TIMER_REFRESH: usize = 1;
const TIMER_SMOKE_CLOSE: usize = 2;

struct OwnedFont(HFONT);

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned GDI font created by `CreateFontW`.
            unsafe {
                DeleteObject(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct ControlUiState {
    mode: RunMode,
    exe_path: PathBuf,
    paths: AppPaths,
    logger: Logger,
    startup_access: Option<StartupAccess>,
    lbl_watcher: HWND,
    lbl_startup: HWND,
    lbl_config: HWND,
    lbl_feedback: HWND,
    btn_install: HWND,
    btn_uninstall: HWND,
    _font_regular: OwnedFont,
    _font_bold: OwnedFont,
}

thread_local! {
    static UI_STATE: RefCell<Option<ControlUiState>> = const { RefCell::new(None) };
}

fn scale_px(logical: i32, dpi: u32) -> i32 {
    (logical * dpi as i32 + 48) / 96
}

fn create_ui_font(dpi: u32, bold: bool) -> OwnedFont {
    let height = -scale_px(12, dpi);
    let weight = if bold { FW_SEMIBOLD } else { FW_NORMAL } as i32;
    let face = to_wide_null("Segoe UI");
    // SAFETY: `face` is NUL-terminated.
    let font = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    };
    OwnedFont(font)
}

fn set_control_font(hwnd: HWND, font: HFONT) {
    if !hwnd.is_null() && !font.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
        }
    }
}

fn set_text(hwnd: HWND, text: &str) {
    if !hwnd.is_null() {
        let wide = to_wide_null(text);
        unsafe {
            SetWindowTextW(hwnd, wide.as_ptr());
        }
    }
}

/// Single show/activate helper (`QUIET_UI_TESTS`): normal launches show & activate normally;
/// quiet smoke runs move the window beyond the virtual screen and never steal focus.
fn show_control_window(hwnd: HWND, quiet: bool) {
    unsafe {
        if quiet {
            let right_edge =
                GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 100;
            SetWindowPos(
                hwnd,
                ptr::null_mut(),
                right_edge,
                100,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn run_control_window(
    mode: RunMode,
    exe_path: &Path,
    paths: &AppPaths,
    logger: &Logger,
    smoke_ms: Option<u64>,
) -> Result<(), String> {
    if let Err(err) = paths.ensure_default_config() {
        logger.warn(&format!("Could not ensure starter apps.txt: {err}"));
    }

    let class_name = control_window_class(mode);
    let class_w = to_wide_null(class_name);
    let title = window_title(mode);
    let title_w = to_wide_null(&title);
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(control_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: unsafe { LoadIconW(hinstance, ptr::without_provenance(1)) },
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_BTNFACE + 1) as _,
        lpszMenuName: ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "RegisterClassW failed for control window (Win32 error {code})"
        ));
    }

    let quiet = smoke_ms.is_some();
    let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let init_x = if quiet {
        unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 100 }
    } else {
        CW_USEDEFAULT
    };
    let init_y = if quiet { 100 } else { CW_USEDEFAULT };

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            title_w.as_ptr(),
            style,
            init_x,
            init_y,
            440,
            250,
            ptr::null_mut(),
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
            "CreateWindowExW failed for control window (Win32 error {code})"
        ));
    }

    let dpi = unsafe {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };
    let win_w = scale_px(440, dpi);
    let win_h = scale_px(250, dpi);
    unsafe {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetWindowRect(hwnd, &mut rect);
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            rect.left,
            rect.top,
            win_w,
            win_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    let font_regular = create_ui_font(dpi, false);
    let font_bold = create_ui_font(dpi, true);

    let static_cls = to_wide_null("STATIC");
    let button_cls = to_wide_null("BUTTON");
    let margin = scale_px(16, dpi);
    let full_w = scale_px(392, dpi);

    let mk_static = |y: i32, h: i32, text: &str, font: HFONT| -> HWND {
        let text_w = to_wide_null(text);
        let child = unsafe {
            CreateWindowExW(
                0,
                static_cls.as_ptr(),
                text_w.as_ptr(),
                WS_CHILD | WS_VISIBLE,
                margin,
                scale_px(y, dpi),
                full_w,
                scale_px(h, dpi),
                hwnd,
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        set_control_font(child, font);
        child
    };

    let mk_button =
        |x: i32, y: i32, w: i32, h: i32, id: usize, text: &str, primary: bool| -> HWND {
            let text_w = to_wide_null(text);
            let btn_style = WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | if primary {
                    BS_DEFPUSHBUTTON as u32
                } else {
                    BS_PUSHBUTTON as u32
                };
            let child = unsafe {
                CreateWindowExW(
                    0,
                    button_cls.as_ptr(),
                    text_w.as_ptr(),
                    btn_style,
                    scale_px(x, dpi),
                    scale_px(y, dpi),
                    scale_px(w, dpi),
                    scale_px(h, dpi),
                    hwnd,
                    id as _,
                    hinstance,
                    ptr::null(),
                )
            };
            set_control_font(child, font_regular.0);
            child
        };

    let _lbl_header = mk_static(12, 22, &title, font_bold.0);
    let lbl_watcher = mk_static(38, 20, "Watcher: checking...", font_regular.0);
    let lbl_startup = mk_static(60, 20, "Startup: checking...", font_regular.0);
    let lbl_config = mk_static(82, 20, "Config: apps.txt", font_regular.0);

    let btn_install = mk_button(16, 114, 188, 32, ID_BTN_INSTALL, "Install", true);
    let btn_uninstall = mk_button(220, 114, 188, 32, ID_BTN_UNINSTALL, "Uninstall", false);
    let _btn_config = mk_button(16, 154, 188, 28, ID_BTN_OPEN_CONFIG, "Open apps.txt", false);
    let _btn_log = mk_button(220, 154, 188, 28, ID_BTN_OPEN_LOG, "View Log", false);

    let initial_feedback = if mode == RunMode::Development {
        "Development mode: Install/Uninstall disabled; watcher uses dry-run."
    } else {
        "Edit apps.txt to list EXEs to close when you click X."
    };
    let lbl_feedback = mk_static(190, 22, initial_feedback, font_regular.0);

    let startup_access = StartupAccess::for_mode(mode);
    if startup_access.is_none() {
        unsafe {
            EnableWindow(btn_install, FALSE);
            EnableWindow(btn_uninstall, FALSE);
        }
    }

    UI_STATE.with(|slot| {
        *slot.borrow_mut() = Some(ControlUiState {
            mode,
            exe_path: exe_path.to_path_buf(),
            paths: paths.clone(),
            logger: logger.clone(),
            startup_access,
            lbl_watcher,
            lbl_startup,
            lbl_config,
            lbl_feedback,
            btn_install,
            btn_uninstall,
            _font_regular: font_regular,
            _font_bold: font_bold,
        });
    });

    refresh_ui_status();
    show_control_window(hwnd, quiet);

    unsafe {
        SetTimer(hwnd, TIMER_REFRESH, 1_000, None);
        if let Some(ms) = smoke_ms {
            SetTimer(hwnd, TIMER_SMOKE_CLOSE, ms as u32, None);
        }
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    UI_STATE.with(|slot| {
        *slot.borrow_mut() = None;
    });
    unsafe {
        UnregisterClassW(class_w.as_ptr(), hinstance);
    }
    Ok(())
}

unsafe extern "system" fn control_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let cmd_id = wparam & 0xFFFF;
            match cmd_id {
                ID_BTN_INSTALL => handle_install_click(),
                ID_BTN_UNINSTALL => handle_uninstall_click(),
                ID_BTN_OPEN_CONFIG => handle_open_config_click(),
                ID_BTN_OPEN_LOG => handle_open_log_click(),
                _ => {}
            }
            0
        }
        WM_TIMER => {
            match wparam {
                TIMER_REFRESH => refresh_ui_status(),
                TIMER_SMOKE_CLOSE => unsafe {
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

fn refresh_ui_status() {
    UI_STATE.with(|slot| {
        let guard = slot.borrow();
        let Some(ui) = guard.as_ref() else {
            return;
        };

        let running = is_watcher_running(ui.mode);
        set_text(
            ui.lbl_watcher,
            if running {
                "Watcher: Running"
            } else {
                "Watcher: Stopped"
            },
        );

        let startup_text = match &ui.startup_access {
            None => "Startup: Disabled in development mode".to_owned(),
            Some(access) => match query_startup_state(access, &ui.exe_path) {
                Ok(state) => format!("Startup: {}", state.label()),
                Err(err) => format!("Startup: Error ({err})"),
            },
        };
        set_text(ui.lbl_startup, &startup_text);

        let config_text = match AppList::load_from_file(&ui.paths.config_file) {
            Ok(list) => format!("Config: apps.txt ({} app(s) configured)", list.len()),
            Err(_) => "Config: apps.txt (not readable)".to_owned(),
        };
        set_text(ui.lbl_config, &config_text);

        if ui.startup_access.is_none() {
            unsafe {
                EnableWindow(ui.btn_install, FALSE);
                EnableWindow(ui.btn_uninstall, FALSE);
            }
        }
    });
}

fn handle_install_click() {
    let feedback = UI_STATE.with(|slot| {
        let guard = slot.borrow();
        let ui = guard.as_ref()?;
        let access = ui.startup_access.as_ref()?;

        if let Err(err) = install_startup(access, &ui.exe_path, &ui.logger) {
            ui.logger.error(&format!("Install failed: {err}"));
            return Some(format!("Install failed: {err}"));
        }

        if !is_watcher_running(ui.mode) {
            match Command::new(&ui.exe_path).arg("--watch").spawn() {
                Ok(_) => {
                    let deadline = Instant::now() + Duration::from_millis(1_500);
                    while Instant::now() < deadline && !is_watcher_running(ui.mode) {
                        thread::sleep(Duration::from_millis(50));
                    }
                    ui.logger.info("Started background watcher from Install.");
                }
                Err(err) => {
                    ui.logger.error(&format!(
                        "Startup registered, but failed to start watcher: {err}"
                    ));
                    return Some(format!(
                        "Startup registered, but failed to start watcher: {err}"
                    ));
                }
            }
        }

        Some("Installed and background watcher is running.".to_owned())
    });

    if let Some(msg) = feedback {
        UI_STATE.with(|slot| {
            if let Some(ui) = slot.borrow().as_ref() {
                set_text(ui.lbl_feedback, &msg);
            }
        });
    }
    refresh_ui_status();
}

fn handle_uninstall_click() {
    let feedback = UI_STATE.with(|slot| {
        let guard = slot.borrow();
        let ui = guard.as_ref()?;
        let access = ui.startup_access.as_ref()?;

        let stopped = stop_running_watcher(ui.mode, 3_000);
        match uninstall_startup(access, &ui.exe_path, &ui.logger) {
            Ok(_) if stopped => Some("Uninstalled and stopped background watcher.".to_owned()),
            Ok(_) => Some("Startup removed, but watcher took too long to stop.".to_owned()),
            Err(err) => {
                ui.logger.error(&format!("Uninstall failed: {err}"));
                Some(format!("Uninstall failed: {err}"))
            }
        }
    });

    if let Some(msg) = feedback {
        UI_STATE.with(|slot| {
            if let Some(ui) = slot.borrow().as_ref() {
                set_text(ui.lbl_feedback, &msg);
            }
        });
    }
    refresh_ui_status();
}

fn handle_open_config_click() {
    let path = UI_STATE.with(|slot| {
        let guard = slot.borrow();
        let ui = guard.as_ref()?;
        let _ = ui.paths.ensure_default_config();
        Some(ui.paths.config_file.clone())
    });
    if let Some(p) = path {
        shell_open_file(&p);
    }
}

fn handle_open_log_click() {
    let path = UI_STATE.with(|slot| {
        let guard = slot.borrow();
        let ui = guard.as_ref()?;
        let _ = ui.paths.ensure_data_dir();
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&ui.paths.log_file);
        Some(ui.paths.log_file.clone())
    });
    if let Some(p) = path {
        shell_open_file(&p);
    }
}

fn shell_open_file(path: &Path) {
    let op = to_wide_null("open");
    let file = to_wide_null(&path.to_string_lossy());
    // SAFETY: `op` and `file` are NUL-terminated UTF-16 strings.
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::System::StationsAndDesktops::{
        CreateDesktopW, GetThreadDesktop, HDESK, SetThreadDesktop,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowTextW, PostMessageW};

    const DESKTOP_ALL_ACCESS: u32 = 0x000F_01FF;

    struct DesktopHandle(HDESK);
    unsafe impl Send for DesktopHandle {}
    unsafe impl Sync for DesktopHandle {}

    fn hidden_desktop() {
        static DESKTOP: OnceLock<DesktopHandle> = OnceLock::new();
        let target = DESKTOP
            .get_or_init(|| {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos();
                let name =
                    to_wide_null(&format!("RealCloseTestDesk-{}-{nanos}", std::process::id()));
                let hdesk = unsafe {
                    CreateDesktopW(
                        name.as_ptr(),
                        ptr::null(),
                        ptr::null(),
                        0,
                        DESKTOP_ALL_ACCESS,
                        ptr::null(),
                    )
                };
                assert!(
                    !hdesk.is_null(),
                    "CreateDesktopW failed (Win32 error {})",
                    unsafe { GetLastError() }
                );
                DesktopHandle(hdesk)
            })
            .0;

        let current = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        if current != target {
            let ok = unsafe { SetThreadDesktop(target) };
            assert_ne!(
                ok,
                FALSE,
                "SetThreadDesktop failed (must be called before thread creates windows; error {})",
                unsafe { GetLastError() }
            );
        }
    }

    #[test]
    fn quiet_ui_control_window_disables_install_in_development_mode() {
        hidden_desktop();

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("realclose-ui-test-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("create temp root");
        let exe = root.join("real-close.exe");
        let paths = AppPaths::from_exe_path(&exe, RunMode::Development).expect("dev paths");
        let logger = Logger::new(paths.log_file.clone());

        // Spawn a helper thread on the same hidden desktop to inspect the window and send WM_CLOSE.
        let handle = thread::spawn(|| {
            hidden_desktop();
            let class_w = to_wide_null(control_window_class(RunMode::Development));
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let hwnd = unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(
                        class_w.as_ptr(),
                        ptr::null(),
                    )
                };
                if !hwnd.is_null() {
                    let mut title_buf = [0u16; 128];
                    let len = unsafe {
                        GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32)
                    };
                    let title = String::from_utf16_lossy(&title_buf[..len as usize]);
                    assert_eq!(
                        title,
                        format!("RealClose {} [DEV]", env!("CARGO_PKG_VERSION"))
                    );

                    let btn_install = unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::GetDlgItem(
                            hwnd,
                            ID_BTN_INSTALL as i32,
                        )
                    };
                    let btn_uninstall = unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::GetDlgItem(
                            hwnd,
                            ID_BTN_UNINSTALL as i32,
                        )
                    };
                    assert_eq!(
                        unsafe { IsWindowEnabled(btn_install) },
                        FALSE,
                        "Install button must be disabled in development mode"
                    );
                    assert_eq!(
                        unsafe { IsWindowEnabled(btn_uninstall) },
                        FALSE,
                        "Uninstall button must be disabled in development mode"
                    );

                    unsafe {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    return true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        });

        run_control_window(RunMode::Development, &exe, &paths, &logger, None)
            .expect("control window run");
        assert!(
            handle.join().expect("helper thread"),
            "window was not found"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
