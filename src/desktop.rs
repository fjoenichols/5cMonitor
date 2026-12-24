//! What's on the desktop around the Card: monitors, fullscreen apps and the pointer.

use crate::{
    placement::Monitor,
    visibility::{AppWindow, Rect, has_fullscreen},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{
                DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
                MONITORINFOEXW,
            },
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR},
};

fn rect(r: RECT) -> Rect {
    Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

fn from_wide(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|c| *c == 0).next().unwrap_or_default())
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(handle: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(out.0 as *mut Vec<Monitor>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(handle, &mut info.monitorInfo).as_bool() {
                // The hardware path stays the same across restarts, unlike "DISPLAY2".
                let mut device =
                    DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
                let name = PCWSTR(info.szDevice.as_ptr());
                let id = if EnumDisplayDevicesW(name, 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME).as_bool()
                {
                    from_wide(&device.DeviceID)
                } else {
                    from_wide(&info.szDevice)
                };
                let (mut dpi, mut dpi_y) = (96, 96);
                let _ = GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
                out.push(Monitor {
                    id,
                    primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    bounds: rect(info.monitorInfo.rcMonitor),
                    work_area: rect(info.monitorInfo.rcWork),
                    scale: dpi as f32 / 96.0,
                });
            }
        }
        true.into()
    }
    let mut out: Vec<Monitor> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut out as isize));
    }
    out
}

pub fn fullscreen_on(monitor: &Monitor) -> bool {
    unsafe extern "system" fn add(window: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(out.0 as *mut Vec<AppWindow>);
            out.extend(app_window(window));
        }
        true.into()
    }
    let mut windows: Vec<AppWindow> = vec![];
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut windows as isize));
    }
    has_fullscreen(&windows, &monitor.bounds, &monitor.work_area)
}

fn app_window(window: HWND) -> Option<AppWindow> {
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        // Overlays such as NVIDIA's cover the whole screen but show nothing.
        let extended = WINDOW_EX_STYLE(GetWindowLongPtrW(window, GWL_EXSTYLE) as u32);
        if extended.0 & (WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 != 0 {
            return None;
        }
        let mut bounds = RECT::default();
        GetWindowRect(window, &mut bounds).ok()?;
        // Apps suspended or on another virtual desktop count as visible but are "cloaked".
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &raw mut cloaked as *mut _, 4);
        if cloaked != 0 {
            return None;
        }
        let mut class = [0u16; 64];
        GetClassNameW(window, &mut class);
        // The desktop, the taskbar, and Alt+Tab or Task View.
        if matches!(
            from_wide(&class).as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "XamlExplorerHostIslandWindow"
        ) {
            return None;
        }
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let maximised = IsZoomed(window).as_bool() && style & WS_CAPTION.0 == WS_CAPTION.0;
        Some(AppWindow { rect: rect(bounds), maximised })
    }
}

pub fn window_rect(window: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(window, &mut r) }.ok()?;
    Some(rect(r))
}

pub fn pointer() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}
