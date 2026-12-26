//! `make_part` (ADR-0103): a library part from a package name and a pin table. The geometry comes
//! from `eak_core::package`; the part enters through `UpsertComponentDefinition` like any other.

use crate::tools::{fail, props, str_schema, ErrorCode, Fail};
use eak_core::builtin::make::{part, PartSpec};
use eak_core::package::FAMILIES;
use eak_core::Project;
use eak_runtime::Command;
use serde_json::{json, Value};

pub const MAKE: &str = "make_part";

pub fn description() -> String {
    let names: Vec<&str> = FAMILIES.iter().map(|f| f.1).collect();
    format!(
        "Create a library part from a package name and a pin table, through Engine::execute at expected_revision. EAK draws the land pattern, courtyard, symbol and pin map: never write pad coordinates. Take the pins and dimensions from the datasheet; a missing dimension, pin or pad is named in the error, and nothing is guessed. The part is recorded as unverified. The result lists the assumptions, the thermal vias of an exposed pad and the escape of a ball grid. Packages: {}.",
        names.join("; ")
    )
}

pub fn schema() -> Value {
    let mm = |d: &str| json!({"type": "number", "description": format!("{d}, mm")});
    let count = |d: &str| json!({"type": "integer", "minimum": 1, "description": d});
    let types = [
        "input",
        "output",
        "bidirectional",
        "passive",
        "power_in",
        "power_out",
        "open_collector",
        "no_connect",
    ];
    props(
        json!({
            "expected_revision": {"type": "integer", "minimum": 0},
            "component_id": str_schema("id of the new part, e.g. TPS62130_VQFN-16"),
            "name": str_schema("what it is, for the search: Buck converter 3 to 17 V, 3 A"),
            "category": str_schema("Power, Interface, Sensor, Memory, Amplifier, Transistor, Diode, Capacitor, Resistor, Inductor, Connector, Crystal, Fuse, ..."),
            "refdes_prefix": str_schema("reference letters; default by category"),
            "value": str_schema("value shown on the schematic; default: mpn, then the id"),
            "manufacturer": str_schema("together with mpn"),
            "mpn": str_schema("exact orderable part number; never guess one"),
            "datasheet": str_schema("URL of the datasheet"),
            "package": {
                "type": "object",
                "description": "name such as \"QFN-48 7x7 P0.5 EP5.6x5.6\"; the other fields add to it or override it",
                "properties": {
                    "name": str_schema("package name with pin count, body, pitch and exposed pad"),
                    "pins": count("lead count"),
                    "pitch_mm": mm("lead pitch"),
                    "body_x_mm": mm("body across the lead rows"),
                    "body_y_mm": mm("body along the lead rows"),
                    "span_mm": mm("lead tip to lead tip"),
                    "lead_length_mm": mm("soldered part of a lead"),
                    "ep_x_mm": mm("exposed pad width"),
                    "ep_y_mm": mm("exposed pad height"),
                    "height_mm": mm("largest body height"),
                    "rows": count("rows of a grid, or leads on the left side"),
                    "columns": count("columns of a grid, or leads on the bottom side"),
                    "omit": {"type": "array", "items": {"type": "string"}, "description": "ball positions that do not exist: C3 or a block C3:F6"},
                    "ball_mm": mm("ball diameter"),
                    "pad_mm": mm("pad diameter or side"),
                    "drill_mm": mm("hole diameter"),
                },
                "required": ["name"],
                "additionalProperties": false,
            },
            "pins": {
                "type": "array",
                "description": "every pin of the datasheet, the exposed pad too; not needed for resistors, capacitors, inductors, diodes (1 cathode, 2 anode) and connectors",
                "items": {
                    "type": "object",
                    "properties": {
                        "number": str_schema("pin or ball number"),
                        "name": str_schema("pin name"),
                        "type": {"type": "string", "enum": types},
                        "pads": {"type": "array", "items": {"type": "string"}, "description": "all pads or balls of this pin when there are several"},
                    },
                    "required": ["number", "name", "type"],
                    "additionalProperties": false,
                },
            },
            "pin_source": str_schema("document and page the pin table was read from"),
            "ratings": {
                "type": "array",
                "description": "limits in V, A, Ω, W, F, C, °C/W; a name no rule reads is answered with the right one",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": str_schema("e.g. input_voltage_max, output_current_max, vds_max, saturation_current, theta_ja"),
                        "value": {"type": "number"},
                        "unit": str_schema("SI unit"),
                        "source": str_schema("document and page; without it the rating counts as asserted only"),
                    },
                    "required": ["name", "value", "unit"],
                    "additionalProperties": false,
                },
            },
            "kind": str_schema("drawing: n or p (MOSFET), npn or pnp, schottky, zener, tvs, polarised (capacitor)"),
            "replace": {"type": "boolean", "description": "allow overwriting a part with this id; default false"},
        }),
        &["expected_revision", "component_id", "category", "package"],
    )
}

pub(crate) fn build(args: &Value, project: &Project) -> Result<(Command, Value), Fail> {
    let invalid = |msg: String| fail(ErrorCode::InvalidArguments, msg);
    let mut spec = args.clone();
    let replace = spec["replace"].as_bool() == Some(true);
    if let Some(o) = spec.as_object_mut() {
        o.remove("replace");
        for k in [
            "expected_revision",
            crate::tools::PLANNED_AT,
            crate::intake::PLAN,
        ] {
            o.remove(k);
        }
    }
    let spec: PartSpec = serde_json::from_value(spec).map_err(|e| invalid(e.to_string()))?;
    let id = &spec.component_id;
    let taken = project.library.contains_key(id) || eak_core::builtin::get(id).is_some();
    if taken && !replace {
        return Err(crate::parts::taken_name(id));
    }
    let sources = spec.ratings.iter().filter_map(|r| r.source.as_deref());
    let mut texts = sources.chain(spec.pin_source.as_deref());
    if texts.any(|t| t.contains("engineer-verified")) {
        return Err(invalid(
            "a new part cannot be marked engineer-verified; a person reviews it afterwards".into(),
        ));
    }
    let made = part(&spec).map_err(invalid)?;
    let notes = json!({
        "component_id": made.def.id,
        "footprint": made.def.footprint.name,
        "pads": made.def.footprint.pads.len(),
        "assumptions": made.basis,
        "thermal_vias": made.thermal_vias,
        "fanout": made.fanout,
        "verification": "unverified: compare pin table and land pattern with the datasheet",
    });
    let definition = Box::new(made.def);
    Ok((Command::UpsertComponentDefinition { definition }, notes))
}
