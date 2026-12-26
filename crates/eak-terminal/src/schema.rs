//! Every method of the control API with its parameters: one table that `describe` prints and that
//! every call is checked against, so the documentation and the check cannot differ (ADR-0129).

use serde_json::{json, Map, Value};

pub(crate) struct Param {
    pub name: &'static str,
    /// JSON type; `strings` and `integers` are lists.
    pub ty: &'static str,
    pub required: bool,
    pub about: &'static str,
}

pub(crate) struct Method {
    pub name: &'static str,
    pub about: &'static str,
    pub params: &'static [Param],
}

const fn need(name: &'static str, ty: &'static str, about: &'static str) -> Param {
    Param {
        name,
        ty,
        required: true,
        about,
    }
}

const fn may(name: &'static str, ty: &'static str, about: &'static str) -> Param {
    Param {
        name,
        ty,
        required: false,
        about,
    }
}

const fn method(name: &'static str, about: &'static str, params: &'static [Param]) -> Method {
    Method {
        name,
        about,
        params,
    }
}

const ID: Param = need("id", "integer", "session id");
const AGENT: Param = need("name", "string", "agent name");
const CWD: Param = may(
    "cwd",
    "string",
    "working directory; default: the space's folder",
);
const NAME: Param = may(
    "name",
    "string",
    "session name; default: the program and a number",
);
const SHELL: Param = may("shell", "string", "shell path; default: the system's");
const COMMAND: Param = may(
    "command",
    "strings",
    "program and arguments to run instead of a shell",
);
const ENV: Param = may(
    "env",
    "object",
    "extra variables, {\"NAME\": \"value\"} or [[\"NAME\", \"value\"]]",
);
const RUN: Param = may(
    "run",
    "string",
    "command typed once the shell shows its prompt",
);
const COLS: Param = may("cols", "integer", "columns; default 80");
const ROWS: Param = may("rows", "integer", "rows; default 24");
const WAIT_READY: Param = may(
    "wait_ready_ms",
    "integer",
    "return only when the shell shows its prompt; if it does not in this time, close the session and fail",
);
const DRY_RUN: Param = may(
    "dry_run",
    "boolean",
    "check the parameters and create nothing",
);

pub(crate) const METHODS: &[Method] = &[
    method("methods", "the method names", &[]),
    method(
        "describe",
        "every method with its parameters; creates nothing",
        &[may("method", "string", "describe only this method")],
    ),
    method("shells.list", "installed shells, default first", &[]),
    method(
        "session.list",
        "spaces, tabs and every session with its status",
        &[],
    ),
    method(
        "space.create",
        "make a space for a folder",
        &[
            need("root", "string", "the folder"),
            may("name", "string", "default: the folder's name"),
        ],
    ),
    method(
        "space.rename",
        "rename a space",
        &[
            need("id", "integer", "space id"),
            need("name", "string", "new name"),
        ],
    ),
    method(
        "space.close",
        "close a space and end its sessions",
        &[need("id", "integer", "space id")],
    ),
    method(
        "tab.move",
        "move a tab",
        &[
            need("id", "integer", "tab id"),
            need("index", "integer", "new position in its space, from 0"),
        ],
    ),
    method(
        "tab.rename",
        "rename a tab",
        &[
            need("id", "integer", "tab id"),
            need("name", "string", "new name; empty restores the default"),
        ],
    ),
    method(
        "session.create",
        "start a shell or a program in a new tab",
        &[
            may("space", "integer", "space id; default: the open project's"),
            NAME,
            CWD,
            SHELL,
            COMMAND,
            ENV,
            RUN,
            may("split_of", "integer", "open beside this session instead"),
            may("direction", "string", "with split_of: row or column"),
            COLS,
            ROWS,
            WAIT_READY,
            DRY_RUN,
        ],
    ),
    method(
        "session.split",
        "start a session beside another one",
        &[
            ID,
            may("direction", "string", "row (default) or column"),
            NAME,
            CWD,
            SHELL,
            COMMAND,
            ENV,
            RUN,
            COLS,
            ROWS,
            WAIT_READY,
            DRY_RUN,
        ],
    ),
    method("session.get", "one session with its status", &[ID]),
    method(
        "session.send_input",
        "type text exactly; \\r is Enter; fails when a new shell does not come up",
        &[ID, need("text", "string", "the text")],
    ),
    method(
        "session.run",
        "type a command and Enter; waits for a new shell's prompt first, and fails when none comes",
        &[
            ID,
            need("command", "string", "the command"),
            may(
                "timeout_ms",
                "integer",
                "longest wait for the prompt; default 20000",
            ),
        ],
    ),
    method(
        "session.read",
        "the output as text",
        &[
            ID,
            may("lines", "integer", "only the last lines"),
            may(
                "clean",
                "boolean",
                "what the screen showed, without the frames a program drew over; also returns cursor",
            ),
            may(
                "since",
                "integer",
                "with clean: only lines new or changed after this cursor",
            ),
        ],
    ),
    method(
        "session.wait",
        "wait for the end, an idle prompt or some output",
        &[
            ID,
            need("until", "string", "exit, idle or output"),
            may("pattern", "string", "with output: the text to wait for"),
            may("since", "integer", "count output after this cursor"),
            may("timeout_ms", "integer", "default 30000, at most 600000"),
        ],
    ),
    method(
        "session.typed",
        "why the terminal of these processes does not show that a person typed, or null",
        &[
            need("pids", "integers", "processes in that terminal"),
            may("id", "integer", "the session id they were given"),
        ],
    ),
    method("session.focus", "show a session", &[ID]),
    method(
        "session.rename",
        "rename a session",
        &[ID, need("name", "string", "new name")],
    ),
    method(
        "session.restart",
        "end the program and start it again; fails with the reason when it does not start",
        &[ID],
    ),
    method("session.close", "end a session and remove it", &[ID]),
    method(
        "session.report_state",
        "an agent integration says what its agent does",
        &[
            ID,
            need("source", "string", "who reports"),
            need("state", "string", "idle, working or blocked"),
            may("message", "string", "shown with the state"),
            may("agent", "string", "the agent's program name"),
        ],
    ),
    method(
        "session.release",
        "withdraw the report of a source",
        &[ID, need("source", "string", "who reported")],
    ),
    method(
        "agent.tools",
        "the coding agents EAK can start, with their models and whether they report their state",
        &[],
    ),
    method(
        "agent.launch",
        "start a coding agent under one name; returns when it runs, or fails and leaves nothing behind",
        &[
            AGENT,
            need("tool", "string", "an id from agent.tools"),
            may("model", "string", "model name the tool accepts"),
            may("brief", "string", "its first message"),
            may("scope", "string", "what it is for, comma separated"),
            may("project_dir", "string", "default: the open project"),
            may("cwd", "string", "default: the project folder"),
            may(
                "apply",
                "boolean",
                "true: its edits change the project at once; default: they are proposals",
            ),
            may("timeout_ms", "integer", "default 60000, at most 300000"),
            may("dry_run", "boolean", "show what would start; create nothing"),
        ],
    ),
    method(
        "agent.list",
        "every agent with its state, where the state comes from, last message and last EAK call",
        &[may("name", "string", "only this agent")],
    ),
    method(
        "agent.send",
        "send a message and submit it; one that works gets it when its turn ends",
        &[
            AGENT,
            need("text", "string", "the message"),
            may(
                "now",
                "boolean",
                "type it at once, whatever the agent does (this answers an open question)",
            ),
        ],
    ),
    method(
        "agent.read",
        "what the agent's screen showed, as clean text",
        &[
            AGENT,
            may("since", "integer", "the cursor of the last read"),
            may("lines", "integer", "only the last lines"),
        ],
    ),
    method(
        "agent.wait",
        "wait for an agent; returns early when it needs a person",
        &[
            AGENT,
            may(
                "until",
                "string",
                "idle (default: its turn is over), done (it ended) or needs_input",
            ),
            may("timeout_ms", "integer", "default 60000, at most 600000"),
        ],
    ),
    method("agent.stop", "end an agent and close its tab", &[AGENT]),
    method(
        "agent.hook",
        "for the hooks EAK gives a launched tool: one event of that tool",
        &[
            ID,
            need("event", "string", "the tool's event name"),
            may("kind", "string", "the event's own type"),
            may("message", "string", "the event's text"),
        ],
    ),
];

fn view(m: &Method) -> Value {
    let mut props = Map::new();
    for p in m.params {
        let mut schema = match p.ty {
            "strings" => json!({"type": "array", "items": {"type": "string"}}),
            "integers" => json!({"type": "array", "items": {"type": "integer"}}),
            ty => json!({ "type": ty }),
        };
        schema["description"] = json!(p.about);
        props.insert(p.name.into(), schema);
    }
    let required: Vec<&str> = m
        .params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    json!({"method": m.name, "about": m.about, "params": {
        "type": "object", "properties": props, "required": required, "additionalProperties": false,
    }})
}

fn find(name: &str) -> Result<&'static Method, String> {
    METHODS.iter().find(|m| m.name == name).ok_or_else(|| {
        let names: Vec<&str> = METHODS.iter().map(|m| m.name).collect();
        format!(
            "unknown method `{name}`; valid methods: {}. `describe` gives their parameters",
            names.join(", ")
        )
    })
}

pub(crate) fn describe(one: Option<&str>) -> Result<Value, String> {
    match one {
        Some(name) => find(name).map(view),
        None => Ok(json!({"methods": METHODS.iter().map(view).collect::<Vec<_>>()})),
    }
}

/// Refuse an unknown method, an unknown parameter and a missing one, naming what is valid. A
/// parameter sent as null counts as left out.
pub(crate) fn check(name: &str, params: &Value) -> Result<(), String> {
    let m = find(name)?;
    let none = Map::new();
    let sent = match params {
        Value::Null => &none,
        Value::Object(o) => o,
        _ => return Err(format!("{name}: `params` must be an object")),
    };
    let valid = || match m.params.is_empty() {
        true => format!("{name} takes no parameters"),
        false => {
            let list: Vec<String> = m
                .params
                .iter()
                .map(|p| format!("{}{}", p.name, if p.required { "" } else { "?" }))
                .collect();
            format!("valid parameters of {name}: {}", list.join(", "))
        }
    };
    let known = |k: &String| m.params.iter().any(|p| p.name == k);
    if let Some(k) = sent.keys().find(|k| !known(k)) {
        return Err(format!("unknown parameter `{k}`; {}", valid()));
    }
    let given = |p: &Param| sent.get(p.name).is_some_and(|v| !v.is_null());
    if let Some(p) = m.params.iter().find(|p| p.required && !given(p)) {
        let (key, about) = (p.name, p.about);
        return Err(format!("missing parameter `{key}` ({about}); {}", valid()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_call_is_refused_with_the_valid_names() {
        let e = check("session.create", &json!({"title": "x"})).unwrap_err();
        assert!(e.contains("unknown parameter `title`"), "{e}");
        assert!(e.contains("name?") && e.contains("wait_ready_ms?"), "{e}");
        let e = check("session.run", &json!({"id": 1, "command": null})).unwrap_err();
        assert!(e.contains("missing parameter `command`"), "{e}");
        let e = check("session.start", &json!({})).unwrap_err();
        assert!(e.contains("session.create"), "{e}");
        assert!(check("session.list", &json!([])).is_err());
        assert!(check("session.list", &Value::Null).is_ok());
        // An optional parameter may be null.
        check("session.read", &json!({"id": 1, "lines": null})).unwrap();
    }

    #[test]
    fn describe_lists_every_method_with_its_schema() {
        let all = describe(None).unwrap();
        let methods = all["methods"].as_array().unwrap();
        assert_eq!(methods.len(), METHODS.len());
        for m in methods {
            assert_eq!(m["params"]["additionalProperties"], false, "{m}");
        }
        let one = describe(Some("session.run")).unwrap();
        assert_eq!(one["params"]["required"], json!(["id", "command"]));
        assert!(describe(Some("nope")).is_err());
    }
}
