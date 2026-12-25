//! Files in %APPDATA%\5cMonitor, and the start-with-Windows registry entry.

use crate::{
    placement::Position,
    settings::{DEFAULT_FILE, Settings},
};
use std::{ffi::c_void, fs, io::ErrorKind, path::PathBuf};
use windows::{
    Win32::System::Registry::*,
    core::{HSTRING, PCWSTR, w},
};

fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("5cMonitor")
}

pub fn settings_path() -> PathBuf {
    folder().join("settings.toml")
}

pub struct Loaded {
    pub settings: Settings,
    pub first_run: bool,
    pub problem: Option<String>,
}

/// Never touches an existing settings file, however broken.
pub fn load_settings() -> Loaded {
    let (settings, first_run, problem) = match fs::read_to_string(settings_path()) {
        Ok(text) => match Settings::parse(&text) {
            Ok(s) => (s, false, None),
            Err(e) => (Settings::default(), false, Some(e)),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let written = fs::create_dir_all(folder()).and_then(|_| fs::write(settings_path(), DEFAULT_FILE));
            (Settings::default(), true, written.err().map(|e| e.to_string()))
        }
        Err(e) => (Settings::default(), false, Some(e.to_string())),
    };
    Loaded { settings, first_run, problem }
}

pub fn load_position() -> Option<Position> {
    let p: Position = toml::from_str(&fs::read_to_string(folder().join("position.toml")).ok()?).ok()?;
    (p.x.is_finite() && p.y.is_finite()).then_some(p)
}

pub fn save_position(p: &Position) {
    // Failing to save only means the Card starts in its old place next time.
    if let Ok(text) = toml::to_string(p) {
        let _ = fs::write(folder().join("position.toml"), text);
    }
}

/// The endpoint is on while this file exists. The settings file belongs to the user, so the tray
/// menu doesn't rewrite it.
fn endpoint_marker() -> PathBuf {
    folder().join("endpoint-on")
}

pub fn endpoint_wanted() -> bool {
    endpoint_marker().exists()
}

pub fn set_endpoint_wanted(on: bool) -> bool {
    if on { fs::write(endpoint_marker(), "") } else { fs::remove_file(endpoint_marker()) }.is_ok()
}

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Windows notes that the user switched a startup app off in Settings or Task Manager.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const NAME: PCWSTR = w!("5cMonitor");

pub fn starts_with_windows() -> bool {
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

pub fn set_starts_with_windows(on: bool) -> bool {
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
