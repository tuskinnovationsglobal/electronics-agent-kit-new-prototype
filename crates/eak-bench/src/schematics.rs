//! Schematics whose KiCad export must have EAK's own nets. A test reads the emitted files with
//! KiCad's connection rules; the `kicad-schematic` job of the benchmark workflow asks KiCad.

use eak_core::{
    builtin, Id, LabelKind, NetLabel, NetScope, Point, Project, Rotation, Sheet, SymbolInstance,
    Wire,
};
use eak_engineering::circuit_blocks::CircuitBlock;
use eak_engineering::netlist;
use eak_library::kicad_schematic::export_kicad_sch;
use eak_runtime::command::Command;
use eak_runtime::{Actor, CommandRequest, Engine};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A net is the set of its pins, written `REFDES.PIN`.
pub type Nets = BTreeSet<BTreeSet<String>>;

pub fn cases() -> Vec<(&'static str, Project)> {
    vec![("orientations", orientations()), ("blocks", blocks())]
}

/// EAK's nets, by name.
pub fn eak_nets(p: &Project) -> BTreeMap<String, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    for (name, net) in netlist::build(p).nets {
        let pins = net.pins.iter().map(|x| format!("{}.{}", x.refdes, x.pin));
        let pins: BTreeSet<String> = pins.collect();
        if !pins.is_empty() {
            out.insert(name, pins);
        }
    }
    out
}

/// Write `<dir>/<case>/<case>.kicad_sch` with its sheets, and EAK's nets as `netlist.json`.
pub fn write(dir: &Path) -> Result<(), String> {
    for (name, p) in cases() {
        let dir = dir.join(name);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let nets = serde_json::to_string_pretty(&eak_nets(&p)).map_err(|e| e.to_string())?;
        let mut files = vec![("netlist.json".to_string(), nets)];
        let sheets = export_kicad_sch(&p, name).into_iter();
        files.extend(sheets.map(|f| (f.file_name, f.text)));
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Run a command; the ids of what it made, none when it was refused.
fn run(e: &mut Engine, command: Command) -> Vec<Id> {
    let request = CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    };
    e.execute(request).created
}

/// Every circuit block with its example values, each on a sheet of its own. A block that another
/// one rules out is left out.
fn blocks() -> Project {
    let mut e = Engine::in_memory(Project::new("blocks"));
    for (i, block) in CircuitBlock::examples().into_iter().enumerate() {
        let name = format!("Block {}", i + 1);
        let sheet = run(&mut e, Command::AddSheet { name });
        let add = Command::AddCircuitBlock {
            sheet_id: sheet.first().cloned(),
            block: Box::new(block),
            net_bindings: BTreeMap::new(),
            position: None,
            passive_size: None,
        };
        run(&mut e, add);
    }
    e.project().clone()
}

const HEADER: &str = "CONN_1x02_P2.54";
const REGULATOR: &str = "AMS1117-3.3_SOT-223";

struct Drawing {
    p: Project,
    sheet: Id,
}

impl Drawing {
    fn sheet(&mut self, id: &str) {
        let sheet = Sheet {
            id: id.into(),
            name: id.into(),
            width: 420_000_000,
            height: 297_000_000,
            format: None,
            order: self.p.schematic.sheets.len() as u32,
        };
        self.p.schematic.sheets.insert(id.into(), sheet);
        self.sheet = id.into();
    }

    fn symbol(&mut self, part: &str, refdes: &str, at: Point, turn: (Rotation, bool)) {
        let symbol = SymbolInstance {
            id: refdes.into(),
            sheet_id: self.sheet.clone(),
            component_id: part.into(),
            refdes: refdes.into(),
            value: part.into(),
            position: at,
            rotation: turn.0,
            mirror: turn.1,
            field_visibility: BTreeMap::new(),
            field_placement: BTreeMap::new(),
            tolerance_pct: None,
            pin_uses: Default::default(),
            converter_output: None,
        };
        self.p.schematic.symbols.insert(refdes.into(), symbol);
    }

    fn pin(&self, refdes: &str, pin: &str) -> Point {
        let symbol = &self.p.schematic.symbols[refdes];
        let at = self.p.pin_position(symbol, pin);
        at.expect("the part has this pin")
    }

    /// A two-pin header whose pin 1 lies at `at`.
    fn header(&mut self, refdes: &str, at: Point) {
        let turn = (Rotation::R0, false);
        self.symbol(HEADER, refdes, Point::new(0, 0), turn);
        let pin = self.pin(refdes, "1");
        self.symbol(HEADER, refdes, at.minus(pin), turn);
    }

    fn wire(&mut self, a: Point, b: Point) {
        let id = format!("w{}", self.p.schematic.wires.len());
        let wire = Wire {
            id: id.clone(),
            sheet_id: self.sheet.clone(),
            a,
            b,
        };
        self.p.schematic.wires.insert(id, wire);
    }

    fn label(&mut self, name: &str, at: Point, scope: NetScope) {
        let id = format!("l{}", self.p.schematic.labels.len());
        let label = NetLabel {
            id: id.clone(),
            sheet_id: self.sheet.clone(),
            name: name.into(),
            position: at,
            kind: LabelKind::Net,
            scope,
            power_style: None,
            orientation: None,
        };
        self.p.schematic.labels.insert(id, label);
    }
}

/// A lopsided part in all eight orientations over two sheets, its pins joined by name, and on
/// each sheet every way a wire, a pin and a label meet.
fn orientations() -> Project {
    let mut p = Project::new("orientations");
    p.schematic.sheets.clear();
    for id in [HEADER, REGULATOR] {
        if let Some(def) = builtin::get(id) {
            p.library.insert(def.id.clone(), def);
        }
    }
    let numbers: Vec<String> = p.library[REGULATOR]
        .symbol
        .pins
        .iter()
        .map(|pin| pin.number.clone())
        .collect();
    let sheet = Id::new();
    let mut d = Drawing { p, sheet };
    let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
    for (s, mirror) in [(0, false), (1, true)] {
        d.sheet(["Straight", "Mirrored"][s]);
        for (i, turn) in turns.into_iter().enumerate() {
            let refdes = format!("U{}", 4 * s + i + 1);
            let at = Point::mm(50.8 + 50.8 * i as f64, 200.66);
            d.symbol(REGULATOR, &refdes, at, (turn, mirror));
            for number in &numbers {
                let at = d.pin(&refdes, number);
                d.label(&format!("P{number}"), at, NetScope::Global);
            }
        }

        // J1 to J2 by a wire that meets, between its ends, a label, a tee and a pin.
        let refdes = |n: usize| format!("J{}", 10 * s + n);
        let start = Point::mm(50.8, 101.6);
        let along = |x: f64| start.plus(Point::mm(x, 0.0));
        d.header(&refdes(1), start);
        d.header(&refdes(2), along(50.8));
        d.wire(start, along(50.8));
        d.label("LOCAL", along(10.16), NetScope::Local);
        let tee = along(20.32).plus(Point::mm(0.0, -25.4));
        d.wire(along(20.32), tee);
        d.header(&refdes(3), tee);
        d.header(&refdes(4), along(30.48));
        // A wire that only crosses the tee's one stays apart from it.
        let (a, b) = (Point::mm(63.5, 88.9), Point::mm(88.9, 88.9));
        d.wire(a, b);
        d.header(&refdes(5), a);
        // The same local name again on this sheet, and an off-page connector to the other one.
        d.header(&refdes(6), Point::mm(152.4, 101.6));
        d.label("LOCAL", Point::mm(152.4, 101.6), NetScope::Local);
        d.label("OFF", b, NetScope::OffPage);
    }
    d.p
}
