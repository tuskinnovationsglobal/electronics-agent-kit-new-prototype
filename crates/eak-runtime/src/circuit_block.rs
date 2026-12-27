//! `AddCircuitBlock`: turn a plan of `eak_engineering::circuit_blocks` into the ordinary
//! schematic commands (ADR-0077). Everything runs on the engine's working copy, so the block is
//! one revision and one undo step, or nothing.

use crate::command::{apply, sheet_or_first, Applied, Command, CommandError};
use crate::schematic_layout::{drawn_by_layout, layout_sheet, LARGE_SHEETS, SHEETS};
use eak_core::{Id, LabelKind, NetScope, Nm, PowerStyle, Project, ServedPin, SheetGraphic};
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
    Some(sized_plan(p, cmd)?.map(|(plan, _)| plan))
}

/// Width and height of a sheet.
type Size = (Nm, Nm);

/// The plan, and the size its sheet needs when the present one has no room for the block.
fn sized_plan(
    p: &Project,
    cmd: &Command,
) -> Option<Result<(BlockPlan, Option<Size>), CommandError>> {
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
    let first = blocks::plan(p, &request);
    if let (Err(BlockError::Conflict(_)), None) = (&first, position) {
        for size in larger_sheets(p, &sheet) {
            if let Ok(plan) = blocks::plan(&with_size(p, &sheet, size), &request) {
                return Some(Ok((plan, Some(size))));
            }
        }
    }
    Some(first.map(|plan| (plan, None)).map_err(block_error))
}

/// The sheet sizes above the present one.
fn larger_sheets(p: &Project, sheet: &Id) -> Vec<Size> {
    let has = p.schematic.sheets.get(sheet);
    let has = has.map_or((0, 0), |s| (s.width, s.height));
    let all = SHEETS.into_iter().chain(LARGE_SHEETS);
    all.filter(|s| s.0 >= has.0 && s.1 >= has.1 && *s != has)
        .collect()
}

fn with_size(p: &Project, sheet: &Id, size: Size) -> Project {
    let mut q = p.clone();
    if let Some(s) = q.schematic.sheets.get_mut(sheet) {
        (s.width, s.height) = size;
    }
    q
}

/// Whether every part on a sheet was drawn by a block or a layout, so that nobody chose a place.
fn drawn_by_eak(p: &Project, sheet: &Id) -> bool {
    let framed = |g: &SheetGraphic| g.sheet_id == *sheet && drawn_by_layout(&g.id);
    let laid_out = p.schematic.graphics.values().any(framed);
    let mut own = p
        .schematic
        .symbols
        .values()
        .filter(|s| s.sheet_id == *sheet);
    laid_out || own.all(|s| p.schematic.group_of(&s.id).is_some())
}

/// Apply an `AddCircuitBlock` command. `created` starts with the symbol ids, in plan order.
pub(crate) fn expand(p: &mut Project, cmd: &Command) -> Result<Applied, CommandError> {
    let Command::AddCircuitBlock {
        sheet_id, position, ..
    } = cmd
    else {
        return Err(CommandError::Invalid("not a circuit block".into()));
    };
    let sheet = sheet_or_first(p, sheet_id)?;
    let (plan, needs) =
        sized_plan(p, cmd).ok_or_else(|| CommandError::Invalid("not a circuit block".into()))??;
    let before = netlist::build(p);
    let arrange = position.is_none() && drawn_by_eak(p, &sheet);
    let mut warnings = plan.warnings.clone();
    let has = p.schematic.sheets.get(&sheet).map(|s| (s.width, s.height));
    if let Some(size) = needs {
        *p = with_size(p, &sheet, size);
    }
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
    rest.extend(plan.nets.iter().filter_map(|net| {
        Some(Command::SetNetCurrent {
            net: net.name.clone(),
            amps: Some(net.current_a?),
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
    if arrange {
        // On a sheet that nobody arranged by hand the block comes out as a finished drawing.
        let mut next = p.clone();
        if let (Some(s), Some(size)) = (next.schematic.sheets.get_mut(&sheet), has) {
            (s.width, s.height) = size;
        }
        if let Ok(done) = layout_sheet(&mut next, &sheet) {
            let drawn = |p: &Project, id: &Id| {
                p.schematic.wires.contains_key(id) || p.schematic.labels.contains_key(id)
            };
            created.retain(|id| !drawn(p, id) || drawn(&next, id));
            *p = next;
            created.extend(done.created);
            let mut seen = std::collections::BTreeSet::new();
            created.retain(|id| seen.insert(id.clone()));
            warnings.extend(done.warnings);
        }
    }
    let now = p.schematic.sheets.get(&sheet).map(|s| (s.width, s.height));
    if let Some((w, h)) = now.filter(|_| needs.is_some() && now != has) {
        warnings.push(format!(
            "the sheet is now {} x {} mm: the block had no room on it",
            w / 1_000_000,
            h / 1_000_000
        ));
    }
    Ok(Applied {
        created,
        warnings,
        route: None,
        replication: None,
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
