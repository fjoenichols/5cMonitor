//! Ties everything to one window and its messages.

use crate::{
    desktop,
    metrics::Board,
    placement::{self, Monitor, Position},
    render::{self, Look, Renderer},
    sensors::Sensors,
    settings::{Hotkey, Settings},
    storage,
    tray::{self, Command, TRAY_MESSAGE, Tray},
    visibility::{Rect, Visibility},
};
use std::cell::{Cell, RefCell};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            Input::KeyboardAndMouse::*,
            Shell::{NIN_SELECT, NINF_KEY},
            WindowsAndMessaging::*,
        },
    },
    core::{Result, w},
};

const TICK: usize = 1;
const POINTER: usize = 2;
const FADE: usize = 3;
const FADE_STEP: f32 = 0.08;
const HOTKEY: i32 = 1;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static MONITORS_CHANGED: Cell<bool> = const { Cell::new(false) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

struct App {
    window: HWND,
    settings: Settings,
    sensors: Sensors,
    board: Board,
    renderer: Renderer,
    tray: Tray,
    visibility: Visibility,
    monitors: Vec<Monitor>,
    position: Option<Position>,
    /// Where the Card is now, and at what scale.
    rect: Rect,
    scale: f32,
    opacity: f32,
    focused: bool,
    moving: bool,
    shown: bool,
}

pub fn run() -> Result<()> {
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
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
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

        let mut app = App::new(window)?;
        app.tick();
        APP.with_borrow_mut(|a| *a = Some(app));
        SetTimer(Some(window), TICK, 1000, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
        APP.with_borrow_mut(|a| *a = None);
    }
    Ok(())
}

/// Windows can call back into `on_message` while the app is busy; those calls get `None`.
fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_TIMER => {
            with_app(|a| match w.0 {
                TICK => a.tick(),
                POINTER => a.follow_pointer(),
                _ => a.fade(),
            });
        }
        WM_HOTKEY => {
            with_app(|a| a.command(Command::Toggle));
        }
        TRAY_MESSAGE => match l.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => {
                with_app(|a| a.command(Command::Toggle));
            }
            WM_CONTEXTMENU => {
                if let Some((visible, moving)) = with_app(|a| (a.shown, a.moving))
                    && let Some(c) = tray::choose(window, visible, moving, storage::starts_with_windows())
                {
                    with_app(|a| a.command(c));
                }
            }
            _ => {}
        },
        // Only reached while Moving; otherwise the pointer passes straight through.
        WM_NCHITTEST => return LRESULT(HTCAPTION as isize),
        WM_EXITSIZEMOVE => {
            with_app(App::dropped);
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => MONITORS_CHANGED.set(true),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ if message == TASKBAR_CREATED.get() => {
            with_app(|a| a.tray.explorer_restarted());
        }
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    LRESULT(0)
}

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

impl App {
    fn new(window: HWND) -> Result<Self> {
        let loaded = storage::load_settings();
        let mut tray = Tray::new(window);
        if let Some(problem) = loaded.problem {
            tray.warn(format!("Using default settings. {problem}"));
        }
        // Repeated on every start so that the entry follows the app if it is moved to another folder.
        if (loaded.first_run || storage::starts_with_windows()) && !cfg!(debug_assertions) {
            storage::set_starts_with_windows(true);
        }
        let settings = loaded.settings;
        if !register(window, &settings.hotkey) {
            tray.warn(format!("Another app is using {}. Use this icon instead.", settings.hotkey));
        }
        Ok(Self {
            window,
            sensors: Sensors::new(),
            board: Board::default(),
            renderer: Renderer::new()?,
            tray,
            visibility: Visibility::default(),
            monitors: desktop::monitors(),
            position: storage::load_position(),
            rect: Rect { left: 0, top: 0, right: 0, bottom: 0 },
            scale: 1.0,
            opacity: settings.resting_opacity,
            settings,
            focused: false,
            moving: false,
            shown: false,
        })
    }

    fn tick(&mut self) {
        self.board.record(self.sensors.read());
        self.tray.ensure_added();
        if MONITORS_CHANGED.take() {
            self.monitors = desktop::monitors();
        }
        self.update();
        self.draw();
    }

    /// Puts the Card where it belongs, on screen or not.
    fn update(&mut self) {
        if self.moving {
            return self.set_shown(true);
        }
        let Some(placed) = placement::place(self.position.as_ref(), &self.monitors, render::SIZE_DIP) else {
            return self.set_shown(false);
        };
        self.visibility.set_fullscreen(desktop::fullscreen_on(placed.monitor));
        let (width, height) = render::pixel_size(placed.monitor.scale);
        let rect = Rect { left: placed.x, top: placed.y, right: placed.x + width, bottom: placed.y + height };
        self.scale = placed.monitor.scale;
        if rect != self.rect {
            self.rect = rect;
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let _ = unsafe { SetWindowPos(self.window, None, rect.left, rect.top, width, height, flags) };
        }
        self.set_shown(self.visibility.visible());
    }

    fn set_shown(&mut self, shown: bool) {
        if shown == self.shown {
            return;
        }
        self.shown = shown;
        unsafe {
            if shown {
                self.focused = false;
                self.opacity = self.target_opacity();
                self.draw();
                let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
                let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                SetTimer(Some(self.window), POINTER, 100, None);
            } else {
                let _ = ShowWindow(self.window, SW_HIDE);
                let _ = KillTimer(Some(self.window), POINTER);
                let _ = KillTimer(Some(self.window), FADE);
            }
        }
    }

    fn draw(&mut self) {
        if self.shown {
            let rows = self.board.rows(self.settings.thresholds());
            let look = Look { opacity: self.opacity, moving: self.moving };
            // A failed frame is replaced a second later.
            let _ = self.renderer.draw(self.window, self.scale, &rows, &look);
        }
    }

    fn target_opacity(&self) -> f32 {
        if self.focused || self.moving {
            self.settings.focused_opacity
        } else {
            self.settings.resting_opacity
        }
    }

    /// The Card ignores the mouse, so Windows never tells it about hovering.
    fn follow_pointer(&mut self) {
        let focused = desktop::pointer().is_some_and(|(x, y)| self.rect.contains(x, y));
        if focused != self.focused {
            self.focused = focused;
            self.start_fade();
        }
    }

    fn start_fade(&mut self) {
        unsafe { SetTimer(Some(self.window), FADE, 16, None) };
    }

    fn fade(&mut self) {
        let left = self.target_opacity() - self.opacity;
        if left.abs() <= FADE_STEP {
            self.opacity = self.target_opacity();
            let _ = unsafe { KillTimer(Some(self.window), FADE) };
        } else {
            self.opacity += FADE_STEP * left.signum();
        }
        self.draw();
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Toggle => {
                self.set_moving(false);
                self.visibility.toggle();
                self.update();
            }
            Command::Move => {
                if !self.moving {
                    self.visibility.show();
                }
                self.set_moving(!self.moving);
                self.update();
                self.draw();
            }
            Command::StartWithWindows => {
                if !storage::set_starts_with_windows(!storage::starts_with_windows()) {
                    self.tray.warn("Couldn't change whether 5cMonitor starts with Windows.".into());
                }
            }
            Command::EditSettings => {
                let _ = std::process::Command::new("notepad.exe").arg(storage::settings_path()).spawn();
            }
            Command::Quit => {
                let _ = unsafe { DestroyWindow(self.window) };
            }
        }
    }

    fn set_moving(&mut self, moving: bool) {
        if moving == self.moving {
            return;
        }
        self.moving = moving;
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
            let through = WS_EX_TRANSPARENT.0 as isize;
            let style = if moving { style & !through } else { style | through };
            SetWindowLongPtrW(self.window, GWL_EXSTYLE, style);
        }
        self.start_fade();
    }

    /// The user let go after a drag: remember the spot and go back to Locked.
    fn dropped(&mut self) {
        if !self.moving {
            return;
        }
        if let Some(r) = desktop::window_rect(self.window) {
            let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
            if let Some(m) = self.monitors.iter().find(|m| m.bounds.contains(x, y)) {
                let position = placement::remember(m, r.left, r.top);
                storage::save_position(&position);
                self.position = Some(position);
            }
            self.rect = r;
        }
        self.set_moving(false);
        self.update();
        self.draw();
    }
}

fn register(window: HWND, hotkey: &str) -> bool {
    let Ok(h) = Hotkey::parse(hotkey) else { return false };
    let modifiers = [(h.ctrl, MOD_CONTROL), (h.alt, MOD_ALT), (h.shift, MOD_SHIFT), (h.win, MOD_WIN)]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(MOD_NOREPEAT, |all, (_, m)| all | m);
    unsafe { RegisterHotKey(Some(window), HOTKEY, modifiers, h.key) }.is_ok()
}
