//! A part from a package name and a pin table (ADR-0103): symbol, pin map and courtyard are drawn
//! here, so an agent states facts from the datasheet and never coordinates.

use super::starter::zener;
use super::*;
use crate::package::{generate, Fanout, PackageSpec, ThermalVias};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinSpec {
    /// Pad number, or any name when `pads` lists the pads.
    pub number: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: PinType,
    /// Every pad or ball of this pin; default: the pad with the pin's number.
    #[serde(default)]
    pub pads: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatingSpec {
    pub name: String,
    pub value: f64,
    pub unit: String,
    /// Document the value was read in; without one the rating is only asserted.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartSpec {
    pub component_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub category: String,
    #[serde(default)]
    pub refdes_prefix: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub manufacturer: Option<String>,
    #[serde(default)]
    pub mpn: Option<String>,
    #[serde(default)]
    pub datasheet: Option<String>,
    pub package: PackageSpec,
    /// May be left out for two-terminal passives, diodes and connectors.
    #[serde(default)]
    pub pins: Vec<PinSpec>,
    #[serde(default)]
    pub ratings: Vec<RatingSpec>,
    /// Where the pin table was read.
    #[serde(default)]
    pub pin_source: Option<String>,
    /// Drawing of a transistor or diode: `n`, `p`, `npn`, `pnp`, `schottky`, `zener`, `tvs`.
    #[serde(default)]
    pub kind: Option<String>,
}

/// The parts of `parts.json`: the same facts a caller of `make_part` gives.
pub(super) fn table() -> Vec<ComponentDef> {
    let specs: Vec<PartSpec> =
        serde_json::from_str(include_str!("parts.json")).expect("parts.json is valid");
    let made = specs.iter().map(|s| match part(s) {
        Ok(m) => m.def,
        Err(e) => panic!("{}: {e}", s.component_id),
    });
    made.collect()
}

/// A drawn part and what the caller must know about it.
#[derive(Debug, Clone)]
pub struct Made {
    pub def: ComponentDef,
    pub basis: Vec<String>,
    pub thermal_vias: Option<ThermalVias>,
    pub fanout: Option<Fanout>,
}

fn prefix_of(category: &str) -> &'static str {
    match category {
        "Resistor" => "R",
        "Capacitor" => "C",
        "Inductor" => "L",
        "Ferrite bead" => "FB",
        "Diode" | "LED" => "D",
        "Transistor" => "Q",
        "Connector" => "J",
        "Crystal" => "Y",
        "Switch" => "SW",
        "Relay" => "K",
        "Fuse" => "F",
        "Test point" => "TP",
        "Mechanical" => "H",
        _ => "U",
    }
}

fn is_ground(name: &str) -> bool {
    let n = name.to_uppercase();
    let n = n.trim_start_matches(['A', 'D', 'P']);
    n.starts_with("GND") || n.starts_with("VSS") || n == "EP"
}

/// The pins a two-terminal part or a connector has without being told.
fn usual_pins(category: &str, pads: &[&str], kind: Option<&str>) -> Vec<PinSpec> {
    let names: Vec<String> = match (category, pads.len()) {
        ("Resistor" | "Inductor" | "Ferrite bead" | "Fuse", 2) => vec!["~".into(); 2],
        ("Capacitor", 2) if kind == Some("polarised") => vec!["+".into(), "-".into()],
        ("Capacitor", 2) => vec!["~".into(); 2],
        ("Diode" | "LED", 2) => vec!["K".into(), "A".into()],
        ("Crystal", 2) => vec!["1".into(), "2".into()],
        ("Connector", _) => pads.iter().map(|p| format!("P{p}")).collect(),
        ("Test point", 1) => vec!["TP".into()],
        _ => return vec![],
    };
    pads.iter()
        .zip(names)
        .map(|(number, name)| PinSpec {
            number: number.to_string(),
            name,
            kind: PinType::Passive,
            pads: vec![],
        })
        .collect()
}

/// Box symbol: supplies and inputs on the left, outputs on the right, grounds at the bottom left,
/// no-connects at the bottom right.
fn box_of(pins: &[PinSpec]) -> SymbolDef {
    let (mut left, mut right, mut free, mut ground, mut unused) =
        (vec![], vec![], vec![], vec![], vec![]);
    for p in pins {
        match p.kind {
            _ if is_ground(&p.name) => ground.push(p),
            PinType::PowerIn | PinType::Input => left.push(p),
            PinType::Output | PinType::PowerOut | PinType::OpenCollector => right.push(p),
            PinType::NoConnect => unused.push(p),
            PinType::Bidirectional | PinType::Passive => free.push(p),
        }
    }
    // Supplies above the inputs.
    left.sort_by_key(|p| p.kind != PinType::PowerIn);
    let fixed = (left.len() + ground.len(), right.len() + unused.len());
    let to_left = ((free.len() + fixed.1).saturating_sub(fixed.0) / 2).min(free.len());
    let rest = free.split_off(to_left);
    left.extend(free);
    left.extend(ground);
    right.extend(rest);
    right.extend(unused);
    let widest = |side: &[&PinSpec]| side.iter().map(|p| p.name.chars().count()).max();
    let chars = widest(&left).unwrap_or(0) + widest(&right).unwrap_or(0);
    let half_w = (((chars as f64 * 1.1 + 4.0) / 2.0 / 2.54).ceil() * 2.54).max(5.08);
    let rows = left.len().max(right.len());
    let top = 2.54 * (rows / 2) as f64;
    let mut out = vec![];
    for (side, sign) in [(&left, -1.0), (&right, 1.0)] {
        for (i, p) in side.iter().enumerate() {
            let y = top - 2.54 * i as f64;
            out.push(pin(&p.number, &p.name, p.kind, sign * (half_w + 2.54), y));
        }
    }
    let mut s = SymbolDef {
        graphics: Vec::new(),
        pins: out,
        body_half_w: mm(half_w),
        body_half_h: mm(top + 2.54),
    };
    s.upgrade_box();
    s
}

/// The usual drawing of a discrete part, when the pins are the ones it needs.
fn discrete(category: &str, kind: Option<&str>, pins: &[PinSpec]) -> Option<SymbolDef> {
    let kind = kind.map(str::to_lowercase);
    let kind = kind.as_deref();
    let find = |names: &[&str]| {
        let hit = pins
            .iter()
            .find(|p| names.contains(&p.name.to_uppercase().as_str()));
        hit.cloned()
    };
    let body = |pins: Vec<SymbolPin>, w: f64, h: f64| SymbolDef {
        graphics: Vec::new(),
        pins,
        body_half_w: mm(w),
        body_half_h: mm(h),
    };
    if category == "Transistor" && pins.len() == 3 {
        let mos = find(&["G"]).is_some();
        let [a, b, c] = if mos {
            [find(&["G"])?, find(&["S"])?, find(&["D"])?]
        } else {
            [find(&["B"])?, find(&["E"])?, find(&["C"])?]
        };
        let mut s = body(
            vec![
                pin(&a.number, &a.name, a.kind, -5.08, 0.0),
                pin(&b.number, &b.name, b.kind, 2.54, -5.08),
                pin(&c.number, &c.name, c.kind, 2.54, 5.08),
            ],
            2.54,
            3.81,
        );
        if mos {
            transistor(&mut s, mosfet(kind == Some("p")), -1.27);
        } else {
            transistor(&mut s, bjt(kind == Some("pnp")), -0.64);
        }
        return Some(s);
    }
    if category == "Crystal" {
        let (case, ends): (Vec<&PinSpec>, Vec<&PinSpec>) =
            pins.iter().partition(|p| is_ground(&p.name));
        let [a, b] = ends[..] else {
            return None;
        };
        let mut list = vec![
            pin(&a.number, &a.name, a.kind, -5.08, 0.0),
            pin(&b.number, &b.name, b.kind, 5.08, 0.0),
        ];
        match case[..] {
            [] => {}
            [c] => list.push(pin(&c.number, &c.name, c.kind, 0.0, -5.08)),
            _ => return None,
        }
        let mut s = body(list, 2.54, if case.is_empty() { 1.27 } else { 2.54 });
        crystal(&mut s);
        return Some(s);
    }
    let [a, b] = pins else {
        return None;
    };
    // The cathode and the positive plate are drawn on the left.
    let (a, b) = match b.name.to_uppercase().as_str() {
        "K" | "+" | "CATHODE" => (b, a),
        _ => (a, b),
    };
    let polar = a.name == "+";
    let (graphics, inner, h) = match category {
        "Resistor" => (resistor(), 2.54, 1.0),
        "Capacitor" if polar => (capacitor_polarised(), 0.38, 1.0),
        "Capacitor" => (capacitor(), 0.38, 1.0),
        "Inductor" => (inductor(), 2.54, 1.0),
        "Ferrite bead" => (
            vec![
                rect((-2.0, -0.8), (2.0, 0.8), LineStyle::Solid),
                line((-1.0, -0.8), (0.0, 0.8)),
                line((0.0, -0.8), (1.0, 0.8)),
            ],
            2.0,
            1.0,
        ),
        "Fuse" => (
            vec![
                rect((-2.54, -1.0), (2.54, 1.0), LineStyle::Solid),
                line((-2.54, 0.0), (2.54, 0.0)),
            ],
            2.54,
            1.0,
        ),
        "LED" => (diode("LED"), 1.0, 1.0),
        "Diode" => match kind {
            Some("schottky") => (diode("Schottky"), 1.0, 1.0),
            Some("zener" | "tvs") => (zener(), 1.0, 1.0),
            _ => (diode("Diode"), 1.0, 1.0),
        },
        _ => return None,
    };
    let mut s = body(
        vec![
            pin(&a.number, &a.name, a.kind, -5.08, 0.0),
            pin(&b.number, &b.name, b.kind, 5.08, 0.0),
        ],
        2.54,
        h,
    );
    two_terminal(&mut s, graphics, inner);
    Some(s)
}

/// Draws the part. The error names every pin, pad or dimension that is missing.
pub fn part(spec: &PartSpec) -> Result<Made, String> {
    let id = spec.component_id.trim();
    if id.is_empty() || crate::kicad_import::sanitize_item_id(id) != id {
        return Err("component_id may hold letters, digits and . _ + / - only".into());
    }
    if spec.manufacturer.is_some() != spec.mpn.is_some() {
        return Err("give manufacturer and mpn together, or neither for a generic part".into());
    }
    let mut package = generate(&spec.package)?;
    let prefix = match &spec.refdes_prefix {
        Some(p) => p.clone(),
        None => prefix_of(&spec.category).to_string(),
    };
    // R_0603 and C_0603 are the names people look for; the land is the same.
    if let Some(size) = package.footprint.name.strip_prefix("CHIP_") {
        package.footprint.name = format!("{prefix}_{size}");
    }
    let copper: Vec<&str> = package
        .footprint
        .pads
        .iter()
        .filter(|p| p.has_copper())
        .map(|p| p.number.as_str())
        .collect();
    let pins = if spec.pins.is_empty() {
        usual_pins(&spec.category, &copper, spec.kind.as_deref())
    } else {
        spec.pins.clone()
    };
    if pins.is_empty() && !copper.is_empty() {
        return Err(format!(
            "pins: list every pin from the datasheet as {{number, name, type}}; {} has the pads {}",
            package.footprint.name,
            some(&copper)
        ));
    }
    let mut pin_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut used: BTreeSet<&str> = BTreeSet::new();
    for p in &pins {
        let pads = if p.pads.is_empty() {
            vec![p.number.clone()]
        } else {
            p.pads.clone()
        };
        for pad in &pads {
            let Some(real) = copper.iter().find(|c| **c == pad.as_str()) else {
                return Err(format!(
                    "pin {} ({}): {} has no pad {pad}; its pads are {}",
                    p.number,
                    p.name,
                    package.footprint.name,
                    some(&copper)
                ));
            };
            if !used.insert(*real) {
                return Err(format!(
                    "pad {pad} is on two pins; give each pad to one pin"
                ));
            }
        }
        if pin_map.insert(p.number.clone(), pads).is_some() {
            return Err(format!("pin {} is listed twice", p.number));
        }
    }
    let bare: Vec<&str> = copper
        .iter()
        .copied()
        .filter(|c| !used.contains(c))
        .collect();
    if !bare.is_empty() {
        let exposed = package.exposed_pad.as_deref();
        let hint = match exposed.filter(|e| bare.contains(e)) {
            Some(e) => format!("; {e} is the exposed pad: the datasheet says which net it takes"),
            None => String::new(),
        };
        return Err(format!(
            "pads without a pin: {}{hint}; add the pins, with type no_connect where the datasheet says so",
            some(&bare)
        ));
    }
    let symbol =
        discrete(&spec.category, spec.kind.as_deref(), &pins).unwrap_or_else(|| box_of(&pins));
    let name = spec.name.clone().unwrap_or_else(|| id.to_string());
    let value = spec.value.clone().or_else(|| spec.mpn.clone());
    let ratings = spec.ratings.iter().map(|r| Rating {
        name: r.name.clone(),
        value: r.value,
        unit: r.unit.clone(),
        source: r.source.clone().unwrap_or_else(|| "unverified".into()),
        verified: false,
    });
    let mut notes = vec![format!(
        "land pattern drawn by EAK from the package name {:?}",
        spec.package.name
    )];
    if let Some(source) = &spec.pin_source {
        notes.push(format!("pins from {source}"));
    }
    if let Some(v) = &package.thermal_vias {
        notes.push(format!(
            "thermal vias for pad {}: {} x {} of {} mm holes on a {} mm grid",
            v.pad, v.columns, v.rows, v.drill_mm, v.pitch_mm
        ));
    }
    let def = ComponentDef {
        id: id.into(),
        name,
        category: spec.category.clone(),
        refdes_prefix: prefix,
        default_value: value.unwrap_or_else(|| id.to_string()),
        manufacturer: spec.manufacturer.clone(),
        mpn: spec.mpn.clone(),
        distributor: None,
        supplier_offers: vec![],
        datasheet: spec.datasheet.clone(),
        symbol,
        footprint: package.footprint,
        pin_map,
        ratings: ratings.collect(),
        model3d: model("#1a1a1a"),
        provenance: format!("unverified; {}", notes.join("; ")),
    };
    let problems = def.validate();
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    Ok(Made {
        def,
        basis: package.basis,
        thermal_vias: package.thermal_vias,
        fanout: package.fanout,
    })
}

fn some(names: &[&str]) -> String {
    let shown = names[..names.len().min(24)].join(", ");
    match names.len() {
        n if n > 24 => format!("{shown} and {} more", n - 24),
        _ => shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land_check::{check, Level};
    use crate::package::FAMILIES;
    use serde_json::json;

    fn make(v: serde_json::Value) -> Result<Made, String> {
        part(&serde_json::from_value(v).unwrap())
    }

    fn pins(n: usize) -> Vec<serde_json::Value> {
        (1..=n)
            .map(|i| json!({"number": i.to_string(), "name": format!("X{i}"), "type": "bidirectional"}))
            .collect()
    }

    /// Every example of the package list is drawn and passes the land checks without a finding.
    #[test]
    fn every_listed_package_is_consistent() {
        let extra = [
            "0201",
            "0402",
            "0603",
            "0805",
            "1206",
            "1210",
            "1812",
            "2010",
            "2512",
            "TSSOP-20",
            "LGA-14 border 2.5x3 P0.5",
            "TSOP-54",
            "HTSSOP-20 EP3x4.2",
            "TQFP-32 7x7 P0.8",
            "BGA-324 15x15 P0.8",
            "WSON-8 6x5 P1.27 EP3.4x4.3",
            "VQFN-24 4x4 P0.5 EP2.6x2.6",
        ];
        let listed = FAMILIES
            .iter()
            .flat_map(|(_, names)| names.split([',', '(']))
            .map(str::trim)
            .filter(|n| {
                n.contains('-') || n.ends_with("PAK") || n.len() == 3 || n.contains("LFPAK")
            })
            .filter(|n| {
                !n.contains("rows")
                    && !n.contains("pins")
                    && !n.contains("columns")
                    && !n.contains("pad_mm")
            });
        let mut seen = 0;
        for name in listed.chain(extra) {
            let mut package = json!({ "name": name });
            if name.starts_with("LGA") {
                package["pad_mm"] = json!(0.3);
            }
            if name.contains("border") {
                (package["rows"], package["columns"]) = (json!(4), json!(3));
            }
            let spec: PackageSpec = serde_json::from_value(package.clone()).unwrap();
            let p = generate(&spec).unwrap_or_else(|e| panic!("{name}: {e}"));
            let numbers = p.footprint.pads.iter().filter(|x| x.has_copper());
            let list: Vec<_> = numbers
                .map(|x| json!({"number": x.number, "name": format!("N{}", x.number), "type": "passive"}))
                .collect();
            if list.is_empty() {
                continue;
            }
            let m = make(
                json!({"component_id": "T", "category": "IC", "package": package, "pins": list}),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            let r = check(&m.def);
            let bad = [r.messages(Level::Error), r.messages(Level::Warning)].concat();
            assert!(bad.is_empty(), "{name}: {bad:?}");
            seen += 1;
        }
        assert!(seen > 40, "{seen}");
    }

    #[test]
    fn a_missing_pin_or_pad_is_named() {
        let base = |p: Vec<serde_json::Value>| {
            json!({"component_id": "U1", "category": "Power", "pins": p,
                "package": {"name": "QFN-16 3x3 P0.5 EP1.7x1.7"}})
        };
        let e = make(base(vec![])).unwrap_err();
        assert!(e.contains("list every pin"), "{e}");
        let e = make(base(pins(16))).unwrap_err();
        assert!(e.contains("17 is the exposed pad"), "{e}");
        let e = make(base(pins(18))).unwrap_err();
        assert!(e.contains("no pad 18"), "{e}");
        let mut twice = pins(17);
        twice[16]["pads"] = json!(["17", "1"]);
        assert!(make(base(twice)).unwrap_err().contains("two pins"));
        assert_eq!(make(base(pins(17))).unwrap().def.symbol.pins.len(), 17);
    }

    #[test]
    fn pins_with_several_pads_and_the_transistor_drawing() {
        let m = make(json!({
            "component_id": "Q1", "category": "Transistor", "kind": "n",
            "package": {"name": "TDSON-8"},
            "pins": [
                {"number": "4", "name": "G", "type": "input"},
                {"number": "1", "name": "S", "type": "passive", "pads": ["1", "2", "3"]},
                {"number": "5", "name": "D", "type": "passive"}
            ],
            "ratings": [{"name": "vds_max", "value": 60, "unit": "V"}]
        }))
        .unwrap();
        assert_eq!(m.def.pin_map["1"], ["1", "2", "3"]);
        assert_eq!(m.def.symbol.graphics, mosfet(false));
        assert_eq!(m.def.refdes_prefix, "Q");
        assert!(m.def.provenance.contains("thermal vias"));
        let r = &m.def.ratings[0];
        assert_eq!(m.def.rating_basis(r), RatingBasis::Asserted);
    }

    #[test]
    fn symbols_stay_on_the_grid_with_grounds_below() {
        let m = make(json!({
            "component_id": "U1", "category": "Power", "package": {"name": "SOIC-8"},
            "pins": [
                {"number": "1", "name": "GND", "type": "power_in"},
                {"number": "2", "name": "VIN", "type": "power_in"},
                {"number": "3", "name": "EN", "type": "input"},
                {"number": "4", "name": "OUT", "type": "power_out"},
                {"number": "5", "name": "SDA_LONGER_NAME", "type": "bidirectional"},
                {"number": "6", "name": "SCL", "type": "bidirectional"},
                {"number": "7", "name": "FB", "type": "input"},
                {"number": "8", "name": "NC", "type": "no_connect"}
            ]
        }))
        .unwrap();
        let at = |n: &str| m.def.pin(n).unwrap().position;
        assert!(at("2").y > at("3").y && at("3").y > at("1").y);
        for p in &m.def.symbol.pins {
            assert_eq!((p.position.x % mm(1.27), p.position.y % mm(1.27)), (0, 0));
        }
    }
}
