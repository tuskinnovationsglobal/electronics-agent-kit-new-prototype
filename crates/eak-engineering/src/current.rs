//! Net currents and the copper that has to carry them.
//!
//! [`net_currents`] gathers what the project says about each net's current: a declared value, a
//! requirement rail, a fuse rating, the text on a connector, the output rating of a converter.
//! What is stated for one net also runs through the parts in series with it. Everything but a
//! declared value is an assumption and says where it comes from. A net nothing is known about has
//! no entry: it stays unknown.
//!
//! [`weak_copper`] checks routed copper against these currents. A declared current is told apart by
//! the loads of the net, and each track and via is held to what it carries ([`crate::sinks`]). Any
//! other current, and the necks of pours, are checked as a flow through the net: copper side by side
//! adds up, and a branch to a divider or a bypass capacitor is not asked to carry the load. A pour
//! counts with the width of its necks. Capacities are IPC-2221 (`crate::ipc`, not verified against the standard text).

use crate::copper::{distance, CopperItem, ItemKind, ZoneFill};
use crate::ipc;
use crate::placement_intel::is_ground;
use crate::power_path;
use crate::power_path::{amps_in, Kind, PowerPath};
use crate::sinks::{self, Demand, End, Place};
use eak_core::geom::to_mm;
use eak_core::requirements::{ReqEntry, ReqItemKind, ReqStatus, ReqUnit, ReqValue};
use eak_core::{Id, Point, Project};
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
    /// What a converter can deliver at most. The design may need less, or on a net the converter
    /// only taps far more: good enough to lay a pour or to join a pad solidly, never to pass a check.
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

/// A current the project states for a net.
struct Stated {
    net: String,
    amps: f64,
    basis: Basis,
    source: String,
}

/// What requirement rails, fuses and the text on connectors say, for the nets of `path` and those
/// with a declared current.
fn stated(p: &Project, path: &PowerPath) -> Vec<Stated> {
    let mut out: Vec<Stated> = vec![];
    let mut state = |net: &str, amps: f64, basis: Basis, source: String| {
        out.push(Stated {
            net: net.to_string(),
            amps,
            basis,
            source,
        });
    };
    let declared = p.constraints.net_currents_a.keys();
    let mut nets: BTreeSet<&str> = declared.map(String::as_str).collect();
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
    out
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
    for s in stated(p, path) {
        state(&s.net, s.amps, s.basis, s.source);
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

/// Barrel plating (µm) used while `via_plating_um` is not declared. More than most fabricators
/// guarantee, so a via that fails with it fails anyway; one that passes stays UNKNOWN in DRC-027.
pub const GENEROUS_PLATING_UM: f64 = 25.0;

/// From this current on a pad joins its pour without thermal relief.
pub const SOLID_FROM_A: f64 = 2.0;

/// Pads that join a pour of their net solidly: those of [`power_pads`] from [`SOLID_FROM_A`] on.
/// Four spokes would carry a few amps at most and keep the heat in the part. The price is a pad
/// that needs more heat to solder.
pub fn solid_pads(p: &Project) -> BTreeMap<(Id, String), f64> {
    let mut pads = power_pads(p);
    pads.retain(|_, amps| *amps >= SOLID_FROM_A);
    pads
}

/// The pads the load current of a power part runs through, its ground pads included, as
/// (footprint, pad), with the current of the part (A). Only parts with a known current.
pub fn power_pads(p: &Project) -> BTreeMap<(Id, String), f64> {
    let path = power_path::of_board(p);
    let currents = net_currents(p, &path);
    let mut out = BTreeMap::new();
    // The largest current on the nets of a part.
    let most = |ends: &[&power_path::End]| {
        let all = ends
            .iter()
            .filter_map(|x| currents.get(&x.net))
            .map(|c| c.amps);
        all.reduce(f64::max)
    };
    let mut add = |part: &Id, end: &power_path::End, amps: f64| {
        for pad in &end.pads {
            out.insert((part.clone(), pad.clone()), amps);
        }
    };
    for e in &path.elements {
        if let Some(amps) = most(&e.ends()) {
            e.ends().into_iter().for_each(|end| add(&e.part, end, amps));
        }
    }
    for c in &path.converters {
        let live: Vec<_> = c.inputs.iter().chain(&c.switch).chain(&c.outputs).collect();
        if let Some(amps) = most(&live) {
            live.into_iter()
                .chain(&c.grounds)
                .for_each(|x| add(&c.part, x, amps));
        }
    }
    for t in path.terminals.iter().filter(|t| t.ends.len() <= 3) {
        for end in &t.ends {
            let all: Vec<_> = t.ends.iter().collect();
            let amps = if is_ground(&end.net) {
                most(&all)
            } else {
                most(&[end])
            };
            if let Some(amps) = amps {
                add(&t.part, end, amps);
            }
        }
    }
    out
}

/// A track, via or neck of a pour too small for the current that has to pass it.
#[derive(Debug, Clone, PartialEq)]
pub struct Weak {
    pub kind: ItemKind,
    pub object_id: Id,
    pub net: String,
    /// What it can carry, and what it has to carry beside the copper in parallel with it (A).
    pub carries_a: f64,
    pub needs_a: f64,
    /// Where, and how wide (mm), for the neck of a pour.
    pub neck: Option<(Point, f64)>,
    /// Where it stands in its net, when the copper was solved.
    pub place: Option<Place>,
    /// The copper beside it could take the rest, but does not by itself: the current divides by
    /// resistance.
    pub crowded: bool,
}

/// Copper of a net that is large enough or not depending on how its loads share the current.
#[derive(Debug, Clone, PartialEq)]
pub struct Unsettled {
    pub net: String,
    /// What is too small if the worst split is the true one; `needs_a` is that worst case.
    pub weak: Vec<Weak>,
    /// Why the split is not known.
    pub why: String,
    /// The loads to declare: symbol id, reference and pins.
    pub loads: Vec<(Id, String, Vec<String>)>,
}

#[derive(Debug, Clone, Default)]
pub struct CopperCheck {
    /// Nets whose copper was judged by the current between their parts.
    pub checked: BTreeSet<String>,
    pub weak: Vec<Weak>,
    /// At most one for each net.
    pub unsettled: Vec<Unsettled>,
    /// By net: parts whose pins were taken to share their current evenly.
    pub assumed: BTreeMap<String, Vec<String>>,
    /// By net: why the current of some of its copper is not known. Never a pass.
    pub unsolved: BTreeMap<String, String>,
}

/// One net's copper: nodes are objects, zone islands and parts, `capacity` in amps.
struct Graph {
    capacity: Vec<f64>,
    links: Vec<Vec<usize>>,
    objects: Vec<Option<(ItemKind, Id)>>,
    necks: BTreeMap<usize, (Point, f64)>,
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
            ipc::via_current_a(
                mil,
                c.via_plating_um.unwrap_or(GENEROUS_PLATING_UM) / 25.4,
                c.temp_rise_c,
            )
            .ok()
        }
        _ => None,
    }
}

/// Join the copper in `touching` (item, node) through the pour `f`. The pour is taken apart from its
/// widest places down: where two pieces with copper on them meet, the width of that neck limits
/// what passes between them. Copper joins at the cells it covers.
fn join_pour(
    g: &mut Graph,
    f: &ZoneFill,
    touching: &[(&CopperItem, usize)],
    amps: impl Fn(f64) -> f64,
) {
    let depth = f.depths();
    let mut at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (item, node) in touching {
        for cell in f.cells_under(&item.shape) {
            at.entry(cell).or_default().push(*node);
        }
    }
    let mut cells: Vec<usize> = (0..f.cells.len()).filter(|i| f.cells[*i] != 0).collect();
    cells.sort_by_key(|i| (std::cmp::Reverse(depth[*i]), *i));
    let mut parent: Vec<usize> = (0..f.cells.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    // Per piece (by its root cell): the graph node that stands for its copper.
    let mut piece: BTreeMap<usize, usize> = BTreeMap::new();
    // Where a node already joined the pour: one place in each piece is enough.
    let mut homes: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut done = vec![false; f.cells.len()];
    for i in cells {
        done[i] = true;
        let (c, r) = (i % f.cols, i / f.cols);
        let width = (2.0 * f64::from(depth[i]) / 5.0 - 1.0) * f.pitch as f64 / 1e6;
        // A piece of pour this wide between two nodes.
        let link = |g: &mut Graph, x: usize, y: usize| {
            let neck = g.node(amps(width), Some((ItemKind::Zone, f.zone_id.clone())));
            g.necks.insert(neck, (f.cell_center(c, r), width));
            g.join(x, neck);
            g.join(neck, y);
            neck
        };
        let around = [
            (c > 0).then(|| i - 1),
            (c + 1 < f.cols).then_some(i + 1),
            (r > 0).then(|| i - f.cols),
            (r + 1 < f.rows).then_some(i + f.cols),
        ];
        for j in around.into_iter().flatten().filter(|j| done[*j]) {
            let (a, b) = (root(&mut parent, i), root(&mut parent, j));
            if a == b {
                continue;
            }
            parent[b] = a;
            let node = match (piece.remove(&a), piece.remove(&b)) {
                // What joins later meets both sides at their neck.
                (Some(x), Some(y)) if x != y => Some(link(g, x, y)),
                (x, y) => x.or(y),
            };
            if let Some(node) = node {
                piece.insert(a, node);
            }
        }
        let a = root(&mut parent, i);
        for node in at.get(&i).into_iter().flatten() {
            let before = homes.entry(*node).or_default().clone();
            if before.into_iter().any(|h| root(&mut parent, h) == a) {
                continue;
            }
            homes.entry(*node).or_default().push(i);
            match piece.get(&a) {
                Some(have) => {
                    link(g, *have, *node);
                }
                None => {
                    piece.insert(a, *node);
                }
            }
        }
    }
}

/// Supply pins and connector pads on `net` of the parts other than `source`, as (footprint, pad).
fn loads(p: &Project, net: &str, source: &Id) -> Vec<(Id, String)> {
    let mut out = vec![];
    for fp in p.pcb.footprints.values().filter(|fp| fp.id != *source) {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let connector = def.category.to_ascii_lowercase().contains("connector");
        for pin in &def.symbol.pins {
            use eak_core::PinType::{PowerIn, PowerOut};
            if !connector && !matches!(pin.electrical_type, PowerIn | PowerOut) {
                continue;
            }
            let pads = def.pin_map.get(&pin.number).into_iter().flatten();
            let pads = pads.filter(|pad| fp.pad_nets.get(*pad).is_some_and(|n| n == net));
            out.extend(pads.map(|pad| (fp.id.clone(), pad.clone())));
        }
    }
    out
}

type Nodes<'a> = BTreeMap<(ItemKind, &'a str, &'a str), usize>;

/// The copper of one net as a graph, and the node of each object.
fn graph<'a>(p: &Project, mine: &[&'a CopperItem], fills: &[&ZoneFill]) -> (Graph, Nodes<'a>) {
    let mut g = Graph {
        capacity: vec![],
        links: vec![],
        objects: vec![],
        necks: BTreeMap::new(),
    };
    // One node per object: an arc is several items, a via or through-hole pad has one per layer.
    let mut nodes: Nodes = BTreeMap::new();
    let mut of: Vec<usize> = vec![];
    for i in mine {
        let key = (i.kind, i.object_id.as_str(), i.sub.as_str());
        let k = *nodes.entry(key).or_insert_with(|| {
            let cap = capacity_a(p, i.kind, &i.object_id).unwrap_or(UNLIMITED);
            g.node(cap, Some((i.kind, i.object_id.clone())))
        });
        of.push(k);
    }
    // Only items whose boxes overlap in x can touch.
    let boxes: Vec<_> = mine.iter().map(|i| i.shape.bbox().inflate(1)).collect();
    let mut order: Vec<usize> = (0..mine.len()).collect();
    order.sort_by_key(|&i| (boxes[i].min.x, i));
    for (k, &a) in order.iter().enumerate() {
        for &b in &order[k + 1..] {
            if boxes[b].min.x > boxes[a].max.x {
                break;
            }
            let near = mine[a].layer == mine[b].layer
                && boxes[a].intersects(&boxes[b])
                && distance(&mine[a].shape, &mine[b].shape) <= 0.0;
            if near {
                g.join(of[a], of[b]);
            }
        }
    }
    for f in fills {
        let touching = mine.iter().zip(&of).filter(|(x, _)| x.layer == f.layer);
        let touching: Vec<(&CopperItem, usize)> = touching.map(|(x, k)| (*x, *k)).collect();
        let oz = p.pcb.board.stackup.copper_oz(f.layer).unwrap_or(0.0);
        let amps = |width: f64| {
            let mil = width * ipc::MIL_PER_MM;
            ipc::trace_current_a(mil, !f.layer.is_outer(), oz, p.constraints.temp_rise_c)
        };
        join_pour(&mut g, f, &touching, amps);
    }
    (g, nodes)
}

/// What each narrow place carries and what it needs (A), by node.
type Found = BTreeMap<usize, (f64, f64)>;

/// Every narrow place on the way from `from` to `sinks`, not only the first: each one found is taken
/// as fixed for the next look.
fn narrow(g: &mut Graph, from: usize, sinks: &[(usize, f64)], limit: f64, found: &mut Found) {
    let near = g.reach(from);
    let sinks = sinks.iter().copied();
    let sinks: Vec<(usize, f64)> = sinks.filter(|(k, _)| *k != from && near[*k]).collect();
    let want = limit.min(sinks.iter().map(|s| s.1).sum());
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

fn weak_of(g: &Graph, net: &str, found: &Found) -> Vec<Weak> {
    let of = |(k, (carries_a, needs_a)): (&usize, &(f64, f64))| {
        let (kind, object_id) = g.objects[*k].clone()?;
        Some(Weak {
            kind,
            object_id,
            net: net.into(),
            carries_a: *carries_a,
            needs_a: *needs_a,
            neck: g.necks.get(k).copied(),
            place: None,
            crowded: false,
        })
    };
    found.iter().filter_map(of).collect()
}

/// Check the copper of every net with a known current. A declared current is told apart by the
/// loads of the net ([`crate::sinks`]); any other is checked against what has to flow between the
/// power parts of the net, or between its only power part and all its loads together.
pub fn weak_copper(
    p: &Project,
    path: &PowerPath,
    currents: &BTreeMap<String, NetCurrent>,
    items: &[CopperItem],
    fills: &[ZoneFill],
) -> CopperCheck {
    let mut out = CopperCheck::default();
    let mut by_net: BTreeMap<&str, Vec<&CopperItem>> = BTreeMap::new();
    for i in items.iter().filter(|i| currents.contains_key(&i.net)) {
        by_net.entry(&i.net).or_default().push(i);
    }
    for (net, current) in currents {
        let mine = by_net.remove(net.as_str()).unwrap_or_default();
        let pours: Vec<&ZoneFill> = fills.iter().filter(|f| f.net == *net).collect();
        // A net may be carried by its pour alone. Pads without any copper between them are DRC-004.
        let laid = |i: &&CopperItem| matches!(i.kind, ItemKind::Track | ItemKind::Via);
        if !mine.iter().any(laid) && pours.is_empty() {
            continue;
        }
        // What a converter could deliver says nothing about the load.
        if current.basis == Basis::ConverterRating {
            continue;
        }
        if current.basis == Basis::Declared {
            out.checked.insert(net.clone());
            settle(p, path, net, current.amps, &mine, &pours, &mut out);
            continue;
        }
        let terminals = path.trunk_terminals(net);
        // One power part and many small loads: together they take the current.
        let loads = match terminals.as_slice() {
            [one] => loads(p, net, &one.part),
            _ => vec![],
        };
        if terminals.len() < 2 && loads.is_empty() {
            continue;
        }
        let (mut g, nodes) = graph(p, &mine, &pours);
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
        if !loads.is_empty() {
            let hub = g.node(UNLIMITED, None);
            for (part, pad) in &loads {
                if let Some(k) = nodes.get(&(ItemKind::Pad, part.as_str(), pad.as_str())) {
                    g.join(hub, *k);
                }
            }
            ends.push((hub, current.amps));
        }
        out.checked.insert(net.clone());
        let mut found = Found::new();
        for (from, limit) in &ends {
            narrow(&mut g, *from, &ends, *limit, &mut found);
        }
        out.weak.extend(weak_of(&g, net, &found));
    }
    out
}

/// Judge the copper of a net with a declared current by what each piece of it carries.
fn settle(
    p: &Project,
    path: &PowerPath,
    net: &str,
    total: f64,
    mine: &[&CopperItem],
    pours: &[&ZoneFill],
    out: &mut CopperCheck,
) {
    // What carries the whole current needs no second look.
    let mut small: BTreeMap<(ItemKind, Id), f64> = BTreeMap::new();
    for i in mine {
        let key = (i.kind, i.object_id.clone());
        if small.contains_key(&key) {
            continue;
        }
        if let Some(cap) = capacity_a(p, i.kind, &i.object_id).filter(|c| *c < total) {
            small.insert(key, cap);
        }
    }
    let too_small = |g: &Graph| g.necks.keys().any(|k| g.capacity[*k] < total);
    let mut built = (!pours.is_empty()).then(|| graph(p, mine, pours));
    let narrows = built.as_ref().is_some_and(|b| too_small(&b.0));
    if small.is_empty() && !narrows {
        return;
    }
    let ends = sinks::ends(p, path, net);
    let named = |ends: Vec<&End>| -> Vec<(Id, String, Vec<String>)> {
        let of = |e: &End| (e.symbol_id.clone(), e.refdes.clone(), e.pins.clone());
        ends.into_iter().map(of).collect()
    };
    let suspect = |key: &(ItemKind, Id), carries_a: f64, needs_a: f64, place| Weak {
        kind: key.0,
        object_id: key.1.clone(),
        net: net.into(),
        carries_a,
        needs_a,
        neck: None,
        place,
        crowded: false,
    };
    let plating = p.constraints.via_plating_um.unwrap_or(GENEROUS_PLATING_UM);
    let open: Vec<&End> = ends.iter().filter(|e| e.amps.is_none()).collect();
    let open = named(open);
    let solved =
        Demand::of(ends, total).and_then(|d| Ok((sinks::solve(p, mine, pours, &d, plating)?, d)));
    let (solved, demand) = match solved {
        Ok(x) => x,
        Err(why) => {
            // The total of the net is all there is to go by.
            let weak = small.iter().map(|(k, cap)| suspect(k, *cap, total, None));
            let weak: Vec<Weak> = weak.collect();
            if narrows {
                out.unsolved.insert(net.into(), why.clone());
            }
            if !weak.is_empty() {
                out.unsettled.push(Unsettled {
                    net: net.into(),
                    weak,
                    why,
                    loads: open,
                });
            }
            return;
        }
    };

    // Whether the copper as a whole can pass the current, whatever way it takes.
    let (mut g, nodes) = built.take().unwrap_or_else(|| graph(p, mine, pours));
    let places = |g: &mut Graph, e: &End, amps: f64| -> Vec<(usize, f64)> {
        let part = e.part.as_str();
        let keys = e.pads.iter().map(|pad| (ItemKind::Pad, part, pad.as_str()));
        let pads: Vec<usize> = keys.filter_map(|key| nodes.get(&key).copied()).collect();
        if !e.joined {
            let each = amps / pads.len().max(1) as f64;
            return pads.into_iter().map(|k| (k, each)).collect();
        }
        let hub = g.node(UNLIMITED, None);
        pads.into_iter().for_each(|k| g.join(hub, k));
        vec![(hub, amps)]
    };
    let whole = demand.total_a();
    let mut from: Vec<(usize, f64)> = vec![];
    for e in &demand.sources {
        let hub = End {
            joined: true,
            ..e.clone()
        };
        from.extend(places(&mut g, &hub, e.amps.unwrap_or(whole)));
    }
    let mut fixed: Vec<(usize, f64)> = vec![];
    for (e, amps) in &demand.fixed {
        fixed.extend(places(&mut g, e, *amps));
    }
    let mut unknown: Vec<Vec<(usize, f64)>> = vec![];
    for (e, most) in &demand.unknown {
        // A connector that may be a supply too has its place already.
        let twin = demand.sources.iter().position(|s| s == e);
        unknown.push(match twin {
            Some(k) => vec![(from[k].0, *most)],
            None => places(&mut g, e, *most),
        });
    }
    let capacity = g.capacity.clone();
    let mut found = Found::new();
    let all: Vec<(usize, f64)> = fixed
        .iter()
        .chain(unknown.iter().flatten())
        .copied()
        .collect();
    for (hub, limit) in &from {
        narrow(&mut g, *hub, &all, *limit, &mut found);
    }
    let certain = weak_of(&g, net, &found);
    let jointly: BTreeSet<(ItemKind, &Id)> =
        certain.iter().map(|w| (w.kind, &w.object_id)).collect();

    let mut unsettled: Vec<Weak> = vec![];
    let mut away = 0;
    for (key, cap) in &small {
        let Some(s) = solved.segments.get(key) else {
            // A piece without a resistor joins nothing: a dangling end, or copper apart.
            away += 1;
            continue;
        };
        let place = Some(s.place);
        if s.least_a > cap * (1.0 + 1e-6) {
            let mut w = suspect(key, *cap, s.least_a, place);
            w.crowded = !jointly.contains(&(key.0, &key.1));
            out.weak.push(w);
        } else if s.most_a > cap * (1.0 + 1e-6) {
            unsettled.push(suspect(key, *cap, s.most_a, place));
        }
    }
    // A neck of a pour that one split passes and another does not.
    if narrows && unknown.len() > 1 {
        let mut worst: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
        for (hub, limit) in &from {
            for load in unknown.iter().filter(|l| l.iter().all(|x| x.0 != *hub)) {
                let most: f64 = load.iter().map(|x| x.1).sum();
                if most <= 0.0 {
                    continue;
                }
                g.capacity.clone_from(&capacity);
                let mut one = fixed.clone();
                one.extend(load);
                let mut here = Found::new();
                narrow(&mut g, *hub, &one, *limit, &mut here);
                for (k, (has, needs)) in here {
                    let e = worst.entry(k).or_insert((has, 0.0));
                    e.1 = e.1.max(needs);
                }
            }
        }
        worst.retain(|k, _| g.necks.contains_key(k) && !found.contains_key(k));
        unsettled.extend(weak_of(&g, net, &worst));
    }
    let necks = certain.into_iter().filter(|w| w.kind == ItemKind::Zone);
    out.weak.extend(necks);
    if !unsettled.is_empty() {
        let why = match demand.unknown.len() {
            0 | 1 => "it may enter the net at several places".to_string(),
            n => format!("nobody declared how its {n} loads share it"),
        };
        out.unsettled.push(Unsettled {
            net: net.into(),
            weak: unsettled,
            why,
            loads: named(demand.open_ends()),
        });
    }
    let even = demand.even();
    if !even.is_empty() {
        out.assumed.insert(net.into(), even);
    }
    let mut unknown = vec![];
    if !solved.apart.is_empty() {
        let some: Vec<&str> = solved.apart.iter().take(8).map(String::as_str).collect();
        unknown.push(format!(
            "{} pad(s) are not joined to its supply yet ({})",
            solved.apart.len(),
            some.join(", ")
        ));
    }
    if away > 0 {
        unknown.push(format!(
            "{away} track(s) or via(s) join no supply to a load, so what they carry is not known"
        ));
    }
    if !unknown.is_empty() {
        out.unsolved.insert(net.into(), unknown.join("; "));
    }
}

/// What the design itself says about the current of a net.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub amps: f64,
    pub source: String,
    /// Below this share of `amps` a declared current contradicts the evidence.
    pub floor: f64,
    /// The figure is what the design has to carry, not what a part could.
    pub required: bool,
}

/// Rating of the part `id` (symbol or footprint) under one of `names`, in amperes.
fn rated(p: &Project, id: &str, names: &[&str]) -> Option<f64> {
    let part = p.schematic.symbols.get(id).map(|s| &s.component_id);
    let part = part.or_else(|| p.pcb.footprints.get(id).map(|f| &f.component_id))?;
    let mut all = p.library.get(part)?.ratings.iter();
    let good = |v: f64| v.is_finite() && v > 0.0;
    all.find(|r| r.unit == "A" && names.contains(&r.name.as_str()) && good(r.value))
        .map(|r| r.value)
}

/// What the requirements and the parts of each net say about its current, the strongest first. A
/// rating says what a part could carry, so only a declared current far below it is suspicious.
pub fn evidence(p: &Project, path: &PowerPath) -> BTreeMap<String, Vec<Evidence>> {
    /// A connector or transistor rated for at least this much (A) is there to carry power.
    const POWER_PART_A: f64 = 10.0;
    /// A shunt that drops less than this (V) measures nothing.
    const SHUNT_MIN_V: f64 = 0.0005;
    let mut out: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
    let mut add = |net: &str, amps: f64, source: String, floor: f64, required: bool| {
        if !is_ground(net) && amps.is_finite() && amps > 0.0 {
            let list = out.entry(net.to_string()).or_default();
            if list.iter().all(|e| e.source != source) {
                list.push(Evidence {
                    amps,
                    source,
                    floor,
                    required,
                });
            }
        }
    };
    let mut said = stated(p, path);
    said.sort_by_key(|s| s.basis);
    for s in said {
        let floor = match s.basis {
            Basis::Connector => 0.3,
            Basis::Fuse => 0.2,
            _ => 0.95,
        };
        let required = s.basis == Basis::Requirement;
        add(&s.net, s.amps, s.source, floor, required);
    }
    for t in &path.terminals {
        let Some(each) = rated(p, &t.part, &["current", "current_max"]) else {
            continue;
        };
        for end in t
            .ends
            .iter()
            .filter(|e| t.ends.len() <= 3 || e.pads.len() > 1)
        {
            let amps = each * end.pads.len().max(1) as f64;
            if amps >= POWER_PART_A {
                let source = format!("connector {} rated {amps} A", t.refdes);
                add(&end.net, amps, source, 0.02, false);
            }
        }
    }
    for e in &path.elements {
        let ohm = p.schematic.symbols.get(&e.part);
        let ohm = ohm.and_then(|s| power_path::ohms(&s.value));
        for end in e.ends() {
            match (e.kind, e.rating_a, ohm) {
                (Kind::Transistor, Some(amps), _) if amps >= POWER_PART_A => {
                    let source = format!("transistor {} rated {amps} A", e.refdes);
                    add(&end.net, amps, source, 0.01, false);
                }
                (Kind::Shunt, _, Some(ohm)) => {
                    // 50 mV across a shunt is the usual full scale.
                    let source = format!("shunt {} of {} mΩ", e.refdes, ohm * 1e3);
                    add(&end.net, 0.05 / ohm, source, SHUNT_MIN_V / 0.05, false);
                }
                _ => {}
            }
        }
    }
    for c in &path.converters {
        let Some(amps) = c.output_max_a else { continue };
        let mut nets: BTreeSet<&str> = c.outputs.iter().map(|e| e.net.as_str()).collect();
        if let Some(switch) = &c.switch {
            nets.insert(&switch.net);
            let coils = path.elements.iter().filter(|e| e.kind == Kind::Inductor);
            nets.extend(coils.filter_map(|e| Some(e.across(&switch.net)?.net.as_str())));
        }
        // What the converter draws says little: only its own side counts.
        nets.retain(|n| c.inputs.iter().all(|i| i.net != *n));
        for net in nets {
            let source = format!("output rating of {} ({amps} A)", c.refdes);
            add(net, amps, source, 0.02, false);
        }
    }
    out
}

/// A declared current far below what the design says.
#[derive(Debug, Clone, PartialEq)]
pub struct Doubt {
    pub net: String,
    pub declared_a: f64,
    pub evidence: Evidence,
}

/// Declared currents that the requirements or the parts of the net contradict, one for each net:
/// the strongest reason.
pub fn doubts(p: &Project, path: &PowerPath) -> Vec<Doubt> {
    let evidence = evidence(p, path);
    let low = |(net, amps): (&String, &f64)| {
        let mut all = evidence.get(net)?.iter();
        let e = all.find(|e| *amps < e.floor * e.amps)?;
        Some(Doubt {
            net: net.clone(),
            declared_a: *amps,
            evidence: e.clone(),
        })
    };
    p.constraints
        .net_currents_a
        .iter()
        .filter_map(low)
        .collect()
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

    /// Regression: 5 A through one 0.3 mm via gave no finding, because the plating was not declared.
    #[test]
    fn one_via_does_not_carry_five_amps() {
        let mut p = feed();
        p.constraints.net_currents_a.insert("VIN".into(), 5.0);
        let (a, b) = (pad(&p, "fp_J1", "1"), pad(&p, "fp_J2", "1"));
        let mid = Point::new((a.x + b.x) / 2, a.y);
        // One half on each side, so that only vias join them.
        track(&mut p, "t1", CopperLayer::Top, 6.0, a, mid);
        track(&mut p, "t2", CopperLayer::Bottom, 6.0, mid, b);
        let via = |p: &mut Project, k: i64, x: i64| {
            let v = Via {
                id: format!("v{k}"),
                position: Point::new(mid.x + x, mid.y),
                drill: mm(0.3),
                diameter: mm(0.6),
                net: "VIN".into(),
                from: CopperLayer::Top,
                to: CopperLayer::Bottom,
            };
            p.pcb.vias.insert(v.id.clone(), v);
        };
        via(&mut p, 0, 0);
        assert_eq!(check(&p).first().map(|w| w.0.as_str()), Some("v0"));
        // Eight side by side share it.
        for k in 1..8i64 {
            // Within the 3 mm round ends of both tracks.
            let y = (k - 4) * mm(0.65);
            let v0 = p.pcb.vias["v0"].clone();
            let at = Point::new(mid.x + if y == 0 { mm(0.7) } else { 0 }, mid.y + y);
            let id = format!("v{k}");
            p.pcb.vias.insert(
                id.clone(),
                Via {
                    id,
                    position: at,
                    ..v0
                },
            );
        }
        assert_eq!(check(&p), vec![]);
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
        // The narrow one takes a fifth, the wide one the rest: only that is too much for it.
        p.pcb.tracks.get_mut("bottom").unwrap().width = mm(0.2);
        let weak = check(&p);
        assert_eq!(weak.len(), 1, "{weak:?}");
        assert_eq!(weak[0].0, "top");
        assert!((weak[0].1 - 2.4).abs() < 0.01, "{weak:?}");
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
