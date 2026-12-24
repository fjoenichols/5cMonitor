//! The notification-area icon, its messages and its menu.

use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

pub const TRAY_MESSAGE: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Toggle = 1,
    Move,
    StartWithWindows,
    EditSettings,
    Quit,
}

pub struct Tray {
    window: HWND,
    added: bool,
    pending: Vec<String>,
}

fn copy(text: &str, to: &mut [u16]) {
    let last = to.len() - 1;
    for (slot, c) in to[..last].iter_mut().zip(text.encode_utf16()) {
        *slot = c;
    }
}

impl Tray {
    pub fn new(window: HWND) -> Self {
        Self { window, added: false, pending: vec![] }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        }
    }

    /// Explorer may not be ready at sign-in, so this is retried until it works.
    pub fn ensure_added(&mut self) {
        if !self.added {
            let mut d = self.data();
            d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            d.uCallbackMessage = TRAY_MESSAGE;
            copy("5cMonitor", &mut d.szTip);
            unsafe {
                if let Ok(module) = GetModuleHandleW(None) {
                    d.hIcon = LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default();
                }
                self.added = Shell_NotifyIconW(NIM_ADD, &d).as_bool();
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
            }
        }
        if self.added {
            for text in std::mem::take(&mut self.pending) {
                let mut d = self.data();
                d.uFlags = NIF_INFO;
                d.dwInfoFlags = NIIF_WARNING;
                copy("5cMonitor", &mut d.szInfoTitle);
                copy(&text, &mut d.szInfo);
                let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
            }
        }
    }

    pub fn explorer_restarted(&mut self) {
        self.added = false;
        self.ensure_added();
    }

    pub fn warn(&mut self, text: String) {
        self.pending.push(text);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }
}

/// Runs its own message loop, so no app state may be borrowed while it is open.
pub fn choose(window: HWND, visible: bool, moving: bool, starts: bool) -> Option<Command> {
    use Command::*;
    let check = |on| if on { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let add = |command: Command, flags: MENU_ITEM_FLAGS, text| {
            let _ = AppendMenuW(menu, MF_STRING | flags, command as usize, text);
        };
        add(Toggle, check(false), if visible { w!("Hide") } else { w!("Show") });
        add(Move, check(moving), w!("Move"));
        add(StartWithWindows, check(starts), w!("Start with Windows"));
        add(EditSettings, check(false), w!("Edit settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(Quit, check(false), w!("Quit"));

        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(menu);
        [Toggle, Move, StartWithWindows, EditSettings, Quit].into_iter().find(|c| *c as i32 == picked.0)
    }
}
