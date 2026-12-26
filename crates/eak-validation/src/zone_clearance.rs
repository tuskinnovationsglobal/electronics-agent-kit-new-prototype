//! DRC-002 between the copper of a zone fill and the pads, tracks and vias of other nets. The fill
//! keeps the same distance (`copper::item_clearance`), so a finding means that it failed to.

use crate::fast::{Board, Focus};
use crate::insulation::Voltages;
use crate::report::{finding, Finding, Severity};
use eak_core::geom::to_mm;
use eak_core::{Constraints, CopperLayer, ObjectClass, Zone};
use eak_engineering::{clearance, copper};
use eak_engineering::insulation::Place;
use std::collections::BTreeMap;

/// Which part of the rule asks for the most.
fn basis(rules: &Voltages, z: &Zone, net: &str, class: ObjectClass, layer: CopperLayer) -> String {
    let c: &Constraints = &rules.c;
    let spacing = rules.need(&z.net, net, layer, Place::Apart).firm;
    let volts = spacing.as_ref().map_or(0.0, |s| s.straight_mm() * 1e6);
    let cell = c.matrix_cell(ObjectClass::Zone, class).unwrap_or(0) as f64;
    let pair = c.net_pair_clearance(&z.net, net).unwrap_or(0) as f64;
    let largest = copper::item_clearance(c, z, net, class);
    match spacing {
        Some(s) if volts >= largest => format!(
            "{}, {} insulation for {:.0} V (unverified table)",
            s.basis(),
            s.kind.label(),
            s.peak_v
        ),
        _ if pair >= largest => format!("net pair rule {} / {net}", z.net),
        _ if cell >= largest => format!("clearance matrix {} / zone", class.label()),
        _ if z.clearance as f64 >= largest => "zone clearance".into(),
        _ => "net class".into(),
    }
}

/// Reports fills too close to foreign copper. What is too close only at the highest voltage an
/// undeclared net may have goes to `open`.
pub(crate) fn check(
    b: &Board,
    focus: &Focus,
    f: &mut Vec<Finding>,
    open: &mut Vec<String>,
) {
    let mm = |nm: f64| format!("{:.3} mm", to_mm(nm.round() as i64));
    let (p, geo, rules) = (b.p, b.geo, b.voltages);
    let reach = clearance::largest(&rules.c);
    for (fill, rects) in geo.fills.iter().zip(&b.rects) {
        let Some(z) = p.pcb.zones.get(&fill.zone_id) else {
            continue;
        };
        let area = fill.bbox();
        // Without the pour in the focus only the copper in it is new to the pour.
        let whole = focus.has(&z.id);
        let window = area.inflate(reach.max(z.clearance) + 1);
        // The firm rule (nm) and the one at the highest voltage the nets may have.
        let mut needs: BTreeMap<(&str, ObjectClass), (f64, f64)> = BTreeMap::new();
        for k in b.index.near(fill.layer, &window) {
            let (i, class) = (&geo.copper[k], b.classes[k]);
            if i.net == fill.net || !(whole || focus.has(&i.object_id)) {
                continue;
            }
            let (req, bound) = *needs.entry((i.net.as_str(), class)).or_insert_with(|| {
                let bound = rules.need(&z.net, &i.net, z.layer, Place::Apart).bound;
                let firm = copper::item_clearance(&rules.c, z, &i.net, class);
                (firm, bound.map_or(0.0, |s| s.straight_mm() * 1e6))
            });
            let limit = req.max(bound) - 1.0;
            let near = b.boxes[k].inflate(limit.max(0.0).ceil() as i64 + 1);
            if !near.intersects(&area) {
                continue;
            }
            let Some((d, at)) = rects.nearest(&i.shape, limit) else {
                continue;
            };
            let d = d.max(0.0);
            let label = i.label();
            if d >= req - 1.0 {
                let nets = rules.undeclared([&z.net, &i.net]).join(" and ");
                open.push(format!(
                    "the copper of zone {} ({}) and {label} ({}) are {} apart, less than the {} for the highest voltage they may have: declare the voltage of {nets}",
                    z.id, z.net, i.net, mm(d), mm(bound)
                ));
                continue;
            }
            f.push(
                finding(
                    "DRC-002",
                    Severity::Error,
                    format!(
                        "clearance {} between the copper of zone {} ({}) and {label} ({}) on {} is below {} [{}]",
                        mm(d),
                        z.id,
                        z.net,
                        i.net,
                        z.layer.name(),
                        mm(req),
                        basis(rules, z, &i.net, class, z.layer)
                    ),
                    vec![z.id.clone(), i.object_id.clone()],
                    Some(at),
                )
                .key(&format!("{}|{label}", z.id))
                .mm_min(d / 1e6, req / 1e6)
                .fix(format!(
                    "Redraw zone {} so that its copper stays at least {} from {label}.",
                    z.id,
                    mm(req)
                )),
            );
        }
    }
}
