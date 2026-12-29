//! The Windows side: two layered windows, the tray icon and the timers. Only the quotas are
//! read on threads of their own, because the programs that know them take seconds.

use itana::config::{Mode, Settings, Side, ALERTS, CLOSE_AFTER, INTERVALS, QUOTA_MINUTES};
use itana::games::{self, Game, Typing};
use itana::gesture::EdgeSwipe;
use itana::providers;
use itana::quota::{self, Problem, Service, ServiceState};
use itana::render::{
    self, Action, Choice, Fonts, Gauge, OrbFrame, Page, PanelView, Rows, ORB_RADIUS, ORB_SIZE, PANEL_MARGIN,
};
use itana::stats::{self, Sampler};
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use windows_sys::core::w;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ORB_CLASS: windows_sys::core::PCWSTR = w!("Itana");
const PANEL_CLASS: windows_sys::core::PCWSTR = w!("ItanaPanel");

const WM_TRAY: u32 = WM_APP + 1;
/// Sent by a second launch: come back into view.
const WM_SUMMON: u32 = WM_APP + 2;

const WM_QUOTA: u32 = WM_APP + 3;
const WM_GAMES: u32 = WM_APP + 4;

/// Time between readings of the games. Energy is counted on in between.
const GAMES_EVERY: Duration = Duration::from_secs(15 * 60);

const FRAME: usize = 1;
const SAMPLE: usize = 2;

/// Milliseconds between frames.
const LIVELY: u32 = 15;
const CALM: u32 = 100;
const WATCHING_EDGE: u32 = 40;
const RESTING: u32 = 120;
const STILL: u32 = 500;

const OPENING: f32 = 0.22;

const RUN_KEY: windows_sys::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: windows_sys::core::PCWSTR = w!("ITANA");

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app. Windows can send a message while another is being handled; such
/// nested messages find the app busy and get `None`.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

struct Reading {
    service: Service,
    result: Result<Vec<quota::Meter>, Problem>,
}

enum GameNews {
    /// The modules that are there now. Their answers follow.
    Found(Vec<std::path::PathBuf>),
    Answer(std::path::PathBuf, games::Answer),
    Finished,
}

struct Drag {
    grab: POINT,
    origin: (i32, i32),
    moved: bool,
}

/// Where the panel comes from.
#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    /// Beside the floating button.
    Button,
    /// Out of a screen edge, centred on this point.
    Edge(Side, i32, i32),
}

struct App {
    orb: HWND,
    panel: HWND,
    orb_surface: Option<Surface>,
    panel_surface: Option<Surface>,
    fonts: Fonts,
    settings: Settings,

    sampler: Sampler,
    cpu_name: String,
    /// CPU, RAM, then each GPU.
    gauges: Vec<Gauge>,

    quotas: [ServiceState; 2],
    readings: Receiver<Reading>,
    refresh: [Sender<()>; 2],
    refreshing: [bool; 2],
    refresh_asked: Instant,

    games: Vec<Game>,
    game_news: Receiver<GameNews>,
    tell_games: Sender<GameNews>,
    refresh_games: Sender<()>,
    refreshing_games: bool,
    typing: Option<Typing>,
    games_asked: Instant,

    /// The time between quota readings was changed and still has to take effect.
    quota_minutes_changed: bool,

    last_tick: Instant,
    pace: u32,
    scale: f32,
    position: (i32, i32),
    drag: Option<Drag>,

    /// Runs only while the liquid moves.
    wave_time: f32,
    levels: [Option<f32>; 3],
    color: [f32; 3],
    tilt: f32,
    tilt_speed: f32,
    hover: f32,
    pressed: f32,
    /// The orb must be drawn even if nothing is moving.
    dirty: bool,
    /// The same for the panel, which is redrawn only when something on it changes.
    panel_dirty: bool,
    hovered: (Option<Action>, Option<usize>),

    panel_open: bool,
    /// The window that was in use when the panel opened, or the panel once it was clicked.
    in_use: HWND,
    /// When the user last did anything, and where the mouse was then.
    last_input: (u32, i32, i32),
    /// 0 closed to 1 open.
    panel_shown: f32,
    anchor: Anchor,
    page: Page,
    page_shown: f32,
    /// Unscaled, eased between the two pages.
    panel_height: f32,

    autostart: bool,
    autostart_eased: f32,
    hidden_eased: f32,

    started: Instant,
    swipe: EdgeSwipe,
    away_since: Option<Instant>,
    /// The mouse has been on the panel since it slid out.
    visited: bool,
    /// How visible the button is. It fades when the mode changes.
    button_shown: f32,

    checked_desktop: Option<Instant>,
    covered: bool,
    at_rest: bool,
    icon: HICON,
    icon_percent: i32,
}

pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CreateMutexW(std::ptr::null(), 0, w!("Itana.Running"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let other = FindWindowW(ORB_CLASS, std::ptr::null());
            if !other.is_null() {
                PostMessageW(other, WM_SUMMON, 0, 0);
            }
            return;
        }

        let instance = GetModuleHandleW(std::ptr::null());
        for (class, pointer) in [(ORB_CLASS, IDC_HAND), (PANEL_CLASS, IDC_ARROW)] {
            let mut info: WNDCLASSW = std::mem::zeroed();
            info.lpfnWndProc = Some(window_proc);
            info.hInstance = instance;
            info.hCursor = LoadCursorW(std::ptr::null_mut(), pointer);
            info.lpszClassName = class;
            RegisterClassW(&info);
        }
        let create = |class, extra| {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | extra,
                class,
                w!("ITANA"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        // The orb never takes the keyboard away from what the user is doing.
        let orb = create(ORB_CLASS, WS_EX_NOACTIVATE);
        let panel = create(PANEL_CLASS, 0);
        if orb.is_null() || panel.is_null() {
            return;
        }

        let app = App::new(orb, panel);
        APP.with(|slot| *slot.borrow_mut() = Some(app));
        with_app(App::begin);

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        with_app(App::remove_tray);
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = match message {
        WM_TIMER if wparam == SAMPLE => with_app(App::sample),
        WM_TIMER => with_app(App::tick),
        WM_LBUTTONDOWN => with_app(|app| app.press(window)),
        WM_MOUSEMOVE => with_app(App::pointer_moved),
        WM_LBUTTONUP => with_app(|app| app.release(window)),
        WM_CAPTURECHANGED => with_app(App::capture_lost),
        WM_KEYDOWN => with_app(|app| app.key(wparam as u16)),
        WM_ACTIVATE if wparam & 0xffff == WA_INACTIVE as usize => with_app(|app| {
            if window == app.panel {
                app.close_panel();
            }
        }),
        WM_RBUTTONUP if with_app(|app| window == app.orb) == Some(true) => {
            with_app(|app| app.open_wherever(Page::Settings))
        }
        WM_TRAY => match lparam as u32 {
            WM_LBUTTONUP => with_app(|app| app.open_wherever(Page::Usage)),
            WM_RBUTTONUP => with_app(|app| app.open_wherever(Page::Settings)),
            _ => Some(()),
        },
        WM_QUOTA => with_app(App::take_quotas),
        WM_GAMES => with_app(App::take_games),
        WM_SUMMON => with_app(|app| app.open_wherever(Page::Usage)),
        WM_DISPLAYCHANGE => with_app(App::keep_on_screen),
        WM_DESTROY => {
            PostQuitMessage(0);
            Some(())
        }
        // Explorer restarted, or started after us at sign-in.
        _ if message == taskbar_created() => with_app(|app| app.update_tray(NIM_ADD, None)),
        _ => None,
    };
    match handled {
        Some(()) => 0,
        None => DefWindowProcW(window, message, wparam, lparam),
    }
}

fn taskbar_created() -> u32 {
    thread_local!(static ID: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    ID.with(|id| *id)
}

/// Reads one service's quota forever, on its own thread.
fn watch(service: Service, orb: isize, out: Sender<Reading>, wake: Receiver<()>) {
    let mut failures = 0u32;
    loop {
        // Read again each time, so edits to the settings file apply without a restart.
        let settings = Settings::load();
        let result = providers::read(service, &settings).result;
        failures = if result.is_ok() { 0 } else { failures + 1 };

        // After repeated failures, ask less often: the service may be limiting us.
        let mut wait = Duration::from_secs(settings.quota_minutes as u64 * 60) * failures.clamp(1, 4);
        if let Ok(limits) = &result {
            let now = quota::now();
            let next = limits.iter().filter_map(|limit| limit.resets_at).filter(|at| *at > now).min();
            if let Some(at) = next {
                wait = wait.min(Duration::from_secs((at - now) as u64 + 10));
            }
        }
        if out.send(Reading { service, result }).is_err() {
            return;
        }
        unsafe { PostMessageW(orb as HWND, WM_QUOTA, 0, 0) };
        if let Err(RecvTimeoutError::Disconnected) = wake.recv_timeout(wait) {
            return;
        }
        while wake.try_recv().is_ok() {}
    }
}

/// Runs the game modules forever, one at a time, on a thread of their own.
fn watch_games(orb: isize, out: Sender<GameNews>, wake: Receiver<()>) {
    let tell = |news| {
        let sent = out.send(news).is_ok();
        unsafe { PostMessageW(orb as HWND, WM_GAMES, 0, 0) };
        sent
    };
    let mut failures = 0u32;
    loop {
        let modules = games::folder().map(|folder| games::modules(&folder)).unwrap_or_default();
        let _ = tell(GameNews::Found(modules.clone()));
        let mut failed = false;
        for module in modules {
            let answer = games::read(&module);
            failed |= answer.problem.is_some();
            let _ = tell(GameNews::Answer(module, answer));
        }
        if !tell(GameNews::Finished) {
            return;
        }
        failures = if failed { failures + 1 } else { 0 };
        if let Err(RecvTimeoutError::Disconnected) = wake.recv_timeout(GAMES_EVERY * failures.clamp(1, 4)) {
            return;
        }
        while wake.try_recv().is_ok() {}
    }
}

impl App {
    fn new(orb: HWND, panel: HWND) -> App {
        let now = Instant::now();
        let settings = Settings::load();
        let (out, readings) = channel();
        let handle = orb as isize;
        let refresh = Service::ALL.map(|service| {
            let (sender, wake) = channel();
            let out = out.clone();
            std::thread::spawn(move || watch(service, handle, out, wake));
            sender
        });
        let (refresh_games, wake) = channel();
        let (out, game_news) = channel();
        let tell_games = out.clone();
        std::thread::spawn(move || watch_games(handle, out, wake));
        App {
            orb,
            panel,
            orb_surface: None,
            panel_surface: None,
            fonts: Fonts::load(),
            settings,
            sampler: Sampler::default(),
            cpu_name: stats::cpu_name(),
            gauges: Vec::new(),
            quotas: Default::default(),
            readings,
            refresh,
            refreshing: [true; 2],
            refresh_asked: now,
            games: Vec::new(),
            game_news,
            tell_games,
            refresh_games,
            refreshing_games: true,
            typing: None,
            games_asked: now,
            quota_minutes_changed: false,
            last_tick: now,
            pace: 0,
            scale: 1.0,
            position: (0, 0),
            drag: None,
            wave_time: 0.0,
            levels: [None; 3],
            color: render::RAM,
            tilt: 0.0,
            tilt_speed: 0.0,
            hover: 0.0,
            pressed: 0.0,
            dirty: true,
            panel_dirty: true,
            hovered: (None, None),
            panel_open: false,
            in_use: std::ptr::null_mut(),
            last_input: (0, 0, 0),
            panel_shown: 0.0,
            anchor: Anchor::Button,
            page: Page::Usage,
            page_shown: 1.0,
            panel_height: 0.0,
            autostart: false,
            autostart_eased: 0.0,
            hidden_eased: 0.0,
            started: now,
            swipe: EdgeSwipe::default(),
            away_since: None,
            visited: false,
            button_shown: 0.0,
            checked_desktop: None,
            covered: false,
            at_rest: false,
            icon: std::ptr::null_mut(),
            icon_percent: -1,
        }
    }

    fn begin(&mut self) {
        self.scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
        self.position = self.settings.position.unwrap_or_else(|| {
            // First run: the lower right corner, clear of the taskbar.
            let area = main_work_area();
            let side = self.px(ORB_SIZE) + self.px(16.0);
            (area.right - side, area.bottom - side)
        });
        self.keep_on_screen();
        if autostart_enabled() {
            // Follow the program if it was moved.
            set_autostart(true);
        }
        self.sample();
        self.update_tray(NIM_ADD, None);
        self.set_sampling();
        self.tick();
    }

    fn px(&self, size: f32) -> i32 {
        (size * self.scale).round() as i32
    }

    // ------------------------------------------------------------ data

    fn set_sampling(&self) {
        unsafe { SetTimer(self.orb, SAMPLE, self.settings.interval * 1000, None) };
    }

    fn sample(&mut self) {
        let sample = self.sampler.read();
        render::record(&mut self.gauges, &sample, &self.cpu_name);
        let percent = self.gauges[1].percent.round() as i32;
        if percent != self.icon_percent && self.icon_percent >= 0 {
            self.update_tray(NIM_MODIFY, None);
        }
        self.icon_percent = percent;
        self.check_countdowns();
        // The next frame, at most a few hundred milliseconds away, shows it.
        self.dirty = true;
        self.panel_dirty = true;
    }

    fn take_quotas(&mut self) {
        while let Ok(Reading { service, result }) = self.readings.try_recv() {
            self.refreshing[service.index()] = false;
            if let Ok(limits) = &result {
                let known = self.settings.alerted.clone();
                let alert_at = self.settings.alert_at as f32;
                let fresh = quota::new_alerts(service, limits, alert_at, &mut self.settings.alerted);
                if known != self.settings.alerted {
                    self.settings.save();
                }
                if !fresh.is_empty() {
                    let title = format!("{} quota is running low", service.name());
                    let lines: Vec<String> =
                        fresh.iter().map(|limit| format!("{}: {:.0}% left", limit.label, limit.left)).collect();
                    self.update_tray(NIM_MODIFY, Some((&title, &lines.join("\n"))));
                }
            }
            self.quotas[service.index()].apply(result, quota::now());
        }
        self.update_tray(NIM_MODIFY, None);
        self.dirty = true;
        self.panel_dirty = true;
    }

    fn take_games(&mut self) {
        while let Ok(news) = self.game_news.try_recv() {
            match news {
                GameNews::Found(files) => {
                    let mut old = std::mem::take(&mut self.games);
                    self.games = files
                        .into_iter()
                        .map(|file| match old.iter().position(|game| game.file == file) {
                            Some(index) => old.swap_remove(index),
                            None => Game::new(file),
                        })
                        .collect();
                    if self.games.is_empty() && self.page == Page::Games {
                        self.show_page(Page::Usage);
                    }
                }
                GameNews::Answer(file, answer) => {
                    let Some(game) = self.games.iter_mut().find(|game| game.file == file) else { continue };
                    game.apply(answer, quota::now());
                    let known = self.settings.alerted.clone();
                    let fresh =
                        if game.problem.is_none() { game.new_alerts(&mut self.settings.alerted) } else { Vec::new() };
                    let title = format!("{} energy is almost full", game.name);
                    if known != self.settings.alerted {
                        self.settings.save();
                    }
                    if !fresh.is_empty() {
                        self.update_tray(NIM_MODIFY, Some((&title, &fresh.join("\n"))));
                    }
                }
                GameNews::Finished => self.refreshing_games = false,
            }
        }
        self.panel_dirty = true;
        self.set_pace(LIVELY);
    }

    /// Shows what the user typed as soon as that window closes.
    fn read_games_after(&self, window: Option<std::process::Child>) {
        let refresh = self.refresh_games.clone();
        if let Some(mut window) = window {
            std::thread::spawn(move || {
                let _ = window.wait();
                let _ = refresh.send(());
            });
        }
    }

    fn key(&mut self, key: u16) {
        let Some(typing) = &mut self.typing else {
            if key == VK_ESCAPE {
                self.close_panel();
            }
            return;
        };
        match key {
            VK_0..=VK_9 => typing.digit((key - VK_0) as u8),
            VK_NUMPAD0..=VK_NUMPAD9 => typing.digit((key - VK_NUMPAD0) as u8),
            VK_BACK => drop(typing.text.pop()),
            VK_RETURN => self.save_minutes(),
            VK_ESCAPE => self.typing = None,
            _ => return,
        }
        self.panel_dirty = true;
        self.set_pace(LIVELY);
    }

    fn save_minutes(&mut self) {
        if let Some((typing, minutes)) = self.typing.take().and_then(|t| t.minutes().map(|m| (t, m))) {
            self.change_countdown(typing.file, Some(minutes), false);
        }
    }

    fn start_or_stop(&mut self, index: usize) {
        let Some(game) = self.games.get(index) else {
            return;
        };
        let (file, running) = (game.file.clone(), game.running(quota::now()) == Some(true));
        // Minutes that were typed but not saved count for the run that starts now.
        let typed = self.typing.take().filter(|typing| typing.file == file && !running);
        self.change_countdown(file, typed.and_then(|typing| typing.minutes()), true);
    }

    /// Only this module runs, not every game.
    fn change_countdown(&self, file: std::path::PathBuf, minutes: Option<u32>, press: bool) {
        let (tell, orb) = (self.tell_games.clone(), self.orb as isize);
        std::thread::spawn(move || {
            let answer = games::change(&file, minutes, press);
            if tell.send(GameNews::Answer(file, answer)).is_ok() {
                unsafe { PostMessageW(orb as HWND, WM_GAMES, 0, 0) };
            }
        });
    }

    fn check_countdowns(&mut self) {
        let known = self.settings.alerted.len();
        let now = quota::now();
        let mut ended = Vec::new();
        for game in &self.games {
            for label in game.just_ended(now, &mut self.settings.alerted) {
                ended.push((game.name.clone(), format!("{label} finished")));
            }
        }
        if known != self.settings.alerted.len() || !ended.is_empty() {
            self.settings.save();
        }
        for (name, text) in ended {
            self.update_tray(NIM_MODIFY, Some((&name, &text)));
        }
    }

    fn ask_games(&mut self, at_most_every: Duration) {
        if !self.refreshing_games && self.games_asked.elapsed() >= at_most_every {
            self.games_asked = Instant::now();
            self.refreshing_games = true;
            let _ = self.refresh_games.send(());
            self.panel_dirty = true;
        }
    }

    fn ask_refresh(&mut self, at_most_every: Duration) {
        if self.refresh_asked.elapsed() < at_most_every {
            return;
        }
        self.refresh_asked = Instant::now();
        for (refreshing, sender) in self.refreshing.iter_mut().zip(&self.refresh) {
            *refreshing = true;
            let _ = sender.send(());
        }
        self.panel_dirty = true;
    }

    /// Restarts the wait between quota readings, once the user is done stepping through values.
    fn apply_quota_minutes(&mut self) {
        if std::mem::take(&mut self.quota_minutes_changed) {
            self.ask_refresh(Duration::ZERO);
        }
    }

    fn rows(&self) -> Rows {
        Rows::of(&self.gauges, &self.quotas, &self.games)
    }

    // ------------------------------------------------------------ frames

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.12);
        self.last_tick = now;

        if self.checked_desktop.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            self.checked_desktop = Some(now);
            self.look_at_desktop();
        }

        let hidden_mode = self.settings.mode == Mode::Edge;
        let mouse = cursor();
        let buttons = mouse_buttons();
        let input = (last_input_time(), mouse.x, mouse.y);
        let before = std::mem::replace(&mut self.last_input, input);
        // Input that didn't move the mouse: a button, the wheel or a key.
        let acted = input.0 != before.0 && (input.1, input.2) == (before.1, before.2);
        if self.panel_open && (self.used_elsewhere(mouse, buttons.pressed) || acted && self.used_admin_app(mouse)) {
            self.close_panel();
        }
        if hidden_mode {
            self.watch_edge(mouse, buttons.left_held);
        }
        let fading = approach(&mut self.button_shown, if hidden_mode { 0.0 } else { 1.0 }, dt * 11.0);
        let visible = !self.covered && self.button_shown > 0.0;

        let half = self.px(ORB_SIZE) / 2;
        let (dx, dy) = (mouse.x - self.position.0 - half, mouse.y - self.position.1 - half);
        let distance = (dx as f32).hypot(dy as f32);
        let over = visible && self.drag.is_none() && distance <= ORB_RADIUS * self.scale;

        let mut busy = fading;
        busy |= approach(&mut self.hover, if over { 1.0 } else { 0.0 }, dt * 12.0);
        busy |= approach(&mut self.pressed, if self.drag.is_some() { 1.0 } else { 0.0 }, dt * 18.0);
        // Readings change every second. They glide at the calm pace, which costs less.
        let mut gliding = false;
        for (index, level) in self.levels.iter_mut().enumerate() {
            match self.gauges.get(index).map(|gauge| gauge.percent) {
                Some(target) => gliding |= approach_within(level.get_or_insert(0.0), target, dt * 7.0, 0.3),
                None => *level = None,
            }
        }
        let color = render::heat(render::RAM, self.levels[1].unwrap_or(0.0));
        for (value, target) in self.color.iter_mut().zip(color) {
            gliding |= approach(value, target, dt * 5.0);
        }
        // The surface behaves like a damped spring, so it sloshes after a drag.
        self.tilt_speed += (-self.tilt * 90.0 - self.tilt_speed * 5.0) * dt;
        self.tilt = (self.tilt + self.tilt_speed * dt).clamp(-0.7, 0.7);
        busy |= self.tilt.abs() > 0.01 || self.tilt_speed.abs() > 0.1 || self.drag.is_some();

        busy |= approach(&mut self.hidden_eased, if hidden_mode { 1.0 } else { 0.0 }, dt * 16.0);
        busy |= approach(&mut self.autostart_eased, if self.autostart { 1.0 } else { 0.0 }, dt * 16.0);
        let opening = self.animate_panel(dt);
        if !visible {
            if self.orb_surface.take().is_some() {
                unsafe { ShowWindow(self.orb, SW_HIDE) };
            }
            self.dirty = true;
        } else if !self.at_rest || busy || gliding || self.dirty {
            if !self.at_rest {
                // Wrapping keeps the wave arithmetic precise after days of running.
                self.wave_time = (self.wave_time + dt) % 3600.0;
            }
            self.dirty = false;
            self.draw_orb();
        }
        if self.panel_shown > 0.0 {
            let (local, rows) = (self.local(mouse), self.rows());
            let limit = match self.page {
                Page::Usage => render::limit_at(rows, local),
                Page::Games => render::game_row_at(rows, local),
                Page::Settings => None,
            };
            let hovered = (render::action_at(self.page, rows, local), limit);
            if busy || opening || self.panel_dirty || hovered != self.hovered {
                self.hovered = hovered;
                self.panel_dirty = false;
                self.draw_panel(mouse);
            }
        }

        let pace = if (visible || self.panel_shown > 0.0) && (busy || opening) {
            LIVELY
        } else if hidden_mode && !self.covered {
            WATCHING_EDGE
        } else if self.panel_open || (visible && (!self.at_rest || gliding)) {
            CALM
        } else if visible {
            // Still ticks, to notice the mouse, a full-screen app ending or an unlock.
            RESTING
        } else {
            STILL
        };
        self.set_pace(pace);
    }

    fn set_pace(&mut self, pace: u32) {
        if pace != self.pace {
            self.pace = pace;
            unsafe { SetTimer(self.orb, FRAME, pace, None) };
        }
    }

    fn draw_orb(&mut self) {
        let dpi = unsafe { GetDpiForWindow(self.orb) };
        if dpi > 0 {
            self.scale = dpi as f32 / 96.0;
        }
        let side = self.px(ORB_SIZE).max(1) as u32;
        let Some(surface) = Surface::fit(&mut self.orb_surface, side, side) else {
            return;
        };
        let frame = OrbFrame {
            time: self.wave_time,
            levels: self.levels,
            color: self.color,
            tilt: self.tilt,
            hover: self.hover,
            pressed: self.pressed,
            quota: [0, 1].map(|i| self.quotas[i].tightest()),
            alert_at: self.settings.alert_at as f32,
        };
        render::orb(&mut surface.pixmap, &self.fonts, &frame, self.scale);
        surface.present(self.orb, self.position, self.button_shown);
    }

    // ------------------------------------------------------------ panel

    fn open_panel(&mut self, anchor: Anchor, page: Page) {
        if self.panel_shown == 0.0 {
            self.page = page;
            self.page_shown = 1.0;
            self.panel_height = render::panel_size(page, self.rows()).1;
        } else {
            self.show_page(page);
        }
        self.anchor = anchor;
        self.panel_open = true;
        self.away_since = None;
        self.visited = false;
        self.autostart = autostart_enabled();
        self.ask_refresh(Duration::from_secs(60));
        if self.games.is_empty() {
            // Only looks into the folder, in case the first game was just added.
            self.ask_games(Duration::from_secs(2));
        }
        self.panel_dirty = true;
        self.in_use = unsafe { GetForegroundWindow() };
        // Forget the click that opened the panel, so it doesn't count as one outside it.
        mouse_buttons();
        // Puts the panel on screen now: a window must be visible before it can take the focus.
        self.tick();
    }

    /// Takes the keyboard, so Esc works and a click elsewhere closes the panel. Only for a
    /// panel the user clicked for: a slide along the edge must not interrupt their typing.
    fn focus_panel(&self) {
        unsafe { SetForegroundWindow(self.panel) };
    }

    /// Whether the user has clicked outside the panel or switched to another window. A panel
    /// that slid out has no focus to lose, so Windows doesn't tell us.
    fn used_elsewhere(&mut self, mouse: POINT, pressed: bool) -> bool {
        unsafe {
            let under = WindowFromPoint(mouse);
            // A click on the orb closes the panel by itself.
            if pressed && under != self.panel && under != self.orb {
                return true;
            }
            let now = GetForegroundWindow();
            if now == self.panel {
                // From here on, going back to the first window is leaving the panel too.
                self.in_use = now;
            }
            !now.is_null() && now != self.in_use
        }
    }

    /// Whether the user has just done something in a program that runs as administrator.
    /// Windows hides mouse buttons used there from normal programs, so `used_elsewhere` can't
    /// see them. That there was input is all we can know.
    fn used_admin_app(&self, mouse: POINT) -> bool {
        let (x, y, width, height) = self.panel_place();
        let on_panel = (x..x + width).contains(&mouse.x) && (y..y + height).contains(&mouse.y);
        // Pushing against the edge is input without a move as well.
        self.panel_shown == 1.0
            && !on_panel
            && !at_edge(self.settings.side, mouse)
            && runs_as_admin(unsafe { GetForegroundWindow() })
    }

    fn show_page(&mut self, page: Page) {
        self.typing = None;
        if self.page != page {
            self.page = page;
            self.page_shown = 0.0;
            self.apply_quota_minutes();
            self.set_pace(LIVELY);
        }
    }

    fn close_panel(&mut self) {
        self.typing = None;
        self.panel_open = false;
        self.apply_quota_minutes();
        self.set_pace(LIVELY);
    }

    fn animate_panel(&mut self, dt: f32) -> bool {
        let step = dt / OPENING;
        let before = self.panel_shown;
        self.panel_shown =
            if self.panel_open && !self.covered { (before + step).min(1.0) } else { (before - step * 1.5).max(0.0) };
        if before > 0.0 && self.panel_shown == 0.0 {
            unsafe { ShowWindow(self.panel, SW_HIDE) };
            self.panel_surface = None;
        }
        let height = render::panel_size(self.page, self.rows()).1;
        let resizing = approach_within(&mut self.panel_height, height, dt * 18.0, 0.4);
        let turning = approach(&mut self.page_shown, 1.0, dt * 12.0);
        before != self.panel_shown || (self.panel_shown > 0.0 && (resizing || turning))
    }

    /// Beside the button on whichever side has room, or against the right screen edge.
    fn panel_place(&self) -> (i32, i32, i32, i32) {
        let width = render::panel_size(self.page, self.rows()).0;
        let (width, height) = (self.px(width), self.px(self.panel_height));
        let side = self.px(ORB_SIZE);
        let margin = self.px(PANEL_MARGIN);
        let (cx, cy) = match self.anchor {
            Anchor::Button => (self.position.0 + side / 2, self.position.1 + side / 2),
            Anchor::Edge(_, x, y) => (x, y),
        };
        let area = work_area(cx, cy);
        let x = match self.anchor {
            Anchor::Button => {
                // The shadow margins of both windows may overlap.
                let overlap = margin - self.px(4.0);
                let right = self.position.0 + side - overlap;
                if right + width - margin <= area.right {
                    right
                } else {
                    (self.position.0 - width + overlap).max(area.left - margin)
                }
            }
            Anchor::Edge(side, ..) => {
                let out = ((1.0 - self.panel_shown).powi(3) * width as f32) as i32;
                match side {
                    Side::Left => area.left - margin + self.px(10.0) - out,
                    Side::Right => area.right - width + margin - self.px(10.0) + out,
                }
            }
        };
        let lowest = area.bottom - height + margin / 2;
        (x, (cy - height / 2).min(lowest).max(area.top - margin / 2), width, height)
    }

    fn local(&self, mouse: POINT) -> (f32, f32) {
        let (x, y, ..) = self.panel_place();
        ((mouse.x - x) as f32 / self.scale, (mouse.y - y) as f32 / self.scale)
    }

    fn draw_panel(&mut self, mouse: POINT) {
        let (x, y, width, height) = self.panel_place();
        let mouse = Some(self.local(mouse));
        let Some(surface) = Surface::fit(&mut self.panel_surface, width as u32, height as u32) else {
            return;
        };
        let view = PanelView {
            page: self.page,
            page_shown: self.page_shown,
            height: self.panel_height,
            gauges: &self.gauges,
            mode: self.settings.mode,
            side: self.settings.side,
            hidden: self.hidden_eased,
            autostart: self.autostart_eased,
            interval: self.settings.interval,
            quota_minutes: self.settings.quota_minutes,
            alert_at: self.settings.alert_at as f32,
            close_after: self.settings.close_after,
            quotas: &self.quotas,
            refreshing: self.refreshing.contains(&true),
            games: &self.games,
            refreshing_games: self.refreshing_games,
            typing: self.typing.as_ref(),
            now: quota::now(),
            mouse,
        };
        let shown = self.panel_shown;
        // From the edge the panel slides out whole. From the button it grows.
        if shown >= 1.0 || self.anchor != Anchor::Button {
            render::panel(&mut surface.pixmap, &self.fonts, &view, self.scale);
        } else if let Some(mut flat) = Pixmap::new(width as u32, height as u32) {
            render::panel(&mut flat, &self.fonts, &view, self.scale);
            let eased = 1.0 - (1.0 - shown).powi(3);
            let anchor_x = if x > self.position.0 { 0.0 } else { width as f32 };
            let center = self.position.1 as f32 + ORB_SIZE * self.scale / 2.0;
            render::zoomed(&flat, &mut surface.pixmap, 0.86 + 0.14 * eased, (anchor_x, center - y as f32));
        }
        surface.present(self.panel, (x, y), shown);
    }

    // ------------------------------------------------------------ mouse

    fn press(&mut self, window: HWND) {
        if window == self.orb {
            self.drag = Some(Drag { grab: cursor(), origin: self.position, moved: false });
            unsafe { SetCapture(self.orb) };
            self.set_pace(LIVELY);
        }
    }

    fn pointer_moved(&mut self) {
        let mouse = cursor();
        let threshold = self.px(4.0);
        if let Some(drag) = &mut self.drag {
            let (dx, dy) = (mouse.x - drag.grab.x, mouse.y - drag.grab.y);
            drag.moved |= dx.abs() > threshold || dy.abs() > threshold;
            if drag.moved {
                let x = drag.origin.0 + dx;
                self.tilt_speed += (x - self.position.0) as f32 / self.scale * 0.05;
                self.position = (x, drag.origin.1 + dy);
            }
        } else if self.pace > LIVELY && self.last_tick.elapsed() >= Duration::from_millis(LIVELY as u64) {
            // Respond to the mouse at once instead of at the next slow frame.
            self.tick();
        }
    }

    fn release(&mut self, window: HWND) {
        if window == self.panel {
            if let Some(action) = render::action_at(self.page, self.rows(), self.local(cursor())) {
                self.act(action);
            }
            return;
        }
        let Some(drag) = self.drag.take() else {
            return;
        };
        unsafe { ReleaseCapture() };
        if drag.moved {
            self.settle();
        } else if self.panel_open {
            self.close_panel();
        } else {
            self.open_panel(Anchor::Button, Page::Usage);
            self.focus_panel();
        }
    }

    fn capture_lost(&mut self) {
        if self.drag.take().is_some_and(|drag| drag.moved) {
            self.settle();
        }
    }

    fn settle(&mut self) {
        self.keep_on_screen();
        self.settings.position = Some(self.position);
        self.settings.save();
    }

    fn keep_on_screen(&mut self) {
        let side = self.px(ORB_SIZE);
        let area = work_area(self.position.0 + side / 2, self.position.1 + side / 2);
        // The window has an empty border, so the visible orb can touch the screen edge.
        let border = self.px(ORB_SIZE / 2.0 - ORB_RADIUS);
        let fit = |at: i32, low: i32, high: i32| at.min(high - side + border).max(low - border);
        self.position = (fit(self.position.0, area.left, area.right), fit(self.position.1, area.top, area.bottom));
        self.dirty = true;
    }

    // ------------------------------------------------------------ hidden mode

    fn watch_edge(&mut self, mouse: POINT, held: bool) {
        let time = self.started.elapsed().as_secs_f64() as f32;
        // With a button held down it is a drag or a selection, not our gesture.
        let sliding = !held && !self.covered && at_edge(self.settings.side, mouse);
        if self.swipe.update(sliding, mouse.y as f32 / self.scale, time) && !self.panel_open {
            self.open_panel(Anchor::Edge(self.settings.side, mouse.x, mouse.y), Page::Usage);
        }
        // The settings page, and minutes being typed, stay until the user closes the panel or
        // clicks elsewhere.
        let side = match self.anchor {
            Anchor::Edge(side, ..) if self.panel_open && self.page != Page::Settings && self.typing.is_none() => side,
            _ => {
                self.away_since = None;
                return;
            }
        };
        let (x, y, width, height) = self.panel_place();
        let near = if side == Side::Left { mouse.x < x + width } else { mouse.x > x };
        if near && mouse.y > y && mouse.y < y + height {
            self.visited = true;
            self.away_since = None;
        } else if self.visited {
            let since = *self.away_since.get_or_insert_with(Instant::now);
            if since.elapsed().as_secs() >= self.settings.close_after as u64 {
                self.close_panel();
            }
        }
    }

    /// Opens the panel from the tray icon, or because the program was started again.
    fn open_wherever(&mut self, page: Page) {
        let anchor = if self.panel_open {
            self.anchor
        } else if self.settings.mode == Mode::Edge {
            let area = main_work_area();
            let side = self.settings.side;
            let x = if side == Side::Left { area.left } else { area.right - 1 };
            Anchor::Edge(side, x, (area.top + area.bottom) / 2)
        } else {
            self.keep_on_screen();
            Anchor::Button
        };
        self.open_panel(anchor, page);
        self.focus_panel();
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Hide => self.close_panel(),
            Action::OpenSettings => self.show_page(Page::Settings),
            Action::Back => self.show_page(Page::Usage),
            Action::SetMode(mode) => {
                // The panel stays where it is, so the settings don't jump away from the mouse.
                self.settings.mode = mode;
                self.settings.save();
                self.keep_on_screen();
            }
            Action::SetSide(side) => {
                self.settings.side = side;
                self.settings.save();
            }
            Action::ToggleAutostart => {
                set_autostart(!self.autostart);
                self.autostart = autostart_enabled();
            }
            Action::RefreshQuota => self.ask_refresh(Duration::from_secs(10)),
            Action::OpenGames => {
                // Someone who has just signed in wants to see the result.
                let signed_out = self.games.iter().any(|game| game.login);
                self.ask_games(if signed_out { Duration::from_secs(10) } else { Duration::from_secs(5 * 60) });
                self.show_page(Page::Games);
            }
            Action::RefreshGames => self.ask_games(Duration::from_secs(60)),
            Action::SignIn(index) => {
                let window = self.games.get(index).and_then(|game| games::sign_in(&game.file));
                self.read_games_after(window);
            }
            Action::Edit(index) if self.games.get(index).is_some_and(|game| game.running(0).is_some()) => {
                let file = self.games[index].file.clone();
                if self.typing.as_ref().is_some_and(|typing| typing.file == file) {
                    self.save_minutes();
                } else {
                    self.typing = Some(Typing { file, text: String::new() });
                    self.focus_panel();
                }
            }
            Action::Edit(index) => {
                let window = self.games.get(index).and_then(|game| games::edit(&game.file));
                self.read_games_after(window);
            }
            Action::StartStop(index) => self.start_or_stop(index),
            Action::Less(choice) => self.step(choice, false),
            Action::More(choice) => self.step(choice, true),
            Action::Quit => unsafe { PostQuitMessage(0) },
        }
        self.panel_dirty = true;
        self.set_pace(LIVELY);
    }

    /// Moves a setting to its next lower or higher choice.
    fn step(&mut self, choice: Choice, up: bool) {
        let (value, choices) = match choice {
            Choice::Interval => (&mut self.settings.interval, &INTERVALS[..]),
            Choice::QuotaMinutes => (&mut self.settings.quota_minutes, &QUOTA_MINUTES[..]),
            Choice::Alert => (&mut self.settings.alert_at, &ALERTS[..]),
            Choice::CloseAfter => (&mut self.settings.close_after, &CLOSE_AFTER[..]),
        };
        let next = if up { choices.iter().find(|c| **c > *value) } else { choices.iter().rev().find(|c| **c < *value) };
        let Some(next) = next else {
            return;
        };
        *value = *next;
        self.settings.save();
        match choice {
            Choice::Interval => {
                // The chart has one time scale, so old readings can't stay on it.
                self.gauges.iter_mut().for_each(|gauge| gauge.history.clear());
                self.set_sampling();
            }
            Choice::QuotaMinutes => self.quota_minutes_changed = true,
            Choice::Alert | Choice::CloseAfter => {}
        }
    }

    // ------------------------------------------------------------ surroundings

    /// Hides from full-screen apps, and stops the waves when nobody would see them or the
    /// laptop runs on its battery.
    fn look_at_desktop(&mut self) {
        unsafe {
            let side = self.px(ORB_SIZE) / 2;
            let (x, y) = if self.settings.mode == Mode::Edge {
                let mouse = cursor();
                (mouse.x, mouse.y)
            } else {
                (self.position.0 + side, self.position.1 + side)
            };
            self.covered = fullscreen_app_on(x, y);

            let mut animations: i32 = 1;
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animations).cast(), 0);
            let mut power: SYSTEM_POWER_STATUS = std::mem::zeroed();
            let saving =
                GetSystemPowerStatus(&mut power) != 0 && (power.SystemStatusFlag == 1 || power.ACLineStatus == 0);
            let mut presence = 0;
            let away = SHQueryUserNotificationState(&mut presence) == 0 && presence == QUNS_NOT_PRESENT;
            self.at_rest = animations == 0 || saving || away;

            // Other always-on-top windows can climb over the orb.
            if !self.panel_open {
                SetWindowPos(self.orb, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    // ------------------------------------------------------------ tray

    fn remove_tray(&mut self) {
        self.update_tray(NIM_DELETE, None);
        unsafe { DestroyIcon(self.icon) };
        self.icon = std::ptr::null_mut();
    }

    fn update_tray(&mut self, action: u32, balloon: Option<(&str, &str)>) {
        let percent = self.gauges[1].percent;
        unsafe {
            let old = self.icon;
            if action != NIM_DELETE {
                let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
                if let Some(icon) = render::tray(size, percent).and_then(|p| icon_from(&p)) {
                    self.icon = icon;
                }
            }
            let mut data: NOTIFYICONDATAW = std::mem::zeroed();
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.orb;
            data.uID = 1;
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            data.uCallbackMessage = WM_TRAY;
            data.hIcon = self.icon;
            let mut tip = format!("RAM {percent:.0}% used");
            for service in Service::ALL {
                if let Some(left) = self.quotas[service.index()].tightest() {
                    tip += &format!("\n{} {left:.0}% left", service.name());
                }
            }
            write_wide(&mut data.szTip, &tip);
            if let Some((title, text)) = balloon {
                data.uFlags |= NIF_INFO;
                data.dwInfoFlags = NIIF_WARNING;
                write_wide(&mut data.szInfoTitle, title);
                write_wide(&mut data.szInfo, text);
            }
            Shell_NotifyIconW(action, &data);
            if action != NIM_DELETE && old != self.icon && !old.is_null() {
                DestroyIcon(old);
            }
        }
    }
}

// ---------------------------------------------------------------- helpers

/// Moves `value` towards `target` and returns true while there is still a way to go.
fn approach(value: &mut f32, target: f32, step: f32) -> bool {
    approach_within(value, target, step, 0.004)
}

fn approach_within(value: &mut f32, target: f32, step: f32, close: f32) -> bool {
    if (*value - target).abs() <= close {
        *value = target;
        return false;
    }
    *value += (target - *value) * (1.0 - (-step).exp());
    true
}

fn cursor() -> POINT {
    let mut point = POINT { x: 0, y: 0 };
    // Fails on the lock screen. Then no window should think the mouse is on it.
    if unsafe { GetCursorPos(&mut point) } == 0 {
        point = POINT { x: i32::MIN / 4, y: i32::MIN / 4 };
    }
    point
}

struct Buttons {
    left_held: bool,
    /// A button is down, or was clicked since the last call.
    pressed: bool,
}

fn mouse_buttons() -> Buttons {
    let [left, right, middle] = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|key| unsafe { GetAsyncKeyState(key as i32) });
    Buttons { left_held: left < 0, pressed: left != 0 || right != 0 || middle != 0 }
}

/// In milliseconds since Windows started. Changes with every input, in any program.
fn last_input_time() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}

fn runs_as_admin(window: HWND) -> bool {
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, &mut id);
        if id == 0 || id == GetCurrentProcessId() {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            // Protected, as some games are.
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut token = std::ptr::null_mut();
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let known = if OpenProcessToken(process, TOKEN_QUERY, &mut token) != 0 {
            let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
            let known = GetTokenInformation(token, TokenElevation, (&raw mut elevation).cast(), size, &mut 0) != 0;
            CloseHandle(token);
            known
        } else {
            false
        };
        CloseHandle(process);
        !known || elevation.TokenIsElevated != 0
    }
}

fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        info
    }
}

fn work_area(x: i32, y: i32) -> RECT {
    monitor_info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) }).rcWork
}

fn main_work_area() -> RECT {
    monitor_info(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }).rcWork
}

/// True at this screen edge, unless another screen continues beyond it.
fn at_edge(side: Side, point: POINT) -> bool {
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONULL);
        if monitor.is_null() {
            return false;
        }
        let screen = monitor_info(monitor).rcMonitor;
        let (touching, beyond) = match side {
            Side::Left => (point.x <= screen.left + 2, screen.left - 8),
            Side::Right => (point.x >= screen.right - 3, screen.right + 8),
        };
        touching && MonitorFromPoint(POINT { x: beyond, y: point.y }, MONITOR_DEFAULTTONULL).is_null()
    }
}

/// Whether the window in use is a borderless one that fills the screen at this point.
fn fullscreen_app_on(x: i32, y: i32) -> bool {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }
        let mut class = [0u16; 32];
        let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        if class == "Progman" || class == "WorkerW" || class.starts_with("Itana") {
            return false;
        }
        if GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if monitor != MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) {
            return false;
        }
        let screen = monitor_info(monitor).rcMonitor;
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(window, &mut rect);
        IsWindowVisible(window) != 0
            && rect.left <= screen.left
            && rect.top <= screen.top
            && rect.right >= screen.right
            && rect.bottom >= screen.bottom
    }
}

fn autostart_enabled() -> bool {
    let none = std::ptr::null_mut();
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, none, none.cast(), none.cast()) == 0 }
}

fn set_autostart(on: bool) {
    unsafe {
        if !on {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
        } else if let Ok(program) = std::env::current_exe() {
            let command: Vec<u16> = format!("\"{}\"", program.display()).encode_utf16().chain([0]).collect();
            let bytes = (command.len() * 2) as u32;
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ, command.as_ptr().cast(), bytes);
        }
    }
}

/// The rest of the target must be zero already, so the text stays terminated.
fn write_wide(target: &mut [u16], text: &str) {
    let room = target.len() - 1;
    for (slot, unit) in target[..room].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

/// Windows wants blue first, tiny-skia writes red first.
fn copy_as_bgra(pixmap: &Pixmap, target: &mut [u8]) {
    for (to, from) in target.chunks_exact_mut(4).zip(pixmap.data().chunks_exact(4)) {
        to.copy_from_slice(&[from[2], from[1], from[0], from[3]]);
    }
}

fn icon_from(pixmap: &Pixmap) -> Option<HICON> {
    let size = pixmap.width() as i32;
    let mut pixels = vec![0u8; pixmap.data().len()];
    copy_as_bgra(pixmap, &mut pixels);
    // Icons take plain alpha, not premultiplied.
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = pixel[3] as u32;
        if alpha > 0 {
            for channel in &mut pixel[..3] {
                *channel = (*channel as u32 * 255 / alpha).min(255) as u8;
            }
        }
    }
    let mask = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
    unsafe {
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: CreateBitmap(size, size, 1, 1, mask.as_ptr().cast()),
            hbmColor: CreateBitmap(size, size, 1, 32, pixels.as_ptr().cast()),
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(info.hbmMask);
        DeleteObject(info.hbmColor);
        (!icon.is_null()).then_some(icon)
    }
}

/// A picture we draw into, and the Windows bitmap it is shown from.
struct Surface {
    pixmap: Pixmap,
    context: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
}

impl Surface {
    /// Returns the surface in `slot`, replacing it if the size has changed.
    fn fit(slot: &mut Option<Surface>, width: u32, height: u32) -> Option<&mut Surface> {
        let fits = |s: &Surface| s.pixmap.width() == width && s.pixmap.height() == height;
        if !slot.as_ref().is_some_and(fits) {
            *slot = Surface::new(width, height);
        }
        slot.as_mut()
    }

    fn new(width: u32, height: u32) -> Option<Surface> {
        let pixmap = Pixmap::new(width, height)?;
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width as i32;
            info.bmiHeader.biHeight = -(height as i32);
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let context = CreateCompatibleDC(std::ptr::null_mut());
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(context, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(context);
                return None;
            }
            let previous = SelectObject(context, bitmap);
            Some(Surface { pixmap, context, bitmap, previous, bits: bits.cast() })
        }
    }

    fn present(&mut self, window: HWND, at: (i32, i32), opacity: f32) {
        unsafe {
            GdiFlush();
            // SAFETY: the bitmap was made with the pixmap's size, 4 bytes a pixel.
            let target = std::slice::from_raw_parts_mut(self.bits, self.pixmap.data().len());
            copy_as_bgra(&self.pixmap, target);
            let position = POINT { x: at.0, y: at.1 };
            let size = SIZE { cx: self.pixmap.width() as i32, cy: self.pixmap.height() as i32 };
            let source = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let none = std::ptr::null_mut();
            UpdateLayeredWindow(window, none, &position, &size, self.context, &source, 0, &blend, ULW_ALPHA);
            if IsWindowVisible(window) == 0 {
                ShowWindow(window, SW_SHOWNOACTIVATE);
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.context, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.context);
        }
    }
}
