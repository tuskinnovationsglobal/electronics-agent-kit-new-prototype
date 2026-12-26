//! Net currents and the copper that has to carry them.
//!
//! [`net_currents`] gathers what the project says about each net's current: a declared value, a
//! requirement rail, a fuse rating, the text on a connector, the output rating of a converter.
//! What is stated for one net also runs through the parts in series with it. Everything but a
//! declared value is an assumption and says where it comes from. A net nothing is known about has
//! no entry: it stays unknown.
//!
//! [`weak_copper`] checks routed copper against these currents as a flow through the net: tracks
//! and vias side by side add up, and a branch to a divider or a bypass capacitor is not asked to
//! carry the load. Capacities are IPC-2221 (`crate::ipc`, not verified against the standard text).

use crate::copper::{distance, CopperItem, ItemKind, ZoneFill};
use crate::ipc;
use crate::placement_intel::is_ground;
use crate::power_path::{amps_in, Kind, PowerPath};
use eak_core::geom::to_mm;
use eak_core::requirements::{ReqEntry, ReqItemKind, ReqStatus, ReqUnit, ReqValue};
use eak_core::{Id, Project};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Where the current of a net comes from, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Basis {
    /// `SetNetCurrent`.
    Declared,
    /// `current_continuous` of a requirement rail.
    Requirement,
    /// The rating of a fuse in the net.
    Fuse,
    /// The value of a connector, such as `24V 20A`.
    Connector,
    /// What a converter can deliver at most. The design may need less.
    ConverterRating,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetCurrent {
    pub amps: f64,
    pub basis: Basis,
    /// What says so, for messages: `connector J1 "24V 20A"`.
    pub source: String,
}

fn requirement_amps(entry: &ReqEntry) -> Option<f64> {
    use ReqStatus::{Confirmed, Derived, NeedsConfirmation};
    let usable = matches!(entry.status, Confirmed | Derived | NeedsConfirmation);
    if !usable || !entry.conflicts.is_empty() {
        return None;
    }
    let (value, unit) = match entry.value.as_ref()? {
        ReqValue::Number { value, unit, .. } => (*value, *unit),
        ReqValue::Range {
            min,
            nom,
            max,
            unit,
        } => (max.or(*nom).or(*min)?, *unit),
        _ => return None,
    };
    match unit {
        ReqUnit::Ampere => Some(value),
        ReqUnit::Milliampere => Some(value * 1e-3),
        _ => None,
    }
}

/// `+3V3` and `3V3` are the same rail.
fn bare(name: &str) -> String {
    name.trim_start_matches(['+', '/']).to_ascii_uppercase()
}

/// Give every net in series with a known one its current, limited by the rating of the part
/// between them. A declared current is never replaced; of several others the largest stays.
fn spread(path: &PowerPath, out: &mut BTreeMap<String, NetCurrent>, fixed: &BTreeSet<String>) {
    // Each round reaches one part further; more rounds than parts change nothing.
    for _ in 0..=path.elements.len() {
        let mut changed = false;
        for e in &path.elements {
            for (from, to) in [(&e.a.net, &e.b.net), (&e.b.net, &e.a.net)] {
                if is_ground(from) || is_ground(to) || fixed.contains(to) {
                    continue;
                }
                let Some(known) = out.get(from).cloned() else {
                    continue;
                };
                let amps = e.rating_a.map_or(known.amps, |r| r.min(known.amps));
                if out.get(to).is_some_and(|o| o.amps >= amps - 1e-9) {
                    continue;
                }
                let source = if known.source.contains("through") {
                    known.source
                } else {
                    format!("{}, through {}", known.source, e.refdes)
                };
                let basis = known.basis.max(Basis::Requirement);
                let next = NetCurrent {
                    amps,
                    basis,
                    source,
                };
                out.insert(to.clone(), next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// The current of every net the project says something about.
pub fn net_currents(p: &Project, path: &PowerPath) -> BTreeMap<String, NetCurrent> {
    let mut out: BTreeMap<String, NetCurrent> = BTreeMap::new();
    let usable = |a: f64| a.is_finite() && a > 0.0;
    for (net, &amps) in p.constraints.net_currents_a.iter().filter(|x| usable(*x.1)) {
        let declared = NetCurrent {
            amps,
            basis: Basis::Declared,
            source: "declared".into(),
        };
        out.insert(net.clone(), declared);
    }
    let fixed: BTreeSet<String> = out.keys().cloned().collect();
    let mut state = |net: &str, amps: f64, basis: Basis, source: String| {
        if is_ground(net) || !usable(amps) {
            return;
        }
        // The stronger statement wins, not the larger one.
        if out.get(net).is_none_or(|o| basis < o.basis) {
            let current = NetCurrent {
                amps,
                basis,
                source,
            };
            out.insert(net.to_string(), current);
        }
    };
    let mut nets: BTreeSet<&str> = BTreeSet::new();
    nets.extend(
        path.elements
            .iter()
            .flat_map(|e| e.ends().map(|x| x.net.as_str())),
    );
    for c in &path.converters {
        let ends = c.inputs.iter().chain(&c.switch).chain(&c.outputs);
        nets.extend(ends.map(|x| x.net.as_str()));
    }
    nets.extend(
        path.terminals
            .iter()
            .flat_map(|t| t.ends.iter().map(|x| x.net.as_str())),
    );
    let items = p.requirement_set.items.values();
    for item in items.filter(|i| i.kind == ReqItemKind::Rail) {
        let amps = item
            .fields
            .get("current_continuous")
            .and_then(requirement_amps);
        for net in nets.iter().filter(|n| bare(n) == bare(&item.name)) {
            if let Some(amps) = amps {
                let source = format!("requirement rail {}", item.name);
                state(net, amps, Basis::Requirement, source);
            }
        }
    }
    for e in path.elements.iter().filter(|e| e.kind == Kind::Fuse) {
        for end in e.ends() {
            if let Some(amps) = e.rating_a {
                let source = format!("fuse {} rated {amps} A", e.refdes);
                state(&end.net, amps, Basis::Fuse, source);
            }
        }
    }
    for t in &path.terminals {
        let live: Vec<&str> = t
            .ends
            .iter()
            .map(|e| e.net.as_str())
            .filter(|n| !is_ground(n))
            .collect();
        if let (Some(amps), [net]) = (amps_in(&t.value), live.as_slice()) {
            let source = format!("connector {} \"{}\"", t.refdes, t.value);
            state(net, amps, Basis::Connector, source);
        }
    }
    spread(path, &mut out, &fixed);
    // Only where nothing else is known: a converter may be far larger than its load.
    let known: BTreeSet<String> = out.keys().cloned().collect();
    for c in &path.converters {
        let Some(amps) = c.output_max_a.filter(|a| usable(*a)) else {
            continue;
        };
        for end in c.inputs.iter().chain(&c.switch).chain(&c.outputs) {
            if !is_ground(&end.net) && !known.contains(&end.net) {
                let entry = out.entry(end.net.clone()).or_insert_with(|| NetCurrent {
                    amps: 0.0,
                    basis: Basis::ConverterRating,
                    source: String::new(),
                });
                if entry.amps < amps {
                    entry.amps = amps;
                    entry.source = format!("output rating of {}", c.refdes);
                }
            }
        }
    }
    spread(path, &mut out, &known);
    out
}

/// A track or via too small for the current that has to pass it.
#[derive(Debug, Clone, PartialEq)]
pub struct Weak {
    pub kind: ItemKind,
    pub object_id: Id,
    pub net: String,
    /// What it can carry, and what it has to carry beside the copper in parallel with it (A).
    pub carries_a: f64,
    pub needs_a: f64,
}

#[derive(Debug, Clone, Default)]
pub struct CopperCheck {
    /// Nets whose tracks and vias were judged by the current between their power parts.
    pub checked: BTreeSet<String>,
    pub weak: Vec<Weak>,
}

/// One net's copper: nodes are objects, zone islands and parts, `capacity` in amps.
struct Graph {
    capacity: Vec<f64>,
    links: Vec<Vec<usize>>,
    objects: Vec<Option<(ItemKind, Id)>>,
}

const UNLIMITED: f64 = f64::INFINITY;

impl Graph {
    fn node(&mut self, capacity: f64, object: Option<(ItemKind, Id)>) -> usize {
        self.capacity.push(capacity);
        self.links.push(vec![]);
        self.objects.push(object);
        self.capacity.len() - 1
    }

    fn join(&mut self, a: usize, b: usize) {
        if a != b && !self.links[a].contains(&b) {
            self.links[a].push(b);
            self.links[b].push(a);
        }
    }

    /// Largest flow from node `from` into `sinks` (node, limit), up to `want`, and when it falls
    /// short the nodes that hold it back.
    fn flow(&self, from: usize, sinks: &[(usize, f64)], want: f64) -> (f64, Vec<usize>) {
        // Every node is split: 2k takes current in, 2k + 1 gives it out, its capacity between.
        let end = 2 * self.capacity.len();
        let mut edges: Vec<(usize, f64)> = vec![];
        let mut out: Vec<Vec<usize>> = vec![vec![]; end + 1];
        let mut edge = |a: usize, b: usize, cap: f64| {
            out[a].push(edges.len());
            edges.push((b, cap));
            out[b].push(edges.len());
            edges.push((a, 0.0));
        };
        for (k, cap) in self.capacity.iter().enumerate() {
            edge(2 * k, 2 * k + 1, if k == from { UNLIMITED } else { *cap });
            for l in &self.links[k] {
                edge(2 * k + 1, 2 * l, UNLIMITED);
            }
        }
        for (k, limit) in sinks {
            edge(2 * k + 1, end, *limit);
        }
        let mut total = 0.0;
        loop {
            // Shortest path with room left.
            let mut via: Vec<Option<usize>> = vec![None; end + 1];
            let mut seen = vec![false; end + 1];
            seen[2 * from] = true;
            let mut queue = VecDeque::from([2 * from]);
            while let Some(n) = queue.pop_front() {
                for &e in &out[n] {
                    let (to, room) = edges[e];
                    if room > 1e-9 && !seen[to] {
                        seen[to] = true;
                        via[to] = Some(e);
                        queue.push_back(to);
                    }
                }
            }
            if !seen[end] || total + 1e-6 >= want {
                let cut = (0..self.capacity.len()).filter(|k| seen[2 * k] && !seen[2 * k + 1]);
                return (total, cut.collect());
            }
            let mut room = want - total;
            let mut at = end;
            while let Some(e) = via[at] {
                room = room.min(edges[e].1);
                at = edges[e ^ 1].0;
            }
            let mut at = end;
            while let Some(e) = via[at] {
                edges[e].1 -= room;
                edges[e ^ 1].1 += room;
                at = edges[e ^ 1].0;
            }
            total += room;
        }
    }

    /// Nodes connected to `from`.
    fn reach(&self, from: usize) -> Vec<bool> {
        let mut seen = vec![false; self.capacity.len()];
        let mut stack = vec![from];
        while let Some(k) = stack.pop() {
            if !std::mem::replace(&mut seen[k], true) {
                stack.extend(&self.links[k]);
            }
        }
        seen
    }
}

/// Current one track or via can carry (A). `None` when an input is missing: a via without a
/// declared plating thickness.
fn capacity_a(p: &Project, kind: ItemKind, id: &str) -> Option<f64> {
    let c = &p.constraints;
    match kind {
        ItemKind::Track => {
            let t = p.pcb.tracks.get(id)?;
            let oz = p.pcb.board.stackup.copper_oz(t.layer).unwrap_or(0.0);
            let mil = to_mm(t.width) * ipc::MIL_PER_MM;
            Some(ipc::trace_current_a(
                mil,
                !t.layer.is_outer(),
                oz,
                c.temp_rise_c,
            ))
        }
        ItemKind::Via => {
            let v = p.pcb.vias.get(id)?;
            let mil = to_mm(v.drill) * ipc::MIL_PER_MM;
            ipc::via_current_a(mil, c.via_plating_um? / 25.4, c.temp_rise_c).ok()
        }
        _ => None,
    }
}

/// Check the tracks and vias of every net with a known current against what has to flow between
/// its power parts. A net with fewer than two power parts on its copper is not judged.
pub fn weak_copper(
    p: &Project,
    path: &PowerPath,
    currents: &BTreeMap<String, NetCurrent>,
    items: &[CopperItem],
    fills: &[ZoneFill],
) -> CopperCheck {
    let mut out = CopperCheck::default();
    for (net, current) in currents {
        let terminals = path.trunk_terminals(net);
        if terminals.len() < 2 {
            continue;
        }
        let mine: Vec<&CopperItem> = items.iter().filter(|i| i.net == *net).collect();
        if !mine
            .iter()
            .any(|i| matches!(i.kind, ItemKind::Track | ItemKind::Via))
        {
            continue;
        }
        let mut g = Graph {
            capacity: vec![],
            links: vec![],
            objects: vec![],
        };
        // One node per object: an arc is several items, a via or through-hole pad has one per layer.
        let mut nodes: BTreeMap<(ItemKind, &str, &str), usize> = BTreeMap::new();
        let mut of: Vec<usize> = vec![];
        for i in &mine {
            let key = (i.kind, i.object_id.as_str(), i.sub.as_str());
            let k = *nodes.entry(key).or_insert_with(|| {
                let cap = capacity_a(p, i.kind, &i.object_id).unwrap_or(UNLIMITED);
                g.node(cap, Some((i.kind, i.object_id.clone())))
            });
            of.push(k);
        }
        for (a, x) in mine.iter().enumerate() {
            for (b, y) in mine.iter().enumerate().skip(a + 1) {
                let near = x.layer == y.layer
                    && x.shape.bbox().inflate(1).intersects(&y.shape.bbox())
                    && distance(&x.shape, &y.shape) <= 0.0;
                if near {
                    g.join(of[a], of[b]);
                }
            }
        }
        for f in fills.iter().filter(|f| f.net == *net) {
            let islands: Vec<usize> = (0..f.islands).map(|_| g.node(UNLIMITED, None)).collect();
            for (a, x) in mine.iter().enumerate().filter(|(_, x)| x.layer == f.layer) {
                for k in f.islands_touching(&x.shape) {
                    if let Some(island) = islands.get(k as usize - 1) {
                        g.join(of[a], *island);
                    }
                }
            }
        }
        // The pads of one part are joined inside it: a lead frame, a cable.
        let mut ends: Vec<(usize, f64)> = vec![];
        for t in &terminals {
            let hub = g.node(UNLIMITED, None);
            for pad in &t.pads {
                if let Some(k) = nodes.get(&(ItemKind::Pad, t.part.as_str(), pad.as_str())) {
                    g.join(hub, *k);
                }
            }
            let limit = t.limit_a.unwrap_or(UNLIMITED).min(current.amps);
            ends.push((hub, limit));
        }
        out.checked.insert(net.clone());
        let mut found: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
        for (from, limit) in ends.clone() {
            let near = g.reach(from);
            let sinks: Vec<(usize, f64)> = ends
                .iter()
                .copied()
                .filter(|(k, _)| *k != from && near[*k])
                .collect();
            let want = limit.min(sinks.iter().map(|s| s.1).sum());
            // Every narrow place on the way, not only the first: each one found is taken as
            // fixed for the next look.
            loop {
                let (flow, cut) = g.flow(from, &sinks, want);
                if flow + 1e-6 >= want || cut.is_empty() {
                    break;
                }
                for &k in &cut {
                    let has = g.capacity[k];
                    let e = found.entry(k).or_insert((has, 0.0));
                    e.1 = e.1.max(want - (flow - has));
                }
                for k in cut {
                    g.capacity[k] = UNLIMITED;
                }
            }
        }
        for (k, (carries_a, needs_a)) in found {
            if let Some((kind, object_id)) = g.objects[k].clone() {
                out.weak.push(Weak {
                    kind,
                    object_id,
                    net: net.clone(),
                    carries_a,
                    needs_a,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copper;
    use crate::power_path;
    use eak_core::geom::mm;
    use eak_core::{CopperLayer, FootprintInstance, Point, Rotation, Side, Track, Via};

    fn add(p: &mut Project, refdes: &str, part: &str, x: f64, nets: &[(&str, &str)]) {
        let def = eak_core::builtin::get(part).unwrap();
        let mut pad_nets = BTreeMap::new();
        for (pin, net) in nets {
            for pad in &def.pin_map[*pin] {
                pad_nets.insert(pad.clone(), net.to_string());
            }
        }
        let fp = FootprintInstance {
            id: format!("fp_{refdes}"),
            symbol_id: format!("sym_{refdes}"),
            component_id: part.into(),
            refdes: refdes.into(),
            position: Point::mm(x, 0.0),
            rotation: Rotation::R0,
            side: Side::Top,
            locked: false,
            pad_nets,
        };
        p.library.insert(def.id.clone(), def);
        p.pcb.footprints.insert(fp.id.clone(), fp);
    }

    fn pad(p: &Project, id: &str, number: &str) -> Point {
        let fp = &p.pcb.footprints[id];
        let def = &p.library[&fp.component_id];
        let pad = def.footprint.pads.iter().find(|x| x.number == number);
        p.pad_position(fp, pad.unwrap())
    }

    fn track(p: &mut Project, id: &str, layer: CopperLayer, width: f64, a: Point, b: Point) {
        let t = Track {
            id: id.into(),
            layer,
            width: mm(width),
            a,
            b,
            net: "VIN".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id.into(), t);
    }

    fn check(p: &Project) -> Vec<(String, f64)> {
        let path = power_path::of_board(p);
        let currents = net_currents(p, &path);
        let items = copper::items(p);
        let r = weak_copper(p, &path, &currents, &items, &[]);
        r.weak
            .into_iter()
            .map(|w| (w.object_id, w.needs_a))
            .collect()
    }

    /// Two terminals 30 mm apart and a small capacitor beside the first one.
    fn feed() -> Project {
        let mut p = Project::new("feed");
        let two = "TERM_1x02_P5.08";
        add(&mut p, "J1", two, 0.0, &[("1", "VIN"), ("2", "GND")]);
        add(&mut p, "J2", two, 30.0, &[("1", "VIN"), ("2", "GND")]);
        add(&mut p, "C1", "C_0603", 12.0, &[("1", "VIN"), ("2", "GND")]);
        p.constraints.net_currents_a.insert("VIN".into(), 3.0);
        p
    }

    #[test]
    fn the_way_to_the_load_carries_the_current_and_a_branch_does_not() {
        let mut p = feed();
        let (a, b, c) = (
            pad(&p, "fp_J1", "1"),
            pad(&p, "fp_J2", "1"),
            pad(&p, "fp_C1", "1"),
        );
        track(&mut p, "main", CopperLayer::Bottom, 1.5, a, b);
        track(&mut p, "branch", CopperLayer::Top, 0.25, a, c);
        assert!(check(&p).is_empty(), "{:?}", check(&p));
        p.pcb.tracks.get_mut("main").unwrap().width = mm(0.25);
        assert_eq!(check(&p), [("main".to_string(), 3.0)]);
    }

    #[test]
    fn copper_side_by_side_adds_up() {
        let mut p = feed();
        let (a, b) = (pad(&p, "fp_J1", "1"), pad(&p, "fp_J2", "1"));
        track(&mut p, "top", CopperLayer::Top, 0.8, a, b);
        assert_eq!(check(&p).len(), 1);
        track(&mut p, "bottom", CopperLayer::Bottom, 0.8, a, b);
        assert!(check(&p).is_empty(), "{:?}", check(&p));
        p.pcb.tracks.get_mut("bottom").unwrap().width = mm(0.2);
        assert_eq!(check(&p).len(), 2);
    }

    #[test]
    fn one_small_via_does_not_carry_the_load_but_four_do() {
        let mut p = feed();
        p.constraints.via_plating_um = Some(25.0);
        let (a, b) = (pad(&p, "fp_J1", "1"), pad(&p, "fp_J2", "1"));
        let mid = Point::new((a.x + b.x) / 2, a.y);
        // The through-hole pads are on both layers, so end the tracks short of them.
        track(&mut p, "t1", CopperLayer::Top, 3.0, a, mid);
        track(&mut p, "t2", CopperLayer::Bottom, 3.0, mid, b);
        let via = |p: &mut Project, k: i64| {
            let v = Via {
                id: format!("v{k}"),
                position: Point::new(mid.x + mm(0.7) * (k % 2), mid.y + mm(0.7) * (k / 2)),
                drill: mm(0.3),
                diameter: mm(0.6),
                net: "VIN".into(),
                from: CopperLayer::Top,
                to: CopperLayer::Bottom,
            };
            p.pcb.vias.insert(v.id.clone(), v);
        };
        via(&mut p, 0);
        assert_eq!(check(&p), [("v0".to_string(), 3.0)]);
        (1..4).for_each(|k| via(&mut p, k));
        assert!(check(&p).is_empty(), "{:?}", check(&p));
    }

    #[test]
    fn currents_come_from_the_design_and_say_from_where() {
        let mut p = Project::new("bridge");
        let fet = "AO4406A_SO-8";
        add(
            &mut p,
            "J1",
            "TERM_1x02_P5.08",
            0.0,
            &[("1", "VBAT"), ("2", "GND")],
        );
        add(&mut p, "C1", "C_1210", 5.0, &[("1", "VBAT"), ("2", "GND")]);
        add(&mut p, "Q1", fet, 10.0, &[("5", "VBAT"), ("1", "SW")]);
        add(&mut p, "Q2", fet, 20.0, &[("5", "SW"), ("1", "GND")]);
        add(
            &mut p,
            "U1",
            "LMR33630_HSOIC-8",
            30.0,
            &[("2", "V12"), ("8", "LX")],
        );
        let of = |p: &Project| net_currents(p, &power_path::of_board(p));
        assert!(!of(&p).contains_key("VBAT"), "nothing says how much");
        let lx = &of(&p)["LX"];
        assert_eq!((lx.amps, lx.basis), (3.0, Basis::ConverterRating));

        p.library.get_mut("TERM_1x02_P5.08").unwrap().default_value = "24V 10A".into();
        let c = of(&p);
        assert_eq!((c["VBAT"].amps, c["VBAT"].basis), (10.0, Basis::Connector));
        assert_eq!(c["SW"].amps, 10.0);
        assert!(c["SW"].source.contains("J1") && c["SW"].source.contains("Q1"));

        p.constraints.net_currents_a.insert("VBAT".into(), 6.0);
        let c = of(&p);
        assert_eq!((c["VBAT"].amps, c["VBAT"].basis), (6.0, Basis::Declared));
        assert_eq!((c["SW"].amps, c["SW"].basis), (6.0, Basis::Requirement));
        assert!(!c.contains_key("GND"));
    }
}
