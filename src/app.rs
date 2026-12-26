//! What the Card does, whichever platform it is on. `platform` owns the window and the event loop.

use crate::{
    card::{self, Look},
    endpoint::Endpoint,
    exporter::Totals,
    layer::Layer,
    menu::{self, Command},
    metrics::{Board, Metric},
    password::Answer,
    placement::{self, Monitor, Position, Rect},
    platform::{self, Tray, Window},
    security,
    sensors::Sensors,
    settings::{Hotkey, Settings},
    storage::{self, SettingsWatch},
};
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};

const FADE_STEP: f32 = 0.08;

/// What repeats while the Card is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Timer {
    Tick = 1,
    Pointer,
    Fade,
}

impl Timer {
    pub fn milliseconds(self) -> u32 {
        match self {
            Timer::Tick => 1000,
            Timer::Pointer => 100,
            Timer::Fade => 16,
        }
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static MONITORS_CHANGED: Cell<bool> = const { Cell::new(false) };
}

/// Starts everything. The platform then runs its event loop, and calls `stop` after it.
pub fn start(window: Window) {
    let mut app = App::new(window);
    app.tick();
    app.window.start_timer(Timer::Tick);
    APP.with_borrow_mut(|a| *a = Some(app));
}

pub fn stop() {
    APP.with_borrow_mut(|a| *a = None);
}

/// The system can call back into the app while it is busy; those calls get `None`.
pub fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn on_timer(timer: Timer) {
    with_app(|a| match timer {
        Timer::Tick => a.tick(),
        Timer::Pointer => a.follow_pointer(),
        Timer::Fade => a.fade(),
    });
}

/// Applied at the next tick, once the system has settled.
pub fn monitors_changed() {
    MONITORS_CHANGED.set(true);
}

pub fn menu_state() -> Option<menu::State> {
    with_app(|a| (a.layer, a.moving, a.endpoint.is_some())).map(|(layer, moving, endpoint)| menu::State {
        layer,
        moving,
        endpoint,
        starts: platform::starts_at_login(),
    })
}

/// Does what the user picked. No app state may be borrowed when calling this.
pub fn choose(command: Command) {
    if command == Command::EndpointPassword {
        ask_password();
    } else {
        with_app(|a| a.command(command));
    }
}

fn ask_password() {
    let current =
        with_app(|a| (a.settings.endpoint_user.clone(), a.settings.endpoint_password_hash.is_some()));
    if let Some((user, has_password)) = current
        && let Some(answer) =
            platform::ask_password(user.unwrap_or(security::DEFAULT_USER.into()), has_password)
    {
        with_app(|a| a.set_password(answer));
    }
}

pub struct App {
    window: Window,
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
    pub tray: Tray,
    layer: Layer,
    /// What was last asked of the window, which differs from `layer` while Moving.
    applied: Layer,
    monitors: Vec<Monitor>,
    position: Option<Position>,
    /// Where the Card is now, and at what scale.
    rect: Rect,
    scale: f32,
    opacity: f32,
    focused: bool,
    moving: bool,
}

impl App {
    fn new(mut window: Window) -> Self {
        let settings_watch = SettingsWatch::start();
        let loaded = storage::load_settings();
        let mut tray = Tray::new(&window);
        let settings_broken = loaded.problem.is_some();
        if let Some(problem) = loaded.problem {
            tray.warn(format!("Using default settings. {problem}"));
        }
        // Repeated on every start so that the entry follows the app if it is moved to another folder.
        if (loaded.first_run || platform::starts_at_login()) && !cfg!(debug_assertions) {
            platform::set_starts_at_login(true);
        }
        let settings = loaded.settings;
        if !register(&mut window, &settings.hotkey) {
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
            size: card::size(&shown),
            sensors: Sensors::new(&settings),
            board: Board::new(&shown),
            shown,
            last_tick: Instant::now(),
            totals: Totals::default(),
            endpoint: None,
            tray,
            layer: Layer::default(),
            applied: Layer::Hidden,
            monitors: platform::monitors(),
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
        app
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
        let hotkey = &self.settings.hotkey;
        if old.hotkey != *hotkey && !register(&mut self.window, hotkey) {
            self.tray.warn(format!("Another app is using {hotkey}. Use this icon instead."));
        }
        if old.show != self.settings.show {
            let (shown, problem) = self.settings.shown();
            if let Some(problem) = problem {
                self.tray.warn(problem);
            }
            self.board.show(&shown);
            self.size = card::size(&shown);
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
            self.monitors = platform::monitors();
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
        let (width, height) = card::pixel_size(self.size, placed.monitor.scale);
        let rect = Rect { left: placed.x, top: placed.y, right: placed.x + width, bottom: placed.y + height };
        self.scale = placed.monitor.scale;
        if rect != self.rect {
            self.rect = rect;
            self.window.place(rect);
        }
        self.apply(self.layer);
        if self.applied == Layer::Behind {
            self.window.stay_behind();
        }
    }

    fn apply(&mut self, layer: Layer) {
        let before = std::mem::replace(&mut self.applied, layer);
        if layer == before {
            return;
        }
        if layer == Layer::Hidden {
            self.window.hide();
            self.window.stop_timer(Timer::Pointer);
            self.window.stop_timer(Timer::Fade);
            return;
        }
        self.window.set_in_front(layer == Layer::InFront);
        if before == Layer::Hidden {
            self.focused = false;
            self.opacity = self.target_opacity();
            self.draw();
            self.window.show();
            self.window.start_timer(Timer::Pointer);
        } else {
            self.start_fade();
        }
    }

    fn draw(&mut self) {
        if self.applied != Layer::Hidden {
            let rows = self.board.rows(&self.settings.thresholds());
            let look = Look { opacity: self.opacity, moving: self.moving };
            self.window.draw(self.size, self.scale, rows, look);
        }
    }

    fn target_opacity(&self) -> f32 {
        if self.focused || self.applied == Layer::InFront {
            self.settings.focused_opacity
        } else {
            self.settings.resting_opacity
        }
    }

    /// The Card ignores the mouse, so the system never tells it about hovering.
    fn follow_pointer(&mut self) {
        if self.window.others_moved() && self.applied == Layer::Behind {
            self.window.stay_behind();
        }
        let focused = platform::pointer().is_some_and(|(x, y)| self.rect.contains(x, y));
        if focused != self.focused {
            self.focused = focused;
            self.start_fade();
        }
    }

    fn start_fade(&mut self) {
        self.window.start_timer(Timer::Fade);
    }

    fn fade(&mut self) {
        let left = self.target_opacity() - self.opacity;
        if left.abs() <= FADE_STEP {
            self.opacity = self.target_opacity();
            self.window.stop_timer(Timer::Fade);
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
            Command::StartAtLogin => {
                if !platform::set_starts_at_login(!platform::starts_at_login()) {
                    self.tray.warn(platform::STARTUP_PROBLEM.into());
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
                platform::edit(&storage::settings_path());
            }
            Command::Quit => {
                self.window.quit();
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
        self.window.set_locked(!moving);
    }

    /// The user let go after a drag: remember the spot and go back to Locked.
    pub fn dropped(&mut self) {
        if !self.moving {
            return;
        }
        if let Some(r) = self.window.rect() {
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

/// Replaces the previous hotkey, if any.
fn register(window: &mut Window, hotkey: &str) -> bool {
    Hotkey::parse(hotkey).is_ok_and(|h| window.register_hotkey(h))
}
