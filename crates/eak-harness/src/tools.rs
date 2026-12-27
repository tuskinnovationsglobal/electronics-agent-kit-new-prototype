//! The harness tool registry and dispatcher.
//!
//! Tools are grouped by what they may do (`Category`):
//! * `read`          – inspect project state; never changes anything.
//! * `design`        – one typed `eak_runtime::Command` (or undo/redo) through
//!   `Engine::execute`; needs `expected_revision`.
//! * `simulation`    – ngspice on a snapshot of the current revision; never edits the design.
//! * `validation`    – ERC / DRC / MECH / DFM from `eak-validation`; each report is stored as
//!   revision-bound evidence. Never edits the design.
//! * `manufacturing` – compile the manufacturing package of the current revision into
//!   `output/rev-N/` (re-runs every check first). Never edits the design.
//! * `project` / `discovery` – create a project; list tools; read the agent guide.
//! * `proposal`      – propose mode (ADR-0051): design tools add steps to a proposal checked on a
//!   copy; these tools name, review, submit or discard it. Only a person applies it, in EAK.
//!
//! The command tools and most read tools are the ones `eak-intelligence` already generates from
//! the runtime (one schema per `Command` variant, checked against serde in its tests), so the
//! harness cannot drift from the command set.

use crate::context::CallContext;
use crate::flow::Watch;
use crate::proposal::ApplyMode;
use eak_core::budget::{self, Stopped};
use eak_core::Project;
use eak_engineering::netlist;
use eak_intelligence::tools::{command_tools, decode_command, read_tools, readonly};
use eak_runtime::store::{self, EntryState};
use eak_runtime::{Actor, Approval, CommandError, CommandRequest, Engine, OperationClass};
use eak_validation::digest::{self, Query};
use eak_validation::memo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// File (inside the project folder) recording every harness call: who, what, outcome, revision.
pub const CALL_LOG: &str = "harness-calls.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Read,
    Design,
    Simulation,
    Validation,
    Manufacturing,
    Project,
    Discovery,
    /// Autonomous design flow (ADR-0020): spec, plan, apply, validate, claim, report.
    Flow,
    /// Existing-project rework (ADR-0022): inspect, baseline, audit, protect, plan, apply, report.
    Rework,
    /// Advisory knowledge retrieval (ADR-0024): never a validation result, never a design edit.
    Knowledge,
    /// Agent task ledger (ADR-0036): begin, finish and read the execution-grounded task record.
    Task,
    /// Proposals (ADR-0051): name, read, submit or discard what a propose-mode session built.
    /// Never applies one: a person does, in EAK.
    Proposal,
    /// WEFT agent-to-agent orchestration (ADR-0053): registry, delegated tasks, typed messages,
    /// review requests and verdicts, proposal conflicts. Never changes the design.
    Weft,
    /// Coding agents in the desktop app's terminal (ADR-0129). Never changes the design.
    Agent,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub category: Category,
    pub description: String,
    pub input_schema: Value,
    /// Risk class of a design tool (approval policy); `None` for other tools.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<OperationClass>,
    /// Checks to re-run after a design tool (from the command's domain).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rerun_checks: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnknownTool,
    InvalidArguments,
    NoProject,
    ProjectNotFound,
    ProjectExists,
    ProjectMismatch,
    ProjectLocked,
    MissingExpectedRevision,
    StaleRevision,
    Conflict,
    ApprovalRequired,
    NotFound,
    Precondition,
    Integrity,
    Storage,
    NothingToDo,
    SimulatorUnavailable,
    SimulationFailed,
    ExportFailed,
    AppUnreachable,
    AuthFailed,
    Internal,
}

pub(crate) fn str_schema(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}

/// Add the common project-targeting properties (and `expected_revision`).
fn with_common(mut schema: Value, needs_revision: bool, revision_optional: bool) -> Value {
    let props = schema["properties"]
        .as_object_mut()
        .expect("tool schemas are objects");
    props.insert(
        "project_dir".into(),
        str_schema("absolute project folder; defaults to $EAK_PROJECT_DIR"),
    );
    props.insert(
        "project_id".into(),
        str_schema("expected project id; the call is refused if the folder holds another project (defaults to $EAK_PROJECT_ID)"),
    );
    if needs_revision || revision_optional {
        props.insert(
            "expected_revision".into(),
            json!({"type": "integer", "minimum": 0, "description": "current project revision; when it moved on since you planned the call, send planned_at_revision too"}),
        );
    }
    if needs_revision {
        schema["required"]
            .as_array_mut()
            .expect("required list")
            .push(json!("expected_revision"));
    }
    schema
}

fn spec(name: &str, category: Category, description: &str, schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        category,
        description: description.into(),
        input_schema: with_common(
            schema,
            category == Category::Design,
            category == Category::Manufacturing || category == Category::Rework,
        ),
        class: None,
        rerun_checks: vec![],
    }
}

/// The arguments of `run_check`: the check, and what to show of its report (ADR-0128).
fn check_args() -> Value {
    let mut v = crate::quick::schema();
    let show = json!({
        "cause": str_schema("all findings of this cause (C-...)"),
        "net": str_schema("show only this net"),
        "owner": str_schema("show only this author's objects: agent name or journal label"),
        "zone": str_schema("show only this schematic sheet, by name"),
        "floor_zone": str_schema("show only this floorplan zone"),
        "introduced_since": {"type": "integer", "minimum": 0, "description": "show only what an edit from this revision on brought"},
        "not_evaluated": str_schema("a rule id: all that it could not judge"),
        "full": {"type": "boolean", "description": "every finding and list; can be large"},
    });
    for (key, schema) in show.as_object().into_iter().flatten() {
        v[key] = schema.clone();
    }
    v
}

fn empty() -> Value {
    json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false})
}

pub(crate) fn props(p: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": p, "required": required, "additionalProperties": false})
}

fn plain(name: &str, category: Category, description: &str, input_schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        category,
        description: description.into(),
        input_schema,
        class: None,
        rerun_checks: vec![],
    }
}

/// `design_plan`'s `intent`: the net each pin is meant to be on (`design::parse_intent`).
fn intent_schema() -> Value {
    let pins = json!({"type": "array", "items": {"type": "string"}, "description": "pins as REFDES.PIN, e.g. U1.2"});
    let connection = props(
        json!({"net": str_schema("net name"), "pins": pins}),
        &["net", "pins"],
    );
    let mut v = props(
        json!({"connections": {"type": "array", "items": connection}}),
        &["connections"],
    );
    v["description"] = json!("intended connectivity, read back by design_validate");
    v
}

/// Every tool the harness offers, in a stable order.
pub fn tool_specs() -> Vec<ToolSpec> {
    use Category::{Design, Discovery, Manufacturing, Read, Simulation, Validation};
    let mut v = vec![
        plain(
            "list_tools",
            Discovery,
            "Every EAK tool by category, one line each. describe_tool gives one schema, find_tools searches.",
            props(json!({"full": {"type": "boolean", "description": "true: every description and input schema (about 450 kB)"}}), &[]),
        ),
        plain(
            "guide",
            Discovery,
            "The agent guide: workflow, revision rules, categories and error codes (markdown). topic playbook returns the engineering playbook and its diagnostic decision tree.",
            props(json!({"topic": {"type": "string", "enum": ["harness", "playbook"], "description": "default harness"}}), &[]),
        ),
        plain(
            "create_project",
            Category::Project,
            "Create a new, empty EAK project folder (refuses an existing project). Returns its id at revision 0.",
            props(
                json!({"dir": str_schema("absolute folder to create"), "name": str_schema("project name")}),
                &["dir", "name"],
            ),
        ),
        spec("project_info", Read, "Project id, name, folder, current revision, schematic sheets (id and name; use the id as sheet_id), undo/redo availability, recovery block and object counts. Call this first; use `revision` as expected_revision for design tools.", empty()),
        spec(crate::stage::TOOL, Read, "Where the design stands: requirements, schematic, schematic_verified, pcb, pcb_verified or outputs; each gate recomputed now (schematic to PCB, routing, release), what holds it with finding ids and the call that fixes each, any waiver a person recorded, until every part is placed an area_budget (do the parts fit the board), and in `next` the one call to make now with its arguments; replace the values in <> that `fill_in` names.", props(json!({"full": {"type": "boolean", "description": "every reason and finding, not the first 20"}}), &[])),
        spec("list_symbols", Read, "Schematic sheets (id and name) and symbols with refdes, value, component, sheet_id, position and every pin (number, name, electrical type as used here, declared_use, absolute position, net).", empty()),
        spec("get_component", Read, "Full definition of one component (project library or built-in): properties, pins, footprint pads, pin map, ratings, provenance.", props(json!({"component_id": str_schema("component id, e.g. R_0805")}), &["component_id"])),
        spec(
            "validate_component_definition",
            Read,
            "Check a proposed ComponentDef JSON without changing the project: record structure, pin-to-pad map, and whether the land pattern can be right (overlapping pads, courtyard, mirrored or wrongly numbered package, lead count and pitch against the footprint name, exposed pad, solder-mask web). valid is true, false, or null when something could not be checked; null is not valid. land_pattern_checks says what and why. Nothing is compared with a datasheet.",
            props(
                json!({
                    "definition": {"type": "object", "description": "Candidate ComponentDef JSON"}
                }),
                &["definition"],
            ),
        ),
        spec("list_footprints", Read, "PCB footprints with position, rotation, side, lock state and every pad (absolute position, size, shape, drill, net).", empty()),
        spec("get_board", Read, "Board geometry: outline, stackup, tracks, vias, zones, floorplan zones and design-rule constraints (lengths in integer nm).", empty()),
        spec("get_connectivity", Read, "Physical copper connectivity of the PCB: per-net copper groups (1 = connected), shorts, and the ratsnest of unrouted pad pairs.", empty()),
        spec("get_history", Read, "Committed revisions from the operation journal (actor, command, revision before/after), harness tool calls, and stored validation evidence.", props(json!({"since_revision": {"type": "integer", "minimum": 0, "description": "only entries after this revision"}}), &[])),
    ];
    v.push(spec(
        crate::approval_request::STATUS_TOOL,
        Read,
        "What a person decided about a deletion you asked for: the request, its state (pending, approved, denied, used, void, expired) and what to do next. Without id: your requests. wait_s waits for the decision. reason tells the person why you ask. Only a person approves, in the EAK app; a yes in chat is not an approval and no tool records one.",
        props(
            json!({
                "id": str_schema("request id from the approval_required refusal, apr-…"),
                "wait_s": {"type": "integer", "minimum": 0, "maximum": crate::approval_request::MAX_WAIT_S, "description": "seconds to wait for a decision (default 0); stay below your client's own time limit"},
                "reason": str_schema("why the objects have to go; shown to the person as yours"),
            }),
            &[],
        ),
    ));
    v.extend(crate::listing::tool_specs());
    for t in read_tools() {
        if ["run_erc", "run_drc", crate::eyes::READABILITY].contains(&t.spec.name.as_str()) {
            continue; // superseded by run_check and eyes, which also store evidence
        }
        v.push(spec(
            &t.spec.name,
            Read,
            &t.spec.description,
            t.spec.input_schema.clone(),
        ));
    }
    v.push(spec(
        "run_check",
        Validation,
        "Run deterministic verification on the current revision: erc, drc, mech, dfm or all. Each report starts with `causes`: what the findings come down to, how many each explains, the gates it blocks and the call that fixes it, then the first findings of each cause (rule_id, severity, message, location, objects, net, zone (the schematic sheet), floor_zone (the floorplan zone), owner, introduced_at_revision, suggested_fix) and not_evaluated. The counts are always complete; ask for one cause, a filter or full to see the rest. Each whole report is stored as evidence. For drc, tier fast answers in seconds and rules, nets, objects, region and since_revision narrow the run: such a run says what it covered, is not evidence and satisfies no gate. No errors does not prove the design correct.",
        props(check_args(), &["check"]),
    ));
    v.push(spec(
        "run_gates",
        Validation,
        "Fail-closed engineering gates on the current revision: shorts, required pads connected, net connectivity, clearances, annular ring, outline, stackup, copper continuity, fabricator capability, electrical constraints, return path. Each gate is PASS, FAIL, UNKNOWN or NOT_RUN with evidence; only PASS passes and unknown is never a pass. Stored as evidence. Not a manufacturing-ready claim.",
        props(json!({"fab_profile": {"type": "string", "enum": ["none", "fabricator_standard", "eak_multilayer"], "description": "capability profile: fabricator_standard covers 1-2 layers, eak_multilayer 3-6 layers with EAK defaults that are no fabricator's figures. Omit it to use the one the project declares (SetManufacturing fabricator_profile); none, or a declared profile EAK has no data for, leaves the capability gate UNKNOWN"}}), &[]),
    ));
    v.extend(
        crate::eyes::tool_specs()
            .into_iter()
            .chain([crate::kicad_export::tool_spec()])
            .chain(crate::jobs::tool_specs())
            .map(|(name, category, description, schema)| spec(name, category, description, schema)),
    );
    let num = |d: &str| json!({"type": "number", "description": d});
    v.push(spec(
        "calc_copper_trace_width",
        Read,
        "IPC-2221 minimum trace width with every input explicit (no defaults); flags inputs outside the formula's source range. Source table unverified against the standard text.",
        props(
            json!({
                "current_a": num("continuous current, A"),
                "copper_thickness_um": num("copper thickness, µm (1 oz/ft² ≈ 34.8 µm)"),
                "temp_rise_k": num("allowed conductor temperature rise, K (= °C difference)"),
                "layer": {"type": "string", "enum": ["external", "internal"]},
            }),
            &["current_a", "copper_thickness_um", "temp_rise_k", "layer"],
        ),
    ));
    v.push(spec(
        "calc_copper_voltage_drop",
        Read,
        "DC resistance, voltage drop and dissipation of one copper conductor (IEC 60028 annealed copper, temperature-corrected). All inputs explicit; supply voltage only adds the percentage.",
        props(
            json!({
                "current_a": num("current, A"),
                "length_mm": num("conductor length, mm"),
                "width_mm": num("conductor width, mm"),
                "copper_thickness_um": num("copper thickness, µm"),
                "conductor_temperature_c": num("absolute conductor temperature, °C"),
                "supply_voltage_v": num("optional supply voltage, V"),
            }),
            &["current_a", "length_mm", "width_mm", "copper_thickness_um", "conductor_temperature_c"],
        ),
    ));
    v.push(spec(
        "spacing_tables",
        Read,
        "The standard tables the spacing rules read (IPC-2221B Table 6-1 clearance, IEC 60664-1 Table F.4 creepage) as datasets with per-cell provenance: standard, clause, table, each cell's key, value, unit and status (all PROVISIONAL: not compared with the standard text), a content hash and the loader problems. A result from a provisional cell is never a compliance claim.",
        empty(),
    ));
    v.push(spec(
        "thermal_analysis",
        Read,
        "Thermal analysis of the current revision: the estimated copper temperature rise of every track carrying a declared net current (IPC-2221 conductor formula solved for the rise, each track on its own layer's copper weight, against the allowed rise), the conductor temperature when an ambient is declared, the hottest track, the nets not evaluated for lack of a declared current, and the ERC-025 junction-temperature state. Lists its assumptions and what it does not model.",
        empty(),
    ));
    v.push(spec(
        "fab_profile",
        Read,
        "The built-in fabrication profile the DFM check uses for this board's layer count (3-6 layers: EAK defaults, no fabricator's figures): every limit, its source URL and retrieval date, verified (false: transcribed, not checked against a quotation), the profile's SHA-256 (DFM reports name it) and the loader problems (a malformed profile leaves every DFM rule UNKNOWN).",
        empty(),
    ));
    v.push(spec(
        "power_analysis",
        Read,
        "Track-only DC drop upper bound per net with a declared current, declared currents with no copper, and return-path continuity (signal tracks over gaps in the adjacent ground plane, split ground zones). Unknown entries are reported with the reason.",
        empty(),
    ));
    v.extend(
        crate::intel::tool_specs()
            .into_iter()
            .map(|(name, description, schema)| spec(name, Read, description, schema)),
    );
    v.push(spec(
        "simulation_status",
        Simulation,
        "Whether ngspice is installed, and the nets/elements a simulation of the current revision would use (and parts it would skip).",
        empty(),
    ));
    v.push(spec(
        "run_simulation",
        Simulation,
        "Run ngspice on a snapshot of the current revision. Needs ngspice installed; never edits the design. Arguments are an eak-simulation SimRequest.",
        props(
            json!({
                "analysis": {"type": "object", "description": "the analysis, e.g. {\"kind\":\"op\"}; see eak-simulation Analysis"},
                "sources": {"type": "array", "description": "extra stimulus sources (eak-simulation ExtraSource)"},
                "timeout_secs": {"type": "integer", "minimum": 1},
            }),
            &["analysis"],
        ),
    ));
    v.push(spec(
        "export_manufacturing",
        Manufacturing,
        "Compile the manufacturing package (Gerber, drill, BOM, CPL, manifest) of the current revision into <project>/output/rev-N after re-running ERC/DRC/MECH/DFM. Refused while a check has errors. Checks that could not run make it a draft, in a folder that says so. draft false asks for a release candidate and is refused while any check fails or could not run. `status`, `summary` and `draft_because` say what the package is. Never 'manufacturing-ready'.",
        props(json!({"draft": {"type": "boolean", "description": "default true: compile although checks could not run; false: refuse unless every release check ran and passed"}}), &[]),
    ));
    v.push(spec(
        "export_dsn",
        Read,
        "Export the current PCB revision as a Specctra .dsn file for external autorouters. Read-only; never modifies the project.",
        props(json!({"output": str_schema("optional path to write the .dsn file")}), &[]),
    ));
    v.push(ToolSpec {
        name: "import_ses".into(),
        category: Category::Design,
        description: "Parse a Specctra .ses session file and apply its routed tracks and vias through Engine::execute. planned_at_revision is the revision export_dsn was made at.".into(),
        input_schema: props(
            json!({
                "expected_revision": {"type": "integer", "minimum": 0},
                "path": str_schema("path to a .ses file"),
                "ses_text": str_schema("inline .ses text (alternative to path)"),
            }),
            &["expected_revision"],
        ),
        class: Some(OperationClass::EngineeringImpacting),
        rerun_checks: vec!["drc".into()],
    });
    v.push(ToolSpec {
        name: crate::parts::IMPORT.into(),
        category: Category::Design,
        description: crate::parts::description().into(),
        input_schema: crate::parts::schema(),
        class: Some(OperationClass::EngineeringImpacting),
        rerun_checks: vec!["erc".into(), "drc".into()],
    });
    v.push(ToolSpec {
        name: crate::make_part::MAKE.into(),
        category: Category::Design,
        description: crate::make_part::description(),
        input_schema: crate::make_part::schema(),
        class: Some(OperationClass::EngineeringImpacting),
        rerun_checks: vec!["erc".into(), "drc".into()],
    });
    // Advisory knowledge retrieval (ADR-0024, `knowledge` module).
    v.push(spec(
        "knowledge_search",
        Category::Knowledge,
        "Search local engineering knowledge (DESK-derived rules, EAK docs, text the user imported) with BM25. Hits carry source, page/section, revision and hashes. ADVISORY ONLY: never a validation result and never evidence for a gate.",
        props(
            json!({
                "query": str_schema("keywords"),
                "limit": {"type": "integer", "minimum": 1, "maximum": 20},
                "kind": {"type": "string", "enum": ["desk_rule", "eak_doc", "user_document"]},
                "part": str_schema("restrict to chunks about this MPN or Distributor id"),
            }),
            &["query"],
        ),
    ));
    v.push(spec(
        "knowledge_lookup",
        Category::Knowledge,
        "Exact lookup by MPN (given at import) or Distributor id (found in imported text): every chunk about that part with provenance and trust label. Advisory only.",
        props(json!({"part": str_schema("MPN or Distributor id")}), &["part"]),
    ));
    v.push(spec(
        "knowledge_cite",
        Category::Knowledge,
        "Citation (quote plus source, locator, revision, source and chunk SHA-256) for a chunk id returned by knowledge_search. Advisory only.",
        props(json!({"chunk_id": str_schema("id from knowledge_search")}), &["chunk_id"]),
    ));
    v.push(spec(
        "knowledge_import",
        Category::Knowledge,
        "Index a UTF-8 text file inside the project folder (extracted datasheet text, notes) into <project>/knowledge/index.json. Form feed = page break, markdown headings = sections. Does not change the design or its revision.",
        props(
            json!({
                "path": str_schema("file inside the project folder (absolute or relative to it)"),
                "source": str_schema("optional source label; defaults to the project-relative path"),
                "mpn": str_schema("optional manufacturer part number every chunk of this document is about (enables knowledge_lookup)"),
            }),
            &["path"],
        ),
    ));
    v.push(spec(
        "agent_task_begin",
        Category::Task,
        "Name the task this session is working on (starts the session task record at the current revision; an active task is only renamed). Phases are recorded from what the harness observes, never from this call. Does not change the design.",
        props(json!({"title": str_schema("short task title")}), &["title"]),
    ));
    v.push(spec(
        "agent_task_finish",
        Category::Task,
        "End this session's task: completed, partial, blocked, failed or cancelled. `completed` is granted only when the recorded evidence supports it (ERC-clean schematic, and a clean DRC after any board change); otherwise the task ends partial with the reason. Does not change the design.",
        props(
            json!({
                "outcome": {"type": "string", "enum": ["completed", "partial", "blocked", "failed", "cancelled"]},
                "note": str_schema("what was achieved or why it stopped"),
            }),
            &["outcome"],
        ),
    ));
    v.push(spec(
        "save_checkpoint",
        Category::Task,
        "Save a named snapshot of the project as it is now, before a risky step. A person can restore it in EAK; Undo steps back one change at a time. Does not change the design.",
        props(json!({"name": str_schema("short name, e.g. before-routing")}), &["name"]),
    ));
    v.push(spec(
        "agent_task_status",
        Category::Task,
        "This session's active task and the project's recent tasks: phase, starting revision, latest revision, last ERC/DRC error counts and phase history. Read-only.",
        empty(),
    ));
    // Proposals (ADR-0051, `proposal` module). There is no apply tool: a person applies.
    let prop = Category::Proposal;
    v.push(spec(
        "proposal_begin",
        prop,
        "Start this session's proposal at the current revision, or rename the open one, with a title and the rationale the reviewer will see (shown as assumed, never as evidence). In propose mode the first design call starts one anyway. Does not change the design.",
        props(json!({"title": str_schema("short title, e.g. 'Add USB-C 5 V input with ESD'"), "rationale": str_schema("why: the requirement or finding this addresses")}), &[]),
    ));
    v.push(spec(
        "proposal_status",
        prop,
        "Review a proposal as EAK computes it now on a copy of the project: each step's changes, the total delta, ERC/DRC before and after (findings that appear or are resolved, rules newly UNKNOWN), evidence labels, and why it cannot be applied (stale, failing on the copy). Default: this session's open proposal. Read-only.",
        props(json!({"proposal_id": str_schema("proposal id (default: this session's open or ready one)"), "steps": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "review only these step indices"}}), &[]),
    ));
    v.push(spec(
        "proposal_list",
        prop,
        "Every proposal of the project: id, title, status (open, ready, applied, discarded), agent, session, base revision, stale, steps. Read-only.",
        empty(),
    ));
    v.push(spec(
        "proposal_submit",
        prop,
        "Mark this session's open proposal ready for review. It takes no more steps; the next design call starts a new proposal. The user applies or discards it in EAK.",
        props(json!({"proposal_id": str_schema("proposal id (default: this session's open one)")}), &[]),
    ));
    v.push(spec(
        "proposal_discard",
        prop,
        "Discard one of this session's proposals (open or ready). Nothing in the design changes.",
        props(json!({"proposal_id": str_schema("proposal id (default: this session's open or ready one)")}), &[]),
    ));
    // WEFT orchestration (ADR-0053, `weft` module): one typed journal, never the design.
    let weft = Category::Weft;
    let ids = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    let wait = || json!({"type": "integer", "minimum": 0, "maximum": crate::weft::LONGEST_WAIT_S, "description": "wait at most this long (default 0). Stay below your client's own tool time limit"});
    v.push(spec(
        "weft_register",
        weft,
        "Register this session with WEFT so other agents can delegate to it, message it and ask it for reviews. Its id is agent:<name>@<session>. Call once per session (again to update).",
        props(json!({"tool": str_schema("what runs this agent: claude-code, codex, eak-app or the client name"), "model": str_schema("model name, if known"), "capabilities": ids("what it can do, e.g. schematic, pcb, review")}), &["tool"]),
    ));
    v.push(spec(
        "weft_agents",
        weft,
        "Every agent registered with WEFT on this project: id, tool, model, capabilities. Read-only.",
        empty(),
    ));
    v.push(spec(
        "weft_send",
        weft,
        "Send one typed message, recorded in the WEFT journal. kind: delegate (creates a task owned by `to`; needs title, optional depends_on and task_id as parent), context_share or finding (body), status (task_id and status; only the owner; in_progress/done wait for depends_on), blocker (marks task_id blocked), review_request (proposal_id; `to` is an agent or engineer, never the author), review_verdict (proposal_id and verdict approve|request_changes|reject, only when asked). A verdict is advice: only the engineer applies a proposal.",
        props(json!({
            "kind": {"type": "string", "enum": ["delegate", "context_share", "status", "finding", "review_request", "review_verdict", "blocker"]},
            "to": str_schema("agent name or id (see weft_agents), engineer, or * for every agent (default)"),
            "body": str_schema("message text"),
            "title": str_schema("delegate: the task title"),
            "task_id": str_schema("task the message is about (delegate: parent task)"),
            "depends_on": ids("delegate: tasks that must be done first"),
            "proposal_id": str_schema("review_request / review_verdict: the proposal"),
            "status": {"type": "string", "enum": ["pending", "in_progress", "blocked", "done", "rejected"]},
            "verdict": {"type": "string", "enum": ["approve", "request_changes", "reject"]}
        }), &["kind"]),
    ));
    v.push(spec(
        "weft_inbox",
        weft,
        "Messages sent to this agent or to every agent, after journal sequence `since` (pass the previous next_since). With wait_s it waits for one instead of returning empty: use that, not sleep. Marks them as read.",
        props(json!({"since": {"type": "integer", "minimum": 0}, "wait_s": wait()}), &[]),
    ));
    v.push(spec(
        "weft_milestone",
        weft,
        "A named point other agents can wait for, such as schematic-verified. action: set (once; note says what holds), wait (until somebody set it, at most wait_s) or list. It is what an agent said, not a check by EAK.",
        props(json!({
            "action": {"type": "string", "enum": ["set", "wait", "list"]},
            "name": str_schema("set and wait: the milestone, e.g. schematic-verified"),
            "note": str_schema("set: what was reached, with the evidence"),
            "wait_s": wait()
        }), &["action"]),
    ));
    v.push(spec(
        "weft_tasks",
        weft,
        "The WEFT task graph: each task with owner, dependencies, status, what it still waits on and whether it is ready. Read-only.",
        props(json!({"mine": {"type": "boolean", "description": "only tasks owned by this agent"}}), &[]),
    ));
    v.push(spec(
        "weft_conflicts",
        weft,
        "Open proposals that cannot all be applied: made at another revision (stale) or touching the same objects (overlap), with how to resolve each. Applying one makes the others stale; nothing is overwritten silently. Read-only.",
        empty(),
    ));
    v.push(spec(
        "weft_history",
        weft,
        "The WEFT journal: every registration, task, status and message with its agent, task, proposal and project revision, oldest first. Read-only.",
        props(json!({"limit": {"type": "integer", "minimum": 1}}), &[]),
    ));
    // Agents in the app's terminal (ADR-0129, `agents` module).
    for (name, about, schema) in crate::agents::tools() {
        v.push(spec(name, Category::Agent, about, schema));
    }
    // Autonomous design flow (ADR-0020, `design` module).
    let flow = Category::Flow;
    v.push(plain(
        "design_spec_schema",
        Discovery,
        "JSON schema of the design requirement spec, the acceptance metrics EAK can evaluate deterministically, and the evidence labels.",
        empty(),
    ));
    v.push(plain(
        "design_procedure",
        Discovery,
        "Engineering mental models recovered from DESK as typed data: the 12-step schematic procedure (each step with the EAK gate that checks it), M1-M6 hard constraints (with their evaluator or none), derating facts and trade-off guidance.",
        empty(),
    ));
    v.push(spec(
        "design_spec_set",
        flow,
        "Store the structured requirement spec (rails with voltage/current, conditions, interfaces, protection, acceptance criteria, assumptions). Structural errors refuse it. Never edits the design.",
        props(json!({"spec": {"type": "object", "description": "see design_spec_schema"}}), &["spec"]),
    ));
    v.push(spec(
        "design_spec_get",
        flow,
        "The stored spec with its fingerprint and the revision it was set at.",
        empty(),
    ));
    v.push(spec(
        "design_plan",
        flow,
        "Record a plan: an ordered list of typed commands ({\"type\": \"PlaceSymbol\", ...}), each decoded now against the command schemas, with the intended net of each pin in intent (design_validate compares the netlist with it). Nothing is executed; returns plan_id bound to the current revision.",
        props(
            json!({
                "title": str_schema("short plan title"),
                "rationale": str_schema("why: which spec items or findings this addresses"),
                "addresses": {"type": "array", "items": {"type": "string"}, "description": "finding or criterion ids this plan fixes"},
                "steps": {"type": "array", "items": {"type": "object"}, "description": "typed commands; same shapes as the design tools plus \"type\""},
                "intent": intent_schema(),
            }),
            &["title", "steps"],
        ),
    ));
    v.push(spec(
        "design_apply",
        flow,
        "Execute a recorded plan as one Engine::execute call (a Batch: all or nothing, one revision, one undo step) under the session's standing approval. expected_revision must equal the plan's base revision.",
        props(
            json!({
                "plan_id": str_schema("id from design_plan"),
                "expected_revision": {"type": "integer", "minimum": 0},
            }),
            &["plan_id", "expected_revision"],
        ),
    ));
    v.push(spec(
        "design_validate",
        flow,
        "Run ERC/DRC/MECH/DFM and evaluate the spec with eak-engineering (rail nets, declared current/voltage, IPC-2221 trace capacity, buck duty/ripple, ratings). Structured findings and labelled criteria, stored as evidence.",
        empty(),
    ));
    v.push(spec(
        "design_claim",
        flow,
        "Record a claim and its basis (assumption, datasheet, simulation, calculation, check). EAK labels it from the evidence it holds in design_report.",
        props(
            json!({
                "statement": str_schema("the claim"),
                "basis": {"type": "string", "enum": ["assumption", "datasheet", "simulation", "calculation", "check"]},
                "component_id": str_schema("datasheet basis: component"),
                "rating": str_schema("datasheet basis: rating name"),
                "criterion_id": str_schema("calculation/check basis: spec criterion id"),
            }),
            &["statement", "basis"],
        ),
    ));
    v.push(spec("design_iteration_log", flow, "The iteration record: spec, plan, apply, validate and claim events (revision, session, findings, fixes), plans, claims and human approvals.", empty()));
    v.push(spec(
        "design_report",
        flow,
        "The final evidence report at the current revision: every criterion and claim labelled verified / passed_deterministic_checks / simulation_supported / datasheet_supported / assumed / unverified, a fingerprint, and the human-approval state. Only a human can approve (eak design approve, interactive terminal). Never 'manufacturing-ready'.",
        empty(),
    ));
    // Existing-project rework (ADR-0022, `rework` module). Approval is a human CLI step, not a tool.
    let rework = Category::Rework;
    v.push(spec(
        "rework_inspect",
        rework,
        "Read-only inspection of an existing project: identity (optionally confirm expect_project_id / expect_name), object counts, domain fingerprints, check totals, unrouted connections, rework sessions. Writes nothing.",
        props(json!({"expect_project_id": str_schema("fail unless the folder holds this project id"), "expect_name": str_schema("fail unless the project has this name")}), &[]),
    ));
    v.push(spec(
        "rework_baseline",
        rework,
        "Capture the immutable baseline of the project (project copy, per-object hashes, domain fingerprints) and open a rework session rw-NNNN. Requires confirm_project_id equal to the project's id. Never rewritten; every later rework tool verifies it.",
        props(json!({"confirm_project_id": str_schema("the project id read from rework_inspect")}), &["confirm_project_id"]),
    ));
    v.push(spec(
        "rework_audit",
        rework,
        "Classify the design's issues (schematic, placement, power_thermal, routing, copper, drc) from eak-validation findings and an eak-engineering current-sizing recompute: severity, affected objects, suggested fix. Never edits the design.",
        props(json!({"session_id": str_schema("rework session (default: latest)")}), &[]),
    ));
    v.push(spec(
        "rework_protect",
        rework,
        "Add objects (by id) to the PROTECTED set so no repair may change them. Add-only: no tool releases protection; locked footprints are always protected. Everything outside an issue's scope is ACCEPTED and verified unchanged after each repair.",
        props(json!({"session_id": str_schema("rework session (default: latest)"), "ids": {"type": "array", "items": {"type": "string"}, "description": "object ids"}, "reason": str_schema("why these objects are protected")}), &["ids", "reason"]),
    ));
    v.push(spec(
        "rework_plan",
        rework,
        "Record a dependency-ordered repair plan: one repair per audit issue, each a list of typed commands ({\"type\":\"MoveFootprint\",...}). Refused (nothing stored) if a step changes a PROTECTED or out-of-scope object, or is not surgical (AutoPlace, unscoped ClearRouting/AutoRoute). Nothing runs: a human must approve with `eak rework approve` (interactive terminal).",
        props(json!({
            "session_id": str_schema("rework session (default: latest)"),
            "title": str_schema("plan title"),
            "repairs": {"type": "array", "description": "repairs: {issue_id, description, steps:[typed commands]}", "items": {"type": "object"}},
        }), &["title", "repairs"]),
    ));
    v.push(spec(
        "rework_apply",
        rework,
        "Execute a human-approved plan: each repair is one Engine::execute (a Batch); after each, the revision is read back and every PROTECTED/ACCEPTED object is re-hashed; a violation undoes that repair and stops. Then runs ERC/DRC/MECH/DFM. Needs expected_revision equal to the plan's base revision.",
        props(json!({"plan_id": str_schema("id from rework_plan"), "expected_revision": {"type": "integer", "minimum": 0}}), &["plan_id", "expected_revision"]),
    ));
    v.push(spec(
        "rework_report",
        rework,
        "Readiness report at the current revision: diff against the baseline, PROTECTED integrity, issues resolved/remaining/new, revisions made outside rework, checks with not_implemented and limitations, human approvals. Labelled (integrity_violation, changes_outside_rework, repairs_incomplete, passed_deterministic_checks); never 'manufacturing-ready'.",
        props(json!({"session_id": str_schema("rework session (default: latest)")}), &[]),
    ));
    for t in command_tools() {
        let mut s = spec(
            &t.spec.name,
            Design,
            &t.spec.description,
            t.spec.input_schema.clone(),
        );
        s.class = Some(t.class);
        s.rerun_checks = t.domain.checks().iter().map(|c| c.to_string()).collect();
        if s.name == crate::circuit_block::COMMAND {
            v.push(ToolSpec {
                name: crate::circuit_block::TOOL.into(),
                ..s.clone()
            });
        }
        v.push(s);
    }
    for (name, what) in [
        ("Undo", "Undo your own latest change. Later changes of others stay; when they rest on it, the undo is refused with conflict and names them. An expected_revision from before their changes is accepted."),
        ("Redo", "Make the latest change again that you undid yourself. Nobody can redo after a new change was made."),
    ] {
        let mut s = spec(name, Design, what, empty());
        s.class = Some(OperationClass::ReversibleLocal);
        s.rerun_checks = vec!["ERC".into(), "DRC".into(), "MECH".into()];
        v.push(s);
    }
    // ADR-0125: every design tool but Undo and Redo, which compare with the change they turn back.
    for s in v.iter_mut().filter(|s| takes_plan(s)) {
        s.input_schema["properties"][PLANNED_AT] = json!({
            "type": "integer", "minimum": 0,
            "description": "revision whose board or sheet this call was planned on. It is accepted at a later revision when nothing it names, changes or draws over changed since, and otherwise refused with conflict and the objects that did",
        });
    }
    for s in &mut v {
        let limit = LIMITED.iter().find(|(name, _)| *name == s.name);
        if let (Some((_, seconds)), Some(props)) =
            (limit, s.input_schema["properties"].as_object_mut())
        {
            props.insert(
                "max_seconds".into(),
                json!({"type": "integer", "minimum": 1, "maximum": MAX_SECONDS, "default": seconds,
                       "description": "stop after this time and return what was finished, marked partial"}),
            );
        }
        if let (true, Some(props)) = (
            can_be_job(&s.name),
            s.input_schema["properties"].as_object_mut(),
        ) {
            props.insert(
                "wait_s".into(),
                json!({"type": "integer", "minimum": 0, "maximum": crate::jobs::MAX_WAIT,
                       "description": "answer after this time with a job_id if it still runs; omit to wait for the result"}),
            );
        }
    }
    v
}

/// The revision a call was planned at (ADR-0125).
pub(crate) const PLANNED_AT: &str = "planned_at_revision";

/// Whether a tool takes `planned_at_revision`.
pub(crate) fn takes_plan(spec: &ToolSpec) -> bool {
    spec.category == Category::Design && !TURNS_BACK.contains(&spec.name.as_str())
}

pub(crate) const TURNS_BACK: [&str; 2] = ["Undo", "Redo"];

/// Tools that stop at a time limit, with the limit in seconds when the caller sets none.
static LIMITED: [(&str, u64); 16] = [
    ("run_check", 300),
    ("run_gates", 300),
    (crate::stage::TOOL, 300),
    ("verify_routing", 300),
    ("render_board", 300),
    ("analyze_routing", 180),
    ("analyze_placement", 120),
    ("get_connectivity", 120),
    ("power_analysis", 120),
    ("thermal_analysis", 120),
    (crate::eyes::RENDER, 120),
    ("plan_fanout", 120),
    ("plan_replication", 120),
    ("analyze_length_matching", 120),
    ("design_validate", 300),
    (crate::eyes::READABILITY, 120),
];
/// Below the ten minutes a client of the app's endpoint waits for its answer.
const MAX_SECONDS: u64 = 570;

/// The time limit of this call.
fn time_limit(tool: &str, args: &Value) -> Option<u64> {
    let (_, default) = LIMITED.iter().find(|(name, _)| *name == tool)?;
    let asked = args.get("max_seconds").and_then(Value::as_u64);
    Some(asked.unwrap_or(*default).clamp(1, MAX_SECONDS))
}

/// Tools that can run as a job: the long ones, and AutoRoute.
pub(crate) fn can_be_job(tool: &str) -> bool {
    can_stop(tool) || tool == "AutoRoute"
}

/// Tools a cancelled job stops.
pub(crate) fn can_stop(tool: &str) -> bool {
    LIMITED.iter().any(|(name, _)| *name == tool)
}

/// Tools outside the reading categories that change no design either.
const READS: [&str; 20] = [
    crate::jobs::STATUS,
    crate::jobs::CANCEL,
    "design_spec_schema",
    "design_procedure",
    "design_spec_get",
    "design_validate",
    "design_iteration_log",
    "design_report",
    "rework_inspect",
    "knowledge_search",
    "knowledge_lookup",
    "knowledge_cite",
    "agent_task_status",
    "proposal_status",
    "proposal_list",
    "weft_agents",
    "weft_inbox",
    "weft_tasks",
    "weft_conflicts",
    "weft_history",
];

/// Whether the tool works on a snapshot of the last committed revision: it takes no project lock,
/// waits for nobody and keeps nobody waiting (ADR-0124). It may write records about the revision it
/// read, never the design.
pub fn reads_only(spec: &ToolSpec) -> bool {
    use Category::{Discovery, Read, Simulation, Validation};
    matches!(spec.category, Read | Validation | Simulation | Discovery)
        || READS.contains(&spec.name.as_str())
}

/// [`reads_only`], or a call that only asks what a routing run would do.
pub fn lock_free(spec: &ToolSpec, args: &Value) -> bool {
    reads_only(spec) || is_dry_run(&spec.name, args)
}

/// How a call got its turn.
#[derive(Debug, Clone, Default)]
pub struct Queued {
    pub waited: Duration,
    /// Calls ahead of this one; `None` when another process held the project and cannot tell.
    pub depth: Option<usize>,
    /// The tool and agent that held the project when this call arrived.
    pub blocked_by: Option<String>,
}

pub fn find_spec(name: &str) -> Option<ToolSpec> {
    tool_specs().into_iter().find(|t| t.name == name)
}

/// A failed call that never reached an open project.
pub fn envelope_error(
    tool: &str,
    ctx: &CallContext,
    code: ErrorCode,
    message: &str,
    details: Value,
) -> Value {
    json!({
        "ok": false,
        "tool": tool,
        "category": find_spec(tool).map(|s| s.category),
        "session": {"id": ctx.session_id, "agent": ctx.agent},
        "project": ctx.project.dir.as_ref().map(|d| json!({"dir": d, "id": ctx.project.id})),
        "error": {"code": code, "message": message, "details": with_next(code, tool, message, details)},
    })
}

fn project_echo(e: &Engine) -> Value {
    let p = e.project();
    json!({"id": p.id, "name": p.name, "dir": e.dir(), "revision": p.revision})
}

pub(crate) struct Fail(pub(crate) ErrorCode, pub(crate) String, pub(crate) Value);

pub(crate) fn fail(code: ErrorCode, msg: impl Into<String>) -> Fail {
    Fail(code, msg.into(), Value::Null)
}

/// Conflicting objects listed in a refusal.
const CONFLICTS: usize = 20;

pub(crate) fn command_error(e: &CommandError) -> Fail {
    let (code, details) = match e {
        CommandError::NotFound(_) => (ErrorCode::NotFound, Value::Null),
        CommandError::Invalid(_) => (ErrorCode::InvalidArguments, Value::Null),
        CommandError::Precondition(_) => (ErrorCode::Precondition, Value::Null),
        CommandError::StaleRevision { expected, actual } => (
            ErrorCode::StaleRevision,
            json!({"expected_revision": expected, "current_revision": actual,
                   "hint": "read what changed (get_history with since_revision), check that the call still fits and send it with the current revision"}),
        ),
        CommandError::Conflict {
            planned_at,
            actual,
            objects,
        } => (
            ErrorCode::Conflict,
            json!({"planned_at_revision": planned_at, "current_revision": actual,
                   "conflicts": objects.iter().take(CONFLICTS).collect::<Vec<_>>(),
                   "conflicts_total": objects.len(),
                   "next": format!("look at these objects, plan the part that runs into them again and send the call with expected_revision {actual} and planned_at_revision {actual}; copper that still collides stays refused")}),
        ),
        CommandError::ApprovalRequired(_) => (
            ErrorCode::ApprovalRequired,
            json!({"next": "delete only what you drew yourself, or change the object in place (Undo, MoveSymbol, SetSymbolValue, EditTrack, EditZone, ClearRouting on a net you routed). If it has to go, a person decides, in the EAK app or with `eak allow-destructive` in a terminal; you cannot do that for them"}),
        ),
        CommandError::Integrity(_) => (ErrorCode::Integrity, Value::Null),
        CommandError::Storage(_) => (ErrorCode::Storage, Value::Null),
        CommandError::NothingTo(_) => (ErrorCode::NothingToDo, Value::Null),
        CommandError::NewFindings { findings, .. } => {
            (ErrorCode::Precondition, crate::quick::refused(findings))
        }
    };
    Fail(code, e.to_string(), details)
}

fn expected_revision(args: &Value) -> Result<u64, Fail> {
    match args.get("expected_revision") {
        None | Some(Value::Null) => Err(fail(
            ErrorCode::MissingExpectedRevision,
            "design tools need expected_revision (read it from project_info)",
        )),
        Some(v) => v.as_u64().ok_or_else(|| {
            fail(
                ErrorCode::InvalidArguments,
                "expected_revision must be a non-negative integer",
            )
        }),
    }
}

/// Strip the harness-level keys before decoding command / simulation arguments.
fn command_args(args: &Value) -> Value {
    let mut m = args.as_object().cloned().unwrap_or_default();
    for k in [
        "expected_revision",
        PLANNED_AT,
        crate::intake::PLAN,
        "project_dir",
        "project_id",
    ] {
        m.remove(k);
    }
    Value::Object(m)
}

/// Dispatch one tool call against an open engine and wrap the result in the response envelope.
/// `route` is echoed ("direct" or "app"). The call is appended to the project's call log.
pub fn handle(
    engine: &mut Engine,
    ctx: &CallContext,
    route: &str,
    tool: &str,
    args: &Value,
) -> Value {
    let queued = Queued {
        depth: Some(0),
        ..Default::default()
    };
    handle_queued(engine, ctx, route, tool, args, &queued)
}

/// [`handle`] for a call that may have waited for its turn: the wait is reported and logged.
pub fn handle_queued(
    engine: &mut Engine,
    ctx: &CallContext,
    route: &str,
    tool: &str,
    args: &Value,
    queued: &Queued,
) -> Value {
    let start = Instant::now();
    let spec = find_spec(tool);
    let call_rev = engine.project().revision;
    let limit = time_limit(tool, args);
    let time = limit.map(Duration::from_secs);
    let saved = engine.dir().map(|_| engine.project().id.clone());
    let budget = crate::jobs::budget(time, saved.as_deref(), ctx.job.as_deref());
    let shelf = saved.filter(|_| spec.as_ref().is_some_and(reads_only));
    let mut call = || match &spec {
        None => Err(crate::intake::unknown_tool(tool)),
        Some(s) => match &ctx.project.id {
            Some(id) if *id != engine.project().id => Err(Fail(
                ErrorCode::ProjectMismatch,
                format!(
                    "the folder holds project {} but the call targets {id}",
                    engine.project().id
                ),
                json!({"expected_project_id": id, "actual_project_id": engine.project().id}),
            )),
            _ => crate::intake::admit(engine, ctx, s, args).and_then(|(args, resolved)| {
                let mut result = dispatch(engine, ctx, s, &args)?;
                if let (false, Some(m)) = (resolved.is_empty(), result.as_object_mut()) {
                    m.insert("resolved".into(), json!(resolved));
                }
                Ok(result)
            }),
        },
    };
    let (result, uses) = crate::cache::scoped(shelf.as_deref(), || match limit {
        // Only tools that say so in their schema are ever stopped.
        Some(_) => budget::run(&budget, call),
        None => Ok(call()),
    });
    let result = result.unwrap_or_else(|why| Ok(unfinished(tool, why, limit, &budget.phase())));
    let mut out = json!({
        "tool": tool,
        "category": spec.as_ref().map(|s| s.category),
        "route": route,
        "session": {"id": ctx.session_id, "agent": ctx.agent},
    });
    let (ok, code) = match result {
        Ok(v) => {
            out["ok"] = json!(true);
            out["result"] = v;
            (true, None)
        }
        Err(Fail(code, message, details)) => {
            let details = with_next(code, tool, &message, details);
            out["ok"] = json!(false);
            out["error"] = json!({"code": code, "message": message, "details": details});
            (false, Some(code))
        }
    };
    // Echo the project state *after* the call (a design tool moved the revision).
    out["project"] = project_echo(engine);
    if let Some(n) = engine.dir().and_then(|d| crate::weft::unread(d, ctx)) {
        out["unread_messages"] = json!(n);
    }
    // What others decided or did about this agent's work reaches it with whatever it calls next.
    if let Some(dir) = engine.dir() {
        let mut notices = crate::approval_request::untold(dir, ctx);
        notices.extend(crate::approval::untold(dir, ctx));
        if !notices.is_empty() {
            out["notices"] = json!(notices);
        }
    }
    crate::agent_task::record(engine, ctx, tool, args, &out, call_rev);
    if !uses.is_empty() {
        out["cached"] = json!(uses.iter().all(|u| u.cached));
        out["compute_ms"] = json!(uses.iter().map(|u| u.compute_ms).sum::<u64>());
        out["computed_at_ms"] = json!(uses.iter().map(|u| u.computed_at_ms).min());
    }
    let took = start.elapsed();
    out["timing"] = json!({
        "queued_ms": queued.waited.as_millis() as u64,
        "exec_ms": took.as_millis() as u64,
        "queue_depth": queued.depth,
        "blocked_by": queued.blocked_by,
    });
    log_call(engine, ctx, tool, args, ok, code, &out);
    out
}

/// The answer of a tool that was stopped: what it does not say is not a pass.
fn unfinished(tool: &str, why: Stopped, limit: Option<u64>, phase: &str) -> Value {
    json!({
        "partial": true,
        "complete": false,
        "clear": false,
        "errors": null,
        "outcome": "INCOMPLETE",
        "summary": format!("INCOMPLETE: {tool} was stopped and says nothing about the design"),
        "stopped_by": stopped_by(why),
        "stopped_in": phase,
        "max_seconds": limit,
        "covered": [],
        "not_covered": [tool],
        "next": CONTINUE,
    })
}

const CONTINUE: &str = "call it again, with a larger max_seconds if it stops in the same place: checks that were finished are kept and not repeated";

pub(crate) fn stopped_by(why: Stopped) -> &'static str {
    match why {
        Stopped::TimeLimit => "time_limit",
        Stopped::Cancelled => "cancelled",
    }
}

/// Every refusal names the call to make next.
pub(crate) fn with_next(code: ErrorCode, tool: &str, message: &str, details: Value) -> Value {
    let mut details = match details {
        Value::Null => json!({}),
        given => given,
    };
    if let Some(m) = details.as_object_mut() {
        m.entry("next")
            .or_insert_with(|| json!(crate::intake::next_call(code, tool, message)));
    }
    details
}

fn log_call(
    engine: &Engine,
    ctx: &CallContext,
    tool: &str,
    args: &Value,
    ok: bool,
    code: Option<ErrorCode>,
    out: &Value,
) {
    let Some(dir) = engine.dir() else { return };
    let checks = out
        .pointer("/result/reports")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
            .map(|x| json!({"check": x["check"], "errors": x["errors"], "warnings": x["warnings"]}))
            .collect::<Vec<_>>()
        });
    let message = out.pointer("/error/message").and_then(Value::as_str);
    let message = message.map(|m| m.chars().take(300).collect::<String>());
    let line = json!({
        "ts_ms": store::now_ms(),
        "session": ctx.session_id,
        "agent": ctx.agent,
        "tool": tool,
        "ok": ok,
        "error": code,
        "revision": engine.project().revision,
        "op_id": out.pointer("/result/op_id"),
        "revision_before": out.pointer("/result/revision_before"),
        "revision_after": out.pointer("/result/revision_after"),
        "checks": checks,
        // Recognises the same call sent again after a refusal (ADR-0125).
        "call_sha256": crate::intake::fingerprint(tool, args),
        "planned_at": crate::intake::planned_at(args),
        // `ms` is the time of the work alone, like `exec_ms`; waiting is `queued_ms`.
        "ms": out["timing"]["exec_ms"],
        "exec_ms": out["timing"]["exec_ms"],
        "queued_ms": out["timing"]["queued_ms"],
        "queue_depth": out["timing"]["queue_depth"],
        "blocked_by": out["timing"]["blocked_by"],
        "cached": out["cached"],
        "partial": out.pointer("/result/partial"),
        "error_message": message,
        "unused_cache": out.pointer("/result/unused_cache"),
        // Tells equal calls from different ones without writing down what was sent.
        "args_sha256": crate::design::fingerprint(args),
    });
    let res = store::append_line(&dir.join(CALL_LOG), &line.to_string());
    if let Err(e) = res {
        eprintln!("eak-harness: call log not written: {e}");
    }
}

fn dispatch(
    engine: &mut Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    args: &Value,
) -> Result<Value, Fail> {
    if ctx.apply_mode == ApplyMode::Propose {
        if let Some(r) = propose_mode(engine, ctx, spec, args) {
            return r;
        }
    }
    match spec.category {
        Category::Design => design(engine, ctx, spec, args),
        Category::Validation if spec.name == "run_gates" => run_gates(engine, args),
        Category::Validation if spec.name == crate::eyes::READABILITY => {
            crate::eyes::readability(engine, args)
        }
        Category::Validation => run_check(engine, args),
        Category::Manufacturing => export(engine, args),
        Category::Simulation => simulation(engine, &spec.name, args),
        Category::Read if crate::eyes::draws(&spec.name) => {
            crate::eyes::draw(&spec.name, engine.project(), engine.dir(), None, args)
        }
        Category::Read if spec.name == crate::kicad_export::EXPORT => {
            crate::kicad_export::export(engine.project(), engine.dir(), None)
        }
        Category::Read if spec.name == crate::approval_request::STATUS_TOOL => {
            crate::approval_request::status(engine, ctx, args)
        }
        Category::Read => read(engine, &spec.name, args),
        Category::Flow => crate::design::dispatch(engine, ctx, &spec.name, args),
        Category::Rework => crate::rework::dispatch(engine, ctx, &spec.name, args),
        Category::Knowledge => crate::knowledge::dispatch(engine, &spec.name, args),
        Category::Task if spec.name == "save_checkpoint" => save_checkpoint(engine, ctx, args),
        Category::Task if [crate::jobs::STATUS, crate::jobs::CANCEL].contains(&&*spec.name) => {
            let saved = engine.dir().map(|_| engine.project().id.as_str());
            crate::jobs::dispatch(saved, &spec.name, args)
        }
        Category::Task => crate::agent_task::dispatch(engine, ctx, &spec.name, args),
        Category::Proposal => crate::proposal::dispatch(engine, ctx, &spec.name, args),
        Category::Weft => crate::weft::dispatch(engine, ctx, &spec.name, args),
        // `route` answers these; here the project is held, and a wait would hold it too.
        Category::Agent => Err(fail(
            ErrorCode::Precondition,
            format!(
                "{} does not run against a project: call it with `eak` or through eak-mcp",
                spec.name
            ),
        )),
        // Discovery needs no project, but a client that sends its project context (the MCP
        // server, any app-endpoint client) must still get an answer rather than a refusal.
        Category::Discovery => discovery(&spec.name, args),
        Category::Project => Err(fail(
            ErrorCode::InvalidArguments,
            format!("{} does not run against an open project", spec.name),
        )),
    }
}

/// Propose mode (ADR-0051): the calls that act differently, or `None` for the rest.
/// * design tools add a step to the session's proposal instead of executing; Undo/Redo, which
///   would change the project, are refused;
/// * `design_apply` adds its plan to the proposal (in `design`); `rework_apply` is refused
///   (rework has its own human approval and per-repair readback);
/// * reads, checks and simulation run on a copy with the session's open proposal applied, so
///   the agent sees its own pending edits; such checks store no evidence (the copy is not a
///   revision).
fn propose_mode(
    engine: &mut Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    args: &Value,
) -> Option<Result<Value, Fail>> {
    match spec.category {
        // Nothing to propose: answered for what the session sees.
        Category::Design if is_dry_run(&spec.name, args) => {
            let (mut view, _) = crate::proposal::session_view(engine, ctx)?;
            let mut args = args.clone();
            args["expected_revision"] = json!(view.project().revision);
            Some(design(&mut view, ctx, spec, &args))
        }
        Category::Design => Some(propose_design(engine, ctx, spec, args)),
        Category::Rework if spec.name == "rework_apply" => Some(Err(Fail(
            ErrorCode::Precondition,
            "rework_apply is not available in propose mode: start the session without --propose (rework plans need their own human approval)".into(),
            json!({"apply_mode": "propose"}),
        ))),
        // Project records (identity, history, the stored spec behind intel_*) stay the project's.
        Category::Read
            if [
                "project_info",
                "get_history",
                crate::stage::TOOL,
                crate::approval_request::STATUS_TOOL,
            ]
            .contains(&spec.name.as_str())
                || spec.name.starts_with("intel_") =>
        {
            None
        }
        Category::Read | Category::Validation | Category::Simulation => {
            let (mut view, id) = crate::proposal::session_view(engine, ctx)?;
            let mut r = match spec.category {
                // The copy has no folder: the render goes to the project's output area.
                Category::Read if crate::eyes::draws(&spec.name) => {
                    let (p, dir) = (view.project(), engine.dir());
                    crate::eyes::draw(&spec.name, p, dir, Some(&id), args)
                }
                Category::Read if spec.name == crate::kicad_export::EXPORT => {
                    crate::kicad_export::export(view.project(), engine.dir(), Some(&id))
                }
                Category::Read => read(&view, &spec.name, args),
                Category::Validation if spec.name == "run_gates" => run_gates(&mut view, args),
                Category::Validation if spec.name == crate::eyes::READABILITY => {
                    crate::eyes::readability(&mut view, args)
                }
                Category::Validation => run_check(&mut view, args),
                _ => simulation(&mut view, &spec.name, args),
            };
            if let Ok(Value::Object(m)) = &mut r {
                m.insert(
                    "proposal_view".into(),
                    json!({"proposal_id": id, "base_revision": engine.project().revision,
                           "note": "computed on a copy with this session's open proposal applied; the project itself is unchanged and no evidence was stored"}),
                );
            }
            Some(r)
        }
        _ => None,
    }
}

fn build_ses_batch_command(args: &Value) -> Result<(eak_runtime::Command, Vec<String>), Fail> {
    let ses_text = if let Some(s) = args.get("ses_text").and_then(Value::as_str) {
        s.to_string()
    } else if let Some(p) = args.get("path").and_then(Value::as_str) {
        std::fs::read_to_string(p)
            .map_err(|e| fail(ErrorCode::InvalidArguments, format!("read {p}: {e}")))?
    } else {
        return Err(fail(
            ErrorCode::InvalidArguments,
            "import_ses requires either path or ses_text",
        ));
    };
    let parsed = eak_engineering::specctra::parse_ses(&ses_text)
        .map_err(|e| fail(ErrorCode::InvalidArguments, e.to_string()))?;
    let mut commands = Vec::with_capacity(parsed.tracks.len() + parsed.vias.len());
    for t in parsed.tracks {
        commands.push(eak_runtime::Command::AddTrack {
            layer: t.layer,
            a: t.a,
            b: t.b,
            width: Some(t.width),
            net: t.net,
            arc_deg: None,
        });
    }
    for v in parsed.vias {
        commands.push(eak_runtime::Command::AddVia {
            position: v.position,
            net: v.net,
            drill: None,
            diameter: None,
            from: None,
            to: None,
        });
    }
    if commands.is_empty() {
        return Err(fail(
            ErrorCode::InvalidArguments,
            "Specctra .ses session contained no routable tracks or vias",
        ));
    }
    Ok((
        eak_runtime::Command::Batch {
            commands,
            label: Some(format!("Import Specctra .ses ({})", parsed.session_name)),
            reject_if_new: vec![],
        },
        parsed.unmapped_layers,
    ))
}

/// The command of a design tool that reads files, with fields to add to the tool's result.
/// `None`: the tool is a plain typed command.
fn file_import(
    engine: &Engine,
    name: &str,
    args: &Value,
) -> Result<Option<(eak_runtime::Command, Value)>, Fail> {
    if name == crate::parts::IMPORT {
        let built = crate::parts::build(args, engine.project(), engine.dir());
        let (command, notes) = built.map_err(|e| taken_since(engine, args, e))?;
        return Ok(Some((command, json!({"import": notes}))));
    }
    if name == crate::make_part::MAKE {
        let built = crate::make_part::build(args, engine.project());
        let (command, notes) = built.map_err(|e| taken_since(engine, args, e))?;
        return Ok(Some((command, json!({"part": notes}))));
    }
    if name == "import_ses" {
        let (command, unmapped) = build_ses_batch_command(args)?;
        let extra = if unmapped.is_empty() {
            json!({})
        } else {
            json!({"unmapped_layers": unmapped})
        };
        return Ok(Some((command, extra)));
    }
    Ok(None)
}

/// A part name that was free when the call was planned and that somebody has taken since is a
/// conflict, not a mistake in the arguments.
fn taken_since(engine: &Engine, args: &Value, e: Fail) -> Fail {
    let planned = match crate::intake::plan_of(args) {
        Some(p) => Some(p.made_at),
        None => crate::intake::planned_at(args),
    };
    let (Some(id), Some(planned)) = (e.2["component_id"].as_str(), planned) else {
        return e;
    };
    let Some((revision, actor)) = engine.part_changed_since(planned, id) else {
        return e;
    };
    let now = engine.project().revision;
    Fail(
        ErrorCode::Conflict,
        format!("conflict: part {id} was added at revision {revision} by {actor}, after this call was planned at revision {planned}: use that part (get_component), choose another component_id or pass replace=true"),
        json!({"planned_at_revision": planned, "current_revision": now, "conflicts_total": 1,
               "conflicts": [{"kind": "part", "id": id, "revision": revision, "actor": actor}],
               "next": format!("get_component {{\"component_id\":{}}}", json!(id))}),
    )
}

/// Adds the fields of `extra` to a tool result.
pub(crate) fn add_fields(v: &mut Value, extra: Value) {
    if let Value::Object(fields) = extra {
        for (k, field) in fields {
            v[k] = field;
        }
    }
}

fn propose_design(
    engine: &mut Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    args: &Value,
) -> Result<Value, Fail> {
    let expected = expected_revision(args)?;
    if spec.name == "Undo" || spec.name == "Redo" {
        return Err(Fail(
            ErrorCode::Precondition,
            format!("{} would change the project; in propose mode drop the proposal with proposal_discard instead", spec.name),
            json!({"apply_mode": "propose"}),
        ));
    }
    let (mut command, extra) = match file_import(engine, &spec.name, args)? {
        Some(import) => import,
        None => (
            decode_command(
                crate::circuit_block::command_name(&spec.name),
                &command_args(args),
            )
            .map_err(|e| fail(ErrorCode::InvalidArguments, e))?,
            Value::Null,
        ),
    };
    // The same stage gates as in standing mode guard a proposed step (ADR-0083, ADR-0122).
    let held = crate::stage::guard(engine, ctx, &mut command)?;
    // Planned on what the session sees: the project with its own open proposal applied.
    let is_block = matches!(command, eak_runtime::Command::AddCircuitBlock { .. });
    let plan = is_block.then(|| {
        let view = crate::proposal::session_view(engine, ctx);
        let before = view.as_ref().map_or(engine.project(), |(e, _)| e.project());
        eak_runtime::plan_circuit_block(before, &command)
    });
    let mut v = crate::proposal::propose(engine, ctx, &spec.name, command, expected)?;
    if let Some(Some(Ok(plan))) = plan {
        v["circuit_block"] = crate::circuit_block::report(&plan, &v["created"]);
    }
    v["rerun_checks"] = json!(spec.rerun_checks);
    if !held.is_null() {
        v["held"] = held;
    }
    add_fields(&mut v, extra);
    Ok(v)
}

/// Result of a discovery tool; none of them reads a project.
pub(crate) fn discovery(tool: &str, args: &Value) -> Result<Value, Fail> {
    Ok(match tool {
        "guide" if args.get("topic") == Some(&json!("playbook")) => {
            json!({"markdown": eak_intelligence::playbook::PLAYBOOK})
        }
        "guide" => json!({"markdown": crate::GUIDE}),
        "design_spec_schema" => crate::design::spec_schema(),
        "design_procedure" => crate::design::procedure(),
        crate::listing::FIND | crate::listing::DESCRIBE | crate::listing::CALL => {
            return crate::listing::dispatch(tool, args)
        }
        _ if args.get("full") == Some(&json!(true)) => list_tools_json(),
        _ => crate::listing::compact(),
    })
}

/// Whether a call only asks what `AutoRoute`, `StitchZones` or `ReplicateLayout` would do: it needs
/// no lock and no open gate.
pub(crate) fn is_dry_run(tool: &str, args: &Value) -> bool {
    ["AutoRoute", "StitchZones", "ReplicateLayout"].contains(&tool)
        && args.get("dry_run") == Some(&json!(true))
}

fn design(
    engine: &mut Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    args: &Value,
) -> Result<Value, Fail> {
    let expected = expected_revision(args)?;
    let actor = Actor::agent_in_session(&ctx.agent, &ctx.session_id);
    // The checks before the edit are run last before it: a refusal must not wait for them.
    let mut plan = None;
    let mut extra = Value::Null;
    let mut held = Value::Null;
    let mut permission = Value::Null;
    let (watch, resp) = match spec.name.as_str() {
        "Undo" => (
            Some(Watch::new(engine.project())),
            engine.undo_own(expected, &actor),
        ),
        "Redo" => (
            Some(Watch::new(engine.project())),
            engine.redo_own(expected, &actor),
        ),
        name => {
            let mut command = match file_import(engine, name, args)? {
                Some((command, fields)) => {
                    extra = fields;
                    command
                }
                None => decode_command(
                    crate::circuit_block::command_name(name),
                    &command_args(args),
                )
                .map_err(|e| fail(ErrorCode::InvalidArguments, e))?,
            };
            // ADR-0083: PCB synchronisation needs a verified schematic, or a person's waiver.
            // ADR-0122: a routing run is narrowed to what the routing gate lets through.
            held = crate::stage::guard(engine, ctx, &mut command)?;
            let admission = crate::approval::admit(engine, ctx, &command)?;
            plan = eak_runtime::plan_circuit_block(engine.project(), &command);
            let before = (!command.is_dry_run()).then(|| Watch::new(engine.project()));
            let request = CommandRequest {
                expected_revision: expected,
                actor,
                command,
                approval: Some(Approval {
                    approved_by: admission.approved_by(ctx),
                    max_class: admission.max_class,
                    note: "standing approval of the user who started this agent session through the EAK harness".into(),
                }),
            };
            let resp = engine.execute_planned(request, crate::intake::plan_of(args));
            permission = admission.settle(engine, ctx, &resp);
            (before, resp)
        }
    };
    if let Some(e) = &resp.error {
        let mut f = command_error(e);
        if f.2.is_null() {
            f.2 = json!({"op_id": resp.op_id, "revision": resp.revision_before});
        }
        if !held.is_null() {
            f.2["held"] = held;
        }
        return Err(f);
    }
    let mut v =
        serde_json::to_value(&resp).map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
    let Some(watch) = watch else {
        if !held.is_null() {
            v["held"] = held;
        }
        return Ok(v);
    };
    v["rerun_checks"] = json!(spec.rerun_checks);
    if let Some(p) = crate::intake::plan_of(args).filter(|p| p.made_at < resp.revision_before) {
        // Compared with the changes made since, and nothing stood in the way.
        v[PLANNED_AT] = json!(p.made_at);
    }
    if let Some(Ok(plan)) = plan {
        v["circuit_block"] = crate::circuit_block::report(&plan, &v["created"]);
    }
    let made = watch.connections(engine, &spec.name, &resp.created);
    if let (false, Some(w)) = (made.is_empty(), v["warnings"].as_array_mut()) {
        w.extend(made.into_iter().map(Value::from));
    }
    crate::intake::shorten(&mut v);
    v["delta"] = watch.delta(engine);
    if !held.is_null() {
        v["held"] = held;
    }
    add_fields(&mut v, extra);
    add_fields(&mut v, permission);
    Ok(v)
}

/// `save_checkpoint`: a named snapshot. Restoring one stays with the person.
fn save_checkpoint(engine: &mut Engine, ctx: &CallContext, args: &Value) -> Result<Value, Fail> {
    let name = args.get("name").and_then(Value::as_str).unwrap_or("");
    let name = name.trim();
    if name.is_empty() || name.len() > 60 {
        let msg = "name is required, at most 60 characters";
        return Err(fail(ErrorCode::InvalidArguments, msg));
    }
    let actor = Actor::agent_in_session(&ctx.agent, &ctx.session_id);
    let id = engine
        .create_checkpoint_as(name, &actor)
        .map_err(|e| fail(ErrorCode::Storage, e))?;
    Ok(json!({"checkpoint": id, "revision": engine.project().revision}))
}

const CHECKS: [&str; 4] = ["erc", "drc", "mech", "dfm"];

fn report_of(check: &str, p: &Project) -> eak_validation::Report {
    budget::phase(check);
    match check {
        "erc" => eak_validation::erc::run(p),
        "drc" => eak_validation::drc::run(p),
        "mech" => eak_validation::mech::run(p),
        _ => eak_validation::dfm::run(p, &crate::flow::profile(p)),
    }
}

pub(crate) fn all_reports(p: &Project) -> Vec<eak_validation::Report> {
    CHECKS.iter().map(|c| report_of(c, p)).collect()
}

/// The tool `run_check`: a whole check, or the part of the DRC that was asked for.
fn run_check(engine: &mut Engine, args: &Value) -> Result<Value, Fail> {
    if let Some(partial) = crate::quick::partial_check(engine, args)? {
        return Ok(partial);
    }
    let check = args.get("check").and_then(Value::as_str).unwrap_or("");
    run_checks(engine, check, args)
}

/// Runs the checks, stores the whole reports as evidence and returns what `args` asks to see.
pub(crate) fn run_checks(engine: &mut Engine, check: &str, args: &Value) -> Result<Value, Fail> {
    let query = Query::from_args(args).map_err(|e| fail(ErrorCode::InvalidArguments, e))?;
    let p = engine.project();
    let wanted: Vec<&str> = CHECKS
        .into_iter()
        .filter(|c| check == "all" || check == *c)
        .collect();
    if wanted.is_empty() {
        return Err(fail(
            ErrorCode::InvalidArguments,
            format!("check must be erc, drc, mech, dfm or all, got {check:?}"),
        ));
    }
    // The DRC is the long one: it goes last, so a time limit still leaves the others.
    let mut order = wanted.clone();
    order.sort_by_key(|c| *c == "drc");
    let mut done = BTreeMap::new();
    let mut stopped = None;
    for c in order {
        match budget::part(|| report_of(c, p)) {
            Ok(r) => {
                done.insert(c, r);
            }
            Err(why) => stopped = stopped.or(Some(why)),
        }
    }
    let missing: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|c| !done.contains_key(c))
        .collect();
    let mut reports: Vec<_> = wanted.iter().filter_map(|c| done.remove(c)).collect();
    crate::provenance::annotate(engine.dir(), engine.project(), &mut reports);
    if stopped.is_none() {
        known_filters(&reports, &query)?;
    }
    let mut out = vec![];
    for r in &reports {
        let path = match engine.dir() {
            Some(_) => {
                let json = serde_json::to_string_pretty(r)
                    .map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
                Some(engine.save_evidence(&r.check, &json).ok_or_else(|| {
                    fail(
                        ErrorCode::Storage,
                        format!("{} ran but its evidence could not be saved", r.check),
                    )
                })?)
            }
            None => None,
        };
        let mut v = digest::report(r, &query);
        v["evidence_path"] = json!(path);
        out.push(v);
    }
    let errors: usize = reports.iter().map(|r| r.errors).sum();
    let warnings: usize = reports.iter().map(|r| r.warnings).sum();
    let not_checked: Vec<Value> = reports.iter().flat_map(crate::flow::not_checked).collect();
    if let Some(why) = stopped {
        let covered: Vec<&str> = reports.iter().map(|r| r.check.as_str()).collect();
        return Ok(json!({
            "partial": true,
            "complete": false,
            "revision": engine.project().revision,
            "summary": format!(
                "INCOMPLETE: {} did not finish; {errors} error(s) and {warnings} warning(s) so far. Not a pass",
                missing.join(", ")
            ),
            "stopped_by": stopped_by(why),
            "covered": covered,
            "not_covered": missing,
            "not_checked": not_checked,
            "errors": null,
            "errors_so_far": errors,
            "warnings_so_far": warnings,
            "reports": out,
            "next": CONTINUE,
        }));
    }
    Ok(json!({
        "revision": engine.project().revision,
        "summary": crate::flow::headline(errors, warnings, not_checked.len()),
        "not_checked": not_checked,
        "errors": errors,
        "warnings": warnings,
        "reports": out,
        "note": "deterministic checks from eak-validation; no errors in implemented checks does not prove the design correct (see not_implemented and limitations)",
    }))
}

/// A filter that names nothing in these reports is a mistake, not an empty result.
pub(crate) fn known_filters(reports: &[eak_validation::Report], q: &Query) -> Result<(), Fail> {
    let known = |id: &String| reports.iter().any(|r| r.rules.iter().any(|x| x.id == *id));
    let unknown = q.rules.iter().chain(&q.not_evaluated).find(|id| !known(id));
    if let Some(id) = unknown {
        let checks: Vec<&str> = reports.iter().map(|r| r.check.as_str()).collect();
        return Err(fail(
            ErrorCode::InvalidArguments,
            format!("no rule {id} in {}", checks.join(", ")),
        ));
    }
    let mut causes = reports.iter().flat_map(|r| &r.causes);
    match &q.cause {
        Some(id) if !causes.any(|c| c.id.eq_ignore_ascii_case(id)) => Err(fail(
            ErrorCode::NotFound,
            format!("no cause {id} at this revision: its findings are fixed, or it belongs to another check"),
        )),
        _ => Ok(()),
    }
}

fn run_gates(engine: &mut Engine, args: &Value) -> Result<Value, Fail> {
    let r = crate::engineering::run_gates(engine.project(), args)
        .map_err(|e| fail(ErrorCode::InvalidArguments, e))?;
    let json =
        serde_json::to_string_pretty(&r).map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
    let path = match engine.dir() {
        Some(_) => Some(engine.save_evidence("GATES", &json).ok_or_else(|| {
            fail(
                ErrorCode::Storage,
                "gates ran but their evidence could not be saved",
            )
        })?),
        None => None,
    };
    let mut v = serde_json::to_value(&r).map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
    v["evidence_path"] = json!(path);
    let mut states: BTreeMap<String, usize> = BTreeMap::new();
    for g in &r.gates {
        let state = json!(g.state).as_str().unwrap_or("?").to_string();
        *states.entry(state).or_default() += 1;
    }
    v["states"] = json!(states);
    v["routing_waivers"] = json!(crate::stage::routing_waivers(
        engine.dir(),
        engine.project()
    ));
    Ok(v)
}

/// Folder of a package under `output/`. A draft says so in the path of every file (ADR-0104).
pub(crate) fn package_folder(revision: u64, clear: bool) -> String {
    match clear {
        true => format!("rev-{revision}"),
        false => format!("rev-{revision}-DRAFT-not-for-fabrication"),
    }
}

/// Gerber files leave the project without the report that says they are wrong, so a board with an
/// error gets none, draft or not.
fn no_files_for_a_failing_board(reports: &[eak_validation::Report]) -> Result<(), Fail> {
    let failing: Vec<String> = reports
        .iter()
        .filter(|r| r.errors > 0)
        .map(|r| format!("{} {} error(s)", r.check, r.errors))
        .collect();
    if failing.is_empty() {
        return Ok(());
    }
    Err(Fail(
        ErrorCode::Precondition,
        format!(
            "export refused: {}. No fabrication file is written for a failing board, not even as a draft",
            failing.join(", ")
        ),
        json!({"gate": "release", "failing": failing,
               "next": "design_stage {} names the first error to fix; render_board {} makes pictures to discuss the board"}),
    ))
}

fn export(engine: &mut Engine, args: &Value) -> Result<Value, Fail> {
    if let Some(v) = args.get("expected_revision").filter(|v| !v.is_null()) {
        let expected = v.as_u64().ok_or_else(|| {
            fail(
                ErrorCode::InvalidArguments,
                "expected_revision must be a non-negative integer",
            )
        })?;
        let actual = engine.project().revision;
        if expected != actual {
            return Err(command_error(&CommandError::StaleRevision {
                expected,
                actual,
            }));
        }
    }
    match args.get("draft") {
        None | Some(Value::Null | Value::Bool(true)) => {}
        Some(Value::Bool(false)) => crate::stage::release_guard(engine)?,
        Some(_) => {
            let msg = "draft must be true or false";
            return Err(fail(ErrorCode::InvalidArguments, msg));
        }
    }
    let dir = engine
        .dir()
        .ok_or_else(|| {
            fail(
                ErrorCode::Precondition,
                "export needs a saved project folder",
            )
        })?
        .to_path_buf();
    let reports = all_reports(engine.project());
    no_files_for_a_failing_board(&reports)?;
    for r in &reports {
        let json = serde_json::to_string_pretty(r)
            .map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
        engine.save_evidence(&r.check, &json).ok_or_else(|| {
            fail(
                ErrorCode::Storage,
                format!("{} evidence could not be saved", r.check),
            )
        })?;
    }
    let out = dir.join("output").join(package_folder(
        engine.project().revision,
        crate::flow::release(engine).clear,
    ));
    let refs: Vec<&eak_validation::Report> = reports.iter().collect();
    let waivers = crate::stage::routing_waivers(engine.dir(), engine.project());
    let p = engine.project();
    let manifest = eak_manufacturing::compile_with_waivers(p, &refs, &waivers, &out)
        .map_err(|e| fail(ErrorCode::ExportFailed, e))?;
    let consistency = eak_manufacturing::readback::consistency(&out)
        .map_err(|e| fail(ErrorCode::ExportFailed, e))?;
    let draft = !manifest.blocking_reasons.is_empty();
    let summary = match draft {
        true => format!(
            "DRAFT, NOT for fabrication: {} reason(s), first: {}",
            manifest.blocking_reasons.len(),
            manifest.blocking_reasons[0]
        ),
        false => "Release candidate: the automated checks passed for this revision; engineering and fabricator review are still required".into(),
    };
    Ok(json!({
        "revision": engine.project().revision,
        "status": manifest.status,
        "draft": draft,
        "summary": summary,
        "draft_because": manifest.blocking_reasons.iter().take(20).collect::<Vec<_>>(),
        "out_dir": out,
        "manifest": manifest,
        "consistency": consistency,
        "checks": reports.iter().map(|r| json!({"check": r.check, "errors": r.errors, "warnings": r.warnings})).collect::<Vec<_>>(),
    }))
}

fn simulation(engine: &mut Engine, name: &str, args: &Value) -> Result<Value, Fail> {
    let p = engine.project();
    if name == "simulation_status" {
        return Ok(json!({
            "revision": p.revision,
            "ngspice": eak_simulation::probe(),
            "circuit": eak_simulation::describe(p),
            "scope": eak_simulation::scope(),
        }));
    }
    let req: eak_simulation::SimRequest =
        serde_json::from_value(command_args(args)).map_err(|e| {
            fail(
                ErrorCode::InvalidArguments,
                format!("simulation request: {e}"),
            )
        })?;
    let status = eak_simulation::probe();
    if !status.available {
        return Err(Fail(
            ErrorCode::SimulatorUnavailable,
            status
                .message
                .clone()
                .unwrap_or_else(|| "ngspice is not installed".into()),
            json!({"ngspice": status}),
        ));
    }
    let r = eak_simulation::run(p, &req)
        .map_err(|e| fail(ErrorCode::SimulationFailed, e.to_string()))?;
    // ADR-0094: bound to the revision and input, labelled an engineering aid, kept as evidence.
    let mut out = json!({
        "revision": p.revision,
        "input_sha256": eak_validation::report::project_hash(p),
        "label": "engineering_aid",
        "evidence_status": eak_simulation::scope().evidence_status,
        "simulation": r,
    });
    let saved = serde_json::to_string_pretty(&out)
        .ok()
        .and_then(|j| engine.save_evidence("SIMULATION", &j));
    out["evidence_path"] = json!(saved);
    Ok(out)
}

pub(crate) const UNITS: &str =
    "lengths are integer nanometres (1 mm = 1000000); x points right and y points up";
/// Which way the board's axes run, and where that changes (ADR-0130).
const AXES: &str = "seen from the top side, x points right and y points up, for every object on either side; rotation is counter-clockwise. Gerber, drill, placement, DSN and STEP files keep that. Pictures (SVG, PNG) count y downwards, a bottom view is mirrored left to right, and KiCad files measure y downwards; EAK converts them on import and export";

fn read(engine: &Engine, name: &str, args: &Value) -> Result<Value, Fail> {
    let p = engine.project();
    match name {
        "project_info" => Ok(json!({
            "id": p.id,
            "name": p.name,
            "dir": engine.dir(),
            "unused_cache": engine.dir().and_then(crate::cache::old_folder),
            "revision": p.revision,
            "can_undo": engine.can_undo(),
            "can_redo": engine.can_redo(),
            "blocked": engine.blocked_reason(),
            "sheets": sheets(p),
            "counts": {
                "sheets": p.schematic.sheets.len(),
                "symbols": p.schematic.symbols.len(),
                "wires": p.schematic.wires.len(),
                "labels": p.schematic.labels.len(),
                "footprints": p.pcb.footprints.len(),
                "tracks": p.pcb.tracks.len(),
                "vias": p.pcb.vias.len(),
                "zones": p.pcb.zones.len(),
                "board_outline_points": p.pcb.board.outline.len(),
            },
            "units": UNITS,
        })),
        crate::stage::TOOL => {
            let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
            Ok(crate::stage::status(engine, full))
        }
        "list_symbols" => Ok(list_symbols(p)),
        "get_component" => {
            let id = args
                .get("component_id")
                .and_then(Value::as_str)
                .ok_or_else(|| fail(ErrorCode::InvalidArguments, "component_id is required"))?;
            let (def, in_project) = match p.library.get(id) {
                Some(d) => (d.clone(), true),
                None => {
                    let known = eak_core::builtin::components();
                    let found = known.into_iter().find(|d| d.id == id);
                    let missing = || {
                        let why = eak_intelligence::tools::parts::no_part(p, id);
                        fail(ErrorCode::NotFound, why)
                    };
                    (found.ok_or_else(missing)?, false)
                }
            };
            Ok(
                json!({"revision": p.revision, "in_project": in_project, "component": def, "units": UNITS}),
            )
        }
        "validate_component_definition" => {
            let raw = args
                .get("definition")
                .cloned()
                .ok_or_else(|| fail(ErrorCode::InvalidArguments, "definition is required"))?;
            let def: eak_core::ComponentDef = serde_json::from_value(raw).map_err(|e| {
                fail(
                    ErrorCode::InvalidArguments,
                    format!("invalid ComponentDef: {e}"),
                )
            })?;
            let structural_problems = def.validate();
            let pinmap_report = eak_core::pinmap::check_component(&def);
            let land = eak_core::land_check::check(&def);
            // null when nothing is wrong but something could not be checked: unknown is not valid.
            let valid = if structural_problems.is_empty() && !pinmap_report.blocking() {
                land.valid()
            } else {
                Some(false)
            };
            Ok(json!({
                "valid": valid,
                "verdict": land.verdict,
                "land_pattern_checks": land.checks,
                "component_id": def.id,
                "structural_problems": structural_problems,
                "pinmap_blocking": pinmap_report.blocking(),
                "pinmap_messages": pinmap_report.messages(),
                "requires_review": !def.is_reviewed(),
            }))
        }
        "list_footprints" => Ok(list_footprints(p)),
        "get_board" => Ok(json!({
            "revision": p.revision,
            "outline": p.pcb.board.outline,
            "stackup": p.pcb.board.stackup,
            "tracks": p.pcb.tracks.values().collect::<Vec<_>>(),
            "vias": p.pcb.vias.values().collect::<Vec<_>>(),
            "zones": p.pcb.zones.values().collect::<Vec<_>>(),
            "floor_zones": p.pcb.floor_zones.values().collect::<Vec<_>>(),
            "constraints": p.constraints,
            "units": UNITS,
            "axes": AXES,
        })),
        "get_connectivity" => {
            let c: eak_engineering::copper::Connectivity =
                memo::result(name, "", p, || eak_engineering::copper::analyse(p));
            let mut v =
                serde_json::to_value(&c).map_err(|e| fail(ErrorCode::Internal, e.to_string()))?;
            v["revision"] = json!(p.revision);
            v["unrouted_connections"] = json!(c.ratsnest.len());
            Ok(v)
        }
        "get_history" => Ok(history(
            engine,
            args.get("since_revision")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        )),
        "calc_copper_trace_width" => {
            crate::engineering::trace_width(args).map_err(|e| fail(ErrorCode::InvalidArguments, e))
        }
        "calc_copper_voltage_drop" => {
            crate::engineering::voltage_drop(args).map_err(|e| fail(ErrorCode::InvalidArguments, e))
        }
        "spacing_tables" => {
            let sets = eak_validation::tables::datasets();
            let problems: Vec<String> = sets
                .iter()
                .flat_map(eak_validation::tables::validate)
                .collect();
            Ok(json!({"datasets": sets, "loader_problems": problems, "compliance_claim": false}))
        }
        "thermal_analysis" => serde_json::to_value(eak_validation::thermal::analyse(p))
            .map_err(|e| fail(ErrorCode::Internal, e.to_string())),
        "fab_profile" => {
            let fab = eak_validation::dfm::default_profile(p);
            Ok(
                json!({"sha256": fab.sha256(), "problems": fab.problems(), "verified": fab.verified, "profile": fab}),
            )
        }
        "power_analysis" => memo::result(name, "", p, || crate::engineering::power_analysis(p))
            .map_err(|e| fail(ErrorCode::Internal, e)),
        "export_dsn" => {
            let dsn = eak_engineering::specctra::export_dsn(p)
                .map_err(|e| fail(ErrorCode::Precondition, e.to_string()))?;
            let written_path = if let Some(out_path) = args.get("output").and_then(Value::as_str) {
                std::fs::write(out_path, &dsn)
                    .map_err(|e| fail(ErrorCode::Storage, format!("write {out_path}: {e}")))?;
                Some(out_path.to_string())
            } else {
                None
            };
            Ok(json!({
                "revision": p.revision,
                "dsn": dsn,
                "written_path": written_path,
            }))
        }
        "search_parts" => {
            let found = readonly::run("search_parts", args, p);
            let found = found.unwrap_or_else(|| Err("search_parts is not in this build".into()));
            let mut found = found.map_err(|e| fail(ErrorCode::InvalidArguments, e))?;
            crate::kicad_stock::extend_search(&mut found, args);
            Ok(found)
        }
        n if n.starts_with("intel_") => {
            crate::intel::read(engine, n, args).map_err(|e| fail(ErrorCode::InvalidArguments, e))
        }
        other => match readonly::run(other, args, p) {
            Some(r) => r.map_err(|e| fail(ErrorCode::InvalidArguments, e)),
            None => Err(fail(
                ErrorCode::UnknownTool,
                format!("no read tool named {other}"),
            )),
        },
    }
}

/// Sheet ids and names in sheet order: what a command's `sheet_id` takes.
fn sheets(p: &Project) -> Value {
    p.sheets_in_order()
        .iter()
        .map(|s| json!({"id": s.id, "name": s.name}))
        .collect()
}

fn list_symbols(p: &Project) -> Value {
    let nl = netlist::build(p);
    let served = eak_engineering::decoupling::served_pins(p, &nl);
    let symbols: Vec<Value> = p
        .schematic
        .symbols
        .values()
        .map(|s| {
            let pins: Vec<Value> = p
                .library
                .get(&s.component_id)
                .map(|d| {
                    d.symbol
                        .pins
                        .iter()
                        .map(|pin| {
                            json!({
                                "number": pin.number,
                                "name": pin.name,
                                "type": s.pin_type(pin),
                                "declared_use": s.pin_uses.get(&pin.number),
                                "position": p.pin_position(s, &pin.number),
                                "net": nl.pin_net.get(&(s.id.clone(), pin.number.clone())),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "id": s.id, "refdes": s.refdes, "value": s.value,
                "component_id": s.component_id, "sheet_id": s.sheet_id,
                "position": s.position, "rotation": s.rotation, "pins": pins,
                "serves": served.get(&s.id), "tolerance_pct": s.tolerance_pct,
                "converter_output": s.converter_output,
            })
        })
        .collect();
    json!({"revision": p.revision, "sheets": sheets(p), "symbols": symbols, "units": UNITS})
}

fn list_footprints(p: &Project) -> Value {
    let fps: Vec<Value> = p
        .pcb
        .footprints
        .values()
        .map(|f| {
            let pads: Vec<Value> = p
                .library
                .get(&f.component_id)
                .map(|d| {
                    d.footprint
                        .pads
                        .iter()
                        .map(|pad| {
                            json!({
                                "number": pad.number, "kind": pad.kind, "shape": pad.shape,
                                "position": p.pad_position(f, pad),
                                "size_x": pad.size_x, "size_y": pad.size_y, "drill": pad.drill,
                                "slot": pad.slot, "plated": pad.plated,
                                "side": (pad.kind == eak_core::PadKind::Smd).then(|| pad.side_on(f.side)),
                                "net": f.pad_nets.get(&pad.number),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "id": f.id, "refdes": f.refdes, "symbol_id": f.symbol_id,
                "component_id": f.component_id, "position": f.position,
                "rotation": f.rotation, "side": f.side, "locked": f.locked, "pads": pads,
            })
        })
        .collect();
    json!({"revision": p.revision, "footprints": fps, "units": UNITS})
}

fn history(engine: &Engine, since: u64) -> Value {
    let Some(dir) = engine.dir() else {
        return json!({"revision": engine.project().revision, "journal": [], "tool_calls": [], "evidence": []});
    };
    let journal = store::read_journal(dir);
    let committed: std::collections::BTreeSet<&str> = journal
        .iter()
        .filter(|e| e.state == EntryState::Committed)
        .map(|e| e.op_id.as_str())
        .collect();
    let revisions: Vec<Value> = journal
        .iter()
        .filter(|e| e.state == EntryState::Pending && committed.contains(e.op_id.as_str()))
        .filter(|e| e.revision_after > since)
        .map(|e| {
            json!({
                "op_id": e.op_id, "kind": e.kind, "target_op": e.target_op,
                "revision_before": e.revision_before, "revision_after": e.revision_after,
                "actor": e.actor, "command": e.command, "timestamp_ms": e.timestamp_ms,
                "changes": e.changes.len(),
            })
        })
        .collect();
    let calls: Vec<Value> = std::fs::read_to_string(dir.join(CALL_LOG))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|c| since == 0 || c["revision"].as_u64().unwrap_or(0) > since)
        .collect();
    let calls = calls[calls.len().saturating_sub(200)..].to_vec();
    let mut evidence: Vec<String> = std::fs::read_dir(dir.join("evidence"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    evidence.sort();
    json!({
        "revision": engine.project().revision,
        "journal": revisions,
        "tool_calls": calls,
        "evidence": evidence,
        "routing_waivers": crate::stage::routing_waivers(engine.dir(), engine.project()),
    })
}

/// The `list_tools` payload with `full`: every description and schema.
pub fn list_tools_json() -> Value {
    let tools = tool_specs();
    let mut by_cat: Map<String, Value> = Map::new();
    for t in &tools {
        let k = serde_json::to_value(t.category)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        if let Some(a) = by_cat.entry(k).or_insert_with(|| json!([])).as_array_mut() {
            a.push(json!(t.name));
        }
    }
    json!({"count": tools.len(), "by_category": by_cat, "tools": tools})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_check_is_never_a_pass() {
        let mut e = Engine::in_memory(Project::new("stopped"));
        let over = budget::Budget::new(Some(Duration::ZERO));
        let r = budget::run(&over, || run_checks(&mut e, "all", &json!({})));
        let v = r.unwrap().unwrap_or_else(|f| panic!("{}", f.1));
        assert_eq!(v["partial"], true, "{v}");
        assert_eq!(v["not_covered"], json!(CHECKS));
        assert_eq!(v["errors"], Value::Null);
        assert_eq!(v["reports"], json!([]));
        let v = unfinished("run_gates", Stopped::TimeLimit, Some(1), "drc");
        assert_eq!(v["clear"], false);
        assert_eq!(v["errors"], Value::Null);
        assert_eq!(v["stopped_by"], "time_limit");
    }

    #[test]
    fn every_limited_tool_exists_and_says_so() {
        for (name, seconds) in LIMITED.iter() {
            let s = find_spec(name).unwrap_or_else(|| panic!("{name}"));
            let limit = &s.input_schema["properties"]["max_seconds"];
            assert_eq!(limit["default"], *seconds, "{name}");
            assert!(reads_only(&s), "{name}");
        }
        for name in READS {
            assert!(find_spec(name).is_some(), "{name}");
        }
        for name in ["AutoRoute", "Undo", "export_manufacturing", "design_apply"] {
            assert!(!reads_only(&find_spec(name).unwrap()), "{name}");
        }
    }
}
