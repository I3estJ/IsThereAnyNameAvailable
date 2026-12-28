//! Quota data, and the parsers for what each CLI reports.

use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Claude,
    ChatGpt,
}

impl Service {
    pub const ALL: [Service; 2] = [Service::Claude, Service::ChatGpt];

    pub fn name(self) -> &'static str {
        match self {
            Service::Claude => "Claude",
            Service::ChatGpt => "ChatGPT",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// One usage window, such as the 5-hour or the weekly limit.
#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub label: String,
    /// Percent of the window still available, 0 to 100.
    pub left: f32,
    /// Unix seconds.
    pub resets_at: Option<i64>,
    /// False for limits that cover one model only. Those don't drive the orb.
    pub whole_plan: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NotInstalled,
    SignedOut,
    /// The program is too old to report its limits.
    Outdated,
    Unavailable(String),
}

impl Problem {
    pub fn message(&self, service: Service) -> String {
        match (self, service) {
            (Problem::NotInstalled, Service::Claude) => "Claude Code not found".into(),
            (Problem::NotInstalled, Service::ChatGpt) => "Codex not found".into(),
            (Problem::SignedOut, Service::Claude) => "Sign in to Claude Code".into(),
            (Problem::SignedOut, Service::ChatGpt) => "Sign in to Codex".into(),
            (Problem::Outdated, _) => "Update Claude Code, then refresh".into(),
            (Problem::Unavailable(_), _) => "Can't read quota, retrying".into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ServiceState {
    /// The last good reading. It is kept when a later refresh fails.
    pub meters: Vec<Meter>,
    pub updated_at: Option<i64>,
    pub problem: Option<Problem>,
}

impl ServiceState {
    pub fn apply(&mut self, result: Result<Vec<Meter>, Problem>, now: i64) {
        match result {
            Ok(meters) => {
                self.meters = meters;
                self.updated_at = Some(now);
                self.problem = None;
            }
            Err(problem) => {
                // A signed-out account's old numbers would be misleading.
                if !matches!(problem, Problem::Unavailable(_)) {
                    self.meters.clear();
                    self.updated_at = None;
                }
                self.problem = Some(problem);
            }
        }
    }

    /// The tightest whole-plan window: what stops work first.
    pub fn tightest(&self) -> Option<f32> {
        self.meters.iter().filter(|m| m.whole_plan).map(|m| m.left).reduce(f32::min)
    }

    pub fn next_reset(&self, now: i64) -> Option<i64> {
        self.meters.iter().filter_map(|m| m.resets_at).filter(|t| *t > now).min()
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn left(used: f64) -> f32 {
    (100.0 - used).clamp(0.0, 100.0) as f32
}

/// The first Claude Code release with `usage_report`.
const CLAUDE_REPORTS_SINCE: [u32; 3] = [2, 1, 273];

fn is_outdated(version: &str) -> bool {
    let parts: Vec<u32> = version.split('.').map_while(|part| part.parse().ok()).collect();
    parts.len() == 3 && parts.as_slice() < CLAUDE_REPORTS_SINCE.as_slice()
}

/// Parses `claude -p "/usage" --output-format stream-json` output.
/// See `SDKUsageReport` in the Claude Agent SDK reference.
pub fn parse_claude(output: &str) -> Result<Vec<Meter>, Problem> {
    let mut answered = false;
    let mut outdated = false;
    for line in output.lines() {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        outdated |= msg["claude_code_version"].as_str().is_some_and(is_outdated);
        if msg["type"] != "assistant" {
            continue;
        }
        answered = true;
        let Some(report) = msg.get("usage_report").filter(|r| !r.is_null()) else {
            continue;
        };
        let Some(limits) = report["rate_limits"]["limits"].as_array() else {
            return Err(Problem::Unavailable("Claude reported no limits".into()));
        };
        let meters: Vec<Meter> = limits.iter().filter_map(claude_meter).collect();
        if meters.is_empty() {
            return Err(Problem::Unavailable("Claude reported no limits".into()));
        }
        return Ok(meters);
    }
    if answered && outdated {
        Err(Problem::Outdated)
    } else if answered {
        // Claude Code leaves the report out when there is no subscription sign-in.
        Err(Problem::SignedOut)
    } else {
        Err(Problem::Unavailable("no usage report from Claude Code".into()))
    }
}

fn claude_meter(row: &Value) -> Option<Meter> {
    let used = row["percent"].as_f64()?;
    let kind = row["kind"].as_str().unwrap_or("");
    let scope =
        row["scope"]["model"]["display_name"].as_str().or_else(|| row["scope"]["surface"]["display_name"].as_str());
    let label = match (kind, scope) {
        (_, Some(scope)) => format!("Weekly, {scope}"),
        ("session", None) => "5-hour".into(),
        ("weekly_all", None) => "Weekly".into(),
        (other, None) => capitalise(&other.replace('_', " ")),
    };
    Some(Meter {
        label,
        left: left(used),
        resets_at: row["resets_at"].as_str().and_then(parse_iso8601),
        whole_plan: scope.is_none(),
    })
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Limit".into(),
    }
}

/// Parses the reply to `account/rateLimits/read` from `codex app-server`.
pub fn parse_codex(reply: &Value) -> Result<Vec<Meter>, Problem> {
    if let Some(error) = reply.get("error") {
        let message = error["message"].as_str().unwrap_or("unknown error");
        return Err(if message.contains("authentication required") {
            Problem::SignedOut
        } else {
            Problem::Unavailable(message.into())
        });
    }
    let limits = &reply["result"]["rateLimits"];
    let meters: Vec<Meter> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = &limits[*key];
            Some(Meter {
                label: window_label(window["windowDurationMins"].as_i64()),
                left: left(window["usedPercent"].as_f64()?),
                resets_at: window["resetsAt"].as_i64(),
                whole_plan: true,
            })
        })
        .collect();
    if meters.is_empty() {
        return Err(Problem::Unavailable("Codex reported no limits".into()));
    }
    Ok(meters)
}

fn window_label(minutes: Option<i64>) -> String {
    match minutes {
        Some(10_080) => "Weekly".into(),
        Some(43_200) => "Monthly".into(),
        Some(m) if m >= 1_440 => format!("{}-day", m / 1_440),
        Some(m) if m >= 60 => format!("{}-hour", m / 60),
        Some(m) => format!("{m}-minute"),
        None => "Limit".into(),
    }
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)` to Unix seconds.
pub fn parse_iso8601(text: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let zone = text.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match zone.as_bytes().first() {
        None | Some(b'Z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let hours: i64 = zone.get(1..3)?.parse().ok()?;
            let minutes: i64 = zone.get(4..6)?.parse().ok()?;
            (hours * 3600 + minutes * 60) * if *sign == b'+' { 1 } else { -1 }
        }
        _ => return None,
    };
    // Days since 1970-01-01, counting years from March so leap days fall last.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

pub fn until(target: i64, now: i64) -> String {
    let minutes = ((target - now).max(0) + 59) / 60;
    match minutes {
        m if m >= 1_440 => format!("{}d {}h", m / 1_440, m % 1_440 / 60),
        m if m >= 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{m}m"),
    }
}

pub fn ago(then: i64, now: i64) -> String {
    match (now - then).max(0) / 60 {
        0 => "just now".into(),
        m if m < 60 => format!("{m} min ago"),
        m => format!("{}h ago", m / 60),
    }
}

/// Returns the meters that have just dropped to the alert level. `alerted` holds the
/// ones already announced, and a meter is forgotten once it recovers.
pub fn new_alerts(service: Service, meters: &[Meter], alert_at: f32, alerted: &mut Vec<String>) -> Vec<Meter> {
    let mut fresh = Vec::new();
    for meter in meters {
        let key = format!("{}/{}", service.name(), meter.label);
        let known = alerted.contains(&key);
        if meter.left > alert_at {
            alerted.retain(|k| *k != key);
        } else if !known {
            alerted.push(key);
            fresh.push(meter.clone());
        }
    }
    fresh
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLAUDE: &str = include_str!("../tests/fixtures/claude_usage.jsonl");
    const CLAUDE_SIGNED_OUT: &str = include_str!("../tests/fixtures/claude_signed_out.jsonl");

    #[test]
    fn claude_report_becomes_percent_left() {
        let meters = parse_claude(CLAUDE).unwrap();
        let rows: Vec<_> = meters.iter().map(|m| (m.label.as_str(), m.left, m.whole_plan)).collect();
        assert_eq!(rows, [("5-hour", 58.0, true), ("Weekly", 73.0, true), ("Weekly, Opus", 9.0, false)]);
        assert_eq!(meters[0].resets_at, Some(1_798_434_000));
        assert_eq!(meters[2].resets_at, None);
    }

    #[test]
    fn claude_without_a_report_is_signed_out() {
        assert_eq!(parse_claude(CLAUDE_SIGNED_OUT), Err(Problem::SignedOut));
        assert!(matches!(parse_claude("not json"), Err(Problem::Unavailable(_))));
    }

    #[test]
    fn an_old_claude_code_asks_for_an_update() {
        let output = |version: &str| {
            format!("{{\"type\":\"system\",\"claude_code_version\":\"{version}\"}}\n{{\"type\":\"assistant\"}}")
        };
        assert_eq!(parse_claude(&output("2.1.222")), Err(Problem::Outdated));
        assert_eq!(parse_claude(&output("2.1.273")), Err(Problem::SignedOut));
        assert_eq!(parse_claude(&output("2.1.358")), Err(Problem::SignedOut));
    }

    #[test]
    fn claude_null_limits_are_not_a_sign_out() {
        let line = r#"{"type":"assistant","usage_report":{"rate_limits":null}}"#;
        assert!(matches!(parse_claude(line), Err(Problem::Unavailable(_))));
    }

    #[test]
    fn codex_windows_become_percent_left() {
        let reply = json!({"id": 2, "result": {"rateLimits": {
            "primary": {"usedPercent": 35, "windowDurationMins": 300, "resetsAt": 1798434000},
            "secondary": {"usedPercent": 104, "windowDurationMins": 10080, "resetsAt": null}
        }}});
        let meters = parse_codex(&reply).unwrap();
        assert_eq!((meters[0].label.as_str(), meters[0].left), ("5-hour", 65.0));
        assert_eq!((meters[1].label.as_str(), meters[1].left), ("Weekly", 0.0));
    }

    #[test]
    fn codex_errors_are_told_apart() {
        let signed_out = json!({"error": {"code": -32600, "message":
            "codex account authentication required to read rate limits"}});
        assert_eq!(parse_codex(&signed_out), Err(Problem::SignedOut));
        let other = json!({"error": {"message": "timed out"}});
        assert!(matches!(parse_codex(&other), Err(Problem::Unavailable(_))));
    }

    #[test]
    fn iso8601_offsets_and_leap_days() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso8601("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(parse_iso8601("2024-02-29T19:00:00.5+07:00"), Some(1_709_208_000));
        assert_eq!(parse_iso8601("tomorrow"), None);
    }

    #[test]
    fn alerts_fire_once_until_recovery() {
        let meter = |left| vec![Meter { label: "5-hour".into(), left, resets_at: None, whole_plan: true }];
        let mut alerted = Vec::new();
        let mut fired = |left| new_alerts(Service::Claude, &meter(left), 20.0, &mut alerted).len();
        assert_eq!([fired(21.0), fired(20.0), fired(5.0), fired(100.0), fired(12.0)], [0, 1, 0, 0, 1]);
    }

    #[test]
    fn failures_keep_old_numbers_but_sign_out_clears_them() {
        let mut state = ServiceState::default();
        state.apply(parse_claude(CLAUDE), 10);
        assert_eq!(state.tightest(), Some(58.0));
        state.apply(Err(Problem::Unavailable("x".into())), 20);
        assert_eq!((state.meters.len(), state.updated_at), (3, Some(10)));
        state.apply(Err(Problem::SignedOut), 30);
        assert!(state.meters.is_empty());
    }
}
