//! Game modules: small PowerShell scripts in the `games` folder next to the program. Each
//! prints one line of JSON about its game. `games/README.md` describes the format.

use crate::providers::{output_of, quiet_command};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

/// More than this would not fit on a screen.
pub const MAX_GAMES: usize = 6;
pub const MAX_ROWS: usize = 3;
/// Energy at or above this part of its maximum is worth a notification.
const NEARLY_FULL: f64 = 0.9;
const TIMEOUT: Duration = Duration::from_secs(40);

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub now: f64,
    pub max: f64,
    /// Energy refills by itself, so a full bar is bad news. For a task it is good news.
    pub energy: bool,
    /// Seconds to wait, started by the user. Not running without `full_at`.
    pub countdown: bool,
    /// When the energy is full or the countdown is over, in Unix seconds.
    pub full_at: Option<i64>,
}

impl Row {
    /// The amount at a later moment: energy keeps refilling between two readings.
    pub fn amount(&self, read_at: i64, now: i64) -> f64 {
        match self.full_at {
            Some(full) if self.energy && self.now < self.max => {
                let part = (now - read_at).max(0) as f64 / (full - read_at).max(1) as f64;
                (self.now + (self.max - self.now) * part).min(self.max).floor()
            }
            _ => self.now,
        }
    }

    pub fn nearly_full(&self, amount: f64) -> bool {
        self.energy && amount >= self.max * NEARLY_FULL
    }

    pub fn done(&self) -> bool {
        !self.energy && !self.countdown && self.now >= self.max
    }

    /// Seconds left of a countdown that was started. 0 once it is over.
    pub fn left(&self, now: i64) -> Option<i64> {
        self.full_at.filter(|_| self.countdown).map(|end| (end - now).max(0))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Game {
    pub file: PathBuf,
    pub name: String,
    pub color: Option<[f32; 3]>,
    pub rows: Vec<Row>,
    pub read_at: Option<i64>,
    pub problem: Option<String>,
    /// The problem is solved by signing in.
    pub login: bool,
    /// The user types the numbers of this game.
    pub edit: bool,
}

/// What a module printed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub name: Option<String>,
    pub color: Option<[f32; 3]>,
    pub rows: Vec<Row>,
    pub problem: Option<String>,
    pub login: bool,
    pub edit: bool,
}

impl Game {
    pub fn new(file: PathBuf) -> Game {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().to_string();
        Game { file, name, ..Game::default() }
    }

    pub fn apply(&mut self, answer: Answer, now: i64) {
        if let Some(name) = answer.name {
            self.name = name;
        }
        self.color = answer.color.or(self.color);
        self.login = answer.login;
        self.edit |= answer.edit;
        if answer.problem.is_none() {
            self.rows = answer.rows;
            self.read_at = Some(now);
        } else if answer.login {
            // Someone else may sign in next. A passing problem keeps the last reading.
            self.rows.clear();
            self.read_at = None;
        }
        self.problem = answer.problem;
    }

    /// Whether a countdown of this game is running, if it has one.
    pub fn running(&self, now: i64) -> Option<bool> {
        let mut countdowns = self.rows.iter().filter(|row| row.countdown).peekable();
        countdowns.peek()?;
        Some(countdowns.any(|row| row.left(now).is_some_and(|left| left > 0)))
    }

    /// Countdowns that have just ended. Each is reported once, and not if it ended long ago.
    pub fn just_ended(&self, now: i64, alerted: &mut Vec<String>) -> Vec<String> {
        let mut fresh = Vec::new();
        for row in self.rows.iter().filter(|row| row.countdown) {
            let place = format!("{}/{}@", self.name, row.label).replace(['|', '\r', '\n'], " ");
            let key = format!("{place}{}", row.full_at.unwrap_or(0));
            if row.left(now) != Some(0) || alerted.contains(&key) {
                continue;
            }
            alerted.retain(|k| !k.starts_with(&place));
            alerted.push(key);
            if row.full_at.is_some_and(|end| now - end < 600) {
                fresh.push(row.label.clone());
            }
        }
        fresh
    }

    /// Energy that has just become nearly full. Each is reported once until it is spent.
    pub fn new_alerts(&self, alerted: &mut Vec<String>) -> Vec<String> {
        let mut fresh = Vec::new();
        for row in self.rows.iter().filter(|row| row.energy) {
            let key = format!("{}/{}", self.name, row.label).replace(['|', '\r', '\n'], " ");
            if !row.nearly_full(row.now) {
                alerted.retain(|k| *k != key);
            } else if !alerted.contains(&key) {
                alerted.push(key);
                fresh.push(format!("{}: {:.0} / {:.0}", row.label, row.now, row.max));
            }
        }
        fresh
    }
}

pub fn folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("games"))
}

/// The modules in a folder, by name. Files that start with `_` are helpers.
pub fn modules(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ps1")))
        .filter(|path| !path.file_name().unwrap_or_default().to_string_lossy().starts_with('_'))
        .collect();
    found.sort();
    found.truncate(MAX_GAMES);
    found
}

fn powershell() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), PathBuf::from);
    windows.join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

pub fn read(module: &Path) -> Answer {
    run(module, &[])
}

/// Changes the module's countdown: sets its minutes, starts or stops it, or both in that
/// order. It answers with the new state.
pub fn change(module: &Path, minutes: Option<u32>, press: bool) -> Answer {
    let mut arguments = Vec::new();
    if let Some(minutes) = minutes {
        arguments.extend(["-Set".to_string(), minutes.to_string()]);
    }
    if press {
        arguments.push("-Press".into());
    }
    run(module, &arguments)
}

/// The longest countdown that can be typed: a day.
const MOST_MINUTES: u32 = 1440;

/// Minutes being typed in the box.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typing {
    pub file: PathBuf,
    pub text: String,
}

impl Typing {
    pub fn digit(&mut self, digit: u8) {
        let text = format!("{}{digit}", self.text);
        // A number that is too high, or a zero in front, is not taken.
        if text.parse::<u32>().is_ok_and(|minutes| (1..=MOST_MINUTES).contains(&minutes)) {
            self.text = text;
        }
    }

    pub fn minutes(&self) -> Option<u32> {
        self.text.parse().ok()
    }
}

fn run(module: &Path, arguments: &[String]) -> Answer {
    let mut command = quiet_command(&powershell());
    command.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(module).args(arguments);
    output_of(command, TIMEOUT).map_or_else(|_| failed("Can't run this module"), |text| parse(&text))
}

/// Opens a window that asks for the logins a module needs.
pub fn sign_in(module: &Path) -> Option<Child> {
    ask(&module.with_file_name("_login.ps1"), module.file_stem().unwrap_or_default())
}

/// Opens a window in which the module asks for its numbers.
pub fn edit(module: &Path) -> Option<Child> {
    ask(module, "-Edit".as_ref())
}

fn ask(script: &Path, argument: &OsStr) -> Option<Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    Command::new(powershell())
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .arg(argument)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .ok()
}

fn failed(problem: &str) -> Answer {
    Answer { problem: Some(problem.into()), ..Answer::default() }
}

pub fn parse(output: &str) -> Answer {
    let last = output.lines().rev().map(|line| line.trim_start_matches('\u{feff}').trim());
    let Some(value) = last.filter(|line| line.starts_with('{')).find_map(|l| serde_json::from_str::<Value>(l).ok())
    else {
        return failed("The module gave no answer");
    };
    let mut answer = Answer {
        name: text(&value["name"], 28),
        color: value["color"].as_str().and_then(color),
        rows: value["rows"].as_array().into_iter().flatten().filter_map(row).take(MAX_ROWS).collect(),
        problem: text(&value["problem"], 38),
        login: value["login"] == true,
        edit: value["edit"] == true,
    };
    if answer.rows.is_empty() && answer.problem.is_none() {
        answer.problem = Some("The module gave no numbers".into());
    }
    answer
}

fn row(value: &Value) -> Option<Row> {
    let number = |key: &str| value[key].as_f64().filter(|n| *n >= 0.0);
    Some(Row {
        label: text(&value["label"], 20)?,
        now: number("now")?,
        max: number("max").filter(|max| *max > 0.0)?,
        energy: value["energy"] == true,
        countdown: value["countdown"] == true,
        full_at: value["full_at"].as_i64().filter(|at| *at > 0),
    })
}

fn text(value: &Value, longest: usize) -> Option<String> {
    let text: String = value.as_str()?.trim().chars().take(longest).collect();
    (!text.is_empty()).then_some(text)
}

fn color(text: &str) -> Option<[f32; 3]> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
    let number = u32::from_str_radix(digits, 16).ok()?;
    Some([16, 8, 0].map(|shift| (number >> shift & 0xff) as f32 / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r##"{"name":"Some Game","color":"#ff8000","rows":[
        {"label":"Energy","now":100,"max":200,"energy":true,"full_at":2000},{"label":"Daily","now":4,"max":4}]}"##;

    fn good() -> Answer {
        parse(&format!("noise\n{}\n", GOOD.replace('\n', "")))
    }

    #[test]
    fn an_answer_is_read_and_energy_refills() {
        let answer = good();
        assert_eq!((answer.name.as_deref(), answer.rows.len()), (Some("Some Game"), 2));
        assert_eq!(answer.color.unwrap()[0], 1.0);
        let (energy, daily) = (&answer.rows[0], &answer.rows[1]);
        let at = |now| energy.amount(1000, now);
        assert_eq!([at(900), at(1000), at(1500), at(2000), at(9000)], [100.0, 100.0, 150.0, 200.0, 200.0]);
        assert!(energy.nearly_full(180.0) && !energy.nearly_full(179.0) && !energy.done());
        assert!(daily.done() && !daily.nearly_full(4.0));
    }

    #[test]
    fn bad_answers_become_a_problem() {
        for output in ["", "hello", "{broken", "{}", r#"{"rows":[{"label":"x","now":1,"max":0}]}"#] {
            assert!(parse(output).problem.is_some(), "{output}");
        }
    }

    #[test]
    fn a_passing_problem_keeps_the_last_reading() {
        let mut game = Game::new("games/some.ps1".into());
        game.apply(good(), 1000);
        game.apply(failed("offline"), 1100);
        assert_eq!((game.rows.len(), game.read_at, game.name.as_str()), (2, Some(1000), "Some Game"));
        game.apply(parse(r#"{"problem":"Not connected","login":true}"#), 1200);
        assert_eq!((game.rows.len(), game.read_at, game.login), (0, None, true));
    }

    #[test]
    fn only_sensible_minutes_can_be_typed() {
        let typed = |digits: &[u8]| {
            let mut typing = Typing::default();
            digits.iter().for_each(|digit| typing.digit(*digit));
            typing.minutes()
        };
        assert_eq!([typed(&[]), typed(&[0]), typed(&[0, 4, 5])], [None, None, Some(45)]);
        assert_eq!(
            [typed(&[1, 4, 4, 0]), typed(&[1, 4, 4, 1]), typed(&[5, 0, 0, 0])],
            [Some(1440), Some(144), Some(500)]
        );
    }

    #[test]
    fn a_countdown_ends_once() {
        let mut game = Game::new("games/some.ps1".into());
        let start =
            |end: &str| parse(&format!(r#"{{"rows":[{{"label":"Run","now":0,"max":60,"countdown":true{end}}}]}}"#));
        game.apply(start(""), 0);
        assert_eq!((game.running(0), game.rows[0].left(0)), (Some(false), None));
        game.apply(start(r#","full_at":1000"#), 940);
        assert_eq!(
            (game.running(999), game.running(1000), game.rows[0].left(970)),
            (Some(true), Some(false), Some(30))
        );
        let mut alerted = vec!["Claude/5-hour".to_string()];
        let mut ended = |now| game.just_ended(now, &mut alerted).len();
        assert_eq!([ended(999), ended(1000), ended(1001)], [0, 1, 0]);
        assert_eq!(game.just_ended(9000, &mut Vec::new()).len(), 0);
        assert_eq!(good().rows.iter().filter(|row| row.countdown).count(), 0);
    }

    #[test]
    fn nearly_full_energy_is_reported_once() {
        let mut game = Game::new("games/some.ps1".into());
        let mut alerted = Vec::new();
        let mut fired = |now| {
            game.rows =
                vec![Row { label: "Energy".into(), now, max: 200.0, energy: true, countdown: false, full_at: None }];
            game.new_alerts(&mut alerted).len()
        };
        assert_eq!([fired(100.0), fired(180.0), fired(200.0), fired(20.0), fired(190.0)], [0, 1, 0, 0, 1]);
    }
}
