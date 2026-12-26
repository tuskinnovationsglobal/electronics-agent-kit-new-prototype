//! `ReplicateLayout`: the placement and routing of one channel, laid again for another one
//! (`eak_engineering::channels` says which part and net is which).
//!
//! The copy is a rigid motion of the board: quarter turns, a shift, and with `mirror` a turn over
//! to the other side, where tracks change to the layer as far from the other face. Parts have no
//! mirror image on their own side, so there is no mirroring without changing the side.
//!
//! It writes all of it or nothing, moves only the target parts and deletes nothing.

use crate::command::{CommandError, RouteHold};
use eak_core::geom::point_in_polygon;
use eak_core::*;
use eak_engineering::channels::{self, ChannelMatch, Loose, OpenChoice};
use eak_engineering::copper::{self, CopperItem, Core, ItemKind, Shape};
use eak_engineering::courtyards::{meeting, Standing};
use eak_engineering::placement_intel;
use eak_validation::fast::{self, State};
use eak_validation::{Finding, Severity};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How far beyond its courtyards the copper of a channel is looked for, on nets that go on to
/// other parts.
const REACH: Nm = 2_000_000;
/// Entries quoted in each list of the report; the totals are always given.
const SHOWN: usize = 20;
/// Reasons quoted in a refusal.
const QUOTED: usize = 6;

/// The parts of a channel: exactly one of the three.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelParts {
    /// Designators or footprint ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<String>>,
    /// Every part drawn on this sheet, by name or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// A floorplan zone, by name or id: the parts of its sheets, or without sheets the parts that
    /// stand in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
}

/// Where one part of the target channel goes; the others follow it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelAnchor {
    /// Designator or footprint id of a target part.
    pub part: String,
    /// Omit to leave it where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    Placement,
    Tracks,
    Vias,
    Zones,
    Silk,
}

/// What `ReplicateLayout` is asked to do.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Replicate {
    pub from: ChannelParts,
    pub to: ChannelParts,
    /// Source part to target part. Empty: found from the circuit, or refused.
    #[serde(default)]
    pub mapping: BTreeMap<String, String>,
    /// Shift after the turn about the middle of the source parts. Either this or `anchor`.
    #[serde(default)]
    pub offset: Option<Point>,
    #[serde(default)]
    pub anchor: Option<ChannelAnchor>,
    #[serde(default)]
    pub rotation: Option<Rotation>,
    /// Turn the channel over to the other side of the board.
    #[serde(default)]
    pub mirror: bool,
    /// Omitted: placement, tracks and vias.
    #[serde(default)]
    pub include: Option<Vec<LayoutKind>>,
    #[serde(default)]
    pub dry_run: bool,
    /// Set by the routing gate, never by a caller (ADR-0122).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<RouteHold>,
}

impl Replicate {
    fn copies(&self, what: LayoutKind) -> bool {
        match &self.include {
            Some(list) => list.contains(&what),
            None => matches!(
                what,
                LayoutKind::Placement | LayoutKind::Tracks | LayoutKind::Vias
            ),
        }
    }

    fn lays_copper(&self) -> bool {
        self.copies(LayoutKind::Tracks) || self.copies(LayoutKind::Vias)
    }
}

/// A target part at its new place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplicatedPart {
    pub source: String,
    pub target: String,
    pub position: Point,
    pub rotation: Rotation,
    pub side: Side,
    pub moves: bool,
}

/// What became of the copper of one source net.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplicatedNet {
    pub source: String,
    pub target: String,
    /// Both channels are on this net, as on a ground or a rail.
    pub shared: bool,
    pub tracks: usize,
    pub vias: usize,
    pub zones: usize,
    /// Tracks and vias of the net in the source area that were not copied.
    pub left_out: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// Something that stands where the channel should go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collision {
    /// `part`, `copper`, `old_copper`, `keepout`, `held_area` or `off_board`.
    pub kind: String,
    pub message: String,
    pub objects: Vec<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Point>,
}

/// What the fast DRC tier (ADR-0123) says about the board with the copy against the board now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplicationDrc {
    pub new: Vec<Finding>,
    pub new_total: usize,
    pub fixed_total: usize,
    pub unrouted_before: usize,
    pub unrouted_after: usize,
    pub rules_run: Vec<String>,
    pub not_run: String,
}

/// The answer of `ReplicateLayout` and `plan_replication`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Replication {
    pub dry_run: bool,
    /// Nothing is in the way of writing it.
    pub ready: bool,
    pub problems: Vec<String>,
    /// Source designator to target designator.
    pub mapping: BTreeMap<String, String>,
    pub nets: Vec<ReplicatedNet>,
    /// Choices the circuit leaves open; `mapping` shows one of them.
    pub open: Vec<OpenChoice>,
    pub unmatched_source: Vec<Loose>,
    pub unmatched_target: Vec<Loose>,
    pub unmatched_source_nets: Vec<String>,
    pub unmatched_target_nets: Vec<String>,
    pub parts: Vec<ReplicatedPart>,
    /// Box around the target parts at their new place; `None` while no place was asked for.
    pub area: Option<Rect>,
    /// `None`: not looked at.
    pub area_free: Option<bool>,
    pub collisions: Vec<Collision>,
    pub collisions_total: usize,
    pub texts: usize,
    pub drc: Option<ReplicationDrc>,
    pub notes: Vec<String>,
}

pub(crate) struct Outcome {
    pub(crate) next: Project,
    pub(crate) created: Vec<Id>,
    pub(crate) report: Replication,
}

fn invalid<T>(why: String) -> Result<T, CommandError> {
    Err(CommandError::Invalid(why))
}

/// The footprint a designator or id names.
fn part_named(p: &Project, name: &str) -> Result<Id, CommandError> {
    if p.pcb.footprints.contains_key(name) {
        return Ok(name.to_string());
    }
    let mut all = p.pcb.footprints.values().filter(|f| f.refdes == name);
    match (all.next(), all.next()) {
        (Some(f), None) => Ok(f.id.clone()),
        (Some(_), Some(_)) => invalid(format!(
            "several footprints are called {name}: use the footprint id"
        )),
        _ => Err(CommandError::NotFound(format!("footprint {name}"))),
    }
}

fn members(p: &Project, set: &ChannelParts, side: &str) -> Result<Vec<Id>, CommandError> {
    let on_sheets = |sheets: &[&Id]| -> Vec<Id> {
        let all = p.pcb.footprints.values();
        all.filter(|f| p.sheet_of(f).is_some_and(|s| sheets.contains(&&s.id)))
            .map(|f| f.id.clone())
            .collect()
    };
    let ids: Vec<Id> = match (&set.parts, &set.sheet, &set.zone) {
        (Some(parts), None, None) => {
            let ids: Result<BTreeSet<Id>, _> = parts.iter().map(|n| part_named(p, n)).collect();
            ids?.into_iter().collect()
        }
        (None, Some(sheet), None) => {
            let mut sheets = p.schematic.sheets.values();
            let Some(s) = sheets.find(|s| s.id == *sheet || s.name == *sheet) else {
                return Err(CommandError::NotFound(format!("sheet {sheet}")));
            };
            on_sheets(&[&s.id])
        }
        (None, None, Some(zone)) => {
            let mut zones = p.pcb.floor_zones.values();
            let Some(z) = zones.find(|z| z.id == *zone || z.name == *zone) else {
                return Err(CommandError::NotFound(format!("floorplan zone {zone}")));
            };
            match z.sheets.is_empty() {
                false => on_sheets(&z.sheets.iter().collect::<Vec<_>>()),
                true => {
                    let all = p.pcb.footprints.values();
                    all.filter(|f| point_in_polygon(f.position, &z.outline))
                        .map(|f| f.id.clone())
                        .collect()
                }
            }
        }
        _ => {
            let form = r#"{"parts":["U1","R1"]}"#;
            return invalid(format!(
                "{side} needs exactly one of parts, sheet and zone, e.g. {form}"
            ));
        }
    };
    match ids.is_empty() {
        true => invalid(format!("{side} names no part on the board")),
        false => Ok(ids),
    }
}

/// The motion that carries the source channel to the target.
#[derive(Clone, Copy)]
struct Motion {
    middle: Point,
    shift: Point,
    turn: Rotation,
    mirror: bool,
}

impl Motion {
    fn point(&self, q: Point) -> Point {
        let mut d = q.minus(self.middle);
        if self.mirror {
            d.x = -d.x;
        }
        self.middle.plus(self.turn.apply(d)).plus(self.shift)
    }

    fn rotation(&self, r: Rotation) -> Rotation {
        let own = i64::from(r.degrees());
        let own = if self.mirror { -own } else { own };
        Rotation::from_degrees(own + i64::from(self.turn.degrees())).unwrap_or_default()
    }

    fn side(&self, s: Side) -> Side {
        if self.mirror {
            s.other()
        } else {
            s
        }
    }

    /// The layer as far from the other face; the same one without `mirror`.
    fn layer(&self, stack: &Stackup, l: CopperLayer) -> CopperLayer {
        let there = stack.index_of(l).filter(|_| self.mirror);
        there.map_or(l, |i| stack.layers[stack.layers.len() - 1 - i].layer)
    }
}

fn box_of(p: &Project, ids: &[&Id]) -> Option<Rect> {
    ids.iter()
        .filter_map(|id| p.pcb.footprints.get(*id))
        .map(|f| p.footprint_box(f))
        .reduce(|a, b| a.union(&b))
}

/// The channels paired and the target parts at their new place.
struct Prepared {
    pairs: Vec<(Id, Id)>,
    nets: BTreeMap<String, String>,
    /// `None`: no place was asked for, or the pairing is not complete.
    motion: Option<Motion>,
    /// Target parts whose place, turn or side changes.
    moved: BTreeSet<Id>,
    next: Project,
    report: Replication,
}

/// The pairing the caller gives, held against the parts and the circuit.
fn given(
    p: &Project,
    ask: &Replicate,
    from: &[Id],
    to: &[Id],
) -> Result<ChannelMatch, CommandError> {
    let mut parts = vec![];
    for (a, b) in &ask.mapping {
        let (a, b) = (part_named(p, a)?, part_named(p, b)?);
        for (id, set, side) in [(&a, from, "from"), (&b, to, "to")] {
            if !set.contains(id) {
                let name = &p.pcb.footprints[id].refdes;
                return invalid(format!("mapping names {name}, which is not in `{side}`"));
            }
        }
        parts.push((a, b));
    }
    let sources: BTreeSet<&Id> = parts.iter().map(|x| &x.0).collect();
    let targets: BTreeSet<&Id> = parts.iter().map(|x| &x.1).collect();
    if sources.len() != parts.len() || targets.len() != parts.len() {
        return invalid("mapping names a part twice".into());
    }
    for (a, b) in &parts {
        let (a, b) = (&p.pcb.footprints[a], &p.pcb.footprints[b]);
        let pads =
            |f: &FootprintInstance| p.library.get(&f.component_id).map(|d| &d.footprint.pads);
        if a.component_id != b.component_id && (pads(a).is_none() || pads(a) != pads(b)) {
            return invalid(format!(
                "mapping pairs {} ({}) with {} ({}), which has another land pattern",
                a.refdes, a.component_id, b.refdes, b.component_id
            ));
        }
    }
    let nets = channels::nets_of(p, &parts).map_err(|wrong| {
        let more = wrong.len().saturating_sub(QUOTED);
        let more = if more > 0 {
            format!("; and {more} more")
        } else {
            String::new()
        };
        CommandError::Invalid(format!(
            "mapping does not fit the circuit: {}{more}",
            wrong[..wrong.len().min(QUOTED)].join("; ")
        ))
    })?;
    Ok(ChannelMatch {
        parts,
        nets,
        ..Default::default()
    })
}

/// The part names of a list, the first few of them.
fn some(names: impl Iterator<Item = String>) -> String {
    let all: Vec<String> = names.collect();
    let more = all.len().saturating_sub(QUOTED);
    let first = all[..all.len().min(QUOTED)].join("; ");
    match more {
        0 => first,
        n => format!("{first}; and {n} more"),
    }
}

fn net_names(p: &Project, ids: &[Id]) -> BTreeSet<String> {
    ids.iter()
        .filter_map(|id| p.pcb.footprints.get(id))
        .flat_map(|f| f.pad_nets.values())
        .filter(|n| !n.is_empty())
        .cloned()
        .collect()
}

/// `plan`: a place may be missing.
fn prepare(p: &Project, ask: &Replicate, plan: bool) -> Result<Prepared, CommandError> {
    let (from, to) = (members(p, &ask.from, "from")?, members(p, &ask.to, "to")?);
    if let Some(id) = from.iter().find(|id| to.contains(id)) {
        let name = &p.pcb.footprints[id].refdes;
        return invalid(format!("{name} is in both channels"));
    }
    if ask.include.as_ref().is_some_and(Vec::is_empty) {
        return invalid("include is empty: name placement, tracks, vias, zones or silk".into());
    }
    match (&ask.offset, &ask.anchor) {
        (Some(_), Some(_)) => return invalid("give offset or anchor, not both".into()),
        (None, None) if !plan => {
            return invalid("say where the channel goes: `offset` {\"x\":0,\"y\":-20000000} in nm, or `anchor` {\"part\":\"U2\"} to arrange it around a target part where that stands".into())
        }
        _ => {}
    }
    let derived = ask.mapping.is_empty();
    let m = match derived {
        true => channels::derive(p, &from, &to),
        false => given(p, ask, &from, &to)?,
    };
    let refdes = |id: &Id| p.pcb.footprints[id].refdes.clone();
    let mut r = Replication {
        dry_run: plan || ask.dry_run,
        mapping: m
            .parts
            .iter()
            .map(|(a, b)| (refdes(a), refdes(b)))
            .collect(),
        ..Default::default()
    };
    let row = |(n, m): (&String, &String)| ReplicatedNet {
        source: n.clone(),
        target: m.clone(),
        shared: n == m,
        tracks: 0,
        vias: 0,
        zones: 0,
        left_out: 0,
        why: None,
    };
    r.nets = m.nets.iter().map(row).collect();
    if derived {
        let paired: BTreeSet<&String> = m.nets.values().collect();
        let mut left = net_names(p, &from);
        left.retain(|n| !m.nets.contains_key(n));
        r.unmatched_source_nets = left.into_iter().collect();
        let mut left = net_names(p, &to);
        left.retain(|n| !paired.contains(n));
        r.unmatched_target_nets = left.into_iter().collect();
    } else {
        for (set, side) in [(&from, "from"), (&to, "to")] {
            let used = |id: &&Id| m.parts.iter().any(|(a, b)| a == *id || b == *id);
            let rest: Vec<String> = set.iter().filter(|id| !used(id)).map(&refdes).collect();
            if !rest.is_empty() {
                r.notes.push(format!(
                    "not in the mapping and left alone, in `{side}`: {}",
                    some(rest.into_iter())
                ));
            }
        }
    }
    let complete = m.is_complete();
    if !complete {
        let all = m.loose_source.iter().map(|l| (l, "source"));
        let all = all.chain(m.loose_target.iter().map(|l| (l, "target")));
        r.problems.push(format!(
            "the channels are not the same circuit: {}. Correct the schematic, take these parts out of `from` and `to`, or give `mapping` with the parts that do correspond",
            some(all.map(|(l, side)| format!("{} ({side}): {}", l.refdes, l.why)))
        ));
    }
    if !m.open.is_empty() {
        let open = m.open.iter();
        r.problems.push(format!(
            "the circuit does not say which part is which among {}; give `mapping`",
            some(open.map(|o| format!("{} and {}", o.source.join(", "), o.target.join(", "))))
        ));
    }
    let symbol = |id: &Id| p.schematic.symbols.get(&p.pcb.footprints[id].symbol_id);
    let other_value = |(a, b): &&(Id, Id)| match (symbol(a), symbol(b)) {
        (Some(x), Some(y)) => x.value != y.value,
        _ => false,
    };
    let values: Vec<String> = m
        .parts
        .iter()
        .filter(other_value)
        .map(|(a, b)| format!("{} and {}", refdes(a), refdes(b)))
        .collect();
    if !values.is_empty() {
        r.notes.push(format!(
            "these pairs have different values: {}",
            some(values.into_iter())
        ));
    }
    (r.open, r.unmatched_source, r.unmatched_target) = (m.open, m.loose_source, m.loose_target);

    let mut done = Prepared {
        pairs: m.parts,
        nets: m.nets,
        motion: None,
        moved: BTreeSet::new(),
        next: p.clone(),
        report: r,
    };
    if !complete || (ask.offset.is_none() && ask.anchor.is_none()) {
        return Ok(done);
    }
    let sources: Vec<&Id> = done.pairs.iter().map(|x| &x.0).collect();
    let unplaced = p.unplaced();
    let waiting: Vec<String> = sources
        .iter()
        .filter(|id| unplaced.contains(**id))
        .map(|id| refdes(id))
        .collect();
    if !waiting.is_empty() {
        done.report.problems.push(format!(
            "the source channel is not placed yet: {}",
            some(waiting.into_iter())
        ));
        return Ok(done);
    }
    let Some(around) = box_of(p, &sources) else {
        return Ok(done);
    };
    let mut motion = Motion {
        middle: around.center(),
        shift: ask.offset.unwrap_or_default(),
        turn: ask.rotation.unwrap_or_default(),
        mirror: ask.mirror,
    };
    if let Some(anchor) = &ask.anchor {
        let id = part_named(p, &anchor.part)?;
        let Some((source, _)) = done.pairs.iter().find(|x| x.1 == id) else {
            return invalid(format!(
                "anchor names {}, which is not a target part",
                anchor.part
            ));
        };
        let goal = anchor
            .position
            .unwrap_or_else(|| p.pcb.footprints[&id].position);
        motion.shift = goal.minus(motion.point(p.pcb.footprints[source].position));
    }
    let mut locked = vec![];
    for (a, b) in &done.pairs {
        let (from, to) = (&p.pcb.footprints[a], &p.pcb.footprints[b]);
        let seat = (
            motion.point(from.position),
            motion.rotation(from.rotation),
            motion.side(from.side),
        );
        let moves = seat != (to.position, to.rotation, to.side);
        if moves {
            done.moved.insert(b.clone());
        }
        if moves && to.locked {
            locked.push(to.refdes.clone());
        }
        done.report.parts.push(ReplicatedPart {
            source: from.refdes.clone(),
            target: to.refdes.clone(),
            position: seat.0,
            rotation: seat.1,
            side: seat.2,
            moves,
        });
        if let Some(f) = done.next.pcb.footprints.get_mut(b) {
            (f.position, f.rotation, f.side) = seat;
        }
    }
    done.motion = Some(motion);
    let targets: Vec<&Id> = done.pairs.iter().map(|x| &x.1).collect();
    done.report.area = box_of(&done.next, &targets);
    if !ask.copies(LayoutKind::Placement) {
        if !done.moved.is_empty() {
            done.report.problems.push(format!(
                "{} target part(s) do not stand where the copy needs them: add placement to include, or move them first",
                done.moved.len()
            ));
        }
    } else if !locked.is_empty() {
        done.report.problems.push(format!(
            "locked parts would have to move: {}",
            some(locked.into_iter())
        ));
    }
    Ok(done)
}

fn court<'a>(p: &Project, f: &'a FootprintInstance) -> Option<Standing<'a>> {
    let def = p.library.get(&f.component_id)?;
    Some(Standing::court(f, &def.footprint))
}

/// Target parts on top of other parts, or without a place on the board (ADR-0132).
fn part_collisions(p: &Project, d: &Prepared) -> Vec<Collision> {
    let targets: BTreeSet<&Id> = d.pairs.iter().map(|x| &x.1).collect();
    let next = &d.next;
    let mut out = vec![];
    let (mine, others): (Vec<_>, Vec<_>) = next
        .pcb
        .footprints
        .values()
        .partition(|f| targets.contains(&f.id));
    let others: Vec<Standing> = others.into_iter().filter_map(|f| court(next, f)).collect();
    for a in mine.iter().filter_map(|f| court(next, f)) {
        for b in &others {
            let Some(m) = meeting(&a, b).filter(|m| m.is_error()) else {
                continue;
            };
            out.push(Collision {
                kind: "part".into(),
                message: m.describe(next, "courtyards"),
                objects: vec![m.a.clone(), m.b.clone()],
                location: Some(m.region.center()),
            });
        }
    }
    let outline = p.pcb.board.outline_path();
    if outline.len() >= 3 {
        let unplaced = next.unplaced();
        for f in mine {
            let pads = next.library.get(&f.component_id);
            let pads = pads.into_iter().flat_map(|def| &def.footprint.pads);
            let mut at = pads.map(|pad| next.pad_position(f, pad));
            let off = at.find(|q| !point_in_polygon(*q, &outline));
            let off = off.or_else(|| unplaced.contains(&f.id).then_some(f.position));
            if let Some(q) = off {
                out.push(Collision {
                    kind: "off_board".into(),
                    message: format!("{} would not be on the board", f.refdes),
                    objects: vec![f.id.clone()],
                    location: Some(q),
                });
            }
        }
    }
    out
}

/// The board with the target parts in place and the nets that get copper there, for the routing
/// gate (ADR-0122). `None`: the command lays no copper, or refuses for a reason of its own.
pub fn for_the_gate(p: &Project, ask: &Replicate) -> Option<(Project, Vec<String>)> {
    if !ask.lays_copper() {
        return None;
    }
    let d = prepare(p, ask, false).ok()?;
    let fits = d.motion.is_some() && d.report.problems.is_empty();
    if !fits || !part_collisions(p, &d).is_empty() {
        return None;
    }
    let tracks = p.pcb.tracks.values().map(|t| &t.net);
    let vias = p.pcb.vias.values().map(|v| &v.net);
    let wired: BTreeSet<&String> = tracks.chain(vias).collect();
    let copied = d.nets.into_iter().filter(|(n, _)| wired.contains(n));
    let nets: BTreeSet<String> = copied.map(|(_, m)| m).collect();
    if nets.is_empty() {
        return None;
    }
    Some((d.next, nets.into_iter().collect()))
}

/// The tracks and vias of one net that belong to the channel.
#[derive(Default)]
struct Chosen {
    ids: BTreeSet<Id>,
    left_out: usize,
}

/// One track or via while the copper of a net is sorted out.
struct Bit<'a> {
    id: &'a Id,
    items: Vec<&'a CopperItem>,
    /// Ends of a track, or the via's place, each on its layer. A track needs a hold at every end,
    /// a via needs two.
    ends: Vec<Shape>,
    via: bool,
}

/// The copper of `net` between the source parts. A net that ends in the channel is taken whole. Of
/// one that goes on (a ground, a rail, an output) only what leads from a source pad to another, or
/// to a via or an end in a pour of the net, within [`REACH`] of the parts; the way out is left.
fn choose(
    p: &Project,
    net: &str,
    sources: &BTreeSet<&Id>,
    items: &BTreeMap<&str, Vec<&CopperItem>>,
    area: &Rect,
) -> Chosen {
    let mine = items.get(net).map_or(&[][..], Vec::as_slice);
    let inside = |i: &&&CopperItem| i.kind != ItemKind::Pad || sources.contains(&i.object_id);
    let ends_here = mine.iter().all(|i| inside(&i));
    let mut bits: BTreeMap<&Id, Bit> = BTreeMap::new();
    for i in mine.iter().copied().filter(|i| i.kind != ItemKind::Pad) {
        let bit = bits.entry(&i.object_id).or_insert_with(|| Bit {
            id: &i.object_id,
            items: vec![],
            ends: match (p.pcb.tracks.get(&i.object_id), p.pcb.vias.get(&i.object_id)) {
                (Some(t), _) => [t.a, t.b].map(|q| dot(q, t.width)).to_vec(),
                (_, Some(v)) => vec![dot(v.position, v.diameter)],
                _ => vec![],
            },
            via: i.kind == ItemKind::Via,
        });
        bit.items.push(i);
    }
    if ends_here {
        return Chosen {
            ids: bits.into_keys().cloned().collect(),
            left_out: 0,
        };
    }
    let area = area.inflate(REACH);
    let touches = |b: &Bit| b.items.iter().any(|i| i.shape.bbox().touches(&area));
    let near = bits.values().filter(|b| touches(b)).count();
    let within = |b: &Bit| {
        let r = |i: &&CopperItem| i.shape.bbox();
        let held = |r: Rect| area.contains(r.min) && area.contains(r.max);
        b.items.iter().map(r).all(held)
    };
    let mut kept: Vec<Bit> = bits.into_values().filter(within).collect();
    let pads: Vec<&&CopperItem> = mine.iter().filter(|i| i.kind == ItemKind::Pad).collect();
    let pads: Vec<&&CopperItem> = pads
        .into_iter()
        .filter(|i| sources.contains(&i.object_id))
        .collect();
    let zones: Vec<&Zone> = p.pcb.zones.values().filter(|z| z.net == net).collect();
    // Take away what hangs loose until nothing does.
    loop {
        let loose = |b: &Bit| {
            let layers: BTreeSet<CopperLayer> = b.items.iter().map(|i| i.layer).collect();
            let holds = |end: &Shape| {
                let on = |i: &CopperItem| {
                    layers.contains(&i.layer) && copper::distance(end, &i.shape) <= 0.0
                };
                let pads = pads
                    .iter()
                    .filter(|i| on(i))
                    .map(|i| (&i.object_id, &i.sub));
                let pads: BTreeSet<_> = pads.collect();
                let others = kept.iter().filter(|o| o.id != b.id);
                let others = others.filter(|o| o.items.iter().any(|i| on(i))).count();
                let q = middle(end);
                let poured =
                    |z: &&&Zone| layers.contains(&z.layer) && point_in_polygon(q, &z.outline);
                pads.len() + others + zones.iter().filter(poured).count()
            };
            let needed = if b.via { 2 } else { 1 };
            b.ends.iter().any(|e| holds(e) < needed)
        };
        let gone: BTreeSet<&Id> = kept.iter().filter(|b| loose(b)).map(|b| b.id).collect();
        if gone.is_empty() {
            break;
        }
        kept.retain(|b| !gone.contains(b.id));
    }
    let ids: BTreeSet<Id> = kept.iter().map(|b| b.id.clone()).collect();
    Chosen {
        left_out: near - ids.len(),
        ids,
    }
}

fn dot(at: Point, width: Nm) -> Shape {
    Shape {
        core: Core::Segment(at, at),
        radius: width as f64 / 2.0,
    }
}

fn middle(s: &Shape) -> Point {
    match &s.core {
        Core::Segment(a, _) => *a,
        Core::Polygon(q) => q.first().copied().unwrap_or_default(),
    }
}

fn by_net(items: &[CopperItem]) -> BTreeMap<&str, Vec<&CopperItem>> {
    let mut out: BTreeMap<&str, Vec<&CopperItem>> = BTreeMap::new();
    for i in items.iter().filter(|i| !i.net.is_empty()) {
        out.entry(&i.net).or_default().push(i);
    }
    out
}

fn meets(a: &CopperItem, b: &CopperItem) -> bool {
    a.layer == b.layer
        && a.shape.bbox().touches(&b.shape.bbox())
        && copper::distance(&a.shape, &b.shape) <= 0.0
}

/// Copy the copper, the pours and the texts asked for into `d.next`; returns the new objects and
/// the source tracks and vias they come from.
fn copy(p: &Project, ask: &Replicate, d: &mut Prepared, motion: Motion) -> (Vec<Id>, BTreeSet<Id>) {
    let sources: BTreeSet<&Id> = d.pairs.iter().map(|x| &x.0).collect();
    let all: Vec<&Id> = sources.iter().copied().collect();
    let Some(area) = box_of(p, &all) else {
        return (vec![], BTreeSet::new());
    };
    let stack = &p.pcb.board.stackup;
    let items = copper::items(p);
    let items = by_net(&items);
    let (mut created, mut used) = (vec![], BTreeSet::new());
    let mut planes: BTreeSet<String> = BTreeSet::new();
    let mut spans: BTreeSet<String> = BTreeSet::new();
    let mut unpoured: BTreeMap<String, usize> = BTreeMap::new();
    let mut zones_left = 0;
    let next = &mut d.next;
    // Pours first: a via may end in one of them.
    for row in &mut d.report.nets {
        let on_net = items.get(row.source.as_str()).into_iter().flatten();
        let mut pads = on_net.filter(|i| i.kind == ItemKind::Pad);
        let ends_here = pads.all(|i| sources.contains(&i.object_id));
        let reach = area.inflate(REACH);
        for z in p.pcb.zones.values().filter(|z| z.net == row.source) {
            if !ends_here && !z.outline.iter().all(|q| reach.contains(*q)) {
                continue;
            }
            if !ask.copies(LayoutKind::Zones) {
                zones_left += 1;
                continue;
            }
            let mut outline: Vec<Point> = z.outline.iter().map(|q| motion.point(*q)).collect();
            if motion.mirror {
                outline.reverse();
            }
            let id = new_id("zon");
            let zone = Zone {
                id: id.clone(),
                layer: motion.layer(stack, z.layer),
                net: row.target.clone(),
                outline,
                clearance: z.clearance,
            };
            next.pcb.zones.insert(id.clone(), zone);
            created.push(id);
            row.zones += 1;
        }
    }
    let rows = d.report.nets.iter_mut().filter(|_| ask.lays_copper());
    for row in rows {
        let chosen = choose(p, &row.source, &sources, &items, &area);
        for id in &chosen.ids {
            if let Some(t) = p.pcb.tracks.get(id) {
                if !ask.copies(LayoutKind::Tracks) {
                    continue;
                }
                let layer = motion.layer(stack, t.layer);
                if stack.kind_of(layer) != stack.kind_of(t.layer) {
                    planes.insert(format!("{} to {}", t.layer.name(), layer.name()));
                }
                let new = Track {
                    id: new_id("trk"),
                    layer,
                    a: motion.point(t.a),
                    b: motion.point(t.b),
                    net: row.target.clone(),
                    arc_deg: t.arc_deg.map(|s| if motion.mirror { -s } else { s }),
                    ..t.clone()
                };
                created.push(new.id.clone());
                next.pcb.tracks.insert(new.id.clone(), new);
                row.tracks += 1;
            } else if let Some(v) = p.pcb.vias.get(id) {
                if !ask.copies(LayoutKind::Vias) {
                    continue;
                }
                let (mut from, mut to) = (motion.layer(stack, v.from), motion.layer(stack, v.to));
                if stack.index_of(from) > stack.index_of(to) {
                    (from, to) = (to, from);
                }
                if !p.constraints.via_span_allowed(stack, from, to) {
                    spans.insert(format!("{}-{}", from.name(), to.name()));
                }
                let new = Via {
                    id: new_id("via"),
                    position: motion.point(v.position),
                    net: row.target.clone(),
                    from,
                    to,
                    ..v.clone()
                };
                let pour = |q: &Project, v: &Via, net: &str| {
                    let layers = v.layers(stack);
                    let mut zones = q.pcb.zones.values();
                    zones.any(|z| {
                        z.net == net
                            && layers.contains(&z.layer)
                            && point_in_polygon(v.position, &z.outline)
                    })
                };
                if pour(p, v, &row.source) && !pour(next, &new, &row.target) {
                    *unpoured.entry(row.target.clone()).or_default() += 1;
                }
                created.push(new.id.clone());
                next.pcb.vias.insert(new.id.clone(), new);
                row.vias += 1;
            }
        }
        row.left_out = chosen.left_out;
        row.why = (chosen.left_out > 0).then(|| {
            let net = &row.source;
            match row.shared {
                true => format!("{net} is shared: only the copper between the channel's own pads, vias and pours was copied, the way to the rest of the board was not"),
                false => format!("{net} goes on to parts outside the channel; that way was not copied"),
            }
        });
        used.extend(chosen.ids);
    }
    if ask.copies(LayoutKind::Silk) {
        let names: BTreeMap<&str, &str> = d
            .report
            .mapping
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        for t in p.pcb.texts.values() {
            let Some(side) = t.layer.silk_side() else {
                continue;
            };
            if !area.contains(t.position) {
                continue;
            }
            let text = names.get(t.text.as_str()).copied().unwrap_or(&t.text);
            let new = PcbText {
                id: new_id("txt"),
                layer: match motion.side(side) {
                    Side::Top => DrawLayer::TopSilk,
                    Side::Bottom => DrawLayer::BottomSilk,
                },
                position: motion.point(t.position),
                rotation: motion.rotation(t.rotation),
                text: text.to_string(),
                ..t.clone()
            };
            created.push(new.id.clone());
            next.pcb.texts.insert(new.id.clone(), new);
            d.report.texts += 1;
        }
    }
    let r = &mut d.report;
    if !planes.is_empty() {
        r.problems.push(format!(
            "on the other side these tracks would change between a signal and a plane layer: {}",
            some(planes.into_iter())
        ));
    }
    if !spans.is_empty() {
        r.problems.push(format!(
            "this board does not allow the via spans the other side needs: {} (SetViaSpans declares them)",
            some(spans.into_iter())
        ));
    }
    for (net, n) in unpoured {
        r.notes.push(format!(
            "{n} via(s) of {net} led to a pour at the source and reach none at the new place: pour {net} there or route it"
        ));
    }
    if zones_left > 0 {
        r.notes.push(format!(
            "{zones_left} pour(s) of the source channel were not copied: add zones to include"
        ));
    }
    let mapped = |n: &str| d.nets.contains_key(n);
    let through: BTreeSet<&str> = items
        .iter()
        .filter(|(n, _)| !mapped(n))
        .filter(|(_, i)| {
            let mut lines = i.iter().filter(|i| i.kind == ItemKind::Track);
            lines.any(|i| i.shape.bbox().touches(&area))
        })
        .map(|(n, _)| *n)
        .collect();
    if ask.lays_copper() && !through.is_empty() {
        r.notes.push(format!(
            "tracks of nets the channel is not on pass through the source area and were not copied: {}",
            some(through.into_iter().map(String::from))
        ));
    }
    let regions = p.pcb.regions.values();
    let here = |g: &&Region| Rect::from_points(&g.outline).is_some_and(|b| b.touches(&area));
    let regions: Vec<String> = regions.filter(here).map(Region::label).collect();
    if !regions.is_empty() {
        r.notes.push(format!(
            "regions are never copied; the source area touches {}",
            some(regions.into_iter())
        ));
    }
    (created, used)
}

/// Copper on the nets of the target channel that the copy would lie on or leave behind.
fn old_copper(
    p: &Project,
    ask: &Replicate,
    d: &mut Prepared,
    created: &BTreeSet<Id>,
    used: &BTreeSet<Id>,
) -> Vec<Collision> {
    let targets: BTreeSet<&Id> = d.pairs.iter().map(|x| &x.1).collect();
    let (old, new) = (copper::items(p), copper::items(&d.next));
    let (old, new) = (by_net(&old), by_net(&new));
    let mut out = vec![];
    let mut behind: BTreeMap<String, usize> = BTreeMap::new();
    for row in &d.report.nets {
        let (Some(was), Some(is)) = (old.get(&*row.target), new.get(&*row.target)) else {
            continue;
        };
        let wires = |i: &&&CopperItem| i.kind != ItemKind::Pad && !used.contains(&i.object_id);
        let left = |i: &&CopperItem| {
            was.iter()
                .any(|q| q.kind == ItemKind::Pad && d.moved.contains(&q.object_id) && meets(q, i))
        };
        let under = |i: &&CopperItem| {
            is.iter().any(|q| {
                let mine = created.contains(&q.object_id)
                    || q.kind == ItemKind::Pad && targets.contains(&q.object_id);
                mine && meets(q, i)
            })
        };
        let refuses = ask.lays_copper() && !row.shared;
        let hit: BTreeSet<&Id> = was
            .iter()
            .filter(wires)
            .filter(|i| left(i) || refuses && under(i))
            .map(|i| &i.object_id)
            .collect();
        if hit.is_empty() {
            continue;
        }
        if refuses {
            out.push(Collision {
                kind: "old_copper".into(),
                message: format!(
                    "{} track(s) or via(s) of {} are there already: remove them first with ClearRouting {{\"net\":\"{}\"}}, also as an earlier step of one Batch",
                    hit.len(),
                    row.target,
                    row.target
                ),
                objects: hit.into_iter().cloned().collect(),
                location: None,
            });
        } else {
            *behind.entry(row.target.clone()).or_default() += hit.len();
        }
    }
    for (net, n) in behind {
        d.report.notes.push(format!(
            "{n} track(s) or via(s) of {net} stay where target parts stood; nothing is deleted"
        ));
    }
    out
}

/// Copied copper and target pads in keep-outs and in areas the routing gate holds.
fn keepouts(ask: &Replicate, d: &Prepared, created: &BTreeSet<Id>) -> Vec<Collision> {
    let targets: BTreeSet<&Id> = d.pairs.iter().map(|x| &x.1).collect();
    let next = &d.next;
    let items = copper::items(next);
    let mine: Vec<&CopperItem> = items
        .iter()
        .filter(|i| created.contains(&i.object_id) || targets.contains(&i.object_id))
        .collect();
    let in_ring = |i: &CopperItem, ring: &[Point]| {
        let ring = Shape {
            core: Core::Polygon(ring.to_vec()),
            radius: 0.0,
        };
        copper::distance(&i.shape, &ring) <= 0.0
    };
    let mut out = vec![];
    for g in &placement_intel::regions(next) {
        // The keep-out a part brings along is the same one the source part has.
        let own = placement_intel::keepout_owner(g);
        if own.is_some_and(|id| targets.iter().any(|t| t.as_str() == id)) {
            continue;
        }
        let shut = |i: &&&CopperItem| {
            let what = match i.kind {
                ItemKind::Track => RegionObject::Tracks,
                ItemKind::Via => RegionObject::Vias,
                ItemKind::Pad => RegionObject::Components,
                ItemKind::Zone => RegionObject::Zones,
            };
            g.forbids(what) && g.applies_to(i.layer) && in_ring(i, &g.outline)
        };
        let hit: BTreeSet<&Id> = mine.iter().filter(shut).map(|i| &i.object_id).collect();
        if !hit.is_empty() {
            let mut objects: Vec<Id> = hit.into_iter().cloned().collect();
            objects.push(g.id.clone());
            out.push(Collision {
                kind: "keepout".into(),
                message: format!("{} object(s) would lie in {}", objects.len() - 1, g.label()),
                objects,
                location: g.outline.first().copied(),
            });
        }
    }
    for a in ask.hold.iter().flat_map(|h| &h.areas) {
        let on = |l: &CopperLayer| a.layers.is_empty() || a.layers.contains(l);
        let shut =
            |i: &&&CopperItem| i.kind != ItemKind::Pad && on(&i.layer) && in_ring(i, &a.outline);
        if mine.iter().any(|i| shut(&i)) {
            out.push(Collision {
                kind: "held_area".into(),
                message: format!("copper would enter the area of the open placement finding {}: fix that finding first", a.finding),
                objects: vec![],
                location: a.outline.first().copied(),
            });
        }
    }
    out
}

/// What the fast tier finds new, and of it what is between the copy and something else.
fn judge(p: &Project, d: &Prepared, created: &BTreeSet<Id>) -> (ReplicationDrc, Vec<Collision>) {
    let (before, after) = (State::new(p), State::new(&d.next));
    let mut c = fast::changes(&before, &after, &fast::RULES);
    let mine = |id: &Id| created.contains(id) || d.pairs.iter().any(|x| x.1 == *id);
    // The one finding about parts beside the board names all of them: it is not new for being shorter.
    if after.waiting() <= before.waiting() {
        let waits = |id: &Id| p.pcb.footprints.contains_key(id) && !mine(id);
        c.new
            .retain(|f| f.rule_id != "DRC-005" || !f.objects.iter().all(waits));
    }
    let hits = |f: &&Finding| {
        let mut objects = f.objects.iter();
        let here = match f.rule_id.as_str() {
            // An open connection is no collision.
            "DRC-004" => false,
            // Copper at the edge; the parts themselves are judged by `part_collisions`.
            "DRC-005" => objects.any(|o| created.contains(o) || p.pcb.cutouts.contains_key(o)),
            _ => objects.any(mine) && f.objects.iter().any(|o| !mine(o)),
        };
        here && f.severity == Severity::Error
    };
    let collisions = c
        .new
        .iter()
        .filter(hits)
        .map(|f| Collision {
            kind: "copper".into(),
            message: format!("{}: {}", f.rule_id, f.message),
            objects: f.objects.clone(),
            location: f.location,
        })
        .collect();
    let new_total = c.new.len();
    c.new
        .sort_by_key(|f| std::cmp::Reverse(f.severity == Severity::Error));
    c.new.truncate(SHOWN);
    let drc = ReplicationDrc {
        new: c.new,
        new_total,
        fixed_total: c.fixed.len(),
        unrouted_before: before.unrouted(),
        unrouted_after: after.unrouted(),
        rules_run: c.ran.iter().map(|r| r.to_string()).collect(),
        not_run: "every other DRC rule, DFM and ERC: call run_check once it is written".into(),
    };
    (drc, collisions)
}

/// Work out the copy on a clone. Bad arguments are errors; whatever else is in the way is in the
/// report, with `ready` false.
pub(crate) fn work_out(p: &Project, ask: &Replicate, plan: bool) -> Result<Outcome, CommandError> {
    let mut d = prepare(p, ask, plan)?;
    let Some(motion) = d.motion else {
        if d.report.problems.is_empty() {
            d.report.notes.push(
                "give offset or anchor to see where the parts go and whether that area is free"
                    .into(),
            );
        }
        return Ok(Outcome {
            next: d.next,
            created: vec![],
            report: d.report,
        });
    };
    let mut hits = match ask.copies(LayoutKind::Placement) {
        true => part_collisions(p, &d),
        false => vec![],
    };
    let (created, used) = copy(p, ask, &mut d, motion);
    let new: BTreeSet<Id> = created.iter().cloned().collect();
    hits.extend(old_copper(p, ask, &mut d, &new, &used));
    hits.extend(keepouts(ask, &d, &new));
    let (drc, copper) = judge(p, &d, &new);
    hits.extend(copper);
    let r = &mut d.report;
    r.drc = Some(drc);
    r.collisions_total = hits.len();
    r.area_free = Some(hits.is_empty());
    r.ready = hits.is_empty() && r.problems.is_empty();
    hits.truncate(SHOWN);
    r.collisions = hits;
    Ok(Outcome {
        next: d.next,
        created,
        report: d.report,
    })
}

/// The answer of `plan_replication`: the pairing, and with an offset or anchor the whole result.
pub fn plan(p: &Project, ask: &Replicate) -> Result<Replication, CommandError> {
    Ok(work_out(p, ask, true)?.report)
}

/// Why the copy is not written.
pub(crate) fn refusal(r: &Replication) -> CommandError {
    let mut why = r.problems.clone();
    if r.collisions_total > 0 {
        let first = r.collisions.iter().take(QUOTED);
        let first: Vec<&str> = first.map(|c| c.message.as_str()).collect();
        let more = r.collisions_total - first.len();
        let more = if more > 0 {
            format!("; and {more} more")
        } else {
            String::new()
        };
        why.push(format!(
            "the target area is not free, {} collision(s): {}{more}",
            r.collisions_total,
            first.join("; ")
        ));
    }
    CommandError::Precondition(format!(
        "the layout was not replicated and nothing was written: {}",
        why.join("; ")
    ))
}

/// One line for the warnings of the edit, then the notes.
pub(crate) fn told(r: &Replication) -> Vec<String> {
    let sum = |f: fn(&ReplicatedNet) -> usize| r.nets.iter().map(f).sum::<usize>();
    let mut out = vec![format!(
        "replicated {} part(s), {} track(s), {} via(s), {} pour(s), {} text(s)",
        r.parts.len(),
        sum(|n| n.tracks),
        sum(|n| n.vias),
        sum(|n| n.zones),
        r.texts
    )];
    out.extend(r.notes.iter().cloned());
    out.extend(r.nets.iter().filter_map(|n| n.why.clone()).take(SHOWN));
    out
}
