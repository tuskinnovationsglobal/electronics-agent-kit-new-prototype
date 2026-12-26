//! DRC-044: vias at the edge of the pour they are meant to join. A via that lies half on its pour
//! connects on paper; the part of its ring that carries the current is a sliver.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::{Id, Point, Project};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{distance, CopperItem, ItemKind, ZoneFill};
use std::collections::BTreeMap;

pub(crate) const RULE: &str = "DRC-044";

const MIN_SHARE: f64 = 0.9;
/// A net with more declared current than this (A) makes it an error.
const LOAD_A: f64 = 0.5;

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Vias on the edge of their own pour",
        format!(
            "at least {:.0} % of the pad of a via lies on a pour of its net that it touches, unless a track or pad joins the via on that layer; an error on a net with a declared current above {LOAD_A} A",
            MIN_SHARE * 100.0
        ),
        "EAK default (unverified)",
    )
}

/// Share of the via pad that lies on the filled copper.
fn share(fill: &ZoneFill, via: &CopperItem) -> f64 {
    const STEPS: i64 = 20;
    let at = via.shape.bbox().center();
    let filled = |q: Point| {
        let (x, y) = (q.x - fill.origin.x, q.y - fill.origin.y);
        if x < 0 || y < 0 {
            return false;
        }
        let (c, r) = ((x / fill.pitch) as usize, (y / fill.pitch) as usize);
        c < fill.cols && r < fill.rows && fill.cells[r * fill.cols + c] != 0
    };
    let step = via.shape.radius / STEPS as f64;
    let (mut on, mut all) = (0u32, 0u32);
    for i in -STEPS..=STEPS {
        for k in -STEPS..=STEPS {
            if i * i + k * k > STEPS * STEPS {
                continue;
            }
            all += 1;
            let q = Point::new(
                at.x + (step * i as f64) as i64,
                at.y + (step * k as f64) as i64,
            );
            on += u32::from(filled(q));
        }
    }
    f64::from(on) / f64::from(all)
}

pub(crate) fn check(p: &Project, geo: &BoardGeometry, f: &mut Vec<Finding>) {
    // By pour: the via with the least copper, its share, and every via at the edge.
    let mut edge: BTreeMap<&Id, (&CopperItem, f64, Vec<Id>)> = BTreeMap::new();
    for via in geo
        .copper
        .iter()
        .filter(|i| i.kind == ItemKind::Via && !i.net.is_empty())
    {
        let own = |z: &&ZoneFill| z.layer == via.layer && z.net == via.net;
        let shares: Vec<(f64, &ZoneFill)> = geo
            .fills
            .iter()
            .filter(own)
            .map(|z| (share(z, via), z))
            .collect();
        // Another pour of the net may hold it well.
        let best = shares.iter().map(|s| s.0).fold(0.0, f64::max);
        if best <= 0.0 || best >= MIN_SHARE {
            continue;
        }
        let joined = geo.copper.iter().any(|i| {
            i.kind != ItemKind::Via
                && i.layer == via.layer
                && i.net == via.net
                && distance(&i.shape, &via.shape) <= 0.0
        });
        if joined {
            continue;
        }
        for (part, fill) in shares.into_iter().filter(|s| s.0 >= best) {
            let e = edge.entry(&fill.zone_id).or_insert((via, part, vec![]));
            if part < e.1 {
                (e.0, e.1) = (via, part);
            }
            e.2.push(via.object_id.clone());
        }
    }
    for (zone, (via, part, ids)) in edge {
        let amps = p
            .constraints
            .net_currents_a
            .get(&via.net)
            .copied()
            .unwrap_or(0.0);
        let severity = if amps > LOAD_A { Error } else { Warning };
        let percent = (part * 100.0).round();
        let more = match ids.len() {
            1 => String::new(),
            n => format!(" ({n} vias of this pour are at its edge)"),
        };
        let layer = via.layer.name();
        let mut objects = vec![zone.clone()];
        objects.extend(ids);
        f.push(
            finding(
                RULE,
                severity,
                format!(
                    "via {} ({}) lies on its pour {zone} on {layer} with only {percent} % of its pad{more}",
                    via.object_id, via.net
                ),
                objects,
                Some(via.shape.bbox().center()),
            )
            .measured(percent, "%")
            .required(Bound::Min, MIN_SHARE * 100.0, "%")
            .fix(format!(
                "Move via {} fully onto the pour (MoveVia), or extend the outline of zone {zone} past it (EditZone).",
                via.object_id
            )),
        );
    }
}
