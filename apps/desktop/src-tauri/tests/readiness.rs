//! What the Agents panel preselects (ADR-0075): a signed-in CLI, else a model provider, else a
//! local model (the panel itself remembers the agent used last); what is not ready is offered as a
//! way to get ready.

use eak_agents::sessions::Sessions;
use eak_agents::{builtin_tools, probe, Locator, ToolStatus};
use eak_desktop::agents::{install_step, sign_in_step, AgentsState, StepState, Tab};
use eak_desktop::models::{MemoryKeyStore, ModelSettings, ProfileInput};
use eak_desktop::readiness::{readiness, BackendKind, LocalServer, Readiness, Snapshot};
use eak_intelligence::provider::http::default_transport;
use std::sync::Arc;

fn agents(dirs: Vec<std::path::PathBuf>) -> AgentsState {
    AgentsState {
        tools: builtin_tools(),
        locator: Locator::only(dirs),
        sessions: Sessions::new(None),
        server: None,
    }
}

/// `tool` as installed with this sign-in state, without running anything.
fn installed(tool: &str, signed_in: Option<bool>) -> ToolStatus {
    let tools = builtin_tools();
    let t = eak_agents::find_tool(&tools, tool).unwrap();
    let mut st = probe(t, &Locator::only(vec![]), None);
    st.binary = Some(format!("/opt/{tool}"));
    st.signed_in = signed_in;
    st.own_sign_in = signed_in;
    st.capabilities.can_send_message = t.chat_parser().is_some() && signed_in == Some(true);
    st
}

fn models() -> ModelSettings {
    let keys = Arc::new(MemoryKeyStore::default());
    ModelSettings::new(None, keys, default_transport()).unwrap()
}

fn add(m: &ModelSettings, provider: &str, model: Option<&str>, key: Option<&str>) -> String {
    let input = ProfileInput {
        model: model.map(String::from),
        ..ProfileInput::new(provider, provider)
    };
    m.save(input, key.map(String::from)).unwrap().profile.id
}

fn check(tools: Vec<ToolStatus>, local: Vec<LocalServer>, m: &ModelSettings) -> Readiness {
    let snapshot = Snapshot {
        checked_at_ms: 1,
        tools,
        local,
    };
    readiness(&snapshot, &agents(vec![]), &m.list().unwrap())
}

fn both_signed_in() -> Vec<ToolStatus> {
    let tools = ["claude", "codex"].map(|t| installed(t, Some(true)));
    tools.to_vec()
}

fn ollama() -> LocalServer {
    LocalServer {
        provider: "ollama".into(),
        label: "Ollama".into(),
        models: 2,
    }
}

#[test]
fn nothing_installed_or_configured_suggests_nothing() {
    let r = check(vec![], vec![], &models());
    assert!(r.backends.is_empty() && r.suggested.is_none());
    assert!(r.signed_out.is_empty() && r.local_detected.is_empty());
}

#[test]
fn a_signed_in_cli_comes_before_a_connected_default_provider() {
    let m = models();
    let nim = add(&m, "nvidia", Some("nvidia/nemotron"), Some("nv-test"));
    assert!(m.list().unwrap()[0].is_default);
    let r = check(both_signed_in(), vec![], &m);
    assert_eq!(r.suggested.as_deref(), Some("cli:claude"));
    let r = check(vec![installed("codex", Some(true))], vec![], &m);
    assert_eq!(r.suggested.as_deref(), Some("cli:codex"));
    let r = check(vec![], vec![], &m);
    assert_eq!(r.suggested.as_deref(), Some(nim.as_str()));
}

#[test]
fn a_signed_out_or_unknown_cli_is_offered_for_sign_in_not_preselected() {
    let m = models();
    let openai = add(&m, "openai", Some("gpt-5"), Some("sk-test"));
    let tools = vec![installed("claude", Some(false)), installed("codex", None)];
    let r = check(tools, vec![], &m);
    assert_eq!(r.suggested.as_deref(), Some(openai.as_str()));
    let out: Vec<&str> = r.signed_out.iter().map(|c| c.tool.as_str()).collect();
    assert_eq!(out, ["claude", "codex"]);
    assert_eq!(r.backends[1].status, "sign-in unknown");
    assert!(!r.backends[0].ready && !r.backends[1].ready);
}

#[test]
fn a_key_variable_is_named_as_what_the_cli_will_use() {
    let mut claude = installed("claude", Some(true));
    claude.key_variables = vec!["ANTHROPIC_API_KEY".into()];
    let r = check(vec![claude.clone()], vec![], &models());
    let b = &r.backends[0];
    assert_eq!(
        b.status,
        "signed in · an API key variable is also set and will be used instead"
    );
    assert_eq!(b.key_variables, ["ANTHROPIC_API_KEY"]);
    claude.own_sign_in = Some(false);
    let r = check(vec![claude], vec![], &models());
    assert!(!r.backends[0].status.starts_with("signed in"));
    assert_eq!(r.backends[0].own_sign_in, Some(false));
}

#[test]
fn agents_without_a_verified_chat_mode_are_terminal_only() {
    let tools = ["opencode", "gemini", "kimi"].map(|t| installed(t, None));
    let r = check(tools.to_vec(), vec![], &models());
    assert!(r.backends.is_empty() && r.signed_out.is_empty());
    assert_eq!(r.terminal_only.len(), 3);
}

#[test]
fn providers_need_their_key_and_local_servers_must_be_running() {
    let m = models();
    add(&m, "openai", Some("gpt-5"), None);
    let local = add(&m, "ollama", Some("qwen3:8b"), None);
    let r = check(vec![], vec![], &m);
    assert_eq!(r.suggested, None);
    assert_eq!(r.backends[0].status, "API key needed");
    assert_eq!(r.backends[1].status, "not running");
    let r = check(vec![], vec![ollama()], &m);
    assert_eq!(r.suggested.as_deref(), Some(local.as_str()));
    assert_eq!(r.backends[1].kind, BackendKind::Local);
    // It is set up already, so it is not offered again.
    assert!(r.local_detected.is_empty());
    let r = check(vec![], vec![ollama()], &models());
    assert_eq!(r.local_detected, vec![ollama()]);
    // An API provider comes before a local model.
    let groq = add(&m, "groq", Some("llama"), Some("gsk-test"));
    let r = check(vec![], vec![ollama()], &m);
    assert_eq!(r.suggested.as_deref(), Some(groq.as_str()));
}

/// A fake `claude` that counts its probes and signs in when a file appears.
#[cfg(unix)]
#[test]
fn the_probe_runs_once_until_asked_again() {
    use eak_desktop::readiness::ReadinessState;
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("eak-readiness-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("claude");
    std::fs::write(
        &bin,
        "#!/bin/sh\nD=$(dirname \"$0\")\ncase \"$1\" in\n  --version) echo x >> \"$D/count\"; echo \"9.1.0 (Claude Code)\" ;;\n  auth) if [ -f \"$D/in\" ]; then echo '{\"loggedIn\":true}'; else echo '{\"loggedIn\":false}'; exit 1; fi ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let count = || {
        std::fs::read_to_string(dir.join("count"))
            .unwrap()
            .lines()
            .count()
    };
    let a = agents(vec![dir.clone()]);
    let state = ReadinessState::new(default_transport());
    let claude = |s: &Snapshot| s.tools[0].signed_in;
    // Two openings at once, as when the panel opens while the app is starting: one probe.
    std::thread::scope(|s| {
        s.spawn(|| state.snapshot(&a, false, None));
        s.spawn(|| state.snapshot(&a, false, None));
    });
    assert_eq!(claude(&state.snapshot(&a, false, None)), Some(false));
    assert_eq!(count(), 1);
    std::fs::write(dir.join("in"), "").unwrap();
    assert_eq!(claude(&state.snapshot(&a, false, None)), Some(false));
    // The sign-in that is being watched is asked again; the answer is kept.
    let s = state.snapshot(&a, true, Some("claude"));
    assert_eq!(claude(&s), Some(true));
    assert_eq!(claude(&state.snapshot(&a, false, None)), Some(true));
    assert_eq!(count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_agent_is_listed_for_sign_in_also_when_it_is_not_installed() {
    let all: Vec<ToolStatus> = builtin_tools()
        .iter()
        .map(|t| probe(t.as_ref(), &Locator::only(vec![]), None))
        .collect();
    let r = check(all, vec![], &models());
    let ids: Vec<&str> = r.tools.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["claude", "codex", "opencode", "gemini", "kimi"]);
    assert!(r.backends.is_empty() && r.signed_out.is_empty() && r.terminal_only.is_empty());
}

#[test]
fn a_sign_in_is_done_only_when_the_tool_itself_says_so() {
    let judge = |own: Option<bool>, tab: Tab, already: bool| {
        let mut t = installed("claude", own);
        // A key variable makes the tool usable; it is not a sign-in.
        t.signed_in = Some(true);
        sign_in_step(&t, tab, already).state
    };
    use StepState::*;
    assert_eq!(judge(Some(false), Tab::Running, false), Waiting);
    assert_eq!(judge(Some(true), Tab::Running, false), Done);
    // It was signed in before: the running command is not over yet.
    assert_eq!(judge(Some(true), Tab::Running, true), Waiting);
    assert_eq!(judge(Some(true), Tab::Ended(Some(0)), true), Done);
    assert_eq!(judge(Some(false), Tab::Ended(Some(0)), false), Failed);
    assert_eq!(judge(Some(false), Tab::Ended(Some(1)), false), Failed);
    assert_eq!(judge(Some(false), Tab::Closed, false), Failed);
    // A tool that cannot tell is never "done".
    assert_eq!(judge(None, Tab::Running, false), Waiting);
    assert_eq!(judge(None, Tab::Ended(Some(0)), false), Unverified);
    assert_eq!(judge(None, Tab::Ended(Some(1)), false), Failed);
}

#[test]
fn an_install_is_done_only_when_the_program_is_found() {
    let found = installed("codex", None);
    let mut missing = found.clone();
    missing.binary = None;
    let state = |t: &ToolStatus, tab| install_step(t, tab).state;
    assert_eq!(state(&missing, Tab::Running), StepState::Waiting);
    assert_eq!(state(&missing, Tab::Ended(Some(0))), StepState::Failed);
    let failed = install_step(&missing, Tab::Ended(Some(127)));
    assert!(failed.detail.contains("127"), "{}", failed.detail);
    let mut there = found;
    there.reason = None;
    assert_eq!(state(&there, Tab::Ended(Some(0))), StepState::Done);
}
