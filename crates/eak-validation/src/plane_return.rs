//! DRC-042: how far the pads of capacitors and the ground and supply pads of ICs are from the via
//! that joins them to the plane of their net, and pours that carry no share of a pad's current.
//!
//! Connectivity is satisfied by any copper: a ground pad that reaches its plane through 25 mm of
//! top pour counts as routed, and a capacitor there does nothing at high frequency. The distance
//! is measured along the copper on the pad's own layer. A pour on that layer can lead to a via, but
//! is not itself taken for the plane.

use crate::holes::object_class;
use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::geom::{mm, point_in_polygon, to_mm};
use eak_core::{CopperLayer, Id, ObjectClass, PadKind, PinType, Point, Project};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{
    distance, CopperItem, Core, ItemKind, Shape, ZoneFill,
};
use eak_engineering::current::{self, NetCurrent};
use eak_engineering::fill::Filler;
use eak_engineering::pad_via::PadVias;
use eak_engineering::placement_intel::{capacitance, classify, is_ground, Role};
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RULE: &str = "DRC-042";

/// Pads of ICs and of capacitors up to 1 µF: a warning from the first, an error above the second.
const PIN_WARN_MM: f64 = 1.5;
const PIN_MAX_MM: f64 = 2.5;
const SMALL_FARADS: f64 = 1.0e-6;
/// Larger capacitors.
const BULK_MAX_MM: f64 = 3.0;
/// A net with more current than this is a power net for this rule.
const POWER_A: f64 = 2.0;
/// Pads at least this long belong to a 1210 or larger case, which needs two vias at each pad.
const LARGE_PAD_MM: f64 = 2.2;
/// How far copper is followed. Beyond it the finding gives the distance to the nearest via.
const SEARCH_MM: f64 = 6.0;

/// Project properties that replace the limits above (mm).
const PIN_KEY: &str = "check.pin_via_max_mm";
const BULK_KEY: &str = "check.bulk_capacitor_via_max_mm";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Capacitor and IC pads joined to the plane of their net",
        format!(
            "for a net with a pour under the pad on another layer: from ground and supply pads of ICs and both pads of capacitors up to 1 µF to a via of the net ≤ {PIN_WARN_MM} mm of copper (error above {PIN_MAX_MM} mm); from larger capacitors ≤ {BULK_MAX_MM} mm (error on a net above {POWER_A} A), with 2 vias at each pad of a 1210 or larger case on such a net; every pour under a pad that carries {POWER_A} A or more has a via within {BULK_MAX_MM} mm of the pad. Project properties {PIN_KEY} and {BULK_KEY} replace the limits"
        ),
        "EAK default (common layout practice; unverified)",
    )
}

pub(crate) fn limitations() -> Vec<String> {
    vec![format!(
        "{RULE} judges a pad only where a pour of its net lies on another layer under it. Through a pour the distance is the straight one, not the way around its gaps. A capacitor whose value cannot be read is held to the limit of a large one. Via inductance and the number of vias an IC needs are not computed"
    )]
}

/// The vias and plated through-hole pads that join copper on one layer to a pour of their net on
/// another.
pub(crate) struct Taps {
    /// (object, pad) to the pours it touches.
    pours: BTreeMap<(Id, String), Vec<(CopperLayer, Id)>>,
}

impl Taps {
    pub(crate) fn new(p: &Project, geo: &BoardGeometry) -> Taps {
        let mut pours: BTreeMap<(Id, String), Vec<(CopperLayer, Id)>> = BTreeMap::new();
        for it in geo.copper.iter().filter(|i| !i.net.is_empty()) {
            let barrel = it.kind == ItemKind::Via
                || (it.kind == ItemKind::Pad && object_class(p, it) == ObjectClass::ThPad);
            if !barrel {
                continue;
            }
            for fill in geo
                .fills
                .iter()
                .filter(|z| z.layer == it.layer && z.net == it.net)
            {
                if !fill.islands_touching(&it.shape).is_empty() {
                    let key = (it.object_id.clone(), it.sub.clone());
                    let pour = (fill.layer, fill.zone_id.clone());
                    pours.entry(key).or_default().push(pour);
                }
            }
        }
        Taps { pours }
    }

    fn of(&self, it: &CopperItem) -> &[(CopperLayer, Id)] {
        if it.kind == ItemKind::Track {
            return &[];
        }
        let key = (it.object_id.clone(), it.sub.clone());
        self.pours.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Whether `it` leads to a pour on another layer than its own.
    pub(crate) fn leaves(&self, it: &CopperItem) -> bool {
        self.of(it).iter().any(|(layer, _)| *layer != it.layer)
    }
}

fn dot(at: Point, radius: f64) -> Shape {
    Shape {
        core: Core::Segment(at, at),
        radius,
    }
}

/// A point copper can be followed through: a pad, a via or the end of a track.
struct Node<'a> {
    copper: Shape,
    /// What lengths are measured from: the copper, or the bare end point of a track.
    from: Shape,
    item: Option<&'a CopperItem>,
}

fn gap(a: &Shape, b: &Shape) -> f64 {
    distance(a, b).max(0.0)
}

fn name(it: &CopperItem) -> String {
    match it.kind {
        ItemKind::Via => format!("via {}", it.object_id),
        _ => it.label(),
    }
}

/// Copper length (nm) from `pad` to each tap it reaches within [`SEARCH_MM`] on its own layer.
fn reached<'a>(
    geo: &'a BoardGeometry,
    taps: &Taps,
    pad: &'a CopperItem,
) -> Vec<(f64, &'a CopperItem)> {
    let limit = mm(SEARCH_MM) as f64;
    let window = pad.shape.bbox().inflate(mm(SEARCH_MM));
    let near = geo
        .copper
        .iter()
        .filter(|i| i.layer == pad.layer && i.net == pad.net && window.intersects(&i.shape.bbox()));
    let node = |it: &'a CopperItem| Node {
        copper: it.shape.clone(),
        from: it.shape.clone(),
        item: Some(it),
    };
    let mut nodes: Vec<Node> = vec![node(pad)];
    let mut tracks: Vec<&Shape> = vec![];
    for it in near {
        if it.kind != ItemKind::Track {
            nodes.push(node(it));
        } else if let Core::Segment(a, b) = &it.shape.core {
            tracks.push(&it.shape);
            nodes.extend([*a, *b].map(|end| Node {
                copper: dot(end, it.shape.radius),
                from: dot(end, 0.0),
                item: None,
            }));
        }
    }
    // What joins the nodes: a track, or one island of a pour.
    let mut joints: Vec<BTreeSet<usize>> = vec![];
    for t in tracks {
        let on = |i: &usize| distance(&nodes[*i].from, t) <= 1.0;
        joints.push((0..nodes.len()).filter(on).collect());
    }
    for fill in geo
        .fills
        .iter()
        .filter(|z| z.layer == pad.layer && z.net == pad.net)
    {
        let mut islands: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
        for (i, node) in nodes.iter().enumerate() {
            for k in fill.islands_touching(&node.copper) {
                islands.entry(k).or_default().insert(i);
            }
        }
        joints.extend(islands.into_values());
    }
    let mut far = vec![f64::INFINITY; nodes.len()];
    let mut done = vec![false; nodes.len()];
    far[0] = 0.0;
    let mut out: Vec<(f64, &'a CopperItem)> = vec![];
    loop {
        let open = (0..nodes.len()).filter(|i| !done[*i] && far[*i] <= limit);
        let Some(u) = open.min_by(|a, b| far[*a].total_cmp(&far[*b])) else {
            break;
        };
        done[u] = true;
        if let Some(it) = nodes[u].item.filter(|it| taps.leaves(it)) {
            let seen = |x: &&CopperItem| x.object_id == it.object_id && x.sub == it.sub;
            if !out.iter().any(|(_, x)| seen(x)) {
                out.push((far[u], it));
            }
        }
        for v in 0..nodes.len() {
            if done[v] {
                continue;
            }
            let step = gap(&nodes[u].from, &nodes[v].from);
            let touch = distance(&nodes[u].copper, &nodes[v].copper) <= 0.0;
            let joined = touch || joints.iter().any(|j| j.contains(&u) && j.contains(&v));
            if joined && far[u] + step < far[v] {
                far[v] = far[u] + step;
            }
        }
    }
    out
}

struct Limits {
    pin_warn: f64,
    pin_max: f64,
    bulk: f64,
}

fn limits(p: &Project, why: &mut Vec<String>) -> Limits {
    let mut read = |key: &str, default: f64| match p.properties.get(key) {
        None => default,
        Some(text) => match text.trim().parse::<f64>() {
            Ok(v) if v.is_finite() && v > 0.0 => v,
            _ => {
                why.push(format!(
                    "project property {key} is not a positive number: {text}"
                ));
                default
            }
        },
    };
    let pin_max = read(PIN_KEY, PIN_MAX_MM);
    Limits {
        pin_warn: PIN_WARN_MM.min(pin_max),
        pin_max,
        bulk: read(BULK_KEY, BULK_MAX_MM),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pad {
    /// An IC pin or a small capacitor.
    Pin,
    /// A larger capacitor; the flag says that its net carries more than [`POWER_A`].
    Bulk { power: bool },
}

/// The pads of a part this rule judges.
fn pads_of(
    p: &Project,
    fp: &eak_core::FootprintInstance,
    currents: &BTreeMap<String, NetCurrent>,
    why: &mut Vec<String>,
) -> Vec<(String, Pad)> {
    let Some(def) = p.library.get(&fp.component_id) else {
        return vec![];
    };
    let nets: BTreeSet<&String> = fp.pad_nets.values().filter(|n| !n.is_empty()).collect();
    let prefix: String = fp
        .refdes
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect();
    if def.category.to_ascii_lowercase().contains("capacitor") || prefix == "C" {
        if nets.len() != 2 {
            return vec![];
        }
        let small = capacitance(p, &fp.id).is_some_and(|c| c <= SMALL_FARADS * 1.001);
        let amps = nets.iter().filter_map(|n| currents.get(*n)).map(|c| c.amps);
        let kind = match small {
            true => Pad::Pin,
            false => Pad::Bulk {
                power: amps.fold(0.0, f64::max) > POWER_A,
            },
        };
        return fp.pad_nets.keys().map(|n| (n.clone(), kind)).collect();
    }
    let role = classify(&fp.refdes, Some(def));
    let ic = prefix != "Q" && matches!(role, Role::Ic | Role::AntennaModule);
    if !ic && prefix != "U" {
        return vec![];
    }
    let supply = |pin: &&eak_core::SymbolPin| {
        matches!(pin.electrical_type, PinType::PowerIn | PinType::PowerOut)
    };
    let typed = def.symbol.pins.iter().filter(supply);
    let typed: BTreeSet<&String> = typed
        .filter_map(|pin| def.pin_map.get(&pin.number))
        .flatten()
        .collect();
    let pads: Vec<(String, Pad)> = fp
        .pad_nets
        .iter()
        .filter(|(pad, net)| typed.contains(pad) || is_ground(net))
        .map(|(pad, _)| (pad.clone(), Pad::Pin))
        .collect();
    let smd = def
        .footprint
        .pads
        .iter()
        .filter(|x| x.kind == PadKind::Smd)
        .count();
    if pads.is_empty() && smd >= 3 && !nets.is_empty() {
        why.push(format!(
            "no pin of {} is marked as a supply or ground pin",
            fp.refdes
        ));
    }
    pads
}

/// Pours of the pad's net under it on another layer.
fn under<'a>(p: &Project, geo: &'a BoardGeometry, it: &CopperItem) -> Vec<&'a ZoneFill> {
    let at = it.shape.bbox().center();
    let covers = |z: &&ZoneFill| {
        let zone = p.pcb.zones.get(&z.zone_id);
        zone.is_some_and(|zone| point_in_polygon(at, &zone.outline))
    };
    let others = geo
        .fills
        .iter()
        .filter(|z| z.layer != it.layer && z.net == it.net);
    others.filter(covers).collect()
}

/// One part and net that is too far from its plane.
struct Far<'a> {
    pad: &'a CopperItem,
    severity: crate::report::Severity,
    limit: f64,
    /// Along the copper, when a via is reached at all.
    along: Option<(f64, &'a CopperItem)>,
    more: usize,
}

/// Findings, and why the rule could not judge everything.
pub(crate) fn check(
    p: &Project,
    geo: &BoardGeometry,
    taps: &Taps,
    f: &mut Vec<Finding>,
) -> Option<String> {
    let mut why = vec![];
    let lim = limits(p, &mut why);
    let path = eak_engineering::power_path::of_board(p);
    let currents = current::net_currents(p, &path);
    let smd = |it: &&CopperItem| {
        it.kind == ItemKind::Pad && !it.net.is_empty() && object_class(p, it) == ObjectClass::SmdPad
    };
    let mut by_part: BTreeMap<&str, Vec<&CopperItem>> = BTreeMap::new();
    for it in geo.copper.iter().filter(smd) {
        by_part.entry(&it.object_id).or_default().push(it);
    }
    let mut no_plane: BTreeSet<&str> = BTreeSet::new();
    let places = LazyCell::new(|| (PadVias::new(p, &geo.copper), Filler::new(p, &geo.copper)));
    for fp in p.pcb.footprints.values() {
        if !p.library.contains_key(&fp.component_id) {
            why.push(format!("{} has no library part", fp.refdes));
        }
        let Some(items) = by_part.get(fp.id.as_str()) else {
            continue;
        };
        let kinds: BTreeMap<String, Pad> =
            pads_of(p, fp, &currents, &mut why).into_iter().collect();
        let mut worst: BTreeMap<&str, Far> = BTreeMap::new();
        for pad in items.iter().copied() {
            let Some(kind) = kinds.get(&pad.sub).copied() else {
                continue;
            };
            if under(p, geo, pad).is_empty() {
                if is_ground(&pad.net) {
                    no_plane.insert(&pad.net);
                }
                continue;
            }
            let ways = reached(geo, taps, pad);
            let along = ways.first().copied();
            let far = along.map_or(f64::INFINITY, |(d, _)| to_mm(d.round() as i64));
            let (limit, severity) = match kind {
                Pad::Pin if far > lim.pin_max => (lim.pin_warn, Error),
                Pad::Pin => (lim.pin_warn, Warning),
                Pad::Bulk { power: true } => (lim.bulk, Error),
                Pad::Bulk { power: false } => (lim.bulk, Warning),
            };
            if far <= limit + 1e-6 {
                let bb = pad.shape.bbox();
                let large = to_mm(bb.width().max(bb.height())) >= LARGE_PAD_MM;
                let near = ways.iter().filter(|(d, _)| *d <= limit * 1e6 + 1.0).count();
                if kind == (Pad::Bulk { power: true }) && large && near < 2 {
                    f.push(one_via(p, geo, &places, fp, pad, limit));
                }
                continue;
            }
            let entry = worst.entry(&pad.net).or_insert(Far {
                pad,
                severity,
                limit,
                along,
                more: 0,
            });
            entry.more += 1;
            let known = entry
                .along
                .map_or(f64::INFINITY, |(d, _)| to_mm(d.round() as i64));
            if far > known {
                (entry.pad, entry.severity, entry.limit, entry.along) =
                    (pad, severity, limit, along);
            }
        }
        f.extend(worst.into_values().map(|x| {
            let calls = calls(p, geo, &places, x.pad);
            too_far(geo, taps, fp, &x).fix(calls)
        }));
    }
    dead_ends(p, geo, taps, f);
    if !no_plane.is_empty() {
        let nets: Vec<&str> = no_plane.into_iter().collect();
        why.push(format!(
            "no pour of {} on another layer under its pads: the way to a plane cannot be judged",
            nets.join(", ")
        ));
    }
    why.sort();
    why.dedup();
    (!why.is_empty()).then(|| why.join("; "))
}

/// The two commands that join `pad` to its plane, with their arguments, for the nearest place the
/// routing rules leave.
fn calls(
    p: &Project,
    geo: &BoardGeometry,
    (places, filler): &(PadVias, Filler),
    pad: &CopperItem,
) -> String {
    // The fill drops a plane that no via joins yet: take it as it is before that.
    let planes = under(p, geo, pad)
        .into_iter()
        .filter_map(|z| match z.islands {
            0 => filler.raw(&z.zone_id),
            _ => Some(z.clone()),
        });
    let planes: Vec<ZoneFill> = planes.collect();
    let lands = |at: Point| {
        let dot = Shape {
            core: Core::Segment(at, at),
            radius: 200_000.0,
        };
        planes.iter().any(|z| !z.islands_touching(&dot).is_empty())
    };
    let net = &pad.net;
    let Some(v) = places.beside(pad, lands) else {
        return format!(
            "No via fits within 1 mm of the pad at {}: move the tracks or parts around it (MoveFootprint, DeleteTrack), then place a {net} via beside it with AddVia and join it with AddTrack.",
            at_mm(pad.shape.bbox().center())
        );
    };
    let via = serde_json::json!({
        "type": "AddVia", "position": v.at, "net": net, "drill": v.drill, "diameter": v.diameter,
    });
    let track = serde_json::json!({
        "type": "AddTrack", "layer": pad.layer, "a": v.from, "b": v.at, "width": v.width, "net": net,
    });
    format!("Run these two commands (lengths in nm): {via} then {track}. Then run the DRC again: it names the next pad.")
}

fn at_mm(at: Point) -> String {
    format!("({:.2}, {:.2}) mm", to_mm(at.x), to_mm(at.y))
}

fn too_far(geo: &BoardGeometry, taps: &Taps, fp: &eak_core::FootprintInstance, x: &Far) -> Finding {
    let pad = x.pad;
    let net = &pad.net;
    let at = pad.shape.bbox().center();
    let same = geo
        .copper
        .iter()
        .filter(|i| i.layer == pad.layer && i.net == *net);
    let all = same
        .filter(|i| taps.leaves(i))
        .map(|i| (gap(&pad.shape, &i.shape), i));
    let nearest = all.min_by(|a, b| a.0.total_cmp(&b.0));
    let mut objects = vec![fp.id.clone()];
    let where_ = match (x.along, nearest) {
        (Some((d, via)), _) => {
            objects.push(via.object_id.clone());
            format!(
                "is {:.1} mm of copper from the nearest one, {}",
                d / 1e6,
                name(via)
            )
        }
        (None, Some((d, via))) => {
            objects.push(via.object_id.clone());
            format!(
                "reaches none within {SEARCH_MM} mm of copper; the nearest is {}, {:.1} mm away",
                name(via),
                d / 1e6
            )
        }
        (None, None) => "has none anywhere on the board".into(),
    };
    let more = match x.more {
        0 | 1 => String::new(),
        n => format!(" ({} more pads of it are too far as well)", n - 1),
    };
    let mut out = finding(
        RULE,
        x.severity,
        format!(
            "{}.{} ({net}) needs a via to the {net} plane within {} mm and {where_}{more}",
            fp.refdes, pad.sub, x.limit
        ),
        objects,
        Some(at),
    )
    .key(&format!("{}|{net}", fp.refdes));
    if let Some((d, _)) = x.along {
        let bound = crate::report::Bound::Max;
        out = out
            .measured((d / 1e3).round() / 1e3, "mm")
            .required(bound, x.limit, "mm");
    }
    out
}

fn one_via(
    p: &Project,
    geo: &BoardGeometry,
    places: &(PadVias, Filler),
    fp: &eak_core::FootprintInstance,
    pad: &CopperItem,
    limit: f64,
) -> Finding {
    let at = pad.shape.bbox().center();
    finding(
        RULE,
        Warning,
        format!(
            "{}.{} ({}) carries the ripple of a net above {POWER_A} A through one via; a case of this size needs 2 within {limit} mm",
            fp.refdes, pad.sub, pad.net
        ),
        vec![fp.id.clone()],
        Some(at),
    )
    .key(&format!("one via|{}", pad.sub))
    .measured(1.0, "vias")
    .required(crate::report::Bound::Min, 2.0, "vias")
    .fix(calls(p, geo, places, pad))
}

/// Pours under a pad that carries the load, on another layer, without a via near the pad: the
/// current cannot enter them there.
fn dead_ends(p: &Project, geo: &BoardGeometry, taps: &Taps, f: &mut Vec<Finding>) {
    let power = current::power_pads(p);
    let mut dead: BTreeMap<&Id, (&CopperItem, CopperLayer, Vec<String>, f64)> = BTreeMap::new();
    for it in geo
        .copper
        .iter()
        .filter(|i| i.kind == ItemKind::Pad && !i.net.is_empty())
    {
        let amps = power.get(&(it.object_id.clone(), it.sub.clone()));
        let Some(&amps) = amps.filter(|a| **a >= POWER_A) else {
            continue;
        };
        if object_class(p, it) != ObjectClass::SmdPad {
            continue;
        }
        let near: Vec<&CopperItem> = geo
            .copper
            .iter()
            .filter(|i| i.layer == it.layer && i.net == it.net && i.kind != ItemKind::Track)
            .filter(|i| gap(&i.shape, &it.shape) <= BULK_MAX_MM * 1e6)
            .collect();
        for fill in under(p, geo, it) {
            if near
                .iter()
                .any(|i| taps.of(i).iter().any(|(_, z)| *z == fill.zone_id))
            {
                continue;
            }
            let refdes = p
                .pcb
                .footprints
                .get(&it.object_id)
                .map_or("?", |x| x.refdes.as_str());
            let entry = dead
                .entry(&fill.zone_id)
                .or_insert((it, fill.layer, vec![], amps));
            entry.2.push(format!("{refdes}.{}", it.sub));
            entry.3 = entry.3.max(amps);
        }
    }
    for (zone, (pad, layer, pads, amps)) in dead {
        let shown = pads.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
        let more = match pads.len().saturating_sub(6) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let layer = layer.name();
        f.push(
            finding(
                RULE,
                Warning,
                format!(
                    "the {} pour {zone} on {layer} takes no share of the {amps:.1} A at {shown}{more}: no via joins it within {BULK_MAX_MM} mm of the pad",
                    pad.net
                ),
                vec![zone.clone(), pad.object_id.clone()],
                Some(pad.shape.bbox().center()),
            )
            .key("dead end")
            .fix(format!(
                "Add {} vias in or beside these pads (StitchZones, or AddVia), or do not count the pour on {layer} as a conductor.",
                pad.net
            )),
        );
    }
}
