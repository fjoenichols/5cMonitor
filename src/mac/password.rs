//! The window that asks for the endpoint's password.

use super::app::come_forward;
use crate::password::{Answer, check};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::Cell;

const EXPLANATION: &str = "Prometheus needs both. Only a hash of the password is saved.";

/// Runs its own event loop, so no app state may be borrowed while it is open.
pub fn ask_password(user: String, has_password: bool) -> Option<Answer> {
    thread_local! {
        static OPEN: Cell<bool> = const { Cell::new(false) };
    }
    let main = MainThreadMarker::new()?;
    come_forward(main);
    if OPEN.replace(true) {
        return None;
    }
    let answer = run(main, user, has_password);
    OPEN.set(false);
    answer
}

fn run(main: MainThreadMarker, user: String, has_password: bool) -> Option<Answer> {
    const ROW: f64 = 30.0;
    const LABELS: f64 = 116.0;
    const FIELDS: f64 = 184.0;
    let area = |x, row: f64, width, height| {
        NSRect::new(NSPoint::new(x, (2.0 - row) * ROW), NSSize::new(width, height))
    };
    let form = NSView::initWithFrame(NSView::alloc(main), area(0.0, 2.0, LABELS + FIELDS, ROW * 3.0));
    let name = NSTextField::initWithFrame(NSTextField::alloc(main), area(LABELS, 0.0, FIELDS, 24.0));
    name.setStringValue(&NSString::from_str(&user));
    let secret = |row| {
        let field = NSSecureTextField::alloc(main);
        let field = NSSecureTextField::initWithFrame(field, area(LABELS, row, FIELDS, 24.0));
        Retained::into_super(field)
    };
    let fields = [name, secret(1.0), secret(2.0)];
    for (row, (field, label)) in
        fields.iter().zip(["User name:", "Password:", "Repeat password:"]).enumerate()
    {
        let text = NSTextField::labelWithString(&NSString::from_str(label), main);
        text.setFrame(area(0.0, row as f64, LABELS - 6.0, 20.0));
        text.setAlignment(NSTextAlignment::Right);
        field.setAccessibilityLabel(Some(&NSString::from_str(label.trim_end_matches(':'))));
        form.addSubview(&text);
        form.addSubview(field);
    }
    let [name, password, repeat] = &fields;
    unsafe {
        name.setNextKeyView(Some(password));
        password.setNextKeyView(Some(repeat));
        repeat.setNextKeyView(Some(name));
    }

    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str("5cMonitor endpoint password"));
    alert.setInformativeText(&NSString::from_str(EXPLANATION));
    alert.setAccessoryView(Some(&form));
    alert.addButtonWithTitle(&NSString::from_str("Save"));
    // A button with this name also answers to Escape.
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    if has_password {
        alert.addButtonWithTitle(&NSString::from_str("Remove password"));
    }
    alert.layout();
    alert.window().setLevel(NSFloatingWindowLevel);
    alert.window().setInitialFirstResponder(Some(password));
    loop {
        let pressed = alert.runModal();
        if pressed == NSAlertThirdButtonReturn {
            return Some(Answer::Remove);
        } else if pressed != NSAlertFirstButtonReturn {
            return None;
        }
        let [user, password, repeat] = [name, password, repeat].map(|f| f.stringValue().to_string());
        match check(user.trim(), &password, &repeat) {
            Ok(answer) => return Some(answer),
            // Asks again, keeping what was typed.
            Err(problem) => alert.setInformativeText(&NSString::from_str(&format!("⚠︎ {problem}"))),
        }
    }
}
