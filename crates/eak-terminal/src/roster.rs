//! The registry of coding agents started under a name (ADR-0129). One entry ties together the
//! terminal session, the name EAK's journal records and the WEFT identity, so an agent has one
//! name everywhere. The desktop app supplies the [`Launcher`] that knows the tools; tests supply a
//! stand-in.
//!
//! An agent's state comes from its process first, then from the tool's own hooks (`agent.hook`),
//! and only for a tool without hooks from how its screen behaves. Each answer says which of the
//! three it is; a guess is never shown as a fact.

use crate::{
    text, CreateOptions, Manager, Report, ReportedState, SessionId, SessionInfo, Source, State,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// How long a launch waits for the tool unless the caller says otherwise.
pub const LAUNCH_WAIT: Duration = Duration::from_secs(60);
/// A tool with hooks reports its start through one. When its screen has stood still this long
/// without that, it is probably asking whether to trust the folder, which comes before any hook.
const HOOK_GRACE: Duration = Duration::from_secs(15);
/// How long `agent.send` waits for the tool's hook to confirm the message.
const CONFIRM_WAIT: Duration = Duration::from_secs(15);
/// A program that takes a paste needs a moment before Enter means "submit".
const BEFORE_ENTER: Duration = Duration::from_millis(200);
/// After a message was typed the agent counts as working this long, until it shows what it does.
const JUST_TYPED: Duration = Duration::from_secs(3);
const STEP: Duration = Duration::from_millis(100);
const LONGEST_MESSAGE: usize = 100_000;
/// Characters kept of an agent's last message.
const KEPT_MESSAGE: usize = 4_000;
/// Agents that ended and are still listed.
const KEPT_ENDED: usize = 50;
/// Names that mean somebody else in EAK's journals.
const RESERVED: [&str; 5] = ["engineer", "human", "system", "eak", "external-agent"];

/// What the caller asks for.
#[derive(Debug, Clone)]
pub struct AgentRequest {
    pub name: String,
    pub tool: String,
    pub model: Option<String>,
    pub brief: Option<String>,
    pub scope: Option<String>,
    pub project_dir: PathBuf,
    pub cwd: PathBuf,
    /// Its edits change the project at once instead of becoming proposals.
    pub apply: bool,
}

/// How the tool is started for one request.
#[derive(Debug, Clone, Default)]
pub struct AgentPlan {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The tool's program name as [`crate::KNOWN_AGENTS`] spells it.
    pub program: String,
    /// The tool reports its state through `agent.hook`.
    pub hooks: bool,
    /// The first message is not in `argv`: type it once the tool is ready.
    pub type_brief: bool,
}

/// A tool the launcher knows.
#[derive(Debug, Clone, Serialize)]
pub struct AgentToolInfo {
    pub id: String,
    pub label: String,
    /// Where it is installed; `None` when it is not.
    pub path: Option<String>,
    /// Model names EAK knows the tool accepts; it may accept others.
    pub models: Vec<String>,
    /// `hook`: the tool tells EAK its state. `guess`: EAK judges by its screen.
    pub state_from: &'static str,
}

/// The part of EAK that knows the installed coding agents.
pub trait Launcher: Send + Sync {
    fn tools(&self) -> Vec<AgentToolInfo>;
    fn plan(&self, request: &AgentRequest) -> Result<AgentPlan, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Starting,
    Working,
    /// Its turn is over.
    Idle,
    /// It asks a person something.
    NeedsInput,
    /// It stopped on an error it cannot get past itself.
    Blocked,
    Exited,
}

struct Hooked {
    at: Instant,
    state: AgentState,
    detail: Option<String>,
}

struct Agent {
    tool: String,
    program: String,
    model: Option<String>,
    scope: Option<String>,
    project_dir: PathBuf,
    /// `None` while it is being launched.
    session: Option<SessionId>,
    hooks: bool,
    hooked: Option<Hooked>,
    /// Messages the tool confirmed.
    prompts: u64,
    typed: Option<(Instant, u64)>,
    last_message: Option<String>,
    last_call: Option<Value>,
    outbox: VecDeque<String>,
    sending: bool,
    order: u64,
}

#[derive(Default)]
pub(crate) struct Roster {
    agents: BTreeMap<String, Agent>,
    launcher: Option<Arc<dyn Launcher>>,
    count: u64,
}

/// One agent as `agent.list` shows it.
#[derive(Debug, Clone, Serialize)]
pub struct AgentView {
    pub name: String,
    pub state: AgentState,
    /// `process`, `hook` or `guess` (from its screen; may be wrong).
    pub state_source: &'static str,
    pub detail: String,
    pub last_message: Option<String>,
    /// Its latest EAK tool call that went through the app.
    pub last_call: Option<Value>,
    pub session_id: Option<SessionId>,
    /// Its name in the project journal and on the WEFT bus.
    pub actor: Option<String>,
    pub tool: String,
    pub model: Option<String>,
    pub scope: Option<String>,
    pub project_dir: PathBuf,
    /// Messages waiting for its turn to end.
    pub queued: usize,
}

fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    match t.char_indices().nth(n) {
        Some((at, _)) => format!("{}...", &t[..at]),
        None => t.to_string(),
    }
}

/// The journal lower-cases actor names, so a name that differs only in case would be a second
/// identity.
fn check_name(name: &str) -> Result<(), String> {
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    let first = name.chars().next().is_some_and(|c| c.is_ascii_lowercase());
    if !first || name.len() > 40 || !name.chars().all(ok) {
        return Err(format!(
            "agent name `{name}`: use 1 to 40 of a-z, 0-9, - and _, starting with a letter"
        ));
    }
    if RESERVED.contains(&name) {
        return Err(format!("agent name `{name}` is reserved"));
    }
    Ok(())
}

/// Text to type: control characters could press keys in the tool or end a paste early.
fn typeable(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

/// What a tool's event says about its state; `None` for an event that changes nothing.
fn hooked(event: &str, kind: &str, message: Option<&str>) -> Option<Hooked> {
    let (state, detail) = match (event, kind) {
        ("SessionStart", _) => (AgentState::Idle, None),
        ("UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure", _) => {
            (AgentState::Working, None)
        }
        ("PermissionRequest", _)
        | (
            "Notification",
            "permission_prompt"
            | "elicitation_dialog"
            | "elicitation_url_dialog"
            | "agent_needs_input",
        ) => (AgentState::NeedsInput, message),
        ("Stop", _) | ("Notification", "idle_prompt") => (AgentState::Idle, None),
        ("StopFailure", _) => (AgentState::Blocked, message),
        _ => return None,
    };
    Some(Hooked {
        at: Instant::now(),
        state,
        detail: detail.map(|d| clip(d, 300)),
    })
}

impl Manager {
    fn roster(&self) -> MutexGuard<'_, Roster> {
        self.roster.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Who starts the tools (the desktop app sets it once).
    pub fn set_launcher(&self, launcher: Arc<dyn Launcher>) {
        self.roster().launcher = Some(launcher);
    }

    fn launcher(&self) -> Result<Arc<dyn Launcher>, String> {
        let l = self.roster().launcher.clone();
        l.ok_or_else(|| "this EAK cannot start coding agents".to_string())
    }

    pub fn agent_tools(&self) -> Result<Vec<AgentToolInfo>, String> {
        Ok(self.launcher()?.tools())
    }

    fn view(&self, name: &str, a: &Agent) -> AgentView {
        let info = a.session.map(|s| self.info(s));
        let (state, state_source, detail) = match &info {
            None => (AgentState::Starting, "process", "being launched".into()),
            Some(Err(_)) => (
                AgentState::Exited,
                "process",
                "its terminal was closed".into(),
            ),
            Some(Ok(i)) => self.state_of(a, i),
        };
        AgentView {
            name: name.into(),
            state,
            state_source,
            detail,
            last_message: a.last_message.clone(),
            last_call: a.last_call.clone(),
            session_id: a.session,
            actor: a.session.map(|s| format!("agent:{name}@{s}")),
            tool: a.tool.clone(),
            model: a.model.clone(),
            scope: a.scope.clone(),
            project_dir: a.project_dir.clone(),
            queued: a.outbox.len(),
        }
    }

    fn state_of(&self, a: &Agent, info: &SessionInfo) -> (AgentState, &'static str, String) {
        let st = &info.status;
        if matches!(st.state, State::Completed | State::Failed | State::Ended) {
            return (AgentState::Exited, "process", st.detail.clone());
        }
        let just_typed = a
            .typed
            .is_some_and(|(at, prompts)| at.elapsed() < JUST_TYPED && prompts == a.prompts);
        if let Some(h) = &a.hooked {
            if h.state == AgentState::Idle && just_typed {
                let why = "a message was just typed".into();
                return (AgentState::Working, "guess", why);
            }
            // No hook tells that a question was answered; the next one comes after the work.
            if h.state == AgentState::NeedsInput && self.typed_after(info.id, h.at) {
                let why = "its question was answered in the terminal".into();
                return (AgentState::Working, "guess", why);
            }
            let why = h
                .detail
                .clone()
                .unwrap_or_else(|| "said by its hook".into());
            return (h.state, "hook", why);
        }
        let last = self.last_line(info.id);
        if last.is_empty() {
            let why = "it has shown nothing yet".into();
            return (AgentState::Starting, "process", why);
        }
        // An integration that is not a hook reports through `session.report_state`.
        let source = match st.source {
            Source::Integration => "hook",
            Source::Process | Source::Heuristic => "guess",
        };
        let asks = text::looks_like_prompt(&last);
        if a.hooks && source == "guess" {
            if self.still_for(info.id) < HOOK_GRACE {
                let why = "its hooks have not reported a start yet".into();
                return (AgentState::Starting, "process", why);
            }
            let why = "its hooks have not reported a start: it probably asks something first, such as whether to trust the folder";
            return (AgentState::NeedsInput, source, why.into());
        }
        let state = match st.state {
            State::Blocked => AgentState::NeedsInput,
            _ if just_typed => AgentState::Working,
            State::Running => AgentState::Working,
            _ if source == "guess" && asks => AgentState::NeedsInput,
            _ => AgentState::Idle,
        };
        (state, source, st.detail.clone())
    }

    fn last_line(&self, id: SessionId) -> String {
        let g = self.lock();
        let line = g.sessions.get(&id).filter(|s| s.shown);
        line.map(|s| s.last_line()).unwrap_or_default()
    }

    /// How long a session has printed nothing.
    fn still_for(&self, id: SessionId) -> Duration {
        let g = self.lock();
        let s = g.sessions.get(&id);
        s.map(|s| s.last_output.elapsed()).unwrap_or_default()
    }

    fn typed_after(&self, id: SessionId, at: Instant) -> bool {
        let g = self.lock();
        let typed = g.sessions.get(&id).and_then(|s| s.typed_at);
        typed.is_some_and(|t| t > at)
    }

    /// Every agent, newest first.
    pub fn agents(&self, only: Option<&str>) -> Result<Vec<AgentView>, String> {
        if let Some(name) = only {
            return self.agent(name).map(|a| vec![a]);
        }
        let r = self.roster();
        let mut all: Vec<(&String, &Agent)> = r.agents.iter().collect();
        all.sort_by_key(|(_, a)| std::cmp::Reverse(a.order));
        Ok(all.into_iter().map(|(n, a)| self.view(n, a)).collect())
    }

    pub fn agent(&self, name: &str) -> Result<AgentView, String> {
        let r = self.roster();
        match r.agents.get(name) {
            Some(a) => Ok(self.view(name, a)),
            None => {
                let names: Vec<&str> = r.agents.keys().map(String::as_str).collect();
                Err(match names.is_empty() {
                    true => format!("no agent named `{name}`: none has been launched"),
                    false => format!("no agent named `{name}`; there are: {}", names.join(", ")),
                })
            }
        }
    }

    /// The name and tool an agent was launched under, from the session it runs in.
    pub fn agent_in_session(&self, session: SessionId) -> Option<(String, String)> {
        let r = self.roster();
        let mut found = r.agents.iter().filter(|(_, a)| a.session == Some(session));
        found.next().map(|(n, a)| (n.clone(), a.tool.clone()))
    }

    /// The sessions agents were launched in.
    pub(crate) fn agent_sessions(&self) -> Vec<SessionId> {
        let r = self.roster();
        r.agents.values().filter_map(|a| a.session).collect()
    }

    /// `base`, or `base-2`, `base-3`, ... when an agent that still runs has it.
    pub fn free_agent_name(&self, base: &str) -> String {
        let r = self.roster();
        let taken = |n: &str| {
            let a = r.agents.get(n);
            a.is_some_and(|a| self.view(n, a).state != AgentState::Exited)
        };
        let mut names = std::iter::once(base.to_string())
            .chain((2..).map(|i| format!("{base}-{i}")))
            .skip_while(|n| taken(n));
        names.next().unwrap_or_else(|| base.to_string())
    }

    /// Take `name`, unless an agent that still runs has it.
    fn reserve(&self, request: &AgentRequest, plan: &AgentPlan) -> Result<(), String> {
        let name = &request.name;
        let mut r = self.roster();
        if let Some(a) = r.agents.get(name) {
            let v = self.view(name, a);
            if v.state != AgentState::Exited {
                let state = json!(v.state);
                let state = state.as_str().unwrap_or("running");
                return Err(format!(
                    "an agent named `{name}` is {state} already: use another name, or stop it first"
                ));
            }
        }
        r.count += 1;
        let agent = Agent {
            tool: request.tool.clone(),
            program: plan.program.clone(),
            model: request.model.clone(),
            scope: request.scope.clone(),
            project_dir: request.project_dir.clone(),
            session: None,
            hooks: plan.hooks,
            hooked: None,
            prompts: 0,
            typed: None,
            last_message: None,
            last_call: None,
            outbox: VecDeque::new(),
            sending: false,
            order: r.count,
        };
        r.agents.insert(name.clone(), agent);
        let mut ended: Vec<(u64, String)> = r
            .agents
            .iter()
            .filter(|(n, a)| self.view(n, a).state == AgentState::Exited)
            .map(|(n, a)| (a.order, n.clone()))
            .collect();
        ended.sort();
        let extra = ended.len().saturating_sub(KEPT_ENDED);
        for (_, n) in ended.into_iter().take(extra) {
            r.agents.remove(&n);
        }
        Ok(())
    }

    fn change<T>(&self, name: &str, f: impl FnOnce(&mut Agent) -> T) -> Option<T> {
        self.roster().agents.get_mut(name).map(f)
    }

    /// Enter an agent whose terminal session somebody else opened (Settings, AI tools).
    pub fn adopt_agent(
        &self,
        request: &AgentRequest,
        plan: &AgentPlan,
        session: SessionId,
    ) -> Result<(), String> {
        self.reserve(request, plan)?;
        self.change(&request.name, |a| a.session = Some(session));
        Ok(())
    }

    /// The space of `dir`, made when there is none.
    fn space_of(&self, dir: &Path) -> Result<u64, String> {
        let spaces = self.overview().spaces;
        match spaces.iter().find(|s| s.root == dir) {
            Some(s) => Ok(s.id),
            None => self.create_space("", dir.to_path_buf()).map(|s| s.id),
        }
    }

    /// Start a tool under a name. Returns when the tool runs (its hook said so, or its screen is
    /// drawn), or fails with the reason and leaves neither a session nor a name behind.
    pub fn launch_agent(
        self: &Arc<Self>,
        request: &AgentRequest,
        timeout: Duration,
        dry_run: bool,
    ) -> Result<Value, String> {
        check_name(&request.name)?;
        for (what, dir) in [("project_dir", &request.project_dir), ("cwd", &request.cwd)] {
            if !dir.is_dir() {
                return Err(format!("{what} is not a folder: {}", dir.display()));
            }
        }
        let launcher = self.launcher()?;
        let plan = launcher.plan(request)?;
        if plan.argv.is_empty() {
            return Err("the tool has no command to start".into());
        }
        let edits = match request.apply {
            true => "change the project at once",
            false => "proposals a person applies in EAK",
        };
        if dry_run {
            return Ok(json!({
                "dry_run": true, "name": request.name, "tool": request.tool,
                "program": plan.argv[0], "cwd": request.cwd, "project_dir": request.project_dir,
                "edits": edits, "state_from": if plan.hooks { "hook" } else { "guess" },
                "brief_typed_after_start": plan.type_brief,
            }));
        }
        self.reserve(request, &plan)?;
        let name = request.name.as_str();
        let started = self.start_agent(request, &plan, timeout);
        if let Err(why) = started {
            let session = self.change(name, |a| a.session).flatten();
            self.roster().agents.remove(name);
            if let Some(s) = session {
                let _ = self.close(s);
            }
            return Err(format!("{name} was not launched: {why}"));
        }
        match &request.brief {
            Some(brief) if plan.type_brief => self.enqueue(name, typeable(brief).trim().into()),
            // The tool submits it itself: until it does, its first idle moment is not a result.
            Some(_) => {
                self.change(name, |a| {
                    if a.prompts == 0 {
                        a.typed = Some((Instant::now(), 0));
                    }
                });
            }
            None => {}
        }
        let mut out = json!(self.agent(name)?);
        out["edits"] = json!(edits);
        if out["state"] == json!(AgentState::NeedsInput) {
            out["note"] = json!("it asks something before it starts to work: look at `agent read`, or at its tab in the Terminal workspace");
        }
        Ok(out)
    }

    fn start_agent(
        self: &Arc<Self>,
        request: &AgentRequest,
        plan: &AgentPlan,
        timeout: Duration,
    ) -> Result<(), String> {
        let name = request.name.as_str();
        let opts = CreateOptions {
            space: Some(self.space_of(&request.project_dir)?),
            name: Some(name.to_string()),
            cwd: Some(request.cwd.clone()),
            command: Some(plan.argv.clone()),
            env: plan.env.clone(),
            cols: Some(120),
            rows: Some(40),
            ..Default::default()
        };
        let id = self.create_checked(opts, None)?.id;
        self.change(name, |a| a.session = Some(id));
        let start = Instant::now();
        loop {
            let v = self.agent(name)?;
            let waited = start.elapsed();
            match (v.state, v.state_source) {
                (AgentState::Exited, _) => {
                    return Err(format!("it ended at once ({}){}", v.detail, self.said(id)))
                }
                (AgentState::Starting, _) if waited >= timeout && self.last_line(id).is_empty() => {
                    let secs = timeout.as_secs();
                    return Err(format!("it showed nothing for {secs} s"));
                }
                (_, "hook") => return Ok(()),
                (AgentState::Idle | AgentState::NeedsInput, _) => return Ok(()),
                // Drawn and still moving: it runs.
                _ if waited >= timeout => return Ok(()),
                _ => {}
            }
            std::thread::sleep(STEP);
        }
    }

    /// The last lines on a session's screen, for an error.
    fn said(&self, id: SessionId) -> String {
        match self.read_clean(id, None, Some(8)) {
            Ok((t, _, _)) if !t.trim().is_empty() => format!("; it said: {}", clip(&t, 600)),
            _ => String::new(),
        }
    }

    /// Type a message and submit it: as one paste when the program takes pastes, else on one line,
    /// because Enter inside it would submit the first part.
    fn type_message(&self, name: &str, session: SessionId, text: &str) -> Result<bool, String> {
        let paste = {
            let g = self.lock();
            let s = g.sessions.get(&session);
            s.is_some_and(|s| s.screen(None).paste)
        };
        let body = match paste {
            // Terminals send the line ends of a paste as carriage returns, Windows consoles too.
            true => format!("\x1b[200~{}\x1b[201~", text.replace('\n', "\r")),
            false => text.replace('\n', " "),
        };
        self.mark_program(session);
        self.write(session, body.as_bytes())?;
        std::thread::sleep(BEFORE_ENTER);
        self.change(name, |a| a.typed = Some((Instant::now(), a.prompts)));
        self.write(session, b"\r")?;
        Ok(paste || !text.contains('\n'))
    }

    /// Send a message to an agent and submit it.
    pub fn send_agent(
        self: &Arc<Self>,
        name: &str,
        text: &str,
        now: bool,
    ) -> Result<Value, String> {
        let text = typeable(text);
        let text = text.trim();
        if text.is_empty() {
            return Err("the message is empty".into());
        }
        if text.len() > LONGEST_MESSAGE {
            return Err(format!(
                "the message has {} bytes; the most is {LONGEST_MESSAGE}: write it to a file and send its path",
                text.len()
            ));
        }
        let v = self.agent(name)?;
        let session = match (v.state, v.session_id) {
            (AgentState::Exited, _) => {
                return Err(format!("{name} has ended ({}); launch it again", v.detail))
            }
            (_, Some(s)) => s,
            (_, None) => return Err(format!("{name} is still being launched")),
        };
        let free = v.state == AgentState::Idle && v.queued == 0;
        if !now && !free {
            if v.state == AgentState::NeedsInput && v.state_source == "guess" {
                return Err(format!(
                    "not sent: the screen of {name} looks like a question ({}), and this message would answer it. Read it with `agent read`, then send with now to type it all the same",
                    self.last_line(session).trim()
                ));
            }
            self.enqueue(name, text.to_string());
            let why = match v.state {
                AgentState::NeedsInput => "it waits for a person; the message follows once that is answered",
                AgentState::Blocked => "it stopped on an error; the message follows when it is idle again (now types it at once)",
                _ => "it is working; the message follows when its turn ends",
            };
            let queued = self.agent(name)?.queued;
            return Ok(json!({"status": "queued", "queued": queued, "why": why}));
        }
        let before = self.change(name, |a| (a.hooks, a.prompts));
        let whole = self.type_message(name, session, text)?;
        // Only the tool itself can confirm that it took the message.
        let mut out = json!({"status": "typed", "confirmed_by": null});
        if !whole {
            out["note"] = json!("sent on one line: this program does not take a pasted text");
        }
        if let Some((true, prompts)) = before {
            let end = Instant::now() + CONFIRM_WAIT;
            while Instant::now() < end {
                if self.change(name, |a| a.prompts > prompts) == Some(true) {
                    out["status"] = json!("delivered");
                    out["confirmed_by"] = json!("hook");
                    return Ok(out);
                }
                std::thread::sleep(STEP);
            }
            out["note"] = json!("the text and Enter were typed, but the tool has not confirmed the message: look at `agent read`");
        }
        Ok(out)
    }

    fn enqueue(self: &Arc<Self>, name: &str, text: String) {
        let start = self.change(name, |a| {
            a.outbox.push_back(text);
            !std::mem::replace(&mut a.sending, true)
        });
        if start == Some(true) {
            let me = Arc::clone(self);
            let name = name.to_string();
            std::thread::spawn(move || while me.send_next(&name) {});
        }
    }

    /// Type the next queued message once the agent is idle. False when there is nothing to do.
    fn send_next(&self, name: &str) -> bool {
        std::thread::sleep(STEP);
        let next = {
            let mut r = self.roster();
            let Some(a) = r.agents.get(name) else {
                return false;
            };
            let v = self.view(name, a);
            let Some(a) = r.agents.get_mut(name) else {
                return false;
            };
            if v.state == AgentState::Exited || a.outbox.is_empty() {
                a.sending = false;
                return false;
            }
            match (v.state, v.session_id) {
                (AgentState::Idle, Some(s)) => {
                    a.typed = Some((Instant::now(), a.prompts));
                    a.outbox.pop_front().map(|t| (s, t))
                }
                _ => None,
            }
        };
        if let Some((session, text)) = next {
            if let Err(e) = self.type_message(name, session, &text) {
                eprintln!("eak-terminal: message to {name} not typed: {e}");
            }
        }
        true
    }

    /// Wait until the agent is `idle` (its turn is over and nothing is queued), `done` (it ended)
    /// or `needs_input`. Comes back early, not met, when it needs a person.
    pub fn wait_agent(&self, name: &str, until: &str, timeout: Duration) -> Result<Value, String> {
        if !["idle", "done", "needs_input"].contains(&until) {
            return Err(format!(
                "until: `{until}` is not one of idle, done, needs_input"
            ));
        }
        let start = Instant::now();
        loop {
            let v = self.agent(name)?;
            let ended = v.state == AgentState::Exited;
            let stuck = matches!(v.state, AgentState::NeedsInput | AgentState::Blocked);
            let met = match until {
                "idle" => ended || (v.state == AgentState::Idle && v.queued == 0),
                "done" => ended,
                _ => stuck,
            };
            let over = start.elapsed() >= timeout;
            if met || stuck || ended || over {
                return Ok(json!({
                    "met": met, "timed_out": over && !met,
                    "waited_ms": start.elapsed().as_millis() as u64, "agent": v,
                }));
            }
            std::thread::sleep(STEP);
        }
    }

    pub fn read_agent(
        &self,
        name: &str,
        since: Option<u64>,
        lines: Option<usize>,
    ) -> Result<Value, String> {
        let v = self.agent(name)?;
        let gone = || format!("the terminal of {name} was closed, so its output is gone");
        let session = v.session_id.ok_or_else(gone)?;
        let (text, cursor, missing) = self.read_clean(session, since, lines).map_err(|_| gone())?;
        Ok(json!({
            "text": text, "cursor": cursor, "earlier_output_missing": missing, "state": v.state,
        }))
    }

    /// End an agent and close its tab. It stays listed as exited.
    pub fn stop_agent(&self, name: &str) -> Result<AgentView, String> {
        let v = self.agent(name)?;
        match v.session_id {
            None => return Err(format!("{name} is still being launched")),
            // A tab the person closed already is as good as stopped.
            Some(s) if self.info(s).is_ok() => self.close(s)?,
            Some(_) => {}
        }
        self.change(name, |a| a.outbox.clear());
        self.agent(name)
    }

    /// One event of a launched tool's own hooks. Returns false for a session without an agent.
    pub fn agent_event(
        &self,
        session: SessionId,
        event: &str,
        kind: &str,
        message: Option<&str>,
    ) -> bool {
        let new = hooked(event, kind, message);
        let report = {
            let mut r = self.roster();
            let mut agents = r.agents.values_mut();
            let Some(a) = agents.find(|a| a.session == Some(session)) else {
                return false;
            };
            if event == "UserPromptSubmit" {
                a.prompts += 1;
            }
            if let ("Stop", Some(m)) = (event, message) {
                a.last_message = Some(clip(m, KEPT_MESSAGE));
            }
            let Some(new) = new else { return true };
            let state = match new.state {
                AgentState::Idle => ReportedState::Idle,
                AgentState::NeedsInput | AgentState::Blocked => ReportedState::Blocked,
                _ => ReportedState::Working,
            };
            let report = Report {
                source: format!("{} hook", a.tool),
                state,
                message: new.detail.clone(),
                agent: Some(a.program.clone()),
            };
            a.hooked = Some(new);
            report
        };
        // The Terminal workspace shows the same state.
        let _ = self.report(session, report);
        true
    }

    /// Remember an EAK tool call made from an agent's session.
    pub fn note_call(&self, session: SessionId, tool: &str, ok: bool) {
        let mut r = self.roster();
        let mut agents = r.agents.values_mut();
        if let Some(a) = agents.find(|a| a.session == Some(session)) {
            a.last_call = Some(json!({"tool": tool, "ok": ok, "at": crate::now_secs()}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_one_spelling_and_never_somebody_else() {
        for good in ["layout", "sch-1", "a_b"] {
            check_name(good).unwrap();
        }
        for bad in [
            "",
            "Layout",
            "1st",
            "a b",
            "a@b",
            "engineer",
            &"x".repeat(41),
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_message_cannot_press_keys() {
        assert_eq!(typeable("a\x1b[201~\x03\r\nb\tc\r"), "a[201~\nb\tc");
    }

    #[test]
    fn events_map_to_states_and_unknown_ones_change_nothing() {
        let state = |e: &str, k: &str| hooked(e, k, Some("m")).map(|h| h.state);
        assert_eq!(state("SessionStart", "startup"), Some(AgentState::Idle));
        assert_eq!(state("UserPromptSubmit", ""), Some(AgentState::Working));
        let ask = Some(AgentState::NeedsInput);
        assert_eq!(state("Notification", "permission_prompt"), ask);
        assert_eq!(state("Notification", "idle_prompt"), Some(AgentState::Idle));
        assert_eq!(state("Notification", "auth_success"), None);
        assert_eq!(state("Stop", ""), Some(AgentState::Idle));
        assert_eq!(state("StopFailure", ""), Some(AgentState::Blocked));
        assert_eq!(state("SomethingNew", ""), None);
        let detail = hooked("PermissionRequest", "", Some("wants to use Bash"));
        assert_eq!(detail.unwrap().detail.unwrap(), "wants to use Bash");
    }
}
