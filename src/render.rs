//! Draws the orb, the panel and the tray icon into plain pixel buffers.

use crate::config::{Mode, Side};
use crate::games::{Game, Typing, MAX_GAMES};
use crate::quota::{ago, until, Service, ServiceState};
use crate::stats::Sample;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Shader, Stroke,
    Transform,
};

/// Unscaled sizes, in pixels at 100% display scaling.
pub const ORB_SIZE: f32 = 104.0;
pub const ORB_RADIUS: f32 = 42.0;
const RING_RADIUS: f32 = 39.0;
const RING_WIDTH: f32 = 4.5;
const LIQUID_RADIUS: f32 = 33.5;

pub const PANEL_WIDTH: f32 = 268.0;
pub const PANEL_MARGIN: f32 = 18.0;
const PAD: f32 = 18.0;
const ROW: f32 = 78.0;
const CHART_TOP: f32 = 19.0;
const CHART_HEIGHT: f32 = 28.0;
const FOOTER: f32 = 32.0;
const SETTINGS_HEIGHT: f32 = 410.0;
/// The quota part of the panel.
const HEADER: f32 = 24.0;
const LIMIT: f32 = 36.0;
const GAP: f32 = 12.0;

/// Readings kept for the charts.
pub const HISTORY: usize = 60;
/// Use at or above this percentage turns red.
pub const HIGH: f32 = 90.0;

type Rgb = [f32; 3];

const WHITE: Rgb = [1.0; 3];
const MUTED: Rgb = [0.66, 0.68, 0.75];
const RED: Rgb = [1.0, 0.30, 0.38];
pub const CPU: Rgb = [0.30, 0.62, 1.0];
pub const RAM: Rgb = [0.60, 0.42, 0.96];
pub const GPU: Rgb = [0.60, 0.82, 0.26];
const ON: Rgb = [0.12, 0.73, 0.57];

fn service_color(service: Service) -> Rgb {
    match service {
        Service::Claude => [0.89, 0.48, 0.34],
        Service::ChatGpt => [0.12, 0.73, 0.57],
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub fn heat(color: Rgb, percent: f32) -> Rgb {
    if percent >= HIGH {
        RED
    } else {
        color
    }
}

fn paint(color: Rgb, alpha: f32) -> Paint<'static> {
    let [r, g, b] = color.map(|c| c.clamp(0.0, 1.0));
    Paint {
        shader: Shader::SolidColor(Color::from_rgba(r, g, b, alpha.clamp(0.0, 1.0)).unwrap_or(Color::TRANSPARENT)),
        anti_alias: true,
        ..Paint::default()
    }
}

// ---------------------------------------------------------------- gauges

/// One row of the panel.
#[derive(Clone, Debug)]
pub struct Gauge {
    pub title: String,
    pub color: Rgb,
    pub percent: f32,
    pub detail: String,
    pub amount: String,
    /// Oldest first.
    pub history: Vec<f32>,
}

/// Updates the rows with a new reading: CPU, RAM, then each GPU.
pub fn record(gauges: &mut Vec<Gauge>, sample: &Sample, cpu_name: &str) {
    let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    let count = 2 + sample.gpus.len();
    gauges.truncate(count);
    for index in 0..count {
        let of = |used: u64, total: u64| format!("{:.1} / {:.1} GB", gb(used), gb(total));
        let (title, color, percent, detail, amount) = match index {
            0 => ("CPU".into(), CPU, sample.cpu, cpu_name.to_string(), String::new()),
            1 => {
                let free = format!("{:.1} GB free", gb(sample.ram_total - sample.ram_used));
                let percent = sample.ram_used as f32 / sample.ram_total.max(1) as f32 * 100.0;
                ("RAM".into(), RAM, percent, free, of(sample.ram_used, sample.ram_total))
            }
            _ => {
                let gpu = &sample.gpus[index - 2];
                let title = if gpu.maker.is_empty() { "GPU".into() } else { format!("GPU ({})", gpu.maker) };
                let own = gpu.memory_total > 0;
                let amount = if own { of(gpu.memory_used, gpu.memory_total) } else { String::new() };
                (title, GPU, gpu.load, gpu.name.clone(), amount)
            }
        };
        if gauges.len() == index {
            gauges.push(Gauge { title, color, percent, detail, amount, history: Vec::with_capacity(HISTORY + 1) });
        } else {
            let gauge = &mut gauges[index];
            (gauge.title, gauge.color, gauge.percent, gauge.detail, gauge.amount) =
                (title, color, percent, detail, amount);
        }
        let history = &mut gauges[index].history;
        history.push(percent);
        if history.len() > HISTORY {
            history.remove(0);
        }
    }
}

// ---------------------------------------------------------------- text

struct Glyph {
    outline: Option<Path>,
    advance: f32,
}

/// The outlines of the plain ASCII characters, for a size of 1 pixel. Holding on to these
/// takes a few dozen kilobytes, where the font files take megabytes.
pub struct Fonts {
    regular: Vec<Glyph>,
    bold: Vec<Glyph>,
}

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Bold,
}

struct Outline(PathBuilder, f32);

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x * self.1, -y * self.1);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x * self.1, -y * self.1);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let s = self.1;
        self.0.quad_to(x1 * s, -y1 * s, x * s, -y * s);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let s = self.1;
        self.0.cubic_to(x1 * s, -y1 * s, x2 * s, -y2 * s, x * s, -y * s);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

impl Fonts {
    pub fn load() -> Fonts {
        Fonts { regular: glyphs(&["segoeui.ttf", "arial.ttf"]), bold: glyphs(&["seguisb.ttf", "arialbd.ttf"]) }
    }

    fn glyphs(&self, weight: Weight) -> &[Glyph] {
        match weight {
            Weight::Regular => &self.regular,
            Weight::Bold => &self.bold,
        }
    }

    fn glyph(&self, weight: Weight, ch: char) -> Option<&Glyph> {
        let glyphs = self.glyphs(weight);
        glyphs.get((ch as usize).wrapping_sub(32)).or_else(|| glyphs.get('?' as usize - 32))
    }

    fn width(&self, weight: Weight, text: &str, size: f32) -> f32 {
        text.chars().filter_map(|ch| self.glyph(weight, ch)).map(|glyph| glyph.advance * size).sum()
    }
}

fn glyphs(files: &[&str]) -> Vec<Glyph> {
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let Some(data) = files.iter().find_map(|file| std::fs::read(format!("{windows}\\Fonts\\{file}")).ok()) else {
        return Vec::new();
    };
    let Ok(face) = ttf_parser::Face::parse(&data, 0) else {
        return Vec::new();
    };
    // Large units first and a rescale when drawing: tiny paths would round to nothing.
    let scale = 1.0 / face.units_per_em() as f32;
    (' '..='~')
        .map(|ch| {
            let id = face.glyph_index(ch).unwrap_or_default();
            let mut outline = Outline(PathBuilder::new(), scale);
            face.outline_glyph(id, &mut outline);
            let advance = face.glyph_hor_advance(id).unwrap_or(0) as f32 * scale;
            Glyph { outline: outline.0.finish(), advance }
        })
        .collect()
}

struct Canvas<'a> {
    pixmap: &'a mut Pixmap,
    fonts: &'a Fonts,
    view: Transform,
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Canvas<'_> {
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, text: &str, weight: Weight, size: f32, x: f32, baseline: f32, align: Align, paint: &Paint) {
        let width = self.fonts.width(weight, text, size);
        let mut x = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        for glyph in text.chars().filter_map(|ch| self.fonts.glyph(weight, ch)) {
            if let Some(outline) = &glyph.outline {
                let view = self.view.pre_translate(x, baseline).pre_scale(size, size);
                self.pixmap.fill_path(outline, paint, FillRule::Winding, view, None);
            }
            x += glyph.advance * size;
        }
    }

    fn fill(&mut self, path: Option<Path>, paint: &Paint) {
        if let Some(path) = path {
            self.pixmap.fill_path(&path, paint, FillRule::Winding, self.view, None);
        }
    }

    fn line(&mut self, path: Option<Path>, width: f32, paint: &Paint) {
        if let Some(path) = path {
            let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
            self.pixmap.stroke_path(&path, paint, &stroke, self.view, None);
        }
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * 0.5523;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

fn polyline(points: impl Iterator<Item = (f32, f32)>) -> PathBuilder {
    let mut p = PathBuilder::new();
    for (i, (x, y)) in points.enumerate() {
        if i == 0 {
            p.move_to(x, y);
        } else {
            p.line_to(x, y);
        }
    }
    p
}

fn segment(x1: f32, y1: f32, x2: f32, y2: f32) -> Option<Path> {
    polyline([(x1, y1), (x2, y2)].into_iter()).finish()
}

fn dot(cx: f32, cy: f32, radius: f32) -> Option<Path> {
    PathBuilder::from_circle(cx, cy, radius)
}

/// An arc around the origin. Angles are in degrees, clockwise from the top.
fn arc(radius: f32, from: f32, to: f32) -> Option<Path> {
    let steps = ((to - from).abs() / 4.0).ceil().max(1.0) as usize;
    let point = |i: usize| {
        let angle = (from + (to - from) * i as f32 / steps as f32).to_radians();
        (radius * angle.sin(), -radius * angle.cos())
    };
    polyline((0..=steps).map(point)).finish()
}

// ---------------------------------------------------------------- orb

/// Everything that changes from frame to frame. Values are already eased.
#[derive(Clone, Debug)]
pub struct OrbFrame {
    pub time: f32,
    /// CPU, RAM and GPU in percent. No value means there is no such reading.
    pub levels: [Option<f32>; 3],
    /// Colour of the liquid, which shows the RAM.
    pub color: Rgb,
    /// Slope of the surface while the orb is dragged.
    pub tilt: f32,
    /// 0 to 1.
    pub hover: f32,
    pub pressed: f32,
    /// Percent left of the Claude and ChatGPT quotas, shown under the mouse.
    pub quota: [Option<f32>; 2],
    pub alert_at: f32,
}

pub fn orb(pixmap: &mut Pixmap, fonts: &Fonts, frame: &OrbFrame, scale: f32) {
    pixmap.fill(Color::TRANSPARENT);
    let zoom = scale * (1.0 + 0.05 * frame.hover - 0.06 * frame.pressed);
    let center = ORB_SIZE / 2.0 * scale;
    liquid(pixmap, frame, zoom, center);

    let view = Transform::from_translate(center, center).pre_scale(zoom, zoom);
    let mut canvas = Canvas { pixmap, fonts, view };

    // At rest: the PC. Under the mouse: how much quota is left.
    let rest = 1.0 - frame.hover;
    if rest > 0.02 {
        for (index, (name, color)) in [("CPU", CPU), ("RAM", RAM), ("GPU", GPU)].into_iter().enumerate() {
            // Each reading has a third of the ring, clockwise from the top.
            let from = index as f32 * 120.0 + 7.0;
            let level = frame.levels[index];
            let hot = level.is_some_and(|level| level >= HIGH);
            ring(&mut canvas, (from, from + 106.0), level, if hot { RED } else { color }, rest);
            row(&mut canvas, -10.0 + index as f32 * 15.0, (name, 9.0), color, level, hot, rest);
        }
    }
    if frame.hover > 0.02 {
        for (service, side, baseline) in [(Service::Claude, -1.0, -4.5), (Service::ChatGpt, 1.0, 13.5)] {
            let level = frame.quota[service.index()];
            let low = level.is_some_and(|level| level <= frame.alert_at);
            let color = service_color(service);
            // Claude fills the left half of the ring and ChatGPT the right, from the bottom up.
            ring(&mut canvas, (side * 171.0, side * 9.0), level, if low { RED } else { color }, frame.hover);
            row(&mut canvas, baseline, (service.name(), 8.0), color, level, low, frame.hover);
        }
    }
}

fn ring(canvas: &mut Canvas, (from, to): (f32, f32), level: Option<f32>, color: Rgb, alpha: f32) {
    canvas.line(arc(RING_RADIUS, from, to), RING_WIDTH, &paint(WHITE, 0.13 * alpha));
    if let Some(level) = level.filter(|level| *level > 0.5) {
        let end = from + (to - from) * (level / 100.0).clamp(0.0, 1.0);
        canvas.line(arc(RING_RADIUS, from, end), RING_WIDTH, &paint(color, alpha));
    }
}

/// A name and a percentage inside the orb.
fn row(canvas: &mut Canvas, y: f32, name: (&str, f32), color: Rgb, level: Option<f32>, alarm: bool, alpha: f32) {
    let number = level.map_or("-".into(), |level| format!("{level:.0}"));
    let ink = if alarm { mix(RED, WHITE, 0.45) } else { WHITE };
    // Longer names start further out and leave the number its place.
    let left = if name.0.len() > 3 { -30.0 } else { -23.0 };
    let right = if name.0.len() > 3 { 21.0 } else { 16.0 };
    let shadow = [0.0; 3];
    for (offset, name_ink, ink, alpha) in
        [(1.0, shadow, shadow, 0.45 * alpha), (0.0, mix(color, WHITE, 0.55), ink, alpha)]
    {
        canvas.text(name.0, Weight::Bold, name.1, left, y + offset, Align::Left, &paint(name_ink, alpha));
        canvas.text(&number, Weight::Bold, 13.5, right, y + offset, Align::Right, &paint(ink, alpha));
        if level.is_some() {
            canvas.text("%", Weight::Bold, 8.5, right + 0.5, y + offset, Align::Left, &paint(ink, alpha * 0.85));
        }
    }
}

/// A quick stand-in for sine, close enough for shading.
fn wave(angle: f32) -> f32 {
    let turns = angle * std::f32::consts::FRAC_1_PI * 0.5;
    let p = (turns - turns.floor()) * 2.0 - 1.0;
    -4.0 * p * (1.0 - p.abs())
}

/// The glass ball, its shadow and the moving liquid, computed pixel by pixel.
fn liquid(pixmap: &mut Pixmap, frame: &OrbFrame, zoom: f32, center: f32) {
    let width = pixmap.width() as usize;
    let t = frame.time;
    let level = (frame.levels[1].unwrap_or(0.0) / 100.0).clamp(0.05, 0.95);
    let surface = LIQUID_RADIUS * (1.0 - 2.0 * level);
    let deep = frame.color.map(|c| c * 0.36);
    let body_color = frame.color.map(|c| c * 0.86);
    let light = mix(frame.color, WHITE, 0.22);

    // Wave heights depend on x only.
    let waves: Vec<(f32, f32)> = (0..width)
        .map(|px| {
            let x = (px as f32 + 0.5 - center) / zoom;
            let front = (x * 0.105 + t * 1.7).sin() * 2.0 + (x * 0.19 - t * 1.1).sin() * 0.9;
            let back = (x * 0.090 - t * 1.3 + 2.0).sin() * 2.4 + (x * 0.16 + t * 0.9).sin() * 0.9;
            (surface + front + frame.tilt * x, surface - 1.5 + back + frame.tilt * 0.6 * x)
        })
        .collect();

    let mut bend = 0.0;
    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
        let (px, py) = (index % width, index / width);
        let x = (px as f32 + 0.5 - center) / zoom;
        let y = (py as f32 + 0.5 - center) / zoom;
        if px == 0 {
            bend = (y * 0.11 + t * 0.7).sin() * 1.6;
        }
        let distance = (x * x + y * y).sqrt();

        let body = ((ORB_RADIUS - distance) * zoom + 0.5).clamp(0.0, 1.0);
        let shadow_distance = (x * x + (y - 2.5) * (y - 2.5)).sqrt();
        let shadow = (1.0 - (shadow_distance - ORB_RADIUS + 4.0) / 11.0).clamp(0.0, 1.0);
        let shadow = shadow * shadow * 0.42;
        if body == 0.0 && shadow == 0.0 {
            continue;
        }

        let mut color = mix([0.125, 0.133, 0.175], [0.055, 0.058, 0.082], (y / ORB_RADIUS + 1.0) / 2.0);
        let inside = ((LIQUID_RADIUS - distance) * zoom + 0.5).clamp(0.0, 1.0);
        if inside > 0.0 {
            let mut fluid = mix(color, [0.02, 0.02, 0.035], 0.45);
            let (front, back) = waves[px];
            let back_cover = ((y - back) * zoom + 0.5).clamp(0.0, 1.0);
            fluid = mix(fluid, mix(frame.color, deep, 0.6), back_cover * 0.75);
            let front_cover = ((y - front) * zoom + 0.5).clamp(0.0, 1.0);
            if front_cover > 0.0 {
                let depth = ((y - front) / (LIQUID_RADIUS * 1.7)).clamp(0.0, 1.0);
                // Slow, curling bands of light give the liquid its flow.
                let curl = wave(x * 0.09 + bend + t * 0.5);
                let flow = wave(y * 0.13 - t * 0.6 + curl * 1.3) * 0.09;
                let mut wet = mix(body_color, deep, depth * 0.85).map(|c| c * (0.94 + flow));
                let crest = (1.0 - (y - front) / 1.8).clamp(0.0, 1.0);
                wet = mix(wet, light, crest * 0.55);
                fluid = mix(fluid, wet, front_cover);
            }
            // Glass: darker at the rim, with a soft highlight at the upper left.
            let rim = (distance / LIQUID_RADIUS).powi(6) * 0.30;
            fluid = fluid.map(|c| c * (1.0 - rim));
            let gloss = 1.0 - (((x + 11.0) / 17.0).powi(2) + ((y + 20.0) / 8.0).powi(2));
            fluid = mix(fluid, WHITE, gloss.clamp(0.0, 1.0) * 0.12);
            color = mix(color, fluid, inside);
        }

        let alpha = body + shadow * (1.0 - body);
        *pixel = premultiplied(color.map(|c| c.clamp(0.0, 1.0) * body), alpha);
    }
}

fn premultiplied(color: Rgb, alpha: f32) -> PremultipliedColorU8 {
    let a = (alpha * 255.0 + 0.5) as u8;
    let [r, g, b] = color.map(|c| ((c * 255.0 + 0.5) as u8).min(a));
    PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(PremultipliedColorU8::TRANSPARENT)
}

// ---------------------------------------------------------------- panel

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Usage,
    Games,
    Settings,
}

/// Something in the panel that can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Hide,
    OpenSettings,
    Back,
    SetMode(Mode),
    SetSide(Side),
    ToggleAutostart,
    RefreshQuota,
    OpenGames,
    RefreshGames,
    /// Asks for the login of the game in this place.
    SignIn(usize),
    /// Lets the user type the numbers of the game in this place.
    Edit(usize),
    /// Starts or stops the countdown of the game in this place.
    StartStop(usize),
    /// To the next lower or higher choice.
    Less(Choice),
    More(Choice),
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Interval,
    QuotaMinutes,
    Alert,
    CloseAfter,
}

/// The same for one game, with the buttons it needs.
#[derive(Clone, Copy, Debug, Default)]
pub struct GameRows {
    pub bars: usize,
    pub login: bool,
    pub edit: bool,
    pub countdown: bool,
}

/// How much the pages have to show, which decides their height.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rows {
    pub gauges: usize,
    /// Limits per service. A service without any still needs a line for a message.
    pub limits: [usize; 2],
    pub games: [GameRows; MAX_GAMES],
    pub game_count: usize,
}

impl Rows {
    pub fn of(gauges: &[Gauge], quotas: &[ServiceState; 2], games: &[Game]) -> Rows {
        Rows {
            gauges: gauges.len(),
            limits: std::array::from_fn(|i| quotas[i].meters.len()),
            games: std::array::from_fn(|i| {
                games.get(i).map_or(GameRows::default(), |game| GameRows {
                    bars: game.rows.len(),
                    login: game.login,
                    edit: game.edit || game.running(0).is_some(),
                    countdown: game.rows.iter().any(|row| row.countdown),
                })
            }),
            game_count: games.len().min(MAX_GAMES),
        }
    }

    fn game_height(self, index: usize) -> f32 {
        block_height(self.games[index].bars)
    }

    /// Where a game starts on its page.
    fn game_top(self, index: usize) -> f32 {
        PANEL_MARGIN + GAMES_TOP + (0..index).map(|i| self.game_height(i) + GAP).sum::<f32>()
    }

    fn service_height(self, index: usize) -> f32 {
        block_height(self.limits[index])
    }
}

/// A name with its bars, or with one line for a message.
fn block_height(bars: usize) -> f32 {
    HEADER + if bars == 0 { 22.0 } else { bars as f32 * LIMIT }
}

pub struct PanelView<'a> {
    pub page: Page,
    /// 0 to 1: how far the page has faded in after a switch.
    pub page_shown: f32,
    /// Current window height, unscaled. It glides between the heights of the two pages.
    pub height: f32,
    pub gauges: &'a [Gauge],
    pub mode: Mode,
    pub side: Side,
    /// The two switches, eased from 0 to 1.
    pub hidden: f32,
    pub autostart: f32,
    /// Seconds between PC readings and minutes between quota readings.
    pub interval: u32,
    pub quota_minutes: u32,
    pub alert_at: f32,
    /// Seconds a panel that slid out stays once the mouse has left it.
    pub close_after: u32,
    pub quotas: &'a [ServiceState; 2],
    pub refreshing: bool,
    pub games: &'a [Game],
    pub refreshing_games: bool,
    /// Set while the user types the minutes of a countdown.
    pub typing: Option<&'a Typing>,
    pub now: i64,
    /// Mouse position inside the panel window, unscaled.
    pub mouse: Option<(f32, f32)>,
}

/// Window size including the margin for the shadow.
pub fn panel_size(page: Page, rows: Rows) -> (f32, f32) {
    let height = match page {
        Page::Usage => {
            PAD + rows.gauges as f32 * ROW + rows.service_height(0) + GAP + rows.service_height(1) + GAP + FOOTER
        }
        Page::Games => rows.game_top(rows.game_count) - PANEL_MARGIN + FOOTER,
        Page::Settings => SETTINGS_HEIGHT,
    };
    (PANEL_WIDTH + 2.0 * PANEL_MARGIN, height + 2.0 * PANEL_MARGIN)
}

/// Left, top, width and height.
type Area = (f32, f32, f32, f32);

/// Where the first game starts, below the title.
const GAMES_TOP: f32 = 56.0;

// Rows of the settings page, measured from the top of the card.
const MODE_TOP: f32 = 72.0;
const SIDE_TOP: f32 = 138.0;
const AUTOSTART_TOP: f32 = 176.0;
const INTERVAL_TOP: f32 = 214.0;
const QUOTA_TOP: f32 = 252.0;
const ALERT_TOP: f32 = 290.0;
const CLOSE_TOP: f32 = 328.0;
const QUIT_TOP: f32 = 370.0;
const CHOICES: [(Choice, f32); 4] = [
    (Choice::Interval, INTERVAL_TOP),
    (Choice::QuotaMinutes, QUOTA_TOP),
    (Choice::Alert, ALERT_TOP),
    (Choice::CloseAfter, CLOSE_TOP),
];

/// Everything clickable on a page, for both drawing and clicks.
pub fn targets(page: Page, rows: Rows) -> Vec<(Action, Area)> {
    let (width, height) = panel_size(page, rows);
    let (x, y) = (PANEL_MARGIN, PANEL_MARGIN);
    let (left, right) = (x + PAD, width - x - PAD);
    match page {
        Page::Usage => {
            let top = height - y - 34.0;
            let mut all = vec![
                (Action::Hide, (right + 10.0 - 28.0, top, 28.0, 28.0)),
                (Action::RefreshQuota, (right + 10.0 - 60.0, top, 30.0, 28.0)),
                (Action::OpenSettings, (right + 10.0 - 92.0, top, 30.0, 28.0)),
            ];
            if rows.game_count > 0 {
                all.push((Action::OpenGames, (right + 10.0 - 124.0, top, 30.0, 28.0)));
            }
            all
        }
        Page::Games => {
            let mut all = vec![
                (Action::Hide, (right + 10.0 - 28.0, y + 10.0, 28.0, 28.0)),
                (Action::Back, (left - 8.0, y + 12.0, 28.0, 28.0)),
                (Action::RefreshGames, (right + 10.0 - 30.0, height - y - 34.0, 30.0, 28.0)),
            ];
            for (index, game) in rows.games[..rows.game_count].iter().enumerate() {
                let top = rows.game_top(index);
                if game.login && game.bars == 0 {
                    all.push((Action::SignIn(index), (left - 8.0, top + HEADER - 4.0, 200.0, 24.0)));
                }
                if game.edit {
                    all.push((Action::Edit(index), (right - 32.0, top - 4.0, 40.0, 22.0)));
                }
                if game.countdown {
                    all.push((Action::StartStop(index), (right - 78.0, top - 4.0, 44.0, 22.0)));
                }
            }
            all
        }
        Page::Settings => {
            let half = (right - left) / 2.0;
            let mut all = vec![
                (Action::Hide, (right + 10.0 - 28.0, y + 10.0, 28.0, 28.0)),
                (Action::Back, (left - 8.0, y + 12.0, 28.0, 28.0)),
                (Action::SetMode(Mode::Floating), (left, y + MODE_TOP, half, 32.0)),
                (Action::SetMode(Mode::Edge), (left + half, y + MODE_TOP, half, 32.0)),
                (Action::SetSide(Side::Left), (right - 106.0, y + SIDE_TOP, 53.0, 26.0)),
                (Action::SetSide(Side::Right), (right - 53.0, y + SIDE_TOP, 53.0, 26.0)),
                (Action::ToggleAutostart, (left, y + AUTOSTART_TOP, right - left, 26.0)),
                (Action::Quit, (left - 8.0, y + QUIT_TOP, 112.0, 28.0)),
            ];
            for (choice, top) in CHOICES {
                all.push((Action::Less(choice), (right - 106.0, y + top, 26.0, 26.0)));
                all.push((Action::More(choice), (right - 26.0, y + top, 26.0, 26.0)));
            }
            all
        }
    }
}

pub fn action_at(page: Page, rows: Rows, point: (f32, f32)) -> Option<Action> {
    targets(page, rows).into_iter().find(|(_, area)| within(Some(point), *area)).map(|(action, _)| action)
}

fn within(point: Option<(f32, f32)>, (left, top, width, height): Area) -> bool {
    point.is_some_and(|(x, y)| x >= left && y >= top && x < left + width && y < top + height)
}

pub fn panel(pixmap: &mut Pixmap, fonts: &Fonts, view: &PanelView, scale: f32) {
    pixmap.fill(Color::TRANSPARENT);
    let size = (pixmap.width(), pixmap.height());
    card(pixmap, view.height, scale);
    let mut canvas = Canvas { pixmap, fonts, view: Transform::from_scale(scale, scale) };

    if view.page_shown >= 1.0 {
        page(&mut canvas, view);
    } else if let Some(mut layer) = Pixmap::new(size.0, size.1) {
        page(&mut Canvas { pixmap: &mut layer, fonts, view: canvas.view }, view);
        // Other pages come in from the right, and the usage page returns from the left.
        let from = if view.page == Page::Usage { -14.0 } else { 14.0 };
        let shift = Transform::from_translate((1.0 - view.page_shown) * from * scale, 0.0);
        let opacity = tiny_skia::PixmapPaint { opacity: view.page_shown, ..Default::default() };
        canvas.pixmap.draw_pixmap(0, 0, layer.as_ref(), &opacity, shift, None);
    }
}

/// The panel's background with its shadow and a bright outline, which stands out on dark and
/// light backgrounds. Computed directly,
/// because stacking translucent shapes is by far the slowest part of a frame.
fn card(pixmap: &mut Pixmap, height: f32, scale: f32) {
    const CORNER: f32 = 18.0;
    const OUTLINE: f32 = 2.0;
    let outline = mix(RAM, WHITE, 0.30);
    let base = [0.085, 0.09, 0.122];
    let plain = premultiplied(base, 1.0);
    let (half_w, half_h) = (PANEL_WIDTH / 2.0, height / 2.0 - PANEL_MARGIN);
    let (cx, cy) = (PANEL_MARGIN + half_w, height / 2.0);
    // Distance to the card's outline, negative inside.
    let distance = |x: f32, y: f32| {
        let (dx, dy) = ((x - cx).abs() - half_w + CORNER, (y - cy).abs() - half_h + CORNER);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - CORNER
    };
    let width = pixmap.width() as usize;
    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
        let x = ((index % width) as f32 + 0.5) / scale;
        let y = ((index / width) as f32 + 0.5) / scale;
        let edge = distance(x, y);
        if edge < -OUTLINE - 1.0 {
            *pixel = plain;
            continue;
        }
        let body = (0.5 - edge * scale).clamp(0.0, 1.0);
        let border = (0.5 + (edge + OUTLINE) * scale).clamp(0.0, 1.0);
        let shadow = (1.0 - distance(x, y - 4.0) / 13.0).clamp(0.0, 1.0) * 0.23;
        *pixel = premultiplied(mix(base, outline, border).map(|c| c * body), body + shadow * (1.0 - body));
    }
}

fn page(canvas: &mut Canvas, view: &PanelView) {
    match view.page {
        Page::Usage => usage_page(canvas, view),
        Page::Games => games_page(canvas, view),
        Page::Settings => settings_page(canvas, view),
    }
    for (action, area) in targets(view.page, Rows::of(view.gauges, view.quotas, view.games)) {
        control(canvas, view, action, area, within(view.mouse, area));
    }
}

/// Draws one clickable control.
fn control(canvas: &mut Canvas, view: &PanelView, action: Action, area: Area, hot: bool) {
    let (left, top, width, height) = area;
    let (cx, cy) = (left + width / 2.0, top + height / 2.0);
    let ink = paint(if hot { WHITE } else { MUTED }, 1.0);
    if hot
        && !matches!(action, Action::SetMode(_) | Action::SetSide(_) | Action::Less(_) | Action::More(_))
        && action != Action::ToggleAutostart
    {
        canvas.fill(rounded(left, top, width, height, 8.0), &paint(WHITE, 0.09));
    }
    match action {
        Action::Hide => {
            canvas.line(segment(cx - 4.0, cy - 4.0, cx + 4.0, cy + 4.0), 1.6, &ink);
            canvas.line(segment(cx - 4.0, cy + 4.0, cx + 4.0, cy - 4.0), 1.6, &ink);
        }
        Action::OpenSettings => {
            for (y, knob) in [(-3.5, 2.5), (3.5, -2.5)] {
                canvas.line(segment(cx - 6.0, cy + y, cx + 6.0, cy + y), 1.5, &ink);
                canvas.fill(dot(cx + knob, cy + y, 2.4), &ink);
            }
        }
        Action::OpenGames => {
            // A game pad.
            canvas.line(rounded(cx - 7.5, cy - 4.5, 15.0, 9.5, 4.5), 1.5, &ink);
            canvas.line(segment(cx - 5.0, cy, cx - 1.6, cy), 1.3, &ink);
            canvas.line(segment(cx - 3.3, cy - 1.7, cx - 3.3, cy + 1.7), 1.3, &ink);
            canvas.fill(dot(cx + 3.4, cy, 1.3), &ink);
        }
        Action::SignIn(_) => {
            canvas.text("Click to sign in", Weight::Bold, 12.5, left + 8.0, cy + 4.5, Align::Left, &ink);
        }
        Action::StartStop(index) => {
            let running = view.games.get(index).and_then(|game| game.running(view.now)) == Some(true);
            let ink = paint(if hot { WHITE } else { ON }, 1.0);
            let label = if running { "Stop" } else { "Start" };
            canvas.text(label, Weight::Bold, 12.0, cx, cy + 4.5, Align::Center, &ink);
        }
        Action::Edit(index) => {
            let typing = view.typing.is_some_and(|typing| view.games.get(index).is_some_and(|g| g.file == typing.file));
            canvas.text(
                if typing { "Save" } else { "Edit" },
                Weight::Bold,
                12.0,
                left + width - 8.0,
                cy + 4.5,
                Align::Right,
                &ink,
            );
        }
        Action::RefreshQuota | Action::RefreshGames => {
            let outer = canvas.view;
            canvas.view = outer.pre_translate(cx, cy);
            canvas.line(arc(5.0, 60.0, 340.0), 1.5, &ink);
            canvas.fill(polyline([(-1.9, -8.2), (1.9, -4.9), (-2.6, -2.2), (-1.9, -8.2)].into_iter()).finish(), &ink);
            canvas.view = outer;
        }
        Action::Back => {
            canvas.line(segment(cx + 2.0, cy - 5.0, cx - 3.0, cy), 1.7, &ink);
            canvas.line(segment(cx - 3.0, cy, cx + 2.0, cy + 5.0), 1.7, &ink);
        }
        Action::SetMode(mode) => {
            if mode == Mode::Floating {
                // The track and the sliding highlight belong to both halves.
                canvas.fill(rounded(left, top, width * 2.0, height, 10.0), &paint(WHITE, 0.07));
                let x = left + 3.0 + view.hidden * width;
                canvas.fill(rounded(x, top + 3.0, width - 6.0, height - 6.0, 7.5), &paint(WHITE, 0.16));
            }
            let label = if mode == Mode::Floating { "Floating" } else { "Hidden" };
            let ink = if view.mode == mode || hot { WHITE } else { MUTED };
            canvas.text(label, Weight::Bold, 12.5, cx, cy + 4.5, Align::Center, &paint(ink, 1.0));
        }
        Action::SetSide(side) => {
            let chosen = view.side == side;
            if side == Side::Left {
                canvas.fill(rounded(left, top, width * 2.0, height, 8.0), &paint(WHITE, 0.07));
            }
            if chosen {
                canvas.fill(rounded(left + 2.0, top + 2.0, width - 4.0, height - 4.0, 6.0), &paint(WHITE, 0.16));
            }
            let label = if side == Side::Left { "Left" } else { "Right" };
            let ink = if chosen || hot { WHITE } else { MUTED };
            canvas.text(label, Weight::Bold, 11.0, cx, cy + 4.0, Align::Center, &paint(ink, 1.0));
        }
        Action::ToggleAutostart => {
            let (w, h) = (38.0, 21.0);
            let (x, y) = (left + width - w, cy - h / 2.0);
            canvas.fill(rounded(x, y, w, h, h / 2.0), &paint(mix([0.24, 0.25, 0.31], ON, view.autostart), 1.0));
            let knob = Rect::from_xywh(x + 3.0 + view.autostart * (w - h), y + 3.0, h - 6.0, h - 6.0);
            canvas.fill(knob.and_then(PathBuilder::from_oval), &paint(WHITE, 1.0));
        }
        Action::Less(_) | Action::More(_) => {
            canvas.fill(rounded(left, top, width, height, 8.0), &paint(WHITE, if hot { 0.16 } else { 0.08 }));
            canvas.line(segment(cx - 4.0, cy, cx + 4.0, cy), 1.6, &ink);
            if matches!(action, Action::More(_)) {
                canvas.line(segment(cx, cy - 4.0, cx, cy + 4.0), 1.6, &ink);
            }
        }
        Action::Quit => {
            let ink = paint(if hot { RED } else { MUTED }, 1.0);
            canvas.text("Quit ITANA", Weight::Regular, 12.5, left + 8.0, cy + 4.5, Align::Left, &ink);
        }
    }
}

fn settings_page(canvas: &mut Canvas, view: &PanelView) {
    let y = PANEL_MARGIN;
    let (left, right) = (PANEL_MARGIN + PAD, PANEL_MARGIN + PANEL_WIDTH - PAD);
    let (white, muted) = (paint(WHITE, 1.0), paint(MUTED, 1.0));
    canvas.text("Settings", Weight::Bold, 14.0, left + 24.0, y + 31.0, Align::Left, &white);
    canvas.text("Show as", Weight::Regular, 12.5, left, y + MODE_TOP - 10.0, Align::Left, &muted);
    let hint = match view.mode {
        Mode::Floating => "A button you can drag anywhere",
        Mode::Edge if view.side == Side::Left => "Slide down the left screen edge to show",
        Mode::Edge => "Slide down the right screen edge to show",
    };
    canvas.text(hint, Weight::Regular, 11.0, left, y + MODE_TOP + 48.0, Align::Left, &muted);
    canvas.text("Slide from", Weight::Regular, 12.5, left, y + SIDE_TOP + 17.5, Align::Left, &white);
    canvas.text("Start with Windows", Weight::Regular, 12.5, left, y + AUTOSTART_TOP + 17.5, Align::Left, &white);
    for (choice, top) in CHOICES {
        let (label, value) = match choice {
            Choice::Interval => ("Update PC every", format!("{} s", view.interval)),
            Choice::QuotaMinutes => ("Update quota every", format!("{} min", view.quota_minutes)),
            Choice::Alert => ("Quota alert at", format!("{:.0}% left", view.alert_at)),
            Choice::CloseAfter => ("Close after leaving", format!("{} s", view.close_after)),
        };
        canvas.text(label, Weight::Regular, 12.5, left, y + top + 17.5, Align::Left, &white);
        // Centred between the two step buttons.
        canvas.text(&value, Weight::Bold, 11.0, right - 53.0, y + top + 17.0, Align::Center, &white);
    }
}

fn usage_page(canvas: &mut Canvas, view: &PanelView) {
    let (left, right) = (PANEL_MARGIN + PAD, PANEL_MARGIN + PANEL_WIDTH - PAD);
    let (white, muted) = (paint(WHITE, 1.0), paint(MUTED, 1.0));
    for (index, gauge) in view.gauges.iter().enumerate() {
        let top = PANEL_MARGIN + PAD + index as f32 * ROW;
        let hot = gauge.percent >= HIGH;
        canvas.fill(dot(left + 4.0, top + 7.0, 4.0), &paint(gauge.color, 1.0));
        canvas.text(&gauge.title, Weight::Bold, 14.0, left + 15.0, top + 12.0, Align::Left, &white);
        let number = paint(if hot { RED } else { WHITE }, 1.0);
        canvas.text(&format!("{:.0}%", gauge.percent), Weight::Bold, 14.0, right, top + 12.0, Align::Right, &number);

        chart(canvas, gauge, (left, top + CHART_TOP, right - left, CHART_HEIGHT));

        let baseline = top + CHART_TOP + CHART_HEIGHT + 13.5;
        canvas.text(&gauge.detail, Weight::Regular, 11.0, left, baseline, Align::Left, &muted);
        // The charts share one time scale, so the first row has room to name it.
        let seconds = view.interval * HISTORY as u32;
        let span = if seconds < 120 { format!("{seconds} seconds") } else { format!("{} minutes", seconds / 60) };
        let amount = if index == 0 { &span } else { &gauge.amount };
        canvas.text(amount, Weight::Regular, 11.0, right, baseline, Align::Right, &muted);
    }

    let rows = Rows::of(view.gauges, view.quotas, view.games);
    let mut top = PANEL_MARGIN + PAD + rows.gauges as f32 * ROW;
    canvas.fill(rounded(left, top - 7.0, right - left, 1.0, 0.5), &paint(WHITE, 0.10));
    top += GAP - 4.0;
    for service in Service::ALL {
        quota(canvas, view, service, top);
        top += rows.service_height(service.index()) + GAP;
    }

    let baseline = panel_size(Page::Usage, rows).1 - PANEL_MARGIN - 15.5;
    let footer = match view.quotas.iter().filter_map(|state| state.updated_at).min() {
        _ if view.refreshing => "Updating quota...".into(),
        // The games button takes some of the room.
        Some(at) if rows.game_count > 0 => format!("Updated {}", ago(at, view.now)),
        Some(at) => format!("Quota updated {}", ago(at, view.now)),
        None => "No quota reading yet".into(),
    };
    canvas.text(&footer, Weight::Regular, 11.0, left, baseline, Align::Left, &muted);
}

/// One service: its name and a bar for each limit.
fn quota(canvas: &mut Canvas, view: &PanelView, service: Service, mut top: f32) {
    let (left, right) = (PANEL_MARGIN + PAD, PANEL_MARGIN + PANEL_WIDTH - PAD);
    let (white, muted) = (paint(WHITE, 1.0), paint(MUTED, 1.0));
    let state = &view.quotas[service.index()];
    canvas.fill(dot(left + 4.0, top + 7.0, 4.0), &paint(service_color(service), 1.0));
    canvas.text(service.name(), Weight::Bold, 14.0, left + 15.0, top + 12.0, Align::Left, &white);
    if state.problem.is_some() && !state.meters.is_empty() {
        canvas.text("Not up to date", Weight::Regular, 11.0, right, top + 12.0, Align::Right, &muted);
    }
    top += HEADER;
    if state.meters.is_empty() {
        let message = state.problem.as_ref().map_or("Checking...".into(), |problem| problem.message(service));
        canvas.text(&message, Weight::Regular, 12.5, left, top + 12.0, Align::Left, &muted);
    }
    for limit in &state.meters {
        // The reset time stays out of the way until the mouse is on the row.
        let hovered = on_row(view, top);
        let label = match limit.resets_at {
            Some(at) if hovered && at > view.now => format!("{}, resets in {}", limit.label, until(at, view.now)),
            _ => limit.label.clone(),
        };
        let low = limit.left <= view.alert_at;
        canvas.text(&label, Weight::Regular, 12.5, left, top + 12.0, Align::Left, &muted);
        canvas.text(" left", Weight::Regular, 11.5, right, top + 12.0, Align::Right, &muted);
        let suffix = canvas.fonts.width(Weight::Regular, " left", 11.5);
        let number = paint(if low { RED } else { WHITE }, 1.0);
        let percent = format!("{:.0}%", limit.left);
        canvas.text(&percent, Weight::Bold, 13.5, right - suffix, top + 12.0, Align::Right, &number);

        bar(canvas, top + 19.0, limit.left / 100.0, if low { RED } else { service_color(service) });
        top += LIMIT;
    }
}

fn on_row(view: &PanelView, top: f32) -> bool {
    within(view.mouse, (PANEL_MARGIN, top, PANEL_WIDTH, LIMIT))
}

/// A bar across the panel, filled from 0 to 1.
fn bar(canvas: &mut Canvas, top: f32, part: f32, color: Rgb) {
    let (left, width) = (PANEL_MARGIN + PAD, PANEL_WIDTH - 2.0 * PAD);
    canvas.fill(rounded(left, top, width, 6.0, 3.0), &paint(WHITE, 0.10));
    let filled = width * part.clamp(0.0, 1.0);
    if filled > 0.5 {
        canvas.fill(rounded(left, top, filled.max(6.0), 6.0, 3.0), &paint(color, 1.0));
    }
}

/// A countdown's row with a field for its minutes.
fn typed_minutes(canvas: &mut Canvas, row: &crate::games::Row, typing: &Typing, top: f32) {
    let (left, right) = (PANEL_MARGIN + PAD, PANEL_MARGIN + PANEL_WIDTH - PAD);
    let muted = paint(MUTED, 1.0);
    canvas.text(&row.label, Weight::Regular, 12.5, left, top + 17.0, Align::Left, &muted);
    canvas.text("min", Weight::Regular, 12.5, right, top + 17.0, Align::Right, &muted);
    let (field, width) = (right - 82.0, 52.0);
    canvas.fill(rounded(field - 1.0, top, width + 2.0, 25.0, 7.0), &paint(ON, 1.0));
    canvas.fill(rounded(field, top + 1.0, width, 23.0, 6.0), &paint([0.085, 0.09, 0.122], 1.0));
    let end = field + width - 9.0;
    if typing.text.is_empty() {
        // The present length, until something is typed.
        let present = format!("{:.0}", row.max / 60.0);
        canvas.text(&present, Weight::Bold, 13.0, end - 3.0, top + 17.0, Align::Right, &paint(WHITE, 0.35));
    } else {
        canvas.text(&typing.text, Weight::Bold, 13.0, end - 3.0, top + 17.0, Align::Right, &paint(WHITE, 1.0));
    }
    canvas.line(segment(end, top + 6.0, end, top + 19.0), 1.3, &paint(WHITE, 0.9));
}

/// Seconds as 49:59 or 1:05:00.
fn clock(seconds: i64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn games_page(canvas: &mut Canvas, view: &PanelView) {
    let (left, right) = (PANEL_MARGIN + PAD, PANEL_MARGIN + PANEL_WIDTH - PAD);
    let (white, muted) = (paint(WHITE, 1.0), paint(MUTED, 1.0));
    canvas.text("Games", Weight::Bold, 14.0, left + 24.0, PANEL_MARGIN + 31.0, Align::Left, &white);
    let rows = Rows::of(view.gauges, view.quotas, view.games);
    for (index, game) in view.games.iter().take(rows.game_count).enumerate() {
        let mut top = rows.game_top(index);
        let color = game.color.unwrap_or(ON);
        canvas.fill(dot(left + 4.0, top + 7.0, 4.0), &paint(color, 1.0));
        canvas.text(&game.name, Weight::Bold, 14.0, left + 15.0, top + 12.0, Align::Left, &white);
        if game.problem.is_some() && !game.rows.is_empty() {
            canvas.text("Not up to date", Weight::Regular, 11.0, right, top + 12.0, Align::Right, &muted);
        }
        top += HEADER;
        if game.rows.is_empty() && !game.login {
            let message = game.problem.as_deref().unwrap_or("Checking...");
            canvas.text(message, Weight::Regular, 12.5, left, top + 12.0, Align::Left, &muted);
        }
        let mut typing = view.typing.filter(|typing| typing.file == game.file);
        for row in &game.rows {
            if let Some(typing) = typing.take_if(|_| row.countdown) {
                typed_minutes(canvas, row, typing, top);
                top += LIMIT;
                continue;
            }
            let amount = row.amount(game.read_at.unwrap_or(view.now), view.now);
            let label = match row.full_at {
                Some(at) if row.energy && on_row(view, top) && at > view.now => {
                    format!("{}, full in {}", row.label, until(at, view.now))
                }
                _ => row.label.clone(),
            };
            canvas.text(&label, Weight::Regular, 12.5, left, top + 12.0, Align::Left, &muted);
            let full = row.nearly_full(amount);
            let left = row.left(view.now);
            let (value, ink) = if row.done() || left == Some(0) {
                ("Done".to_string(), ON)
            } else if row.countdown {
                (clock(left.unwrap_or(row.max as i64)), if left.is_some() { WHITE } else { MUTED })
            } else {
                (format!("{amount:.0} / {:.0}", row.max), if full { RED } else { WHITE })
            };
            canvas.text(&value, Weight::Bold, 13.0, right, top + 12.0, Align::Right, &paint(ink, 1.0));
            let ink = if full {
                RED
            } else if row.done() {
                ON
            } else {
                color
            };
            // A countdown fills up as the time passes.
            let part =
                if row.countdown { left.map_or(0.0, |left| 1.0 - left as f64 / row.max) } else { amount / row.max };
            let ink = if left == Some(0) { ON } else { ink };
            bar(canvas, top + 19.0, part as f32, ink);
            top += LIMIT;
        }
    }
    let baseline = panel_size(Page::Games, rows).1 - PANEL_MARGIN - 15.5;
    let footer = match view.games.iter().filter_map(|game| game.read_at).min() {
        _ if view.refreshing_games => "Updating games...".into(),
        Some(at) => format!("Updated {}", ago(at, view.now)),
        None => String::new(),
    };
    canvas.text(&footer, Weight::Regular, 11.0, left, baseline, Align::Left, &muted);
}

/// Which limit row the mouse is on, so the panel is redrawn when that changes.
pub fn limit_at(rows: Rows, (x, y): (f32, f32)) -> Option<usize> {
    if !(PANEL_MARGIN..PANEL_MARGIN + PANEL_WIDTH).contains(&x) {
        return None;
    }
    let mut top = PANEL_MARGIN + PAD + rows.gauges as f32 * ROW + GAP - 4.0;
    for service in 0..2 {
        let row = ((y - top - HEADER) / LIMIT).floor();
        if row >= 0.0 && (row as usize) < rows.limits[service] {
            return Some(service * 100 + row as usize);
        }
        top += rows.service_height(service) + GAP;
    }
    None
}

/// The same for the rows of the games page.
pub fn game_row_at(rows: Rows, (x, y): (f32, f32)) -> Option<usize> {
    if !(PANEL_MARGIN..PANEL_MARGIN + PANEL_WIDTH).contains(&x) {
        return None;
    }
    (0..rows.game_count).find_map(|game| {
        let row = ((y - rows.game_top(game) - HEADER) / LIMIT).floor();
        (row >= 0.0 && (row as usize) < rows.games[game].bars).then_some(game * 100 + row as usize)
    })
}

/// A filled line from 0 to 100 percent, with the newest reading at the right.
fn chart(canvas: &mut Canvas, gauge: &Gauge, (left, top, width, height): Area) {
    canvas.fill(rounded(left, top, width, height, 5.0), &paint(WHITE, 0.05));
    if gauge.history.len() < 2 {
        return;
    }
    let right = left + width;
    let step = width / (HISTORY - 1) as f32;
    let start = right - (gauge.history.len() - 1) as f32 * step;
    // Room for the line's own width at 0 and 100.
    let points = || {
        let y = |value: f32| top + height - 1.0 - (value / 100.0).clamp(0.0, 1.0) * (height - 2.0);
        gauge.history.iter().enumerate().map(move |(i, value)| (start + i as f32 * step, y(*value)))
    };
    let mut area = polyline(points());
    area.line_to(right, top + height);
    area.line_to(start, top + height);
    area.close();
    canvas.fill(area.finish(), &paint(gauge.color, 0.20));
    canvas.line(polyline(points()).finish(), 1.5, &paint(gauge.color, 1.0));
}

/// Scales a drawn picture about a point and fades it, for the opening animation.
pub fn zoomed(source: &Pixmap, target: &mut Pixmap, zoom: f32, anchor: (f32, f32)) {
    target.fill(Color::TRANSPARENT);
    let view = Transform::from_translate(anchor.0, anchor.1).pre_scale(zoom, zoom).pre_translate(-anchor.0, -anchor.1);
    let quality = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    target.draw_pixmap(0, 0, source.as_ref(), &quality, view, None);
}

// ---------------------------------------------------------------- tray icon

/// A plain disc that fills with the RAM in use, legible at 16 pixels.
pub fn tray(size: u32, percent: f32) -> Option<Pixmap> {
    let color = heat(RAM, percent);
    let mut pixmap = Pixmap::new(size, size)?;
    let side = size as f32;
    let half = side / 2.0;
    let surface = side * (1.0 - percent / 100.0);
    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
        let (x, y) = ((index as u32 % size) as f32 + 0.5, (index as u32 / size) as f32 + 0.5);
        let distance = ((x - half).powi(2) + (y - half).powi(2)).sqrt();
        let cover = (half - distance).clamp(0.0, 1.0);
        let ring = (distance - half + side * 0.13 + 0.5).clamp(0.0, 1.0);
        let wet = (y - surface + 0.5).clamp(0.0, 1.0);
        let inner = mix([0.10, 0.11, 0.15], color, wet);
        *pixel = premultiplied(mix(inner, color, ring).map(|c| c * cover), cover);
    }
    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::GpuUse;

    #[test]
    fn controls_stay_on_the_card_and_do_not_overlap() {
        let mut games = [GameRows { bars: 0, login: true, edit: true, countdown: true }; MAX_GAMES];
        games[1] = GameRows { bars: 3, login: false, edit: true, countdown: true };
        for (page, rows) in [(Page::Usage, 2), (Page::Usage, 4), (Page::Games, 2), (Page::Settings, 4)]
            .map(|(p, gauges)| (p, Rows { gauges, limits: [3, 0], games, game_count: gauges }))
        {
            let (width, height) = panel_size(page, rows);
            let all = targets(page, rows);
            for (i, (action, (x, y, w, h))) in all.iter().enumerate() {
                assert!(*x >= PANEL_MARGIN && x + w <= width - PANEL_MARGIN, "{action:?}");
                assert!(*y >= PANEL_MARGIN && y + h <= height - PANEL_MARGIN, "{action:?}");
                for (other, (ox, oy, ow, oh)) in &all[i + 1..] {
                    let apart = x + w <= *ox || ox + ow <= *x || y + h <= *oy || oy + oh <= *y;
                    assert!(apart, "{action:?} and {other:?}");
                }
                assert_eq!(action_at(page, rows, (x + w / 2.0, y + h / 2.0)), Some(*action));
            }
        }
    }

    #[test]
    fn limit_rows_are_found_where_they_are_drawn() {
        let rows = Rows { gauges: 3, limits: [2, 0], ..Rows::default() };
        let first = PANEL_MARGIN + PAD + 3.0 * ROW + GAP - 4.0 + HEADER;
        let at = |y| limit_at(rows, (100.0, y));
        let found = [at(first - 1.0), at(first + 1.0), at(first + LIMIT + 1.0), at(first + 2.0 * LIMIT + 40.0)];
        assert_eq!(found, [None, Some(0), Some(1), None]);
    }

    #[test]
    fn history_is_bounded_and_rows_follow_the_gpus() {
        let mut gauges = Vec::new();
        let mut sample = Sample { ram_used: 3, ram_total: 4, gpus: vec![GpuUse::default(); 2], ..Sample::default() };
        for _ in 0..HISTORY + 5 {
            record(&mut gauges, &sample, "chip");
        }
        assert_eq!((gauges.len(), gauges[1].history.len(), gauges[1].percent), (4, HISTORY, 75.0));
        sample.gpus.clear();
        record(&mut gauges, &sample, "chip");
        assert_eq!(gauges.len(), 2);
    }
}
