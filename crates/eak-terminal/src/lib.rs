//! # eak-terminal — the terminal workspace engine
//!
//! Real operating-system pseudo-terminals (via `portable-pty`: Unix PTYs, Windows ConPTY),
//! owned by one long-lived [`Manager`] so sessions outlive any UI that shows them: switching
//! workspaces, reloading the window or opening another project never stops or re-points a
//! running process.
//!
//! Status ([`Status`]) is derived from the process first (alive / exit code, and on Unix the
//! terminal's foreground process group), then from reports sent by integrated agents through
//! the control API, and only last from output heuristics, which are always labelled
//! [`Source::Heuristic`]. See `docs/terminal-api.md` and ADR-0019.
//!
//! What this does **not** do: a session never survives an app or machine restart. Sessions
//! that were open when the app last exited are listed again as [`State::Ended`] so the user
//! can restart them deliberately; their old processes are gone.

mod agents;
pub mod api;
mod proc_info;
mod roster;
mod schema;
mod screen;
mod text;
mod welcome;

pub use proc_info::console_pids;
pub use roster::{
    AgentPlan, AgentRequest, AgentState, AgentToolInfo, AgentView, Launcher, LAUNCH_WAIT,
};
pub use text::strip_ansi;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Bytes of raw output kept per session for reattach, `read` and search.
pub const SCROLLBACK_BYTES: usize = 2 * 1024 * 1024;
/// Output silence after which a foreground job counts as quiet.
const QUIET: Duration = Duration::from_millis(1500);
/// Commands kept per session in its run history.
const HISTORY: usize = 200;
/// Quiet time before `wait --until idle` trusts an idle state.
const SETTLE: Duration = Duration::from_millis(400);
/// How long [`CreateOptions::run`] waits for a new shell's prompt before it types anyway.
const PROMPT_WAIT: Duration = Duration::from_secs(10);
/// A Windows shell that has printed nothing for this long did not come up.
const SHELL_SILENT: Duration = Duration::from_secs(30);
/// How long a terminal view gets to answer a cursor-position query before the manager does.
const ANSWER_AFTER: Duration = Duration::from_millis(700);
/// How long ending an old process may hold up its caller.
const HANG_UP_WAIT: Duration = Duration::from_secs(5);
/// The query ConPTY sends before it starts the shell: no answer, no shell.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

pub type SessionId = u64;
pub type TabId = u64;
pub type SpaceId = u64;

/// A space: a named working context bound to one root directory (a project, a worktree,
/// any folder). New sessions in a space start in its root; spaces never share sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    pub root: PathBuf,
    /// EAK project id when the space was opened for an EAK project.
    #[serde(default)]
    pub project_id: Option<String>,
}

/// What a session runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Program {
    /// An interactive shell; `None` uses the platform default ([`default_shell`]).
    Shell { path: Option<String> },
    /// A program run directly in the terminal (no shell around it).
    Command { argv: Vec<String> },
}

/// Everything needed to (re)start a session. The working directory is fixed at creation:
/// a session belongs to the project it was opened in for its whole life.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    pub program: Program,
    pub cwd: PathBuf,
    /// Display name of the project the session was opened in, if any.
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

/// Session lifecycle state shown to users and returned by the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// A job (or the session's own program) is producing output or working.
    Running,
    /// A shell sits at its prompt: the shell itself is the terminal's foreground process.
    Idle,
    /// The foreground process is blocked reading the terminal (or looks like it is; see
    /// [`Status::source`]).
    WaitingForInput,
    /// An integrated agent reported that it needs a human decision.
    Blocked,
    /// The process exited with code 0.
    Completed,
    /// The process exited non-zero, was killed by a signal, or could not start.
    Failed,
    /// The session was open when EAK last exited. Its process is gone; restart it.
    Ended,
}

/// Where a status came from, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Process facts: alive/exited, exit code, foreground process group, kernel wait state.
    Process,
    /// A report from an agent integration through the control API.
    Integration,
    /// A guess from output timing or text. Never authoritative.
    Heuristic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub state: State,
    pub source: Source,
    /// Human explanation, e.g. "foreground: cargo" or "exit code 2".
    pub detail: String,
    /// Name of the terminal's foreground process when the OS exposes it.
    pub foreground: Option<String>,
    /// Known coding agent running in the foreground (from its command line, or as named by
    /// its integration report).
    pub agent: Option<String>,
    pub exit_code: Option<i64>,
}

/// A state reported by an agent integration (`session.report_state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub source: String,
    pub state: ReportedState,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedState {
    Idle,
    Working,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Panes side by side.
    #[default]
    Row,
    /// Panes stacked.
    Column,
}

/// A tab: one or more panes, each showing one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tab {
    pub id: TabId,
    pub space: SpaceId,
    /// User-chosen tab name; `None` shows the first pane's name.
    pub name: Option<String>,
    pub direction: Direction,
    pub panes: Vec<SessionId>,
}

/// Public view of a session.
#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: String,
    pub space: SpaceId,
    pub tab: TabId,
    pub spec: Spec,
    pub pid: Option<u32>,
    pub status: Status,
    /// Total output bytes ever produced (a cursor for `read_since`).
    pub output_seq: u64,
    pub history: Vec<String>,
    pub report: Option<Report>,
    /// Unix seconds.
    pub started_at: u64,
}

/// Tabs, panes and focus: enough for any UI (or the API) to show the same layout.
#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub spaces: Vec<Space>,
    /// In display order (tabs of different spaces interleave; filter by `space`).
    pub tabs: Vec<Tab>,
    pub sessions: Vec<SessionInfo>,
    pub focused: Option<SessionId>,
    /// Increases whenever tabs, panes, focus or names change.
    pub layout_seq: u64,
    /// Windows build number (`None` elsewhere). A terminal view must know which ConPTY it shows:
    /// ConPTY keeps its own screen, so the view may not move lines by itself on a resize.
    pub windows_build: Option<u32>,
}

/// Output pushed to the UI as it arrives. `data` is always whole UTF-8 characters.
#[derive(Debug, Clone, Serialize)]
pub struct OutputEvent {
    pub id: SessionId,
    pub data: String,
    /// Output cursor after this chunk (compare with `scrollback`'s cursor on reattach).
    pub seq: u64,
}

pub type OutputSink = Arc<dyn Fn(OutputEvent) + Send + Sync>;

/// Lines printed at the top of a new shell opened in the given space folder.
pub type Welcome = Arc<dyn Fn(&Path) -> Vec<String> + Send + Sync>;

/// What `wait` waits for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "until", rename_all = "snake_case")]
pub enum WaitFor {
    /// The process exits.
    Exit,
    /// New output arrives and the session then reaches `idle` (shell back at its prompt),
    /// `waiting_for_input`, `blocked`, or exits.
    Idle,
    /// Output produced after the call contains `pattern` (ANSI codes stripped).
    Output { pattern: String },
}

struct Live {
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
}

#[derive(Clone, Copy)]
struct Exit {
    code: i64,
    signal: bool,
}

struct Session {
    name: String,
    space: SpaceId,
    tab: TabId,
    /// What it runs; `start` puts the variables of its space in front of `given_env`.
    spec: Spec,
    /// The variables its creator gave. Not saved: they can carry credentials.
    given_env: Vec<(String, String)>,
    live: Option<Live>,
    exit: Option<Exit>,
    spawn_error: Option<String>,
    ended: bool,
    /// Bumped on every (re)start so output from a replaced process is ignored.
    generation: u64,
    scroll: VecDeque<u8>,
    seq: u64,
    pending_utf8: Vec<u8>,
    last_output: Instant,
    history: Vec<String>,
    report: Option<Report>,
    started_at: u64,
    size: PtySize,
    started: Instant,
    /// `seq` when the process started: what it printed itself comes after.
    start_seq: u64,
    /// The process has printed something a person can see.
    shown: bool,
    /// The shell has shown its prompt, or somebody has typed into it.
    prompted: bool,
    /// When somebody last typed something other than a key code.
    typed_at: Option<Instant>,
    /// A program started this session or typed into it (control API, a message to an agent), so
    /// what it reads does not show that a person is there. Never taken back.
    by_program: bool,
    /// Output position of a cursor-position query nobody has answered yet.
    asked: Option<u64>,
    /// The manager answered such a query, so a late answer from a view is dropped.
    answered: bool,
}

struct Inner {
    spaces: Vec<Space>,
    sessions: BTreeMap<SessionId, Session>,
    tabs: Vec<Tab>,
    focused: Option<SessionId>,
    next_id: u64,
    layout_seq: u64,
    /// Directory and project name new sessions start in when the caller gives none.
    context: Option<(PathBuf, Option<String>, Option<String>)>,
    /// Executable names recognised as coding agents.
    agents: Vec<String>,
}

/// Owner of every terminal session in the process.
pub struct Manager {
    inner: Mutex<Inner>,
    changed: Condvar,
    sink: OutputSink,
    manifest: Option<PathBuf>,
    /// Extra environment for every session (e.g. the control-API location).
    base_env: Mutex<Vec<(String, String)>>,
    welcome: Mutex<Option<Welcome>>,
    /// The coding agents started under a name ([`roster`]). May be held while `inner` is taken,
    /// never the other way round.
    roster: Mutex<roster::Roster>,
}

/// Options for [`Manager::create`].
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateOptions {
    /// Space to open the session in; defaults to the focused session's space, then the
    /// active project's space (created on demand).
    #[serde(default)]
    pub space: Option<SpaceId>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Shell path; ignored when `command` is set.
    #[serde(default)]
    pub shell: Option<String>,
    /// Run this program directly instead of a shell.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    /// `{"NAME": "value"}` or `[["NAME", "value"]]`.
    #[serde(default, deserialize_with = "variables")]
    pub env: Vec<(String, String)>,
    /// Type this command, then Enter, once the new shell shows its prompt (a visible command the
    /// user asked for, such as `claude`).
    #[serde(default)]
    pub run: Option<String>,
    /// Put the new session in a pane next to this one instead of a new tab.
    #[serde(default)]
    pub split_of: Option<SessionId>,
    #[serde(default)]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

fn variables<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form {
        Pairs(Vec<(String, String)>),
        Map(BTreeMap<String, String>),
    }
    Ok(match Option::<Form>::deserialize(d)? {
        None => Vec::new(),
        Some(Form::Pairs(p)) => p,
        Some(Form::Map(m)) => m.into_iter().collect(),
    })
}

/// Variables that say which session this is: a caller cannot set them.
const OWN_VARIABLES: [&str; 2] = ["EAK_SESSION_ID", "EAK_TERMINAL_SESSION_ID"];

/// Saved layout: spaces, their tabs and panes, and each session's name and program. The
/// processes themselves are never saved — they cannot outlive the app.
#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    spaces: Vec<SavedSpace>,
}

#[derive(Serialize, Deserialize)]
struct SavedSpace {
    name: String,
    root: PathBuf,
    #[serde(default)]
    project_id: Option<String>,
    tabs: Vec<SavedTab>,
}

#[derive(Serialize, Deserialize)]
struct SavedTab {
    #[serde(default)]
    name: Option<String>,
    direction: Direction,
    panes: Vec<SavedPane>,
}

#[derive(Serialize, Deserialize)]
struct SavedPane {
    name: String,
    spec: Spec,
}

const MANIFEST_VERSION: u32 = 2;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The platform's default interactive shell.
pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into())
    }
}

/// Shells installed on this machine, default first.
pub fn available_shells() -> Vec<String> {
    let mut out = vec![default_shell()];
    #[cfg(windows)]
    let candidates: Vec<String> = ["pwsh.exe", "powershell.exe", "cmd.exe", "bash.exe"]
        .iter()
        .filter_map(|s| find_on_path(s))
        .chain(git_bash())
        .map(|p| p.display().to_string())
        .collect();
    #[cfg(not(windows))]
    let candidates: Vec<String> = std::fs::read_to_string("/etc/shells")
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('/') && Path::new(l).exists())
        .map(String::from)
        .collect();
    let canon = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
    for c in candidates {
        if !out.iter().any(|o| o == &c || canon(o) == canon(&c)) {
            out.push(c);
        }
    }
    out
}

/// Git Bash, which the Git for Windows installer leaves off `PATH` (only `git.exe` is on it).
#[cfg(windows)]
fn git_bash() -> Option<PathBuf> {
    let beside_git = find_on_path("git.exe")
        .and_then(|g| g.parent().and_then(Path::parent).map(Path::to_path_buf));
    let installed = [("PROGRAMFILES", "Git"), ("LOCALAPPDATA", "Programs\\Git")]
        .into_iter()
        .filter_map(|(var, dir)| std::env::var_os(var).map(|r| PathBuf::from(r).join(dir)));
    beside_git
        .into_iter()
        .chain(installed)
        .map(|root| root.join("bin").join("bash.exe"))
        .find(|p| p.is_file())
}

/// Look a program up on `PATH` (with `PATHEXT` on Windows).
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
        .split(';')
        .map(|e| e.to_ascii_lowercase())
        .chain(std::iter::once(String::new()))
        .collect();
    #[cfg(not(windows))]
    let exts = [String::new()];
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let cand = dir.join(format!("{program}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Decode as much of `buf` as forms whole UTF-8 characters, keeping an incomplete trailing
/// sequence for the next chunk. Invalid bytes become U+FFFD.
fn take_utf8(buf: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut rest: &[u8] = buf;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                rest = &[];
                break;
            }
            Err(e) => {
                let (ok, tail) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(ok).unwrap_or_default());
                match e.error_len() {
                    Some(n) => {
                        out.push('\u{FFFD}');
                        rest = &tail[n..];
                    }
                    None => {
                        rest = tail;
                        break;
                    }
                }
            }
        }
    }
    *buf = rest.to_vec();
    out
}

impl Session {
    fn push_output(&mut self, bytes: &[u8]) -> String {
        self.seq += bytes.len() as u64;
        self.last_output = Instant::now();
        self.scroll.extend(bytes);
        if self.scroll.len() > SCROLLBACK_BYTES {
            let drop = self.scroll.len() - SCROLLBACK_BYTES;
            self.scroll.drain(..drop);
            // Never start the buffer in the middle of a UTF-8 character.
            while self
                .scroll
                .front()
                .is_some_and(|b| (0x80..0xC0).contains(b))
            {
                self.scroll.pop_front();
            }
        }
        self.pending_utf8.extend_from_slice(bytes);
        take_utf8(&mut self.pending_utf8)
    }

    fn tail(&self, n: usize) -> Vec<u8> {
        let n = n.min(self.scroll.len());
        self.scroll
            .iter()
            .skip(self.scroll.len() - n)
            .copied()
            .collect()
    }

    fn scrollback(&self) -> String {
        String::from_utf8_lossy(&self.tail(self.scroll.len())).into_owned()
    }

    /// Look at output the process itself just printed (`n` bytes): is there something to see, and
    /// does it ask where the cursor is? Returns the output position of such a query.
    fn notice(&mut self, n: usize) -> Option<u64> {
        if !self.shown {
            let new = usize::try_from(self.seq - self.start_seq).unwrap_or(usize::MAX);
            let text = strip_ansi(&String::from_utf8_lossy(&self.tail(new)));
            self.shown = !text.trim().is_empty();
        }
        // The query may be split over two chunks.
        let recent = self.tail(n.saturating_add(CURSOR_QUERY.len() - 1));
        let asks = recent
            .windows(CURSOR_QUERY.len())
            .any(|w| w == CURSOR_QUERY);
        if !asks {
            return None;
        }
        self.asked = Some(self.seq);
        self.asked
    }

    /// The screen as it is after the output up to `until` (default: all of it).
    fn screen(&self, until: Option<u64>) -> screen::Screen {
        let first = self.seq - self.scroll.len() as u64;
        let n = until.map_or(self.scroll.len(), |u| {
            usize::try_from(u.saturating_sub(first)).unwrap_or(usize::MAX)
        });
        let bytes: Vec<u8> = self.scroll.iter().take(n).copied().collect();
        let mut t = screen::Screen::new(self.size.rows.into(), self.size.cols.into());
        t.feed(&String::from_utf8_lossy(&bytes));
        t
    }

    fn is_shell(&self) -> bool {
        matches!(self.spec.program, Program::Shell { .. })
    }

    /// A running Windows shell that has shown nothing yet and that nobody has typed into.
    fn coming_up(&self) -> bool {
        let runs = self.live.is_some() && self.exit.is_none();
        cfg!(windows) && runs && self.is_shell() && !self.shown && !self.prompted
    }

    fn status(&self, agents: &[String]) -> Status {
        let st = |state, source, detail: String| Status {
            state,
            source,
            detail,
            foreground: None,
            agent: None,
            exit_code: None,
        };
        if self.ended {
            return st(
                State::Ended,
                Source::Process,
                "process ended when EAK last exited; restart to run it again".into(),
            );
        }
        if let Some(err) = &self.spawn_error {
            return st(
                State::Failed,
                Source::Process,
                format!("could not start: {err}"),
            );
        }
        if let Some(exit) = self.exit {
            let ok = exit.code == 0 && !exit.signal;
            let detail = if exit.signal {
                "terminated by a signal".to_string()
            } else {
                format!("exit code {}", exit.code)
            };
            return Status {
                exit_code: Some(exit.code),
                ..st(
                    if ok { State::Completed } else { State::Failed },
                    Source::Process,
                    detail,
                )
            };
        }
        let Some(live) = &self.live else {
            return st(State::Failed, Source::Process, "no process".into());
        };
        // On Windows a shell that never came up looks like one at its prompt: both have no child.
        if self.coming_up() {
            let quiet = self.started.elapsed();
            return if quiet < SHELL_SILENT {
                let detail = "starting: the shell has not shown its prompt yet";
                st(State::Running, Source::Process, detail.into())
            } else {
                let detail = format!(
                    "the shell has printed nothing for {} s, so it did not come up; restart the session",
                    quiet.as_secs()
                );
                st(State::Failed, Source::Heuristic, detail)
            };
        }
        let fg_pid = foreground_pid(live, self.is_shell());
        let fg_name = fg_pid.and_then(proc_info::name);
        let shell_at_prompt = self.is_shell() && fg_pid.is_some() && fg_pid == live.pid;
        let quiet = self.last_output.elapsed() >= QUIET;
        // Which agent is in front: its own report names it best, then its command line.
        let detected = match (&self.report, shell_at_prompt) {
            (None, false) => fg_pid
                .or(live.pid)
                .and_then(|p| proc_info::agent(p, agents)),
            _ => None,
        };
        let one_shot = detected
            .as_ref()
            .is_some_and(|(name, argv)| agents::one_shot(name, argv));
        let agent = match (&self.report, shell_at_prompt) {
            (Some(r), false) => Some(r.agent.clone().unwrap_or_else(|| r.source.clone())),
            _ => detected.map(|(name, _)| name),
        };
        let with_fg = |s: Status| Status {
            foreground: fg_name.clone(),
            agent: agent.clone(),
            ..s
        };
        // An agent integration speaks for its own process while that process runs; once
        // the shell is back in the foreground the report is stale and ignored.
        if let (Some(r), false) = (&self.report, shell_at_prompt) {
            let state = match r.state {
                ReportedState::Idle => State::Idle,
                ReportedState::Working => State::Running,
                ReportedState::Blocked => State::Blocked,
            };
            let who = r.agent.clone().unwrap_or_else(|| r.source.clone());
            let detail = match &r.message {
                Some(m) => format!("{who}: {m}"),
                None => format!("reported by {who}"),
            };
            return with_fg(st(state, Source::Integration, detail));
        }
        if shell_at_prompt {
            return with_fg(st(
                State::Idle,
                Source::Process,
                "shell at its prompt".into(),
            ));
        }
        // A one-shot run (`claude -p "..."`) prints nothing until it is done and asks nothing.
        if let (Some(a), true) = (&agent, one_shot) {
            return with_fg(st(
                State::Running,
                Source::Process,
                format!("{a} is working on one request and prints its answer at the end"),
            ));
        }
        if let Some(pid) = fg_pid {
            if quiet && proc_info::reading_terminal(pid) {
                return with_fg(st(
                    State::WaitingForInput,
                    Source::Process,
                    "foreground process is blocked reading the terminal".into(),
                ));
            }
        }
        if quiet && text::looks_like_prompt(&self.last_line()) {
            return with_fg(st(
                State::WaitingForInput,
                Source::Heuristic,
                "output stopped at what looks like a question".into(),
            ));
        }
        // An agent's own screen moves while it works (a spinner, a timer) and stands still when it
        // waits for a person. It is never idle: the shell has not got its prompt back.
        if let (Some(a), true) = (&agent, quiet) {
            return with_fg(st(
                State::WaitingForInput,
                Source::Heuristic,
                format!("the screen of {a} stands still, so it probably waits for you"),
            ));
        }
        if fg_pid.is_none() && quiet && self.is_shell() {
            return with_fg(st(
                State::Idle,
                Source::Heuristic,
                "no output for a while (foreground process unknown on this OS)".into(),
            ));
        }
        if quiet && cfg!(windows) {
            // ConPTY cannot tell whether a program is blocked reading the terminal; a quiet
            // program is labelled idle by heuristic.
            let who = fg_name.as_deref().unwrap_or("the program");
            return with_fg(st(
                State::Idle,
                Source::Heuristic,
                format!("no output for a while from {who}"),
            ));
        }
        let detail = match &fg_name {
            Some(n) => format!("foreground: {n}"),
            None => "process running".into(),
        };
        with_fg(st(State::Running, Source::Process, detail))
    }

    fn last_line(&self) -> String {
        let text = strip_ansi(&String::from_utf8_lossy(&self.tail(512)));
        text.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .to_string()
    }

    fn info(&self, id: SessionId, agents: &[String]) -> SessionInfo {
        SessionInfo {
            id,
            name: self.name.clone(),
            space: self.space,
            tab: self.tab,
            spec: self.spec.clone(),
            pid: self.live.as_ref().and_then(|l| l.pid),
            status: self.status(agents),
            output_seq: self.seq,
            history: self.history.clone(),
            report: self.report.clone(),
            started_at: self.started_at,
        }
    }
}

#[cfg(unix)]
fn foreground_pid(live: &Live, _shell: bool) -> Option<u32> {
    live.master
        .process_group_leader()
        .and_then(|p| u32::try_from(p).ok())
}

/// ConPTY has no foreground process group: a shell's newest child is what runs in front of it,
/// and the shell itself when it has none (at its prompt). A non-shell program is its own
/// foreground (its children are its tools, not what the user started).
#[cfg(windows)]
fn foreground_pid(live: &Live, shell: bool) -> Option<u32> {
    let pid = live.pid?;
    if shell {
        Some(proc_info::foreground_child(pid).unwrap_or(pid))
    } else {
        Some(pid)
    }
}

#[cfg(not(any(unix, windows)))]
fn foreground_pid(_live: &Live, _shell: bool) -> Option<u32> {
    None
}

impl Manager {
    /// A manager with no saved layout.
    pub fn new(sink: OutputSink) -> Arc<Manager> {
        Self::build(sink, None)
    }

    /// A manager that saves spaces, tabs and session metadata to `manifest` and, on start,
    /// lists the sessions left over from the previous run as [`State::Ended`].
    pub fn with_manifest(sink: OutputSink, manifest: PathBuf) -> Arc<Manager> {
        Self::build(sink, Some(manifest))
    }

    fn build(sink: OutputSink, manifest: Option<PathBuf>) -> Arc<Manager> {
        let m = Arc::new(Manager {
            inner: Mutex::new(Inner {
                spaces: Vec::new(),
                sessions: BTreeMap::new(),
                tabs: Vec::new(),
                focused: None,
                next_id: 1,
                layout_seq: 0,
                context: None,
                agents: KNOWN_AGENTS.iter().map(|s| s.to_string()).collect(),
            }),
            changed: Condvar::new(),
            sink,
            manifest,
            base_env: Mutex::new(Vec::new()),
            welcome: Mutex::new(None),
            roster: Mutex::new(roster::Roster::default()),
        });
        m.restore_manifest();
        m
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves plain data behind; keep serving it.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bump(&self, g: &mut Inner) {
        g.layout_seq += 1;
        self.save_manifest(g);
    }

    fn restore_manifest(&self) {
        let Some(path) = &self.manifest else { return };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let saved: Manifest = match serde_json::from_str(&text) {
            Ok(m) => m,
            Err(e) => {
                eprintln!(
                    "eak-terminal: saved layout ignored ({}): {e}",
                    path.display()
                );
                return;
            }
        };
        if saved.version != MANIFEST_VERSION {
            return;
        }
        let mut g = self.lock();
        for sp in saved.spaces {
            let space = g.alloc();
            g.spaces.push(Space {
                id: space,
                name: sp.name,
                root: sp.root,
                project_id: sp.project_id,
            });
            for t in sp.tabs {
                let tab = g.alloc();
                let mut panes = Vec::new();
                for p in t.panes {
                    let id = g.alloc();
                    let mut s = new_session(p.name, space, tab, p.spec);
                    s.ended = true;
                    g.sessions.insert(id, s);
                    panes.push(id);
                }
                if !panes.is_empty() {
                    g.tabs.push(Tab {
                        id: tab,
                        space,
                        name: t.name,
                        direction: t.direction,
                        panes,
                    });
                }
            }
        }
        g.focused = g.tabs.first().and_then(|t| t.panes.first().copied());
        g.layout_seq += 1;
    }

    fn save_manifest(&self, g: &Inner) {
        let Some(path) = &self.manifest else { return };
        let manifest = Manifest {
            version: MANIFEST_VERSION,
            spaces: g
                .spaces
                .iter()
                .map(|sp| SavedSpace {
                    name: sp.name.clone(),
                    root: sp.root.clone(),
                    project_id: sp.project_id.clone(),
                    tabs: g
                        .tabs
                        .iter()
                        .filter(|t| t.space == sp.id)
                        .map(|t| SavedTab {
                            name: t.name.clone(),
                            direction: t.direction,
                            panes: t
                                .panes
                                .iter()
                                .filter_map(|p| g.sessions.get(p))
                                .map(|s| SavedPane {
                                    name: s.name.clone(),
                                    // Per-session environment can carry credentials; it is
                                    // never written to the layout file on disk.
                                    spec: Spec {
                                        env: Vec::new(),
                                        ..s.spec.clone()
                                    },
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&manifest)?)?;
            std::fs::rename(&tmp, path)
        };
        if let Err(e) = write() {
            eprintln!("eak-terminal: layout not saved: {e}");
        }
    }

    /// Environment added to every session started from now on.
    pub fn set_base_env(&self, env: Vec<(String, String)>) {
        *self.base_env.lock().unwrap_or_else(|e| e.into_inner()) = env;
    }

    /// What new shells print first (project, how to start an agent, which variables are withheld).
    pub fn set_welcome(&self, welcome: Welcome) {
        *self.welcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(welcome);
    }

    /// Extra agent executables to recognise (e.g. from a user's agents file), added to
    /// the built-in list. Integrations need no change to this crate.
    pub fn add_agents(&self, names: impl IntoIterator<Item = String>) {
        let mut g = self.lock();
        for n in names {
            if !n.trim().is_empty() && !g.agents.contains(&n) {
                g.agents.push(n);
            }
        }
    }

    /// The active project: used to create a space on demand when a session is opened with
    /// no space, and to bind spaces whose root is the project folder to the project id (so
    /// their sessions export `EAK_PROJECT_ID`). Existing sessions are never moved.
    pub fn set_context(
        &self,
        dir: Option<PathBuf>,
        project: Option<String>,
        project_id: Option<String>,
    ) {
        let mut g = self.lock();
        let mut bound = false;
        if let (Some(d), Some(pid)) = (&dir, &project_id) {
            for sp in g.spaces.iter_mut().filter(|s| &s.root == d) {
                if sp.project_id.as_ref() != Some(pid) {
                    sp.project_id = Some(pid.clone());
                    bound = true;
                }
            }
        }
        g.context = dir.map(|d| (d, project, project_id));
        if bound {
            self.bump(&mut g);
            drop(g);
            self.changed.notify_all();
        }
    }

    /// From now on this session does not show that a person is there. Called before the text is
    /// typed, so nobody reads it as a person's.
    pub(crate) fn mark_program(&self, id: SessionId) {
        if let Some(s) = self.lock().sessions.get_mut(&id) {
            s.by_program = true;
        }
    }

    /// Why the terminal that the processes `pids` run in (or the session `id`) does not show that a
    /// person typed, or `None`. The processes decide first: a program can change its environment.
    pub fn typed_by_program(&self, pids: &[u32], id: Option<SessionId>) -> Option<String> {
        let mut all = pids.to_vec();
        for p in pids {
            all.extend(proc_info::ancestors(*p));
        }
        all.sort_unstable();
        all.dedup();
        let named = self.agent_sessions();
        let (known, found) = {
            let g = self.lock();
            let mut found: Vec<(SessionId, bool)> = Vec::new();
            for (sid, s) in &g.sessions {
                let root = s.live.as_ref().and_then(|l| l.pid);
                if Some(*sid) == id || root.is_some_and(|p| all.contains(&p)) {
                    found.push((*sid, s.by_program));
                }
            }
            (g.agents.clone(), found)
        };
        if let Some((s, _)) = found.iter().find(|(s, by)| *by || named.contains(s)) {
            return Some(format!("a program typed into this terminal (session {s})"));
        }
        // A shell the person uses is no agent, but a program above the command may be.
        let agent = all.iter().find_map(|p| proc_info::agent_itself(*p, &known));
        agent.map(|name| format!("{name} runs this command"))
    }

    /// The folder of the active project.
    pub fn context_dir(&self) -> Option<PathBuf> {
        self.lock().context.as_ref().map(|(dir, _, _)| dir.clone())
    }

    /// Create a space bound to `root` (and to the active project when `root` is its folder).
    pub fn create_space(&self, name: &str, root: PathBuf) -> Result<Space, String> {
        if !root.is_dir() {
            return Err(format!("space root is not a directory: {}", root.display()));
        }
        let mut g = self.lock();
        let name = match name.trim() {
            "" => root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string()),
            n => n.to_string(),
        };
        let project_id = match &g.context {
            Some((dir, _, pid)) if *dir == root => pid.clone(),
            _ => None,
        };
        let id = g.alloc();
        let sp = Space {
            id,
            name,
            root,
            project_id,
        };
        g.spaces.push(sp.clone());
        self.bump(&mut g);
        drop(g);
        self.changed.notify_all();
        Ok(sp)
    }

    pub fn rename_space(&self, id: SpaceId, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("name must not be empty".into());
        }
        let mut g = self.lock();
        g.spaces
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| no_space(id))?
            .name = name.to_string();
        self.bump(&mut g);
        Ok(())
    }

    /// Remove a space and close (terminate) every session in it.
    pub fn close_space(&self, id: SpaceId) -> Result<(), String> {
        let sessions: Vec<SessionId> = {
            let g = self.lock();
            if !g.spaces.iter().any(|s| s.id == id) {
                return Err(no_space(id));
            }
            g.sessions
                .iter()
                .filter(|(_, s)| s.space == id)
                .map(|(k, _)| *k)
                .collect()
        };
        for s in sessions {
            self.close(s)?;
        }
        let mut g = self.lock();
        g.spaces.retain(|s| s.id != id);
        self.bump(&mut g);
        drop(g);
        self.changed.notify_all();
        Ok(())
    }

    /// Rename a tab; an empty name restores the default (the first pane's name).
    pub fn rename_tab(&self, tab: TabId, name: &str) -> Result<(), String> {
        let mut g = self.lock();
        let t = g
            .tabs
            .iter_mut()
            .find(|t| t.id == tab)
            .ok_or_else(|| format!("no tab {tab}"))?;
        let name = name.trim();
        t.name = (!name.is_empty()).then(|| name.chars().take(80).collect());
        self.bump(&mut g);
        Ok(())
    }

    /// Move a tab to position `index` among its space's tabs.
    pub fn move_tab(&self, tab: TabId, index: usize) -> Result<(), String> {
        let mut g = self.lock();
        let from = g
            .tabs
            .iter()
            .position(|t| t.id == tab)
            .ok_or_else(|| format!("no tab {tab}"))?;
        let t = g.tabs.remove(from);
        let slots: Vec<usize> = g
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, x)| x.space == t.space)
            .map(|(i, _)| i)
            .collect();
        let at = match slots.get(index) {
            Some(i) => *i,
            None => slots.last().map(|i| i + 1).unwrap_or(g.tabs.len()),
        };
        g.tabs.insert(at, t);
        self.bump(&mut g);
        Ok(())
    }

    fn resolve_space(&self, g: &mut Inner, opts: &CreateOptions) -> Result<SpaceId, String> {
        if let Some(target) = opts.split_of {
            return g
                .sessions
                .get(&target)
                .map(|s| s.space)
                .ok_or_else(|| no_session(target));
        }
        if let Some(sp) = opts.space {
            return if g.spaces.iter().any(|s| s.id == sp) {
                Ok(sp)
            } else {
                Err(no_space(sp))
            };
        }
        // The active project's space, created on first use.
        let (root, name, project_id) = match &g.context {
            Some((dir, name, pid)) => (dir.clone(), name.clone(), pid.clone()),
            None => match g.focused.and_then(|f| g.sessions.get(&f)) {
                Some(s) => return Ok(s.space),
                None => (home_dir(), Some("Home".to_string()), None),
            },
        };
        if let Some(sp) = g.spaces.iter().find(|s| s.root == root) {
            return Ok(sp.id);
        }
        let id = g.alloc();
        let name = name.unwrap_or_else(|| {
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string())
        });
        g.spaces.push(Space {
            id,
            name,
            root,
            project_id,
        });
        Ok(id)
    }

    /// Create a session or nothing: a program that cannot be started, or a shell that shows no
    /// prompt within `ready`, is closed again and the reason is returned.
    pub fn create_checked(
        self: &Arc<Self>,
        opts: CreateOptions,
        ready: Option<Duration>,
    ) -> Result<SessionInfo, String> {
        let info = self.create(opts)?;
        let failed = match (info.pid, ready) {
            (None, _) if info.status.state == State::Failed => Some(info.status.detail.clone()),
            (_, Some(t)) => self.wait_ready(info.id, t).err(),
            _ => None,
        };
        if let Some(why) = failed {
            let _ = self.close(info.id);
            return Err(format!("no session was created: {why}"));
        }
        self.info(info.id)
    }

    pub fn create(self: &Arc<Self>, opts: CreateOptions) -> Result<SessionInfo, String> {
        for (name, _) in &opts.env {
            if name.is_empty() || name.contains(['=', '\0']) {
                return Err(format!("env: `{name}` is not a variable name"));
            }
            if OWN_VARIABLES.iter().any(|v| name.eq_ignore_ascii_case(v)) {
                return Err(format!("env: EAK sets {name} itself"));
            }
        }
        let mut g = self.lock();
        let space = self.resolve_space(&mut g, &opts)?;
        let sp = g
            .spaces
            .iter()
            .find(|s| s.id == space)
            .cloned()
            .ok_or_else(|| no_space(space))?;
        let cwd = opts.cwd.clone().unwrap_or_else(|| sp.root.clone());
        if !cwd.is_dir() {
            return Err(format!(
                "working directory does not exist: {}",
                cwd.display()
            ));
        }
        let program = match opts.command {
            Some(argv) if !argv.is_empty() => Program::Command { argv },
            Some(_) => return Err("command must not be empty".into()),
            None => Program::Shell { path: opts.shell },
        };
        let spec = Spec {
            program,
            cwd,
            project: Some(sp.name.clone()),
            // `start` adds the variables of the space.
            env: opts.env,
        };
        let id = g.alloc();
        let tab = match opts.split_of {
            Some(target) => {
                let t = g
                    .tabs
                    .iter_mut()
                    .find(|t| t.panes.contains(&target))
                    .ok_or_else(|| no_session(target))?;
                if t.panes.len() == 1 {
                    t.direction = opts.direction.unwrap_or_default();
                }
                let at = t.panes.iter().position(|p| *p == target).unwrap_or(0) + 1;
                t.panes.insert(at, id);
                t.id
            }
            None => {
                let tab = g.alloc();
                g.tabs.push(Tab {
                    id: tab,
                    space,
                    name: None,
                    direction: Direction::Row,
                    panes: vec![id],
                });
                tab
            }
        };
        let name = opts.name.unwrap_or_else(|| {
            let names = g.sessions.values().filter(|s| s.space == space);
            default_name(&spec.program, names.map(|s| s.name.as_str()))
        });
        let mut s = new_session(name, space, tab, spec);
        s.size = PtySize {
            rows: opts.rows.unwrap_or(24).max(2),
            cols: opts.cols.unwrap_or(80).max(10),
            pixel_width: 0,
            pixel_height: 0,
        };
        g.sessions.insert(id, s);
        self.start(&mut g, id);
        g.focused = Some(id);
        self.bump(&mut g);
        let info = g.sessions[&id].info(id, &g.agents);
        drop(g);
        self.changed.notify_all();
        if let Some(command) = opts.run {
            let me = Arc::clone(self);
            std::thread::spawn(move || {
                // After the wait it is typed anyway: a prompt EAK does not recognise still reads.
                let _ = me.wait_ready(id, PROMPT_WAIT);
                // An error means the session was closed or its shell ended: nothing to type into.
                let _ = me.run(id, &command);
            });
        }
        Ok(info)
    }

    /// Wait until a new shell printed something and then sits still at its prompt. What is typed
    /// earlier can be lost (ConPTY) or echoed twice. A program that is no shell is ready at once,
    /// and so is a shell that showed its prompt before or that somebody already typed into.
    pub fn wait_ready(&self, id: SessionId, timeout: Duration) -> Result<(), String> {
        let end = Instant::now() + timeout;
        loop {
            {
                let mut g = self.lock();
                let Inner {
                    sessions, agents, ..
                } = &mut *g;
                let s = sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
                if s.live.is_none() || s.exit.is_some() {
                    let why = s.status(agents).detail;
                    return Err(format!("session {id} has no running process: {why}"));
                }
                if !s.is_shell() || s.prompted {
                    return Ok(());
                }
                let still = s.shown && s.last_output.elapsed() >= SETTLE;
                if still && s.status(agents).state == State::Idle {
                    s.prompted = true;
                    return Ok(());
                }
                if Instant::now() >= end {
                    let saw = match s.shown {
                        true => format!("its last line is \"{}\"", s.last_line().trim()),
                        false => "it has printed nothing".into(),
                    };
                    return Err(format!(
                        "the shell of session {id} showed no prompt within {} ms; {saw}",
                        timeout.as_millis()
                    ));
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait until a new Windows shell has printed something. Unlike [`Manager::wait_ready`] it does
    /// not need a prompt, so a question the shell asks at its start can be answered.
    pub fn wait_up(&self, id: SessionId, timeout: Duration) -> Result<(), String> {
        let end = Instant::now() + timeout;
        loop {
            let coming_up = {
                let g = self.lock();
                let s = g.sessions.get(&id).ok_or_else(|| no_session(id))?;
                s.coming_up()
            };
            if !coming_up {
                return Ok(());
            }
            if Instant::now() >= end {
                return Err(format!(
                    "the shell of session {id} printed nothing within {} ms, so it did not come up",
                    timeout.as_millis()
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Answer a cursor-position query that no terminal view answered: ConPTY starts the shell only
    /// after the answer, so a session opened while no view shows it used to stay dead.
    fn answer_later(self: &Arc<Self>, id: SessionId, generation: u64, asked: u64) {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(ANSWER_AFTER);
            let (writer, (row, col)) = {
                let mut g = me.lock();
                let Some(s) = g.sessions.get_mut(&id) else {
                    return;
                };
                if s.generation != generation || s.asked != Some(asked) {
                    return;
                }
                let Some(live) = &s.live else { return };
                let writer = Arc::clone(&live.writer);
                s.asked = None;
                s.answered = true;
                (writer, s.screen(None).cursor())
            };
            let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
            let _ = w
                .write_all(format!("\x1b[{row};{col}R").as_bytes())
                .and_then(|_| w.flush());
        });
    }

    /// Spawn the session's process (first start or restart). Errors are recorded on the
    /// session as a `failed` status rather than returned, so a bad shell path is visible.
    /// Returns the welcome text it put at the top of the output itself.
    fn start(self: &Arc<Self>, g: &mut Inner, id: SessionId) -> String {
        let welcome = self.welcome_lines(g, id);
        let base_env = self
            .base_env
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Inner {
            sessions, spaces, ..
        } = g;
        let Some(s) = sessions.get_mut(&id) else {
            return String::new();
        };
        // Taken from the space at every start: a session listed again after EAK was closed has none
        // saved, and the space may have been bound to its project since.
        let space = spaces.iter().find(|sp| sp.id == s.space);
        s.spec.env = space.map(project_env).unwrap_or_default();
        s.spec.env.extend(s.given_env.iter().cloned());
        s.generation += 1;
        s.exit = None;
        s.spawn_error = None;
        s.ended = false;
        s.report = None;
        s.pending_utf8.clear();
        s.started_at = now_secs();
        s.last_output = Instant::now();
        let generation = s.generation;
        // ConPTY keeps its own copy of the screen and repaints it, so on Windows the shell has to
        // print the text. A Unix terminal has no such copy: the text goes straight to the output.
        let (by_shell, text) = if cfg!(windows) {
            (welcome, String::new())
        } else {
            let text: String = welcome.iter().map(|l| format!("{l}\r\n")).collect();
            (Vec::new(), s.push_output(text.as_bytes()))
        };
        match spawn(&s.spec, s.size, id, &base_env, &by_shell) {
            Ok((live, reader, child)) => {
                s.started = Instant::now();
                s.start_seq = s.seq;
                (s.shown, s.prompted) = (false, false);
                (s.asked, s.answered) = (None, false);
                s.live = Some(live);
                let me = Arc::clone(self);
                std::thread::spawn(move || me.pump(id, generation, reader));
                let me = Arc::clone(self);
                std::thread::spawn(move || me.reap(id, generation, child));
            }
            Err(e) => {
                s.live = None;
                s.spawn_error = Some(e);
            }
        }
        text
    }

    /// The welcome lines for a shell session, made safe to hand to any shell.
    fn welcome_lines(&self, g: &Inner, id: SessionId) -> Vec<String> {
        let welcome = self
            .welcome
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (Some(f), Some(s)) = (welcome, g.sessions.get(&id).filter(|s| s.is_shell())) else {
            return Vec::new();
        };
        let Some(space) = g.spaces.iter().find(|sp| sp.id == s.space) else {
            return Vec::new();
        };
        f(&space.root).iter().map(|l| welcome::plain(l)).collect()
    }

    fn pump(self: &Arc<Self>, id: SessionId, generation: u64, mut reader: Box<dyn Read + Send>) {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let (text, seq, asked) = {
                let mut g = self.lock();
                match g.sessions.get_mut(&id) {
                    Some(s) if s.generation == generation => {
                        let t = s.push_output(&buf[..n]);
                        let asked = s.notice(n);
                        (t, s.seq, asked)
                    }
                    // Closing a ConPTY waits until its output has been read to the end: a reader
                    // that stops here made a restart hang and left the session without a process.
                    _ if cfg!(windows) => continue,
                    _ => break,
                }
            };
            if let Some(asked) = asked {
                self.answer_later(id, generation, asked);
            }
            self.changed.notify_all();
            if !text.is_empty() {
                (self.sink)(OutputEvent {
                    id,
                    data: text,
                    seq,
                });
            }
        }
    }

    fn reap(
        &self,
        id: SessionId,
        generation: u64,
        mut child: Box<dyn portable_pty::Child + Send + Sync>,
    ) {
        let status = child.wait();
        {
            let mut g = self.lock();
            if let Some(s) = g.sessions.get_mut(&id) {
                if s.generation == generation {
                    s.exit = Some(match status {
                        Ok(st) => Exit {
                            code: i64::from(st.exit_code()),
                            signal: st.signal().is_some(),
                        },
                        Err(_) => Exit {
                            code: -1,
                            signal: false,
                        },
                    });
                    s.report = None;
                    // `live` stays so the last output can still drain; the master closes
                    // when the session is restarted or closed.
                }
            }
        }
        self.changed.notify_all();
    }

    /// Everything a UI needs to draw the workspace.
    pub fn overview(&self) -> Overview {
        let g = self.lock();
        Overview {
            spaces: g.spaces.clone(),
            tabs: g.tabs.clone(),
            sessions: g
                .sessions
                .iter()
                .map(|(id, s)| s.info(*id, &g.agents))
                .collect(),
            focused: g.focused,
            layout_seq: g.layout_seq,
            windows_build: proc_info::windows_build(),
        }
    }

    pub fn info(&self, id: SessionId) -> Result<SessionInfo, String> {
        let g = self.lock();
        g.sessions
            .get(&id)
            .map(|s| s.info(id, &g.agents))
            .ok_or_else(|| no_session(id))
    }

    /// Raw scrollback (with terminal escape codes) for redrawing a terminal view, and the
    /// output cursor it ends at.
    pub fn scrollback(&self, id: SessionId) -> Result<(String, u64), String> {
        let g = self.lock();
        let s = g.sessions.get(&id).ok_or_else(|| no_session(id))?;
        Ok((s.scrollback(), s.seq))
    }

    /// Plain-text output (escape codes removed), the last `lines` lines.
    pub fn read(&self, id: SessionId, lines: Option<usize>) -> Result<String, String> {
        let (raw, _) = self.scrollback(id)?;
        let text = strip_ansi(&raw);
        Ok(match lines {
            Some(n) => {
                let all: Vec<&str> = text.lines().collect();
                all[all.len().saturating_sub(n)..].join("\n")
            }
            None => text,
        })
    }

    /// What the screen showed, line by line, without the frames a program drew over, and the output
    /// cursor it goes up to. With `since` (an earlier cursor) only the lines from the first one
    /// that is new or has changed. The flag says that output before the kept 2 MiB is missing.
    pub fn read_clean(
        &self,
        id: SessionId,
        since: Option<u64>,
        lines: Option<usize>,
    ) -> Result<(String, u64, bool), String> {
        let g = self.lock();
        let s = g.sessions.get(&id).ok_or_else(|| no_session(id))?;
        let first = s.seq - s.scroll.len() as u64;
        let now = s.screen(None).lines();
        let same = match since.filter(|c| *c > first) {
            Some(c) => {
                let before = s.screen(Some(c)).lines();
                now.iter().zip(&before).take_while(|(a, b)| a == b).count()
            }
            None => 0,
        };
        let from = lines.map_or(same, |n| same.max(now.len().saturating_sub(n)));
        let missing = first > since.unwrap_or(0);
        Ok((now[from..].join("\n"), s.seq, missing))
    }

    /// Write bytes to the session's terminal, exactly as typed.
    pub fn write(&self, id: SessionId, data: &[u8]) -> Result<(), String> {
        let writer = {
            let mut g = self.lock();
            let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
            if s.exit.is_some() || s.ended {
                return Err(format!("session {id} has no running process; restart it"));
            }
            let live = s
                .live
                .as_ref()
                .ok_or_else(|| format!("session {id} is not running"))?;
            let writer = Arc::clone(&live.writer);
            if text::reports_cursor(data) {
                s.asked = None;
                if std::mem::take(&mut s.answered) {
                    return Ok(());
                }
            } else if !data.starts_with(b"\x1b") {
                // Typed text, not a view's automatic answer.
                s.prompted = true;
                s.typed_at = Some(Instant::now());
            }
            writer
        };
        // Written outside the manager lock: a full PTY buffer must not stall output.
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(data)
            .and_then(|_| w.flush())
            .map_err(|e| e.to_string())
    }

    /// Type `command` followed by Enter, and remember it in the session's history.
    /// Returns the output cursor from before the command, for `wait(.., since)`.
    pub fn run(&self, id: SessionId, command: &str) -> Result<u64, String> {
        let seq = {
            let mut g = self.lock();
            let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
            if s.history.last().map(String::as_str) != Some(command) {
                s.history.push(command.to_string());
                if s.history.len() > HISTORY {
                    s.history.remove(0);
                }
            }
            s.seq
        };
        self.write(id, format!("{command}\r").as_bytes())?;
        Ok(seq)
    }

    pub fn resize(&self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
        let mut g = self.lock();
        let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
        let size = PtySize {
            rows: rows.max(2),
            cols: cols.max(10),
            pixel_width: 0,
            pixel_height: 0,
        };
        // A resize to the same size still makes ConPTY and full-screen programs repaint.
        if size == s.size {
            return Ok(());
        }
        s.size = size;
        if let Some(live) = &s.live {
            live.master.resize(s.size).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn rename(&self, id: SessionId, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("name must not be empty".into());
        }
        let mut g = self.lock();
        g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?.name = name.to_string();
        self.bump(&mut g);
        Ok(())
    }

    pub fn focus(&self, id: SessionId) -> Result<(), String> {
        let mut g = self.lock();
        if !g.sessions.contains_key(&id) {
            return Err(no_session(id));
        }
        g.focused = Some(id);
        g.layout_seq += 1;
        drop(g);
        self.changed.notify_all();
        Ok(())
    }

    /// Stop the current process (if any) and start the same program again in the same
    /// directory, keeping the scrollback with a marker line.
    pub fn restart(self: &Arc<Self>, id: SessionId) -> Result<SessionInfo, String> {
        let old = {
            let mut g = self.lock();
            let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
            // Detach the old process first so its last output is ignored.
            s.generation += 1;
            s.live.take()
        };
        // Hanging up may wait out a short grace period; never under the manager lock.
        let ended = old.is_none_or(hang_up);
        let mut g = self.lock();
        let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
        s.pending_utf8.clear();
        let note = match ended {
            true => "restarted",
            false => "restarted; the program before it has not ended yet",
        };
        let marker = format!("\r\n\x1b[2m--- {note} ---\x1b[0m\r\n");
        let mut text = s.push_output(marker.as_bytes());
        text.push_str(&self.start(&mut g, id));
        // The new process's output waits for the lock held here, so it is not counted yet.
        let seq = g.sessions[&id].seq;
        g.layout_seq += 1;
        let info = g.sessions[&id].info(id, &g.agents);
        drop(g);
        (self.sink)(OutputEvent {
            id,
            data: text,
            seq,
        });
        self.changed.notify_all();
        Ok(info)
    }

    /// Close a session: hang up its terminal (SIGHUP to its process, then the PTY closes
    /// so the kernel hangs up the whole terminal session) and remove it. Only processes
    /// this manager spawned are signalled.
    pub fn close(&self, id: SessionId) -> Result<(), String> {
        let mut g = self.lock();
        let mut s = g.sessions.remove(&id).ok_or_else(|| no_session(id))?;
        let live = s.live.take();
        for t in &mut g.tabs {
            t.panes.retain(|p| *p != id);
        }
        g.tabs.retain(|t| !t.panes.is_empty());
        if g.focused == Some(id) {
            let space = s.space;
            g.focused = g
                .tabs
                .iter()
                .rev()
                .find(|t| t.space == space)
                .or(g.tabs.last())
                .and_then(|t| t.panes.first().copied());
        }
        self.bump(&mut g);
        drop(g);
        if let Some(live) = live {
            hang_up(live);
        }
        self.changed.notify_all();
        Ok(())
    }

    /// Hang up every running process this manager started (app shutdown). The layout stays
    /// saved so the next run can offer to restart the sessions.
    pub fn shutdown(&self) {
        let lives: Vec<Live> = {
            let mut g = self.lock();
            g.sessions
                .values_mut()
                .filter_map(|s| s.live.take())
                .collect()
        };
        // All at once: closing the app waits for the slowest one, not for the sum.
        let ends: Vec<_> = lives.into_iter().map(begin_hang_up).collect();
        let end = Instant::now() + HANG_UP_WAIT;
        for over in ends {
            let _ = over.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
    }

    pub fn report(&self, id: SessionId, report: Report) -> Result<(), String> {
        let mut g = self.lock();
        let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
        if s.live.is_none() || s.exit.is_some() {
            return Err(format!("session {id} has no running process"));
        }
        s.report = Some(report);
        drop(g);
        self.changed.notify_all();
        Ok(())
    }

    /// Drop the integration report from `source` (the agent exited or handed back).
    pub fn release(&self, id: SessionId, source: &str) -> Result<(), String> {
        let mut g = self.lock();
        let s = g.sessions.get_mut(&id).ok_or_else(|| no_session(id))?;
        if s.report.as_ref().is_some_and(|r| r.source == source) {
            s.report = None;
        }
        drop(g);
        self.changed.notify_all();
        Ok(())
    }

    /// Block until `what` happens or `timeout` passes. Returns the status at that moment
    /// and whether the condition was met. `since` is an output cursor (from [`Manager::run`]
    /// or `SessionInfo::output_seq`); only output after it counts. Default: now.
    pub fn wait(
        &self,
        id: SessionId,
        what: &WaitFor,
        since: Option<u64>,
        timeout: Duration,
    ) -> Result<(Status, bool), String> {
        let deadline = Instant::now() + timeout;
        let mut g = self.lock();
        let now_seq = g.sessions.get(&id).ok_or_else(|| no_session(id))?.seq;
        let start_seq = since.unwrap_or(now_seq).min(now_seq);
        loop {
            let s = g.sessions.get(&id).ok_or_else(|| no_session(id))?;
            let status = s.status(&g.agents);
            let done = matches!(
                status.state,
                State::Completed | State::Failed | State::Ended
            );
            let met = match what {
                WaitFor::Exit => done,
                WaitFor::Idle => {
                    // Settled: the prompt (or question) has been quiet briefly, so a shell
                    // that has not yet forked the command is not mistaken for finished.
                    done || (s.seq > start_seq
                        && s.last_output.elapsed() >= SETTLE
                        && matches!(
                            status.state,
                            State::Idle | State::WaitingForInput | State::Blocked
                        ))
                }
                WaitFor::Output { pattern } => {
                    let new = usize::try_from(s.seq - start_seq).unwrap_or(usize::MAX);
                    strip_ansi(&String::from_utf8_lossy(&s.tail(new))).contains(pattern.as_str())
                }
            };
            let now = Instant::now();
            if met || now >= deadline {
                return Ok((status, met));
            }
            // Status also changes with time (quiet periods), so wake regularly.
            let step = (deadline - now).min(Duration::from_millis(200));
            g = self
                .changed
                .wait_timeout(g, step)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl Inner {
    fn alloc(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// Terminate a session's process: SIGHUP (then SIGKILL after a grace period) to the
/// process we spawned, then drop the PTY master so the kernel hangs up the terminal and
/// any job still attached to it receives SIGHUP too. Returns whether that was over within
/// [`HANG_UP_WAIT`]; otherwise it goes on in the background and the caller does not hang.
fn hang_up(live: Live) -> bool {
    begin_hang_up(live).recv_timeout(HANG_UP_WAIT).is_ok()
}

/// [`hang_up`] without the wait: the receiver hears when it is over.
fn begin_hang_up(mut live: Live) -> std::sync::mpsc::Receiver<()> {
    let (done, over) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = live.killer.kill();
        drop(live);
        let _ = done.send(());
    });
    over
}

/// Agent executables recognised in a session's foreground command line. Users can add
/// more (`Manager::add_agents`) without changing this crate.
pub const KNOWN_AGENTS: &[&str] = &[
    "pi",
    "opencode",
    "claude",
    "codex",
    "gemini",
    "aider",
    "amp",
    "goose",
    "crush",
    "qwen",
    "droid",
    "cursor-agent",
    "copilot",
    "kimi",
    "kiro",
    "cline",
];

fn new_session(name: String, space: SpaceId, tab: TabId, spec: Spec) -> Session {
    Session {
        name,
        space,
        tab,
        given_env: spec.env.clone(),
        spec,
        live: None,
        exit: None,
        spawn_error: None,
        ended: false,
        generation: 0,
        scroll: VecDeque::new(),
        seq: 0,
        pending_utf8: Vec::new(),
        last_output: Instant::now(),
        history: Vec::new(),
        report: None,
        started_at: now_secs(),
        size: PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        },
        started: Instant::now(),
        start_seq: 0,
        shown: false,
        prompted: false,
        typed_at: None,
        by_program: false,
        asked: None,
        answered: false,
    }
}

/// `cmd 1`, `cmd 2`, `powershell 1`: each kind counts by itself, from 1, among `taken`.
fn default_name<'a>(p: &Program, taken: impl Iterator<Item = &'a str>) -> String {
    let prog = match p {
        Program::Shell { path } => path.clone().unwrap_or_else(default_shell),
        Program::Command { argv } => argv[0].clone(),
    };
    let base = Path::new(&prog)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(prog);
    let last = taken
        .filter_map(|n| n.strip_prefix(&base)?.trim_start().parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    format!("{base} {}", last + 1)
}

/// Shared context contract with the engineering harness (docs/terminal-api.md).
fn project_env(sp: &Space) -> Vec<(String, String)> {
    let mut env = vec![("EAK_PROJECT_DIR".to_string(), sp.root.display().to_string())];
    if let Some(pid) = &sp.project_id {
        env.push(("EAK_PROJECT_ID".to_string(), pid.clone()));
    }
    env
}

fn no_space(id: SpaceId) -> String {
    format!("no space {id}")
}

fn no_session(id: SessionId) -> String {
    format!("no terminal session {id}")
}

fn home_dir() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Opt-in setting: comma-separated names of extra variables to pass through to terminals
/// (for example `MY_TOOL_TOKEN,OTHER_KEY`). Unset by default. See `docs/terminal-api.md`.
pub const PASSTHROUGH_VAR: &str = "EAK_TERMINAL_PASSTHROUGH_ENV";

/// Exact names inherited by default (compared case-insensitively so Windows spellings work).
const ENV_ALLOW: &[&str] = &[
    "PATH",
    "PATHEXT",
    "HOME",
    "USER",
    "USERNAME",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "PWD",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "HOMEDRIVE",
    "HOMEPATH",
    "COMPUTERNAME",
    "OS",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

/// Name prefixes inherited by default.
const ENV_ALLOW_PREFIX: &[&str] = &["LC_", "XDG_", "EAK_"];

/// Variables carrying credentials are never inherited by default, even under an allowed
/// prefix; only [`PASSTHROUGH_VAR`] can pass them.
fn looks_secret(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "APIKEY",
        "API_KEY",
        "PRIVATE_KEY",
    ]
    .iter()
    .any(|s| n.contains(s))
        || n.ends_with("_KEY")
}

/// The part of the launching process environment a terminal session may inherit.
fn inherited_env(
    vars: impl Iterator<Item = (String, String)>,
    passthrough: &str,
) -> Vec<(String, String)> {
    let extra: Vec<String> = passthrough
        .split(',')
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    vars.filter(|(k, _)| {
        let up = k.to_ascii_uppercase();
        extra.contains(&up)
            || (!looks_secret(&up)
                && (ENV_ALLOW.contains(&up.as_str())
                    || ENV_ALLOW_PREFIX.iter().any(|p| up.starts_with(p))))
    })
    .collect()
}

/// Credential variables set for EAK that its terminals do not get: names only, sorted. EAK's own
/// variables are not the user's and are left out.
pub fn withheld_variables() -> Vec<String> {
    withheld(
        std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()),
        &std::env::var(PASSTHROUGH_VAR).unwrap_or_default(),
    )
}

fn withheld(names: impl Iterator<Item = String>, passthrough: &str) -> Vec<String> {
    let mut out: Vec<String> = names
        .filter(|n| looks_secret(n) && !n.to_ascii_uppercase().starts_with("EAK_"))
        .filter(|n| {
            !passthrough
                .split(',')
                .any(|p| p.trim().eq_ignore_ascii_case(n))
        })
        .collect();
    out.sort();
    out
}

/// User-level install folders that a GUI app's `PATH` often lacks but a login shell has.
pub fn user_bin_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    let mut out: Vec<PathBuf> = [
        ".local/bin",
        ".opencode/bin",
        ".bun/bin",
        ".npm-global/bin",
        ".cargo/bin",
        ".deno/bin",
        "bin",
    ]
    .iter()
    .map(|d| home.join(d))
    .collect();
    if cfg!(windows) {
        out.extend(std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("npm")));
    }
    out
}

/// A session's `PATH`: EAK's own programs, what EAK was started with, then the user install
/// folders that are missing from it (a CLI installed while EAK runs is found there).
fn session_path(first: Option<&Path>, path: Option<OsString>, last: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = first.map(Path::to_path_buf).into_iter().collect();
    if let Some(p) = path {
        out.extend(std::env::split_paths(&p));
    }
    for d in last {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// The `eak` CLI installed with the app: next to the running executable (Linux and Windows
/// installs), else the per-user launcher directory the installer writes to (`~/.local/bin`,
/// macOS). `None` in development builds, where nothing is injected.
pub fn find_cli() -> Option<PathBuf> {
    let name = if cfg!(windows) { "eak.exe" } else { "eak" };
    let mut dirs = Vec::new();
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(d);
    }
    dirs.push(home_dir().join(".local").join("bin"));
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

type Spawned = (
    Live,
    Box<dyn Read + Send>,
    Box<dyn portable_pty::Child + Send + Sync>,
);

fn spawn(
    spec: &Spec,
    size: PtySize,
    id: SessionId,
    base_env: &[(String, String)],
    welcome: &[String],
) -> Result<Spawned, String> {
    let pair = native_pty_system()
        .openpty(size)
        .map_err(|e| e.to_string())?;
    let mut shell_env = Vec::new();
    let mut cmd = match &spec.program {
        Program::Shell { path } => {
            let shell = path.clone().unwrap_or_else(default_shell);
            let (args, env) = welcome::printed_by(&shell, welcome);
            shell_env = env;
            let mut c = CommandBuilder::new(shell);
            c.args(args);
            c
        }
        Program::Command { argv } => {
            let mut c = CommandBuilder::new(&argv[0]);
            c.args(&argv[1..]);
            c
        }
    };
    cmd.cwd(&spec.cwd);
    // Build the environment from an allowlist instead of inheriting everything: unrelated
    // secrets (`*_TOKEN`, `*_KEY`, ...) in the launching environment must not reach a shell.
    cmd.env_clear();
    let passthrough = std::env::var(PASSTHROUGH_VAR).unwrap_or_default();
    for (k, v) in inherited_env(std::env::vars(), &passthrough) {
        cmd.env(k, v);
    }
    // Agents in the terminal need the `eak` CLI / MCP harness installed with the app.
    let cli = find_cli();
    let user_dirs = user_bin_dirs().into_iter().filter(|d| d.is_dir()).collect();
    let paths = session_path(
        cli.as_deref().and_then(Path::parent),
        std::env::var_os("PATH"),
        user_dirs,
    );
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
    if let Some(cli) = cli {
        cmd.env("EAK_CLI", cli);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("EAK_TERMINAL", "1");
    cmd.env("EAK_TERMINAL_SESSION_ID", id.to_string());
    cmd.env("EAK_SESSION_ID", id.to_string());
    for (k, v) in shell_env.iter().chain(base_env).chain(&spec.env) {
        cmd.env(k, v);
    }
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    // The child holds the slave now; dropping ours lets EOF reach the reader on exit.
    drop(pair.slave);
    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let live = Live {
        pid: child.process_id(),
        killer: child.clone_killer(),
        writer: Arc::new(Mutex::new(writer)),
        master: pair.master,
    };
    Ok((live, reader, child))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Regression test (written, not run): terminals must not inherit unrelated secrets.
    #[test]
    fn inherited_env_drops_secrets_keeps_allowlist_and_honours_opt_in() {
        let v = |k: &str| (k.to_string(), "x".to_string());
        let all = || {
            [
                "PATH",
                "HOME",
                "LC_ALL",
                "XDG_CONFIG_HOME",
                "EAK_PROJECT_DIR",
                "GITHUB_TOKEN",
                "OPENAI_API_KEY",
                "AWS_SECRET_ACCESS_KEY",
                "EAK_API_KEY",
                "RANDOM_VAR",
            ]
            .into_iter()
            .map(v)
        };
        let names = |p: &str| -> Vec<String> {
            inherited_env(all(), p)
                .into_iter()
                .map(|(k, _)| k)
                .collect()
        };
        let got = names("");
        for k in [
            "PATH",
            "HOME",
            "LC_ALL",
            "XDG_CONFIG_HOME",
            "EAK_PROJECT_DIR",
        ] {
            assert!(got.contains(&k.to_string()), "{k} should be kept");
        }
        for k in [
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "EAK_API_KEY",
            "RANDOM_VAR",
        ] {
            assert!(!got.contains(&k.to_string()), "{k} must be dropped");
        }
        assert!(names("github_token, OPENAI_API_KEY").contains(&"GITHUB_TOKEN".to_string()));
    }

    #[test]
    fn withheld_variables_are_the_users_credentials_by_name() {
        let names = || {
            [
                "PATH",
                "OPENAI_API_KEY",
                "ANTHROPIC_API_KEY",
                "EAK_HARNESS_TOKEN_FILE",
            ]
            .into_iter()
            .map(String::from)
        };
        assert_eq!(
            withheld(names(), ""),
            ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]
        );
        // A variable the user lets through is not withheld.
        assert_eq!(withheld(names(), "openai_api_key"), ["ANTHROPIC_API_KEY"]);
    }

    #[test]
    fn default_names_count_per_kind_from_one() {
        let shell = |p: &str| Program::Shell {
            path: Some(p.into()),
        };
        let taken = ["cmd 1", "powershell 1", "cmd 2", "Claude Code"];
        let name = |p: &str, t: &[&'static str]| default_name(&shell(p), t.iter().copied());
        assert_eq!(name("cmd", &[]), "cmd 1");
        assert_eq!(name("cmd", &taken), "cmd 3");
        assert_eq!(name("powershell", &taken), "powershell 2");
        assert_eq!(name("/bin/zsh", &taken), "zsh 1");
    }

    #[test]
    fn session_path_puts_eak_first_and_adds_missing_user_folders_last() {
        let p = |s: &str| PathBuf::from(s);
        let path = std::env::join_paths([p("/usr/bin"), p("/home/u/bin")]).unwrap();
        assert_eq!(
            session_path(
                Some(Path::new("/opt/eak")),
                Some(path),
                vec![p("/home/u/bin"), p("/home/u/.local/bin")]
            ),
            [
                p("/opt/eak"),
                p("/usr/bin"),
                p("/home/u/bin"),
                p("/home/u/.local/bin")
            ]
        );
    }

    #[test]
    fn utf8_split_across_chunks_is_kept_whole() {
        let bytes = "aé€".as_bytes();
        let mut buf = bytes[..2].to_vec(); // 'a' + first byte of 'é'
        assert_eq!(take_utf8(&mut buf), "a");
        buf.extend_from_slice(&bytes[2..]);
        assert_eq!(take_utf8(&mut buf), "é€");
        assert!(buf.is_empty());
    }

    #[test]
    fn invalid_utf8_is_replaced_not_dropped() {
        let mut buf = vec![b'x', 0xFF, b'y'];
        assert_eq!(take_utf8(&mut buf), "x\u{FFFD}y");
    }

    #[test]
    fn scrollback_is_bounded_and_starts_on_a_char_boundary() {
        let mut s = new_session("t".into(), 1, 1, test_spec());
        let chunk = "é".repeat(1024);
        for _ in 0..(SCROLLBACK_BYTES / chunk.len() + 10) {
            s.push_output(chunk.as_bytes());
        }
        assert!(s.scroll.len() <= SCROLLBACK_BYTES);
        assert!(!s.scrollback().contains('\u{FFFD}'));
    }

    #[test]
    fn ended_session_status_is_explicit() {
        let mut s = new_session("t".into(), 1, 1, test_spec());
        s.ended = true;
        assert_eq!(s.status(&[]).state, State::Ended);
    }

    #[test]
    fn exit_codes_map_to_completed_or_failed() {
        let mut s = new_session("t".into(), 1, 1, test_spec());
        s.exit = Some(Exit {
            code: 0,
            signal: false,
        });
        assert_eq!(s.status(&[]).state, State::Completed);
        s.exit = Some(Exit {
            code: 3,
            signal: false,
        });
        let st = s.status(&[]);
        assert_eq!((st.state, st.exit_code), (State::Failed, Some(3)));
    }

    fn test_spec() -> Spec {
        Spec {
            program: Program::Shell { path: None },
            cwd: PathBuf::from("."),
            project: None,
            env: vec![],
        }
    }
}
