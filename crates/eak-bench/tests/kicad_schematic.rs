//! The KiCad schematic export has EAK's nets. The emitted files are read the way KiCad reads them:
//! pins come from the embedded symbols, coordinates run down, a symbol is turned and then
//! mirrored, wires join at their ends and, between them, only at a junction.

use eak_bench::schematics::{cases, eak_nets, Nets};
use eak_core::sexpr::{parse, Limits, Node};
use eak_library::kicad_schematic::{export_kicad_sch, SchematicFile};
use std::collections::{BTreeMap, BTreeSet};

type At = (i64, i64);

fn word(n: &Node, i: usize) -> &str {
    n.as_list().and_then(|v| v.get(i)?.text()).unwrap()
}

fn number(n: &Node, i: usize) -> i64 {
    (word(n, i).parse::<f64>().unwrap() * 1e6).round() as i64
}

fn at(n: &Node) -> At {
    let at = n.child("at").unwrap();
    (number(at, 1), number(at, 2))
}

fn property(n: &Node, key: &str) -> String {
    let mut all = n.children("property");
    word(all.find(|p| word(p, 1) == key).unwrap(), 2).to_string()
}

/// One sheet file: its pins, wires, labels and junctions in sheet coordinates.
#[derive(Default)]
struct Page {
    pins: Vec<(At, String)>,
    wires: Vec<(At, At)>,
    labels: Vec<(At, String, bool)>,
    junctions: Vec<At>,
}

fn page(text: &str) -> Page {
    let root = parse(text, Limits::default()).unwrap();
    let mut library: BTreeMap<String, Vec<(String, At)>> = BTreeMap::new();
    for symbol in root.child("lib_symbols").unwrap().children("symbol") {
        let units = symbol.children("symbol");
        let pins = units.flat_map(|u| u.children("pin"));
        let pins = pins.map(|p| (word(p.child("number").unwrap(), 1).to_string(), at(p)));
        library.insert(word(symbol, 1).to_string(), pins.collect());
    }
    let mut out = Page::default();
    for symbol in root.children("symbol") {
        let id = word(symbol.child("lib_id").unwrap(), 1);
        let pins = library.get(id);
        let pins = pins.unwrap_or_else(|| panic!("{id} is not embedded"));
        assert!(!pins.is_empty(), "{id} has no pins");
        assert!(property(symbol, "Footprint").starts_with("EAK:"));
        let (x0, y0) = at(symbol);
        let turn = word(symbol.child("at").unwrap(), 3);
        let mirrored = symbol.child("mirror").is_some();
        for (pin, (x, y)) in pins {
            // A symbol library measures Y upwards, a sheet downwards.
            let (x, y) = (*x, -*y);
            let (x, y) = match turn {
                "0" => (x, y),
                "90" => (y, -x),
                "180" => (-x, -y),
                "270" => (-y, x),
                other => panic!("angle {other}"),
            };
            let x = if mirrored { -x } else { x };
            let name = format!("{}.{pin}", property(symbol, "Reference"));
            out.pins.push(((x0 + x, y0 + y), name));
        }
    }
    for wire in root.children("wire") {
        let ends: Vec<At> = wire
            .child("pts")
            .unwrap()
            .children("xy")
            .map(|p| (number(p, 1), number(p, 2)))
            .collect();
        out.wires.push((ends[0], ends[1]));
    }
    for (head, global) in [("label", false), ("global_label", true)] {
        for label in root.children(head) {
            let name = word(label, 1).to_string();
            out.labels.push((at(label), name, global));
        }
    }
    out.junctions = root.children("junction").map(at).collect();
    out
}

fn on_wire(p: At, (a, b): (At, At)) -> bool {
    let left = (b.0 - a.0) as i128 * (p.1 - a.1) as i128;
    let right = (b.1 - a.1) as i128 * (p.0 - a.0) as i128;
    let within = |p: i64, a: i64, b: i64| a.min(b) <= p && p <= a.max(b);
    left == right && within(p.0, a.0, b.0) && within(p.1, a.1, b.1)
}

/// Groups of equal keys: joining a pair of keys merges their groups.
#[derive(Default)]
struct Groups(BTreeMap<String, String>);

impl Groups {
    fn root(&self, key: &str) -> String {
        let mut key = key.to_string();
        while let Some(next) = self.0.get(&key) {
            key = next.clone();
        }
        key
    }

    fn join(&mut self, a: &str, b: &str) {
        let (a, b) = (self.root(a), self.root(b));
        if a != b {
            self.0.insert(a, b);
        }
    }
}

/// The nets of the pages, which only global labels join.
fn nets(pages: &[Page]) -> Nets {
    let mut groups = Groups::default();
    for (i, page) in pages.iter().enumerate() {
        let point = |p: At| format!("{i} {} {}", p.0, p.1);
        for wire in &page.wires {
            groups.join(&point(wire.0), &point(wire.1));
            let labels = page.labels.iter().map(|l| l.0);
            for p in labels.chain(page.junctions.iter().copied()) {
                if on_wire(p, *wire) {
                    groups.join(&point(p), &point(wire.0));
                }
            }
        }
        for (p, name, global) in &page.labels {
            let name = if *global {
                format!("global {name}")
            } else {
                format!("local {i} {name}")
            };
            groups.join(&point(*p), &name);
        }
    }
    let mut out: BTreeMap<String, _> = BTreeMap::new();
    for (i, page) in pages.iter().enumerate() {
        for (p, pin) in &page.pins {
            let net = groups.root(&format!("{i} {} {}", p.0, p.1));
            let pins: &mut BTreeSet<String> = out.entry(net).or_default();
            pins.insert(pin.clone());
        }
    }
    out.into_values().collect()
}

/// The files a reader reaches from the first one.
fn reached(files: &[SchematicFile]) -> Vec<&SchematicFile> {
    let root = parse(&files[0].text, Limits::default()).unwrap();
    let names: Vec<String> = root
        .children("sheet")
        .map(|s| property(s, "Sheetfile"))
        .collect();
    if names.is_empty() {
        return vec![&files[0]];
    }
    let file = |name: &String| files.iter().find(|f| f.file_name == *name);
    names.iter().map(|n| file(n).unwrap()).collect()
}

#[test]
fn the_exported_schematic_has_the_nets_of_the_project() {
    for (name, p) in cases() {
        let files = export_kicad_sch(&p, name);
        let reached = reached(&files);
        let pages: Vec<Page> = reached.iter().map(|f| page(&f.text)).collect();
        let want: Nets = eak_nets(&p).into_values().collect();
        let got = nets(&pages);
        let missing: Vec<_> = want.difference(&got).collect();
        let extra: Vec<_> = got.difference(&want).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{name}: missing {missing:?}, extra {extra:?}"
        );
    }
}

#[test]
fn the_cases_cover_what_they_claim() {
    let cases: BTreeMap<_, _> = cases().into_iter().collect();
    let orientations = eak_nets(&cases["orientations"]);
    // Pin 1 of the part in all eight orientations.
    assert_eq!(orientations["P1"].len(), 8);
    let four = |s: usize| (1..=4).map(move |n| format!("J{}.1", 10 * s + n));
    for s in [0, 1] {
        // Joined by the wire, the tee and the pin on the wire, and by the name with a sixth.
        let mut want: BTreeSet<String> = four(s).collect();
        want.insert(format!("J{}.1", 10 * s + 6));
        let found = orientations.values().any(|pins| *pins == want);
        assert!(found, "{want:?}");
    }
    assert_eq!(orientations["OFF"].len(), 2);

    let blocks = &cases["blocks"].schematic;
    let sheets = blocks.symbols.values().map(|s| &s.sheet_id);
    let sheets: BTreeSet<_> = sheets.collect();
    assert!(sheets.len() >= 5, "only {} blocks placed", sheets.len());
}
