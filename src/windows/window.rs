//! The Card's window.

use super::{desktop, render::Renderer};
use crate::{app::Timer, card::Look, metrics::Row, placement::Rect, settings::Hotkey};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::Result,
};

const HOTKEY: i32 = 1;

pub struct Window {
    pub handle: HWND,
    renderer: Renderer,
    /// The window the user was last working in.
    foreground: HWND,
}

impl Window {
    pub fn new(handle: HWND) -> Result<Self> {
        Ok(Self { handle, renderer: Renderer::new()?, foreground: HWND::default() })
    }

    pub fn start_timer(&self, timer: Timer) {
        unsafe { SetTimer(Some(self.handle), timer as usize, timer.milliseconds(), None) };
    }

    pub fn stop_timer(&self, timer: Timer) {
        let _ = unsafe { KillTimer(Some(self.handle), timer as usize) };
    }

    pub fn place(&self, r: Rect) {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        let _ = unsafe { SetWindowPos(self.handle, None, r.left, r.top, width, height, flags) };
    }

    pub fn rect(&self) -> Option<Rect> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(self.handle, &mut r) }.ok()?;
        Some(desktop::rect(r))
    }

    pub fn show(&self) {
        let _ = unsafe { ShowWindow(self.handle, SW_SHOWNOACTIVATE) };
    }

    pub fn hide(&self) {
        let _ = unsafe { ShowWindow(self.handle, SW_HIDE) };
    }

    pub fn set_in_front(&self, front: bool) {
        // The bottom also ends being topmost. `stay_behind` then lifts it over the desktop if need be.
        let place = if front { HWND_TOPMOST } else { HWND_BOTTOM };
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        let _ = unsafe { SetWindowPos(self.handle, Some(place), 0, 0, 0, 0, flags) };
    }

    pub fn stay_behind(&self) {
        desktop::sink(self.handle);
    }

    /// Window order mostly changes when another window comes to the front.
    pub fn others_moved(&mut self) -> bool {
        let foreground = unsafe { GetForegroundWindow() };
        std::mem::replace(&mut self.foreground, foreground) != foreground
    }

    /// Locked, the pointer passes straight through.
    pub fn set_locked(&self, locked: bool) {
        unsafe {
            let style = GetWindowLongPtrW(self.handle, GWL_EXSTYLE);
            let through = WS_EX_TRANSPARENT.0 as isize;
            let style = if locked { style | through } else { style & !through };
            SetWindowLongPtrW(self.handle, GWL_EXSTYLE, style);
        }
    }

    pub fn draw(&mut self, size: (f32, f32), scale: f32, rows: Vec<Row>, look: Look) {
        // A failed frame is replaced a second later.
        let _ = self.renderer.draw(self.handle, size, scale, &rows, &look);
    }

    /// Replaces the previous hotkey.
    pub fn register_hotkey(&mut self, h: Hotkey) -> bool {
        let modifiers = [(h.ctrl, MOD_CONTROL), (h.alt, MOD_ALT), (h.shift, MOD_SHIFT), (h.command, MOD_WIN)]
            .into_iter()
            .filter(|(on, _)| *on)
            .fold(MOD_NOREPEAT, |all, (_, m)| all | m);
        unsafe {
            let _ = UnregisterHotKey(Some(self.handle), HOTKEY);
            RegisterHotKey(Some(self.handle), HOTKEY, modifiers, h.key)
        }
        .is_ok()
    }

    pub fn quit(&self) {
        let _ = unsafe { DestroyWindow(self.handle) };
    }
}
