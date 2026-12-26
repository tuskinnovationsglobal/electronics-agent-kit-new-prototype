//! How a tool is started as an agent with a name of its own (ADR-0129): identity in the
//! environment, the model, the first message, and hooks through which a tool that has them tells
//! EAK its state. The hooks go into a settings file in EAK's own data folder that is passed to
//! this one session; the person's own settings, sign-in and project files are not touched.

use crate::{session_env, AgentTool, LaunchPlan, Surface, APPLY_MODE_ENV};
use std::path::{Path, PathBuf};

/// A longer first message is typed instead: Windows limits a command line to 32,767 characters.
const LONGEST_ARGUMENT: usize = 20_000;

pub struct Named<'a> {
    pub name: &'a str,
    pub model: Option<&'a str>,
    pub brief: Option<&'a str>,
    pub scope: Option<&'a str>,
    pub project: &'a Path,
    pub cwd: &'a Path,
    /// Its edits change the project at once instead of becoming proposals.
    pub apply: bool,
    /// The installed `eak`, which the hooks run; without it there are none.
    pub cli: Option<&'a Path>,
    /// EAK's data folder.
    pub data: Option<&'a Path>,
}

#[derive(Debug)]
pub struct NamedPlan {
    pub plan: LaunchPlan,
    /// The tool will report its state.
    pub hooks: bool,
    /// The first message is not in the command line.
    pub type_brief: bool,
}

/// Give a session's environment the agent's own name. `EAK_SESSION_AGENT` wins over the tool's
/// name that its MCP registration carries (`eak_harness::context`).
pub fn name_session(env: &mut Vec<(String, String)>, name: &str) {
    env.retain(|(k, _)| k != "EAK_AGENT_NAME" && k != "EAK_SESSION_AGENT");
    env.push(("EAK_AGENT_NAME".into(), name.into()));
    env.push(("EAK_SESSION_AGENT".into(), name.into()));
}

/// A `.cmd` shim re-reads its arguments through the Windows command processor, which changes
/// quotes, percent signs and line ends.
fn is_shim(bin: &Path) -> bool {
    let ext = bin.extension().and_then(|e| e.to_str()).unwrap_or("");
    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
}

/// Write the hook settings; the file is the same for every session of a tool.
fn write_hooks(tool: &dyn AgentTool, named: &Named) -> Option<PathBuf> {
    let settings = tool.hook_settings(named.cli?)?;
    let dir = named.data?.join("agent-hooks");
    let file = dir.join(format!("{}.json", tool.agent_name()));
    let text = settings.to_string();
    if std::fs::read_to_string(&file).is_ok_and(|t| t == text) {
        return Some(file);
    }
    let new = file.with_extension("tmp");
    let done = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&new, text))
        .and_then(|()| std::fs::rename(&new, &file));
    match done {
        Ok(()) => Some(file),
        Err(e) => {
            eprintln!("eak-agents: no hooks for {}: {e}", tool.label());
            None
        }
    }
}

pub fn named_plan(tool: &dyn AgentTool, bin: &Path, named: &Named) -> Result<NamedPlan, String> {
    let hooks = write_hooks(tool, named);
    let brief = named.brief.map(str::trim).filter(|b| !b.is_empty());
    let as_argument =
        |b: &str| !b.starts_with('-') && b.len() <= LONGEST_ARGUMENT && !is_shim(bin);
    let type_brief = brief.is_some_and(|b| !as_argument(b));
    if type_brief && hooks.is_none() {
        return Err(format!(
            "this first message cannot go on {}'s command line (it starts with '-', is over {LONGEST_ARGUMENT} bytes, or the tool is a .cmd file), and EAK cannot tell when {} is ready to be typed to: launch it without a brief, then use agent send",
            tool.label(),
            tool.label()
        ));
    }
    let mut argv = vec![bin.display().to_string()];
    argv.extend(tool.session_args());
    if let Some(f) = &hooks {
        argv.extend(["--settings".to_string(), f.display().to_string()]);
    }
    if let Some(m) = named.model.map(str::trim).filter(|m| !m.is_empty()) {
        if m.starts_with('-') || m.contains(char::is_whitespace) {
            return Err(format!("{m:?} is not a model name"));
        }
        argv.extend(tool.model_args(m)?);
    }
    argv.extend(tool.launch_args(Surface::Terminal, brief.filter(|_| !type_brief))?);
    let mut env = session_env(tool, named.project, named.name);
    name_session(&mut env, named.name);
    for (k, v) in [
        ("EAK_AGENT_MODEL", named.model),
        ("EAK_AGENT_CAPABILITIES", named.scope),
    ] {
        env.extend(v.map(|v| (k.to_string(), v.to_string())));
    }
    if named.apply {
        env.retain(|(k, _)| k != APPLY_MODE_ENV);
        env.push((APPLY_MODE_ENV.into(), "apply".into()));
    }
    Ok(NamedPlan {
        plan: LaunchPlan {
            argv,
            env,
            cwd: named.cwd.to_path_buf(),
            surface: Surface::Terminal,
        },
        hooks: hooks.is_some(),
        type_brief,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{builtin_tools, find_tool};

    fn data(tag: &str) -> PathBuf {
        let name = format!("eak-named-{tag}-{}", std::process::id());
        std::env::temp_dir().join(name)
    }

    fn named<'a>(brief: Option<&'a str>, data: &'a Path) -> Named<'a> {
        Named {
            name: "layout",
            model: Some("opus"),
            brief,
            scope: Some("pcb, review"),
            project: Path::new("/work/board"),
            cwd: Path::new("/work/board/sub"),
            apply: false,
            cli: Some(Path::new("/opt/eak")),
            data: Some(data),
        }
    }

    #[test]
    fn claude_gets_its_name_model_and_session_hooks() {
        let dir = data("claude");
        let tools = builtin_tools();
        let claude = find_tool(&tools, "claude").unwrap();
        let bin = Path::new("/opt/claude");
        let p = named_plan(claude, bin, &named(Some("place C1"), &dir)).unwrap();
        assert!(p.hooks && !p.type_brief);
        let argv = &p.plan.argv;
        let after = |flag: &str| {
            let at = argv.iter().position(|a| a == flag).expect("flag");
            argv[at + 1].clone()
        };
        assert_eq!(after("--model"), "opus");
        assert_eq!(argv.last().unwrap(), "place C1");
        let text = std::fs::read_to_string(after("--settings")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let stop = &v["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(stop["command"], "/opt/eak");
        assert_eq!(stop["args"], serde_json::json!(["agent", "hook"]));
        assert_eq!(v.as_object().unwrap().len(), 1, "hooks and nothing else");
        let env = |k: &str| {
            let all: Vec<&str> = p.plan.env.iter().filter(|(n, _)| n == k).map(|(_, v)| v.as_str()).collect();
            all.join("|")
        };
        assert_eq!(env("EAK_AGENT_NAME"), "layout");
        assert_eq!(env("EAK_SESSION_AGENT"), "layout");
        assert_eq!(env("EAK_AGENT_TOOL"), "claude-code");
        assert_eq!(env("EAK_AGENT_CAPABILITIES"), "pcb, review");
        assert_eq!(env(APPLY_MODE_ENV), "propose");
        assert_eq!(p.plan.cwd, Path::new("/work/board/sub"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_the_command_line_cannot_carry_is_typed_or_refused() {
        let dir = data("brief");
        let tools = builtin_tools();
        let claude = find_tool(&tools, "claude").unwrap();
        let shim = Path::new("/opt/claude.cmd");
        let p = named_plan(claude, shim, &named(Some("50% \"x\"\nand y"), &dir)).unwrap();
        assert!(p.type_brief && !p.plan.argv.iter().any(|a| a.contains("50%")));
        // Codex has no hooks EAK can set for one session, so nothing says when it is ready.
        let codex = find_tool(&tools, "codex").unwrap();
        let shim = Path::new("/opt/codex.cmd");
        assert!(named_plan(codex, shim, &named(Some("go"), &dir)).is_err());
        let p = named_plan(codex, Path::new("/opt/codex"), &named(Some("go"), &dir)).unwrap();
        assert!(!p.hooks && !p.type_brief);
        // A tool whose model option EAK has not confirmed says so.
        let kimi = find_tool(&tools, "kimi").unwrap();
        assert!(named_plan(kimi, Path::new("/opt/kimi"), &named(None, &dir)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
