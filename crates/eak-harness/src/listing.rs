//! The tool set an MCP client is shown (ADR-0083). Every schema of every tool costs an agent more
//! context than its task, so `tools/list` returns a core set in design order. Nothing is removed:
//! `find_tools` searches every tool, `describe_tool` returns a schema and adds the tool to the
//! listing, `call_tool` runs a tool for a client that only calls listed ones, and an unlisted tool
//! can still be called by its name. `eak mcp --all-tools` or `EAK_MCP_TOOLS=full` lists everything.

use crate::tools::{fail, props, str_schema, Category, ErrorCode, Fail, ToolSpec};
use eak_intelligence::tools::schema::COPPER_LAYER;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const FIND: &str = "find_tools";
pub const DESCRIBE: &str = "describe_tool";
pub const CALL: &str = "call_tool";
/// `full` lists every tool.
pub const ENV_TOOLS: &str = "EAK_MCP_TOOLS";
/// Matches `find_tools` returns.
const FOUND: usize = 15;

/// The core set: tool and the description shown in the listing.
const CORE: &[(&str, &str)] = &[
    ("project_info", "Call it first. expected_revision is `revision`; planned_at_revision the one you planned on. Lengths are integer nm, y up."),
    ("design_stage", "The one call to make next, with its arguments, and what holds each gate. Call it whenever you are unsure."),
    ("create_project", "Create a project folder."),
    ("get_design_summary", "Sheets, symbols, footprints, outline, stackup and constraints, with object ids."),
    ("get_component", "One part: pins, footprint, pin map, ratings, provenance."),
    ("import_kicad_part", "Add a part the library lacks from KiCad files the person supplies."),
    ("AddSheet", "Add a sheet. One function per sheet."),
    ("list_circuit_blocks", "Ready circuits add_circuit_block can draw, with their required parameters."),
    ("add_circuit_block", "Draw a ready circuit with computed values. Parameters: call_tool describe_circuit_block."),
    ("PlaceSymbol", "Place a part on a sheet, on the 2.54 mm grid."),
    ("ConnectPins", "Wire two pins of the same sheet. Use it inside a block."),
    ("LabelPin", "Name a pin's net. Use it for supplies (kind power), grounds and nets between blocks."),
    ("SetNoConnect", "Mark a pin as deliberately unconnected."),
    ("Batch", "Up to 1000 commands as one edit and one undo step, all or nothing. reject_if_new refuses it if it brings new shorts."),
    ("render_schematic", "Draw the sheets to SVG, PDF or PNG files. Look at the picture after every sheet."),
    ("schematic_readability", "Neatness findings SCH-001 to SCH-021 with location and fix, and the call to make next. Errors hold the PCB gate."),
    ("run_check", "Run erc, drc, mech, dfm or all: a digest by cause, and what was not judged. drc with tier fast takes seconds, opens no gate."),
    ("SetBoardOutline", "Set the board outline polygon."),
    ("SetLayerCount", "Set the number of copper layers with an engineered stack-up. Do it before placement."),
    ("SetNetVoltage", "Declare a net's highest voltage. Clearance and rating checks need it."),
    ("SetNetCurrent", "Declare a net's highest current. Track width and via count follow from it."),
    ("SetPinCurrent", "Declare what the pins of a part draw or deliver, so a thin branch is not held to the whole net."),
    ("SetDiffPair", "Declare a differential pair and its impedance before routing."),
    ("UpsertNetClass", "Width, clearance, via and impedance for a group of nets."),
    ("SyncSchematicToPcb", "Bring parts and nets to the PCB. Refused while ERC or readability has errors."),
    ("AutoPlace", "Place the footprints inside the outline: a starting point to correct."),
    ("MoveFootprint", "Move, rotate or flip one footprint."),
    ("MoveFootprints", "Move and turn several footprints as one, keeping their arrangement."),
    ("render_board", "Draw the board to PNG and SVG files. Look at the picture after placement and after routing."),
    ("AddRegion", "Keep copper or parts out of an area: antennas, isolation gaps, mounting."),
    ("AddZone", "Pour copper for a net on one layer. Planes before routing, outer ground after."),
    ("StitchZones", "Tie pours and pads together with vias."),
    ("AddTrack", "Route one track by hand (many: AddTracks, AddVias). Do critical nets this way before AutoRoute."),
    ("ApplyFanout", "Lay the escape vias of a ball grid, before AutoRoute. plan_fanout shows the plan first."),
    ("RouteDiffPair", "Route one declared pair coupled, or refuse and write nothing. Before AutoRoute."),
    ("analyze_unrouted", "Why each open net is open, tried alone. Writes nothing and needs no open gate."),
    ("AutoRoute", "Route the open nets, or only `nets` or a `region`. Existing copper stays. Read `held`: what it left out and why."),
    ("export_manufacturing", "Compile the output package. draft false is refused while a check fails or could not run."),
    ("Undo", "Undo your own latest change; what others did stays."),
    ("job_status", "State and answer of a long call that returned a job_id. job_cancel stops one."),
    ("approval_status", "Give the person your reason for a refused deletion and wait for the answer."),
    ("save_checkpoint", "Save a named snapshot before a risky step."),
    ("guide", "The harness guide, or with topic playbook the engineering playbook and decision tree."),
    (FIND, "Search every EAK tool. Not listed here: agent_launch, weft_inbox, plan_fanout, TuneLength, SetPinUse and most others."),
    (DESCRIBE, "The full description and input schema of one tool."),
    (CALL, "Run any EAK tool by name, listed or not."),
];

/// Tools that belong in the core set and that a build may not have.
const IF_PRESENT: &[&str] = &["LayoutSchematic", "search_parts", "describe_part"];

fn discovery(name: &str, description: &str, input_schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        category: Category::Discovery,
        description: description.into(),
        input_schema,
        class: None,
        rerun_checks: vec![],
    }
}

/// The three tools that reach the rest.
pub(crate) fn tool_specs() -> Vec<ToolSpec> {
    let query = str_schema("keywords; omit for every tool name by category");
    let name = || str_schema("exact tool name");
    let arguments = json!({"type": "object", "description": "that tool's arguments"});
    vec![
        discovery(
            FIND,
            "Search every EAK tool by keyword. Returns name, category and a one-line description, best match first.",
            props(json!({"query": query}), &[]),
        ),
        discovery(
            DESCRIBE,
            "Full description and input schema of one tool. An MCP server also adds the tool to its listing.",
            props(json!({"tool": name()}), &["tool"]),
        ),
        discovery(
            CALL,
            "Run any EAK tool by name with its arguments, for clients that can call only listed tools. The same checks, gates and log apply as in a direct call.",
            props(json!({"tool": name(), "arguments": arguments}), &["tool"]),
        ),
    ]
}

/// The tool and arguments inside a `call_tool` call.
pub(crate) fn unwrap_call(args: &Value) -> Result<(String, Value), String> {
    let tool = args.get("tool").and_then(Value::as_str).unwrap_or("");
    if tool.is_empty() || tool == CALL {
        return Err("tool must name the EAK tool to run; search with find_tools".into());
    }
    let mut inner = match args.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(v) => v.clone(),
    };
    if let (Some(m), Some(outer)) = (inner.as_object_mut(), args.as_object()) {
        for key in ["project_dir", "project_id"] {
            if let Some(v) = outer.get(key) {
                m.entry(key).or_insert_with(|| v.clone());
            }
        }
    }
    Ok((tool.to_string(), inner))
}

/// Lower-case words of a tool name: `AddSheet`, `run_check`.
fn words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in name.chars() {
        if c.is_uppercase() || !c.is_alphanumeric() {
            out.push(String::new());
        }
        if let (true, Some(w)) = (c.is_alphanumeric(), out.last_mut()) {
            w.extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn score(t: &ToolSpec, query: &[String]) -> usize {
    let (name, parts) = (t.name.to_lowercase(), words(&t.name));
    let description = t.description.to_lowercase();
    query
        .iter()
        .map(|q| {
            if parts.contains(q) || name == *q {
                4
            } else if name.contains(q.as_str()) {
                3
            } else {
                usize::from(description.contains(q.as_str()))
            }
        })
        .sum()
}

fn first_sentence(s: &str) -> &str {
    s.split_once(". ").map_or(s, |(first, _)| first)
}

/// Every tool on one line: name, purpose, required arguments.
pub(crate) fn compact() -> Value {
    let mut by_category: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let specs = crate::tools::tool_specs();
    for t in &specs {
        let about: String = first_sentence(&t.description).chars().take(110).collect();
        let required: Vec<&str> = t.input_schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|k| *k != "expected_revision")
            .collect();
        let needs = match required.is_empty() {
            true => String::new(),
            false => format!(" [needs {}]", required.join(", ")),
        };
        let category = json!(t.category).as_str().unwrap_or("").to_string();
        let line = format!("{}: {about}{needs}", t.name);
        by_category.entry(category).or_default().push(line);
    }
    json!({"count": specs.len(), "by_category": by_category,
           "next": "describe_tool {\"tool\":\"<name>\"} (eak tools <name>) gives the input schema; every design tool also needs expected_revision"})
}

fn find(query: &str) -> Value {
    let query: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let specs = crate::tools::tool_specs();
    if query.is_empty() {
        let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for t in specs {
            let category = json!(t.category).as_str().unwrap_or("").to_string();
            by.entry(category).or_default().push(t.name);
        }
        return json!({"tools_by_category": by});
    }
    let mut hits: Vec<(usize, &ToolSpec)> = specs
        .iter()
        .map(|t| (score(t, &query), t))
        .filter(|(s, _)| *s > 0)
        .collect();
    hits.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let line = |t: &ToolSpec| {
        let description = first_sentence(&t.description);
        json!({"name": t.name, "category": t.category, "description": description})
    };
    let tools: Vec<Value> = hits.iter().take(FOUND).map(|(_, t)| line(t)).collect();
    json!({"matches": hits.len(), "tools": tools, "next": "describe_tool gives the input schema"})
}

pub(crate) fn dispatch(tool: &str, args: &Value) -> Result<Value, Fail> {
    if tool == FIND {
        let query = args.get("query").and_then(Value::as_str).unwrap_or("");
        return Ok(find(query));
    }
    if tool == CALL {
        // `route::invoke` replaces this call with the inner one.
        let why = "call the inner tool by its own name on this interface";
        return Err(fail(ErrorCode::InvalidArguments, why));
    }
    let name = args.get("tool").and_then(Value::as_str).unwrap_or("");
    match crate::tools::find_spec(name) {
        Some(t) => Ok(json!(t)),
        None => Err(Fail(
            ErrorCode::NotFound,
            format!("no tool named {name:?}"),
            find(&words(name).join(" ")),
        )),
    }
}

/// What one MCP session lists.
#[derive(Debug, Default)]
pub struct Listing {
    full: bool,
    revealed: BTreeSet<String>,
    changed: bool,
}

impl Listing {
    pub fn new(full: bool) -> Listing {
        Listing {
            full,
            ..Listing::default()
        }
    }

    /// Every tool when the flag was given or `EAK_MCP_TOOLS=full`.
    pub fn from_env(all_tools: bool) -> Listing {
        let full = std::env::var(ENV_TOOLS).is_ok_and(|v| v.eq_ignore_ascii_case("full"));
        Listing::new(all_tools || full)
    }

    /// Add a described tool to the listing.
    pub(crate) fn reveal(&mut self, name: &str) {
        let listed = self.full || IF_PRESENT.contains(&name) || CORE.iter().any(|c| c.0 == name);
        if !listed && self.revealed.insert(name.to_string()) {
            self.changed = true;
        }
    }

    /// Whether the listing changed since the last call.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The `tools` array of `tools/list`.
    pub fn tools(&self) -> Vec<Value> {
        let specs = crate::tools::tool_specs();
        if self.full {
            return specs.iter().map(full_entry).collect();
        }
        let by_name = |name: &str| specs.iter().find(|t| t.name == name);
        let core = CORE
            .iter()
            .filter_map(|(name, text)| by_name(name).map(|t| entry(t, text)));
        let present = IF_PRESENT.iter().filter_map(|name| by_name(name));
        let revealed = self.revealed.iter().filter_map(|name| by_name(name));
        core.chain(present.map(|t| entry(t, first_sentence(&t.description))))
            .chain(revealed.map(full_entry))
            .collect()
    }
}

fn full_entry(t: &ToolSpec) -> Value {
    let category = json!(t.category);
    let text = format!("[{}] {}", category.as_str().unwrap_or(""), t.description);
    json!({"name": t.name, "description": text, "inputSchema": t.input_schema})
}

/// Nested arguments a core entry explains by example: tool, argument, JSON types, text. The whole
/// schema is in `describe_tool`, and every call is checked against it.
const BY_EXAMPLE: &[(&str, &str, &[&str], &str)] = &[
    (
        "AutoRoute",
        "region",
        &["array", "object"],
        r#"only inside [x0,y0,x1,y1], or {"outline":[{"x":0,"y":0},...],"layers":["top"]}; nm"#,
    ),
    (
        "analyze_unrouted",
        "region",
        &["array", "object"],
        "as in AutoRoute",
    ),
    (
        "AutoRoute",
        "directions",
        &["array"],
        r#"preferred directions, [{"layer":"top","direction":"horizontal"}]; also vertical, any"#,
    ),
    (
        "StitchZones",
        "region",
        &["array", "object"],
        "as in AutoRoute",
    ),
    (
        "Batch",
        "reject_if_new",
        &["array"],
        r#"["DRC-002","DRC-003"]: refuse it if it brings a new finding of these"#,
    ),
    (
        "ApplyFanout",
        "via",
        &["object"],
        r#"{"drill":200000,"diameter":400000}, nm"#,
    ),
    (
        "import_kicad_part",
        "pin_map",
        &["object"],
        r#"pin to pads where the numbers differ: {"1":["1","EP"]}"#,
    ),
    (
        "run_check",
        "region",
        &["array", "object"],
        "drc: only in [x0,y0,x1,y1], nm",
    ),
];

/// A core entry: the arguments every tool shares are named without their long descriptions.
fn entry(t: &ToolSpec, description: &str) -> Value {
    let mut schema = t.input_schema.clone();
    // The bounds and defaults of these are in describe_tool, and a call is held to them.
    for (key, text) in [
        ("max_seconds", "time limit"),
        ("wait_s", "then answer with a job_id"),
    ] {
        // For the status tools themselves `wait_s` means something else.
        if let Some(p) = schema.pointer_mut(&format!("/properties/{key}")) {
            if !t.name.ends_with("_status") {
                *p = json!({"type": "integer", "description": text});
            }
        }
    }
    for (_, key, kinds, text) in BY_EXAMPLE.iter().filter(|x| x.0 == t.name) {
        if let Some(p) = schema.pointer_mut(&format!("/properties/{key}")) {
            *p = json!({"type": kinds, "description": text});
        }
    }
    shorten_fields(&mut schema);
    // An empty list says nothing; without it the schema means the same.
    if schema["required"].as_array().is_some_and(Vec::is_empty) {
        schema.as_object_mut().map(|o| o.remove("required"));
    }
    if let Some(p) = schema.pointer_mut("/properties/expected_revision") {
        *p = json!({"type": "integer"});
    }
    // `project_info`, the first call, says what these are for; 40 tools carry them.
    for key in ["project_dir", "project_id", crate::tools::PLANNED_AT] {
        let shared = schema.pointer_mut(&format!("/properties/{key}"));
        if let Some(Value::Object(p)) = shared {
            p.remove("description");
            p.remove("minimum");
        }
    }
    json!({"name": t.name, "description": description, "inputSchema": schema})
}

/// How a length ends its description in the schemas, and in the listing.
const LENGTH: (&str, &str) = (" (integer nanometres; 1 mm = 1000000)", ", nm");
/// A copper layer in the listing.
const LAYER: &str = r#"top, bottom or {"inner":n}"#;

/// Leave out of the fields of an object what the listing need not repeat.
fn shorten_fields(schema: &mut Value) {
    let required = schema["required"].as_array().cloned().unwrap_or_default();
    if let Some(Value::Object(fields)) = schema.get_mut("properties") {
        for (name, field) in fields {
            shorten(field, !required.contains(&json!(name)));
        }
    }
}

/// An argument that may be left out needs no null beside its type, nested objects are held to their
/// fields by the call's own check, and the unit of a length has a short form.
fn shorten(v: &mut Value, optional: bool) {
    let only = match v["anyOf"].as_array().map(Vec::as_slice) {
        Some([one, none]) if optional && none["type"] == "null" => Some(one.clone()),
        _ => None,
    };
    if let Some(mut only) = only {
        if let Some(text) = v.get("description") {
            only["description"] = text.clone();
        }
        *v = only;
    }
    if v["description"] == COPPER_LAYER {
        *v = json!({"type": ["string", "object"], "description": LAYER});
        return;
    }
    if let Some(Value::String(text)) = v.get_mut("description") {
        *text = text.replace(LENGTH.0, LENGTH.1);
    }
    if v["additionalProperties"] == json!(false) {
        v.as_object_mut().map(|o| o.remove("additionalProperties"));
    }
    shorten_fields(v);
    if let Some(items) = v.get_mut("items") {
        shorten(items, false);
    }
    let either = v.get_mut("anyOf").and_then(Value::as_array_mut);
    for one in either.into_iter().flatten() {
        shorten(one, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn names(l: &Listing) -> Vec<String> {
        let tools = l.tools();
        let name = |t: &Value| t["name"].as_str().unwrap().to_string();
        tools.iter().map(name).collect()
    }

    /// Before ADR-0083 the listing was about 204 KB.
    #[test]
    fn the_default_listing_stays_within_its_budget() {
        let size = |full: bool| {
            let tools = Listing::new(full).tools();
            let bytes = json!({ "tools": tools }).to_string().len();
            // Written past the test harness, so the CI log always shows the measured size.
            let mut log = std::io::stderr();
            let count = tools.len();
            let _ = writeln!(log, "tools/list full={full}: {count} tools, {bytes} bytes");
            if !full {
                let size = |t: &Value| (t.to_string().len(), t["name"].to_string());
                let mut each: Vec<_> = tools.iter().map(size).collect();
                each.sort();
                each.reverse();
                let _ = writeln!(log, "tools/list by size: {each:?}");
            }
            (count, bytes)
        };
        let (_, bytes) = size(false);
        assert!(bytes < 40_000, "{bytes} bytes");
        assert_eq!(size(true).0, crate::tools::tool_specs().len());
    }

    /// Regression: `eak tools` printed about 450 kB and a small-context agent lost its task.
    #[test]
    fn the_tool_overview_fits_in_a_small_context() {
        let v = compact();
        assert!(
            v.to_string().len() < 40_000,
            "{} bytes",
            v.to_string().len()
        );
        let lines: usize = v["by_category"]
            .as_object()
            .unwrap()
            .values()
            .map(|a| a.as_array().unwrap().len())
            .sum();
        assert_eq!(lines, crate::tools::tool_specs().len());
        assert!(v.to_string().contains("SetNetCurrent: "));
    }

    #[test]
    fn circuit_blocks_cost_the_listing_little() {
        let tools = Listing::new(false).tools();
        let blocks: Vec<&Value> = tools
            .iter()
            .filter(|t| t["name"].as_str().unwrap().contains("ircuit"))
            .collect();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        let bytes = json!(blocks).to_string().len();
        assert!(bytes < 3_000, "{bytes} bytes");
    }

    #[test]
    fn every_core_tool_exists() {
        let listed = names(&Listing::new(false));
        for (name, text) in CORE {
            assert!(listed.iter().any(|n| n == name), "{name} does not exist");
            assert!(text.len() < 130, "{name}: keep the description tight");
        }
    }

    /// The listing is shorter than the schemas and must not say anything else.
    #[test]
    fn a_core_entry_keeps_types_requirements_and_a_null_that_means_something() {
        let tools = Listing::new(false).tools();
        let schema = |name: &str| {
            let t = tools.iter().find(|t| t["name"] == name).unwrap();
            t["inputSchema"].clone()
        };
        let track = schema("AddTrack");
        assert_eq!(track["additionalProperties"], json!(false));
        let whole = crate::tools::find_spec("AddTrack").unwrap().input_schema;
        assert_eq!(track["required"], whole["required"]);
        let x = &track["properties"]["a"]["properties"]["x"];
        assert_eq!(x, &json!({"type": "integer", "description": "X, nm"}));
        assert_eq!(track["properties"]["layer"]["description"], LAYER);
        // The schemas still end a length as the listing expects it.
        assert!(!json!(tools).to_string().contains("integer nanometres"));
        let mut field = json!({"type": "object", "required": ["cleared"], "properties": {
            "cleared": {"anyOf": [{"type": "number"}, {"type": "null"}]},
            "optional": {"anyOf": [{"type": "number"}, {"type": "null"}], "description": "d"},
        }});
        shorten_fields(&mut field);
        let fields = &field["properties"];
        assert_eq!(fields["cleared"]["anyOf"][1]["type"], "null");
        assert_eq!(
            fields["optional"],
            json!({"type": "number", "description": "d"})
        );
    }

    #[test]
    fn a_tool_outside_the_core_is_found_described_and_then_listed() {
        let hits = find("differential pair");
        let found = hits["tools"].as_array().unwrap();
        assert!(found.iter().any(|t| t["name"] == "SetDiffPair"), "{hits}");
        let mut l = Listing::new(false);
        assert!(!names(&l).contains(&"SetViaSpans".to_string()));
        l.reveal("SetViaSpans");
        assert!(l.take_changed() && !l.take_changed());
        assert!(names(&l).contains(&"SetViaSpans".to_string()));
        l.reveal("PlaceSymbol");
        assert!(!l.take_changed(), "a core tool is already listed");
        let all = find("");
        assert!(all["tools_by_category"]["design"].is_array(), "{all}");
    }

    #[test]
    fn a_wrapped_call_names_an_inner_tool_and_keeps_the_project() {
        let args =
            json!({"tool": "Annotate", "arguments": {"expected_revision": 3}, "project_id": "p"});
        let (tool, inner) = unwrap_call(&args).unwrap();
        assert_eq!(tool, "Annotate");
        assert_eq!(inner, json!({"expected_revision": 3, "project_id": "p"}));
        assert!(unwrap_call(&json!({"tool": CALL})).is_err());
        assert!(unwrap_call(&json!({})).is_err());
    }

    #[test]
    fn the_plan_schema_publishes_the_intended_connectivity() {
        let plan = crate::tools::find_spec("design_plan").unwrap();
        let intent = &plan.input_schema["properties"]["intent"];
        let item = &intent["properties"]["connections"]["items"];
        assert!(item["properties"]["net"].is_object(), "{intent}");
        assert_eq!(item["properties"]["pins"]["type"], "array");
    }
}
