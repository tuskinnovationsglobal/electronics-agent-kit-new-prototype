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
    /// The backend to preselect, if any is ready.
    pub suggested: Option<String>,
    /// The model last used with it.
    pub suggested_model: Option<String>,
    /// Can chat inside EAK once signed in (or once the CLI can tell that it is).
    pub signed_out: Vec<CliRef>,
    /// Running local servers that are not set up in EAK yet.
    pub local_detected: Vec<LocalServer>,
    /// Installed agents EAK can only open in a terminal.
    pub terminal_only: Vec<CliRef>,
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
        label: t.label.clone(),
        status: match t.signed_in {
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
        label: p.profile.label.clone(),
        status: status.into(),
        ready,
        failed,
        model,
        models: p.profile.models.clone(),
    }
}

/// The backend to preselect: the one used last, else a signed-in CLI, else a model provider,
/// else a local model. `backends` is in display order (the default provider first).
pub fn choose_backend<'a>(last: Option<&str>, backends: &'a [Backend]) -> Option<&'a Backend> {
    let usable = |b: &&Backend| b.ready && !b.failed;
    let of = |k: BackendKind| backends.iter().filter(usable).find(|b| b.kind == k);
    backends
        .iter()
        .filter(usable)
        .find(|b| Some(b.id.as_str()) == last)
        .or_else(|| of(BackendKind::Cli))
        .or_else(|| of(BackendKind::Api))
        .or_else(|| of(BackendKind::Local))
}

/// Put the probe, the configured providers and the last used backend (`provider_id`, model)
/// together.
pub fn readiness(
    snapshot: &Snapshot,
    agents: &AgentsState,
    providers: &[ProviderView],
    last: Option<(&str, Option<&str>)>,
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
    let suggested = choose_backend(last.map(|l| l.0), &backends).map(|b| b.id.clone());
    let suggested_model = last
        .filter(|l| Some(l.0) == suggested.as_deref())
        .and_then(|l| l.1.map(String::from));
    Readiness {
        checked_at_ms: snapshot.checked_at_ms,
        suggested,
        suggested_model,
        signed_out,
        local_detected: snapshot
            .local
            .iter()
            .filter(|l| !providers.iter().any(|p| p.profile.provider == l.provider))
            .cloned()
            .collect(),
        terminal_only,
        backends,
    }
}

pub mod cmd {
    use super::*;
    use crate::conversations::ChatState;
    use crate::models::ModelSettings;
    use tauri::State;

    /// What can answer now. Cached; `refresh` probes again (only `tool` when given).
    #[tauri::command(async)]
    pub fn agent_readiness(
        state: State<'_, ReadinessState>,
        agents: State<'_, AgentsState>,
        models: State<'_, ModelSettings>,
        chat: State<'_, ChatState>,
        refresh: bool,
        tool: Option<String>,
    ) -> Result<Readiness, String> {
        let snapshot = state.snapshot(&agents, refresh, tool.as_deref());
        let last = chat
            .store
            .list(None, None)?
            .into_iter()
            .find(|c| c.message_count > 0 && c.provider_id.is_some());
        let last = last
            .as_ref()
            .and_then(|c| Some((c.provider_id.as_deref()?, c.model.as_deref())));
        Ok(readiness(&snapshot, &agents, &models.list()?, last))
    }
}
