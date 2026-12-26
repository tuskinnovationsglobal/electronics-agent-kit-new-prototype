//! What can answer in the Agents panel right now (ADR-0075): installed coding-agent CLIs and
//! whether they are signed in, the model providers set up in EAK, and local model servers that
//! are running. The slow part (starting the CLIs, asking the local servers) runs once in the
//! background when the app starts and is cached; opening the panel reads the cache, and only
//! "check again" and a sign-in in progress probe anew.
//!
//! Sign-in state comes from each CLI's own status command (ADR-0017); no credential file and no
//! environment key is read (ADR-0010).

use crate::agents::AgentsState;
use crate::models::{ProviderView, StatusState};
use eak_agents::ToolStatus;
use eak_intelligence::message::CancelToken;
use eak_intelligence::provider::catalog::{self, Group, ModelInfo};
use eak_intelligence::provider::http::{default_transport, HttpTransport};
use eak_intelligence::provider::{adaptor, ProviderConfig};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard};

/// Conversations store the backend that answers as `provider_id`; CLIs have this prefix.
pub const CLI_PREFIX: &str = "cli:";
/// Local servers EAK looks for on their default ports.
const LOCAL: [&str; 2] = ["ollama", "lmstudio"];
const LOCAL_TIMEOUT_SECS: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    /// A coding agent installed on this computer, with its own sign-in.
    Cli,
    /// A model provider with a key in the OS credential store.
    Api,
    /// A model server on this computer.
    Local,
}

/// One entry of the "Agent and model" picker.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Backend {
    /// `cli:<tool>`, or the id of the provider profile.
    pub id: String,
    pub kind: BackendKind,
    /// Catalog provider id; `None` for a CLI.
    pub provider: Option<String>,
    pub label: String,
    /// "signed in", "configured", "not running"…
    pub status: String,
    /// It can take a message now.
    pub ready: bool,
    /// It could, but its last connection test failed: never preselected.
    pub failed: bool,
    /// `None` = the agent's own default.
    pub model: Option<String>,
    pub models: Vec<ModelInfo>,
    /// Names of the set variables a CLI uses instead of its own sign-in; empty when it has none.
    pub key_variables: Vec<String>,
    /// Signed in when those variables are left out; `None` = unknown, or not a CLI.
    pub own_sign_in: Option<bool>,
}

/// A model server that answered on its default port.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalServer {
    /// Catalog provider id.
    pub provider: String,
    pub label: String,
    pub models: usize,
}

/// An installed CLI named in a card or a menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliRef {
    pub tool: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Readiness {
    pub checked_at_ms: u64,
    pub backends: Vec<Backend>,
    /// The best one that is ready. The panel prefers the agent the person used last.
    pub suggested: Option<String>,
    /// Can chat inside EAK once signed in (or once the CLI can tell that it is).
    pub signed_out: Vec<CliRef>,
    /// Running local servers that are not set up in EAK yet.
    pub local_detected: Vec<LocalServer>,
    /// Installed agents EAK can only open in a terminal.
    pub terminal_only: Vec<CliRef>,
    /// Every agent EAK knows, also those not installed: what can be installed or signed in to.
    pub tools: Vec<ToolStatus>,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub checked_at_ms: u64,
    pub tools: Vec<ToolStatus>,
    pub local: Vec<LocalServer>,
}

pub struct ReadinessState {
    cache: Mutex<Option<Snapshot>>,
    /// Held while probing, so the panel opening during startup waits for that probe.
    probing: Mutex<()>,
    transport: Arc<dyn HttpTransport>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The data is replaced whole, so a panicked holder leaves it usable.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl ReadinessState {
    pub fn system() -> ReadinessState {
        ReadinessState::new(default_transport())
    }

    pub fn new(transport: Arc<dyn HttpTransport>) -> ReadinessState {
        ReadinessState {
            cache: Mutex::new(None),
            probing: Mutex::new(()),
            transport,
        }
    }

    /// The cached probe; probes when there is none yet or `refresh` asks for it. With `tool`,
    /// a refresh asks only that CLI again (a sign-in in progress).
    pub fn snapshot(&self, agents: &AgentsState, refresh: bool, tool: Option<&str>) -> Snapshot {
        if !refresh {
            if let Some(s) = lock(&self.cache).clone() {
                return s;
            }
        }
        let _one_at_a_time = lock(&self.probing);
        let cached = lock(&self.cache).clone();
        let next = match (cached, refresh, tool) {
            (Some(s), false, _) => return s,
            (Some(mut s), true, Some(id)) => {
                if let Ok(t) = eak_agents::find_tool(&agents.tools, id) {
                    let status = eak_agents::probe(t, &agents.locator, None);
                    if let Some(slot) = s.tools.iter_mut().find(|t| t.id == id) {
                        *slot = status;
                    }
                }
                s
            }
            _ => self.probe(agents),
        };
        *lock(&self.cache) = Some(next.clone());
        next
    }

    fn probe(&self, agents: &AgentsState) -> Snapshot {
        let (tools, local) = std::thread::scope(|s| {
            let local: Vec<_> = LOCAL
                .iter()
                .map(|id| s.spawn(move || probe_local(id, self.transport.clone())))
                .collect();
            let tools = crate::agents::tools(agents, None);
            let local = local
                .into_iter()
                .filter_map(|h| h.join().ok().flatten())
                .collect();
            (tools, local)
        });
        Snapshot {
            checked_at_ms: now_ms(),
            tools,
            local,
        }
    }
}

/// Ask a local server for its models on its default address; `None` = nothing answered there.
fn probe_local(id: &str, transport: Arc<dyn HttpTransport>) -> Option<LocalServer> {
    let spec = catalog::provider(id)?;
    let mut c = ProviderConfig::new(spec.kind);
    c.base_url = spec.base_url.map(String::from);
    // No key is sent, and none is looked up in the environment (ADR-0010).
    c.api_key_env = Some(crate::models::NO_ENV_KEY.into());
    c.key_required = Some(false);
    c.timeout_secs = LOCAL_TIMEOUT_SECS;
    c.max_retries = 0;
    let models = adaptor::list_models(&c, transport, &CancelToken::new()).ok()?;
    Some(LocalServer {
        provider: spec.id.into(),
        label: spec.name.trim_end_matches(" (local)").into(),
        models: models.len(),
    })
}

fn cli_backend(t: &ToolStatus, models: &[&str]) -> Backend {
    let ready = t.capabilities.can_send_message;
    Backend {
        id: format!("{CLI_PREFIX}{}", t.id),
        kind: BackendKind::Cli,
        provider: None,
        label: t.label.clone(),
        status: match t.signed_in {
            Some(true) if !t.key_variables.is_empty() => key_status(t),
            Some(true) => "signed in".into(),
            Some(false) => "signed out".into(),
            None => "sign-in unknown".into(),
        },
        ready,
        failed: false,
        model: None,
        models: models
            .iter()
            .map(|m| ModelInfo::bare(m, catalog::ModelSource::Catalog))
            .collect(),
        key_variables: t.key_variables.clone(),
        own_sign_in: t.own_sign_in,
    }
}

/// A CLI that can answer while a key variable is set: the sign-in is not what it will use.
fn key_status(t: &ToolStatus) -> String {
    if t.own_sign_in == Some(true) {
        "signed in · an API key variable is also set and will be used instead".into()
    } else {
        "uses an API key variable · its own sign-in is not confirmed".into()
    }
}

fn provider_backend(p: &ProviderView, snapshot: &Snapshot) -> Backend {
    let spec = catalog::provider(&p.profile.provider);
    let local = spec.as_ref().is_some_and(|s| s.group == Group::Local);
    let model = p
        .profile
        .model
        .clone()
        .filter(|m| !m.trim().is_empty())
        .or_else(|| p.profile.kind.default_model().map(String::from));
    let test = &p.profile.status;
    let connected = test.state == StatusState::Connected;
    let failed = test.state == StatusState::Failed;
    // A connection test that passed after the probe is the newer answer.
    let since = connected && test.checked_at_ms > Some(snapshot.checked_at_ms);
    // Only the default address was asked, so a server elsewhere is not called "not running".
    let down = local
        && !since
        && spec.is_some_and(|s| s.base_url == Some(p.endpoint.as_str()))
        && !snapshot
            .local
            .iter()
            .any(|r| r.provider == p.profile.provider);
    let (ready, status) = if p.needs_key && !p.has_key {
        (false, "API key needed")
    } else if down {
        (false, "not running")
    } else if model.is_none() {
        (false, "choose a model")
    } else if failed {
        (true, "last test failed")
    } else if connected {
        (true, "connected")
    } else {
        (true, "configured")
    };
    Backend {
        id: p.profile.id.clone(),
        kind: if local {
            BackendKind::Local
        } else {
            BackendKind::Api
        },
        provider: Some(p.profile.provider.clone()),
        label: p.profile.label.clone(),
        status: status.into(),
        ready,
        failed,
        model,
        models: p.profile.models.clone(),
        key_variables: vec![],
        own_sign_in: None,
    }
}

/// The best ready backend: a signed-in CLI, else a model provider, else a local model.
/// `backends` is in display order (the default provider first).
pub fn choose_backend(backends: &[Backend]) -> Option<&Backend> {
    let usable = |b: &&Backend| b.ready && !b.failed;
    let of = |k: BackendKind| backends.iter().filter(usable).find(|b| b.kind == k);
    of(BackendKind::Cli)
        .or_else(|| of(BackendKind::Api))
        .or_else(|| of(BackendKind::Local))
}

/// Put the probe and the configured providers together.
pub fn readiness(
    snapshot: &Snapshot,
    agents: &AgentsState,
    providers: &[ProviderView],
) -> Readiness {
    let mut backends = Vec::new();
    let mut signed_out = Vec::new();
    let mut terminal_only = Vec::new();
    for t in snapshot.tools.iter().filter(|t| t.binary.is_some()) {
        let cli = CliRef {
            tool: t.id.clone(),
            label: t.label.clone(),
        };
        match eak_agents::find_tool(&agents.tools, &t.id) {
            Ok(tool) if tool.chat_parser().is_some() => {
                let b = cli_backend(t, tool.chat_models());
                if !b.ready {
                    signed_out.push(cli);
                }
                backends.push(b);
            }
            _ => terminal_only.push(cli),
        }
    }
    let mut ordered: Vec<&ProviderView> = providers.iter().collect();
    ordered.sort_by_key(|p| !p.is_default);
    for p in ordered {
        backends.push(provider_backend(p, snapshot));
    }
    let suggested = choose_backend(&backends).map(|b| b.id.clone());
    Readiness {
        checked_at_ms: snapshot.checked_at_ms,
        suggested,
        signed_out,
        local_detected: snapshot
            .local
            .iter()
            .filter(|l| !providers.iter().any(|p| p.profile.provider == l.provider))
            .cloned()
            .collect(),
        terminal_only,
        backends,
        tools: snapshot.tools.clone(),
    }
}

pub mod cmd {
    use super::*;
    use crate::agents::{install_step, sign_in_step, Step, Tab};
    use crate::models::ModelSettings;
    use crate::terminal::TerminalState;
    use tauri::State;

    #[derive(Debug, Clone, Copy, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SetupKind {
        Install,
        SignIn,
    }

    /// What can answer now. Cached; `refresh` probes again (only `tool` when given).
    #[tauri::command(async)]
    pub fn agent_readiness(
        state: State<'_, ReadinessState>,
        agents: State<'_, AgentsState>,
        models: State<'_, ModelSettings>,
        refresh: bool,
        tool: Option<String>,
    ) -> Result<Readiness, String> {
        let snapshot = state.snapshot(&agents, refresh, tool.as_deref());
        Ok(readiness(&snapshot, &agents, &models.list()?))
    }

    /// How the install or sign-in running in terminal tab `session` is going. Asks the tool
    /// itself, never its files, and keeps the answer for the panel.
    #[tauri::command(async)]
    pub fn agent_setup_check(
        state: State<'_, ReadinessState>,
        agents: State<'_, AgentsState>,
        terminal: State<'_, TerminalState>,
        tool: String,
        session: u64,
        kind: SetupKind,
        already: bool,
    ) -> Result<Step, String> {
        // The tab first: a command that ends between the two looks is asked about once more.
        let tab = Tab::of(&terminal.manager, session);
        let snapshot = state.snapshot(&agents, true, Some(&tool));
        let status = snapshot
            .tools
            .iter()
            .find(|t| t.id == tool)
            .ok_or_else(|| format!("no AI tool named {tool}"))?;
        Ok(match kind {
            SetupKind::Install => install_step(status, tab),
            SetupKind::SignIn => sign_in_step(status, tab, already),
        })
    }
}
