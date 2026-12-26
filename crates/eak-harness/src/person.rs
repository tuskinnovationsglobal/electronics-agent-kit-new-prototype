//! Decisions only a person takes in a terminal: `eak allow-destructive`, `eak gate waive`, `eak
//! approvals deny`, `eak recover`, `eak design approve` and `eak rework approve`.
//!
//! A terminal alone proves nobody is there: a program can type into an EAK terminal through the
//! control API (`eak agent send`, `session.send_input`). So the app is asked who typed (ADR-0129),
//! before the question and again after the answer. It knows, because everything a program types
//! goes through it. When it cannot be asked although it should be there, the answer is no.
//!
//! This is no sandbox. A process with the person's rights can start a pseudo-terminal of its own
//! outside EAK, or write the record itself (`docs/SECURITY.md`).

use crate::agents::ENV_API_FILE;
use eak_terminal::api::{default_api_file, request, NOT_RUNNING};
use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

/// Whether a person is at this terminal, as far as EAK can tell. `Err` is the exit code; the
/// reason has been printed.
pub(crate) fn present(command: &str) -> Result<(), i32> {
    let why = if !std::io::stdin().is_terminal() {
        "needs an interactive terminal; this is a person's decision and is not available to agents, MCP or `eak call`".into()
    } else {
        let own = std::env::var_os(ENV_API_FILE).map(PathBuf::from);
        let session = std::env::var(crate::context::ENV_SESSION_ID).ok();
        match typed_by_program(own, default_api_file(), session.as_deref()) {
            None => return Ok(()),
            Some(why) => format!(
                "refused: {why}. This is a person's decision: open a new terminal and type it yourself"
            ),
        }
    };
    eprintln!("eak {command}: {why}");
    Err(1)
}

/// Why this terminal does not show a person, or `None`. `own` is the control API this terminal
/// names, `usual` the one of the installed app: a program could have changed the first.
fn typed_by_program(
    own: Option<PathBuf>,
    usual: Option<PathBuf>,
    session: Option<&str>,
) -> Option<String> {
    let mut asked = json!({ "pids": eak_terminal::console_pids() });
    if let Some(id) = session.and_then(|s| s.parse::<u64>().ok()) {
        asked["id"] = json!(id);
    }
    let usual = usual.filter(|u| own.as_ref() != Some(u));
    for (file, here) in [(own, true), (usual, false)] {
        let Some(file) = file else { continue };
        // The number in the environment belongs to the app this terminal names.
        if !here {
            asked.as_object_mut().map(|a| a.remove("id"));
        }
        match request(&file, "session.typed", asked.clone()) {
            Ok(v) => {
                if let Some(why) = v["why"].as_str() {
                    return Some(why.to_string());
                }
            }
            // A terminal outside EAK, and no EAK.
            Err(e) if e.starts_with(NOT_RUNNING) && !here => {}
            Err(e) => return Some(format!("EAK could not tell who types here ({e})")),
        }
    }
    None
}

/// Ask the person at the terminal to type `phrase`. `Ok` names them; `Err` is the exit code.
pub(crate) fn confirmed(command: &str, phrase: &str) -> Result<String, i32> {
    present(command)?;
    print!("Type '{phrase}' to go ahead: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() || line.trim() != phrase {
        eprintln!("nothing changed");
        return Err(1);
    }
    present(command)?;
    let who = std::env::var("USER").or_else(|_| std::env::var("USERNAME"));
    Ok(format!(
        "human:{}",
        who.unwrap_or_else(|_| "unknown".into())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_app_at_all_is_a_plain_terminal_and_a_silent_one_is_not() {
        let nowhere = || Some(std::env::temp_dir().join("eak-no-app-here/terminal-api.json"));
        assert_eq!(typed_by_program(None, None, None), None);
        assert_eq!(typed_by_program(None, nowhere(), None), None);
        // This terminal says it belongs to an app, and that app does not answer.
        let why = typed_by_program(nowhere(), None, Some("3")).unwrap();
        assert!(why.contains("could not tell"), "{why}");
    }
}
