//! Where Windows keeps this user's files and startup apps.

use std::{ffi::c_void, path::PathBuf};
use windows::{
    Win32::System::Registry::*,
    core::{HSTRING, PCWSTR, w},
};

/// Where the settings are kept.
pub fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("5cMonitor")
}

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Windows notes that the user switched a startup app off in Settings or Task Manager.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const NAME: PCWSTR = w!("5cMonitor");

pub fn starts_at_login() -> bool {
    unsafe {
        let present = RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None).is_ok();
        let mut state = [0u8; 12];
        let mut size = state.len() as u32;
        let known = RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            NAME,
            RRF_RT_REG_BINARY,
            None,
            Some(state.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
        .is_ok();
        let switched_off = known && state[0] & 1 == 1;
        present && !switched_off
    }
}

pub fn set_starts_at_login(on: bool) -> bool {
    unsafe {
        if !on {
            return RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME).is_ok();
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let command = HSTRING::from(format!("\"{}\"", exe.display()));
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, NAME);
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            REG_SZ.0,
            Some(command.as_ptr() as *const c_void),
            (command.len() as u32 + 1) * 2,
        )
        .is_ok()
    }
}
