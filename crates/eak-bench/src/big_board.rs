//! A synthetic board of the size that made the checks slow: 6 layers on 100 x 75 mm, about 650
//! parts with a 256-ball array, several thousand tracks and vias and a hundred zones. It is built
//! straight into the IR, the same on every run, and is only there to be measured: nobody would
//! make it. `eak-bench drc` prints what each rule costs on it.

use eak_core::geom::mm;
use eak_core::{
    ComponentDef, CopperLayer, FootprintInstance, Id, LabelKind, NetLabel, PadShape, PinType,
    Point, Project, Rotation, Side, Stackup, SymbolInstance, Track, Via, Zone,
};

/// Board size in mm.
pub const SIZE: (f64, f64) = (100.0, 75.0);
/// Cell of the part grid in mm.
const CELL: (f64, f64) = (3.4, 2.75);
/// Half the side of the area kept for the ball array, mm.
const ARRAY: f64 = 9.5;
const WIDTH: f64 = 0.15;

const RAILS: [(&str, f64, f64); 5] = [
    ("+1V0", 1.0, 2.0),
    ("+1V8", 1.8, 0.8),
    ("+2V5", 2.5, 0.5),
    ("+3V3", 3.3, 1.5),
    ("+5V", 5.0, 2.0),
];

struct Builder {
    p: Project,
    sheet: Id,
    n: usize,
}

impl Builder {
    fn id(&mut self, prefix: &str) -> Id {
        self.n += 1;
        format!("{prefix}_{:05}", self.n)
    }

    /// A part on the board and on the schematic, with a net label on every pin.
    fn part(&mut self, def: &str, refdes: &str, at: (f64, f64), nets: &[(String, String)]) {
        let k = self.p.schematic.symbols.len() as i64;
        let (sym, fp) = (self.id("sym"), self.id("fp"));
        let symbol = SymbolInstance {
            id: sym.clone(),
            sheet_id: self.sheet.clone(),
            component_id: def.into(),
            refdes: refdes.into(),
            value: String::new(),
            position: Point::new((k % 40) * mm(50.8), (k / 40) * mm(50.8)),
            rotation: Rotation::R0,
            mirror: false,
            field_visibility: Default::default(),
            field_placement: Default::default(),
            tolerance_pct: None,
            pin_uses: Default::default(),
            converter_output: None,
        };
        let pins = self.p.library[def].symbol.pins.clone();
        for (pin, net) in nets {
            let Some(x) = pins.iter().find(|x| x.number == *pin) else {
                continue;
            };
            let id = self.id("lbl");
            let rail = net == "GND" || net.starts_with('+');
            let label = NetLabel {
                id: id.clone(),
                sheet_id: self.sheet.clone(),
                name: net.clone(),
                position: symbol.place(x.position),
                kind: if rail {
                    LabelKind::Power
                } else {
                    LabelKind::default()
                },
                scope: Default::default(),
                power_style: None,
                orientation: None,
            };
            self.p.schematic.labels.insert(id, label);
        }
        self.p.schematic.symbols.insert(sym.clone(), symbol);
        let part = FootprintInstance {
            id: fp.clone(),
            symbol_id: sym,
            component_id: def.into(),
            refdes: refdes.into(),
            position: Point::mm(at.0, at.1),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: nets.iter().cloned().collect(),
            locked: false,
        };
        self.p.pcb.footprints.insert(fp, part);
    }

    fn track(&mut self, layer: CopperLayer, net: &str, a: (f64, f64), b: (f64, f64)) {
        let id = self.id("trk");
        let t = Track {
            id: id.clone(),
            layer,
            width: mm(WIDTH),
            a: Point::mm(a.0, a.1),
            b: Point::mm(b.0, b.1),
            net: net.into(),
            arc_deg: None,
        };
        self.p.pcb.tracks.insert(id, t);
    }

    fn via(&mut self, net: &str, at: (f64, f64)) {
        let id = self.id("via");
        let v = Via {
            id: id.clone(),
            position: Point::mm(at.0, at.1),
            drill: mm(0.2),
            diameter: mm(0.45),
            net: net.into(),
            from: CopperLayer::Top,
            to: CopperLayer::Bottom,
        };
        self.p.pcb.vias.insert(id, v);
    }

    fn zone(&mut self, layer: CopperLayer, net: &str, (x0, y0): (f64, f64), (x1, y1): (f64, f64)) {
        let id = self.id("zon");
        let z = Zone {
            id: id.clone(),
            layer,
            net: net.into(),
            outline: crate::script::rect(x0, y0, x1, y1),
            clearance: mm(0.2),
        };
        self.p.pcb.zones.insert(id, z);
    }
}

fn builtin(p: &mut Project, id: &str) {
    if let Some(def) = eak_core::builtin::get(id) {
        p.library.insert(def.id.clone(), def);
    }
}

/// A 16 x 16 array of 0.5 mm balls on a 1 mm pitch, made from a resistor's definition.
fn ball_array() -> Option<ComponentDef> {
    let mut def = eak_core::builtin::get("R_0603")?;
    let (pin, pad) = (def.symbol.pins[0].clone(), def.footprint.pads[0].clone());
    def.id = "ARRAY_256".into();
    def.name = "256-ball array".into();
    def.category = "IC".into();
    def.refdes_prefix = "U".into();
    def.symbol.pins.clear();
    def.footprint.pads.clear();
    def.pin_map.clear();
    for k in 0..256 {
        let (c, r) = ((k % 16) as f64, (k / 16) as f64);
        let mut pin = pin.clone();
        pin.number = (k + 1).to_string();
        pin.name = format!("B{}", k + 1);
        pin.electrical_type = PinType::Passive;
        pin.position = Point::mm(2.54 * c - 19.05, 2.54 * r - 19.05);
        let mut pad = pad.clone();
        pad.number = pin.number.clone();
        pad.shape = PadShape::Circle;
        pad.position = Point::mm(c - 7.5, r - 7.5);
        (pad.size_x, pad.size_y) = (mm(0.5), mm(0.5));
        def.pin_map
            .insert(pin.number.clone(), vec![pad.number.clone()]);
        def.symbol.pins.push(pin);
        def.footprint.pads.push(pad);
    }
    (
        def.footprint.courtyard_half_w,
        def.footprint.courtyard_half_h,
    ) = (mm(8.8), mm(8.8));
    Some(def)
}

/// The board. With `parked` > 0 the last `parked` parts stand in a column far off the board, as
/// they do after a synchronisation, without copper of their own.
pub fn build(parked: usize) -> Project {
    let mut p = Project::new("Measured board");
    let sheet = p.schematic.sheets.keys().next().cloned();
    p.pcb.board.outline = crate::script::rect(0.0, 0.0, SIZE.0, SIZE.1);
    p.pcb.board.stackup = Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", 4.5);
    p.constraints.min_track_width = mm(0.1);
    p.constraints.min_clearance = mm(0.1);
    p.constraints.min_drill = mm(0.2);
    p.constraints.min_annular_ring = mm(0.1);
    p.constraints.default_class.clearance = mm(0.1);
    p.constraints.default_class.track_width = mm(WIDTH);
    p.constraints.net_voltages_v.insert("GND".into(), 0.0);
    for (net, volts, amps) in RAILS {
        p.constraints.net_voltages_v.insert(net.into(), volts);
        p.constraints.net_currents_a.insert(net.into(), amps);
    }
    for id in ["R_0603", "C_0603"] {
        builtin(&mut p, id);
    }
    if let Some(def) = ball_array() {
        p.library.insert(def.id.clone(), def);
    }
    let sheet = sheet.unwrap_or_else(|| "sheet".into());
    let mut b = Builder { p, sheet, n: 0 };

    let middle = (SIZE.0 / 2.0, SIZE.1 / 2.0);
    let mut balls = vec![];
    for k in 0..256usize {
        let net = match k % 8 {
            0 | 3 | 6 => "GND".to_string(),
            1 => RAILS[k / 8 % RAILS.len()].0.to_string(),
            _ => format!("SIG_{k}"),
        };
        balls.push(((k + 1).to_string(), net));
    }
    b.part("ARRAY_256", "U1", middle, &balls);
    for (k, (_, net)) in balls.iter().enumerate() {
        // A dog-bone to a via between the balls.
        let ball = (
            middle.0 + (k % 16) as f64 - 7.5,
            middle.1 + (k / 16) as f64 - 7.5,
        );
        let hole = (ball.0 + 0.5, ball.1 + 0.5);
        b.track(CopperLayer::Top, net, ball, hole);
        b.via(net, hole);
    }

    let mut cells = vec![];
    let (cols, rows) = (
        ((SIZE.0 - 3.0) / CELL.0) as usize,
        ((SIZE.1 - 3.0) / CELL.1) as usize,
    );
    for r in 0..rows {
        for c in 0..cols {
            let at = (3.0 + CELL.0 * c as f64, 2.6 + CELL.1 * r as f64);
            let near = |a: f64, m: f64, half: f64| (a - m).abs() < ARRAY + half;
            if !(near(at.0, middle.0, 1.7) && near(at.1, middle.1, 1.4)) {
                cells.push(at);
            }
        }
    }
    let signals: Vec<String> = balls
        .iter()
        .map(|(_, n)| n.clone())
        .filter(|n| n.starts_with("SIG"))
        .collect();
    let placed = cells.len().saturating_sub(parked);
    for (i, cell) in cells.iter().enumerate() {
        let (def, one, two) = if i % 3 == 0 {
            ("C_0603", RAILS[i / 3 % RAILS.len()].0.into(), "GND".into())
        } else {
            let from = signals[i % signals.len()].clone();
            ("R_0603", from, format!("NET_{}", i / 2))
        };
        let refdes = format!("{}{}", &def[..1], i + 1);
        let nets: [(String, String); 2] = [("1".into(), one), ("2".into(), two)];
        if i >= placed {
            let at = (-60.0, 80.0 + 13.0 * (i - placed) as f64);
            b.part(def, &refdes, at, &nets);
            continue;
        }
        b.part(def, &refdes, *cell, &nets);
        for (side, (_, net)) in [-1.0, 1.0].into_iter().zip(&nets) {
            // From the pad to a via beside the part, then a short run on two inner layers and the
            // bottom that stays inside the cell.
            let pad = (cell.0 + side * 0.8, cell.1);
            let knee = (cell.0 + side * 0.8, cell.1 + 0.6);
            let hole = (cell.0 + side * 0.8, cell.1 + 1.0);
            b.track(CopperLayer::Top, net, pad, knee);
            b.track(CopperLayer::Top, net, knee, hole);
            b.via(net, hole);
            for layer in [CopperLayer::Inner(2), CopperLayer::Bottom] {
                let end = (hole.0 + side * 0.4, hole.1 - 1.9);
                b.track(layer, net, hole, (end.0, hole.1 - 0.4));
                b.track(layer, net, (end.0, hole.1 - 0.4), end);
            }
        }
    }

    let edge = 0.5;
    let whole = ((edge, edge), (SIZE.0 - edge, SIZE.1 - edge));
    for layer in [
        CopperLayer::Top,
        CopperLayer::Inner(1),
        CopperLayer::Inner(4),
        CopperLayer::Bottom,
    ] {
        b.zone(layer, "GND", whole.0, whole.1);
    }
    // Ten rail pours on one inner layer.
    for k in 0..10 {
        let (x, y) = ((k % 5) as f64 * 19.8 + 0.5, (k / 5) as f64 * 37.0 + 0.5);
        let net = RAILS[k % RAILS.len()].0;
        b.zone(CopperLayer::Inner(3), net, (x, y), (x + 19.4, y + 36.6));
    }
    // Small pours over the parts, on three layers.
    for k in 0..86 {
        let (x, y) = ((k % 10) as f64 * 9.8 + 1.0, (k / 10) as f64 * 8.1 + 1.0);
        let layer = [CopperLayer::Top, CopperLayer::Inner(2), CopperLayer::Bottom][k % 3];
        let net = RAILS[k % RAILS.len()].0;
        b.zone(layer, net, (x, y), (x + 7.0, y + 5.5));
    }
    b.p
}
