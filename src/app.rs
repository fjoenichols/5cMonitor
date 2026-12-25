//! Ties everything to one window and its messages.

use crate::{
    desktop,
    endpoint::Endpoint,
    exporter::Totals,
    layer::Layer,
    metrics::{Board, Metric},
    password::{self, Answer},
    placement::{self, Monitor, Position, Rect},
    render::{self, Look, Renderer},
    security,
    sensors::Sensors,
    settings::{Hotkey, Settings},
    storage::{self, SettingsWatch},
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
    /// The settings file has a mistake, so these are the last working ones, or else the defaults.
    settings_broken: bool,
    settings_watch: SettingsWatch,
    /// The Metrics on the Card.
    shown: Vec<Metric>,
    /// The Card's unscaled width and height.
    size: (f32, f32),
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
                    if c == Command::EndpointPassword {
                        ask_password();
                    } else {
                        with_app(|a| a.command(c));
                    }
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

fn ask_password() {
    let current =
        with_app(|a| (a.settings.endpoint_user.clone(), a.settings.endpoint_password_hash.is_some()));
    if let Some((user, has_password)) = current
        && let Some(answer) = password::ask(user.unwrap_or(security::DEFAULT_USER.into()), has_password)
    {
        with_app(|a| a.set_password(answer));
    }
}

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

impl App {
    fn new(window: HWND) -> Result<Self> {
        let settings_watch = SettingsWatch::start();
        let loaded = storage::load_settings();
        let mut tray = Tray::new(window);
        let settings_broken = loaded.problem.is_some();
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
        let (shown, problem) = settings.shown();
        if let Some(problem) = problem {
            tray.warn(problem);
        }
        let mut app = Self {
            window,
            settings_broken,
            settings_watch,
            size: render::size(&shown),
            sensors: Sensors::new(&settings),
            board: Board::new(&shown),
            shown,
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
        app.choose_sensors();
        Ok(app)
    }

    /// Only what the Card shows, unless Prometheus wants everything it may have.
    fn choose_sensors(&mut self) {
        let mut wanted = self.shown.clone();
        if self.endpoint.is_some() {
            wanted.extend(Metric::all().filter(|m| !matches!(m, Metric::TopCpu | Metric::TopRam)));
        }
        self.sensors.want(wanted);
    }

    /// Changes only what the new settings affect.
    fn apply_settings(&mut self, new: Settings) {
        let old = std::mem::replace(&mut self.settings, new);
        let was_broken = std::mem::replace(&mut self.settings_broken, false);
        if old.hotkey != self.settings.hotkey {
            let _ = unsafe { UnregisterHotKey(Some(self.window), HOTKEY) };
            if !register(self.window, &self.settings.hotkey) {
                let hotkey = &self.settings.hotkey;
                self.tray.warn(format!("Another app is using {hotkey}. Use this icon instead."));
            }
        }
        if old.show != self.settings.show {
            let (shown, problem) = self.settings.shown();
            if let Some(problem) = problem {
                self.tray.warn(problem);
            }
            self.board.show(&shown);
            self.size = render::size(&shown);
            self.shown = shown;
        }
        // The endpoint must never keep running with less protection than the file now asks for.
        if (was_broken || !old.same_endpoint(&self.settings)) && storage::endpoint_wanted() {
            self.endpoint = None;
            self.start_endpoint();
        }
        self.sensors.configure(&self.settings);
        self.choose_sensors();
        self.start_fade();
    }

    fn tick(&mut self) {
        match self.settings_watch.check() {
            Some(Ok(new)) => self.apply_settings(new),
            Some(Err(problem)) => {
                self.settings_broken = true;
                self.tray.warn(format!("Still using your last working settings. {problem}"));
            }
            None => {}
        }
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
        let Some(placed) = placement::place(self.position.as_ref(), &self.monitors, self.size) else {
            return self.apply(Layer::Hidden);
        };
        let (width, height) = render::pixel_size(self.size, placed.monitor.scale);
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
            let rows = self.board.rows(&self.settings.thresholds());
            let look = Look { opacity: self.opacity, moving: self.moving };
            // A failed frame is replaced a second later.
            let _ = self.renderer.draw(self.window, self.size, self.scale, &rows, &look);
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
                self.choose_sensors();
                if !storage::set_endpoint_wanted(on) {
                    self.tray.warn("Couldn't remember the Prometheus setting for next time.".into());
                }
            }
            // Asked for outside, because the window it opens runs its own message loop.
            Command::EndpointPassword => {}
            Command::EditSettings => {
                let _ = std::process::Command::new("notepad.exe").arg(storage::settings_path()).spawn();
            }
            Command::Quit => {
                let _ = unsafe { DestroyWindow(self.window) };
            }
        }
    }

    /// Says why if it can't. It never starts with less protection than the user asked for.
    fn start_endpoint(&mut self) -> bool {
        let address = self.settings.endpoint_address;
        let started = if self.settings_broken {
            Err("Fix the mistake in the settings file first.".into())
        } else {
            security::check(&self.settings).and_then(|(security, warning)| {
                let page = self.totals.render(self.board.latest());
                let endpoint = Endpoint::start(address, security, page)
                    .map_err(|e| format!("{address} can't be used: {e}"))?;
                Ok((endpoint, warning))
            })
        };
        match started {
            Ok((endpoint, warning)) => {
                self.endpoint = Some(endpoint);
                if let Some(warning) = warning {
                    self.tray.warn(warning);
                }
            }
            Err(problem) => self.tray.warn(format!("Endpoint is off. {problem}")),
        }
        self.endpoint.is_some()
    }

    fn set_password(&mut self, answer: Answer) {
        let new = match answer {
            Answer::Remove => None,
            Answer::Set { user, password } => match security::hash(&password) {
                Some(hash) => Some((user, hash)),
                None => return self.tray.warn("Couldn't hash the password, so nothing was changed.".into()),
            },
        };
        if !storage::save_password(new.as_ref().map(|(user, hash)| (user.as_str(), hash.as_str()))) {
            let problem = "Couldn't save the password. Check the settings file for mistakes.";
            return self.tray.warn(problem.into());
        }
        (self.settings.endpoint_user, self.settings.endpoint_password_hash) = new.unzip();
        // Applies at once if the endpoint is running.
        if self.endpoint.take().is_some() {
            self.start_endpoint();
            self.choose_sensors();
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
