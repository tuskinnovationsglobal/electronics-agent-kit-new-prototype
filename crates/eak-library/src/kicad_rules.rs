//! The board's design rules as KiCad reads them: the project file (`.kicad_pro`) with the board
//! minimums and net classes, and the custom rules (`.kicad_dru`) for what those cannot say.
//!
//! The numbers come from `eak_engineering::clearance`, which EAK's own DRC and routers use, so a
//! clearance KiCad reports against these files is a disagreement about geometry, not about rules.
//! Both files must stand beside the board file and share its name.
//!
//! Format: KiCad's public PCB editor manual, "Custom design rules". The last matching rule of the
//! file is the only one that counts, so rules are written with the smallest distance first. No
//! rule can go below a board minimum.

use crate::kicad::{mm_text, quote, Export};
use crate::kicad_project::{board_nets, lose};
use eak_core::geom::{to_mm, Nm};
use eak_core::{Constraints, CopperLayer, NetClass, ObjectClass, Project};
use eak_engineering::clearance::{class_clearance, copper_to_hole, hole_to_hole, required};
use eak_engineering::isolation::effective;
use eak_engineering::silk;
use serde_json::{json, Value};
use std::fmt::Write as _;

/// The name KiCad gives the class of every net without one.
const DEFAULT_CLASS: &str = "Default";

/// The object classes that are copper.
const COPPER: [ObjectClass; 5] = [
    ObjectClass::Track,
    ObjectClass::SmdPad,
    ObjectClass::ThPad,
    ObjectClass::Via,
    ObjectClass::Zone,
];

/// Whether `s` can stand between single quotes in a rule condition and means only itself there.
fn plain(s: &str) -> bool {
    let special = |c: char| c.is_control() || matches!(c, '\'' | '"' | '\\' | '*' | '?');
    !s.is_empty() && !s.contains(special)
}

/// The classes other than the default one that KiCad can hold.
fn named_classes(c: &Constraints) -> impl Iterator<Item = &NetClass> {
    let usable = |n: &&NetClass| plain(&n.name) && n.name != DEFAULT_CLASS;
    c.net_classes.iter().filter(usable)
}

fn class_json(c: &Constraints, class: &NetClass, name: &str) -> Value {
    let mut out = json!({
        "name": name,
        "clearance": to_mm(class.clearance),
        "track_width": to_mm(class.track_width),
        "via_diameter": to_mm(class.via_diameter),
        "via_drill": to_mm(class.via_drill),
    });
    let mut pairs = c.diff_pairs.iter();
    if let Some(d) = pairs.find(|d| c.class_for(&d.positive).name == class.name) {
        if let Some(gap) = d.gap {
            out["diff_pair_gap"] = json!(to_mm(gap));
        }
        if let Some(width) = d.width {
            out["diff_pair_width"] = json!(to_mm(width));
        }
    }
    out
}

/// The `.kicad_pro` file of the board `<stem>.kicad_pcb`: board minimums and net classes.
pub fn export_kicad_pro(project: &Project, stem: &str) -> Export {
    let c = &project.constraints;
    let mut losses = vec![];
    let mut classes = vec![class_json(c, &c.default_class, DEFAULT_CLASS)];
    let mut patterns = vec![];
    let mut unmatched = 0;
    for class in named_classes(c) {
        classes.push(class_json(c, class, &class.name));
        // A net listed in two classes belongs to the first.
        let own = |n: &&String| c.class_for(n).name == class.name;
        for net in class.nets.iter().filter(own) {
            if plain(net) {
                patterns.push(json!({"netclass": class.name, "pattern": net}));
            } else {
                unmatched += 1;
            }
        }
    }
    let unnamed = c.net_classes.len() + 1 - classes.len();
    lose(&mut losses, unnamed, "net classes KiCad cannot name");
    lose(&mut losses, unmatched, "net class members with a wildcard");
    let skews = c.diff_pairs.iter().filter(|d| d.max_skew.is_some());
    lose(&mut losses, skews.count(), "differential pair skew limits");
    lose(&mut losses, c.length_groups.len(), "length groups");
    lose(&mut losses, c.pin_currents.len(), "pin currents");
    lose(&mut losses, c.via_spans.len(), "via span rules");
    lose(&mut losses, c.rules.len(), "check settings");
    let file = json!({
        "board": {"design_settings": {
            "meta": {"version": 2},
            "rules": {
                "min_clearance": to_mm(c.min_clearance),
                "min_copper_edge_clearance": to_mm(c.board_edge_clearance),
                "min_hole_clearance": to_mm(c.min_clearance),
                "min_hole_to_hole": hole_to_hole(c) / 1e6,
                "min_text_height": to_mm(silk::MIN_TEXT_HEIGHT),
                "min_through_hole_diameter": to_mm(c.min_drill),
                "min_track_width": to_mm(c.min_track_width),
                "min_via_annular_width": to_mm(c.min_annular_ring),
                "min_via_diameter": to_mm(c.min_drill + 2 * c.min_annular_ring),
            },
        }},
        "meta": {"filename": format!("{stem}.kicad_pro"), "version": 1},
        "net_settings": {
            "classes": classes,
            "meta": {"version": 3},
            "netclass_patterns": patterns,
        },
    });
    let text = format!("{file:#}\n");
    Export { text, losses }
}

/// One custom rule: at least `min` between the objects `condition` picks.
struct Rule {
    name: String,
    /// `outer` or `inner`; every layer when absent.
    layer: Option<&'static str>,
    /// Empty: every object.
    condition: String,
    constraint: &'static str,
    min: Nm,
}

impl Rule {
    fn new(name: String, condition: String, constraint: &'static str, min: Nm) -> Rule {
        Rule {
            name,
            layer: None,
            condition,
            constraint,
            min,
        }
    }

    fn write(&self, out: &mut String) {
        writeln!(out, "(rule {}", quote(&self.name)).unwrap();
        if let Some(layer) = self.layer {
            writeln!(out, "  (layer {layer})").unwrap();
        }
        if !self.condition.is_empty() {
            writeln!(out, "  (condition \"{}\")", self.condition).unwrap();
        }
        let (what, min) = (self.constraint, mm_text(self.min));
        writeln!(out, "  (constraint {what} (min {min}mm)))").unwrap();
    }
}

/// The condition that object `o` (`A` or `B`) is of `class`; `None` for what is not copper.
fn is_a(o: char, class: ObjectClass) -> Option<String> {
    Some(match class {
        ObjectClass::Track => format!("{o}.Type == 'Track'"),
        ObjectClass::Via => format!("{o}.Type == 'Via'"),
        ObjectClass::Zone => format!("{o}.Type == 'Zone'"),
        ObjectClass::SmdPad => format!("{o}.Pad_Type == 'SMD'"),
        ObjectClass::ThPad => format!("{o}.Pad_Type == 'Through-hole'"),
        ObjectClass::Hole | ObjectClass::Outline | ObjectClass::Silk => return None,
    })
}

fn between_nets(a: &str, b: &str) -> String {
    format!("A.NetName == '{a}' && B.NetName == '{b}'")
}

/// EAK's clearance between the nets `a` and `b` as rules: one, or one for the outer and one for
/// the inner layers where the voltage part differs.
fn net_rules(c: &Constraints, name: &str, a: &str, b: &str) -> Vec<Rule> {
    let need = |layer| required(c, a, b, layer).ceil() as Nm;
    let (outer, inner) = (need(CopperLayer::Top), need(CopperLayer::Inner(1)));
    let rule = |min| Rule::new(name.into(), between_nets(a, b), "clearance", min);
    if outer == inner {
        return vec![rule(outer)];
    }
    let on = |layer, min| Rule {
        layer: Some(layer),
        ..rule(min)
    };
    vec![on("outer", outer), on("inner", inner)]
}

/// The clearance-matrix cells between copper and copper: name, conditions and distance.
fn copper_cells(c: &Constraints) -> Vec<(String, String, Nm)> {
    let cells = c.clearance_matrix.iter();
    cells
        .filter_map(|m| {
            let types = format!("{} && {}", is_a('A', m.a)?, is_a('B', m.b)?);
            let name = format!("{} to {}", m.a.label(), m.b.label());
            Some((name, types, m.clearance.max(c.min_clearance)))
        })
        .collect()
}

/// The `.kicad_dru` file: every rule that is not a board minimum or a net class.
pub fn export_kicad_dru(project: &Project) -> Export {
    // With the isolation domain and the derived voltage of every net.
    let effective = effective(project);
    let c = effective.as_ref();
    let mut losses = vec![];
    let mut rules = vec![];
    let cells = copper_cells(c);
    for (name, types, min) in &cells {
        rules.push(Rule::new(name.clone(), types.clone(), "clearance", *min));
    }

    let mut unnamed = 0;
    for r in &c.net_pair_rules {
        if plain(&r.net_a) && plain(&r.net_b) {
            let name = format!("nets {} and {}", r.net_a, r.net_b);
            rules.extend(net_rules(c, &name, &r.net_a, &r.net_b));
        } else {
            unnamed += 1;
        }
    }
    let nets = board_nets(project);
    let live: Vec<&String> = nets.iter().collect();
    for (i, a) in live.iter().enumerate() {
        for b in &live[i + 1..] {
            let base = class_clearance(c, a, b).max(c.min_clearance) as f64;
            let layers = [CopperLayer::Top, CopperLayer::Inner(1)];
            let raised = layers.iter().any(|l| required(c, a, b, *l) > base);
            if !raised || c.net_pair_clearance(a, b).is_some() {
                continue;
            }
            if plain(a) && plain(b) {
                let name = format!("voltage between {a} and {b}");
                rules.extend(net_rules(c, &name, a, b));
            } else {
                unnamed += 1;
            }
        }
    }

    // A custom rule replaces the net class clearance, also a larger one. Where there are any, the
    // classes take part as rules.
    if !rules.is_empty() {
        let mut others = vec![];
        for class in named_classes(c) {
            let member = format!("A.hasNetclass('{}')", class.name);
            others.push(format!("!{member}"));
            let name = format!("net class {}", class.name);
            rules.push(Rule::new(name, member, "clearance", class.clearance));
        }
        let name = format!("net class {DEFAULT_CLASS}");
        let (rest, min) = (others.join(" && "), c.default_class.clearance);
        rules.push(Rule::new(name, rest, "clearance", min));
    }
    rules.sort_by_key(|r| r.min);

    // The members of a declared pair run at its gap, closer than their class: these come last.
    for d in c.diff_pairs.iter().filter(|d| d.gap.is_some()) {
        let (a, b) = (d.positive.as_str(), d.negative.as_str());
        if !plain(a) || !plain(b) {
            unnamed += 1;
            continue;
        }
        let mut pair = net_rules(c, &format!("differential pair {a} and {b}"), a, b);
        let least = pair.iter().map(|r| r.min).min().unwrap_or(0);
        for (name, types, min) in cells.iter().filter(|x| x.2 > least) {
            for nets in [between_nets(a, b), between_nets(b, a)] {
                let name = format!("differential pair {a} and {b}, {name}");
                let both = format!("{nets} && {types}");
                pair.push(Rule::new(name, both, "clearance", *min));
            }
        }
        pair.sort_by_key(|r| r.min);
        rules.extend(pair);
    }

    // Distances to holes and to the board edge. KiCad does not say which of two objects has the
    // hole, so a rule for pads or vias would also hold for the copper beside their own holes.
    let mut unsaid = 0;
    for class in COPPER {
        let Some(on) = is_a('A', class) else {
            continue;
        };
        let to_hole = copper_to_hole(c, class).ceil() as Nm;
        if to_hole > c.min_clearance {
            if matches!(class, ObjectClass::Track | ObjectClass::Zone) {
                let name = format!("{} to hole", class.label());
                rules.push(Rule::new(name, on.clone(), "hole_clearance", to_hole));
            } else {
                unsaid += 1;
            }
        }
        let to_edge = c.matrix_cell(class, ObjectClass::Outline).unwrap_or(0);
        if to_edge > c.board_edge_clearance {
            let name = format!("{} to board edge", class.label());
            rules.push(Rule::new(name, on, "edge_clearance", to_edge));
        }
    }
    let silk_cells = c.clearance_matrix.iter();
    unsaid += silk_cells
        .filter(|m| m.a == ObjectClass::Silk || m.b == ObjectClass::Silk)
        .count();
    // Their distances are in the rules above, pair by pair; their names and voltages are not.
    let barriers = c.isolation_domains.len();
    lose(
        &mut losses,
        barriers,
        "isolation domains, except as clearances,",
    );
    lose(&mut losses, unnamed, "rules of nets KiCad cannot name");
    lose(&mut losses, unsaid, "hole and silkscreen matrix cells");

    let on_pad = "A.Type == 'Pad'".to_string();
    let (name, min) = ("silkscreen to pad opening".into(), silk::MASK_CLEARANCE);
    rules.push(Rule::new(name, on_pad, "silk_clearance", min));

    let mut text = String::from("(version 1)\n");
    for r in &rules {
        r.write(&mut text);
    }
    Export { text, losses }
}
