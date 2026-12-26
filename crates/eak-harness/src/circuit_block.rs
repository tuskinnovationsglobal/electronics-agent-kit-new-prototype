//! `add_circuit_block` (ADR-0077): the agent-facing name of the `AddCircuitBlock` command, and
//! the report a design call returns with it: which parts and nets were made, and every computed
//! value with its formula, inputs, assumptions and cited basis.

use eak_engineering::circuit_blocks::{BlockPlan, PlanPin, CATALOGUE};
use serde_json::{json, Value};

pub const TOOL: &str = "add_circuit_block";
pub const COMMAND: &str = "AddCircuitBlock";

/// The command a design tool name stands for.
pub(crate) fn command_name(tool: &str) -> &str {
    if tool == TOOL {
        COMMAND
    } else {
        tool
    }
}

/// `created` is the command's list of new ids, which starts with the symbols in plan order.
pub(crate) fn report(plan: &BlockPlan, created: &Value) -> Value {
    let pin = |x: &PlanPin| format!("{}.{}", plan.parts[x.part].refdes, x.pin);
    let parts: Vec<Value> = plan
        .parts
        .iter()
        .enumerate()
        .map(|(i, x)| {
            json!({
                "refdes": x.refdes, "symbol_id": created[i], "role": x.role,
                "component_id": x.component_id, "value": x.value,
            })
        })
        .collect();
    let nets: Vec<Value> = plan
        .nets
        .iter()
        .map(|n| {
            json!({
                "name": n.name, "port": n.port, "kind": n.kind, "existing": n.existing,
                "pins": n.pins.iter().map(pin).collect::<Vec<_>>(),
            })
        })
        .collect();
    let about = |port: &str| {
        let info = CATALOGUE.iter().find(|i| i.kind == plan.kind);
        let ports = info.map(|i| i.ports).unwrap_or_default();
        ports.iter().find(|x| x.name == port).map(|x| x.description)
    };
    let ports: Vec<Value> = plan
        .nets
        .iter()
        .filter_map(|n| {
            let port = n.port.as_deref()?;
            Some(json!({
                "port": port, "net": n.name, "existing": n.existing, "description": about(port),
                "pins": n.pins.iter().map(pin).collect::<Vec<_>>(),
            }))
        })
        .collect();
    json!({
        "kind": plan.kind,
        "title": plan.title,
        "parts": parts,
        "ports": ports,
        "ports_note": "a pin elsewhere joins a port only through a label with exactly this net name",
        "nets": nets,
        "no_connects": plan.no_connects.iter().map(pin).collect::<Vec<_>>(),
        "values": plan.values,
        "assumptions": plan.assumptions,
        "notes": plan.notes,
        "warnings": plan.warnings,
        "basis": plan.basis,
        "note": "values computed by eak-engineering from the parameters given; library ratings are unverified unless they say otherwise. Run ERC: a block is not a design verification",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_engineering::circuit_blocks::{NetKind, PlanNet, PlanPart};

    #[test]
    fn the_report_names_the_net_and_pins_of_every_port() {
        let net = |name: &str, port: Option<&str>| PlanNet {
            name: name.into(),
            kind: NetKind::Signal,
            port: port.map(String::from),
            voltage_v: None,
            current_a: None,
            existing: false,
            pins: vec![PlanPin {
                part: 0,
                pin: "7".into(),
            }],
            labels: vec![],
            wires: vec![],
        };
        let plan = BlockPlan {
            kind: "mcu_minimum",
            title: "",
            parts: vec![PlanPart {
                refdes: "U1".into(),
                role: String::new(),
                component_id: String::new(),
                value: String::new(),
                position: Default::default(),
                rotation: Default::default(),
            }],
            nets: vec![net("NRST", Some("reset")), net("U1_IO8", None)],
            no_connects: vec![],
            values: vec![],
            assumptions: vec![],
            notes: vec![],
            warnings: vec![],
            basis: vec![],
        };
        let v = report(&plan, &json!(["s1"]));
        assert_eq!(v["ports"].as_array().map(Vec::len), Some(1));
        let port = &v["ports"][0];
        assert_eq!(
            (&port["port"], &port["net"]),
            (&json!("reset"), &json!("NRST"))
        );
        assert_eq!(port["pins"], json!(["U1.7"]));
        assert!(port["description"]
            .as_str()
            .is_some_and(|d| d.contains("NRST")));
    }

    #[test]
    fn the_tool_name_stands_for_the_command() {
        assert_eq!(command_name(TOOL), COMMAND);
        assert_eq!(command_name("PlaceSymbol"), "PlaceSymbol");
        for name in [TOOL, COMMAND] {
            let spec = crate::tools::find_spec(name).expect("listed");
            assert_eq!(spec.category, crate::tools::Category::Design);
            assert_eq!(spec.rerun_checks, ["ERC"]);
        }
    }
}
