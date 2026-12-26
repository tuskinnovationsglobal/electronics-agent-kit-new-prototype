//! Real ConPTY tests: the Windows shells EAK offers, each in its own pseudo-terminal.
#![cfg(windows)]

use eak_terminal::{CreateOptions, Manager, State};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wait for `pattern` in the output, answering ConPTY's question for the cursor position the way
/// the app's terminal view does (the shell does not start before the answer).
fn wait_output(m: &Manager, id: u64, pattern: &str) -> String {
    let end = Instant::now() + Duration::from_secs(60);
    let mut answered = 0;
    loop {
        let raw = m.scrollback(id).unwrap().0;
        let asked = raw.matches("\x1b[6n").count();
        if asked > answered {
            m.write(id, b"\x1b[1;1R").unwrap();
            answered = asked;
        }
        let text = m.read(id, None).unwrap();
        if text.contains(pattern) {
            return text;
        }
        assert!(Instant::now() < end, "`{pattern}` never appeared:\n{text}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn windows_shells_print_the_welcome_text_and_run_the_first_command() {
    let m = Manager::new(Arc::new(|_| {}));
    m.set_welcome(Arc::new(|_: &std::path::Path| {
        vec![
            "EAK project A & B, revision 7".into(),
            "Agents: run `claude` (or your CLI)".into(),
        ]
    }));
    for (shell, name) in [("cmd.exe", "cmd 1"), ("powershell.exe", "powershell 1")] {
        let info = m
            .create(CreateOptions {
                shell: Some(shell.into()),
                cols: Some(120),
                env: vec![("EAK_AGENT_NAME".into(), "claude-code".into())],
                run: Some("echo first-command".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(info.name, name);
        let text = wait_output(&m, info.id, "EAK project A _ B, revision 7");
        assert!(!text.contains("Write-Host"), "{text}");
        wait_output(&m, info.id, "Agents: run `claude` (or your CLI)");
        // Typed once at the prompt, then printed by the shell.
        let end = Instant::now() + Duration::from_secs(60);
        while wait_output(&m, info.id, "first-command")
            .matches("first-command")
            .count()
            < 2
        {
            assert!(Instant::now() < end, "the command never ran");
            std::thread::sleep(Duration::from_millis(50));
        }
        // The shell stays open and is back at its prompt.
        let end = Instant::now() + Duration::from_secs(20);
        while m.info(info.id).unwrap().status.state != State::Idle {
            assert!(
                Instant::now() < end,
                "{:?}",
                m.info(info.id).unwrap().status
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        m.close(info.id).unwrap();
    }
    assert!(m.overview().windows_build.is_some_and(|b| b > 17000));
}

/// A session made through the API while no terminal view shows it: nobody but the manager answers
/// ConPTY's question for the cursor, without which the shell never starts. Then a restart, which
/// used to wait for ever on the old terminal's unread output (ADR-0129).
#[test]
fn a_shell_nobody_looks_at_comes_up_and_restarts() {
    use eak_terminal::api::dispatch;
    use serde_json::json;
    let m = Manager::new(Arc::new(|_| {}));
    let shells = eak_terminal::available_shells();
    let has = |name: &str| shells.iter().any(|s| s.to_lowercase().ends_with(name));
    // The runner has all four; a computer without one of them tests the others.
    for name in ["powershell.exe", "cmd.exe"] {
        assert!(has(name), "{shells:?}");
    }
    eprintln!("shells: {shells:?}");
    // `bash.exe` in the Windows folder starts WSL, which needs a Linux installed.
    let wsl = |s: &str| s.to_lowercase().contains(r"\windows\");
    for shell in shells
        .iter()
        .filter(|s| !(s.ends_with("bash.exe") && wsl(s)))
    {
        let made = json!({"shell": shell, "cols": 120, "wait_ready_ms": 60_000});
        let id = dispatch(&m, "session.create", made).unwrap()["id"].clone();
        for word in ["first", "second"] {
            // Quoted apart, so the typed line does not match what it prints.
            let name = shell.to_lowercase();
            let command = if name.ends_with("cmd.exe") {
                format!("echo {word}^-run")
            } else if name.ends_with("bash.exe") {
                format!("printf '%s-run\\n' {word}")
            } else {
                format!("echo ('{word}' + '-run')")
            };
            let run = json!({"id": id, "command": command, "timeout_ms": 60_000});
            dispatch(&m, "session.run", run).unwrap();
            let end = Instant::now() + Duration::from_secs(30);
            let n = id.as_u64().unwrap();
            while !m.read(n, None).unwrap().contains(&format!("{word}-run")) {
                let text = m.read(n, None).unwrap();
                assert!(Instant::now() < end, "{shell}: {word} never ran:\n{text}");
                std::thread::sleep(Duration::from_millis(50));
            }
            if word == "first" {
                let start = Instant::now();
                dispatch(&m, "session.restart", json!({"id": id})).unwrap();
                let took = start.elapsed();
                assert!(took < Duration::from_secs(20), "restart took {took:?}");
            }
        }
        m.close(id.as_u64().unwrap()).unwrap();
    }
}

/// Regression (field report): after EAK was closed and opened again, a restarted pane had no project
/// variables, and nothing sent to it ran before a terminal view showed it.
#[test]
fn a_restored_pane_restarts_unseen_with_the_variables_of_a_new_one() {
    use eak_terminal::api::dispatch;
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("eak-restored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("terminal-sessions.json");
    {
        let m = Manager::with_manifest(Arc::new(|_| {}), manifest.clone());
        m.set_context(Some(dir.clone()), Some("Board".into()), Some("p-1".into()));
        let env = json!({"SOME_API_KEY": "do-not-persist-4f2a"});
        let made = json!({"shell": "cmd.exe", "env": env});
        dispatch(&m, "session.create", made).unwrap();
        m.shutdown();
    }
    let saved = std::fs::read_to_string(&manifest).unwrap();
    assert!(!saved.contains("do-not-persist-4f2a") && !saved.contains("SOME_API_KEY"));

    let m = Manager::with_manifest(Arc::new(|_| {}), manifest);
    let old = m.overview().sessions.remove(0);
    assert_eq!(old.status.state, State::Ended);
    let restarted = dispatch(&m, "session.restart", json!({"id": old.id})).unwrap();
    let made = json!({"space": old.space, "shell": "cmd.exe"});
    let new = dispatch(&m, "session.create", made).unwrap();
    assert_eq!(restarted["spec"]["env"], new["spec"]["env"]);
    let env = m.info(old.id).unwrap().spec.env;
    let names: Vec<&str> = env.iter().map(|v| v.0.as_str()).collect();
    assert_eq!(names, ["EAK_PROJECT_DIR", "EAK_PROJECT_ID"]);

    let see = |id: u64, want: &str| {
        let end = Instant::now() + Duration::from_secs(60);
        while !m.read(id, None).unwrap().contains(want) {
            let text = m.read(id, None).unwrap();
            assert!(Instant::now() < end, "{want} never appeared:\n{text}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // Raw input first, at once: it waits for the shell instead of being typed into nothing.
    let send = json!({"id": old.id, "text": "echo typed^-early\r"});
    dispatch(&m, "session.send_input", send).unwrap();
    see(old.id, "typed-early");
    let command = "echo ctx:%EAK_PROJECT_ID%:%EAK_SESSION_ID%:end";
    let new_id = new["id"].as_u64().unwrap();
    for id in [old.id, new_id] {
        let run = json!({"id": id, "command": command, "timeout_ms": 60_000});
        dispatch(&m, "session.run", run).unwrap();
        see(id, &format!("ctx:p-1:{id}:end"));
    }
    m.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A program that shows no prompt is not a shell that came up: nothing is typed into it, and a
/// create that asked for a ready shell leaves nothing behind.
#[test]
fn a_dead_shell_is_reported_and_not_typed_into() {
    use eak_terminal::api::dispatch;
    use serde_json::json;
    let m = Manager::new(Arc::new(|_| {}));
    // It reads its input to the end and prints nothing before that.
    let silent = r"C:\Windows\System32\sort.exe";
    let made = json!({"shell": silent, "wait_ready_ms": 3_000});
    let e = dispatch(&m, "session.create", made).unwrap_err();
    assert!(e.contains("no prompt"), "{e}");
    assert!(m.overview().sessions.is_empty());

    let made = dispatch(&m, "session.create", json!({ "shell": silent })).unwrap();
    assert_eq!(made["status"]["state"], "running", "not idle: {made}");
    let run = json!({"id": made["id"], "command": "echo lost", "timeout_ms": 1_000});
    let e = dispatch(&m, "session.run", run).unwrap_err();
    assert!(e.contains("not typed"), "{e}");
    // Raw input answered ok although nothing would ever read it.
    let send = json!({"id": made["id"], "text": "lost\r"});
    let e = dispatch(&m, "session.send_input", send).unwrap_err();
    assert!(e.contains("not typed"), "{e}");
    let missing = json!({"command": [r"C:\no\such\program.exe"]});
    assert!(dispatch(&m, "session.create", missing).is_err());
    m.close(made["id"].as_u64().unwrap()).unwrap();
    assert!(m.overview().sessions.is_empty());
}
