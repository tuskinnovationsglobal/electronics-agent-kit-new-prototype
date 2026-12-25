//! Command scripts: the fixture format of `eak-validation/tests/fixtures` (a JSON array of typed
//! `Command`s in which `"@R1"` names the footprint or symbol with refdes R1), a builder that
//! writes such a script from a compact part and net list, and the loader that runs one through
//! `Engine::execute`.

use crate::parts;
use eak_core::{geom::mm, ComponentDef, CopperLayer, Point, Project, Rotation, Side, Stackup};
use eak_runtime::command::{MAX_BATCH, SHEET_SIDE};
use eak_runtime::{Actor, Command, CommandRequest, CommandResponse, Engine};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// One placed part of a generated board.
struct Part {
    refdes: String,
    component: String,
    value: String,
    at: Point,
    rotation: Rotation,
    side: Side,
}

/// Builder for a generated board. `parts` and `nets` take whitespace tables, one row per line:
///
/// ```text
/// REFDES COMPONENT VALUE X_MM Y_MM ROTATION [bottom]
/// NET REFDES.PIN REFDES.PIN ...
/// ```
pub struct Script {
    title: String,
    outline: Vec<Point>,
    stackup: Stackup,
    parts: Vec<Part>,
    /// (refdes, pin) -> net.
    pins: BTreeMap<(String, String), String>,
    rules: Vec<Value>,
    copper: Vec<Value>,
}

/// Rectangle `x0,y0 .. x1,y1` (mm) as a closed outline.
pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![
        Point::mm(x0, y0),
        Point::mm(x1, y0),
        Point::mm(x1, y1),
        Point::mm(x0, y1),
    ]
}

impl Script {
    /// A `w` x `h` mm board on the default stack-up of `layers` copper layers.
    pub fn new(title: &str, w: f64, h: f64, layers: usize) -> Script {
        Script {
            title: title.into(),
            outline: rect(0.0, 0.0, w, h),
            stackup: Stackup::multilayer(layers, 1_600_000, 1.0, 0.5, "FR-4", 4.5),
            parts: vec![],
            pins: BTreeMap::new(),
            rules: vec![],
            copper: vec![],
        }
    }

    pub fn stackup(&mut self, stackup: Stackup) {
        self.stackup = stackup;
    }

    pub fn part(&mut self, refdes: &str, component: &str, at: (f64, f64), rotation: Rotation) {
        self.parts.push(Part {
            refdes: refdes.into(),
            component: component.into(),
            value: component.into(),
            at: Point::mm(at.0, at.1),
            rotation,
            side: Side::Top,
        });
    }

    /// Add the parts of a table. Panics on a malformed row (a mistake in the board source).
    pub fn parts(&mut self, table: &str) {
        for row in table.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let f: Vec<&str> = row.split_whitespace().collect();
            assert!(f.len() >= 6, "part row needs six fields: {row}");
            let num = |s: &str| -> f64 { s.parse().expect("part coordinate in mm") };
            let degrees = f[5].parse().expect("part rotation in degrees");
            self.parts.push(Part {
                refdes: f[0].into(),
                component: f[1].into(),
                value: f[2].into(),
                at: Point::mm(num(f[3]), num(f[4])),
                rotation: Rotation::from_degrees(degrees).expect("quarter turn"),
                side: if f.get(6) == Some(&"bottom") {
                    Side::Bottom
                } else {
                    Side::Top
                },
            });
        }
    }

    /// Put `pin` of `refdes` on `net`. Panics if the pin is already on another net.
    pub fn pin(&mut self, net: &str, refdes: &str, pin: &str) {
        let key = (refdes.to_string(), pin.to_string());
        if let Some(old) = self.pins.insert(key, net.into()) {
            assert_eq!(old, net, "{refdes}.{pin} is on two nets");
        }
    }

    /// Add the connections of a net table.
    pub fn nets(&mut self, table: &str) {
        for row in table.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut f = row.split_whitespace();
            let net = f.next().expect("net name");
            for pin in f {
                let (refdes, pin) = pin.split_once('.').expect("REFDES.PIN");
                self.pin(net, refdes, pin);
            }
        }
    }

    /// A rule command (net class, pair, current, spans, design rules).
    pub fn rule(&mut self, command: Value) {
        self.rules.push(command);
    }

    /// A board command run after placement (zone, region, cut-out).
    pub fn copper(&mut self, command: Value) {
        self.copper.push(command);
    }

    /// Fine-pitch rules: 0.125 mm tracks and gaps, and one net class with a 0.45/0.2 mm via
    /// for every net (no command sets the default class's via size).
    pub fn fine_rules(&mut self) {
        self.rule(json!({
            "type": "SetDesignRules",
            "min_track_width": 100_000,
            "min_clearance": 100_000,
            "min_drill": 200_000,
            "min_annular_ring": 100_000,
            "board_edge_clearance": 300_000,
            "default_track_width": 125_000,
            "default_clearance": 125_000,
            "temp_rise_c": null,
            "max_component_height": null
        }));
        let nets: BTreeSet<&String> = self.pins.values().collect();
        let class = json!({"type": "UpsertNetClass", "class": {
            "name": "Fine",
            "track_width": 125_000,
            "clearance": 125_000,
            "via_drill": 200_000,
            "via_diameter": 450_000,
            "nets": nets
        }});
        self.rule(class);
    }

    /// Declare a differential pair `<base>_P` / `<base>_N`.
    pub fn pair(&mut self, base: &str, width: f64, gap: f64, max_skew: f64) {
        self.rule(json!({"type": "SetDiffPair", "rule": {
            "positive": format!("{base}_P"),
            "negative": format!("{base}_N"),
            "width": mm(width),
            "gap": mm(gap),
            "max_skew": mm(max_skew)
        }}));
    }

    /// A pour of `net` over the whole board, 0.5 mm inside the outline.
    pub fn plane(&mut self, layer: CopperLayer, net: &str) {
        let (lo, hi) = (self.outline[0], self.outline[2]);
        let inset = 500_000;
        let outline = [
            Point::new(lo.x + inset, lo.y + inset),
            Point::new(hi.x - inset, lo.y + inset),
            Point::new(hi.x - inset, hi.y - inset),
            Point::new(lo.x + inset, hi.y - inset),
        ];
        self.copper(json!({
            "type": "AddZone",
            "layer": layer,
            "net": net,
            "outline": outline,
            "clearance": 200_000
        }));
    }

    /// The command script. Pins without a net become no-connects.
    pub fn finish(self) -> Vec<Value> {
        let library: BTreeMap<&String, ComponentDef> = self
            .parts
            .iter()
            .map(|p| {
                let def = parts::get(&p.component)
                    .unwrap_or_else(|| panic!("{}: unknown part {}", p.refdes, p.component));
                (&p.refdes, def)
            })
            .collect();
        for (refdes, pin) in self.pins.keys() {
            let def = library.get(refdes);
            assert!(
                def.is_some_and(|d| d.pin(pin).is_some()),
                "{}: no pin {refdes}.{pin}",
                self.title
            );
        }
        let mut place = vec![];
        let mut label = vec![];
        let mut moves = vec![];
        for (i, p) in self.parts.iter().enumerate() {
            let sym = format!("@{}", p.refdes);
            place.push(json!({
                "type": "PlaceSymbol",
                "component_id": p.component,
                "position": Point::mm(60.0 * i as f64, 0.0),
                "refdes": p.refdes,
                "value": p.value
            }));
            for pin in &library[&p.refdes].symbol.pins {
                let key = (p.refdes.clone(), pin.number.clone());
                label.push(match self.pins.get(&key) {
                    Some(net) => json!({
                        "type": "LabelPin",
                        "symbol_id": sym,
                        "pin": pin.number,
                        "name": net
                    }),
                    None => json!({
                        "type": "SetNoConnect",
                        "symbol_id": sym,
                        "pin": pin.number
                    }),
                });
            }
            moves.push(json!({
                "type": "MoveFootprint",
                "footprint_id": sym,
                "position": p.at,
                "rotation": p.rotation,
                "side": p.side
            }));
        }
        let mut out = vec![
            json!({"type": "SetProjectName", "name": self.title}),
            json!({"type": "SetBoardOutline", "points": self.outline}),
        ];
        // The engine refuses a command that changes nothing.
        if self.stackup != Stackup::default() {
            out.push(json!({"type": "SetStackup", "stackup": self.stackup}));
        }
        out.extend(batches(place));
        out.extend(batches(label));
        out.extend(self.rules);
        out.push(json!({"type": "SyncSchematicToPcb"}));
        out.extend(batches(moves));
        out.extend(self.copper);
        out
    }
}

fn batches(commands: Vec<Value>) -> Vec<Value> {
    commands
        .chunks(MAX_BATCH)
        .map(|c| json!({"type": "Batch", "commands": c}))
        .collect()
}

fn resolve(p: &Project, key: &str, v: &mut Value) -> Result<(), String> {
    match v {
        Value::String(s) => {
            let Some(refdes) = s.strip_prefix('@') else {
                return Ok(());
            };
            let id = if key == "footprint_id" {
                let mut all = p.pcb.footprints.values();
                all.find(|f| f.refdes == refdes).map(|f| f.id.clone())
            } else {
                let mut all = p.schematic.symbols.values();
                all.find(|s| s.refdes == refdes).map(|s| s.id.clone())
            };
            let id = id.ok_or_else(|| format!("no {key} with refdes {refdes}"))?;
            *v = Value::String(id);
            Ok(())
        }
        Value::Object(m) => m.iter_mut().try_for_each(|(k, x)| resolve(p, k, x)),
        Value::Array(a) => a.iter_mut().try_for_each(|x| resolve(p, key, x)),
        _ => Ok(()),
    }
}

/// Run one command through the engine; the response may be a rejection.
pub fn execute(e: &mut Engine, command: Command) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

/// Component ids the script's `PlaceSymbol` steps name (also inside batches).
fn component_ids(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(id) = m.get("component_id").and_then(Value::as_str) {
                out.insert(id.into());
            }
            m.values().for_each(|x| component_ids(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| component_ids(x, out)),
        _ => {}
    }
}

/// Build a board: put the benchmark parts it uses in the project library, enlarge the sheet (the
/// scripts place their symbols in one long row, and the engine refuses a position off the sheet),
/// then run the script.
pub fn build(name: &str, script: &[Value]) -> Result<Engine, String> {
    let mut e = Engine::in_memory(Project::new(name));
    let mut used = BTreeSet::new();
    script.iter().for_each(|v| component_ids(v, &mut used));
    for def in parts::all().into_iter().filter(|d| used.contains(&d.id)) {
        let id = def.id.clone();
        let definition = Box::new(def);
        let r = execute(&mut e, Command::UpsertComponentDefinition { definition });
        if !r.accepted {
            return Err(format!("{name}: part {id}: {:?}", r.error));
        }
    }
    let sheets: Vec<_> = e.project().schematic.sheets.keys().cloned().collect();
    for sheet_id in sheets {
        let (width, height) = (SHEET_SIDE.1, SHEET_SIDE.1);
        let size = Command::SetSheetSize {
            sheet_id,
            width,
            height,
        };
        let r = execute(&mut e, size);
        if !r.accepted {
            return Err(format!("{name}: sheet size: {:?}", r.error));
        }
    }
    for (step, v) in script.iter().enumerate() {
        let kind = v["type"].as_str().unwrap_or("?").to_string();
        let mut v = v.clone();
        resolve(e.project(), "", &mut v).map_err(|m| format!("{name}: step {step} {kind}: {m}"))?;
        let command: Command = serde_json::from_value(v)
            .map_err(|m| format!("{name}: step {step} {kind}: not a command: {m}"))?;
        let r = execute(&mut e, command);
        if !r.accepted {
            return Err(format!("{name}: step {step} {kind}: {:?}", r.error));
        }
    }
    Ok(e)
}
