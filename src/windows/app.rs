//! The Card's window and its messages.

use super::{
    tray::{self, TRAY_MESSAGE},
    window::Window,
};
use crate::{
    app::{self, Timer},
    menu::Command,
};
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            Shell::{NIN_SELECT, NINF_KEY},
            WindowsAndMessaging::*,
        },
    },
    core::{Result, w},
};

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

thread_local! {
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Shows the Card until the user quits.
pub fn run() -> Result<()> {
    // Held until the process ends; a second copy sees it and leaves.
    let _only_one = unsafe { CreateMutexW(None, false, w!("Local\\5cMonitor")) }?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: w!("5cMonitor"),
            hCursor: LoadCursorW(None, IDC_SIZEALL)?,
            ..Default::default()
        };
        RegisterClassW(&class);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.lpszClassName,
            w!("5cMonitor"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(module.into()),
            None,
        )?;

        app::start(Window::new(window)?);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
        app::stop();
    }
    Ok(())
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_TIMER => {
            let all = [Timer::Tick, Timer::Pointer, Timer::Fade];
            if let Some(timer) = all.into_iter().find(|t| *t as usize == w.0) {
                app::on_timer(timer);
            }
        }
        WM_HOTKEY => app::choose(Command::ToggleFront),
        TRAY_MESSAGE => match l.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => app::choose(Command::ToggleFront),
            WM_CONTEXTMENU => {
                if let Some(command) = app::menu_state().and_then(|state| tray::choose(&state)) {
                    app::choose(command);
                }
            }
            _ => {}
        },
        // Only reached while Moving; otherwise the pointer passes straight through.
        WM_NCHITTEST => return LRESULT(HTCAPTION as isize),
        WM_EXITSIZEMOVE => {
            app::with_app(|a| a.dropped());
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => app::monitors_changed(),
        WM_DESTROY => unsafe {
            // An open tray menu would keep the app running.
            let _ = EndMenu();
            PostQuitMessage(0);
        },
        _ if message == TASKBAR_CREATED.get() => {
            app::with_app(|a| a.tray.explorer_restarted());
        }
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}
