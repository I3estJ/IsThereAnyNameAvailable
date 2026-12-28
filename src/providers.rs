//! Asks each vendor's own command line program for the quota. The widget never reads,
//! stores or sends a login: the programs use the sign-in they already have.

use crate::config::Settings;
use crate::quota::{parse_claude, parse_codex, Meter, Problem, Service};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(45);

pub struct Reading {
    pub result: Result<Vec<Meter>, Problem>,
    /// The program that gave the result, for `--check`.
    pub program: Option<PathBuf>,
}

/// Tries each installed copy until one gives a quota. The desktop apps ship their own
/// copy, which may be signed in when a separately installed one is not.
pub fn read(service: Service, settings: &Settings) -> Reading {
    let mut best = Reading { result: Err(Problem::NotInstalled), program: None };
    for program in candidates(service, settings) {
        let result = match service {
            Service::Claude => read_claude(&program, settings),
            Service::ChatGpt => read_codex(&program),
        };
        let done = result.is_ok();
        // Signed out is the most useful thing to report when nothing works.
        let better = !matches!(best.result, Err(Problem::SignedOut));
        if done || better {
            best = Reading { result, program: Some(program) };
        }
        if done {
            break;
        }
    }
    best
}

fn read_claude(program: &Path, settings: &Settings) -> Result<Vec<Meter>, Problem> {
    let mut command = quiet_command(program);
    // `/usage` runs inside Claude Code. It sends no prompt to a model, so it uses no quota.
    command
        .args(["-p", "/usage", "--output-format", "stream-json", "--verbose"])
        .args(["--no-session-persistence", "--safe-mode", "--strict-mcp-config"])
        .stdin(Stdio::null());
    // An API key or a token in the environment would replace the subscription sign-in.
    for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
        command.env_remove(name);
    }
    if let Some(dir) = &settings.claude_config_dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    parse_claude(&output_of(command, TIMEOUT)?)
}

/// Everything a program prints. It is stopped if it takes too long.
pub(crate) fn output_of(command: Command, timeout: Duration) -> Result<String, Problem> {
    let mut child = Running::start(command)?;
    let mut stdout = child.stdout()?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        let _ = sender.send(output);
    });
    let output = receiver.recv_timeout(timeout).map_err(|_| Problem::Unavailable("took too long".into()))?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn read_codex(program: &Path) -> Result<Vec<Meter>, Problem> {
    let mut command = quiet_command(program);
    command.arg("app-server").stdin(Stdio::piped());
    let mut child = Running::start(command)?;
    let stdout = child.stdout()?;
    let mut stdin = child.0.stdin.take().ok_or_else(|| Problem::Unavailable("no input pipe".into()))?;

    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str::<Value>(&line) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        }
    });

    let deadline = Instant::now() + TIMEOUT;
    let mut send = |message: Value| writeln!(stdin, "{message}").map_err(|e| Problem::Unavailable(e.to_string()));
    let wait_for = |id: i64| loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let message =
            receiver.recv_timeout(remaining).map_err(|_| Problem::Unavailable("Codex did not answer".into()))?;
        if message["id"] == id && message.get("method").is_none() {
            return Ok::<Value, Problem>(message);
        }
    };

    send(json!({"id": 1, "method": "initialize", "params": {"clientInfo": {
        "name": "itana", "title": "ITANA", "version": env!("CARGO_PKG_VERSION")
    }}}))?;
    wait_for(1)?;
    send(json!({"method": "initialized"}))?;
    send(json!({"id": 2, "method": "account/rateLimits/read"}))?;
    parse_codex(&wait_for(2)?)
}

pub(crate) fn quiet_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    // An empty folder of our own, so no project's settings are picked up.
    let work = std::env::temp_dir().join("itana");
    let _ = std::fs::create_dir_all(&work);
    command.current_dir(work).stdout(Stdio::piped()).stderr(Stdio::null());
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// A child process that is always stopped, with anything it started, when dropped.
struct Running(Child, #[allow(dead_code)] Option<job::Job>);

impl Running {
    fn start(mut command: Command) -> Result<Self, Problem> {
        let child = command.spawn().map_err(|e| Problem::Unavailable(format!("could not start: {e}")))?;
        let job = job::Job::holding(&child);
        Ok(Running(child, job))
    }

    fn stdout(&mut self) -> Result<std::process::ChildStdout, Problem> {
        self.0.stdout.take().ok_or_else(|| Problem::Unavailable("no output pipe".into()))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

mod job {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::*;

    pub struct Job(HANDLE);

    impl Job {
        pub fn holding(child: &std::process::Child) -> Option<Job> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Job(handle);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of_val(&info) as u32,
                );
                AssignProcessToJobObject(handle, child.as_raw_handle() as HANDLE);
                Some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn candidates(service: Service, settings: &Settings) -> Vec<PathBuf> {
    let chosen = match service {
        Service::Claude => &settings.claude_path,
        Service::ChatGpt => &settings.codex_path,
    };
    if let Some(path) = chosen {
        return vec![path.clone()];
    }
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
    let (home, local, roaming) = (folder("USERPROFILE"), folder("LOCALAPPDATA"), folder("APPDATA"));
    let mut found = Vec::new();
    match service {
        Service::Claude => {
            found.push(home.join(".local/bin/claude.exe"));
            found.extend(on_path("claude"));
            found.push(roaming.join("npm/claude.cmd"));
            // The copies that the Claude desktop app downloads, normal and Store installs.
            found.extend(newest_inside(&roaming.join("Claude/claude-code"), "claude.exe"));
            for package in subfolders(&local.join("Packages")) {
                let name = package.file_name().unwrap_or_default().to_string_lossy().to_string();
                if name.starts_with("Claude_") {
                    let copies = package.join("LocalCache/Roaming/Claude/claude-code");
                    found.extend(newest_inside(&copies, "claude.exe"));
                }
            }
        }
        Service::ChatGpt => {
            // The copy that the ChatGPT and Codex desktop apps install.
            let desktop = local.join("OpenAI/Codex/bin");
            found.push(desktop.join("codex.exe"));
            found.extend(newest_inside(&desktop, "codex.exe"));
            found.extend(on_path("codex"));
            found.push(home.join(".bun/bin/codex.exe"));
            found.push(local.join("Programs/codex/codex.exe"));
            found.push(roaming.join("npm/codex.cmd"));
        }
    }
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found {
        // Store app aliases can't be opened as files, so check the entry itself.
        if path.is_absolute() && path.symlink_metadata().is_ok() && !unique.contains(&path) {
            unique.push(path);
        }
    }
    unique
}

fn on_path(name: &str) -> Vec<PathBuf> {
    let extensions = [".exe", ".cmd"];
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .flat_map(|dir| extensions.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .collect()
}

fn subfolders(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

/// The most recently installed `<root>/<version>/<file>`.
fn newest_inside(root: &Path, file: &str) -> Option<PathBuf> {
    subfolders(root)
        .into_iter()
        .map(|dir| dir.join(file))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .max()
        .map(|(_, path)| path)
}
