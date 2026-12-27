//! Whether an edit planned at an older revision still fits (ADR-0125). The changes made since the
//! plan are compared with what the edit names, what it changes and the copper, courtyards and wires
//! it draws. Nothing relevant changed: the edit is accepted although the revision moved on.
//! Something did: it is refused with the objects, so that only that part is planned again.
//!
//! Two kinds of conflict are told apart. A *collision* (copper of two nets, drill holes, keep-outs,
//! the board edge) is a fact about the board, whoever made the other change. The rest (the same
//! object, a connection that is gone, a crossing on the sheet) means that the plan rests on a state
//! somebody else has changed; it no longer counts once the caller has read that state.

use crate::command::Command;
use crate::delta::{self, Change, Object};
use eak_core::geom::{point_in_polygon, point_segment_distance, segments_intersect, to_mm};
use eak_core::{
    BusEntry, CopperLayer, Cutout, FootprintInstance, NetLabel, Nm, NoConnect, Point, Project,
    Rect, Region, RegionObject, SymbolInstance, Track, Via, Wire, Zone,
};
use eak_engineering::board::{holes, Hole};
use eak_engineering::copper::{self, distance, CopperItem, Core, ItemKind, Shape};
use eak_engineering::courtyards::{meeting, Standing};
use eak_engineering::{clearance, insulation, isolation, schematic_draw};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// One object that changed since the plan was made and that the refused call runs into.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    /// `track`, `via`, `footprint`, `symbol`, `net label`, `part`, ...
    pub kind: String,
    pub id: String,
    /// Designator or name, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Point>,
    /// The revision that changed it, and who did.
    pub revision: u64,
    pub actor: String,
    pub command: String,
    /// What of the refused call runs into it.
    pub with: String,
    pub why: String,
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}",
            self.kind,
            self.name.as_ref().unwrap_or(&self.id)
        )?;
        if let Some(net) = self.net.as_ref().filter(|n| Some(*n) != self.name.as_ref()) {
            write!(f, " of net {net}")?;
        }
        if let Some(layer) = &self.layer {
            write!(f, " on {layer}")?;
        }
        if let Some(at) = self.at {
            write!(f, " at ({:.3}, {:.3}) mm", to_mm(at.x), to_mm(at.y))?;
        }
        write!(
            f,
            ", changed at revision {} by {}: {} ({})",
            self.revision, self.actor, self.why, self.with
        )
    }
}

/// The first few conflicts in one line.
pub(crate) fn summary(all: &[Conflict]) -> String {
    let shown: Vec<String> = all.iter().take(3).map(Conflict::to_string).collect();
    let mut text = shown.join("; ");
    if all.len() > shown.len() {
        text += &format!("; and {} more", all.len() - shown.len());
    }
    text
}

/// One committed change, oldest first.
pub(crate) struct Step<'a> {
    pub revision: u64,
    pub actor: &'a str,
    pub command: &'a str,
    /// Made by the caller itself.
    pub own: bool,
    /// An undo: `changes` were taken back.
    pub reversed: bool,
    pub changes: &'a [Change],
}

/// An object as it was at the plan and as it is now.
struct Seen<'a> {
    path: String,
    key: String,
    before: Option<&'a Value>,
    after: Option<&'a Value>,
    revision: u64,
    actor: &'a str,
    command: &'a str,
    own: bool,
}

type Key = (String, String);

/// The net effect of the changes made since a plan: a change that was taken back is none.
pub(crate) struct Since<'a> {
    seen: BTreeMap<Key, Seen<'a>>,
}

const FOOTPRINTS: &str = "pcb.footprints";
const TRACKS: &str = "pcb.tracks";
const VIAS: &str = "pcb.vias";
const ZONES: &str = "pcb.zones";
const REGIONS: &str = "pcb.regions";
const CUTOUTS: &str = "pcb.cutouts";
const BOARD: &str = "pcb.board";
const LIBRARY: &str = "library";
const SHEETS: &str = "schematic.sheets";
const SYMBOLS: &str = "schematic.symbols";
const WIRES: &str = "schematic.wires";
const LABELS: &str = "schematic.labels";
const NO_CONNECTS: &str = "schematic.no_connects";

impl<'a> Since<'a> {
    pub fn new(steps: impl Iterator<Item = Step<'a>>) -> Since<'a> {
        let mut seen: BTreeMap<Key, Seen<'a>> = BTreeMap::new();
        for step in steps {
            for o in delta::objects(step.changes, step.reversed) {
                let key = (o.path.clone(), o.key.clone());
                let entry = seen.entry(key).or_insert_with(|| Seen {
                    path: o.path,
                    key: o.key,
                    before: o.before,
                    after: o.after,
                    revision: step.revision,
                    actor: step.actor,
                    command: step.command,
                    own: true,
                });
                entry.after = o.after;
                // Name the last change that was not the caller's.
                if !step.own || entry.own {
                    entry.revision = step.revision;
                    entry.actor = step.actor;
                    entry.command = step.command;
                }
                entry.own &= step.own;
            }
        }
        seen.retain(|_, s| s.before != s.after);
        Since { seen }
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    fn others(&self) -> impl Iterator<Item = &Seen<'a>> {
        self.seen.values().filter(|s| !s.own)
    }

    /// Objects the call names that somebody else changed or deleted, and nets that are gone.
    pub fn named_by(&self, head: &Project, call: &Value) -> Vec<Conflict> {
        let mut names = Names::default();
        names.read(call, "");
        let mut out = vec![];
        for s in self.others() {
            let id = s.key.to_lowercase();
            let refdes = || {
                let of = |v: Option<&Value>| Some(v?.get("refdes")?.as_str()?.to_lowercase());
                [of(s.before), of(s.after)].into_iter().flatten()
            };
            let hit = match s.path.as_str() {
                SHEETS => s.after.is_none() && names.ids.contains(&id),
                LIBRARY => names.ids.contains(&id) && redefined(s),
                FOOTPRINTS => {
                    names.footprints.contains(&id)
                        || refdes().any(|r| names.footprints.contains(&r))
                }
                SYMBOLS => names.ids.contains(&id) || refdes().any(|r| names.ids.contains(&r)),
                NO_CONNECTS => {
                    let v = s.after.or(s.before).unwrap_or(&Value::Null);
                    let has = |set: &BTreeSet<String>, k: &str| {
                        v[k].as_str()
                            .is_some_and(|x| set.contains(&x.to_lowercase()))
                    };
                    has(&names.ids, "symbol_id") && has(&names.pins, "pin")
                }
                p => {
                    (p.starts_with("pcb.") || p.starts_with("schematic."))
                        && names.ids.contains(&id)
                }
            };
            if hit {
                let why = match s.after {
                    None => "it was deleted after the plan was made",
                    Some(_) => "it was changed after the plan was made",
                };
                out.push(s.conflict(None, None, "the call names it".into(), why.into()));
            }
        }
        out.extend(self.lost_nets(head, &names.nets));
        out
    }

    /// Nets the call names that existed at the plan and that nothing carries any more.
    fn lost_nets(&self, head: &Project, nets: &BTreeSet<String>) -> Vec<Conflict> {
        let mut out = vec![];
        for net in nets {
            let gone = |s: &&Seen| {
                s.before.is_some_and(|v| carries(&s.path, v, net))
                    && !s.after.is_some_and(|v| carries(&s.path, v, net))
            };
            let Some(s) = self.others().find(gone) else {
                continue;
            };
            let labelled = head.schematic.labels.values().any(|l| is_net(&l.name, net));
            let mut pads = head
                .pcb
                .footprints
                .values()
                .flat_map(|f| f.pad_nets.values());
            if !labelled && !pads.any(|n| n == net) {
                let why = format!("net {net} no longer exists: this was its last pad or label");
                out.push(s.conflict(None, None, format!("the call uses net {net}"), why));
            }
        }
        out
    }

    /// Objects among `mine` that somebody else changed as well.
    pub fn same_objects(&self, mine: &[Object]) -> Vec<Conflict> {
        mine.iter()
            .filter_map(|m| self.seen.get(&(m.path.clone(), m.key.clone())))
            .filter(|s| !s.own)
            .map(|s| {
                let with = "the call changes the same object".into();
                s.conflict(
                    None,
                    None,
                    with,
                    "it was changed after the plan was made".into(),
                )
            })
            .collect()
    }

    /// Everything the result `next` of the edit runs into that is not a collision. `drawn` says
    /// that the caller chose the copper itself, so that the rules it was drawn to matter.
    pub fn outdated(
        &self,
        head: &Project,
        next: &Project,
        changes: &[Change],
        drawn: bool,
    ) -> Vec<Conflict> {
        let mine = delta::objects(changes, false);
        let mut out = self.same_objects(&mine);
        out.extend(self.repeats(&mine));
        if drawn {
            out.extend(self.rules(&mine));
        }
        let sides = Sides::new(self, head, next, &mine);
        out.extend(self.connections(&sides));
        out.extend(self.courtyards(&sides));
        out.extend(self.on_sheets(head, next, &mine));
        out
    }

    /// Objects the call adds that were already added, by anybody: a call sent again after a lost
    /// answer, or two agents doing the same job.
    fn repeats(&self, mine: &[Object]) -> Vec<Conflict> {
        const PLACED: [&str; 8] = [
            TRACKS, VIAS, ZONES, REGIONS, CUTOUTS, SYMBOLS, WIRES, LABELS,
        ];
        let print = |path: &str, v: &Value| {
            let mut v = v.clone();
            if let Some(m) = v.as_object_mut() {
                m.remove("id");
                m.remove("refdes");
            }
            format!("{path} {v}")
        };
        let mut there: HashMap<String, &Seen> = HashMap::new();
        for s in self.seen.values().filter(|s| s.before.is_none()) {
            if let (true, Some(v)) = (PLACED.contains(&s.path.as_str()), s.after) {
                there.insert(print(&s.path, v), s);
            }
        }
        if there.is_empty() {
            return vec![];
        }
        mine.iter()
            .filter(|m| m.before.is_none())
            .filter_map(|m| there.get(&print(&m.path, m.after?)))
            .map(|s| {
                let why = "the same object was already added after the plan was made".into();
                s.conflict(None, None, "the call adds it again".into(), why)
            })
            .collect()
    }

    /// Changed rules that the drawn copper was planned to.
    fn rules(&self, mine: &[Object]) -> Vec<Conflict> {
        const FOR_ALL: [&str; 11] = [
            "min_track_width",
            "min_clearance",
            "min_drill",
            "min_annular_ring",
            "board_edge_clearance",
            "temp_rise_c",
            "default_class",
            "clearance_matrix",
            "via_spans",
            "insulation",
            "isolation_barriers",
        ];
        const PER_NET: [&str; 7] = [
            "net_classes",
            "net_currents_a",
            "net_voltages_v",
            "net_max_drop_v",
            "net_pair_rules",
            "diff_pairs",
            "isolation_domains",
        ];
        let nets: BTreeSet<&str> = mine
            .iter()
            .filter(|m| [TRACKS, VIAS, ZONES].contains(&m.path.as_str()))
            .filter_map(|m| m.after?.get("net")?.as_str())
            .collect();
        if nets.is_empty() {
            return vec![];
        }
        let mut out = vec![];
        for s in self.others() {
            let (part, rest) = s.key.split_once('/').unwrap_or((s.key.as_str(), ""));
            let why = match s.path.as_str() {
                BOARD if part == "stackup" => "the layer stack changed after the plan was made",
                "constraints" if FOR_ALL.contains(&part) => {
                    "this rule changed after the copper was planned"
                }
                "constraints" if PER_NET.contains(&part) => {
                    let sides = [s.before, s.after];
                    let names = |net: &&str| {
                        rest == *net || sides.iter().flatten().any(|v| mentions(v, net))
                    };
                    if !nets.iter().any(names) {
                        continue;
                    }
                    "the rules of a net in this call changed after its copper was planned"
                }
                _ => continue,
            };
            out.push(s.conflict(None, None, "the call draws copper".into(), why.into()));
        }
        out
    }

    /// Copper, holes, keep-outs and board edges that the result runs into.
    pub fn collisions(&self, head: &Project, next: &Project, changes: &[Change]) -> Vec<Conflict> {
        let mine = delta::objects(changes, false);
        let sides = Sides::new(self, head, next, &mine);
        // The rules the DRC uses: insulation between domains included.
        let rules = isolation::effective_project(next);
        let c = &rules.constraints;
        let ours = new_items(
            &copper::obstacles(&sides.my_after),
            &copper::obstacles(&sides.my_before),
        );
        let theirs = new_items(
            &copper::obstacles(&sides.their_after),
            &copper::obstacles(&sides.their_before),
        );
        let mut hits = Hits::new(self, &sides);
        hits.copper(c, &ours, &theirs);
        let drilled = |after: &Project, before: &Project| {
            let old = holes(before);
            let mut all = holes(after);
            all.retain(|h| !old.contains(h));
            all
        };
        hits.holes(
            c,
            &drilled(&sides.my_after, &sides.my_before),
            &drilled(&sides.their_after, &sides.their_before),
        );
        for s in self.seen.values().filter(|s| !sides.changed(s)) {
            let Some(v) = s.after else { continue };
            match s.path.as_str() {
                REGIONS => {
                    let Ok(r) = Region::deserialize(v) else {
                        continue;
                    };
                    for it in ours.iter().filter(|it| kept_out(&r, it)) {
                        let why = format!("it is a region that does not allow this: {}", r.label());
                        hits.push(s, Some(it), it, why);
                    }
                }
                CUTOUTS => {
                    let Ok(k) = Cutout::deserialize(v) else {
                        continue;
                    };
                    for it in ours.iter().filter(|it| near_cutout(&k, it, next)) {
                        hits.push(s, Some(it), it, "the board is cut out there now".into());
                    }
                }
                _ => {}
            }
        }
        let edge = |s: &&Seen| s.path == BOARD && s.key.starts_with("outline");
        if let Some(s) = self.seen.values().find(edge) {
            for it in ours.iter().filter(|it| off_board(next, it)) {
                hits.push(s, Some(it), it, "the board edge is there now".into());
            }
        }
        // The other way round: a keep-out, cut-out or edge of this call over copper drawn since.
        for m in &mine {
            let Some(v) = m.after else { continue };
            let hit: Box<dyn Fn(&CopperItem) -> bool> = match m.path.as_str() {
                REGIONS => match Region::deserialize(v) {
                    Ok(r) => Box::new(move |it: &CopperItem| kept_out(&r, it)),
                    Err(_) => continue,
                },
                CUTOUTS => match Cutout::deserialize(v) {
                    Ok(k) => Box::new(move |it: &CopperItem| near_cutout(&k, it, next)),
                    Err(_) => continue,
                },
                BOARD if m.key.starts_with("outline") => {
                    Box::new(|it: &CopperItem| off_board(next, it))
                }
                _ => continue,
            };
            for it in theirs.iter().filter(|it| hit(it)) {
                if let Some(s) = hits.owner(it) {
                    let with = format!("the call changes the {}", kind_of(&m.path));
                    let why = "it was drawn there after the plan was made".to_string();
                    let (at, layer) = (it.shape.bbox().center(), it.layer.name());
                    hits.add(s, &m.key, s.conflict(Some(at), Some(layer), with, why));
                }
            }
        }
        hits.out
    }

    /// Connections the plan counted on that are gone, and ones made since that the edit breaks.
    fn connections(&self, sides: &Sides) -> Vec<Conflict> {
        let mine_after = conductors(&sides.my_after);
        let mine_before = conductors(&sides.my_before);
        let theirs_after = conductors(&sides.their_after);
        let theirs_before = conductors(&sides.their_before);
        let mut hits = Hits::new(self, sides);
        let mut broken = |moved: &[CopperItem],
                          here: &[CopperItem],
                          stays: &dyn Fn(&CopperItem, &CopperItem) -> bool,
                          why: &str| {
            for (it, other) in touching(moved, here) {
                if !stays(it, other) {
                    let Some(s) = hits.owner(other).filter(|s| !s.own) else {
                        continue;
                    };
                    hits.push(s, Some(other), it, why.to_string());
                }
            }
        };
        let joined = |all: &[CopperItem], id: &str, it: &CopperItem| {
            all.iter().any(|x| x.object_id == id && joins(x, it))
        };
        broken(
            &new_items(&mine_after, &mine_before),
            &new_items(&theirs_before, &theirs_after),
            &|it, other| joined(&theirs_after, &other.object_id, it),
            "what this copper connects to was moved, deleted or given another net after the plan was made",
        );
        broken(
            &new_items(&mine_before, &mine_after),
            &new_items(&theirs_after, &theirs_before),
            &|it, other| joined(&mine_after, &it.object_id, other),
            "it was connected to this copper after the plan was made",
        );
        hits.out
    }

    /// Parts and pours that now share a place.
    fn courtyards(&self, sides: &Sides) -> Vec<Conflict> {
        let ours = moved_parts(&sides.my_after, &sides.my_before);
        let theirs = moved_parts(&sides.their_after, &sides.their_before);
        let mut hits = Hits::new(self, sides);
        for (f, a) in &ours {
            for (g, b) in &theirs {
                if !meeting(a, b).is_some_and(|m| m.is_error()) {
                    continue;
                }
                let key = (FOOTPRINTS.to_string(), g.id.clone());
                let Some(s) = self.seen.get(&key).filter(|s| !s.own) else {
                    continue;
                };
                let with = format!("the call places {}", f.refdes);
                let why = "it stands there now: the courtyards would overlap".to_string();
                hits.add(s, &f.id, s.conflict(Some(g.position), None, with, why));
            }
        }
        for z in sides.my_after.pcb.zones.values() {
            for (id, other) in &sides.their_after.pcb.zones {
                let apart = z.net == other.net || z.layer != other.layer;
                if apart || distance(&outline(&z.outline), &outline(&other.outline)) > 0.0 {
                    continue;
                }
                let key = (ZONES.to_string(), id.clone());
                if let Some(s) = self.seen.get(&key).filter(|s| !s.own) {
                    let with = format!("the call pours {} on {}", z.net, z.layer.name());
                    let why =
                        "it was poured over the same area after the plan was made".to_string();
                    hits.add(s, &z.id, s.conflict(None, None, with, why));
                }
            }
        }
        hits.out
    }

    /// Wires, pins and labels that would join, or lose, what somebody else drew on the same sheet.
    fn on_sheets(&self, head: &Project, next: &Project, mine: &[Object]) -> Vec<Conflict> {
        let changed: BTreeSet<Key> = mine
            .iter()
            .map(|m| (m.path.clone(), m.key.clone()))
            .collect();
        let theirs: Vec<(&Seen, Vec<Mark>, Vec<Mark>)> = self
            .others()
            .filter(|s| !changed.contains(&(s.path.clone(), s.key.clone())))
            .map(|s| {
                let (before, after) = (
                    marks(&s.path, s.before, head),
                    marks(&s.path, s.after, head),
                );
                (s, before, after)
            })
            .filter(|(_, before, after)| before != after)
            .collect();
        let mut out = vec![];
        if theirs.is_empty() {
            return out;
        }
        let mut told = BTreeSet::new();
        for m in mine {
            let before = marks(&m.path, m.before, head);
            let after = marks(&m.path, m.after, next);
            if before == after {
                continue;
            }
            for (s, was, is) in &theirs {
                let why = if meet(&after, is) {
                    "it was drawn where this call draws"
                } else if meet(&after, was) {
                    "what this call joins was moved or deleted after the plan was made"
                } else if meet(&before, is) {
                    "it was joined to what this call moves or deletes"
                } else {
                    continue;
                };
                if told.insert((s.path.clone(), s.key.clone())) {
                    let v = m.after.or(m.before).unwrap_or(&Value::Null);
                    let name = text(v, "refdes")
                        .or(text(v, "name"))
                        .unwrap_or(m.key.clone());
                    let with = format!("{} {name} of the call", kind_of(&m.path));
                    out.push(s.conflict(None, None, with, why.into()));
                }
            }
        }
        out
    }
}

impl Seen<'_> {
    fn conflict(
        &self,
        at: Option<Point>,
        layer: Option<String>,
        with: String,
        why: String,
    ) -> Conflict {
        let v = self.after.or(self.before).unwrap_or(&Value::Null);
        let own_layer = || Some(CopperLayer::deserialize(v.get("layer")?).ok()?.name());
        let place = |k: &str| Point::deserialize(v.get(k)?).ok();
        let label = self.path == LABELS;
        Conflict {
            kind: kind_of(&self.path).into(),
            id: self.key.clone(),
            name: text(v, "refdes").or(text(v, "name")),
            net: text(v, "net").or(text(v, "name").filter(|_| label)),
            layer: layer.or_else(own_layer),
            sheet_id: text(v, "sheet_id"),
            at: at.or_else(|| place("position")).or_else(|| place("a")),
            revision: self.revision,
            actor: self.actor.to_string(),
            command: self.command.to_string(),
            with,
            why,
        }
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    let s = v.get(key)?.as_str()?;
    (!s.is_empty()).then(|| s.to_string())
}

fn kind_of(path: &str) -> &str {
    match path {
        FOOTPRINTS => "footprint",
        TRACKS => "track",
        VIAS => "via",
        ZONES => "zone",
        REGIONS => "region",
        CUTOUTS => "cut-out",
        BOARD => "board",
        LIBRARY => "part",
        SHEETS => "sheet",
        SYMBOLS => "symbol",
        WIRES => "wire",
        LABELS => "net label",
        NO_CONNECTS => "no-connect",
        "constraints" => "rule",
        other => other.rsplit('.').next().unwrap_or(other),
    }
}

/// Whether a library entry differs from what a plan could have used. A part that was not in the
/// project comes from the built-in library, so copying it in changes nothing for anybody.
fn redefined(s: &Seen) -> bool {
    if s.before.is_some() {
        return true;
    }
    let Some(def) = eak_core::builtin::get(&s.key) else {
        return false;
    };
    serde_json::to_value(def).ok().as_ref() != s.after
}

fn is_net(label: &str, net: &str) -> bool {
    net == label || net.rsplit_once('/').is_some_and(|(_, name)| name == label)
}

/// Whether the object gives `net` its name or a pad.
fn carries(path: &str, v: &Value, net: &str) -> bool {
    match path {
        LABELS => v["name"].as_str().is_some_and(|n| is_net(n, net)),
        FOOTPRINTS => v["pad_nets"]
            .as_object()
            .is_some_and(|m| m.values().any(|n| n.as_str() == Some(net))),
        _ => false,
    }
}

/// Whether any text inside `v` is `net`.
fn mentions(v: &Value, net: &str) -> bool {
    match v {
        Value::String(s) => s == net,
        Value::Array(a) => a.iter().any(|x| mentions(x, net)),
        Value::Object(m) => m.values().any(|x| mentions(x, net)),
        _ => false,
    }
}

/// What a call refers to: object ids (or designators), footprints, nets and pins.
#[derive(Default)]
struct Names {
    ids: BTreeSet<String>,
    footprints: BTreeSet<String>,
    nets: BTreeSet<String>,
    pins: BTreeSet<String>,
}

impl Names {
    fn read(&mut self, v: &Value, key: &str) {
        match v {
            // What the routing gate holds back (ADR-0122) is not something the caller named.
            Value::Object(m) => m
                .iter()
                .filter(|(k, _)| *k != "hold")
                .for_each(|(k, x)| self.read(x, k)),
            Value::Array(a) => a.iter().for_each(|x| self.read(x, key)),
            Value::String(s) => match key {
                "net" | "net_a" | "net_b" | "nets" | "positive" | "negative" | "ground"
                | "pair" | "match_to" | "priority_nets" => {
                    self.nets.insert(s.clone());
                }
                "pin" | "a_pin" | "b_pin" | "no_connects" => {
                    self.pins.insert(s.to_lowercase());
                }
                "a_symbol" | "b_symbol" | "members" | "symbols" => {
                    self.ids.insert(s.to_lowercase());
                }
                // `parts`, `part`: the channels of `ReplicateLayout`.
                "footprint_id" | "parts" | "part" => {
                    self.footprints.insert(s.to_lowercase());
                }
                k if k.ends_with("_id") || k.ends_with("_ids") => {
                    self.ids.insert(s.to_lowercase());
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Whether the caller chose the copper of `cmd` itself, instead of leaving it to a router that
/// reads the rules as they are now.
pub(crate) fn draws_copper(cmd: &Command) -> bool {
    use Command::*;
    match cmd {
        AddTrack { .. }
        | AddVia { .. }
        | AddZone { .. }
        | MoveTrack { .. }
        | EditTrack { .. }
        | MoveVia { .. }
        | EditZone { .. } => true,
        Batch { commands, .. } => commands.iter().any(draws_copper),
        _ => false,
    }
}

/// Whether `cmd` does nothing but add or replace library parts.
pub(crate) fn edits_library_only(cmd: &Command) -> bool {
    match cmd {
        Command::ImportLibraryComponent { .. } | Command::UpsertComponentDefinition { .. } => true,
        Command::Batch { commands, .. } => {
            !commands.is_empty() && commands.iter().all(edits_library_only)
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- the board

/// The changed objects of both sides, each as a small board of its own.
struct Sides {
    mine: BTreeSet<Key>,
    my_before: Project,
    my_after: Project,
    /// Without what the edit changes itself: that is in `my_after`.
    their_before: Project,
    their_after: Project,
    /// Placed parts that were given another land pattern: footprint id to component id.
    reshaped: BTreeMap<String, String>,
}

impl Sides {
    fn new(since: &Since, head: &Project, next: &Project, mine: &[Object]) -> Sides {
        let keys: BTreeSet<Key> = mine
            .iter()
            .map(|m| (m.path.clone(), m.key.clone()))
            .collect();
        let redrawn = |path: &str, before: Option<&Value>, after: Option<&Value>| {
            let of = |v: Option<&Value>| v.and_then(|v| v.get("footprint")).cloned();
            path == LIBRARY && before.is_some() && of(before) != of(after)
        };
        let mut reshaped = BTreeMap::new();
        let placed = |p: &Project, component: &str| -> Vec<FootprintInstance> {
            let all = p.pcb.footprints.values();
            all.filter(|f| f.component_id == component)
                .cloned()
                .collect()
        };
        let board = |p: &Project| {
            let mut b = Project::new("");
            b.pcb.board = p.pcb.board.clone();
            b.constraints = p.constraints.clone();
            b
        };
        let (mut my_before, mut my_after) = (board(head), board(next));
        for m in mine {
            put(&mut my_before, &m.path, m.before, head, next);
            put(&mut my_after, &m.path, m.after, next, head);
            if redrawn(&m.path, m.before, m.after) {
                for f in placed(next, &m.key) {
                    add_part(&mut my_after, f, next, head);
                }
            }
        }
        let (mut their_before, mut their_after) = (board(head), board(head));
        for s in since.seen.values() {
            if keys.contains(&(s.path.clone(), s.key.clone())) {
                continue;
            }
            put(&mut their_before, &s.path, s.before, head, next);
            put(&mut their_after, &s.path, s.after, head, next);
            if redrawn(&s.path, s.before, s.after) {
                for f in placed(head, &s.key) {
                    if keys.contains(&(FOOTPRINTS.to_string(), f.id.clone())) {
                        continue;
                    }
                    reshaped.insert(f.id.clone(), s.key.clone());
                    their_before.pcb.footprints.remove(&f.id);
                    add_part(&mut their_after, f, head, next);
                }
            }
        }
        Sides {
            mine: keys,
            my_before,
            my_after,
            their_before,
            their_after,
            reshaped,
        }
    }

    fn changed(&self, s: &Seen) -> bool {
        self.mine.contains(&(s.path.clone(), s.key.clone()))
    }
}

fn add_part(to: &mut Project, f: FootprintInstance, from: &Project, or: &Project) {
    let id = &f.component_id;
    if let Some(def) = from.library.get(id).or_else(|| or.library.get(id)) {
        to.library.entry(id.clone()).or_insert_with(|| def.clone());
    }
    to.pcb.footprints.insert(f.id.clone(), f);
}

fn put(to: &mut Project, path: &str, v: Option<&Value>, from: &Project, or: &Project) {
    let Some(v) = v else { return };
    match path {
        FOOTPRINTS => {
            if let Ok(f) = FootprintInstance::deserialize(v) {
                add_part(to, f, from, or);
            }
        }
        TRACKS => {
            if let Ok(t) = Track::deserialize(v) {
                to.pcb.tracks.insert(t.id.clone(), t);
            }
        }
        VIAS => {
            if let Ok(x) = Via::deserialize(v) {
                to.pcb.vias.insert(x.id.clone(), x);
            }
        }
        ZONES => {
            if let Ok(z) = Zone::deserialize(v) {
                to.pcb.zones.insert(z.id.clone(), z);
            }
        }
        _ => {}
    }
}

fn outline(points: &[Point]) -> Shape {
    Shape {
        core: Core::Polygon(points.to_vec()),
        radius: 0.0,
    }
}

/// The copper of a board with its pours as their outlines.
fn conductors(p: &Project) -> Vec<CopperItem> {
    let mut out = copper::items(p);
    out.extend(p.pcb.zones.values().map(|z| CopperItem {
        kind: ItemKind::Zone,
        object_id: z.id.clone(),
        sub: String::new(),
        layer: z.layer,
        net: z.net.clone(),
        shape: outline(&z.outline),
    }));
    out.retain(|i| !i.net.is_empty());
    out
}

/// The items of `all` that are not in `old` with the same net, layer and shape.
fn new_items(all: &[CopperItem], old: &[CopperItem]) -> Vec<CopperItem> {
    let mut before: HashMap<&str, Vec<&CopperItem>> = HashMap::new();
    for i in old {
        before.entry(&i.object_id).or_default().push(i);
    }
    let same = |a: &CopperItem, b: &CopperItem| {
        a.kind == b.kind
            && a.sub == b.sub
            && a.layer == b.layer
            && a.net == b.net
            && a.shape == b.shape
    };
    all.iter()
        .filter(|i| {
            let old = before.get(i.object_id.as_str());
            !old.is_some_and(|v| v.iter().any(|o| same(i, o)))
        })
        .cloned()
        .collect()
}

/// Boxes that share a point; `Rect::intersects` wants an area.
fn near(a: &Rect, b: &Rect, reach: Nm) -> bool {
    a.min.x <= b.max.x + reach
        && b.min.x <= a.max.x + reach
        && a.min.y <= b.max.y + reach
        && b.min.y <= a.max.y + reach
}

/// Whether two pieces of copper of one net touch.
fn joins(a: &CopperItem, b: &CopperItem) -> bool {
    a.layer == b.layer && a.net == b.net && distance(&a.shape, &b.shape) <= 0.0
}

/// The pairs of the two lists on one layer that lie within `reach`.
fn pairs<'x>(
    a: &'x [CopperItem],
    b: &'x [CopperItem],
    reach: Nm,
) -> Vec<(&'x CopperItem, &'x CopperItem)> {
    let mut other: Vec<(Rect, &CopperItem)> = b.iter().map(|i| (i.shape.bbox(), i)).collect();
    other.sort_by_key(|(r, _)| r.min.x);
    let mut out = vec![];
    for i in a {
        let r = i.shape.bbox();
        let end = other.partition_point(|(q, _)| q.min.x <= r.max.x + reach);
        for (q, j) in &other[..end] {
            if i.layer == j.layer && near(&r, q, reach) {
                out.push((i, *j));
            }
        }
    }
    out
}

fn touching<'x>(a: &'x [CopperItem], b: &'x [CopperItem]) -> Vec<(&'x CopperItem, &'x CopperItem)> {
    let mut all = pairs(a, b, 0);
    // Two pours of one net that overlap do not depend on each other.
    all.retain(|(i, j)| !(i.kind == ItemKind::Zone && j.kind == ItemKind::Zone) && joins(i, j));
    all
}

fn moved_parts<'x>(
    after: &'x Project,
    before: &Project,
) -> Vec<(&'x FootprintInstance, Standing<'x>)> {
    let place = |f: &FootprintInstance| (f.position, f.rotation, f.side, f.component_id.clone());
    after
        .pcb
        .footprints
        .values()
        .filter(|f| before.pcb.footprints.get(&f.id).map(place) != Some(place(f)))
        .filter_map(|f| {
            let d = &after.library.get(&f.component_id)?.footprint;
            Some((f, Standing::court(f, d)))
        })
        .collect()
}

fn kept_out(r: &Region, it: &CopperItem) -> bool {
    if !r.applies_to(it.layer) || distance(&outline(&r.outline), &it.shape) > 0.0 {
        return false;
    }
    let what = match it.kind {
        ItemKind::Track => RegionObject::Tracks,
        ItemKind::Via => RegionObject::Vias,
        ItemKind::Pad => RegionObject::Components,
        ItemKind::Zone => RegionObject::Zones,
    };
    let width = (it.shape.radius * 2.0).round() as Nm;
    let wrong_width = it.kind == ItemKind::Track
        && (r.min_track_width.is_some_and(|w| width < w)
            || r.max_track_width.is_some_and(|w| width > w));
    r.forbids(what) || wrong_width
}

fn near_cutout(k: &Cutout, it: &CopperItem, p: &Project) -> bool {
    let edge = p.constraints.board_edge_clearance as f64;
    distance(&outline(&k.outline), &it.shape) < edge - 1.0
}

/// Whether a track or via is outside the board or too close to its edge.
fn off_board(p: &Project, it: &CopperItem) -> bool {
    let edge = p.pcb.board.outline_path();
    if edge.len() < 3 || !matches!(it.kind, ItemKind::Track | ItemKind::Via) {
        return false;
    }
    let Core::Segment(a, b) = &it.shape.core else {
        return false;
    };
    let keep = p.constraints.board_edge_clearance as f64;
    !point_in_polygon(*a, &edge)
        || !point_in_polygon(*b, &edge)
        || (0..edge.len()).any(|i| {
            let side = Shape {
                core: Core::Segment(edge[i], edge[(i + 1) % edge.len()]),
                radius: 0.0,
            };
            distance(&side, &it.shape) < keep - 1.0
        })
}

/// The largest clearance any rule asks for: the reach of the search.
fn widest(c: &eak_core::Constraints) -> Nm {
    let classes = c.net_classes.iter().map(|n| n.clearance);
    let cells = c.clearance_matrix.iter().map(|x| x.clearance);
    let rules = c.net_pair_rules.iter().map(|x| x.clearance);
    let rule = classes.chain(cells).chain(rules).max().unwrap_or(0);
    rule.max(c.min_clearance)
        .max(c.default_class.clearance)
        .max((insulation::largest_mm(c) * 1e6).ceil() as Nm)
}

/// Collects conflicts, one for each pair of objects.
struct Hits<'s, 'a> {
    since: &'s Since<'a>,
    sides: &'s Sides,
    told: BTreeSet<(String, String)>,
    out: Vec<Conflict>,
}

impl<'s, 'a> Hits<'s, 'a> {
    fn new(since: &'s Since<'a>, sides: &'s Sides) -> Hits<'s, 'a> {
        Hits {
            since,
            sides,
            told: BTreeSet::new(),
            out: vec![],
        }
    }

    /// The change behind a piece of copper of the other side.
    fn owner(&self, it: &CopperItem) -> Option<&'s Seen<'a>> {
        let path = match it.kind {
            ItemKind::Pad => FOOTPRINTS,
            ItemKind::Track => TRACKS,
            ItemKind::Via => VIAS,
            ItemKind::Zone => ZONES,
        };
        self.changed(path, &it.object_id)
    }

    fn changed(&self, path: &str, id: &str) -> Option<&'s Seen<'a>> {
        let seen = &self.since.seen;
        let of = |path: &str, id: &str| seen.get(&(path.to_string(), id.to_string()));
        of(path, id).or_else(|| of(LIBRARY, self.sides.reshaped.get(id)?))
    }

    fn add(&mut self, s: &Seen, mine: &str, c: Conflict) {
        if self.told.insert((s.key.clone(), mine.to_string())) {
            self.out.push(c);
        }
    }

    /// `it` of the call runs into `s`, whose copper there is `other`.
    fn push(&mut self, s: &Seen, other: Option<&CopperItem>, it: &CopperItem, why: String) {
        let place = other.unwrap_or(it);
        let at = between(&it.shape.bbox(), &place.shape.bbox());
        let mut c = s.conflict(Some(at), Some(it.layer.name()), self.name(it), why);
        if let Some(o) = other.filter(|o| o.object_id == s.key && !o.net.is_empty()) {
            c.net = Some(o.net.clone());
        }
        self.add(s, &it.object_id, c);
    }

    fn name(&self, it: &CopperItem) -> String {
        let what = match it.kind {
            ItemKind::Pad => {
                let f = self.sides.my_after.pcb.footprints.get(&it.object_id);
                let f = f.or_else(|| self.sides.my_before.pcb.footprints.get(&it.object_id));
                let refdes = f.map_or(it.object_id.as_str(), |f| f.refdes.as_str());
                format!("pad {refdes}.{}", it.sub)
            }
            ItemKind::Track => "track".into(),
            ItemKind::Via => "via".into(),
            ItemKind::Zone => "zone".into(),
        };
        let net = match it.net.as_str() {
            "" => String::new(),
            net => format!(" of net {net}"),
        };
        format!("{what}{net} on {} of the call", it.layer.name())
    }

    fn copper(&mut self, c: &eak_core::Constraints, ours: &[CopperItem], theirs: &[CopperItem]) {
        for (it, other) in pairs(ours, theirs, widest(c)) {
            if it.net == other.net && !it.net.is_empty() {
                continue;
            }
            let class = |p: &Project, i: &CopperItem| copper::object_class(p, i);
            let need = clearance::between(
                c,
                (&it.net, class(&self.sides.my_after, it)),
                (&other.net, class(&self.sides.their_after, other)),
                it.layer,
            );
            let d = distance(&it.shape, &other.shape);
            if d >= need - 1.0 {
                continue;
            }
            let why = if d <= 0.0 && !it.net.is_empty() && !other.net.is_empty() {
                format!("short between {} and {}", it.net, other.net)
            } else {
                let (d, need) = (d.max(0.0) / 1e6, need / 1e6);
                format!("clearance {d:.3} mm, {need:.3} mm needed")
            };
            if let Some(s) = self.owner(other) {
                self.push(s, Some(other), it, why);
            }
        }
    }

    fn holes(&mut self, c: &eak_core::Constraints, ours: &[Hole], theirs: &[Hole]) {
        let need = clearance::hole_to_hole(c);
        for a in ours {
            for b in theirs {
                let d = distance(&a.shape(), &b.shape());
                if d >= need - 1.0 {
                    continue;
                }
                let path = if b.pad.is_empty() { VIAS } else { FOOTPRINTS };
                let Some(s) = self.changed(path, &b.object_id) else {
                    continue;
                };
                let (d, need) = (d.max(0.0) / 1e6, need / 1e6);
                let why = format!("drill holes {d:.3} mm apart, {need:.3} mm needed");
                let with = format!("{} of the call", a.label);
                self.add(s, &a.object_id, s.conflict(Some(b.center), None, with, why));
            }
        }
    }
}

/// The middle of the overlap, or of the gap, of two boxes.
fn between(a: &Rect, b: &Rect) -> Point {
    let mid = |lo: Nm, hi: Nm| lo + (hi - lo) / 2;
    Point::new(
        mid(a.min.x.max(b.min.x), a.max.x.min(b.max.x)),
        mid(a.min.y.max(b.min.y), a.max.y.min(b.max.y)),
    )
}

// ---------------------------------------------------------------- the schematic

/// What an object covers on its sheet.
#[derive(Debug, Clone, PartialEq)]
enum Ink {
    Line(Point, Point),
    /// A symbol with its pins.
    Area(Rect),
    Dot(Point),
}

type Mark = (String, Ink);

fn marks(path: &str, v: Option<&Value>, p: &Project) -> Vec<Mark> {
    let Some(v) = v else { return vec![] };
    let one = |sheet: String, ink: Ink| vec![(sheet, ink)];
    match path {
        WIRES => Wire::deserialize(v).map_or(vec![], |w| one(w.sheet_id, Ink::Line(w.a, w.b))),
        LABELS => {
            NetLabel::deserialize(v).map_or(vec![], |l| one(l.sheet_id, Ink::Dot(l.position)))
        }
        SYMBOLS => SymbolInstance::deserialize(v)
            .ok()
            .and_then(|s| Some((s.sheet_id.clone(), Ink::Area(covered(p, &s)?))))
            .map_or(vec![], |m| vec![m]),
        NO_CONNECTS => NoConnect::deserialize(v)
            .ok()
            .and_then(|n| {
                let s = p.schematic.symbols.get(&n.symbol_id)?;
                Some((s.sheet_id.clone(), Ink::Dot(p.pin_position(s, &n.pin)?)))
            })
            .map_or(vec![], |m| vec![m]),
        "schematic.bus_entries" => BusEntry::deserialize(v).map_or(vec![], |e| {
            one(e.sheet_id, Ink::Line(e.bus_point, e.wire_point))
        }),
        _ => vec![],
    }
}

/// Body and pins of a placed symbol.
fn covered(p: &Project, s: &SymbolInstance) -> Option<Rect> {
    let def = &p.library.get(&s.component_id)?.symbol;
    let body = schematic_draw::symbol_body(def, s);
    let nm = |v: f64| (v * 1e6).round() as Nm;
    let mut points = vec![
        Point::new(nm(body.x0), nm(body.y0)),
        Point::new(nm(body.x1), nm(body.y1)),
    ];
    points.extend(def.pins.iter().map(|pin| s.place(pin.position)));
    Rect::from_points(&points)
}

fn meet(a: &[Mark], b: &[Mark]) -> bool {
    let ink = |x: &Ink, y: &Ink| inks_meet(x, y) || inks_meet(y, x);
    a.iter()
        .any(|(sheet, x)| b.iter().any(|(other, y)| sheet == other && ink(x, y)))
}

/// Whether `a` joins or covers `b`; one order of each mixed pair is enough. Two wires that only
/// cross are not joined.
fn inks_meet(a: &Ink, b: &Ink) -> bool {
    let on = |p: Point, a: Point, b: Point| point_segment_distance(p, a, b) <= 1_000.0;
    match (a, b) {
        (Ink::Line(p, q), Ink::Line(r, s)) => on(*p, *r, *s) || on(*q, *r, *s),
        (Ink::Line(p, q), Ink::Dot(d)) => on(*d, *p, *q),
        (Ink::Dot(d), Ink::Dot(e)) => d == e,
        (Ink::Area(r), Ink::Dot(d)) => r.contains(*d),
        (Ink::Area(r), Ink::Area(s)) => near(r, s, 0),
        (Ink::Area(r), Ink::Line(p, q)) => {
            let corners = [
                r.min,
                Point::new(r.max.x, r.min.y),
                r.max,
                Point::new(r.min.x, r.max.y),
            ];
            r.contains(*p)
                || r.contains(*q)
                || (0..4).any(|i| segments_intersect(*p, *q, corners[i], corners[(i + 1) % 4]))
        }
        _ => false,
    }
}
