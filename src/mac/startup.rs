//! Where a Mac keeps this user's files, and the apps to open at login.

use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::path::PathBuf;

/// Where the settings are kept.
pub fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/5cMonitor")
}

/// False too if the user switched it off in System Settings.
pub fn starts_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

/// Only works from the app bundle, so not under `cargo run`.
pub fn set_starts_at_login(on: bool) -> bool {
    unsafe {
        let me = SMAppService::mainAppService();
        let done = if on { me.registerAndReturnError() } else { me.unregisterAndReturnError() };
        done.is_ok() || starts_at_login() == on
    }
}
