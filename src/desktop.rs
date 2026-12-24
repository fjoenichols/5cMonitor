//! What's around the Card: monitors, other windows and the pointer.

use crate::placement::{Monitor, Rect};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::Gdi::{
            DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
            MONITORINFOEXW,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PCWSTR, w},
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

/// Puts `card` under every other window but over the desktop. "Show desktop" lifts the desktop
/// above ordinary windows, so this has to be repeated for the Card to stay visible.
pub fn sink(card: HWND) {
    struct Search {
        card: HWND,
        /// The Card and the visible windows over the desktop, front to back.
        over_desktop: Vec<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, out: LPARAM) -> BOOL {
        let search = unsafe { &mut *(out.0 as *mut Search) };
        let visible = unsafe { IsWindowVisible(window) }.as_bool();
        if visible && is_desktop(window) {
            return false.into(); // Stop here.
        }
        if visible || window == search.card {
            search.over_desktop.push(window);
        }
        true.into()
    }
    let mut search = Search { card, over_desktop: vec![] };
    unsafe {
        let _ = EnumWindows(Some(look), LPARAM(&raw mut search as isize));
        let lowest = search.over_desktop.last().copied();
        if lowest != Some(card) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(card, Some(lowest.unwrap_or(HWND_TOP)), 0, 0, 0, 0, flags);
        }
    }
}

/// The window holding the desktop icons.
fn is_desktop(window: HWND) -> bool {
    let mut class = [0u16; 64];
    unsafe {
        GetClassNameW(window, &mut class);
        matches!(from_wide(&class).as_str(), "Progman" | "WorkerW")
            && FindWindowExW(Some(window), None, w!("SHELLDLL_DefView"), None).is_ok()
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
