//! Terminal workspace IPC: thin wrappers over the `eak-terminal` session manager, which the
//! app owns for its whole life (sessions survive workspace switches and window reloads).
//! Terminal output streams to the UI as `terminal-output` events.
//!
//! Terminal sessions are user-run programs outside the design engine: nothing here touches
//! the EAK-IR or issues engine `Command`s.

use eak_terminal::api::ApiInfo;
use eak_terminal::{
    CreateOptions, Manager, Overview, SessionId, SessionInfo, Space, SpaceId, TabId,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Event name for streamed output (`eak_terminal::OutputEvent`).
pub const OUTPUT_EVENT: &str = "terminal-output";

pub struct TerminalState {
    pub manager: Arc<Manager>,
    pub api: Result<(PathBuf, ApiInfo), String>,
    /// The user's own list of agent CLIs.
    pub agents_file: Option<PathBuf>,
}

/// A coding-agent CLI the user can start in a new shell. Built-in names come from
/// `eak_terminal::KNOWN_AGENTS`; users add their own in `terminal-agents.json` (see
/// docs/terminal-api.md) without any code change.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Launcher {
    pub name: String,
    pub label: String,
    /// What is typed into a new shell session to start it: the plain command, no hidden flags.
    pub command: String,
    /// Where it is installed; `None` when it is not.
    pub path: Option<String>,
    /// Its name in EAK's journal (`EAK_AGENT_NAME`).
    pub agent_name: String,
    /// The vendor's own install command, for the user to run. EAK only shows it.
    pub install: Option<&'static str>,
}

/// The vendor's documented install command for this OS (on Windows: for Command Prompt, the
/// default shell). Sources: code.claude.com/docs/en/setup and github.com/openai/codex.
fn install_command(name: &str) -> Option<&'static str> {
    match (name, cfg!(windows)) {
        ("claude", true) => Some(
            "curl -fsSL https://claude.ai/install.cmd -o install.cmd && install.cmd && del install.cmd",
        ),
        ("claude", false) => Some("curl -fsSL https://claude.ai/install.sh | bash"),
        ("codex", true) => Some(
            "powershell -ExecutionPolicy ByPass -c \"irm https://chatgpt.com/codex/install.ps1 | iex\"",
        ),
        ("codex", false) => Some("curl -fsSL https://chatgpt.com/codex/install.sh | sh"),
        _ => None,
    }
}

/// The label and journal name of an agent CLI, from the tool adapters when they know it.
fn identity(name: &str) -> (String, String) {
    match eak_agents::builtin_tools()
        .iter()
        .find(|t| t.program() == name)
    {
        Some(t) => (t.label().into(), t.agent_name().into()),
        None => (name.into(), name.into()),
    }
}

/// Default name of a harness caller that gave none (`eak_harness::context`).
const UNNAMED: &str = "external-agent";

/// The journal name for a harness call from terminal session `session`, when the call itself does
/// not say who is calling: the agent CLI in front of that terminal. A name the caller chose
/// (`--agent`) is kept; the name the session was started with is not such a choice, since another
/// CLI may run there by now. `None` keeps the caller's name.
///
/// An agent launched under a name (ADR-0129) is that name, whatever its tool's MCP registration says.
pub fn caller_name(manager: &Manager, agent: &str, session: &str) -> Option<String> {
    let id = session.parse().ok()?;
    if let Some((name, _)) = manager.agent_in_session(id) {
        return (name != agent).then_some(name);
    }
    let info = manager.info(id).ok()?;
    let started_as = info.spec.env.iter().find(|(k, _)| k == "EAK_AGENT_NAME");
    if agent != UNNAMED && started_as.map(|(_, v)| v.as_str()) != Some(agent) {
        return None;
    }
    let name = identity(&info.status.agent?).1;
    (name != agent).then_some(name)
}

/// The first lines of a new shell in `root`: the project, how to start an agent, and which
/// credential variables stay out of the terminal (names only).
pub fn welcome(root: &Path, withheld: &[String]) -> Vec<String> {
    const SHOWN: usize = 6;
    let mut out = Vec::new();
    if let Ok(p) = eak_runtime::store::read_project(root) {
        out.push(format!("EAK project {}, revision {}", p.name, p.revision));
        out.push(if eak_harness::agent_files::mention_eak(root) {
            "Agents: run `claude` (or your CLI); it will find AGENTS.md. EAK commands: `eak stage`"
                .into()
        } else {
            "Agents: run `claude` (or your CLI) and ask it to run `eak guide` first. EAK commands: `eak stage`".into()
        });
    }
    let mut keys = String::from(
        "API key variables are not passed to this terminal; your CLI uses its own sign-in",
    );
    if !withheld.is_empty() {
        let shown = withheld.len().min(SHOWN);
        keys.push_str(&format!(" (not passed: {}", withheld[..shown].join(", ")));
        if withheld.len() > shown {
            keys.push_str(&format!(" and {} more", withheld.len() - shown));
        }
        keys.push(')');
    }
    out.push(keys);
    out
}

#[derive(Deserialize)]
struct UserAgent {
    name: String,
    #[serde(default)]
    command: Option<String>,
}

pub fn locate(program: &str) -> Option<PathBuf> {
    eak_terminal::find_on_path(program).or_else(|| {
        eak_terminal::user_bin_dirs().into_iter().find_map(|d| {
            if cfg!(windows) {
                [".exe", ".cmd", ""]
                    .iter()
                    .map(|e| d.join(format!("{program}{e}")))
                    .find(|p| p.is_file())
            } else {
                Some(d.join(program)).filter(|p| p.is_file())
            }
        })
    })
}

/// Agent CLIs that are installed, plus any declared in `agents_file`. One that is missing is
/// listed only when EAK can show how to install it (Claude Code and Codex, which come first).
pub fn discover_launchers(agents_file: Option<&Path>) -> (Vec<Launcher>, Vec<String>) {
    let first = ["claude", "codex"];
    let others = eak_terminal::KNOWN_AGENTS
        .iter()
        .copied()
        .filter(|n| !first.contains(n));
    let mut out: Vec<Launcher> = first
        .into_iter()
        .chain(others)
        .map(|n| {
            let (label, agent_name) = identity(n);
            Launcher {
                name: n.into(),
                label,
                command: n.into(),
                path: locate(n).map(|p| p.display().to_string()),
                agent_name,
                install: install_command(n),
            }
        })
        .filter(|l| l.path.is_some() || l.install.is_some())
        .collect();
    let mut extra_names = Vec::new();
    if let Some(text) = agents_file.and_then(|f| std::fs::read_to_string(f).ok()) {
        match serde_json::from_str::<Vec<UserAgent>>(&text) {
            Ok(list) => {
                for a in list {
                    let command = a.command.unwrap_or_else(|| a.name.clone());
                    let program = command
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    extra_names.push(a.name.clone());
                    if let Some(p) = locate(&program) {
                        out.retain(|l| l.name != a.name);
                        let (label, agent_name) = identity(&a.name);
                        out.push(Launcher {
                            name: a.name,
                            label,
                            command,
                            path: Some(p.display().to_string()),
                            agent_name,
                            install: None,
                        });
                    }
                }
            }
            Err(e) => eprintln!("eak-desktop: terminal-agents.json ignored: {e}"),
        }
    }
    (out, extra_names)
}

/// Location of the control API for display (the token is never sent to the UI).
#[derive(Debug, Clone, Serialize)]
pub struct ApiView {
    pub api_file: Option<String>,
    pub port: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScrollbackView {
    pub data: String,
    pub seq: u64,
}

pub mod cmd {
    use super::*;
    use tauri::State;

    type R<T> = Result<T, String>;

    #[tauri::command]
    pub fn terminal_overview(state: State<'_, TerminalState>) -> Overview {
        state.manager.overview()
    }
    #[tauri::command(async)]
    pub fn terminal_shells() -> Vec<String> {
        eak_terminal::available_shells()
    }
    // Looked up on each call, so a CLI installed while EAK runs is found.
    #[tauri::command(async)]
    pub fn terminal_launchers(state: State<'_, TerminalState>) -> Vec<Launcher> {
        discover_launchers(state.agents_file.as_deref()).0
    }
    #[tauri::command]
    pub fn terminal_api(state: State<'_, TerminalState>) -> ApiView {
        match &state.api {
            Ok((file, info)) => ApiView {
                api_file: Some(file.display().to_string()),
                port: Some(info.port),
                error: None,
            },
            Err(e) => ApiView {
                api_file: None,
                port: None,
                error: Some(e.clone()),
            },
        }
    }
    // `project_id` arrives snake_case from `terminal/api.ts`, like every other EAK command.
    #[tauri::command(rename_all = "snake_case")]
    pub fn terminal_set_context(
        state: State<'_, TerminalState>,
        dir: Option<String>,
        project: Option<String>,
        project_id: Option<String>,
    ) {
        state
            .manager
            .set_context(dir.map(PathBuf::from), project, project_id);
    }
    #[tauri::command(async)]
    pub fn terminal_create(state: State<'_, TerminalState>, opts: CreateOptions) -> R<SessionInfo> {
        state.manager.create(opts)
    }
    #[tauri::command]
    pub fn terminal_write(state: State<'_, TerminalState>, id: SessionId, data: String) -> R<()> {
        state.manager.write(id, data.as_bytes())
    }
    #[tauri::command(async)]
    pub fn terminal_run(state: State<'_, TerminalState>, id: SessionId, command: String) -> R<u64> {
        state.manager.run(id, &command)
    }
    #[tauri::command]
    pub fn terminal_resize(
        state: State<'_, TerminalState>,
        id: SessionId,
        cols: u16,
        rows: u16,
    ) -> R<()> {
        state.manager.resize(id, cols, rows)
    }
    #[tauri::command]
    pub fn terminal_scrollback(
        state: State<'_, TerminalState>,
        id: SessionId,
    ) -> R<ScrollbackView> {
        state
            .manager
            .scrollback(id)
            .map(|(data, seq)| ScrollbackView { data, seq })
    }
    #[tauri::command]
    pub fn terminal_rename(state: State<'_, TerminalState>, id: SessionId, name: String) -> R<()> {
        state.manager.rename(id, &name)
    }
    #[tauri::command]
    pub fn terminal_focus(state: State<'_, TerminalState>, id: SessionId) -> R<()> {
        state.manager.focus(id)
    }
    #[tauri::command(async)]
    pub fn terminal_restart(state: State<'_, TerminalState>, id: SessionId) -> R<SessionInfo> {
        state.manager.restart(id)
    }
    #[tauri::command(async)]
    pub fn terminal_close(state: State<'_, TerminalState>, id: SessionId) -> R<()> {
        state.manager.close(id)
    }
    #[tauri::command]
    pub fn terminal_space_create(
        state: State<'_, TerminalState>,
        name: String,
        root: String,
    ) -> R<Space> {
        state.manager.create_space(&name, PathBuf::from(root))
    }
    #[tauri::command]
    pub fn terminal_space_rename(
        state: State<'_, TerminalState>,
        id: SpaceId,
        name: String,
    ) -> R<()> {
        state.manager.rename_space(id, &name)
    }
    #[tauri::command(async)]
    pub fn terminal_space_close(state: State<'_, TerminalState>, id: SpaceId) -> R<()> {
        state.manager.close_space(id)
    }
    #[tauri::command]
    pub fn terminal_move_tab(state: State<'_, TerminalState>, tab: TabId, index: usize) -> R<()> {
        state.manager.move_tab(tab, index)
    }
    #[tauri::command]
    pub fn terminal_tab_rename(state: State<'_, TerminalState>, tab: TabId, name: String) -> R<()> {
        state.manager.rename_tab(tab, &name)
    }
}

/// IPC command names this module registers (kept in sync with `api.ts`).
pub const TERMINAL_COMMANDS: [&str; 19] = [
    "terminal_overview",
    "terminal_shells",
    "terminal_launchers",
    "terminal_api",
    "terminal_set_context",
    "terminal_create",
    "terminal_write",
    "terminal_run",
    "terminal_resize",
    "terminal_scrollback",
    "terminal_rename",
    "terminal_focus",
    "terminal_restart",
    "terminal_close",
    "terminal_space_create",
    "terminal_space_rename",
    "terminal_space_close",
    "terminal_move_tab",
    "terminal_tab_rename",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agents_file_adds_installed_launchers_only() {
        let dir = std::env::temp_dir().join(format!("eak-agents-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("terminal-agents.json");
        let sh = if cfg!(windows) { "cmd" } else { "sh" };
        std::fs::write(&f, format!(r#"[{{"name":"my-agent","command":"{sh} -c true"}},{{"name":"ghost","command":"definitely-not-installed-xyz"}}]"#)).unwrap();
        let (launchers, names) = discover_launchers(Some(&f));
        assert!(launchers.iter().any(|l| l.name == "my-agent"));
        assert!(
            !launchers.iter().any(|l| l.name == "ghost"),
            "no button for a missing program"
        );
        assert_eq!(names, vec!["my-agent", "ghost"]);
        // Claude Code and Codex are always offered: to start, or with their install command.
        for (at, name) in ["claude", "codex"].iter().enumerate() {
            let l = &launchers[at];
            assert_eq!((l.name.as_str(), l.command.as_str()), (*name, *name));
            assert!(l.install.is_some_and(|c| c.contains("https://")));
        }
        assert_eq!(launchers[0].agent_name, "claude-code");
        assert_eq!(launchers[0].label, "Claude Code");
    }

    #[test]
    fn welcome_names_the_project_and_the_withheld_variables() {
        let dir = std::env::temp_dir().join(format!("eak-welcome-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        drop(eak_runtime::Engine::create(&dir, "Motor").unwrap());
        let text = welcome(&dir, &[]);
        assert_eq!(text[0], "EAK project Motor, revision 0");
        assert!(text[1].contains("ask it to run `eak guide`"), "{text:?}");
        assert!(text[2].ends_with("uses its own sign-in"), "{text:?}");

        eak_harness::agent_files::ensure(&dir).unwrap();
        let names: Vec<String> = (1..9).map(|i| format!("K{i}_API_KEY")).collect();
        let text = welcome(&dir, &names);
        assert!(text[1].contains("it will find AGENTS.md"), "{text:?}");
        assert!(text[2].contains("not passed: K1_API_KEY, K2_API_KEY"));
        assert!(text[2].ends_with("K6_API_KEY and 2 more)"), "{text:?}");
        let _ = std::fs::remove_dir_all(&dir);
        // A folder without a project: only the line about the variables.
        assert_eq!(welcome(&dir, &[]).len(), 1);
    }

    /// Regression: work done by Claude Code in a terminal was recorded as "external-agent".
    #[cfg(target_os = "linux")]
    #[test]
    fn a_harness_call_is_named_after_the_agent_in_front_of_its_terminal() {
        let dir = std::env::temp_dir().join(format!("eak-caller-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy("/bin/sh", dir.join("claude")).unwrap();
        let m = Manager::new(Arc::new(|_| {}));
        let start = |command: &str, env: Vec<(String, String)>| {
            m.create(CreateOptions {
                cwd: Some(dir.clone()),
                command: Some(vec![command.into(), "-c".into(), "sleep 20; true".into()]),
                env,
                ..Default::default()
            })
            .unwrap()
            .id
            .to_string()
        };
        let bin = dir.join("claude").display().to_string();
        let claude = start(&bin, vec![]);
        let named = |agent: &str, session: &str| {
            // The child needs a moment to become the program it runs.
            for _ in 0..40 {
                if let Some(n) = caller_name(&m, agent, session) {
                    return Some(n);
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            None
        };
        assert_eq!(named(UNNAMED, &claude).as_deref(), Some("claude-code"));
        assert_eq!(named("my-bot", &claude), None, "a chosen name is kept");
        assert_eq!(named(UNNAMED, "cli-77"), None, "not an EAK terminal");
        // Started as Codex, but Claude Code runs there now.
        let moved = start(&bin, vec![("EAK_AGENT_NAME".into(), "codex".into())]);
        assert_eq!(named("codex", &moved).as_deref(), Some("claude-code"));
        let plain = start("/bin/sh", vec![]);
        assert_eq!(named(UNNAMED, &plain), None, "an unknown program");
        m.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
