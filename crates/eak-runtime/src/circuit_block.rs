//! `AddCircuitBlock`: turn a plan of `eak_engineering::circuit_blocks` into the ordinary
//! schematic commands (ADR-0077). Everything runs on the engine's working copy, so the block is
//! one revision and one undo step, or nothing.

use crate::command::{apply, sheet_or_first, Applied, Command, CommandError};
use eak_core::{Id, LabelKind, NetScope, PowerStyle, Project, ServedPin};
use eak_engineering::circuit_blocks::{
    self as blocks, BlockError, BlockPlan, BlockRequest, NetKind,
};
use eak_engineering::decoupling;
use eak_engineering::netlist::{self, Netlist};

fn block_error(e: BlockError) -> CommandError {
    let text = e.to_string();
    match e {
        BlockError::PartNotInLibrary(_) => CommandError::NotFound(text),
        BlockError::Invalid(_) | BlockError::Calc(_) => CommandError::Invalid(text),
        BlockError::UnsupportedPart { .. } | BlockError::Conflict(_) => {
            CommandError::Precondition(text)
        }
    }
}

/// What an `AddCircuitBlock` command would draw in `p` now: parts, nets and computed values.
/// `None` for any other command. Changes nothing.
pub fn plan_circuit_block(p: &Project, cmd: &Command) -> Option<Result<BlockPlan, CommandError>> {
    let Command::AddCircuitBlock {
        sheet_id,
        block,
        net_bindings,
        position,
        passive_size,
    } = cmd
    else {
        return None;
    };
    let sheet = match sheet_or_first(p, sheet_id) {
        Ok(s) => s,
        Err(e) => return Some(Err(e)),
    };
    let request = BlockRequest {
        sheet_id: &sheet,
        block,
        net_bindings,
        passive_size: passive_size.as_deref(),
        position: *position,
    };
    Some(blocks::plan(p, &request).map_err(block_error))
}

/// Apply an `AddCircuitBlock` command. `created` starts with the symbol ids, in plan order.
pub(crate) fn expand(p: &mut Project, cmd: &Command) -> Result<Applied, CommandError> {
    let Command::AddCircuitBlock { sheet_id, .. } = cmd else {
        return Err(CommandError::Invalid("not a circuit block".into()));
    };
    let sheet = sheet_or_first(p, sheet_id)?;
    let plan = plan_circuit_block(p, cmd)
        .ok_or_else(|| CommandError::Invalid("not a circuit block".into()))??;
    let before = netlist::build(p);
    let mut warnings = plan.warnings.clone();
    let mut created: Vec<Id> = vec![];
    for part in &plan.parts {
        let done = apply(
            p,
            &Command::PlaceSymbol {
                sheet_id: Some(sheet.clone()),
                component_id: part.component_id.clone(),
                position: part.position,
                rotation: part.rotation,
                refdes: Some(part.refdes.clone()),
                value: Some(part.value.clone()),
                mirror: false,
                no_connects: vec![],
            },
        )?;
        created.extend(done.created);
        // The planner keeps bodies apart; PlaceSymbol's wide text margin would report the parts
        // of one series chain as overlapping.
        let imported = |w: &String| w.starts_with("imported");
        warnings.extend(done.warnings.into_iter().filter(imported));
    }
    let symbols = created.clone();
    // Every wire before the first label: a label avoids the wires already drawn.
    let (mut wires, mut labels) = (vec![], vec![]);
    for net in &plan.nets {
        let (kind, power_style) = match net.kind {
            NetKind::Ground => (LabelKind::Power, Some(PowerStyle::Ground)),
            NetKind::Supply => (LabelKind::Power, Some(PowerStyle::Rail)),
            NetKind::Signal => (LabelKind::Net, None),
        };
        wires.extend(net.wires.iter().map(|(a, b)| Command::ConnectPins {
            a_symbol: symbols[a.part].clone(),
            a_pin: a.pin.clone(),
            b_symbol: symbols[b.part].clone(),
            b_pin: b.pin.clone(),
        }));
        labels.extend(net.labels.iter().map(|pin| Command::LabelPin {
            symbol_id: symbols[pin.part].clone(),
            pin: pin.pin.clone(),
            name: net.name.clone(),
            kind,
            scope: NetScope::Global,
            power_style,
        }));
    }
    for step in wires.iter().chain(&labels) {
        created.extend(apply(p, step)?.created);
    }
    let group = Command::Group {
        members: created.clone(),
        name: Some(format!("{} {}", plan.title, plan.parts[0].refdes)),
    };
    let mut rest = vec![group];
    rest.extend(plan.no_connects.iter().map(|pin| Command::SetNoConnect {
        symbol_id: symbols[pin.part].clone(),
        pin: pin.pin.clone(),
    }));
    rest.extend(plan.nets.iter().filter_map(|net| {
        Some(Command::SetNetVoltage {
            net: net.name.clone(),
            volts: Some(net.voltage_v?),
        })
    }));
    for step in &rest {
        created.extend(apply(p, step)?.created);
    }
    let after = netlist::build(p);
    verify(&plan, &symbols, &before, &after)?;
    for (cap, at) in decoupling::served_pins(p, &after) {
        if symbols.contains(&cap) {
            let (symbol_id, pin) = (at.symbol_id, at.pin);
            p.schematic.serves.insert(cap, ServedPin { symbol_id, pin });
        }
    }
    Ok(Applied {
        created,
        warnings,
        route: None,
    })
}

/// The netlist must be the planned one: every planned pin on its net, no other pin on the nets
/// the block made, unused pins alone, and every earlier pin still on its own net.
fn verify(
    plan: &BlockPlan,
    symbols: &[Id],
    before: &Netlist,
    after: &Netlist,
) -> Result<(), CommandError> {
    let wrong = |what: String| {
        Err(CommandError::Integrity(format!(
            "the block would not connect as planned: {what}"
        )))
    };
    let net_of = |part: usize, pin: &str| {
        after
            .pin_net
            .get(&(symbols[part].clone(), pin.to_string()))
            .map(String::as_str)
            .unwrap_or("no net")
    };
    let pins_on = |net: &str| after.nets.get(net).map_or(0, |n| n.pins.len());
    for net in &plan.nets {
        for pin in &net.pins {
            let got = net_of(pin.part, &pin.pin);
            if got != net.name {
                let refdes = &plan.parts[pin.part].refdes;
                return wrong(format!(
                    "{refdes} pin {} is on {got}, not {}",
                    pin.pin, net.name
                ));
            }
        }
        if !net.existing && pins_on(&net.name) != net.pins.len() {
            return wrong(format!("other pins are on its net {}", net.name));
        }
    }
    for pin in &plan.no_connects {
        if pins_on(net_of(pin.part, &pin.pin)) != 1 {
            let refdes = &plan.parts[pin.part].refdes;
            return wrong(format!("{refdes} pin {} is not left open", pin.pin));
        }
    }
    for (pin, net) in &before.pin_net {
        if after.pin_net.get(pin) != Some(net) {
            return wrong(format!("net {net} would change"));
        }
    }
    Ok(())
}
