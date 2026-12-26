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
