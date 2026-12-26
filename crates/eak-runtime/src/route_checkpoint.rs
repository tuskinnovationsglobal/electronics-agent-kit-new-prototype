//! What a long `AutoRoute` has finished, kept in the project folder while it runs (ADR-0126).
//! The project itself is written only when the command ends. If the process is killed before that,
//! the next `AutoRoute` on the same board takes the finished nets over instead of routing them
//! again: each is checked against every rule first, and the answer names them (`resumed`).

use crate::command::Command;
use crate::store;
use eak_core::Project;
use eak_engineering::router::{self, Checkpoint, Hooks};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;

pub const FILE: &str = "route-checkpoint.json";

#[derive(Serialize, Deserialize)]
struct Saved {
    /// `board_key` of the board the nets were routed on.
    board: String,
    done: Checkpoint,
}

/// The board without its tracks and vias: what a finished net was routed around may have more
/// copper by now, but the parts, layers and rules must be the same.
fn board_key(p: &Project) -> String {
    let mut pcb = p.pcb.clone();
    pcb.tracks.clear();
    pcb.vias.clear();
    let mut hash = DefaultHasher::new();
    for part in [
        serde_json::to_string(&pcb),
        serde_json::to_string(&p.constraints),
        serde_json::to_string(&p.library),
        serde_json::to_string(&p.manufacturing),
    ] {
        part.unwrap_or_default().hash(&mut hash);
    }
    format!("{:016x}", hash.finish())
}

fn routes(c: &Command) -> bool {
    match c {
        Command::AutoRoute { options, .. } => !options.dry_run,
        Command::Batch { commands, .. } => commands.iter().any(routes),
        _ => false,
    }
}

/// Run `apply`, which executes `command` on a copy of `p`; a routing run keeps its checkpoint in
/// `dir` meanwhile. Whatever the outcome, no checkpoint is left once the run has ended.
pub(crate) fn guarded<T>(
    dir: Option<&Path>,
    p: &Project,
    command: &Command,
    apply: impl FnOnce() -> T,
) -> T {
    let Some(dir) = dir.filter(|_| routes(command)) else {
        return apply();
    };
    let path = dir.join(FILE);
    let board = board_key(p);
    let saved = std::fs::read_to_string(&path).ok();
    let saved: Option<Saved> = saved.and_then(|s| serde_json::from_str(&s).ok());
    let seed = saved.filter(|s| s.board == board).map(|s| Arc::new(s.done));
    let to = path.clone();
    let save = move |done: &Checkpoint| {
        let saved = Saved {
            board: board.clone(),
            done: done.clone(),
        };
        // A checkpoint that cannot be written costs the resume, not the run.
        if let Ok(text) = serde_json::to_vec(&saved) {
            let _ = store::atomic_write(&to, &text);
        }
    };
    let hooks = Hooks {
        save: Some(Arc::new(save)),
        seed,
        ..router::hooks()
    };
    let out = router::with_hooks(hooks, apply);
    let _ = std::fs::remove_file(&path);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkpoint_outlives_only_a_killed_run_on_the_same_board() {
        let dir = std::env::temp_dir().join(format!("eak-route-{}", crate::store::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = Project::new("t");
        let route: Command = serde_json::from_str(r#"{"type":"AutoRoute"}"#).unwrap();
        let done = Checkpoint {
            nets: vec!["A".into()],
            ..Default::default()
        };
        let path = dir.join(FILE);
        let left = guarded(Some(&dir), &p, &route, || {
            let hooks = router::hooks();
            assert!(hooks.seed.is_none());
            hooks.save.unwrap()(&done);
            std::fs::read(&path).unwrap()
        });
        assert!(!path.exists(), "a run that ends leaves nothing");
        // As if the process had been killed.
        std::fs::write(&path, &left).unwrap();
        let seed = || router::hooks().seed.map(|s| s.nets.clone());
        assert_eq!(
            guarded(Some(&dir), &p, &route, seed),
            Some(done.nets.clone())
        );
        std::fs::write(&path, &left).unwrap();
        p.constraints.min_clearance += 1;
        assert_eq!(guarded(Some(&dir), &p, &route, seed), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
