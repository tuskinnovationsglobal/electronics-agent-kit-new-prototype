//! The `eak` command line. Every subcommand is a harness tool call; `--json` prints the single
//! JSON envelope, otherwise a one-line summary followed by the pretty-printed envelope.
//!
//! Exit codes: 0 ok, 1 tool error, 2 usage, 3 validation found errors, 4 stale revision,
//! 5 `agent wait` ended without what it waited for.

use crate::context::CallContext;
use crate::listing::Listing;
use crate::route;
use serde_json::{json, Value};
use std::path::PathBuf;

pub const USAGE: &str = "eak — EAK engineering harness CLI

USAGE: eak [OPTIONS] <COMMAND> [ARGS]

OPTIONS (default from the EAK terminal session environment):
  --project <DIR>       project folder            [$EAK_PROJECT_DIR]
  --project-id <ID>     refuse any other project  [$EAK_PROJECT_ID]
  --session <ID>        session id for the journal [$EAK_SESSION_ID]
  --agent <NAME>        agent name for the journal [$EAK_AGENT_NAME]
  --propose             design tools build a proposal the user applies in EAK; the
                        project does not change   [$EAK_HARNESS_APPLY_MODE=propose]
  --json                print one JSON object
  --all-tools           with mcp: list every tool, not only the core set
                                                 [$EAK_MCP_TOOLS=full]
  -V, --version         print version, commit and build date (also: eak version)

COMMANDS:
  tools [NAME]                  every tool on one line, or the full schema of one
  guide                         print the agent guide
  playbook                      print the engineering playbook and its decision tree
  stage                         the design stage, what holds each gate, what to do next
  gate waive <FP> <REASON>      go ahead in spite of the PCB gate; with a finding id or
                                part:REF, let the router pass a placement finding
                                (a person, in an interactive terminal only)
  allow-destructive [MINUTES]   let agents delete what they did not draw, for 30 minutes
                                (a person, in an interactive terminal only)
  approvals [list]              deletions agents ask a person for; approve them in the EAK app
  approvals deny <ID> [NOTE]    refuse one (interactive terminal)
  converter-output <REF> <NET>  declare the output net of a converter that ERC-031 does not
                                recognise, none to forget it (a person, in an interactive
                                terminal only)
  recover                       release the lock of an EAK process that is gone and say
                                what became of its last edit
  new <DIR> <NAME>              create a project
  info                          project id, revision, counts
  requirements                  requirement record, completeness, blocked operations,
                                conflicts and the domain classification
  requirement set <REV> <JSON|-> record a field (SetRequirementField arguments: path,
                                status, value, source, owner, ...); a different value
                                is recorded beside the old one as a conflict
  requirement classify <REV>    run the domain classifier (ClassifyDomain)
  call <TOOL> [ARGS_JSON|FILE|-] invoke any tool with a JSON object of arguments (or a file
                                holding it; the word call may be left out)
  exec <REV> <COMMAND_JSON|FILE|-> execute one typed command ({\"type\":\"PlaceSymbol\",...}) at revision REV
  check <erc|drc|mech|dfm|all>  run verification; findings + evidence
  render [SHEET]                draw a sheet (id, name or number; default all) to SVG and
                                PDF files; prints paths, sizes and bounding boxes
  render-board [VIEW]           draw the board to SVG and PNG files (top, bottom, all, layers,
                                layer:F.Cu, ...; default top, bottom and all)
  readability [SHEET]           schematic readability report (SCH-001..021, neat, score)
  parts [WORDS...]              search library parts (words, all must match); when none does, the
                                KiCad library installed on this machine is searched too
  part <ID>                     one part: pins, pads, ratings, verification status
  import-kicad <REV> <LIB:NAME> add a part of the installed KiCad library, unverified
  import-kicad <REV> <SYM> <MOD> <LICENCE> <SOURCE> [ARGS_JSON|-]
                                add a part from a .kicad_sym and a .kicad_mod file to the
                                project library, unverified; ARGS_JSON holds the other
                                import_kicad_part arguments (symbol_name, pin_map, ...)
  history [SINCE_REV]           journal, tool calls, evidence
  job [ID]                      the jobs of the project, or the state and answer of one
                                (a long tool called with wait_s returns the ID)
  export [REV]                  compile the manufacturing package
  export-kicad                  write a KiCad copy (board, schematic, rules) under output/, and
                                list what they leave out
  export-dsn [FILE]             export Specctra .dsn for external autorouters
  import-ses <REV> <FILE>       import Specctra .ses routes at revision REV
  agent tools                   coding agents this computer can start (needs the EAK app open;
                                so do the other agent commands)
  agent launch --name <N> --tool <T> [--model M] [--brief FILE|-] [--scope S] [--cwd DIR]
               [--timeout SECONDS] [--apply] [--dry-run]
                                start one in the app's terminal; returns when it runs, or fails
                                and leaves nothing. --dry-run creates nothing
  agent list [NAME]             state, last message and last EAK call of every agent
  agent send <NAME> <TEXT> [--now]
                                send a message and submit it (delivered or queued)
  agent read <NAME> [--since CURSOR] [--lines N]
                                its screen as clean text; the cursor goes to stderr
  agent wait <NAME> [--until idle|done|needs_input] [--timeout SECONDS]
                                wait instead of polling; exit code 5 when it did not come
  agent stop <NAME>             end it and close its tab
  design schema                 requirement spec schema, metrics, evidence labels
  design spec [FILE|JSON|-]     set the spec (no argument: show it)
  design plan <FILE|JSON|->     record a plan of typed commands (nothing runs)
  design apply <PLAN_ID> <REV>  execute a plan as one batch at revision REV
  design validate               checks + spec evaluation (findings, labels)
  design claim <FILE|JSON|->    record a claim and its basis
  design log                    iteration record
  design report                 evidence report with labels and approval state
  design approve <REV> <FP>     human approval of a report (interactive terminal only)
  proposals                     proposals of the project (status, base revision, steps)
  rework inspect [PROJECT_ID]   read-only inspection of an existing project
  rework baseline <PROJECT_ID> immutable baseline; opens a rework session
  rework audit                  classify issues (category, severity, affected objects)
  rework protect <FILE|JSON|-> {\"ids\":[..],\"reason\":\"..\"}: protect objects
  rework plan <FILE|JSON|->     repair plan of typed commands (nothing runs)
  rework apply <PLAN_ID> <REV>  execute a human-approved plan with readback
  rework report                 baseline diff, integrity, issues, labelled readiness
  rework approve <PLAN_ID> <FP> human approval of a plan (interactive terminal only)
  mcp                           serve MCP over stdio";

fn read_stdin() -> Result<Value, String> {
    let mut t = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut t).map_err(|e| e.to_string())?;
    parse(&t)
}

/// Shells change quotes, so a JSON error also names the two ways round them.
fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
        format!("invalid JSON: {e}. If the shell changed the quotes, write the JSON to a file and pass its path, or pipe it in and pass -")
    })
}

/// A path as the running app must see it: its working directory is not the caller's.
fn absolute(path: &str) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path))
}

/// A JSON argument: inline JSON, `-` for stdin, or a path to a JSON file.
fn read_json_or_file(s: &str) -> Result<Value, String> {
    if s == "-" {
        return read_stdin();
    }
    if s.trim_start().starts_with(['{', '[', '"']) {
        return parse(s);
    }
    let text = std::fs::read_to_string(s)
        .map_err(|e| format!("{s}: neither JSON nor a file that can be read ({e})"))?;
    parse(&text).map_err(|e| format!("{s}: {e}"))
}

/// The first words of the usage text: every command `eak` knows.
fn commands() -> impl Iterator<Item = &'static str> {
    let list = USAGE.split("COMMANDS:\n").nth(1).unwrap_or("");
    list.lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
}

fn sheet_args(sheet: Option<String>) -> Value {
    sheet.map_or(json!({}), |s| json!({"sheet": s}))
}

/// Print one line to stdout. A closed reader (`eak guide | head`) is not an error: `println!`
/// panics on `BrokenPipe`, so write explicitly and stop quietly; the exit code is unchanged.
fn out(s: &str) {
    let _ = write_line(&mut std::io::stdout().lock(), s);
}

fn write_line(w: &mut impl std::io::Write, s: &str) -> std::io::Result<()> {
    match writeln!(w, "{s}").and_then(|()| w.flush()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    }
}

/// Say on stderr that a long call is alive: a caller that sees nothing for minutes stops it.
fn with_progress<T>(tool: &str, work: impl FnOnce() -> T) -> T {
    const EVERY: std::time::Duration = std::time::Duration::from_secs(15);
    let (done, wait) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        s.spawn(move || {
            let start = std::time::Instant::now();
            let quiet = std::sync::mpsc::RecvTimeoutError::Timeout;
            while wait.recv_timeout(EVERY) == Err(quiet) {
                eprintln!(
                    "eak: {tool} is still working ({} s); its result is saved when it ends, do not stop it",
                    start.elapsed().as_secs()
                );
            }
        });
        let result = work();
        drop(done);
        result
    })
}

fn print_version() {
    out(&format!("eak {}", eak_core::version::build_version()));
}

fn exit_code(v: &Value) -> i32 {
    if v["tool"] == json!(crate::agents::WAIT) && v.pointer("/result/met") == Some(&json!(false)) {
        return 5;
    }
    if v["ok"] != json!(true) {
        let code = v.pointer("/error/code").and_then(Value::as_str);
        return if matches!(code, Some("stale_revision" | "conflict")) {
            4
        } else {
            1
        };
    }
    if v.pointer("/result/partial") == Some(&json!(true)) {
        return 5;
    }
    let gated = v["category"] == json!("validation")
        || v["tool"] == json!("design_validate")
        || v["tool"] == json!("design_report");
    if gated
        && v.pointer("/result/errors")
            .or_else(|| v.pointer("/result/body/errors"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0
    {
        return 3;
    }
    0
}

/// Run the CLI; returns the process exit code.
pub fn main_with(args: Vec<String>) -> i32 {
    let mut ctx = CallContext::from_env();
    let mut json_out = false;
    let mut all_tools = false;
    let mut rest = vec![];
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        let r: Result<(), String> = match a.as_str() {
            "--json" => {
                json_out = true;
                Ok(())
            }
            "--all-tools" => {
                all_tools = true;
                Ok(())
            }
            "--project" => val("--project").map(|v| {
                if ctx.project.dir.as_deref() != Some(std::path::Path::new(&v)) {
                    ctx.project.id = None;
                }
                ctx.project.dir = Some(PathBuf::from(v))
            }),
            "--project-id" => val("--project-id").map(|v| ctx.project.id = Some(v)),
            "--session" => val("--session").map(|v| ctx.session_id = v),
            "--agent" => val("--agent").map(|v| ctx.agent = v),
            "--allow-destructive" => Err(
                "--allow-destructive is gone: a person runs `eak allow-destructive` in a terminal"
                    .into(),
            ),
            "--propose" => {
                ctx.apply_mode = crate::proposal::ApplyMode::Propose;
                Ok(())
            }
            "-h" | "--help" => {
                out(USAGE);
                return 0;
            }
            "-V" | "--version" => {
                print_version();
                return 0;
            }
            _ => {
                rest.push(a);
                Ok(())
            }
        };
        if let Err(e) = r {
            eprintln!("eak: {e}\n\n{USAGE}");
            return 2;
        }
    }
    // The whole usage text would bury the one line that says what was wrong.
    let usage = |m: &str| {
        eprintln!("eak: {m}\nRun `eak --help` for every command, `eak stage` for what to do next.");
        2
    };
    ctx.settle();
    let Some(cmd) = rest.first().cloned() else {
        eprintln!("eak: missing command\n\n{USAGE}");
        return 2;
    };
    let a = |i: usize| rest.get(i).cloned();
    let (tool, args): (String, Value) = match cmd.as_str() {
        "agent" if a(1).as_deref() == Some("hook") => {
            crate::agents::hook();
            return 0;
        }
        "agent" => match crate::agents::parse(&rest[1..]) {
            Ok(call) => call,
            Err(e) => return usage(&e),
        },
        "mcp" => {
            return match crate::mcp::serve(&ctx, Listing::from_env(all_tools)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("eak mcp: {e}");
                    1
                }
            };
        }
        "version" => {
            print_version();
            return 0;
        }
        "guide" if !json_out => {
            out(crate::GUIDE);
            return 0;
        }
        "guide" => ("guide".into(), json!({})),
        "playbook" if !json_out => {
            out(eak_intelligence::playbook::PLAYBOOK);
            return 0;
        }
        "playbook" => ("guide".into(), json!({"topic": "playbook"})),
        "stage" => (crate::stage::TOOL.into(), json!({})),
        "gate" => {
            return match (a(1).as_deref(), a(2), rest.get(3..)) {
                (Some("waive"), Some(fp), Some(reason)) if !reason.is_empty() => {
                    crate::stage::waive_cli(&ctx, &fp, &reason.join(" "))
                }
                _ => usage("gate waive <FINGERPRINT|FINDING[,FINDING...]|part:REF> <REASON>"),
            };
        }
        "allow-destructive" => return crate::approval::allow_cli(&ctx, a(1).as_deref()),
        "converter-output" => {
            return match (a(1), a(2)) {
                (Some(refdes), Some(net)) => {
                    crate::approval::converter_output_cli(&ctx, &refdes, &net)
                }
                _ => usage("converter-output <REFDES> <NET|none>"),
            };
        }
        "approvals" => {
            let note = rest.get(3..).unwrap_or(&[]).join(" ");
            let (verb, id) = (a(1), a(2));
            return crate::approval_request::cli(&ctx, verb.as_deref(), id.as_deref(), &note);
        }
        "recover" => return crate::approval::recover_cli(&ctx),
        "tools" => match a(1) {
            Some(name) => (crate::listing::DESCRIBE.into(), json!({"tool": name})),
            None => ("list_tools".into(), json!({})),
        },
        // The worker of a job (`jobs::spawn`), not a command for people.
        "job-run" => {
            return match (ctx.project.dir.as_deref(), a(1)) {
                (Some(dir), Some(id)) => crate::jobs::run(dir, &id),
                _ => 2,
            };
        }
        "job" => (
            crate::jobs::STATUS.into(),
            a(1).map_or(json!({}), |id| json!({"job_id": id})),
        ),
        "proposals" => ("proposal_list".into(), json!({})),
        "info" => ("project_info".into(), json!({})),
        "requirements" => ("get_requirements".into(), json!({})),
        "requirement" => {
            let rev = a(2).and_then(|s| s.parse::<u64>().ok());
            match (a(1).as_deref(), rev) {
                (Some("classify"), Some(r)) => {
                    ("ClassifyDomain".into(), json!({"expected_revision": r}))
                }
                (Some("set"), Some(r)) => {
                    let Some(arg) = a(3) else {
                        return usage("requirement set <REV> <JSON|->");
                    };
                    let mut v = match read_json_or_file(&arg) {
                        Ok(v) => v,
                        Err(e) => return usage(&e),
                    };
                    let Some(m) = v.as_object_mut() else {
                        return usage("requirement set needs a JSON object of arguments");
                    };
                    m.insert("expected_revision".into(), json!(r));
                    ("SetRequirementField".into(), v)
                }
                _ => return usage("requirement <set <REV> <JSON|-> | classify <REV>>"),
            }
        }
        "new" => match (a(1), a(2)) {
            (Some(d), Some(n)) => {
                let d = std::path::absolute(&d).unwrap_or_else(|_| PathBuf::from(&d));
                ("create_project".into(), json!({"dir": d, "name": n}))
            }
            _ => return usage("new <DIR> <NAME>"),
        },
        "check" => match a(1) {
            Some(c) => ("run_check".into(), json!({"check": c})),
            None => return usage("check <erc|drc|mech|dfm|all>"),
        },
        "render" => ("render_schematic".into(), sheet_args(a(1))),
        "render-board" => {
            let view = a(1).map_or(json!({}), |v| json!({"view": v}));
            ("render_board".into(), view)
        }
        "readability" => ("schematic_readability".into(), sheet_args(a(1))),
        "history" => (
            "get_history".into(),
            match a(1).and_then(|s| s.parse::<u64>().ok()) {
                Some(r) => json!({"since_revision": r}),
                None => json!({}),
            },
        ),
        "export" => (
            "export_manufacturing".into(),
            match a(1).and_then(|s| s.parse::<u64>().ok()) {
                Some(r) => json!({"expected_revision": r}),
                None => json!({}),
            },
        ),
        "export-kicad" => (crate::kicad_export::EXPORT.into(), json!({})),
        "export-dsn" => (
            "export_dsn".into(),
            match a(1) {
                Some(p) => json!({"output": p}),
                None => json!({}),
            },
        ),
        "parts" => {
            let query = rest[1..].join(" ");
            ("search_parts".into(), json!({"query": query}))
        }
        "part" => match a(1) {
            Some(id) => ("describe_part".into(), json!({"component_id": id})),
            None => return usage("part <ID>"),
        },
        "import-kicad" if rest.len() == 3 => match a(1).and_then(|s| s.parse::<u64>().ok()) {
            Some(rev) => (
                crate::parts::IMPORT.into(),
                json!({"expected_revision": rev, "kicad_symbol": a(2)}),
            ),
            None => return usage("import-kicad <REV> <LIB:NAME>"),
        },
        "import-kicad" => {
            let how = "import-kicad <REV> <SYM> <MOD> <LICENCE> <SOURCE> [ARGS_JSON|-]";
            let rev = a(1).and_then(|s| s.parse::<u64>().ok());
            let (Some(rev), Some(sym), Some(module), Some(licence), Some(source)) =
                (rev, a(2), a(3), a(4), a(5))
            else {
                return usage(how);
            };
            let mut args = match a(6).map(|s| read_json_or_file(&s)) {
                Some(Ok(v)) if v.is_object() => v,
                Some(Ok(_)) => return usage(how),
                Some(Err(e)) => return usage(&e),
                None => json!({}),
            };
            args["expected_revision"] = json!(rev);
            args["symbol_path"] = json!(absolute(&sym));
            args["footprint_path"] = json!(absolute(&module));
            args["licence"] = json!(licence);
            args["source"] = json!(source);
            (crate::parts::IMPORT.into(), args)
        }
        "import-ses" => {
            let (Some(rev), Some(path)) = (a(1).and_then(|s| s.parse::<u64>().ok()), a(2)) else {
                return usage("import-ses <REV> <FILE>");
            };
            (
                "import_ses".into(),
                json!({"expected_revision": rev, "path": path}),
            )
        }
        "call" => {
            let Some(t) = a(1) else {
                return usage("call <TOOL> [ARGS_JSON|-]");
            };
            let args = match a(2) {
                Some(s) => match read_json_or_file(&s) {
                    Ok(v) => v,
                    Err(e) => return usage(&e),
                },
                None => json!({}),
            };
            (t, args)
        }
        "exec" => {
            let (Some(rev), Some(c)) = (a(1).and_then(|s| s.parse::<u64>().ok()), a(2)) else {
                return usage("exec <REV> <COMMAND_JSON|->");
            };
            let mut v = match read_json_or_file(&c) {
                Ok(v) => v,
                Err(e) => return usage(&e),
            };
            let Some(t) = v
                .as_object_mut()
                .and_then(|m| m.remove("type"))
                .and_then(|t| t.as_str().map(String::from))
            else {
                return usage("command JSON needs a \"type\" naming the command");
            };
            v["expected_revision"] = json!(rev);
            (t, v)
        }
        "design" => {
            let json_arg = |i: usize| -> Result<Value, String> {
                a(i).ok_or_else(|| "missing JSON argument".to_string())
                    .and_then(|s| read_json_or_file(&s))
            };
            match a(1).as_deref() {
                Some("schema") => ("design_spec_schema".into(), json!({})),
                Some("spec") if a(2).is_none() => ("design_spec_get".into(), json!({})),
                Some("spec") => match json_arg(2) {
                    Ok(s) => ("design_spec_set".into(), json!({"spec": s})),
                    Err(e) => return usage(&e),
                },
                Some(sub @ ("plan" | "claim")) => match json_arg(2) {
                    Ok(v) => (format!("design_{sub}"), v),
                    Err(e) => return usage(&e),
                },
                Some("apply") => match (a(2), a(3).and_then(|s| s.parse::<u64>().ok())) {
                    (Some(id), Some(rev)) => (
                        "design_apply".into(),
                        json!({"plan_id": id, "expected_revision": rev}),
                    ),
                    _ => return usage("design apply <PLAN_ID> <REV>"),
                },
                Some("validate") => ("design_validate".into(), json!({})),
                Some("log") => ("design_iteration_log".into(), json!({})),
                Some("report") => ("design_report".into(), json!({})),
                Some("approve") => {
                    return match (a(2).and_then(|s| s.parse::<u64>().ok()), a(3)) {
                        (Some(rev), Some(fp)) => crate::design::approve_cli(&ctx, rev, &fp),
                        _ => usage("design approve <REV> <FINGERPRINT>"),
                    };
                }
                _ => {
                    return usage(
                        "design <schema|spec|plan|apply|validate|claim|log|report|approve>",
                    )
                }
            }
        }
        "rework" => {
            let json_arg = |i: usize| -> Result<Value, String> {
                a(i).ok_or_else(|| "missing JSON argument".to_string())
                    .and_then(|s| read_json_or_file(&s))
            };
            match a(1).as_deref() {
                Some("inspect") => (
                    "rework_inspect".into(),
                    a(2).map_or(json!({}), |id| json!({"expect_project_id": id})),
                ),
                Some("baseline") => match a(2) {
                    Some(id) => ("rework_baseline".into(), json!({"confirm_project_id": id})),
                    None => return usage("rework baseline <PROJECT_ID>"),
                },
                Some("audit") => ("rework_audit".into(), json!({})),
                Some(sub @ ("protect" | "plan")) => match json_arg(2) {
                    Ok(v) => (format!("rework_{sub}"), v),
                    Err(e) => return usage(&e),
                },
                Some("apply") => match (a(2), a(3).and_then(|s| s.parse::<u64>().ok())) {
                    (Some(id), Some(rev)) => (
                        "rework_apply".into(),
                        json!({"plan_id": id, "expected_revision": rev}),
                    ),
                    _ => return usage("rework apply <PLAN_ID> <REV>"),
                },
                Some("report") => ("rework_report".into(), json!({})),
                Some("approve") => {
                    return match (a(2), a(3)) {
                        (Some(plan), Some(fp)) => crate::rework::approve_cli(&ctx, &plan, &fp),
                        _ => usage("rework approve <PLAN_ID> <FINGERPRINT>"),
                    };
                }
                _ => {
                    return usage(
                        "rework <inspect|baseline|audit|protect|plan|apply|report|approve>",
                    )
                }
            }
        }
        // A tool name is as good as `call` with it.
        tool if crate::tools::find_spec(tool).is_some() => {
            let args = match a(1).map(|s| read_json_or_file(&s)) {
                Some(Ok(v)) => v,
                Some(Err(e)) => return usage(&format!("{tool}: {e}")),
                None => json!({}),
            };
            (tool.to_string(), args)
        }
        other => {
            let near = eak_intelligence::tools::arguments::nearest(other, commands());
            let hint = near.map_or(String::new(), |c| format!("; did you mean `eak {c}`?"));
            return usage(&format!("unknown command {other}{hint}"));
        }
    };
    let env = with_progress(&tool, || route::invoke(&ctx, &tool, &args));
    let read = env["tool"] == json!(crate::agents::READ) && env["ok"] == json!(true);
    if json_out {
        out(&env.to_string());
    } else if read {
        // Text to look at, not text inside JSON.
        out(env["result"]["text"].as_str().unwrap_or(""));
        eprintln!("cursor {}", env["result"]["cursor"]);
    } else {
        let status = if env["ok"] == json!(true) {
            "ok".to_string()
        } else {
            format!(
                "error {}",
                env.pointer("/error/code")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
            )
        };
        out(&format!(
            "{status}: {tool} project={} revision={} route={}",
            env.pointer("/project/id")
                .and_then(Value::as_str)
                .unwrap_or("-"),
            env.pointer("/project/revision")
                .map(|v| v.to_string())
                .unwrap_or("-".into()),
            env["route"].as_str().unwrap_or("-"),
        ));
        out(&serde_json::to_string_pretty(&env).unwrap_or_default());
    }
    exit_code(&env)
}

#[cfg(test)]
mod tests {
    use super::write_line;
    use std::io::{Error, ErrorKind, Write};

    struct ClosedPipe;
    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(Error::from(ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(Error::from(ErrorKind::BrokenPipe))
        }
    }

    /// Regression (C1): `eak guide | head` panicked "failed printing to stdout: Broken pipe".
    /// (unrun: written while builds are frozen)
    #[test]
    fn closed_pipe_is_not_an_error() {
        assert!(write_line(&mut ClosedPipe, "guide text").is_ok());
        let mut buf = vec![];
        write_line(&mut buf, "x").unwrap();
        assert_eq!(buf, b"x\n");
    }
}
