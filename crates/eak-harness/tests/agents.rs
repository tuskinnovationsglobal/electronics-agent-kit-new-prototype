//! `eak agent` end to end (ADR-0129): the real `eak` program against a real control API and real
//! terminal sessions. The agent is a stand-in program that reports through `eak agent hook`, as Claude
//! Code does through the hooks EAK gives it. No model, no network, no sign-in.

use eak_terminal::api::{request, serve};
use eak_terminal::{AgentPlan, AgentRequest, AgentToolInfo, Launcher, Manager};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EAK: &str = env!("CARGO_BIN_EXE_eak");

#[cfg(windows)]
const BROKEN: &[&str] = &["cmd.exe", "/c", "echo no licence here& exit 3"];
#[cfg(unix)]
const BROKEN: &[&str] = &["/bin/sh", "-c", "echo no licence here; exit 3"];

/// The stand-in agent: this test program, started again in a terminal session by [`StandIn`]. Run
/// as a test it does nothing. Each line typed is one turn; `ask` asks a person first, `fail` ends
/// in an error, `quit` ends the program. `STAND_IN` is `hooks` or `mute`.
#[test]
fn stand_in_agent() {
    let Ok(kind) = std::env::var("STAND_IN") else {
        return;
    };
    let say = |event: Value| {
        if kind == "hooks" {
            hook(&event, &[]);
        }
    };
    let line = || {
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(n) if n > 0 => line.trim().to_string(),
            _ => std::process::exit(0),
        }
    };
    let turn = |text: &str| {
        say(json!({"hook_event_name": "UserPromptSubmit", "prompt": "private"}));
        print!("working...\r");
        std::io::stdout().flush().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        match text {
            "ask" => {
                say(
                    json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
                    "tool_input": {"command": "private"}}),
                );
                println!("May I? (y/n)");
                line();
            }
            "fail" => {
                say(json!({"hook_event_name": "StopFailure", "error": "rate_limit"}));
                return;
            }
            "quit" => std::process::exit(0),
            _ => {}
        }
        println!("{:<20}", format!("did {text}"));
        say(json!({"hook_event_name": "Stop", "last_assistant_message": format!("did {text}")}));
    };
    let name = std::env::var("EAK_SESSION_AGENT").unwrap_or_default();
    println!("stand-in agent {name}");
    say(json!({"hook_event_name": "SessionStart", "source": "startup"}));
    let brief = std::env::args().skip_while(|a| a != "--brief").nth(1);
    if let Some(brief) = brief {
        turn(&brief);
    }
    loop {
        print!("> ");
        std::io::stdout().flush().unwrap();
        turn(&line());
    }
}

/// Run `eak agent hook` as a tool does: the event on stdin, no shell between.
fn hook(event: &Value, env: &[(&str, &str)]) -> Output {
    let mut child = Command::new(EAK)
        .args(["agent", "hook"])
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // With the mark PowerShell can put before what it pipes.
    let mut stdin = child.stdin.take().unwrap();
    write!(stdin, "\u{feff}{event}").unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

struct StandIn;

impl Launcher for StandIn {
    fn tools(&self) -> Vec<AgentToolInfo> {
        vec![AgentToolInfo {
            id: "stand-in".into(),
            label: "Stand-in".into(),
            path: Some("this test".into()),
            models: vec![],
            state_from: "hook",
        }]
    }

    fn plan(&self, r: &AgentRequest) -> Result<AgentPlan, String> {
        let own = std::env::current_exe().unwrap().display().to_string();
        let mut argv: Vec<String> = match r.tool.as_str() {
            "stand-in" | "mute" => [own.as_str(), "stand_in_agent", "--exact", "--nocapture"]
                .map(String::from)
                .to_vec(),
            "broken" => BROKEN.iter().map(|w| w.to_string()).collect(),
            "missing" => vec!["/no/such/program".into()],
            other => return Err(format!("no tool named `{other}`; there are: stand-in")),
        };
        if let Some(brief) = &r.brief {
            // The test runner takes what follows as more names of tests.
            argv.extend(["--".into(), "--brief".into(), brief.clone()]);
        }
        let hooks = r.tool == "stand-in";
        let env = vec![
            ("EAK_SESSION_AGENT".to_string(), r.name.clone()),
            (
                "STAND_IN".into(),
                if hooks { "hooks" } else { "mute" }.into(),
            ),
        ];
        Ok(AgentPlan {
            argv,
            env,
            program: "stand-in".into(),
            hooks,
            type_brief: false,
        })
    }
}

struct App {
    manager: Arc<Manager>,
    dir: PathBuf,
    api: PathBuf,
}

impl App {
    fn start(tag: &str) -> App {
        let dir = std::env::temp_dir().join(format!("eak-agents-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let api = dir.join("terminal-api.json");
        let manager = Manager::new(Arc::new(|_| {}));
        manager.set_base_env(vec![(
            "EAK_TERMINAL_API_FILE".into(),
            api.display().to_string(),
        )]);
        manager.set_launcher(Arc::new(StandIn));
        serve(Arc::clone(&manager), &api).unwrap();
        App { manager, dir, api }
    }

    fn run(&self, words: &[&str]) -> Output {
        run(&self.api, &self.dir, words)
    }

    /// `eak --json agent ...` that has to succeed.
    fn ok(&self, words: &[&str]) -> Value {
        let out = self.run(words);
        let v = json_of(&out);
        assert_eq!(v["ok"], true, "{words:?}: {v}");
        v["result"].clone()
    }

    fn refused(&self, words: &[&str]) -> Value {
        let v = json_of(&self.run(words));
        assert_eq!(v["ok"], false, "{words:?} should be refused: {v}");
        v["error"].clone()
    }

    fn launch(&self, name: &str, tool: &str, more: &[&str]) -> Value {
        let mut words = vec!["launch", "--name", name, "--tool", tool];
        words.extend(more);
        let launched = self.ok(&words);
        // Shown when the test fails.
        if let Ok(r) = self.manager.read_agent(name, None, None) {
            eprintln!("{name}: {launched}\n{}", r["text"].as_str().unwrap_or(""));
        }
        launched
    }

    fn state(&self, name: &str) -> Value {
        self.ok(&["list", name])["agents"][0].clone()
    }

    fn until(&self, name: &str, state: &str) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let a = self.state(name);
            if a["state"] == state {
                return a;
            }
            assert!(Instant::now() < end, "{name} never was {state}: {a}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for s in self.manager.overview().sessions {
            let _ = self.manager.close(s.id);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(api: &Path, project: &Path, words: &[&str]) -> Output {
    let mut c = Command::new(EAK);
    c.arg("--json").arg("--project").arg(project).arg("agent");
    c.args(words).env("EAK_TERMINAL_API_FILE", api);
    for k in [
        "EAK_SESSION_ID",
        "EAK_SESSION_AGENT",
        "EAK_HARNESS_APPLY_MODE",
    ] {
        c.env_remove(k);
    }
    c.output().unwrap()
}

fn json_of(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        let err = String::from_utf8_lossy(&out.stderr);
        panic!("not JSON ({e}): {text}\n{err}")
    })
}

#[test]
fn an_agent_is_launched_messaged_waited_for_and_stopped() {
    let app = App::start("life");
    let tools = app.ok(&["tools"]);
    assert_eq!(tools["tools"][0]["id"], "stand-in", "{tools}");

    let dry = app.launch("layout", "stand-in", &["--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert!(app.manager.overview().sessions.is_empty(), "nothing made");

    let a = app.launch("layout", "stand-in", &["--scope", "pcb"]);
    let session = a["session_id"].as_u64().unwrap();
    assert_eq!(a["state"], "idle", "{a}");
    assert_eq!(a["state_source"], "hook", "{a}");
    assert_eq!(a["actor"], format!("agent:layout@{session}"));
    let sessions = app.manager.overview().sessions;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].name, "layout", "the tab has the same name");

    // One name, one agent.
    let e = app.refused(&["launch", "--name", "layout", "--tool", "stand-in"]);
    assert!(e["message"].as_str().unwrap().contains("already"), "{e}");
    assert_eq!(app.manager.overview().sessions.len(), 1);

    // One call types and submits; the tool's own hook confirms it.
    let sent = app.ok(&["send", "layout", "first task"]);
    assert_eq!(sent["status"], "delivered", "{sent}");
    assert_eq!(sent["confirmed_by"], "hook", "{sent}");
    // It works: the next message waits for its turn to end.
    let sent = app.ok(&["send", "layout", "second task"]);
    assert_eq!(sent["status"], "queued", "{sent}");
    let w = app.ok(&["wait", "layout", "--until", "idle", "--timeout", "30"]);
    assert_eq!(w["met"], true, "{w}");
    assert_eq!(w["agent"]["last_message"], "did second task", "{w}");

    // Clean text: the overdrawn line is gone, and the cursor gives only what is new.
    let r = app.ok(&["read", "layout"]);
    let text = r["text"].as_str().unwrap();
    assert!(
        text.contains("did first task") && !text.contains("working..."),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'), "{text}");
    app.ok(&["send", "layout", "third"]);
    app.ok(&["wait", "layout", "--timeout", "30"]);
    let cursor = r["cursor"].to_string();
    let r = app.ok(&["read", "layout", "--since", &cursor]);
    let text = r["text"].as_str().unwrap();
    assert!(
        text.contains("did third") && !text.contains("first"),
        "{text}"
    );

    let stopped = app.ok(&["stop", "layout"]);
    assert_eq!(stopped["state"], "exited");
    assert!(app.manager.overview().sessions.is_empty());
    let e = app.refused(&["send", "layout", "hello"]);
    assert!(e["message"].as_str().unwrap().contains("ended"), "{e}");
    // The name is free again.
    app.launch("layout", "stand-in", &[]);
}

#[test]
fn questions_errors_and_the_end_come_from_the_hooks() {
    let app = App::start("states");
    app.launch("reviewer", "stand-in", &[]);
    app.ok(&["send", "reviewer", "ask"]);
    let out = app.run(&["wait", "reviewer", "--timeout", "30"]);
    assert_eq!(out.status.code(), Some(5), "not met: {}", json_of(&out));
    let a = app.state("reviewer");
    assert_eq!(
        (&a["state"], &a["state_source"]),
        (&json!("needs_input"), &json!("hook"))
    );
    assert_eq!(a["detail"], "wants to use Bash");
    assert!(!a.to_string().contains("private"), "{a}");
    // Answering is an explicit act.
    let sent = app.ok(&["send", "reviewer", "more work"]);
    assert_eq!(sent["status"], "queued", "{sent}");
    app.ok(&["send", "reviewer", "y", "--now"]);
    let w = app.ok(&["wait", "reviewer", "--timeout", "40"]);
    assert_eq!(w["agent"]["last_message"], "did more work", "{w}");

    app.ok(&["send", "reviewer", "fail"]);
    let a = app.until("reviewer", "blocked");
    assert!(a["detail"].as_str().unwrap().contains("rate_limit"), "{a}");
    app.ok(&["send", "reviewer", "quit", "--now"]);
    let w = app.ok(&["wait", "reviewer", "--until", "done", "--timeout", "30"]);
    assert_eq!(w["met"], true, "{w}");
    let reviewer = app.state("reviewer");
    assert_eq!(reviewer["state_source"], "process", "{reviewer}");
}

#[test]
fn a_launch_that_fails_leaves_nothing_and_says_why() {
    let app = App::start("fail");
    for (tool, why) in [
        ("broken", "no licence here"),
        ("missing", "not launched"),
        ("nonsense", "no tool named"),
    ] {
        let e = app.refused(&["launch", "--name", "x", "--tool", tool]);
        assert!(e["message"].as_str().unwrap().contains(why), "{tool}: {e}");
    }
    assert!(app.manager.overview().sessions.is_empty());
    assert_eq!(app.ok(&["list"])["agents"], json!([]));
    let e = app.refused(&["launch", "--name", "Not Valid", "--tool", "stand-in"]);
    assert!(e["message"].as_str().unwrap().contains("a-z"), "{e}");
    let e = app.refused(&["read", "nobody"]);
    assert_eq!(e["code"], "not_found", "{e}");
}

#[test]
fn a_tool_without_hooks_is_judged_by_its_screen_and_labelled_a_guess() {
    let app = App::start("guess");
    let a = app.launch("quiet", "mute", &[]);
    assert_eq!(a["state_source"], "guess", "{a}");
    let sent = app.manager.send_agent("quiet", "hello", true).unwrap();
    assert_eq!(sent["status"], "typed", "{sent}");
}

/// The first message goes with the start, and its answer is the first idle moment.
#[test]
fn a_brief_file_is_the_first_message() {
    let app = App::start("brief");
    let brief = app.dir.join("brief.md");
    std::fs::write(&brief, "place C1 & C2 at 50%\n").unwrap();
    app.launch("placer", "stand-in", &["--brief", brief.to_str().unwrap()]);
    let w = app.ok(&["wait", "placer", "--timeout", "30"]);
    assert_eq!(
        w["agent"]["last_message"], "did place C1 & C2 at 50%",
        "{w}"
    );
}

#[test]
fn without_the_app_every_command_says_so() {
    let dir = std::env::temp_dir();
    let nowhere = dir.join("eak-no-app-at-all/terminal-api.json");
    for words in [
        &["list"][..],
        &["stop", "x"],
        &["launch", "--name", "x", "--tool", "claude"],
    ] {
        let v = json_of(&run(&nowhere, &dir, words));
        assert_eq!(v["error"]["code"], "app_unreachable", "{v}");
        let m = v["error"]["message"].as_str().unwrap();
        assert!(m.contains("desktop app is not running"), "{m}");
    }
}

#[test]
fn a_hook_with_a_wrong_token_changes_nothing() {
    let app = App::start("token");
    let a = app.launch("safe", "stand-in", &[]);
    let forged = app.dir.join("forged.json");
    let mut info: Value =
        serde_json::from_str(&std::fs::read_to_string(&app.api).unwrap()).unwrap();
    info["token"] = json!("0".repeat(64));
    std::fs::write(&forged, info.to_string()).unwrap();
    let hook = json!({"id": a["session_id"], "event": "StopFailure"});
    let e = request(&forged, "agent.hook", hook).unwrap_err();
    assert!(e.contains("unauthorized"), "{e}");
    assert_eq!(app.state("safe")["state"], "idle");
}

/// A decision only a person takes is refused in a terminal a program typed into: through the
/// session's own number, and through its processes when the number was removed (ADR-0129).
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_program_cannot_answer_for_a_person() {
    const PERSON: &str = "holds no EAK project";
    const PROGRAM: &str = "a program typed into this terminal";
    let app = App::start("person");
    let shell = || {
        let opts = eak_terminal::CreateOptions {
            cwd: Some(app.dir.clone()),
            shell: Some(if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }.into()),
            cols: Some(250),
            ..Default::default()
        };
        let id = app.manager.create(opts).unwrap().id;
        app.manager.wait_ready(id, Duration::from_secs(60)).unwrap();
        id
    };
    let seen = |id: u64, what: &str, times: usize| {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let text = app.manager.read(id, None).unwrap();
            if text.matches(what).count() >= times {
                return;
            }
            assert!(
                Instant::now() < end,
                "`{what}` not seen {times} times:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let waive = format!("{EAK} gate waive abc reason");

    // The keyboard: the command gets as far as looking for the project.
    let id = shell();
    app.manager
        .write(id, format!("{waive}\r").as_bytes())
        .unwrap();
    seen(id, PERSON, 1);
    // The same line from a program, and from then on also from the keyboard.
    let run = json!({"id": id, "command": waive});
    request(&app.api, "session.run", run).unwrap();
    seen(id, PROGRAM, 1);
    app.manager
        .write(id, format!("{waive}\r").as_bytes())
        .unwrap();
    seen(id, PROGRAM, 2);

    // Without its number the session is found by its processes.
    let id = shell();
    let forget = match cfg!(windows) {
        true => "set EAK_SESSION_ID=",
        false => "unset EAK_SESSION_ID",
    };
    for command in [forget, &waive] {
        let run = json!({"id": id, "command": command});
        request(&app.api, "session.run", run).unwrap();
    }
    seen(id, PROGRAM, 1);

    // An agent's own terminal never shows a person.
    let a = app.launch("typist", "stand-in", &[]);
    let agent = a["session_id"].as_u64();
    assert!(app.manager.typed_by_program(&[], agent).is_some());
}

/// The hook command itself, as a tool runs it: it reports, prints nothing and is quick.
#[test]
fn a_hook_reports_and_stays_silent() {
    let app = App::start("hook");
    let a = app.launch("plain", "mute", &[]);
    let start = Instant::now();
    let api = app.api.display().to_string();
    let session = a["session_id"].to_string();
    let env = [
        ("EAK_TERMINAL_API_FILE", api.as_str()),
        ("EAK_SESSION_ID", session.as_str()),
    ];
    let said = json!({"hook_event_name": "Stop", "last_assistant_message": "all done"});
    let out = hook(&said, &env);
    assert!(out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(start.elapsed() < Duration::from_secs(20));
    let a = app.state("plain");
    assert_eq!(a["state"], "idle", "{a}");
    assert_eq!(a["state_source"], "hook", "{a}");
    assert_eq!(a["last_message"], "all done", "{a}");
}
