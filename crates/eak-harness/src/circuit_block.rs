//! `add_circuit_block` (ADR-0077): the agent-facing name of the `AddCircuitBlock` command, and
//! the report a design call returns with it: which parts and nets were made, and every computed
//! value with its formula, inputs, assumptions and cited basis.

use eak_engineering::circuit_blocks::{BlockPlan, PlanPin};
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
    json!({
        "kind": plan.kind,
        "title": plan.title,
        "parts": parts,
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
