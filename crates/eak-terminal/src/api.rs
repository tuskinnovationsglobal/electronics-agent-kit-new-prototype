//! Local control API: newline-delimited JSON over TCP on `127.0.0.1`, authenticated by a
//! random token kept in a user-only file. The protocol is documented in
//! `docs/terminal-api.md`; the `eak-term` binary is a thin client over [`request`].
//!
//! Every call is checked against the table in `schema` first (ADR-0129): an unknown method, an
//! unknown parameter or a missing one is refused with the valid names, and `describe` prints the
//! table.
//!
//! Request:  `{"token": "...", "method": "session.run", "params": {"id": 1, "command": "ls"}}`
//! Response: `{"ok": true, "result": ...}` or `{"ok": false, "error": "..."}`

use crate::{
    schema, AgentRequest, CreateOptions, Direction, Manager, Report, ReportedState, SessionId,
    WaitFor, LAUNCH_WAIT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Protocol version written to the API file.
pub const PROTOCOL: u32 = 1;
/// Largest accepted request line.
const MAX_LINE: u64 = 1024 * 1024;
/// Longest `session.wait` a client may ask for.
const MAX_WAIT_MS: u64 = 10 * 60 * 1000;
/// Longest launch a client may ask for.
const MAX_LAUNCH_MS: u64 = 5 * 60 * 1000;
/// How long `session.run` waits for a new shell's prompt by default, and `session.send_input` for
/// its first output.
const RUN_WAIT_MS: u64 = 20_000;
/// How long the client waits for a reply, on top of the waiting it asked for.
const REPLY_WAIT: Duration = Duration::from_secs(90);

/// Contents of the API file: where to connect and the token to send.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiInfo {
    pub protocol: u32,
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// Default API file location, matching the desktop app's data directory
/// (`dev.eak.desktop`).
pub fn default_api_file() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.map(|b| b.join("dev.eak.desktop").join("terminal-api.json"))
}

fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Constant-time comparison so response timing does not leak the token.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    // On Windows the file lives in the user's own profile directory, whose ACL already
    // excludes other users.
    let mut f = opts.open(path)?;
    f.write_all(bytes)
}

/// Start the API server on an ephemeral loopback port and write `api_file`.
pub fn serve(manager: Arc<Manager>, api_file: &Path) -> std::io::Result<ApiInfo> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let info = ApiInfo {
        protocol: PROTOCOL,
        port: listener.local_addr()?.port(),
        token: new_token(),
        pid: std::process::id(),
    };
    write_private(api_file, &serde_json::to_vec_pretty(&info)?)?;
    let token = info.token.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let m = Arc::clone(&manager);
            let t = token.clone();
            std::thread::spawn(move || {
                let _ = handle(stream, &m, &t);
            });
        }
    });
    Ok(info)
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    token: String,
    method: String,
    #[serde(default)]
    params: Value,
}

fn handle(stream: TcpStream, m: &Arc<Manager>, token: &str) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let n = (&mut reader).take(MAX_LINE).read_line(&mut line)?;
        if n == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            continue;
        }
        let too_long = n as u64 >= MAX_LINE && !line.ends_with('\n');
        let reply = if too_long {
            json!({"ok": false, "error": "request too large"})
        } else {
            match serde_json::from_str::<Request>(&line) {
                Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
                Ok(r) if !same(&r.token, token) => {
                    json!({"ok": false, "error": "unauthorized: wrong or missing token"})
                }
                Ok(r) => match dispatch(m, &r.method, r.params) {
                    Ok(v) => json!({"ok": true, "result": v}),
                    Err(e) => json!({"ok": false, "error": e}),
                },
            }
        };
        let mut bytes = serde_json::to_vec(&reply)?;
        bytes.push(b'\n');
        out.write_all(&bytes)?;
        if too_long {
            return Ok(());
        }
    }
}

fn arg<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<T, String> {
    let v = params.get(key).cloned().unwrap_or(Value::Null);
    serde_json::from_value(v).map_err(|e| format!("parameter `{key}`: {e}"))
}

fn opt<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<Option<T>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| format!("parameter `{key}`: {e}")),
    }
}

fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

/// `session.create` and `session.split`: check, then create the session or nothing.
fn create(m: &Arc<Manager>, params: &Value, opts: CreateOptions) -> Result<Value, String> {
    if opt::<bool>(params, "dry_run")? == Some(true) {
        let command = opts.command.as_deref().and_then(<[String]>::first).cloned();
        let shell = opts.shell.clone().unwrap_or_else(crate::default_shell);
        let program = command.unwrap_or(shell);
        let found = crate::find_on_path(&program).map(|p| p.display().to_string());
        let names: Vec<&String> = opts.env.iter().map(|(k, _)| k).collect();
        return Ok(json!({
            "dry_run": true, "program": program, "found_at": found, "name": opts.name,
            "cwd": opts.cwd, "env": names,
        }));
    }
    let ready = opt::<u64>(params, "wait_ready_ms")?;
    let ready = ready.map(|ms| Duration::from_millis(ms.min(MAX_WAIT_MS)));
    let info = m.create_checked(opts, ready)?;
    m.mark_program(info.id);
    to_value(info)
}

fn launch(m: &Arc<Manager>, params: &Value) -> Result<Value, String> {
    let project_dir = match opt::<PathBuf>(params, "project_dir")? {
        Some(d) => d,
        None => m
            .context_dir()
            .ok_or("no project is open in EAK: give project_dir")?,
    };
    let request = AgentRequest {
        name: arg(params, "name")?,
        tool: arg(params, "tool")?,
        model: opt(params, "model")?,
        brief: opt(params, "brief")?,
        scope: opt(params, "scope")?,
        cwd: opt(params, "cwd")?.unwrap_or_else(|| project_dir.clone()),
        project_dir,
        apply: opt(params, "apply")?.unwrap_or(false),
    };
    let ms = opt::<u64>(params, "timeout_ms")?;
    let timeout = ms.map_or(LAUNCH_WAIT, |ms| {
        Duration::from_millis(ms.min(MAX_LAUNCH_MS))
    });
    let dry_run = opt(params, "dry_run")?.unwrap_or(false);
    m.launch_agent(&request, timeout, dry_run)
}

/// Execute one API method against the manager.
pub fn dispatch(m: &Arc<Manager>, method: &str, params: Value) -> Result<Value, String> {
    schema::check(method, &params)?;
    let id = || arg::<SessionId>(&params, "id");
    let name = || arg::<String>(&params, "name");
    let create_opts = || match &params {
        Value::Null => Ok(CreateOptions::default()),
        given => serde_json::from_value::<CreateOptions>(given.clone())
            .map_err(|e| format!("{method}: {e}; `describe` gives the parameters")),
    };
    match method {
        "methods" => to_value(schema::METHODS.iter().map(|m| m.name).collect::<Vec<_>>()),
        "describe" => {
            let mut v = schema::describe(opt::<String>(&params, "method")?.as_deref())?;
            v["protocol"] = json!(PROTOCOL);
            Ok(v)
        }
        "shells.list" => to_value(crate::available_shells()),
        "session.list" => to_value(m.overview()),
        "space.create" => {
            let root: PathBuf = arg(&params, "root")?;
            let name: Option<String> = opt(&params, "name")?;
            to_value(m.create_space(name.as_deref().unwrap_or(""), root)?)
        }
        "space.rename" => {
            let name: String = arg(&params, "name")?;
            m.rename_space(id()?, &name).map(|_| Value::Null)
        }
        "space.close" => m.close_space(id()?).map(|_| Value::Null),
        "tab.rename" => {
            let name: String = arg(&params, "name")?;
            m.rename_tab(id()?, &name).map(|_| Value::Null)
        }
        "tab.move" => {
            let index: usize = arg(&params, "index")?;
            m.move_tab(id()?, index).map(|_| Value::Null)
        }
        "session.create" => create(m, &params, create_opts()?),
        "session.split" => {
            let mut opts = create_opts()?;
            opts.split_of = Some(id()?);
            opts.direction = Some(opt::<Direction>(&params, "direction")?.unwrap_or_default());
            create(m, &params, opts)
        }
        "session.get" => to_value(m.info(id()?)?),
        "session.send_input" => {
            let text: String = arg(&params, "text")?;
            let id = id()?;
            m.wait_up(id, Duration::from_millis(RUN_WAIT_MS))
                .map_err(|e| format!("the text was not typed: {e}. Restart the session"))?;
            m.mark_program(id);
            m.write(id, text.as_bytes()).map(|_| Value::Null)
        }
        "session.typed" => {
            let pids: Vec<u32> = arg(&params, "pids")?;
            Ok(json!({ "why": m.typed_by_program(&pids, opt(&params, "id")?) }))
        }
        "session.run" => {
            let command: String = arg(&params, "command")?;
            let ms = opt::<u64>(&params, "timeout_ms")?.unwrap_or(RUN_WAIT_MS);
            let id = id()?;
            m.wait_ready(id, Duration::from_millis(ms.min(MAX_WAIT_MS)))
                .map_err(|e| {
                    format!("the command was not typed: {e}. Read the session, or restart it")
                })?;
            m.mark_program(id);
            let since = m.run(id, &command)?;
            Ok(json!({ "since": since }))
        }
        "session.read" => {
            let lines: Option<usize> = opt(&params, "lines")?;
            let since: Option<u64> = opt(&params, "since")?;
            if opt::<bool>(&params, "clean")? != Some(true) {
                if since.is_some() {
                    return Err("session.read: `since` needs `clean`: true".into());
                }
                return Ok(json!({ "text": m.read(id()?, lines)? }));
            }
            let (text, cursor, missing) = m.read_clean(id()?, since, lines)?;
            Ok(json!({ "text": text, "cursor": cursor, "earlier_output_missing": missing }))
        }
        "session.focus" => m.focus(id()?).map(|_| Value::Null),
        "session.rename" => {
            let name: String = arg(&params, "name")?;
            m.rename(id()?, &name).map(|_| Value::Null)
        }
        "session.restart" => {
            let info = m.restart(id()?)?;
            match info.pid {
                Some(_) => to_value(info),
                None => Err(format!("not restarted: {}", info.status.detail)),
            }
        }
        "session.close" => m.close(id()?).map(|_| Value::Null),
        "session.wait" => {
            let what: WaitFor =
                serde_json::from_value(params.clone()).map_err(|e| format!("wait: {e}"))?;
            let ms = opt::<u64>(&params, "timeout_ms")?
                .unwrap_or(30_000)
                .min(MAX_WAIT_MS);
            let since: Option<u64> = opt(&params, "since")?;
            let (status, met) = m.wait(id()?, &what, since, Duration::from_millis(ms))?;
            Ok(json!({ "met": met, "status": status }))
        }
        "session.report_state" => {
            let report = Report {
                source: arg(&params, "source")?,
                state: arg::<ReportedState>(&params, "state")?,
                message: opt(&params, "message")?,
                agent: opt(&params, "agent")?,
            };
            if report.source.trim().is_empty() {
                return Err("parameter `source` must not be empty".into());
            }
            m.report(id()?, report).map(|_| Value::Null)
        }
        "session.release" => {
            let source: String = arg(&params, "source")?;
            m.release(id()?, &source).map(|_| Value::Null)
        }
        "agent.tools" => Ok(json!({ "tools": m.agent_tools()? })),
        "agent.launch" => launch(m, &params),
        "agent.list" => {
            let only: Option<String> = opt(&params, "name")?;
            Ok(json!({ "agents": m.agents(only.as_deref())? }))
        }
        "agent.send" => {
            let text: String = arg(&params, "text")?;
            let now = opt(&params, "now")?.unwrap_or(false);
            m.send_agent(&name()?, &text, now)
        }
        "agent.read" => m.read_agent(&name()?, opt(&params, "since")?, opt(&params, "lines")?),
        "agent.wait" => {
            let until = opt::<String>(&params, "until")?.unwrap_or_else(|| "idle".into());
            let ms = opt::<u64>(&params, "timeout_ms")?.unwrap_or(60_000);
            m.wait_agent(&name()?, &until, Duration::from_millis(ms.min(MAX_WAIT_MS)))
        }
        "agent.stop" => to_value(m.stop_agent(&name()?)?),
        "agent.hook" => {
            let event: String = arg(&params, "event")?;
            let kind: Option<String> = opt(&params, "kind")?;
            let message: Option<String> = opt(&params, "message")?;
            let known = m.agent_event(
                id()?,
                &event,
                kind.as_deref().unwrap_or(""),
                message.as_deref(),
            );
            Ok(json!({ "known": known }))
        }
        // `schema::check` let it through, so this is a gap between the table and this match.
        other => Err(format!("method `{other}` is not implemented")),
    }
}

/// How a client error begins when there is no app to talk to.
pub const NOT_RUNNING: &str = "the EAK desktop app is not running";

/// Client: send one request using the API file and return its result.
pub fn request(api_file: &Path, method: &str, params: Value) -> Result<Value, String> {
    let text = std::fs::read_to_string(api_file)
        .map_err(|e| format!("{NOT_RUNNING}: cannot read {}: {e}", api_file.display()))?;
    let info: ApiInfo = serde_json::from_str(&text).map_err(|e| format!("bad API file: {e}"))?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, info.port));
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|e| format!("{NOT_RUNNING}: nothing answers on port {}: {e}", info.port))?;
    let asked = ["timeout_ms", "wait_ready_ms"].map(|k| params[k].as_u64().unwrap_or(0));
    let wait = REPLY_WAIT + Duration::from_millis(asked[0].max(asked[1]).min(MAX_WAIT_MS));
    stream
        .set_read_timeout(Some(wait))
        .map_err(|e| e.to_string())?;
    let mut w = stream.try_clone().map_err(|e| e.to_string())?;
    let req = json!({"token": info.token, "method": method, "params": params});
    let mut bytes = serde_json::to_vec(&req).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    w.write_all(&bytes).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| {
        format!(
            "EAK gave no answer to {method} within {} s: {e}",
            wait.as_secs()
        )
    })?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| format!("bad reply: {e}"))?;
    if reply["ok"] == Value::Bool(true) {
        Ok(reply["result"].clone())
    } else {
        Err(reply["error"]
            .as_str()
            .unwrap_or("request failed")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table and the dispatcher name the same methods.
    #[test]
    fn every_described_method_is_implemented() {
        let m = Manager::new(Arc::new(|_| {}));
        for method in schema::METHODS {
            // A value of the right type for every required parameter; no such session or agent.
            let mut params = json!({});
            for p in method.params.iter().filter(|p| p.required) {
                params[p.name] = match p.ty {
                    "integer" => json!(999_999),
                    "integers" => json!([999_999]),
                    _ => json!("x"),
                };
            }
            if method.name == "session.create" {
                params["dry_run"] = json!(true);
            }
            if let Err(e) = dispatch(&m, method.name, params) {
                assert!(!e.contains("not implemented"), "{}: {e}", method.name);
            }
        }
        assert!(m.overview().sessions.is_empty(), "nothing was created");
    }

    #[test]
    fn a_missing_app_is_named_as_the_reason() {
        let nowhere = std::env::temp_dir().join("eak-no-such-folder/terminal-api.json");
        let e = request(&nowhere, "session.list", json!({})).unwrap_err();
        assert!(e.starts_with(NOT_RUNNING), "{e}");
    }

    #[test]
    fn token_comparison_needs_exact_match() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
        assert!(!same("", "abc"));
    }

    #[test]
    fn tokens_are_long_and_unique() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
