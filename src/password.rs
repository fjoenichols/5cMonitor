//! The window that asks for the endpoint's password. Its layout is in build.rs.

use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, PCWSTR, w},
};

const DIALOG: usize = 101;
const USER: i32 = 1001;
const PASSWORD: i32 = 1002;
const REPEAT: i32 = 1003;
const REMOVE: i32 = 1004;

pub enum Answer {
    Set { user: String, password: String },
    Remove,
}

struct Question {
    user: String,
    has_password: bool,
    answer: Option<Answer>,
}

thread_local! {
    static OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// Runs its own message loop, so no app state may be borrowed while it is open.
pub fn ask(user: String, has_password: bool) -> Option<Answer> {
    let open = OPEN.get();
    if !open.is_invalid() {
        let _ = unsafe { SetForegroundWindow(open) };
        return None;
    }
    let mut question = Question { user, has_password, answer: None };
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let layout = PCWSTR(DIALOG as *const u16);
        let to = LPARAM(&raw mut question as isize);
        DialogBoxParamW(Some(module.into()), layout, None, Some(on_message), to);
    }
    OPEN.set(HWND::default());
    question.answer
}

unsafe extern "system" fn on_message(dialog: HWND, message: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        match message {
            WM_INITDIALOG => {
                OPEN.set(dialog);
                SetWindowLongPtrW(dialog, GWLP_USERDATA, l.0);
                let question = &*(l.0 as *const Question);
                let _ = SetDlgItemTextW(dialog, USER, &HSTRING::from(&question.user));
                if let Ok(remove) = GetDlgItem(Some(dialog), REMOVE) {
                    let show = if question.has_password { SW_SHOW } else { SW_HIDE };
                    let _ = ShowWindow(remove, show);
                }
                let _ = SetForegroundWindow(dialog);
                if let Ok(password) = GetDlgItem(Some(dialog), PASSWORD) {
                    let next = WPARAM(password.0 as usize);
                    SendMessageW(dialog, WM_NEXTDLGCTL, Some(next), Some(LPARAM(1)));
                }
                return 0; // The focus is already set.
            }
            WM_COMMAND => {
                let question = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Question;
                let answer = match w.0 as i32 & 0xFFFF {
                    1 => {
                        let [user, password, repeat] = [USER, PASSWORD, REPEAT].map(|id| read(dialog, id));
                        match check(user.trim(), &password, &repeat) {
                            Ok(answer) => Some(answer),
                            Err(problem) => {
                                let style = MB_OK | MB_ICONWARNING;
                                MessageBoxW(Some(dialog), &HSTRING::from(problem), w!("5cMonitor"), style);
                                return 1;
                            }
                        }
                    }
                    2 => None,
                    REMOVE => Some(Answer::Remove),
                    _ => return 0,
                };
                if let Some(question) = question.as_mut() {
                    question.answer = answer;
                }
                let _ = EndDialog(dialog, 0);
            }
            _ => return 0,
        }
    }
    1
}

fn read(dialog: HWND, id: i32) -> String {
    let mut text = [0u16; 256];
    let length = unsafe { GetDlgItemTextW(dialog, id, &mut text) } as usize;
    String::from_utf16_lossy(&text[..length])
}

fn check(user: &str, password: &str, repeat: &str) -> Result<Answer, &'static str> {
    if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
        Err("Enter a user name without a colon.")
    } else if password.is_empty() {
        Err("Enter a password.")
    } else if password != repeat {
        Err("The two passwords are different.")
    } else {
        Ok(Answer::Set { user: user.into(), password: password.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_caught_before_saving() {
        assert!(matches!(check("joe", "a b", "a b"), Ok(Answer::Set { user, password })
            if user == "joe" && password == "a b"));
        for (user, password, repeat) in
            [("", "x", "x"), ("a:b", "x", "x"), ("joe", "", ""), ("joe", "x", "y")]
        {
            assert!(check(user, password, repeat).is_err());
        }
    }
}
