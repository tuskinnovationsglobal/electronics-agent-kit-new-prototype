//! Explicit call context. Every harness call names its project (folder path, optionally the
//! expected project id) and its session; nothing is read from a process-wide "active project".
//!
//! Defaults come from the environment an EAK terminal session exports (context contract with
//! the terminal workspace): `EAK_PROJECT_DIR`, `EAK_PROJECT_ID`, `EAK_SESSION_ID`,
//! `EAK_HARNESS_SOCKET`, `EAK_HARNESS_TOKEN_FILE`; plus `EAK_AGENT_NAME`
//! and `EAK_HARNESS_APPLY_MODE=propose` (ADR-0051). Explicit flags or tool arguments always win,
//! and every response echoes the project id and revision it acted on.

use crate::proposal::ApplyMode;
use eak_runtime::OperationClass;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const ENV_PROJECT_DIR: &str = "EAK_PROJECT_DIR";
pub const ENV_PROJECT_ID: &str = "EAK_PROJECT_ID";
pub const ENV_SESSION_ID: &str = "EAK_SESSION_ID";
pub const ENV_AGENT_NAME: &str = "EAK_AGENT_NAME";
/// The name EAK launched this session's agent under (ADR-0129).
pub const ENV_SESSION_AGENT: &str = "EAK_SESSION_AGENT";
pub const ENV_SOCKET: &str = "EAK_HARNESS_SOCKET";
pub const ENV_TOKEN_FILE: &str = "EAK_HARNESS_TOKEN_FILE";
pub const ENV_APPLY_MODE: &str = "EAK_HARNESS_APPLY_MODE";

/// Which project a call targets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectRef {
    /// Absolute project folder (the folder holding `project.eak.json`).
    pub dir: Option<PathBuf>,
    /// When set, the call is refused unless the folder holds exactly this project.
    pub id: Option<String>,
}

/// Who is calling and under which standing approval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallContext {
    pub project: ProjectRef,
    pub session_id: String,
    pub agent: String,
    /// Highest operation class the session may execute without a person: at most
    /// engineering-impacting. Destructive commands are decided by [`crate::approval`] (ADR-0104).
    pub max_class: OperationClass,
    /// `propose`: design tools build a proposal a person reviews and applies; the project
    /// does not change (ADR-0051). Default `apply`.
    #[serde(default)]
    pub apply_mode: ApplyMode,
    /// Explicit app endpoint (socket + token file), if the terminal exported one.
    #[serde(default)]
    pub socket: Option<String>,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    /// The tool of an agent EAK launched under a name, so WEFT can enter it by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched: Option<String>,
    /// The job this call does the work of (`crate::jobs`), so it can be cancelled.
    #[serde(default)]
    pub job: Option<String>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl CallContext {
    /// Context from the environment only (flags are applied on top by the CLI).
    pub fn from_env() -> CallContext {
        CallContext {
            project: ProjectRef {
                dir: env(ENV_PROJECT_DIR).map(PathBuf::from),
                id: env(ENV_PROJECT_ID),
            },
            session_id: env(ENV_SESSION_ID)
                .unwrap_or_else(|| format!("cli-{}", std::process::id())),
            agent: env(ENV_AGENT_NAME).unwrap_or_else(|| "external-agent".into()),
            max_class: OperationClass::EngineeringImpacting,
            apply_mode: if env(ENV_APPLY_MODE).is_some_and(|v| v.eq_ignore_ascii_case("propose")) {
                ApplyMode::Propose
            } else {
                ApplyMode::Apply
            },
            socket: env(ENV_SOCKET),
            token_file: env(ENV_TOKEN_FILE).map(PathBuf::from),
            launched: None,
            job: None,
        }
    }

    /// An agent EAK launched under a name has that name in every call from its session. A tool's
    /// MCP registration carries the tool's own name (`--agent claude-code`), which used to give
    /// one agent two identities.
    pub fn settle(&mut self) {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        self.settle_from(get);
    }

    fn settle_from(&mut self, get: impl Fn(&str) -> Option<String>) {
        let own = get(ENV_SESSION_ID).is_some_and(|s| s == self.session_id);
        if let (true, Some(name)) = (own, get(ENV_SESSION_AGENT)) {
            self.agent = name;
            let tool = get(crate::weft::ENV_AGENT_TOOL);
            self.launched = Some(tool.unwrap_or_else(|| "unknown".into()));
        }
    }

    /// Apply per-call overrides (`project_dir` / `project_id` tool arguments).
    pub fn with_args(&self, args: &serde_json::Value) -> CallContext {
        let mut c = self.clone();
        if let Some(d) = args.get("project_dir").and_then(|v| v.as_str()) {
            if c.project.dir.as_deref() != Some(std::path::Path::new(d)) {
                // A different folder: an id taken from the environment no longer applies.
                c.project.id = None;
            }
            c.project.dir = Some(PathBuf::from(d));
        }
        if let Some(i) = args.get("project_id").and_then(|v| v.as_str()) {
            c.project.id = Some(i.into());
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launched_session_has_one_name_whatever_the_registration_says() {
        let env = |k: &str| {
            let v = match k {
                ENV_SESSION_ID => "7",
                ENV_SESSION_AGENT => "layout",
                crate::weft::ENV_AGENT_TOOL => "claude-code",
                _ => return None,
            };
            Some(v.to_string())
        };
        let mut c = CallContext::from_env();
        (c.agent, c.session_id) = ("claude-code".into(), "7".into());
        c.settle_from(env);
        assert_eq!(c.agent, "layout");
        assert_eq!(c.launched.as_deref(), Some("claude-code"));
        // Another session, named on the command line, is somebody else.
        let mut c = CallContext::from_env();
        (c.agent, c.session_id) = ("other".into(), "8".into());
        c.settle_from(env);
        assert_eq!((c.agent.as_str(), c.launched), ("other", None));
    }
}
