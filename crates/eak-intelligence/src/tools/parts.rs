//! `search_parts` and `describe_part` (ADR-0078): find a library part and read what is known, and
//! not known, about it. Both cover the project library and the built-in parts; a project part
//! hides the built-in part with the same id.

use super::schema::{array, integer, num_or_value, obj, string};
use eak_core::builtin::{NEEDS_NO_PASTE, NEEDS_NPTH, NEEDS_SLOT};
use eak_core::{ComponentDef, Project};
use eak_engineering::calc;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const DEFAULT_LIMIT: usize = 25;
const MAX_LIMIT: usize = 200;

/// What every answer says about how far the data can be trusted.
const TRUST: &str = "library data is a starting point: check pinout, land pattern and ratings against the manufacturer's datasheet before ordering a board";

pub(super) fn search_schema() -> Value {
    let range = obj(
        &[
            ("name", string("rating name, e.g. output_current_max")),
            ("min", num_or_value("smallest value, SI base unit")),
            ("max", num_or_value("largest value, SI base unit")),
        ],
        &["name"],
    );
    obj(
        &[
            ("query", string("words matched against id, name, category, footprint, manufacturer, MPN and reference prefix; all must match. Common other names are understood (imu, polyfuse, dc-dc), and 60V, 30A or 1W ask for a rating of at least that")),
            ("category", string("exact category, e.g. MCU, Power, Connector")),
            ("package", string("text in the footprint name, e.g. SOT-23-5, 0603, QFN")),
            ("params", array(range, "rating ranges a part must meet; a part without the rating does not match")),
            ("limit", integer("most parts returned, 1..200, default 25")),
        ],
        &[],
    )
}

pub(super) fn describe_schema() -> Value {
    obj(
        &[("component_id", string("part id, e.g. R_0805"))],
        &["component_id"],
    )
}

/// Every part a design can use, with whether it is in the project library.
pub(super) fn all_parts(p: &Project) -> Vec<(ComponentDef, bool)> {
    let mut defs: Vec<(ComponentDef, bool)> =
        p.library.values().cloned().map(|d| (d, true)).collect();
    for d in eak_core::builtin::components() {
        if !p.library.contains_key(&d.id) {
            defs.push((d, false));
        }
    }
    defs
}

/// Words people search with, and the ones the library uses. The word itself always counts too.
const SAME: &[(&str, &[&str])] = &[
    ("cap", &["capacitor"]),
    ("resettable", &["ptc"]),
    ("polyfuse", &["ptc"]),
    ("choke", &["inductor"]),
    ("coil", &["inductor"]),
    ("xtal", &["crystal"]),
    ("resonator", &["crystal"]),
    ("fet", &["mosfet"]),
    ("nmos", &["n-channel"]),
    ("pmos", &["p-channel"]),
    ("n-mosfet", &["n-channel"]),
    ("p-mosfet", &["p-channel"]),
    ("bjt", &["npn", "pnp"]),
    ("transistor", &["mosfet"]),
    ("ldo", &["linear regulator"]),
    ("regulator", &["ldo", "buck"]),
    ("dcdc", &["buck"]),
    ("dc-dc", &["buck"]),
    ("dc/dc", &["buck"]),
    ("step-down", &["buck"]),
    ("switcher", &["buck"]),
    ("gyro", &["gyroscope"]),
    ("motion", &["accelerometer"]),
    ("optocoupler", &["pc817"]),
    ("opto", &["optocoupler"]),
    ("rs485", &["rs-485"]),
    ("rs422", &["rs-422"]),
    ("usb-c", &["usb_c"]),
    ("type-c", &["usb_c"]),
    ("eeprom", &["at24"]),
    ("nor", &["flash"]),
    ("surge", &["tvs"]),
    ("current-sense", &["shunt"]),
    ("terminal", &["screw terminal"]),
    ("header", &["pin header"]),
    ("button", &["tactile"]),
    ("op-amp", &["opamp", "amplifier"]),
    ("opamp", &["op-amp", "op amp"]),
];

/// Ratings that a voltage or current in a query is compared with.
fn limits(unit: &str) -> &'static [&'static str] {
    match unit {
        "V" => &[
            "voltage",
            "voltage_max",
            "vds_max",
            "vce_max",
            "reverse_voltage_max",
            "input_voltage_max",
            "reverse_standoff_voltage",
        ],
        "A" => &[
            "current",
            "current_max",
            "drain_current_max",
            "collector_current_max",
            "forward_current_max",
            "output_current_max",
            "continuous_current",
            "saturation_current",
        ],
        _ => &["power", "power_max"],
    }
}

/// `60V`, `2.5A`, `500mA`, `1W`: the value and its unit.
fn quantity(word: &str) -> Option<(f64, &'static str)> {
    let unit = match word.chars().last()?.to_ascii_uppercase() {
        'V' => "V",
        'A' => "A",
        'W' => "W",
        _ => return None,
    };
    let number = &word[..word.len() - 1];
    let (number, scale) = match number.strip_suffix('m') {
        Some(n) => (n, 1e-3),
        None => (number, 1.0),
    };
    Some((number.parse::<f64>().ok()? * scale, unit))
}

/// How far the rating of `d` lies above a wanted quantity: 1 is exact. `None`: it does not reach
/// it, or says nothing.
fn margin(d: &ComponentDef, value: f64, unit: &str) -> Option<f64> {
    let of = |name: &str| {
        let mut all = d.ratings.iter().filter(|r| r.unit == unit);
        all.find(|r| r.name == name).map(|r| r.value)
    };
    // A fixed regulator is looked for by its output, or by the input it must stand.
    let output = of("output_voltage").filter(|_| unit == "V");
    if let Some(v) = output {
        if (v - value).abs() <= 0.01 * value {
            return Some(1.0);
        }
        if value < v {
            return None;
        }
    }
    let found = limits(unit).iter().find_map(|n| of(n))?;
    (value > 0.0 && found >= value * 0.999).then_some(found / value)
}

/// Whether one word of a query describes the part: its text, a synonym, or a rating.
fn fits(d: &ComponentDef, word: &str) -> bool {
    if let Some((value, unit)) = quantity(word) {
        return margin(d, value, unit).is_some() || d.matches_query(word);
    }
    let lower = word.to_lowercase();
    let same = SAME.iter().filter(|s| s.0 == lower).flat_map(|s| s.1);
    d.matches_query(word) || same.into_iter().any(|w| d.matches_query(w))
}

/// Order of full matches: the parts whose ratings are closest above the wanted ones.
fn excess(d: &ComponentDef, query: &str) -> f64 {
    let wanted = query.split_whitespace().filter_map(quantity);
    wanted
        .map(|(v, unit)| margin(d, v, unit).unwrap_or(1e3))
        .product()
}

struct Range {
    name: String,
    min: Option<f64>,
    max: Option<f64>,
}

impl Range {
    fn holds(&self, d: &ComponentDef) -> bool {
        d.ratings.iter().any(|r| {
            r.name.eq_ignore_ascii_case(&self.name)
                && self.min.is_none_or(|m| r.value >= m)
                && self.max.is_none_or(|m| r.value <= m)
        })
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim()).filter(|s| !s.is_empty())),
        Some(other) => Err(format!("{key}: expected text, got {other}")),
    }
}

fn bound(v: &Value, key: &str) -> Result<Option<f64>, String> {
    let value = match v.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => calc::parse_value(s),
        Some(_) => None,
    };
    match value {
        Some(x) if x.is_finite() => Ok(Some(x)),
        _ => Err(format!("params: {key} is not a number: {}", v[key])),
    }
}

fn ranges(args: &Value) -> Result<Vec<Range>, String> {
    let list = match args.get("params") {
        None | Some(Value::Null) => return Ok(vec![]),
        Some(Value::Array(list)) => list,
        Some(other) => return Err(format!("params: expected a list, got {other}")),
    };
    let mut out = vec![];
    for v in list {
        let name = text(v, "name")?.ok_or("params: each entry needs a name")?;
        out.push(Range {
            name: name.to_string(),
            min: bound(v, "min")?,
            max: bound(v, "max")?,
        });
    }
    Ok(out)
}

/// What the footprint model could not express for this part (markers in the provenance).
fn geometry_gaps(d: &ComponentDef) -> Vec<&'static str> {
    let mut gaps = vec![];
    if d.provenance.contains(NEEDS_SLOT) {
        gaps.push("needs slotted holes; the pads are drawn with round holes, so the part does not fit as drawn");
    }
    if d.provenance.contains(NEEDS_NPTH) {
        gaps.push("needs non-plated holes; they are drawn as plated pads");
    }
    if d.provenance.contains(NEEDS_NO_PASTE) {
        gaps.push("should get no solder paste; the aperture is shrunk to 0.02 mm");
    }
    gaps
}

fn row(d: &ComponentDef, in_project: bool) -> Value {
    json!({
        "id": d.id, "name": d.name, "category": d.category, "package": d.footprint.name,
        "value": d.default_value, "manufacturer": d.manufacturer, "mpn": d.mpn,
        "pin_count": d.symbol.pins.len(), "in_project": in_project,
        "params": d.ratings.iter().map(|r| json!({
            "name": r.name, "value": r.value, "unit": r.unit, "verified": r.verified,
        })).collect::<Vec<_>>(),
        "geometry_gaps": geometry_gaps(d),
    })
}

pub(super) fn search(args: &Value, p: &Project) -> Result<Value, String> {
    let query = text(args, "query")?.unwrap_or("");
    let category = text(args, "category")?;
    let package = text(args, "package")?.map(str::to_lowercase);
    let ranges = ranges(args)?;
    let limit = match args.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_LIMIT as u64).contains(&n) => n as usize,
            _ => return Err(format!("limit must be 1..{MAX_LIMIT}")),
        },
    };

    let parts = all_parts(p);
    let categories: BTreeSet<&str> = parts.iter().map(|(d, _)| d.category.as_str()).collect();
    let params: BTreeSet<&str> = parts
        .iter()
        .flat_map(|(d, _)| d.ratings.iter().map(|r| r.name.as_str()))
        .collect();
    if let Some(r) = ranges
        .iter()
        .find(|r| !params.iter().any(|n| n.eq_ignore_ascii_case(&r.name)))
    {
        return Err(format!(
            "no part has a rating named {}; known names: {}",
            r.name,
            params.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }

    // Everything but the words is a hard filter.
    let allowed: Vec<&(ComponentDef, bool)> = parts
        .iter()
        .filter(|(d, _)| {
            category.is_none_or(|c| d.category.eq_ignore_ascii_case(c))
                && package
                    .as_ref()
                    .is_none_or(|k| d.footprint.name.to_lowercase().contains(k))
                && ranges.iter().all(|r| r.holds(d))
        })
        .collect();
    let mut hits: Vec<&(ComponentDef, bool)> = allowed
        .iter()
        .copied()
        .filter(|(d, _)| query.split_whitespace().all(|w| fits(d, w)))
        .collect();
    hits.sort_by(|a, b| excess(&a.0, query).total_cmp(&excess(&b.0, query)));
    // No part has every word: offer the parts that have most of them, and say so.
    let partial = hits.is_empty() && !allowed.is_empty();
    if partial {
        let score = |d: &ComponentDef| {
            let words = query.split_whitespace();
            words.filter(|w| fits(d, w)).count()
        };
        hits = allowed;
        hits.retain(|(d, _)| score(d) > 0);
        hits.sort_by_key(|(d, _)| std::cmp::Reverse(score(d)));
    }
    let total = hits.len();
    hits.truncate(limit);
    let rows: Vec<Value> = hits.iter().map(|(d, own)| row(d, *own)).collect();
    Ok(json!({
        "revision": p.revision,
        "total": total,
        "returned": rows.len(),
        "partial_match": partial && total > 0,
        "parts": rows,
        "categories": categories,
        "note": TRUST,
    }))
}

/// Library ids like `id`, the most alike first.
pub fn alike_ids(p: &Project, id: &str) -> Vec<String> {
    let parts = all_parts(p);
    let ids = parts.iter().map(|(d, _)| d.id.as_str());
    let near = super::arguments::alike(id, ids, 5);
    near.into_iter().map(String::from).collect()
}

/// The refusal for a part id nobody has.
pub fn no_part(p: &Project, id: &str) -> String {
    let near = alike_ids(p, id);
    let hint = match near.is_empty() {
        true => String::new(),
        false => format!("; the nearest ids are {}", near.join(", ")),
    };
    format!("no part {id}{hint}; find ids with search_parts")
}

pub(super) fn describe(args: &Value, p: &Project) -> Result<Value, String> {
    let id = text(args, "component_id")?.ok_or("missing required argument component_id")?;
    let (d, in_project) = all_parts(p)
        .into_iter()
        .find(|(d, _)| d.id == id)
        .ok_or_else(|| no_part(p, id))?;

    let map = eak_core::pinmap::check_component(&d);
    let pads = eak_validation::pin_pad::verify(&d);
    let verified = d.ratings.iter().filter(|r| r.verified).count();
    let pins: Vec<Value> = d
        .symbol
        .pins
        .iter()
        .map(|n| {
            json!({
                "number": n.number, "name": n.name, "type": n.electrical_type,
                "offset": n.position, "pads": d.pin_map.get(&n.number),
            })
        })
        .collect();
    Ok(json!({
        "revision": p.revision,
        "id": d.id, "name": d.name, "category": d.category, "value": d.default_value,
        "refdes_prefix": d.refdes_prefix, "in_project": in_project,
        "manufacturer": d.manufacturer, "mpn": d.mpn, "datasheet": d.datasheet,
        "package": d.footprint.name,
        "pins": pins,
        "pads": d.footprint.pads,
        "courtyard_half_size": {"x": d.footprint.courtyard_half_w, "y": d.footprint.courtyard_half_h},
        "courtyard": d.footprint.courtyard,
        "body_height": d.footprint.body_height,
        "body_height_assumed": d.footprint.body_height_assumed,
        "body_cavity": d.footprint.body_cavity,
        "keepouts": d.footprint.keepouts,
        "params": d.ratings,
        "verification": {
            // The checks below compare the definition with itself, never with a datasheet.
            "provenance_claims_engineer_review": d.provenance.contains("engineer-verified"),
            "ratings_verified": verified,
            "ratings_total": d.ratings.len(),
            "provenance": d.provenance,
            "structural_problems": d.validate(),
            "pin_map_blocking": map.blocking(),
            "pin_map_messages": map.messages(),
            "pin_pad_check": pads,
            "land_pattern_check": eak_core::land_check::check(&d),
        },
        "geometry_gaps": geometry_gaps(&d),
        "units": "lengths in integer nm, Y up, seen from the component side",
        "note": TRUST,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(args: Value) -> Vec<String> {
        let v = search(&args, &Project::new("t")).unwrap();
        let parts = v["parts"].as_array().unwrap();
        let ids = parts.iter().map(|p| p["id"].as_str().unwrap().to_string());
        ids.collect()
    }

    fn has(ids: &[String], id: &str) -> bool {
        ids.iter().any(|i| i == id)
    }

    #[test]
    fn words_category_and_package_narrow_the_search() {
        let usb = found(json!({"query": "usb-c receptacle"}));
        assert_eq!(usb, ["USB_C_Receptacle_USB2.0_16P"]);

        let small = found(json!({"query": "ldo", "package": "sot-23-5", "category": "power"}));
        assert!(has(&small, "AP2112K-3.3_SOT-23-5"), "{small:?}");
        assert!(!has(&small, "LD1117S33_SOT-223"), "{small:?}");

        assert_eq!(found(json!({"query": "AO3400A"})), ["AO3400A_SOT-23"]);
    }

    #[test]
    fn everyday_words_and_ratings_find_the_part() {
        for (query, id) in [
            ("imu", "LSM6DSL_LGA-14"),
            ("li-ion charger", "BQ24074_VQFN-16"),
            ("spi flash", "W25Q128JV_SOIC-8W"),
            ("polyfuse", "PTC_1206"),
            ("dc-dc 24V 2A", "AP63203_TSOT-26"),
            ("rs485 isolated", "ISO3082_SOIC-16W"),
            ("gate driver", "LM5109B_SOIC-8"),
            ("ldo 3.3V", "AP2112K-3.3_SOT-23-5"),
        ] {
            let ids = found(json!({"query": query}));
            assert!(has(&ids, id), "{query}: {ids:?}");
        }
        // The closest rating comes first, and nothing below the wanted one is offered.
        let fets = found(json!({"query": "nmos 60V 30A"}));
        assert_eq!(fets[0], "Q_NMOS_60V_30A_DPAK");
        assert!(!fets
            .iter()
            .any(|i| i.contains("_40V_") || i.contains("_20A_")));
        let fuses = found(json!({"query": "fuse"}));
        assert!(
            !fuses.is_empty()
                && !fuses
                    .iter()
                    .any(|i| i.contains("TVS") || i.contains("SMAJ"))
        );
        assert!(!has(
            &found(json!({"query": "ldo 3.3V"})),
            "AMS1117-5.0_SOT-223"
        ));
    }

    #[test]
    fn parameter_ranges_filter_and_accept_engineering_notation() {
        let args = json!({"category": "Power", "params": [
            {"name": "output_current_max", "min": 2}, {"name": "input_voltage_max", "min": "30"},
        ]});
        let bucks = found(args);
        assert!(has(&bucks, "AP63203_TSOT-26") && has(&bucks, "LMR33630_HSOIC-8"));
        assert!(!has(&bucks, "TPS563200_SOT-23-6"), "{bucks:?}"); // 17 V part

        let p = Project::new("t");
        let e = search(&json!({"params": [{"name": "warp"}]}), &p).unwrap_err();
        assert!(e.contains("output_current_max"), "{e}");
        assert!(search(&json!({"limit": 0}), &p).is_err());
        assert!(search(&json!({"query": 7}), &p).is_err());
    }

    #[test]
    fn a_search_nothing_matches_fully_says_it_is_partial() {
        let p = Project::new("t");
        let v = search(&json!({"query": "zirconium crystal"}), &p).unwrap();
        assert_eq!(v["partial_match"], json!(true));
        assert!(v["total"].as_u64().unwrap() > 0);
        let v = search(&json!({"query": "zirconium"}), &p).unwrap();
        assert_eq!(v["total"], json!(0));
        assert_eq!(v["partial_match"], json!(false));
    }

    #[test]
    fn the_limit_cuts_rows_but_not_the_total() {
        let v = search(&json!({"limit": 3}), &Project::new("t")).unwrap();
        assert_eq!(v["returned"], json!(3));
        assert!(v["total"].as_u64().unwrap() > 100);
    }

    #[test]
    fn a_description_shows_pads_and_never_claims_verification() {
        let p = Project::new("t");
        let args = json!({"component_id": "USB_C_Receptacle_USB2.0_16P"});
        let v = describe(&args, &p).unwrap();
        let pins = v["pins"].as_array().unwrap();
        let gnd = pins.iter().find(|n| n["name"] == "GND").unwrap();
        assert_eq!(gnd["pads"], json!(["A1B12", "B1A12"]));
        let check = &v["verification"];
        assert_eq!(check["provenance_claims_engineer_review"], json!(false));
        assert_eq!(check["ratings_verified"], json!(0));
        assert_eq!(check["structural_problems"], json!([]));
        assert_eq!(v["geometry_gaps"], json!([]));
        assert!(describe(&json!({"component_id": "NOPE"}), &p).is_err());
    }
}
