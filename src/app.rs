//! Ties everything to one window and its messages.

use crate::{
    desktop,
    endpoint::Endpoint,
    exporter::Totals,
    layer::Layer,
    metrics::Board,
    placement::{self, Monitor, Position, Rect},
    render::{self, Look, Renderer},
    sensors::Sensors,
    settings::{Hotkey, Settings},
    storage,
    tray::{self, Command, TRAY_MESSAGE, Tray},
};
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};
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
    last_tick: Instant,
    totals: Totals,
    /// Running while the user has it switched on.
    endpoint: Option<Endpoint>,
    renderer: Renderer,
    tray: Tray,
    layer: Layer,
    /// What was last asked of Windows, which differs from `layer` while Moving.
    applied: Layer,
    /// The window the user was last working in.
    foreground: HWND,
    monitors: Vec<Monitor>,
    position: Option<Position>,
    /// Where the Card is now, and at what scale.
    rect: Rect,
    scale: f32,
    opacity: f32,
    focused: bool,
    moving: bool,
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
            with_app(|a| a.command(Command::ToggleFront));
        }
        TRAY_MESSAGE => match l.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => {
                with_app(|a| a.command(Command::ToggleFront));
            }
            WM_CONTEXTMENU => {
                if let Some((layer, moving, endpoint)) =
                    with_app(|a| (a.layer, a.moving, a.endpoint.is_some()))
                    && let Some(c) = tray::choose(layer, moving, storage::starts_with_windows(), endpoint)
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
        WM_DESTROY => unsafe {
            // An open tray menu would keep the app running.
            let _ = EndMenu();
            PostQuitMessage(0);
        },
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
        let mut app = Self {
            window,
            sensors: Sensors::new(),
            board: Board::default(),
            last_tick: Instant::now(),
            totals: Totals::default(),
            endpoint: None,
            renderer: Renderer::new()?,
            tray,
            layer: Layer::default(),
            applied: Layer::Hidden,
            foreground: HWND::default(),
            monitors: desktop::monitors(),
            position: storage::load_position(),
            rect: Rect { left: 0, top: 0, right: 0, bottom: 0 },
            scale: 1.0,
            opacity: settings.resting_opacity,
            settings,
            focused: false,
            moving: false,
        };
        if storage::endpoint_wanted() {
            app.start_endpoint();
        }
        Ok(app)
    }

    fn tick(&mut self) {
        let readings = self.sensors.read();
        let now = Instant::now();
        self.totals.add(&readings, now.duration_since(self.last_tick).as_secs_f64());
        self.last_tick = now;
        self.board.record(readings);
        if let Some(endpoint) = &self.endpoint {
            endpoint.publish(self.totals.render(self.board.latest()));
        }
        self.tray.ensure_added();
        if MONITORS_CHANGED.take() {
            self.monitors = desktop::monitors();
        }
        self.update();
        self.draw();
    }

    /// Puts the Card where it belongs, among the monitors and among other windows.
    fn update(&mut self) {
        if self.moving {
            return self.apply(Layer::InFront);
        }
        let Some(placed) = placement::place(self.position.as_ref(), &self.monitors, render::SIZE_DIP) else {
            return self.apply(Layer::Hidden);
        };
        let (width, height) = render::pixel_size(placed.monitor.scale);
        let rect = Rect { left: placed.x, top: placed.y, right: placed.x + width, bottom: placed.y + height };
        self.scale = placed.monitor.scale;
        if rect != self.rect {
            self.rect = rect;
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            let _ = unsafe { SetWindowPos(self.window, None, rect.left, rect.top, width, height, flags) };
        }
        self.apply(self.layer);
        self.sink();
    }

    fn apply(&mut self, layer: Layer) {
        let before = std::mem::replace(&mut self.applied, layer);
        if layer == before {
            return;
        }
        unsafe {
            if layer == Layer::Hidden {
                let _ = ShowWindow(self.window, SW_HIDE);
                let _ = KillTimer(Some(self.window), POINTER);
                let _ = KillTimer(Some(self.window), FADE);
                return;
            }
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            if layer == Layer::InFront {
                let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            } else {
                // Also ends being topmost. `sink` then lifts it over the desktop if need be.
                let _ = SetWindowPos(self.window, Some(HWND_BOTTOM), 0, 0, 0, 0, flags);
            }
            if before == Layer::Hidden {
                self.focused = false;
                self.opacity = self.target_opacity();
                self.draw();
                let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
                SetTimer(Some(self.window), POINTER, 100, None);
            } else {
                self.start_fade();
            }
        }
    }

    fn sink(&self) {
        if self.applied == Layer::Behind {
            desktop::sink(self.window);
        }
    }

    fn draw(&mut self) {
        if self.applied != Layer::Hidden {
            let rows = self.board.rows(self.settings.thresholds());
            let look = Look { opacity: self.opacity, moving: self.moving };
            // A failed frame is replaced a second later.
            let _ = self.renderer.draw(self.window, self.scale, &rows, &look);
        }
    }

    fn target_opacity(&self) -> f32 {
        if self.focused || self.applied == Layer::InFront {
            self.settings.focused_opacity
        } else {
            self.settings.resting_opacity
        }
    }

    /// The Card ignores the mouse, so Windows never tells it about hovering.
    fn follow_pointer(&mut self) {
        // Window order mostly changes when another window comes to the front.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground != self.foreground {
            self.foreground = foreground;
            self.sink();
        }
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
            Command::ToggleFront => {
                self.set_moving(false);
                self.layer = self.layer.toggle_front();
                self.update();
            }
            Command::ToggleHidden => {
                self.set_moving(false);
                self.layer = self.layer.toggle_hidden();
                self.update();
            }
            Command::Move => {
                if self.layer == Layer::Hidden {
                    self.layer = Layer::Behind;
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
            Command::Endpoint => {
                let on = self.endpoint.take().is_none();
                if on && !self.start_endpoint() {
                    return;
                }
                if !storage::set_endpoint_wanted(on) {
                    self.tray.warn("Couldn't remember the Prometheus setting for next time.".into());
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

    fn start_endpoint(&mut self) -> bool {
        let address = self.settings.endpoint_address;
        match Endpoint::start(address, self.totals.render(self.board.latest())) {
            Ok(endpoint) => self.endpoint = Some(endpoint),
            Err(e) => self.tray.warn(format!("Couldn't start the Prometheus endpoint on {address}. {e}")),
        }
        self.endpoint.is_some()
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
