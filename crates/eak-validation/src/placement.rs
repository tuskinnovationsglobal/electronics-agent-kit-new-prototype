//! Placement findings that are cheap to compute: courtyard overlaps (DRC-007) and pads whose nets
//! differ from the schematic (DRC-010). DRC reports them, and the routing gate asks for them alone
//! (ADR-0122): it has to answer at once, and a full DRC fills every zone first.

use crate::courtyard_overlap::{conflicts, Conflict};
use crate::report::{finding, Finding, Severity::Error};
use eak_core::{Id, Project, Rect};
use eak_engineering::courtyards::{courtyards, Clash, Standing};
use eak_engineering::netlist::Netlist;
use std::collections::BTreeMap;

/// Two parts in each other's way, as DRC-007 reports them.
#[derive(Debug, Clone)]
pub struct Overlap {
    pub parts: [Id; 2],
    /// The box around what both claim.
    pub area: Rect,
    /// The part to move, when moving is the answer: the smaller one, or the one too tall for a shield.
    pub mover: Id,
    /// Set when the shape of the larger part may be what is wrong, not the place of the other one.
    pub enclosed: Option<Enclosed>,
    pub finding: Finding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enclosed {
    pub outer: Id,
    /// `outer` holds so many parts that its library courtyard is taken for a frame drawn filled.
    pub frame: bool,
    pub advice: String,
}

/// Whether `inner` lies wholly on the solid courtyard of `outer` and touches none of its pads.
fn encloses(p: &Project, outer: &Standing, inner: &Standing) -> bool {
    let (Some(big), Some(small)) = (outer.area.bbox(), inner.area.bbox()) else {
        return false;
    };
    let within = big != small && big.contains(small.min) && big.contains(small.max);
    if !within || outer.cavity.is_some() || outer.area.outside(&inner.area).is_some() {
        return false;
    }
    let Some(fp) = p.pcb.footprints.get(outer.id) else {
        return false;
    };
    let Some(def) = p.library.get(&fp.component_id) else {
        return false;
    };
    !def.footprint.pads.iter().any(|pad| {
        let (w, h) = fp.rotation.apply_size(pad.size_x, pad.size_y);
        Rect::centered(p.pad_position(fp, pad), w, h).intersects(&small)
    })
}

/// Every conflict DRC-007 reports, and in words the pairs it could not judge.
pub fn overlaps(p: &Project) -> (Vec<Overlap>, Vec<String>) {
    let parts = courtyards(p);
    let (found, unknown) = conflicts(p, &parts);
    let standing = |id: &Id| parts.iter().find(|s| s.id == id);
    let one = |c: Conflict| {
        let m = c.meeting;
        let mover = match &m.clash {
            Clash::TooTall { inner, .. } => inner.clone(),
            _ => {
                let size = |id| {
                    let b = standing(id).and_then(|s| s.area.bbox());
                    b.map_or(0, |b| b.width() * b.height())
                };
                let small = if size(&m.b) < size(&m.a) { &m.b } else { &m.a };
                small.clone()
            }
        };
        let enclosed = match (&m.clash, c.frame) {
            (Clash::Overlap, Some(outer)) => Some(Enclosed {
                outer,
                frame: true,
                advice: c.finding.suggested_fix.clone().unwrap_or_default(),
            }),
            (Clash::Overlap, None) => {
                let (a, b) = (standing(&m.a), standing(&m.b));
                a.zip(b).and_then(|(a, b)| {
                    let (outer, inner) = match (encloses(p, a, b), encloses(p, b, a)) {
                        (true, _) => (a, b),
                        (_, true) => (b, a),
                        _ => return None,
                    };
                    Some(Enclosed {
                        outer: outer.id.into(),
                        frame: false,
                        advice: advice(p, outer.id, inner.id),
                    })
                })
            }
            _ => None,
        };
        Overlap {
            parts: [m.a, m.b],
            area: m.region,
            mover,
            enclosed,
            finding: c.finding,
        }
    };
    (found.into_iter().map(one).collect(), unknown)
}

fn advice(p: &Project, outer: &str, inner: &str) -> String {
    let (o, i) = (&p.pcb.footprints[outer], &p.pcb.footprints[inner]);
    let (outer, inner, part) = (&o.refdes, &i.refdes, &o.component_id);
    format!("{inner} stands inside the courtyard of {outer} and clear of its pads. If {outer} is a frame, shield or socket, correct the library courtyard of {part}; if {outer} has a solid body there, one of the two has to move.")
}

/// Parts whose pad nets differ from the schematic netlist `nl` (DRC-010).
pub fn stale_pad_nets(p: &Project, nl: &Netlist) -> Vec<Finding> {
    let mut out = vec![];
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let mut expected: BTreeMap<String, String> = BTreeMap::new();
        for (pin, pads) in &def.pin_map {
            if let Some(net) = nl.pin_net.get(&(fp.symbol_id.clone(), pin.clone())) {
                let single = nl
                    .nets
                    .get(net)
                    .is_none_or(|n| n.pins.len() + n.label_ids.len() <= 1);
                if !single {
                    for pad in pads {
                        expected.insert(pad.clone(), net.clone());
                    }
                }
            }
        }
        if expected != fp.pad_nets {
            out.push(
                finding(
                    "DRC-010",
                    Error,
                    format!(
                        "{} pad nets differ from the schematic netlist (run schematic → PCB sync)",
                        fp.refdes
                    ),
                    vec![fp.id.clone(), fp.symbol_id.clone()],
                    Some(fp.position),
                )
                .fix(format!(
                    "Run schematic → PCB sync to update the pad nets of {} from the schematic, then re-check the copper connected to its pads.",
                    fp.refdes
                )),
            );
        }
    }
    out
}
