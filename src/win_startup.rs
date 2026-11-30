use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};

use crate::logging::Logger;
use crate::startup_policy::{
    RUN_KEY_PATH, STARTUP_APPROVED_KEY_PATH, StartupAccess, StartupState, build_watcher_command,
    commands_match, evaluate_startup_state,
};
use crate::version::STARTUP_VALUE_NAME;
use crate::win_instance::to_wide_null;

pub fn query_startup_state(
    _access: &StartupAccess,
    exe_path: &Path,
) -> Result<StartupState, String> {
    query_startup_state_in(
        HKEY_CURRENT_USER,
        RUN_KEY_PATH,
        STARTUP_APPROVED_KEY_PATH,
        STARTUP_VALUE_NAME,
        exe_path,
    )
}

pub fn install_startup(
    _access: &StartupAccess,
    exe_path: &Path,
    logger: &Logger,
) -> Result<StartupState, String> {
    install_startup_in(
        HKEY_CURRENT_USER,
        RUN_KEY_PATH,
        STARTUP_APPROVED_KEY_PATH,
        STARTUP_VALUE_NAME,
        exe_path,
        Some(logger),
    )
}

pub fn uninstall_startup(
    _access: &StartupAccess,
    exe_path: &Path,
    logger: &Logger,
) -> Result<StartupState, String> {
    uninstall_startup_in(
        HKEY_CURRENT_USER,
        RUN_KEY_PATH,
        STARTUP_APPROVED_KEY_PATH,
        STARTUP_VALUE_NAME,
        exe_path,
        Some(logger),
    )
}

fn query_startup_state_in(
    root: HKEY,
    run_key: &str,
    approved_key: &str,
    value_name: &str,
    exe_path: &Path,
) -> Result<StartupState, String> {
    let expected = build_watcher_command(exe_path)?;
    let run_value = read_reg_sz(root, run_key, value_name)?;
    let approved_bytes = read_reg_binary(root, approved_key, value_name)?;
    Ok(evaluate_startup_state(
        run_value.as_deref(),
        approved_bytes.as_deref(),
        &expected,
    ))
}

fn install_startup_in(
    root: HKEY,
    run_key: &str,
    approved_key: &str,
    value_name: &str,
    exe_path: &Path,
    logger: Option<&Logger>,
) -> Result<StartupState, String> {
    let command = build_watcher_command(exe_path)?;

    if let Ok(Some(existing)) = read_reg_sz(root, run_key, value_name)
        && !commands_match(&existing, &command)
        && let Some(log) = logger
    {
        log.info(&format!(
            "Replacing startup entry '{value_name}' from another copy: {existing}"
        ));
    }

    write_reg_sz(root, run_key, value_name, &command)?;
    delete_reg_value_if_present(root, approved_key, value_name)?;

    if let Some(log) = logger {
        log.info(&format!("Startup enabled: {value_name} -> {command}"));
    }

    query_startup_state_in(root, run_key, approved_key, value_name, exe_path)
}

fn uninstall_startup_in(
    root: HKEY,
    run_key: &str,
    approved_key: &str,
    value_name: &str,
    exe_path: &Path,
    logger: Option<&Logger>,
) -> Result<StartupState, String> {
    let command = build_watcher_command(exe_path)?;
    let existing = read_reg_sz(root, run_key, value_name)?;

    if let Some(stored) = existing {
        if commands_match(&stored, &command) {
            delete_reg_value_if_present(root, run_key, value_name)?;
            delete_reg_value_if_present(root, approved_key, value_name)?;
            if let Some(log) = logger {
                log.info(&format!("Startup disabled: removed '{value_name}'"));
            }
        } else if let Some(log) = logger {
            log.info(&format!(
                "Startup uninstall skipped: '{value_name}' belongs to another copy ({stored})"
            ));
        }
    }

    query_startup_state_in(root, run_key, approved_key, value_name, exe_path)
}

fn read_reg_sz(root: HKEY, subkey: &str, value_name: &str) -> Result<Option<String>, String> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut size_bytes: u32 = 0;

    // SAFETY: querying required buffer size with null output pointer.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size_bytes,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegGetValueW('{subkey}\\{value_name}') failed with Win32 error {status}"
        ));
    }

    let mut buf = vec![0u16; (size_bytes as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size_bytes,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegGetValueW('{subkey}\\{value_name}') read failed with Win32 error {status}"
        ));
    }

    let u16_len = (size_bytes as usize) / 2;
    let slice = &buf[..u16_len.min(buf.len())];
    let text = String::from_utf16_lossy(slice)
        .trim_end_matches('\0')
        .to_owned();
    Ok(Some(text))
}

fn read_reg_binary(root: HKEY, subkey: &str, value_name: &str) -> Result<Option<Vec<u8>>, String> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let mut size_bytes: u32 = 0;

    // SAFETY: querying required buffer size with null output pointer.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_BINARY,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size_bytes,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegGetValueW('{subkey}\\{value_name}') binary failed with Win32 error {status}"
        ));
    }

    let mut buf = vec![0u8; size_bytes as usize];
    let status = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_BINARY,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size_bytes,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegGetValueW('{subkey}\\{value_name}') binary read failed with Win32 error {status}"
        ));
    }
    buf.truncate(size_bytes as usize);
    Ok(Some(buf))
}

fn write_reg_sz(root: HKEY, subkey: &str, value_name: &str, value: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    let data_w = to_wide_null(value);
    let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;

    // SAFETY: all wide strings are NUL-terminated and `byte_len` matches `data_w`.
    let status = unsafe {
        RegSetKeyValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            REG_SZ,
            data_w.as_ptr().cast(),
            byte_len,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "RegSetKeyValueW('{subkey}\\{value_name}') failed with Win32 error {status}"
        ));
    }
    Ok(())
}

fn delete_reg_value_if_present(root: HKEY, subkey: &str, value_name: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value_name);
    // SAFETY: wide strings are NUL-terminated.
    let status = unsafe { RegDeleteKeyValueW(root, subkey_w.as_ptr(), value_w.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    Err(format!(
        "RegDeleteKeyValueW('{subkey}\\{value_name}') failed with Win32 error {status}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

    struct DisposableRegTree {
        base_subkey: String,
    }

    impl DisposableRegTree {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            Self {
                base_subkey: format!(
                    r"Software\RealCloseStartupTest-{}-{nanos}",
                    std::process::id()
                ),
            }
        }

        fn run_key(&self) -> String {
            format!(r"{}\Run", self.base_subkey)
        }

        fn approved_key(&self) -> String {
            format!(r"{}\StartupApproved\Run", self.base_subkey)
        }
    }

    impl Drop for DisposableRegTree {
        fn drop(&mut self) {
            let subkey_w = to_wide_null(&self.base_subkey);
            // SAFETY: deletes only the disposable test registry tree under HKCU.
            unsafe {
                RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr());
            }
        }
    }

    #[test]
    fn startup_registry_round_trip_uses_disposable_tree_only() {
        let tree = DisposableRegTree::new();
        let run_key = tree.run_key();
        let approved_key = tree.approved_key();
        let exe_a = Path::new(r"C:\Apps\RealClose\real-close.exe");
        let exe_b = Path::new(r"D:\Portable\RealClose\real-close.exe");

        // Initially not installed (and Run key does not exist yet).
        assert_eq!(
            query_startup_state_in(
                HKEY_CURRENT_USER,
                &run_key,
                &approved_key,
                "RealClose",
                exe_a
            )
            .expect("initial query"),
            StartupState::NotInstalled
        );

        // Install creates missing Run key and recognizes this copy.
        let installed = install_startup_in(
            HKEY_CURRENT_USER,
            &run_key,
            &approved_key,
            "RealClose",
            exe_a,
            None,
        )
        .expect("install");
        assert_eq!(installed, StartupState::Installed);

        // Another copy sees it as owned by another copy and uninstalling from exe_b leaves exe_a intact.
        let other_view = query_startup_state_in(
            HKEY_CURRENT_USER,
            &run_key,
            &approved_key,
            "RealClose",
            exe_b,
        )
        .expect("other query");
        assert!(matches!(other_view, StartupState::OwnedByOtherCopy(_)));
        let after_other_uninstall = uninstall_startup_in(
            HKEY_CURRENT_USER,
            &run_key,
            &approved_key,
            "RealClose",
            exe_b,
            None,
        )
        .expect("uninstall from other copy");
        assert!(matches!(
            after_other_uninstall,
            StartupState::OwnedByOtherCopy(_)
        ));
        assert_eq!(
            query_startup_state_in(
                HKEY_CURRENT_USER,
                &run_key,
                &approved_key,
                "RealClose",
                exe_a
            )
            .expect("still installed for exe_a"),
            StartupState::Installed
        );

        // Simulate Task Manager disabling the startup entry (first byte = 0x03).
        let disabled_blob: [u8; 12] = [0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let approved_w = to_wide_null(&approved_key);
        let name_w = to_wide_null("RealClose");
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                approved_w.as_ptr(),
                name_w.as_ptr(),
                REG_BINARY,
                disabled_blob.as_ptr().cast(),
                disabled_blob.len() as u32,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);

        assert_eq!(
            query_startup_state_in(
                HKEY_CURRENT_USER,
                &run_key,
                &approved_key,
                "RealClose",
                exe_a
            )
            .expect("disabled query"),
            StartupState::DisabledInTaskManager
        );

        // Re-installing clears the Task Manager disabled mark.
        let re_installed = install_startup_in(
            HKEY_CURRENT_USER,
            &run_key,
            &approved_key,
            "RealClose",
            exe_a,
            None,
        )
        .expect("re-install");
        assert_eq!(re_installed, StartupState::Installed);
        assert_eq!(
            read_reg_binary(HKEY_CURRENT_USER, &approved_key, "RealClose").expect("read approved"),
            None
        );

        // Uninstalling from exe_a removes the entry cleanly.
        let removed = uninstall_startup_in(
            HKEY_CURRENT_USER,
            &run_key,
            &approved_key,
            "RealClose",
            exe_a,
            None,
        )
        .expect("uninstall");
        assert_eq!(removed, StartupState::NotInstalled);
    }
}
