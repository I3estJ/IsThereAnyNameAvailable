//! The widget's settings, kept as `itana.ini` next to the program.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The orb is always on the desktop.
    #[default]
    Floating,
    /// Out of sight until the mouse slides down a screen edge.
    Edge,
}

/// The screen edge to slide along in hidden mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    Left,
    #[default]
    Right,
}

/// Choices on the settings page: seconds between PC readings, minutes between quota
/// readings, the percent left at which to notify, and the seconds a panel that slid out
/// stays once the mouse has left it.
pub const INTERVALS: [u32; 4] = [1, 2, 5, 10];
pub const QUOTA_MINUTES: [u32; 6] = [1, 2, 5, 10, 15, 30];
pub const ALERTS: [u32; 10] = [5, 10, 15, 20, 25, 30, 35, 40, 45, 50];
pub const CLOSE_AFTER: [u32; 7] = [1, 2, 3, 5, 10, 20, 30];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub side: Side,
    /// Top-left corner of the orb window, in screen pixels.
    pub position: Option<(i32, i32)>,
    pub interval: u32,
    pub quota_minutes: u32,
    pub alert_at: u32,
    pub close_after: u32,
    /// Which Claude Code profile to read. Empty means Claude Code's default.
    pub claude_config_dir: Option<PathBuf>,
    /// Set these only if the widget can't find the programs itself.
    pub claude_path: Option<PathBuf>,
    pub codex_path: Option<PathBuf>,
    /// Quota alerts already shown.
    pub alerted: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Floating,
            side: Side::Right,
            position: None,
            interval: 1,
            quota_minutes: 5,
            alert_at: 20,
            close_after: 2,
            claude_config_dir: None,
            claude_path: None,
            codex_path: None,
            alerted: Vec::new(),
        }
    }
}

impl Settings {
    fn parse(text: &str) -> Settings {
        let mut settings = Settings::default();
        let (mut x, mut y) = (None, None);
        for (key, value) in text.trim_start_matches('\u{feff}').lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "mode" if value == "hidden" => settings.mode = Mode::Edge,
                "side" if value == "left" => settings.side = Side::Left,
                "x" => x = value.parse().ok(),
                "y" => y = value.parse().ok(),
                "interval" => settings.interval = value.parse().unwrap_or(1).clamp(1, 60),
                "quota_minutes" => settings.quota_minutes = value.parse().unwrap_or(5).clamp(1, 120),
                "alert_at" => settings.alert_at = value.parse().unwrap_or(20).min(100),
                "close_after" => settings.close_after = value.parse().unwrap_or(2).clamp(1, 600),
                "claude_config_dir" => settings.claude_config_dir = path(value),
                "claude_path" => settings.claude_path = path(value),
                "codex_path" => settings.codex_path = path(value),
                "alerted" => settings.alerted = value.split('|').filter(|s| !s.is_empty()).map(Into::into).collect(),
                _ => {}
            }
        }
        settings.position = x.zip(y);
        settings
    }

    fn text(&self) -> String {
        let mode = if self.mode == Mode::Edge { "hidden" } else { "floating" };
        let side = if self.side == Side::Left { "left" } else { "right" };
        let mut text = format!(
            "mode={mode}\r\nside={side}\r\ninterval={}\r\nquota_minutes={}\r\nalert_at={}\r\nclose_after={}\r\n",
            self.interval, self.quota_minutes, self.alert_at, self.close_after
        );
        for (key, path) in [
            ("claude_config_dir", &self.claude_config_dir),
            ("claude_path", &self.claude_path),
            ("codex_path", &self.codex_path),
        ] {
            let path = path.as_deref().unwrap_or(Path::new("")).display();
            text += &format!("{key}={path}\r\n");
        }
        text += &format!("alerted={}\r\n", self.alerted.join("|"));
        if let Some((x, y)) = self.position {
            text += &format!("x={x}\r\ny={y}\r\n");
        }
        text
    }

    pub fn load() -> Settings {
        file().and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(Settings::default, |t| Self::parse(&t))
    }

    pub fn save(&self) {
        if let Some(path) = file() {
            let _ = std::fs::write(path, self.text());
        }
    }
}

fn path(text: &str) -> Option<PathBuf> {
    (!text.is_empty()).then(|| text.into())
}

fn file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("itana.ini"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let settings = Settings {
            mode: Mode::Edge,
            side: Side::Left,
            position: Some((-1200, 40)),
            interval: 5,
            close_after: 10,
            claude_config_dir: Some("C:\\some where\\x=y".into()),
            alerted: vec!["Claude/5-hour".into(), "ChatGPT/Weekly, a".into()],
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&settings.text()), settings);
        assert_eq!(Settings::parse(&Settings::default().text()), Settings::default());
    }

    #[test]
    fn a_damaged_file_falls_back() {
        assert_eq!(Settings::parse("\u{feff}hello\nx=5\ninterval=abc\nmode=?"), Settings::default());
    }
}
