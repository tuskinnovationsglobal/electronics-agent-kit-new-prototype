//! AI tool adapters (Settings › AI tools; Traycer review §11.3, remap slice W2-E).
//!
//! EAK does not reimplement coding agents. It finds the ones installed on this computer
//! (Claude Code, Codex, ...), reads their real state with their own commands, registers EAK's
//! MCP server (`eak-mcp`) with them through their own CLI, and starts sessions either in a tab
//! of the existing Terminal workspace (the desktop does that with a [`LaunchPlan`]) or headless
//! with the output captured ([`sessions`]).
//!
//! Honesty rules (AGENTS.md):
//! - sign-in state comes from the tool's own status command; when the tool cannot tell us, the
//!   state is `None` and shown as "unknown", never as "signed in";
//! - EAK reads no credential file and stores no key for CLI tools (ADR-0017): each tool keeps
//!   its own sign-in;
//! - a tool whose connect or headless flags are not confirmed against its docs reports
//!   [`Unavailable::Unsupported`] for that action instead of guessing.
//!
//! No IR or `Command` change: design work by a connected agent still goes through `eak-mcp`,
//! the harness and `Engine::execute`.

pub mod adapters;
pub mod chat;
pub mod named;
pub mod playbook;
pub mod probe;
pub mod sessions;

pub use named::{name_session, named_plan, Named, NamedPlan};
pub use probe::{find_mcp_server, Locator};

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Name EAK registers its MCP server under in every tool.
pub const MCP_SERVER_NAME: &str = "eak";
/// The harness reads its apply mode from this variable (`eak-harness` `context::ENV_APPLY_MODE`).
pub const APPLY_MODE_ENV: &str = "EAK_HARNESS_APPLY_MODE";

/// Where a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// A normal tab in the existing Terminal workspace.
    Terminal,
    /// A background process whose output EAK captures and parses.
    Headless,
}

/// Why a tool (or one action of it) cannot be used now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum Unavailable {
    MissingBinary,
    NotSignedIn,
    /// EAK has no confirmed way to do this with this tool.
    Unsupported(String),
    Other(String),
}

/// Whether an agent integration is an in-process EAK native model provider or an external CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    NativeProvider,
    ExternalCli,
}

/// Unified capability contract (ADR-0054 / agent orchestration).
/// Honest capability flags: EAK never fakes a capability a runtime does not support.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCapabilities {
    pub kind: RuntimeKind,
    pub installed: bool,
    pub authenticated: Option<bool>,
    pub can_launch: bool,
    pub can_send_message: bool,
    pub can_stream: bool,
    pub can_stop: bool,
    pub can_interrupt: bool,
    pub can_resume: bool,
    pub can_discover_model: bool,
    pub can_access_mcp: bool,
    pub permissions: String,
}

/// One row of Settings › AI tools.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolStatus {
    pub id: String,
    pub label: String,
    /// Install page of the tool, for the "not found" row.
    pub install_url: String,
    /// The vendor's own one-line install command for this OS, when it documents one.
    pub install_command: Option<String>,
    /// What the person should know before signing in (which account, what to choose).
    pub sign_in_note: Option<String>,
    /// The tool has a command that says whether it is signed in. Without one EAK never says it is.
    pub reports_sign_in: bool,
    pub binary: Option<String>,
    pub version: Option<String>,
    /// Found, ran, and not known to be signed out.
    pub available: bool,
    pub reason: Option<Unavailable>,
    /// `None` = the tool could not tell us (shown as "unknown", never as "yes").
    pub signed_in: Option<bool>,
    /// How the tool says it is signed in (e.g. "claude.ai account"); never an account name.
    pub auth_detail: Option<String>,
    /// Names of the set variables the tool uses instead of its sign-in ([`set_key_variables`]).
    pub key_variables: Vec<String>,
    /// Signed in when those variables are left out (the same as `signed_in` when none is set).
    pub own_sign_in: Option<bool>,
    /// EAK's MCP server registered with this tool for the open project. `None` = unknown or no
    /// project open (see `connection_detail`).
    pub connected: Option<bool>,
    pub connection_detail: Option<String>,
    /// Where the registration lives (e.g. "Claude Code local scope for this project").
    pub connection_scope: Option<String>,
    pub can_connect: bool,
    pub can_login: bool,
    pub surfaces: Vec<Surface>,
    pub capabilities: RuntimeCapabilities,
}

/// How a tool reports its sign-in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Auth {
    pub signed_in: Option<bool>,
    pub detail: Option<String>,
}

/// Whether EAK's MCP server is registered with a tool for a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registration {
    /// The server program the tool starts, when it says so.
    pub server: Option<String>,
    pub connected: Option<bool>,
    pub detail: Option<String>,
}

/// A program to start: the tool binary and its arguments, in the project folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchPlan {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub surface: Surface,
}

/// What a headless session reported, parsed from one line of its output stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    Started { detail: String },
    Message { text: String },
    ToolCall { name: String },
    Finished { ok: bool, summary: String },
    Error { message: String },
}

/// Turns one line of a headless session's output into an event.
pub type Parser = fn(&str) -> Option<AgentEvent>;

/// One coding-agent CLI. Defaults describe a tool EAK can only find and start in a terminal.
pub trait AgentTool: Send + Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    /// Name the agent goes by in EAK (`EAK_AGENT_NAME`, `EAK_AGENT_TOOL`; WEFT registry `agent:<name>@<session>`).
    fn agent_name(&self) -> &'static str {
        self.id()
    }
    /// Arguments placed before the session arguments that pass `EAK_SESSION_ID` on to the tool's
    /// EAK MCP server, for a tool that does not hand its environment to MCP servers (Codex).
    fn session_args(&self) -> Vec<String> {
        Vec::new()
    }
    /// Arguments that choose the model of an interactive session.
    fn model_args(&self, _model: &str) -> Result<Vec<String>, String> {
        Err(format!(
            "EAK has no confirmed way to choose the model of {}; choose it in the tool",
            self.label()
        ))
    }
    /// Settings that make the tool run `<cli> agent hook` when its state changes, for a tool that
    /// takes a settings file for one session (`--settings`).
    fn hook_settings(&self, _cli: &Path) -> Option<serde_json::Value> {
        None
    }
    /// Executable name looked up on `PATH`.
    fn program(&self) -> &'static str;
    fn install_url(&self) -> &'static str;
    /// The vendor's own one-line install command for this OS, copied from its documentation: for
    /// PowerShell on Windows, for a POSIX shell elsewhere.
    fn install_command(&self) -> Option<&'static str> {
        None
    }
    /// What the person should know before signing in.
    fn sign_in_note(&self) -> Option<&'static str> {
        None
    }
    /// True when [`AgentTool::auth`] asks a status command of the tool.
    fn reports_sign_in(&self) -> bool {
        false
    }

    /// Environment variables that this tool uses instead of its own sign-in. EAK asks only whether
    /// one is set; it never uses, stores or shows a value (ADR-0010, ADR-0017).
    fn key_variables(&self) -> &'static [&'static str] {
        &[]
    }

    /// Sign-in state from the tool's own status command, run without the variables in `without`.
    fn auth(&self, _bin: &Path, _without: &[&str]) -> Auth {
        Auth {
            signed_in: None,
            detail: Some("this tool has no sign-in status command EAK can read".into()),
        }
    }

    /// `Some(scope)` when EAK can register its MCP server with this tool.
    fn connect_scope(&self) -> Option<&'static str> {
        None
    }
    fn registration(&self, _bin: &Path, _project: &Path) -> Registration {
        Registration {
            server: None,
            connected: None,
            detail: Some(unsupported_connect()),
        }
    }
    fn connect(&self, _bin: &Path, _project: &Path, _server: &Path) -> Result<(), String> {
        Err(unsupported_connect())
    }
    fn disconnect(&self, _bin: &Path, _project: &Path) -> Result<(), String> {
        Err(unsupported_connect())
    }

    /// Arguments (after the binary) of the tool's own interactive sign-in.
    fn login_args(&self) -> Option<Vec<String>> {
        None
    }

    fn surfaces(&self) -> Vec<Surface> {
        vec![Surface::Terminal]
    }
    /// Arguments (after the binary) for a session; `prompt` is the first message, if any.
    fn launch_args(&self, surface: Surface, prompt: Option<&str>) -> Result<Vec<String>, String> {
        match surface {
            Surface::Terminal => Ok(prompt.map(|p| vec![p.to_string()]).unwrap_or_default()),
            Surface::Headless => Err(format!(
                "EAK has no confirmed headless mode for {}; launch it in a terminal tab",
                self.label()
            )),
        }
    }
    /// Parser for one line of headless output → an event, when the tool documents its stream.
    fn progress_parser(&self) -> Option<Parser> {
        None
    }

    /// Arguments (after the binary) of one chat turn whose message is read from stdin; `None`
    /// for a tool whose streaming mode EAK has not verified ([`chat`]).
    fn chat_args(&self, _options: &chat::ChatOptions) -> Option<Vec<String>> {
        None
    }
    /// Parser for one line of a chat turn. `Some` = this tool can be a chat backend.
    fn chat_parser(&self) -> Option<chat::ChatParser> {
        None
    }
    /// Model names the tool documents as accepted by its model option (it has no listing).
    fn chat_models(&self) -> &'static [&'static str] {
        &[]
    }
}

fn unsupported_connect() -> String {
    "EAK cannot register its MCP server with this tool yet (no confirmed command); add it by hand in the tool's own MCP settings: eak-mcp --project <folder>".into()
}

/// The built-in tools, in the order Settings shows them.
pub fn builtin_tools() -> Vec<Box<dyn AgentTool>> {
    vec![
        Box::new(adapters::claude::Claude),
        Box::new(adapters::codex::Codex),
        Box::new(adapters::generic::Generic::opencode()),
        Box::new(adapters::generic::Generic::gemini()),
        Box::new(adapters::generic::Generic::kimi()),
    ]
}

/// Probe one tool: binary, version, sign-in and (with a project) its EAK registration.
pub fn probe(tool: &dyn AgentTool, loc: &Locator, project: Option<&Path>) -> ToolStatus {
    let mut st = ToolStatus {
        id: tool.id().into(),
        label: tool.label().into(),
        install_url: tool.install_url().into(),
        install_command: tool.install_command().map(str::to_string),
        sign_in_note: tool.sign_in_note().map(str::to_string),
        reports_sign_in: tool.reports_sign_in(),
        binary: None,
        version: None,
        available: false,
        reason: None,
        signed_in: None,
        auth_detail: None,
        key_variables: vec![],
        own_sign_in: None,
        connected: None,
        connection_detail: None,
        connection_scope: tool.connect_scope().map(str::to_string),
        can_connect: tool.connect_scope().is_some(),
        can_login: tool.login_args().is_some(),
        surfaces: tool.surfaces(),
        capabilities: RuntimeCapabilities {
            kind: RuntimeKind::ExternalCli,
            installed: false,
            authenticated: None,
            can_launch: false,
            can_send_message: false,
            can_stream: tool.surfaces().contains(&Surface::Headless),
            can_stop: false,
            can_interrupt: false,
            can_resume: false,
            can_discover_model: false,
            can_access_mcp: false,
            permissions: "propose_only".into(),
        },
    };
    let Some(bin) = loc.find(tool.program()) else {
        st.reason = Some(Unavailable::MissingBinary);
        st.connection_detail = Some(format!("{} is not installed", tool.label()));
        return st;
    };
    st.binary = Some(bin.display().to_string());
    st.capabilities.installed = true;
    st.capabilities.can_stop = true;
    match probe::run(&bin, &["--version"], None, probe::PROBE_TIMEOUT) {
        Ok(o) => {
            st.version = probe::parse_version(&o.stdout).or_else(|| probe::parse_version(&o.stderr))
        }
        Err(e) => {
            st.reason = Some(Unavailable::Other(e));
            return st;
        }
    }
    let auth = tool.auth(&bin, &[]);
    st.signed_in = auth.signed_in;
    st.auth_detail = auth.detail;
    st.key_variables = set_key_variables(tool);
    st.own_sign_in = if st.key_variables.is_empty() {
        st.signed_in
    } else {
        tool.auth(&bin, tool.key_variables()).signed_in
    };
    if st.signed_in == Some(false) {
        st.reason = Some(Unavailable::NotSignedIn);
    }
    st.available = st.signed_in != Some(false);
    st.capabilities.authenticated = st.signed_in;
    st.capabilities.can_launch = st.available;
    // Only a verified streaming mode of a tool that says it is signed in counts as a chat backend.
    let can_chat = tool.chat_parser().is_some() && st.signed_in == Some(true);
    st.capabilities.can_send_message = can_chat;
    st.capabilities.can_resume = can_chat;
    match project {
        Some(p) => {
            let r = tool.registration(&bin, p);
            st.connected = r.connected;
            st.connection_detail = r.detail;
            st.capabilities.can_access_mcp = r.connected == Some(true);
        }
        None => st.connection_detail = Some("open a project to connect it".into()),
    }
    st
}

/// Find a built-in tool by id.
pub fn find_tool<'a>(
    tools: &'a [Box<dyn AgentTool>],
    id: &str,
) -> Result<&'a dyn AgentTool, String> {
    tools
        .iter()
        .find(|t| t.id() == id)
        .map(|t| t.as_ref())
        .ok_or_else(|| format!("no AI tool named {id}"))
}

/// Which of the tool's key variables are set for the programs EAK starts: names only.
pub fn set_key_variables(tool: &dyn AgentTool) -> Vec<String> {
    tool.key_variables()
        .iter()
        .filter(|name| std::env::var_os(name).is_some())
        .map(|name| name.to_string())
        .collect()
}

/// The environment the harness reads in every session EAK starts.
pub(crate) fn session_env(
    tool: &dyn AgentTool,
    project: &Path,
    task_id: &str,
) -> Vec<(String, String)> {
    vec![
        ("EAK_PROJECT_DIR".into(), project.display().to_string()),
        ("EAK_AGENT_NAME".into(), tool.agent_name().into()),
        ("EAK_AGENT_TOOL".into(), tool.agent_name().into()),
        ("EAK_TASK_ID".into(), task_id.into()),
        // Sessions started from EAK propose design changes for a person to apply (ADR-0051).
        (APPLY_MODE_ENV.into(), "propose".into()),
    ]
}

/// The plan for a session of `tool` in `project`, with the environment the harness reads.
pub fn launch_plan(
    tool: &dyn AgentTool,
    bin: &Path,
    project: &Path,
    surface: Surface,
    prompt: Option<&str>,
    task_id: &str,
) -> Result<LaunchPlan, String> {
    if !tool.surfaces().contains(&surface) {
        return Err(format!(
            "{} cannot run {}",
            tool.label(),
            match surface {
                Surface::Terminal => "in a terminal tab",
                Surface::Headless => "headless",
            }
        ));
    }
    let prompt = prompt.map(str::trim).filter(|p| !p.is_empty());
    if surface == Surface::Headless && prompt.is_none() {
        return Err("a headless session needs a first message (the task)".into());
    }
    let mut argv = vec![bin.display().to_string()];
    argv.extend(tool.session_args());
    argv.extend(tool.launch_args(surface, prompt)?);
    let mut env = session_env(tool, project, task_id);
    // A terminal tab exports its own `EAK_SESSION_ID` (the terminal session id `eak-term` uses);
    // a headless session has none, so its task id is its session id.
    if surface == Surface::Headless {
        env.push(("EAK_SESSION_ID".into(), task_id.into()));
    }
    Ok(LaunchPlan {
        argv,
        env,
        cwd: project.to_path_buf(),
        surface,
    })
}

/// The tool's own sign-in, to run in a terminal tab.
pub fn login_plan(tool: &dyn AgentTool, bin: &Path, cwd: &Path) -> Result<LaunchPlan, String> {
    let args = tool.login_args().ok_or_else(|| {
        format!(
            "{} has no sign-in command EAK knows; start it in a terminal and sign in there",
            tool.label()
        )
    })?;
    let mut argv = vec![bin.display().to_string()];
    argv.extend(args);
    Ok(LaunchPlan {
        argv,
        env: vec![("EAK_AGENT_NAME".into(), tool.agent_name().into())],
        cwd: cwd.to_path_buf(),
        surface: Surface::Terminal,
    })
}

/// The vendor's install command, to run in a terminal tab where the person can watch it. Only the
/// fixed command of the adapter is ever run: nothing from the UI reaches the shell.
pub fn install_plan(tool: &dyn AgentTool, cwd: &Path) -> Result<LaunchPlan, String> {
    let command = tool.install_command().ok_or_else(|| {
        format!(
            "EAK knows no install command for {}; see {}",
            tool.label(),
            tool.install_url()
        )
    })?;
    let shell: &[&str] = if cfg!(windows) {
        &[
            "powershell.exe",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
        ]
    } else {
        &["/bin/sh", "-c"]
    };
    let mut argv: Vec<String> = shell.iter().map(|s| s.to_string()).collect();
    argv.push(command.into());
    Ok(LaunchPlan {
        argv,
        env: vec![],
        cwd: cwd.to_path_buf(),
        surface: Surface::Terminal,
    })
}

/// The command EAK registers: `eak-mcp --project <dir> --agent <tool>`.
pub fn server_command(server: &Path, project: &Path, agent: &str) -> Vec<String> {
    vec![
        server.display().to_string(),
        "--project".into(),
        project.display().to_string(),
        "--agent".into(),
        agent.into(),
    ]
}

/// The identity env EAK registers with its MCP server in each tool (`KEY=VALUE`).
pub fn identity_env(tool: &dyn AgentTool) -> Vec<String> {
    vec![
        format!("EAK_AGENT_NAME={}", tool.agent_name()),
        format!("EAK_AGENT_TOOL={}", tool.agent_name()),
    ]
}

/// Truncate to `n` characters, adding an ellipsis.
pub(crate) fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        let mut out: String = t.chars().take(n).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_is_not_installed_is_reported_as_not_found_on_every_os() {
        let loc = Locator::only(vec![]);
        for t in builtin_tools() {
            let st = probe(t.as_ref(), &loc, Some(Path::new("/work/board")));
            assert_eq!(st.reason, Some(Unavailable::MissingBinary), "{}", st.id);
            assert!(!st.available);
            assert_eq!(st.signed_in, None, "unknown, never yes");
            assert_eq!(st.connected, None);
            assert!(st.binary.is_none() && st.version.is_none());
        }
    }

    #[test]
    fn launch_plans_carry_the_agent_name_and_task_id() {
        let tools = builtin_tools();
        let claude = find_tool(&tools, "claude").unwrap();
        let p = launch_plan(
            claude,
            Path::new("/opt/claude"),
            Path::new("/work/board"),
            Surface::Terminal,
            None,
            "claude-1-1",
        )
        .unwrap();
        let (flag, brief) = ("--append-system-prompt", crate::playbook::BRIEF);
        assert_eq!(p.argv, vec!["/opt/claude", flag, brief]);
        assert!(p
            .env
            .contains(&("EAK_AGENT_NAME".to_string(), "claude-code".to_string())));
        assert!(p
            .env
            .contains(&(APPLY_MODE_ENV.to_string(), "propose".to_string())));
        // The terminal tab keeps its own session id.
        assert!(!p.env.iter().any(|(k, _)| k == "EAK_SESSION_ID"));
        assert!(p
            .env
            .contains(&("EAK_TASK_ID".to_string(), "claude-1-1".to_string())));
        assert_eq!(p.cwd, Path::new("/work/board"));
        // Headless needs a task; tools without a confirmed headless mode refuse it.
        assert!(launch_plan(
            claude,
            Path::new("/opt/claude"),
            Path::new("/w"),
            Surface::Headless,
            Some("  "),
            "x"
        )
        .is_err());
        let gemini = find_tool(&tools, "gemini").unwrap();
        assert!(launch_plan(
            gemini,
            Path::new("/opt/gemini"),
            Path::new("/w"),
            Surface::Headless,
            Some("go"),
            "x"
        )
        .is_err());
        // Gemini CLI has no login command: its sign-in is the first screen of `gemini` itself.
        let first_run = login_plan(gemini, Path::new("/opt/gemini"), Path::new("/w")).unwrap();
        assert_eq!(first_run.argv, vec!["/opt/gemini"]);
        let login = login_plan(claude, Path::new("/opt/claude"), Path::new("/w")).unwrap();
        assert_eq!(login.argv, vec!["/opt/claude", "auth", "login"]);
        assert!(find_tool(&tools, "nope").is_err());
    }

    #[test]
    fn every_tool_can_be_installed_and_signed_in_without_a_key() {
        for t in builtin_tools() {
            let id = t.id();
            let st = probe(t.as_ref(), &Locator::only(vec![]), None);
            assert!(st.can_login, "{id}: has a sign-in to start");
            assert!(st.install_url.starts_with("https://"), "{id}");
            let command = st.install_command.expect(id);
            assert!(!command.contains('\n'), "{id}: one line");
            let plan = install_plan(t.as_ref(), Path::new("/w")).unwrap();
            assert_eq!(plan.argv.last(), Some(&command));
            assert_eq!(plan.argv[0].contains("powershell"), cfg!(windows), "{id}");
            // Tools that cannot say whether they are signed in explain what to do instead.
            assert!(st.reports_sign_in || st.sign_in_note.is_some(), "{id}");
        }
    }
}
