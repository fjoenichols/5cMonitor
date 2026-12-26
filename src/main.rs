#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod background;
mod card;
mod checks;
mod endpoint;
mod exporter;
mod layer;
mod menu;
mod metrics;
mod password;
mod placement;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "mac/mod.rs"]
mod platform;
mod security;
mod sensors;
mod settings;
mod storage;

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("5cMonitor only runs on Windows and macOS.");

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    platform::run()
}

#[cfg(target_os = "macos")]
fn main() {
    platform::run();
}
