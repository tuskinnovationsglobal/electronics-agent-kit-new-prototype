//! Which part of one channel is which part of another.
//!
//! Two channels are the same circuit when their parts can be paired so that each pair is the same
//! component and every pad pair joins the same pair of nets. That is a graph match over parts and
//! nets. Designators and net names are never read as evidence: they only put equal candidates in a
//! stable order, and a net both channels share may settle a choice the circuit leaves open.
//!
//! What cannot be paired is named, with the reason, and no pair is made up for it. Where several
//! pairings fit equally well and differ in their nets, the choice is reported as open.

use eak_core::{Id, Project};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

/// Refinements a search may take before it gives up. Circuits need one for each open choice.
const SEARCH: usize = 3_000;
/// Pairs tried as the start of a partial match.
const SEEDS: usize = 60;
/// Pads named when a part differs from its nearest counterpart.
const PADS: usize = 3;

/// A part without a counterpart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loose {
    pub refdes: String,
    pub component_id: String,
    pub why: String,
}

/// Parts that could be paired in more than one way, with different nets each time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenChoice {
    pub source: Vec<String>,
    pub target: Vec<String>,
}

/// The pairing of two channels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChannelMatch {
    /// Source footprint, target footprint.
    pub parts: Vec<(Id, Id)>,
    /// Source net to target net. A net that maps to itself is shared by the channels.
    pub nets: BTreeMap<String, String>,
    pub open: Vec<OpenChoice>,
    pub loose_source: Vec<Loose>,
    pub loose_target: Vec<Loose>,
}

impl ChannelMatch {
    /// Every part has its counterpart and no choice is open.
    pub fn is_certain(&self) -> bool {
        self.is_complete() && self.open.is_empty()
    }
    pub fn is_complete(&self) -> bool {
        self.loose_source.is_empty() && self.loose_target.is_empty()
    }
}

struct Part<'a> {
    id: &'a Id,
    refdes: &'a str,
    kind: &'a str,
    value: &'a str,
    /// Pad and net, in pad order; pads without a net are left out.
    pads: Vec<(&'a str, &'a str)>,
}

/// `R2` before `R10`.
fn natural(refdes: &str) -> (&str, usize, &str) {
    let prefix = refdes.trim_end_matches(|c: char| c.is_ascii_digit());
    (prefix, refdes.len(), refdes)
}

fn parts_of<'a>(p: &'a Project, ids: &[Id]) -> Vec<Part<'a>> {
    let mut out: Vec<Part> = ids
        .iter()
        .filter_map(|id| p.pcb.footprints.get(id))
        .map(|f| Part {
            id: &f.id,
            refdes: &f.refdes,
            kind: &f.component_id,
            value: p
                .schematic
                .symbols
                .get(&f.symbol_id)
                .map_or("", |s| s.value.as_str()),
            pads: f
                .pad_nets
                .iter()
                .filter(|(_, net)| !net.is_empty())
                .map(|(pad, net)| (pad.as_str(), net.as_str()))
                .collect(),
        })
        .collect();
    out.sort_by_key(|x| (natural(x.refdes), x.id));
    out
}

/// The nets a pairing of parts implies, or every contradiction in it.
pub fn nets_of(p: &Project, pairs: &[(Id, Id)]) -> Result<BTreeMap<String, String>, Vec<String>> {
    let mut nets: BTreeMap<String, String> = BTreeMap::new();
    let mut back: BTreeMap<String, String> = BTreeMap::new();
    let mut wrong = vec![];
    for (a, b) in pairs {
        let (Some(a), Some(b)) = (p.pcb.footprints.get(a), p.pcb.footprints.get(b)) else {
            continue;
        };
        let pads: BTreeSet<&String> = a.pad_nets.keys().chain(b.pad_nets.keys()).collect();
        for pad in pads {
            let net = |f: &eak_core::FootprintInstance| {
                f.pad_nets.get(pad).filter(|n| !n.is_empty()).cloned()
            };
            match (net(a), net(b)) {
                (None, None) => {}
                (Some(n), Some(m)) => {
                    let to = nets.entry(n.clone()).or_insert_with(|| m.clone()).clone();
                    let from = back.entry(m.clone()).or_insert_with(|| n.clone()).clone();
                    if to != m {
                        wrong.push(format!(
                            "pad {pad} of {} and {}: {n} would be both {to} and {m}",
                            a.refdes, b.refdes
                        ));
                    } else if from != n {
                        wrong.push(format!(
                            "pad {pad} of {} and {}: {from} and {n} would both be {m}",
                            a.refdes, b.refdes
                        ));
                    }
                }
                (n, m) => {
                    let say = |n: Option<String>| n.map_or("no net".into(), |n| format!("net {n}"));
                    wrong.push(format!(
                        "pad {pad}: {} has {} and {} has {}",
                        a.refdes,
                        say(n),
                        b.refdes,
                        say(m)
                    ));
                }
            }
        }
    }
    match wrong.is_empty() {
        true => Ok(nets),
        false => Err(wrong),
    }
}

/// Pair the parts `from` with the parts `to` by the circuit alone.
pub fn derive(p: &Project, from: &[Id], to: &[Id]) -> ChannelMatch {
    let sides = [parts_of(p, from), parts_of(p, to)];
    let outside = [leading_out(p, from), leading_out(p, to)];
    let found = whole(&sides, &outside).and_then(|(pairs, open)| {
        let ids: Vec<(Id, Id)> = pairs
            .iter()
            .map(|&(i, j)| (sides[0][i].id.clone(), sides[1][j].id.clone()))
            .collect();
        // The search works on hashes; this is the proof.
        let nets = nets_of(p, &ids).ok()?;
        Some(ChannelMatch {
            parts: ids,
            nets,
            open,
            ..Default::default()
        })
    });
    found.unwrap_or_else(|| partial(p, &sides))
}

/// The nets that parts other than these are on.
fn leading_out<'a>(p: &'a Project, ids: &[Id]) -> BTreeSet<&'a str> {
    let others = p.pcb.footprints.values().filter(|f| !ids.contains(&f.id));
    others
        .flat_map(|f| f.pad_nets.values().map(String::as_str))
        .collect()
}

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Colour refinement: parts with different colours have different surroundings.
#[derive(Clone)]
struct Colours<'a> {
    parts: [Vec<u64>; 2],
    nets: [BTreeMap<&'a str, u64>; 2],
}

impl<'a> Colours<'a> {
    fn new(sides: &[Vec<Part<'a>>; 2]) -> Colours<'a> {
        let nets = |s: &Vec<Part<'a>>| {
            let all = s.iter().flat_map(|x| x.pads.iter().map(|(_, n)| (*n, 0)));
            all.collect()
        };
        let parts = |s: &Vec<Part<'a>>| s.iter().map(|x| hash(x.kind)).collect();
        Colours {
            parts: [parts(&sides[0]), parts(&sides[1])],
            nets: [nets(&sides[0]), nets(&sides[1])],
        }
    }

    fn classes(&self) -> usize {
        let parts: BTreeSet<&u64> = self.parts.iter().flatten().collect();
        let nets: BTreeSet<&u64> = self.nets.iter().flat_map(|n| n.values()).collect();
        parts.len() + nets.len()
    }

    /// Tell apart whatever the connections tell apart.
    fn refine(&mut self, sides: &[Vec<Part<'a>>; 2]) {
        let mut classes = 0;
        loop {
            for (s, side) in sides.iter().enumerate() {
                let mut on: BTreeMap<&str, Vec<(u64, &str)>> = BTreeMap::new();
                for (x, colour) in side.iter().zip(&self.parts[s]) {
                    for (pad, net) in &x.pads {
                        on.entry(*net).or_default().push((*colour, *pad));
                    }
                }
                for (net, mut pads) in on {
                    pads.sort_unstable();
                    if let Some(c) = self.nets[s].get_mut(net) {
                        *c = hash((*c, pads));
                    }
                }
                for (x, colour) in side.iter().zip(self.parts[s].iter_mut()) {
                    let pads: Vec<(&str, u64)> = x
                        .pads
                        .iter()
                        .map(|(pad, net)| (*pad, self.nets[s][net]))
                        .collect();
                    *colour = hash((*colour, pads));
                }
            }
            let now = self.classes();
            if now <= classes {
                return;
            }
            classes = now;
        }
    }

    /// Both channels have the same colours, each as often.
    fn balanced(&self) -> bool {
        let parts = |s: usize| {
            let mut v = self.parts[s].clone();
            v.sort_unstable();
            v
        };
        let nets = |s: usize| {
            let mut v: Vec<u64> = self.nets[s].values().copied().collect();
            v.sort_unstable();
            v
        };
        parts(0) == parts(1) && nets(0) == nets(1)
    }

    /// Parts of one colour on both sides, for the colours more than one part has.
    fn shared(&self) -> Vec<[Vec<usize>; 2]> {
        let mut by: BTreeMap<u64, [Vec<usize>; 2]> = BTreeMap::new();
        for (s, parts) in self.parts.iter().enumerate() {
            for (i, c) in parts.iter().enumerate() {
                by.entry(*c).or_default()[s].push(i);
            }
        }
        let mut out: Vec<_> = by.into_values().filter(|m| m[0].len() > 1).collect();
        out.sort();
        out
    }
}

/// Whether swapping any two of them changes nothing: they sit on the same nets, pad by pad.
fn parallel(side: &[Part], members: &[usize]) -> bool {
    members
        .windows(2)
        .all(|w| side[w[0]].pads == side[w[1]].pads)
}

type Pairs = Vec<(usize, usize)>;

/// A pairing of all parts, and the choices that were open. `None`: the circuits differ.
///
/// A choice is open only when it decides where a net that leads out of the channel goes. Equal
/// branches that end inside the channel are the same circuit whichever is which.
fn whole(
    sides: &[Vec<Part>; 2],
    outside: &[BTreeSet<&str>; 2],
) -> Option<(Pairs, Vec<OpenChoice>)> {
    if sides[0].len() != sides[1].len() || sides[0].is_empty() {
        return None;
    }
    let mut c = Colours::new(sides);
    c.refine(sides);
    if !c.balanced() {
        return None;
    }
    // Values and shared nets may settle what is open; they never forbid a match.
    let both: BTreeSet<&str> = c.nets[0]
        .keys()
        .filter(|n| c.nets[1].contains_key(*n))
        .copied()
        .collect();
    let mut by_value = c.clone();
    for (s, side) in sides.iter().enumerate() {
        for (x, colour) in side.iter().zip(by_value.parts[s].iter_mut()) {
            *colour = hash((*colour, x.value));
        }
    }
    by_value.refine(sides);
    if by_value.balanced() {
        c = by_value;
    }
    let mut by_net = c.clone();
    for nets in &mut by_net.nets {
        for (name, colour) in nets.iter_mut().filter(|(n, _)| both.contains(*n)) {
            *colour = hash((*colour, *name));
        }
    }
    by_net.refine(sides);
    if by_net.balanced() {
        c = by_net;
    }
    let names = |s: usize, m: &[usize]| -> Vec<String> {
        m.iter().map(|i| sides[s][*i].refdes.to_string()).collect()
    };
    let settled = c.nets.iter().zip(outside).all(|(nets, out)| {
        let mut seen: BTreeMap<u64, usize> = BTreeMap::new();
        for colour in nets.values() {
            *seen.entry(*colour).or_default() += 1;
        }
        let mut out = nets.iter().filter(|(n, _)| out.contains(*n));
        out.all(|(_, colour)| seen[colour] == 1)
    });
    let open = c
        .shared()
        .iter()
        .filter(|_| !settled)
        .filter(|m| !(parallel(&sides[0], &m[0]) && parallel(&sides[1], &m[1])))
        .map(|m| OpenChoice {
            source: names(0, &m[0]),
            target: names(1, &m[1]),
        })
        .collect();
    let mut budget = SEARCH;
    let c = settle(sides, c, &mut budget)?;
    let at: BTreeMap<u64, usize> = c.parts[1].iter().copied().zip(0..).collect();
    let pair = |(i, colour): (usize, &u64)| Some((i, *at.get(colour)?));
    let pairs: Option<Pairs> = c.parts[0].iter().enumerate().map(pair).collect();
    Some((pairs?, open))
}

/// Give every part a colour of its own, pairing equal candidates in the order of their designators.
fn settle<'a>(
    sides: &[Vec<Part<'a>>; 2],
    c: Colours<'a>,
    budget: &mut usize,
) -> Option<Colours<'a>> {
    let Some([from, to]) = c.shared().into_iter().next() else {
        return Some(c);
    };
    let i = from[0];
    for j in to {
        *budget = budget.checked_sub(1)?;
        let mut next = c.clone();
        let own = hash((next.parts[0][i], "paired", i));
        next.parts[0][i] = own;
        next.parts[1][j] = own;
        next.refine(sides);
        if next.balanced() {
            if let Some(done) = settle(sides, next, budget) {
                return Some(done);
            }
        }
    }
    None
}

/// A growing pairing of two channels that are not the same.
#[derive(Clone)]
struct Growth<'a> {
    of: Vec<Option<usize>>,
    taken: Vec<bool>,
    nets: BTreeMap<&'a str, &'a str>,
    back: BTreeMap<&'a str, &'a str>,
}

impl<'a> Growth<'a> {
    fn new(sides: &[Vec<Part<'a>>; 2]) -> Growth<'a> {
        Growth {
            of: vec![None; sides[0].len()],
            taken: vec![false; sides[1].len()],
            nets: BTreeMap::new(),
            back: BTreeMap::new(),
        }
    }

    /// How many pads of the pair are on nets already paired; `None` when the pair contradicts them.
    fn fits(&self, a: &Part<'a>, b: &Part<'a>) -> Option<usize> {
        if a.kind != b.kind || a.pads.len() != b.pads.len() {
            return None;
        }
        let mut known = 0;
        let mut own: Vec<(&str, &str)> = vec![];
        for ((pad, n), (other, m)) in a.pads.iter().zip(&b.pads) {
            if pad != other {
                return None;
            }
            match (self.nets.get(n), self.back.get(m)) {
                (Some(x), Some(y)) if x == m && y == n => known += 1,
                (None, None) => {
                    if own.iter().any(|(x, y)| (*x == *n) != (*y == *m)) {
                        return None;
                    }
                    own.push((*n, *m));
                }
                _ => return None,
            }
        }
        Some(known)
    }

    fn pair(&mut self, sides: &[Vec<Part<'a>>; 2], i: usize, j: usize) {
        self.of[i] = Some(j);
        self.taken[j] = true;
        for ((_, n), (_, m)) in sides[0][i].pads.iter().zip(&sides[1][j].pads) {
            self.nets.insert(*n, *m);
            self.back.insert(*m, *n);
        }
    }

    /// The best partners of each free part: its index, their score and who they are.
    fn wishes(&self, sides: &[Vec<Part<'a>>; 2]) -> Vec<(usize, usize, Vec<usize>)> {
        let mut out = vec![];
        for (i, a) in sides[0].iter().enumerate() {
            if self.of[i].is_some() {
                continue;
            }
            let (mut best, mut who) = (0, vec![]);
            for (j, b) in sides[1].iter().enumerate() {
                let score = match self.taken[j] {
                    true => None,
                    false => self.fits(a, b).filter(|s| *s > 0),
                };
                match score {
                    Some(s) if s > best => (best, who) = (s, vec![j]),
                    Some(s) if s == best => who.push(j),
                    _ => {}
                }
            }
            if !who.is_empty() {
                out.push((i, best, who));
            }
        }
        out.sort_by_key(|(i, score, _)| (std::cmp::Reverse(*score), *i));
        out
    }

    fn grow(&mut self, sides: &[Vec<Part<'a>>; 2]) {
        loop {
            let wishes = self.wishes(sides);
            let mut moved = false;
            for (i, score, who) in &wishes {
                // Partners on the same nets are as good as each other.
                if !parallel(&sides[1], who) {
                    continue;
                }
                let rivals: Vec<usize> = wishes
                    .iter()
                    .filter(|(_, s, w)| s == score && w.contains(&who[0]))
                    .map(|(k, ..)| *k)
                    .collect();
                if !parallel(&sides[0], &rivals) {
                    continue;
                }
                let free = who.iter().find(|j| !self.taken[**j]);
                let Some(&j) = free else { continue };
                if self.fits(&sides[0][*i], &sides[1][j]).is_some() {
                    self.pair(sides, *i, j);
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }

    fn count(&self) -> usize {
        self.of.iter().flatten().count()
    }
}

/// The largest agreement found between two channels that differ, and what is left over.
fn partial(p: &Project, sides: &[Vec<Part>; 2]) -> ChannelMatch {
    let start = Growth::new(sides);
    let mut seeds: Vec<(usize, usize, usize, usize)> = vec![];
    for (i, a) in sides[0].iter().enumerate() {
        let twins: Vec<usize> = (0..sides[1].len())
            .filter(|j| start.fits(a, &sides[1][*j]).is_some())
            .collect();
        let pads = usize::MAX - a.pads.len();
        seeds.extend(twins.iter().map(|j| (twins.len(), pads, i, *j)));
    }
    seeds.sort_unstable();
    let mut best = start.clone();
    for (_, _, i, j) in seeds.into_iter().take(SEEDS) {
        let mut g = start.clone();
        g.pair(sides, i, j);
        g.grow(sides);
        if g.count() > best.count() {
            best = g;
        }
        if best.count() == sides[0].len().min(sides[1].len()) {
            break;
        }
    }
    let mut parts = vec![];
    for (i, j) in best.of.iter().enumerate() {
        if let Some(j) = j {
            parts.push((sides[0][i].id.clone(), sides[1][*j].id.clone()));
        }
    }
    let free_a: Vec<&Part> = sides[0]
        .iter()
        .zip(&best.of)
        .filter(|(_, j)| j.is_none())
        .map(|(x, _)| x)
        .collect();
    let free_b: Vec<&Part> = sides[1]
        .iter()
        .zip(&best.taken)
        .filter(|(_, taken)| !**taken)
        .map(|(x, _)| x)
        .collect();
    ChannelMatch {
        nets: nets_of(p, &parts).unwrap_or_default(),
        parts,
        open: vec![],
        loose_source: loose(&free_a, &free_b, &best.nets, "target"),
        loose_target: loose(&free_b, &free_a, &best.back, "source"),
    }
}

fn loose(mine: &[&Part], others: &[&Part], nets: &BTreeMap<&str, &str>, side: &str) -> Vec<Loose> {
    let why = |x: &Part| {
        let mut nearest: Option<(Vec<String>, &str)> = None;
        for o in others.iter().filter(|o| o.kind == x.kind) {
            let differs = differences(x, o, nets);
            if nearest
                .as_ref()
                .is_none_or(|(d, _)| differs.len() < d.len())
            {
                nearest = Some((differs, o.refdes));
            }
        }
        match nearest {
            None => format!("the {side} has no other {} left", x.kind),
            Some((d, who)) if d.is_empty() => {
                format!("{who} of the {side} fits, and so does another part; the circuit does not say which")
            }
            Some((d, who)) => {
                let more = d.len().saturating_sub(PADS);
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                let first = d[..d.len().min(PADS)].join(", ");
                format!("the nearest part of the {side}, {who}, is connected differently: {first}{more}")
            }
        }
    };
    mine.iter()
        .map(|x| Loose {
            refdes: x.refdes.into(),
            component_id: x.kind.into(),
            why: why(x),
        })
        .collect()
}

/// The pads of `o` that are not on the net the pads of `x` ask for.
fn differences(x: &Part, o: &Part, nets: &BTreeMap<&str, &str>) -> Vec<String> {
    let a: BTreeMap<&str, &str> = x.pads.iter().copied().collect();
    let b: BTreeMap<&str, &str> = o.pads.iter().copied().collect();
    let pads: BTreeSet<&&str> = a.keys().chain(b.keys()).collect();
    let mut out = vec![];
    for pad in pads {
        let is = b.get(*pad).copied().unwrap_or("no net");
        match a.get(*pad) {
            None => out.push(format!("pad {pad} is on {is}, not open")),
            Some(n) => match nets.get(n) {
                Some(m) if *m != is => out.push(format!("pad {pad} is on {is}, not {m}")),
                None if is == "no net" => out.push(format!("pad {pad} is open")),
                _ => {}
            },
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{FootprintInstance, Point, Rotation, Side};

    /// Parts as `designator component pad=net ...`, one per line.
    fn project(text: &str) -> Project {
        let mut p = Project::new("channels");
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut words = line.split_whitespace();
            let refdes = words.next().unwrap().to_string();
            let component_id = words.next().unwrap().to_string();
            let pads = words.map(|w| w.split_once('=').unwrap());
            let fp = FootprintInstance {
                id: format!("fp_{refdes}"),
                symbol_id: format!("sym_{refdes}"),
                component_id,
                refdes,
                position: Point::new(0, 0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: pads.map(|(a, b)| (a.into(), b.into())).collect(),
                locked: false,
            };
            p.pcb.footprints.insert(fp.id.clone(), fp);
        }
        p
    }

    fn ids(names: &str) -> Vec<Id> {
        names.split(' ').map(|n| format!("fp_{n}")).collect()
    }

    fn paired(m: &ChannelMatch) -> Vec<String> {
        let name = |id: &Id| id.trim_start_matches("fp_").to_string();
        let mut all: Vec<String> = m
            .parts
            .iter()
            .map(|(a, b)| format!("{}-{}", name(a), name(b)))
            .collect();
        all.sort();
        all
    }

    const TWO: &str = "
        U1 AMP 1=O1 2=N1 3=I1 4=GND 8=VCC
        R1 R 1=N1 2=O1
        R2 R 1=GND 2=N1
        C1 C 1=VCC 2=GND
        U7 AMP 1=OUTB 2=FB 3=SENSE 4=GND 8=VCC
        R33 R 1=FB 2=OUTB
        R12 R 1=GND 2=FB
        C40 C 1=VCC 2=GND
    ";

    #[test]
    fn channels_pair_by_circuit_and_not_by_number() {
        let p = project(TWO);
        let m = derive(&p, &ids("U1 R1 R2 C1"), &ids("R12 R33 C40 U7"));
        assert!(m.is_certain(), "{m:?}");
        assert_eq!(paired(&m), ["C1-C40", "R1-R33", "R2-R12", "U1-U7"]);
        assert_eq!(m.nets["N1"], "FB");
        assert_eq!(m.nets["GND"], "GND");
        assert_eq!(m.nets.len(), 5);
    }

    #[test]
    fn stages_in_a_chain_share_a_net_that_is_not_the_same_net() {
        // The output of the first stage is the input of the second.
        let p = project(
            "R1 R 1=A 2=B
             C1 C 1=B 2=GND
             R2 R 1=B 2=D
             C2 C 1=D 2=GND",
        );
        let m = derive(&p, &ids("R1 C1"), &ids("R2 C2"));
        assert!(m.is_certain(), "{m:?}");
        assert_eq!((m.nets["A"].as_str(), m.nets["B"].as_str()), ("B", "D"));
    }

    #[test]
    fn an_extra_part_is_named_and_the_rest_still_pairs() {
        let p = project(&format!("{TWO}\n R99 R 1=SENSE 2=GND"));
        let m = derive(&p, &ids("U1 R1 R2 C1"), &ids("R12 R33 R99 C40 U7"));
        assert!(!m.is_complete());
        assert_eq!(paired(&m), ["C1-C40", "R1-R33", "R2-R12", "U1-U7"]);
        assert!(m.loose_source.is_empty(), "{m:?}");
        assert_eq!(m.loose_target.len(), 1);
        assert_eq!(m.loose_target[0].refdes, "R99");
        assert!(
            m.loose_target[0].why.contains("no other R left"),
            "{:?}",
            m.loose_target
        );
    }

    #[test]
    fn a_resistor_drawn_the_other_way_round_is_not_the_same() {
        let p = project(&TWO.replace("1=FB 2=OUTB", "1=OUTB 2=FB"));
        let m = derive(&p, &ids("U1 R1 R2 C1"), &ids("R12 R33 C40 U7"));
        let source: Vec<&str> = m.loose_source.iter().map(|l| l.refdes.as_str()).collect();
        assert_eq!(source, ["R1"], "{m:?}");
        assert!(m.loose_source[0].why.contains("R33"), "{m:?}");
        assert!(m.loose_source[0].why.contains("pad 1 is on OUTB, not FB"));
    }

    #[test]
    fn parts_in_parallel_are_equal_and_other_choices_stay_open() {
        // Two capacitors in parallel: either will do.
        let p = project(
            "C1 C 1=VCC 2=GND
             C2 C 1=VCC 2=GND
             C3 C 1=VCC 2=GND
             C4 C 1=VCC 2=GND",
        );
        let m = derive(&p, &ids("C1 C2"), &ids("C3 C4"));
        assert!(m.is_certain(), "{m:?}");
        assert_eq!(paired(&m), ["C1-C3", "C2-C4"]);
        // Two equal branches that end in the channel: the same circuit either way.
        let branches = "R1 R 1=GND 2=A
             R2 R 1=GND 2=B
             R3 R 1=GND 2=X
             R4 R 1=GND 2=Y";
        let m = derive(&project(branches), &ids("R1 R2"), &ids("R3 R4"));
        assert!(m.is_certain(), "{m:?}");
        assert_eq!(paired(&m), ["R1-R3", "R2-R4"]);
        // On nets that lead elsewhere nothing here says which is which.
        let p = project(&format!("{branches}\n J1 J 1=A 2=B 3=X 4=Y"));
        let m = derive(&p, &ids("R1 R2"), &ids("R3 R4"));
        assert!(m.is_complete() && !m.is_certain(), "{m:?}");
        assert_eq!(m.open[0].source, ["R1", "R2"]);
        assert_eq!(m.open[0].target, ["R3", "R4"]);
        // A pairing that is given is held against the circuit.
        let pair = |a: &str, b: &str| (format!("fp_{a}"), format!("fp_{b}"));
        let nets = nets_of(&p, &[pair("R1", "R4"), pair("R2", "R3")]).unwrap();
        assert_eq!((nets["A"].as_str(), nets["B"].as_str()), ("Y", "X"));
        assert!(nets_of(&project(TWO), &[pair("R1", "R33"), pair("R2", "R33")]).is_err());
    }
}
