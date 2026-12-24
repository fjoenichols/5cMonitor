#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod desktop;
mod metrics;
mod placement;
mod render;
mod sensors;
mod settings;
mod storage;
mod tray;
mod visibility;

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
    },
    core::{Result, w},
};

fn main() -> Result<()> {
    // Held until the process ends; a second copy sees it and leaves.
    let _only_one = unsafe { CreateMutexW(None, false, w!("Local\\5cMonitor")) }?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    app::run()
}
