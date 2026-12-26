//! Approval requests of agents, the person's side (ADR-0131): the deletions agents ask for in any
//! open project, and the decision of the person at the window. These two commands are the only way
//! to approve one; the harness endpoint agents use has none.

use crate::Session;
use eak_harness::approval_request;
use eak_runtime::Actor;
use serde_json::{json, Value};

/// Every request of the open projects, oldest first, with the project it belongs to.
pub fn approval_requests(s: &Session) -> Result<Vec<Value>, String> {
    let guard = s.engine()?;
    let mut out = vec![];
    for e in &guard.engines {
        let Some(dir) = e.dir() else { continue };
        let p = e.project();
        for r in approval_request::list(dir, p) {
            let mut v = approval_request::view(&r);
            v["project_id"] = json!(p.id);
            v["project_name"] = json!(p.name);
            out.push(v);
        }
    }
    Ok(out)
}

/// Approve or deny one request, as the person at the window.
pub fn approval_decide(
    s: &Session,
    project_id: &str,
    id: &str,
    approve: bool,
    note: &str,
) -> Result<Value, String> {
    let guard = s.engine()?;
    let engine = guard
        .engines
        .iter()
        .find(|e| e.project().id == project_id)
        .ok_or("the project of this request is not open")?;
    approval_request::decide(engine, id, approve, note, &Actor::human())
}

pub mod cmd {
    use crate::cmd::blocking;
    use crate::resources::Priority;
    use serde_json::Value;
    use tauri::AppHandle;

    #[tauri::command(rename_all = "snake_case")]
    pub async fn approval_requests(app: AppHandle) -> Result<Vec<Value>, String> {
        blocking(app, Priority::P0, super::approval_requests).await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn approval_decide(
        app: AppHandle,
        project_id: String,
        id: String,
        approve: bool,
        note: String,
    ) -> Result<Value, String> {
        blocking(app, Priority::P1, move |s| {
            super::approval_decide(s, &project_id, &id, approve, &note)
        })
        .await
    }
}
