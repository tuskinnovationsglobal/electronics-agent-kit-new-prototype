//! Automatic placement (the `AutoPlace` command, ADR-0081): a constructive pass that follows the
//! order a layout engineer works in, then a bounded local search that shortens the connections
//! without breaking a hard rule.
//!
//! 1. Mounting holes in the corners; modules with an on-board antenna, connectors and switches on
//!    the board edge, mating face or antenna end outward.
//! 2. ICs by signal flow: regulators first, then whatever connects most to the parts placed so far.
//! 3. Supporting parts tightly at the pin they serve (`placement_intel::plan`).
//! 4. The rest by connectivity.
//!
//! Hard rules: courtyards never overlap, parts stay inside the board edge clearance (a connector
//! overhangs by its own rule, with its pads inside), off cut-outs, component keep-outs and antenna
//! keep-outs. Locked parts never move. Parts that do not fit are reported, not forced.
//!
//! Costs are integers and parts are ordered by reference designator, so the same board always
//! places the same way: there is no random step.

use crate::placement_intel::{self as intel, Facing, Role};
use crate::silk;
use eak_core::geom::{
    mm, point_in_polygon, point_polygon_boundary_distance, polygon_area2, segments_intersect,
};
use eak_core::{
    ComponentDef, CopperLayer, Id, Nm, PadKind, Point, Project, Rect, RegionObject, Rotation, Side,
};
use std::collections::BTreeMap;

const MM: Nm = 1_000_000;
const ROTATIONS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
/// Courtyard gap around a supporting part (smaller than between other parts, to keep loops short).
const TIGHT_GAP: Nm = 200_000;
/// Position step of a supporting part around the pin it serves.
const FINE_STEP: Nm = 100_000;
/// Below this gap between two larger parts the routing channel gets a cost.
const CHANNEL: Nm = MM;
/// A surface-mount IC with at least this many signals needs room around it for its fan-out.
const DENSE_SIGNALS: usize = 12;
/// Most room asked for around such an IC.
const MAX_FANOUT: Nm = 5 * MM;
/// Gap wanted between such an IC and a small part: with the courtyard margins, a via fits between
/// their pads.
const VIA_GAP: Nm = 700_000;
/// Gap a sensor keeps from a voltage regulator, and from a processor or radio module: their heat
/// reads as ambient temperature.
const HEAT_GAP: Nm = 10 * MM;
const WARM_GAP: Nm = 5 * MM;
/// Cost of standing where the router may not bring a track or via.
const UNREACHABLE: Cost = 300 * MM;
/// Free width wanted beside an IC where its supporting parts will stand.
const ESCAPE: Nm = 2_500_000;
/// Most improvement passes, and most trial moves over all of them.
const MAX_PASSES: usize = 6;
const MAX_TRIALS: usize = 300_000;

/// One unit of cost is 0.1 nm of signal connection length.
type Cost = i64;

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Position grid of ICs and other larger parts. Supporting parts and edge parts use the
    /// position their rule asks for.
    pub grid: Nm,
    /// Smallest courtyard gap between larger parts.
    pub spacing: Nm,
    /// Keep every part whose origin is already on the board; place only the others.
    pub only_unplaced: bool,
    /// Allow surface-mount passives on the bottom side.
    pub bottom_passives: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            grid: 500_000,
            spacing: 300_000,
            only_unplaced: false,
            bottom_passives: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub footprint_id: Id,
    pub position: Point,
    pub rotation: Rotation,
    pub side: Side,
}

#[derive(Debug, Clone, Default)]
pub struct Placement {
    pub moves: Vec<Move>,
    pub unplaced: Vec<(Id, String)>,
}

/// Where a part stands.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seat {
    at: Point,
    rot: Rotation,
    side: Side,
}

struct Pin {
    at: Point,
    size: Point,
    net: Option<usize>,
}

/// A supporting part's own pin and the pin it must stay close to.
struct Link {
    own: usize,
    part: usize,
    pin: usize,
    weight: Cost,
}

struct Part<'a> {
    id: &'a str,
    refdes: &'a str,
    def: &'a ComponentDef,
    role: Role,
    half: Point,
    pins: Vec<Pin>,
    nets: Vec<usize>,
    through_hole: bool,
    /// Room wanted around the part for its fan-out (0 unless it is a dense IC).
    fanout: Nm,
    /// Measures its surroundings, so it stays away from warm parts.
    sensor: bool,
    /// Gap a sensor keeps from this part (0 for a cool one).
    warm: Nm,
    /// Signal nets that leave the part.
    signals: usize,
    fixed: bool,
    side: Side,
    facing: Option<Facing>,
    links: Vec<Link>,
    /// Supply pins of other ICs on the rail a bypass capacitor decouples.
    rivals: Vec<(usize, usize)>,
}

impl Part<'_> {
    fn rect(&self, s: Seat) -> Rect {
        let (w, h) = s.rot.apply_size(self.half.x * 2, self.half.y * 2);
        Rect::centered(s.at, w, h)
    }

    /// The courtyard, widened to the screw-head keep-out for a mounting hole.
    fn body(&self, s: Seat) -> Rect {
        let r = self.rect(s);
        if self.role == Role::MountingHole {
            let d = mm(intel::MOUNT_HOLE_KEEPOUT_MM * 2.0);
            r.union(&Rect::centered(s.at, d, d))
        } else {
            r
        }
    }

    fn pin_at(&self, pin: usize, s: Seat) -> Point {
        s.at.plus(intel::turned(self.pins[pin].at, s.rot, s.side))
    }

    fn supports(&self) -> bool {
        !self.links.is_empty()
    }

    fn on_edge(&self) -> bool {
        matches!(
            self.role,
            Role::Connector | Role::AntennaModule | Role::Switch
        )
    }

    /// May go to the bottom side when the caller allows it.
    fn small_passive(&self) -> bool {
        !self.through_hole
            && matches!(
                self.role,
                Role::Passive | Role::DecouplingCapacitor | Role::CrystalLoadCapacitor
            )
    }

    /// Where the courtyard outline, pin-1 dot and reference text of the legend reach
    /// (`silk::raw_legend`: the text always stands above the turned courtyard).
    fn legend(&self, s: Seat) -> Rect {
        let r = self.rect(s);
        let half_text = silk::text_width(self.refdes, silk::TEXT_HEIGHT) / 2 + silk::LINE_WIDTH;
        let ink = silk::LINE_WIDTH / 2;
        let dot = silk::PIN1_DOT + silk::PIN1_DOT / 2;
        Rect {
            min: Point::new((r.min.x - dot).min(s.at.x - half_text), r.min.y - ink),
            max: Point::new(
                (r.max.x + ink).max(s.at.x + half_text),
                r.max.y + silk::TEXT_GAP + silk::TEXT_HEIGHT + ink,
            ),
        }
    }
}

/// A straight horizontal or vertical board edge.
struct Edge {
    a: Point,
    b: Point,
    outward: Point,
}

/// A track or via that parts must stay off when the rest of the board is kept.
struct Copper {
    a: Point,
    b: Point,
    reach: Nm,
    top: bool,
    bottom: bool,
}

struct Model<'a> {
    p: &'a Project,
    opt: &'a Options,
    parts: Vec<Part<'a>>,
    /// Weight and pins (part, pin) of every net.
    nets: Vec<(Cost, Vec<(usize, usize)>)>,
    /// Parts that follow each part: those whose first link points at it.
    followers: Vec<Vec<usize>>,
    /// Parts whose link cost depends on each part.
    dependents: Vec<Vec<usize>>,
    outline: Vec<Point>,
    bb: Rect,
    /// The outline is its bounding box.
    boxed: bool,
    edges: Vec<Edge>,
    copper: Vec<Copper>,
    /// Cut-outs and track keep-outs, which connections must go around.
    walls: Vec<Rect>,
    spread: Cost,
}

#[derive(Clone)]
struct State {
    seats: Vec<Option<Seat>>,
    /// Antenna keep-out margin in force per part (antenna modules only).
    margin: Vec<Nm>,
}

fn length(a: Point, b: Point) -> Cost {
    a.dist(b).round() as Cost
}

fn rect_corners(r: &Rect) -> [Point; 4] {
    [
        r.min,
        Point::new(r.max.x, r.min.y),
        r.max,
        Point::new(r.min.x, r.max.y),
    ]
}

/// Whether segment `a`-`b` touches `r`.
fn segment_hits(a: Point, b: Point, r: &Rect) -> bool {
    let c = rect_corners(r);
    let crosses = |i: usize| segments_intersect(a, b, c[i], c[(i + 1) % 4]);
    r.contains(a) || r.contains(b) || (0..4).any(crosses)
}

pub(crate) fn rect_clear_of_polygon(r: &Rect, poly: &[Point], clearance: Nm) -> bool {
    if poly.len() < 3 {
        return true;
    }
    let inf = r.inflate(clearance);
    let n = poly.len();
    let corners = rect_corners(&inf);
    !corners.iter().any(|c| point_in_polygon(*c, poly))
        && (0..n).all(|i| !segment_hits(poly[i], poly[(i + 1) % n], &inf))
}

pub(crate) fn rect_inside(r: &Rect, outline: &[Point], clearance: Nm) -> bool {
    // A notch may reach into the part without touching a corner.
    let notched = outline
        .iter()
        .any(|v| v.x > r.min.x && v.x < r.max.x && v.y > r.min.y && v.y < r.max.y);
    let far = |c: &Point| point_polygon_boundary_distance(*c, outline) >= clearance as f64;
    let corners = rect_corners(r);
    !notched
        && corners
            .iter()
            .all(|c| point_in_polygon(*c, outline) && far(c))
}

/// Gap between two rectangles (0 when they touch or overlap).
fn rect_gap(a: &Rect, b: &Rect) -> Nm {
    let dx = (a.min.x - b.max.x).max(b.min.x - a.max.x);
    let dy = (a.min.y - b.max.y).max(b.min.y - a.max.y);
    dx.max(dy).max(0)
}

fn kept_copper(p: &Project) -> Vec<Copper> {
    let clearance = p.constraints.min_clearance;
    let mut out = vec![];
    for t in p.pcb.tracks.values() {
        for w in t.path().windows(2) {
            out.push(Copper {
                a: w[0],
                b: w[1],
                reach: t.width / 2 + clearance,
                top: t.layer == CopperLayer::Top,
                bottom: t.layer == CopperLayer::Bottom,
            });
        }
    }
    for v in p.pcb.vias.values() {
        out.push(Copper {
            a: v.position,
            b: v.position,
            reach: v.diameter / 2 + clearance,
            top: true,
            bottom: true,
        });
    }
    out
}

fn straight_edges(outline: &[Point]) -> Vec<Edge> {
    let ccw = polygon_area2(outline) > 0;
    let n = outline.len();
    let mut out = vec![];
    for i in 0..n {
        let (a, b) = (outline[i], outline[(i + 1) % n]);
        let d = b.minus(a);
        if (d.x != 0 && d.y != 0) || d.x.abs() + d.y.abs() < 3 * MM {
            continue;
        }
        let u = Point::new(d.x.signum(), d.y.signum());
        let outward = if ccw {
            Point::new(u.y, -u.x)
        } else {
            Point::new(-u.y, u.x)
        };
        out.push(Edge { a, b, outward });
    }
    out
}

impl<'a> Model<'a> {
    fn new(p: &'a Project, opt: &'a Options, outline: Vec<Point>, bb: Rect) -> Model<'a> {
        let plan = intel::plan(p);
        let mut fps: Vec<_> = p.pcb.footprints.values().collect();
        fps.sort_by(|a, b| (&a.refdes, &a.id).cmp(&(&b.refdes, &b.id)));
        let mut net_ids: BTreeMap<&str, usize> = BTreeMap::new();
        let mut nets: Vec<(Cost, Vec<(usize, usize)>)> = vec![];
        let mut parts: Vec<Part> = vec![];
        let mut index: BTreeMap<&str, usize> = BTreeMap::new();
        for fp in fps {
            let Some(def) = p.library.get(&fp.component_id) else {
                continue;
            };
            let role = plan.role(&fp.id);
            let me = parts.len();
            let category = def.category.to_ascii_lowercase();
            let sensor = role == Role::Ic && category.contains("sensor");
            let warm = match role {
                _ if sensor => 0,
                Role::Ic if intel::is_regulator(def) => HEAT_GAP,
                Role::Ic if category.contains("mcu") => WARM_GAP,
                Role::AntennaModule => WARM_GAP,
                _ => 0,
            };
            index.insert(fp.id.as_str(), me);
            let mut pins = vec![];
            let mut mine = vec![];
            for (k, pad) in def.footprint.pads.iter().enumerate() {
                let name = fp.pad_nets.get(&pad.number).filter(|n| !n.is_empty());
                let net = name.map(|name| {
                    *net_ids.entry(name.as_str()).or_insert_with(|| {
                        // Ground joins through a pour, rails partly so: signals weigh most.
                        let weight = if intel::is_ground(name) {
                            1
                        } else if intel::is_power(name) {
                            5
                        } else {
                            10
                        };
                        nets.push((weight, vec![]));
                        nets.len() - 1
                    })
                });
                if let Some(net) = net {
                    nets[net].1.push((me, k));
                    mine.push(net);
                }
                pins.push(Pin {
                    at: pad.position,
                    size: Point::new(pad.size_x, pad.size_y),
                    net,
                });
            }
            mine.sort_unstable();
            mine.dedup();
            let on_board = point_in_polygon(fp.position, &outline);
            parts.push(Part {
                id: &fp.id,
                refdes: &fp.refdes,
                def,
                role,
                half: Point::new(
                    def.footprint.courtyard_half_w,
                    def.footprint.courtyard_half_h,
                ),
                through_hole: def.footprint.pads.iter().any(|x| x.kind == PadKind::Tht),
                pins,
                nets: mine,
                fanout: 0,
                sensor,
                warm,
                signals: 0,
                fixed: fp.locked || (opt.only_unplaced && on_board),
                side: fp.side,
                facing: intel::facing(role, def, p.constraints.board_edge_clearance),
                links: vec![],
                rivals: vec![],
            });
        }

        // A dense IC needs a channel as wide as the tracks that leave one of its sides.
        let class = &p.constraints.default_class;
        for (i, part) in parts.iter_mut().enumerate() {
            let leaves = |n: &&usize| {
                let (weight, pins) = &nets[**n];
                *weight == 10 && pins.iter().any(|(j, _)| *j != i)
            };
            part.signals = part.nets.iter().filter(leaves).count();
            let dense = part.signals >= DENSE_SIGNALS && !part.through_hole;
            if dense && part.role == Role::Ic {
                let per_side = part.signals.div_ceil(4) as Nm;
                let tracks = per_side * (class.track_width + class.clearance);
                part.fanout = (CHANNEL + tracks).min(MAX_FANOUT);
            }
        }

        // Links from the supporting parts to the pins they serve.
        let pin_of = |parts: &[Part], part: usize, pad: &str| {
            let pads = &parts[part].def.footprint.pads;
            pads.iter().position(|x| x.number == pad)
        };
        for (id, targets) in &plan.anchors {
            let Some(&me) = index.get(id.as_str()) else {
                continue;
            };
            let role = parts[me].role;
            let total = match role {
                Role::DecouplingCapacitor => 50,
                Role::CrystalLoadCapacitor | Role::Crystal | Role::Protection => 40,
                _ => 15,
            };
            let weight = (total / targets.len().max(1) as Cost).max(5);
            let mut links = vec![];
            for t in targets {
                let Some(&part) = index.get(t.footprint_id.as_str()) else {
                    continue;
                };
                let own = pin_of(&parts, me, &t.own_pad);
                if let (Some(own), Some(pin)) = (own, pin_of(&parts, part, &t.pad)) {
                    links.push(Link {
                        own,
                        part,
                        pin,
                        weight,
                    });
                }
            }
            if role == Role::DecouplingCapacitor && !links.is_empty() {
                // The return path: the capacitor's ground pin to the IC ground pin nearest to
                // the supply pin.
                let (ic, supply) = (links[0].part, links[0].pin);
                let ground = |pin: &Pin| pin.net.is_some_and(|n| nets[n].0 == 1);
                let from = parts[ic].pins[supply].at;
                let near = (0..parts[ic].pins.len())
                    .filter(|k| ground(&parts[ic].pins[*k]))
                    .min_by_key(|k| length(from, parts[ic].pins[*k].at));
                let own = parts[me].pins.iter().position(ground);
                if let (Some(own), Some(pin)) = (own, near) {
                    links.push(Link {
                        own,
                        part: ic,
                        pin,
                        weight: 10,
                    });
                }
                let rail = p.pcb.footprints[id].pad_nets.get(&targets[0].own_pad);
                if let Some(rail) = rail {
                    let pads = intel::rival_pads(p, &plan, &targets[0].footprint_id, rail);
                    let mut rivals = vec![];
                    for (other, pad) in pads {
                        if let Some(&part) = index.get(other.as_str()) {
                            rivals.extend(pin_of(&parts, part, &pad).map(|pin| (part, pin)));
                        }
                    }
                    parts[me].rivals = rivals;
                }
            }
            parts[me].links = links;
        }
        let mut followers = vec![vec![]; parts.len()];
        let mut dependents = vec![vec![]; parts.len()];
        for (i, part) in parts.iter().enumerate() {
            if let Some(first) = part.links.first() {
                followers[first.part].push(i);
            }
            let on = part.links.iter().map(|l| l.part);
            for other in on.chain(part.rivals.iter().map(|r| r.0)) {
                if !dependents[other].contains(&i) {
                    dependents[other].push(i);
                }
            }
        }
        // The heaviest link sits first at its pin.
        for list in &mut followers {
            list.sort_by_key(|i| (std::cmp::Reverse(parts[*i].links[0].weight), *i));
        }

        let square_mm = |w: Nm, h: Nm| (w as f64 / 1e6) * (h as f64 / 1e6);
        let used: f64 = parts
            .iter()
            .map(|x| square_mm(x.half.x * 2, x.half.y * 2))
            .sum();
        let board = polygon_area2(&outline).unsigned_abs() as f64 / 2e12;
        // Parts spread more the fuller the board is; a sparse board keeps short connections.
        let fill = (used / board.max(1.0)).min(1.0);
        let spread = (60.0 * fill * 1e7).round() as Cost;
        let boxed = outline.len() == 4
            && outline.iter().all(|v| {
                (v.x == bb.min.x || v.x == bb.max.x) && (v.y == bb.min.y || v.y == bb.max.y)
            })
            && polygon_area2(&outline).unsigned_abs()
                == 2 * bb.width().unsigned_abs() as u128 * bb.height().unsigned_abs() as u128;
        let copper = if opt.only_unplaced {
            kept_copper(p)
        } else {
            vec![]
        };
        let cutouts = p.pcb.cutouts.values().map(|c| &c.outline);
        let no_tracks = p.pcb.regions.values();
        let no_tracks = no_tracks.filter(|x| x.forbids(RegionObject::Tracks));
        let walls = cutouts
            .chain(no_tracks.map(|x| &x.outline))
            .filter_map(|o| Rect::from_points(o))
            .collect();
        Model {
            edges: straight_edges(&outline),
            p,
            opt,
            parts,
            nets,
            followers,
            dependents,
            outline,
            bb,
            boxed,
            copper,
            walls,
            spread,
        }
    }

    // ------------------------------------------------------------ hard rules

    fn inside(&self, r: &Rect, clearance: Nm) -> bool {
        if self.boxed {
            r.min.x >= self.bb.min.x + clearance
                && r.min.y >= self.bb.min.y + clearance
                && r.max.x <= self.bb.max.x - clearance
                && r.max.y <= self.bb.max.y - clearance
        } else {
            rect_inside(r, &self.outline, clearance)
        }
    }

    fn pin_rect(&self, i: usize, pin: usize, s: Seat) -> Rect {
        let part = &self.parts[i];
        let size = part.pins[pin].size;
        let (w, h) = s.rot.apply_size(size.x, size.y);
        Rect::centered(part.pin_at(pin, s), w, h)
    }

    fn fits_board(&self, i: usize, s: Seat) -> bool {
        let part = &self.parts[i];
        let clearance = self.p.constraints.board_edge_clearance;
        let r = part.rect(s);
        let on_board = if let Some(f) = part.facing {
            // The courtyard may stand over the edge on its outward side only, its pads never.
            let dir = intel::turned(f.dir, s.rot, s.side);
            let depth = if dir.x != 0 { r.width() } else { r.height() };
            let over = (depth / 2 - f.edge_offset).max(0);
            let on = Rect {
                min: Point::new(
                    r.min.x + over * (-dir.x).max(0),
                    r.min.y + over * (-dir.y).max(0),
                ),
                max: Point::new(r.max.x - over * dir.x.max(0), r.max.y - over * dir.y.max(0)),
            };
            self.inside(&on, 0)
                && (0..part.pins.len()).all(|k| self.inside(&self.pin_rect(i, k, s), clearance))
        } else {
            self.inside(&r, clearance) && self.inside(&part.legend(s), clearance)
        };
        if !on_board {
            return false;
        }
        let pcb = &self.p.pcb;
        if pcb
            .cutouts
            .values()
            .any(|c| !rect_clear_of_polygon(&r, &c.outline, clearance))
        {
            return false;
        }
        let banned = pcb.regions.values().any(|reg| {
            reg.forbids(RegionObject::Components)
                && reg.applies_to(s.side.copper())
                && !rect_clear_of_polygon(&r, &reg.outline, 0)
        });
        !banned
            && !self.copper.iter().any(|c| {
                let same_side = match s.side {
                    Side::Top => c.top,
                    Side::Bottom => c.bottom,
                };
                (part.through_hole || same_side) && segment_hits(c.a, c.b, &r.inflate(c.reach))
            })
    }

    fn keepout(&self, i: usize, s: Seat, margin: Nm) -> Option<Rect> {
        let part = &self.parts[i];
        if part.role != Role::AntennaModule {
            return None;
        }
        intel::antenna_keepout(part.def, s.at, s.rot, s.side, margin)
    }

    /// Every hard rule for part `i` at `s`, against the board and all other seated parts.
    fn legal(&self, st: &State, i: usize, s: Seat) -> bool {
        if !self.fits_board(i, s) {
            return false;
        }
        let part = &self.parts[i];
        let (r, body) = (part.rect(s), part.body(s));
        let mine = self.keepout(i, s, st.margin[i]);
        for (j, other) in self.parts.iter().enumerate() {
            let Some(o) = st.seats[j].filter(|_| j != i) else {
                continue;
            };
            if part.through_hole || other.through_hole || s.side == o.side {
                let gap = if part.supports() || other.supports() {
                    TIGHT_GAP.min(self.opt.spacing)
                } else {
                    self.opt.spacing
                };
                if other.body(o).inflate(gap).intersects(&body) {
                    return false;
                }
            }
            if self
                .keepout(j, o, st.margin[j])
                .is_some_and(|k| k.intersects(&r))
                || mine.is_some_and(|k| k.intersects(&other.rect(o)))
            {
                return false;
            }
        }
        true
    }

    // ------------------------------------------------------------ cost

    /// Weighted half-perimeter length of net `n` over its seated pins.
    fn net_cost(&self, st: &State, n: usize) -> Cost {
        let (weight, pins) = &self.nets[n];
        let mut bb: Option<Rect> = None;
        for (i, k) in pins {
            let Some(s) = st.seats[*i] else { continue };
            let at = self.parts[*i].pin_at(*k, s);
            let one = Rect { min: at, max: at };
            bb = Some(bb.map_or(one, |b| b.union(&one)));
        }
        bb.map_or(0, |b| (b.width() + b.height()) * weight)
    }

    fn link_cost(&self, st: &State, i: usize) -> Cost {
        let part = &self.parts[i];
        let Some(s) = st.seats[i] else { return 0 };
        let mut cost = 0;
        for l in &part.links {
            if let Some(o) = st.seats[l.part] {
                let to = self.parts[l.part].pin_at(l.pin, o);
                cost += length(part.pin_at(l.own, s), to) * l.weight;
            }
        }
        // A bypass capacitor must not stand nearer to another IC of its rail.
        if let Some(l) = part.links.first() {
            if let Some(o) = st.seats[l.part] {
                let own = part.pin_at(l.own, s);
                let near = length(own, self.parts[l.part].pin_at(l.pin, o));
                for (j, k) in &part.rivals {
                    let closer = st.seats[*j]
                        .is_some_and(|q| length(own, self.parts[*j].pin_at(*k, q)) < near);
                    if closer {
                        cost += 300 * MM;
                    }
                }
            }
        }
        cost
    }

    /// Cost of the routing room missing between part `i` and the parts, cut-outs, keep-outs and
    /// board edges around it.
    fn channel_cost(&self, st: &State, i: usize, s: Seat) -> Cost {
        let part = &self.parts[i];
        let r = part.rect(s);
        let mut cost = 0;
        for (j, other) in self.parts.iter().enumerate() {
            let Some(o) = st.seats[j].filter(|_| j != i) else {
                continue;
            };
            let gap = rect_gap(&r, &other.rect(o));
            let cool = match (part.sensor, other.sensor) {
                (true, _) => other.warm,
                (_, true) => part.warm,
                _ => 0,
            };
            cost += (cool - gap).max(0) * 40;
            let dense = part.fanout.max(other.fanout);
            let (want, rate) = if !part.supports() && !other.supports() {
                // More than the connections of the dense part can pull.
                let signals = |x: &Part| if x.fanout > 0 { x.signals } else { 0 };
                let most = signals(part).max(signals(other)) as Cost;
                (CHANNEL.max(dense), 20 + 20 * most)
            } else if dense > 0 && (s.side == o.side || part.through_hole || other.through_hole) {
                (VIA_GAP, 100)
            } else {
                continue;
            };
            cost += (want - gap).max(0) * rate;
        }
        let want = CHANNEL.max(part.fanout);
        let rate = if part.fanout > 0 {
            20 + 20 * part.signals as Cost
        } else {
            20
        };
        for w in &self.walls {
            cost += (want - rect_gap(&r, w)).max(0) * rate;
        }
        if part.fanout > 0 {
            let bb = &self.bb;
            let to_side = (r.min.x - bb.min.x).min(bb.max.x - r.max.x);
            let to_end = (r.min.y - bb.min.y).min(bb.max.y - r.max.y);
            cost += (want - to_side.min(to_end)).clamp(0, want) * rate;
        }
        for reg in self.p.pcb.regions.values() {
            let shut = reg.forbids(RegionObject::Tracks)
                || (part.fanout > 0 && reg.forbids(RegionObject::Vias));
            if shut
                && (part.through_hole || reg.applies_to(s.side.copper()))
                && !rect_clear_of_polygon(&r, &reg.outline, 0)
            {
                cost += UNREACHABLE;
            }
        }
        cost
    }

    /// Preferences of one part that are not connections: orientation, edge position, routing
    /// channels to its neighbours.
    fn bias(&self, st: &State, i: usize) -> Cost {
        let part = &self.parts[i];
        let Some(s) = st.seats[i].filter(|_| !part.fixed) else {
            return 0;
        };
        // Pin 1 stays where the library draws it unless turning the part pays.
        let mut cost = match s.rot {
            Rotation::R0 => 0,
            Rotation::R90 | Rotation::R270 => 3 * MM,
            Rotation::R180 => 5 * MM,
        };
        if s.side != part.side {
            cost += 30 * MM;
        }
        let c = self.bb.center();
        let off = s.at.minus(c);
        if part.on_edge() {
            // Towards the middle of its edge, and away from the other edge parts.
            cost += off.x.abs().min(off.y.abs());
        } else if part.role == Role::Indicator {
            let to_side = self.bb.width() / 2 - off.x.abs();
            let to_end = self.bb.height() / 2 - off.y.abs();
            cost += to_side.min(to_end).max(0) * 3;
        } else {
            cost += (off.x.abs() + off.y.abs()) / 10;
        }
        cost += self.channel_cost(st, i, s);
        if part.supports() || !part.on_edge() {
            return cost;
        }
        for (j, other) in self.parts.iter().enumerate() {
            let Some(o) = st.seats[j].filter(|_| j != i && !other.supports()) else {
                continue;
            };
            if other.on_edge() {
                cost += (15 * MM - s.at.dist(o.at).round() as Nm).max(0) * 5;
            }
        }
        cost
    }

    /// How unevenly the courtyards fill a 3 x 3 split of the board.
    fn spread_cost(&self, st: &State) -> Cost {
        let (w, h) = (self.bb.width() / 3, self.bb.height() / 3);
        if w <= 0 || h <= 0 {
            return 0;
        }
        let bin = w as f64 * h as f64;
        let mut fill = [0i64; 9];
        for (part, s) in self.parts.iter().zip(&st.seats) {
            let Some(s) = s else { continue };
            let r = part.rect(*s);
            for (k, f) in fill.iter_mut().enumerate() {
                let x = self.bb.min.x + w * (k % 3) as Nm;
                let y = self.bb.min.y + h * (k / 3) as Nm;
                let dx = r.max.x.min(x + w) - r.min.x.max(x);
                let dy = r.max.y.min(y + h) - r.min.y.max(y);
                if dx > 0 && dy > 0 {
                    *f += (dx as f64 * dy as f64 / bin * 1000.0).round() as i64;
                }
            }
        }
        let mean = fill.iter().sum::<i64>() / 9;
        let uneven: i64 = fill.iter().map(|f| (f - mean) * (f - mean)).sum();
        uneven * (self.spread / 1000) / 1000
    }

    /// The part of the total cost that depends on the parts of `set`.
    fn cost(&self, st: &State, set: &[usize]) -> Cost {
        let mut nets: Vec<usize> = vec![];
        let mut linked: Vec<usize> = set.to_vec();
        for i in set {
            nets.extend(&self.parts[*i].nets);
            linked.extend(&self.dependents[*i]);
        }
        nets.sort_unstable();
        nets.dedup();
        linked.sort_unstable();
        linked.dedup();
        nets.iter().map(|n| self.net_cost(st, *n)).sum::<Cost>()
            + linked.iter().map(|i| self.link_cost(st, *i)).sum::<Cost>()
            + set.iter().map(|i| self.bias(st, *i)).sum::<Cost>()
            + self.spread_cost(st)
    }

    /// Cost with part `i` at `s`.
    fn trial(&self, st: &mut State, i: usize, s: Seat) -> Cost {
        let old = st.seats[i].replace(s);
        let c = self.cost(st, &[i]);
        st.seats[i] = old;
        c
    }

    // ------------------------------------------------------------ constructive pass

    /// Positions of an edge part along every straight board edge, each with its outward side (or,
    /// without one, its long side) on the edge.
    fn edge_seats(&self, i: usize) -> Vec<Seat> {
        let part = &self.parts[i];
        let clearance = self.p.constraints.board_edge_clearance;
        let origin = Point::new(0, 0);
        let mut out = vec![];
        for e in &self.edges {
            for rot in ROTATIONS {
                let probe = Seat {
                    at: origin,
                    rot,
                    side: part.side,
                };
                let offset = match part.facing {
                    Some(f) if intel::turned(f.dir, rot, part.side) == e.outward => f.edge_offset,
                    Some(_) => continue,
                    None => {
                        let r = part.rect(probe);
                        let lies_along = if e.outward.x != 0 {
                            r.height() >= r.width()
                        } else {
                            r.width() >= r.height()
                        };
                        if !lies_along {
                            continue;
                        }
                        let l = part.legend(probe);
                        let reach = match (e.outward.x, e.outward.y) {
                            (1, _) => l.max.x,
                            (-1, _) => -l.min.x,
                            (_, 1) => l.max.y,
                            _ => -l.min.y,
                        };
                        // On round coordinates, which routing and pours prefer.
                        let tidy = self.opt.grid.min(500_000);
                        (reach + clearance + tidy - 1).div_euclid(tidy) * tidy
                    }
                };
                let mid = Point::new((e.a.x + e.b.x) / 2, (e.a.y + e.b.y) / 2);
                let along = Point::new(e.outward.y.abs(), e.outward.x.abs());
                let half = ((e.b.x - e.a.x).abs() + (e.b.y - e.a.y).abs()) / 2;
                let base = intel::along(mid, e.outward, -offset);
                let step = self.opt.grid.max(half / 100);
                let n = half / step;
                for k in -n..=n {
                    out.push(Seat {
                        at: intel::along(base, along, k * step),
                        ..probe
                    });
                }
            }
        }
        out
    }

    /// Cost for supporting parts that would find no room beside their pin at `s`.
    fn escape_cost(&self, st: &State, i: usize, s: Seat) -> Cost {
        let part = &self.parts[i];
        let mut cost = 0;
        for f in &self.followers[i] {
            let pin = &part.pins[self.parts[*f].links[0].pin];
            let to_side = part.half.x - pin.at.x.abs();
            let to_end = part.half.y - pin.at.y.abs();
            let local = if to_side <= to_end {
                let x = part.half.x + ESCAPE;
                Point::new(if pin.at.x < 0 { -x } else { x }, pin.at.y)
            } else {
                let y = part.half.y + ESCAPE;
                Point::new(pin.at.x, if pin.at.y < 0 { -y } else { y })
            };
            let at = s.at.plus(intel::turned(local, s.rot, s.side));
            let taken = self
                .parts
                .iter()
                .zip(&st.seats)
                .enumerate()
                .any(|(j, (o, q))| j != i && q.is_some_and(|q| o.rect(q).contains(at)));
            if taken || !point_in_polygon(at, &self.outline) {
                cost += 100 * MM;
            }
        }
        cost
    }

    /// The cheapest legal seat of `seats` for part `i`.
    fn best_of(&self, st: &mut State, i: usize, seats: &[Seat]) -> Option<(Cost, Seat)> {
        let mut best: Option<(Cost, Seat)> = None;
        for s in seats {
            if !self.legal(st, i, *s) {
                continue;
            }
            let c = self.trial(st, i, *s) + self.escape_cost(st, i, *s);
            if best.is_none_or(|b| c < b.0) {
                best = Some((c, *s));
            }
        }
        best
    }

    /// All grid positions of `around`, in every rotation.
    fn grid_seats(&self, around: &Rect, step: Nm, side: Side) -> Vec<Seat> {
        let first = |low: Nm, base: Nm| base + (low - base).div_euclid(step) * step;
        let mut out = vec![];
        let mut y = first(around.min.y, self.bb.min.y);
        while y <= around.max.y {
            let mut x = first(around.min.x, self.bb.min.x);
            while x <= around.max.x {
                for rot in ROTATIONS {
                    let at = Point::new(x, y);
                    out.push(Seat { at, rot, side });
                }
                x += step;
            }
            y += step;
        }
        out
    }

    /// Seat a part anywhere on the board: a coarse scan, then the grid around the best position;
    /// the full grid when the coarse scan finds nothing.
    fn seat_anywhere(&self, st: &mut State, i: usize) {
        let grid = self.opt.grid;
        let (w, h) = (self.bb.width(), self.bb.height());
        // At most about 2,500 coarse and 10,000 full-grid positions.
        let coarse = [grid, MM, (w.max(h) / 50).div_euclid(grid) * grid];
        let coarse = coarse.into_iter().max().unwrap_or(grid);
        let full = [grid, (w.max(h) / 100).div_euclid(grid) * grid];
        let full = full.into_iter().max().unwrap_or(grid);
        let part = &self.parts[i];
        let mut sides = vec![part.side];
        if self.opt.bottom_passives && part.small_passive() && part.side == Side::Top {
            sides.push(Side::Bottom);
        }
        for side in sides {
            let mut best = self.best_of(st, i, &self.grid_seats(&self.bb, coarse, side));
            if let Some((_, s)) = best {
                let near = Rect::centered(s.at, coarse * 2, coarse * 2);
                let fine = self.best_of(st, i, &self.grid_seats(&near, grid, side));
                best = fine.or(best);
            } else if full < coarse {
                best = self.best_of(st, i, &self.grid_seats(&self.bb, full, side));
            }
            if let Some((_, s)) = best {
                st.seats[i] = Some(s);
                return;
            }
        }
    }

    fn seat_on_edge(&self, st: &mut State, i: usize) {
        let seats = self.edge_seats(i);
        let margins: &[f64] = if self.parts[i].role == Role::AntennaModule {
            &[intel::ANTENNA_MARGIN_MM, 2.0, 0.0]
        } else {
            &[0.0]
        };
        for m in margins {
            st.margin[i] = mm(*m);
            if self.parts[i].role != Role::AntennaModule {
                if let Some((_, s)) = self.best_of(st, i, &seats) {
                    st.seats[i] = Some(s);
                    return;
                }
                continue;
            }
            // An antenna end wants as little board beside it as possible: count the keep-out area
            // that falls on the board.
            let mut best: Option<(Cost, Seat)> = None;
            for s in &seats {
                let Some((c, s)) = self.best_of(st, i, std::slice::from_ref(s)) else {
                    continue;
                };
                let c = c + self.keepout_area_cost(i, s);
                if best.is_none_or(|b| c < b.0) {
                    best = Some((c, s));
                }
            }
            if let Some((_, s)) = best {
                st.seats[i] = Some(s);
                return;
            }
        }
        self.seat_anywhere(st, i);
    }

    fn keepout_area_cost(&self, i: usize, s: Seat) -> Cost {
        let Some(k) = self.keepout(i, s, mm(intel::ANTENNA_MARGIN_MM)) else {
            return 0;
        };
        let w = (k.max.x.min(self.bb.max.x) - k.min.x.max(self.bb.min.x)).max(0);
        let h = (k.max.y.min(self.bb.max.y) - k.min.y.max(self.bb.min.y)).max(0);
        // 0.3 mm of connection per mm².
        (w / 1000) * (h / 1000) * 3
    }

    fn seat_in_corner(&self, st: &mut State, i: usize) {
        let inset = mm(intel::MOUNT_HOLE_INSET_MM);
        let side = self.parts[i].side;
        for at in intel::corner_targets(&self.bb, inset) {
            let s = Seat {
                at,
                rot: Rotation::R0,
                side,
            };
            if self.legal(st, i, s) {
                st.seats[i] = Some(s);
                return;
            }
        }
        self.seat_anywhere(st, i);
    }

    /// Seat a supporting part as near to the pin it serves as the hard rules allow.
    fn seat_at_pin(&self, st: &mut State, i: usize) {
        let part = &self.parts[i];
        let first = part.links.first();
        let target = first.and_then(|l| Some(self.parts[l.part].pin_at(l.pin, st.seats[l.part]?)));
        let Some(target) = target else {
            self.seat_anywhere(st, i);
            return;
        };
        let mut sides = vec![part.side];
        if self.opt.bottom_passives && part.small_passive() && part.side == Side::Top {
            sides.push(Side::Bottom);
        }
        let reach = part.half.x.max(part.half.y);
        for window in [4 * MM, 10 * MM] {
            let mut best: Option<(Cost, Seat)> = None;
            for side in &sides {
                let size = 2 * (window + reach);
                let area = Rect::centered(target, size, size);
                let step = 5 * FINE_STEP;
                let seats = self.grid_seats(&area, step, *side);
                let Some((_, s)) = self.best_of(st, i, &seats) else {
                    continue;
                };
                let near = Rect::centered(s.at, 2 * step, 2 * step);
                let found = self.best_of(st, i, &self.grid_seats(&near, FINE_STEP, *side));
                if let Some(f) = found {
                    if best.is_none_or(|b| f.0 < b.0) {
                        best = Some(f);
                    }
                }
            }
            if let Some((_, s)) = best {
                st.seats[i] = Some(s);
                return;
            }
        }
        self.seat_anywhere(st, i);
    }

    fn seat_followers(&self, st: &mut State, i: usize) {
        for f in &self.followers[i] {
            if st.seats[*f].is_none() {
                self.seat_at_pin(st, *f);
                self.seat_followers(st, *f);
            }
        }
    }

    /// Connection weight between part `i` and the parts already seated.
    fn attraction(&self, st: &State, i: usize) -> Cost {
        let seated = |n: &usize| {
            let (weight, pins) = &self.nets[*n];
            let hit = pins.iter().any(|(j, _)| *j != i && st.seats[*j].is_some());
            if hit {
                *weight
            } else {
                0
            }
        };
        self.parts[i].nets.iter().map(seated).sum()
    }

    /// Place everything once. `eager` seats the supporting parts right after the part they serve;
    /// otherwise all ICs go first, which fits more on a crowded board.
    fn construct(&self, eager: bool) -> State {
        let n = self.parts.len();
        let p = self.p;
        let mut st = State {
            seats: vec![None; n],
            margin: vec![mm(intel::ANTENNA_MARGIN_MM); n],
        };
        for (i, part) in self.parts.iter().enumerate().filter(|(_, x)| x.fixed) {
            let fp = &p.pcb.footprints[part.id];
            st.seats[i] = Some(Seat {
                at: fp.position,
                rot: fp.rotation,
                side: fp.side,
            });
        }
        for (i, part) in self.parts.iter().enumerate() {
            if part.role == Role::MountingHole && st.seats[i].is_none() {
                self.seat_in_corner(&mut st, i);
            }
        }
        let mut edge: Vec<usize> = (0..n)
            .filter(|i| self.parts[*i].on_edge() && st.seats[*i].is_none())
            .collect();
        edge.sort_by_key(|i| {
            let part = &self.parts[*i];
            let rank = match part.role {
                Role::AntennaModule => 0,
                Role::Connector if part.facing.is_some() => 1,
                Role::Connector => 2,
                _ => 3,
            };
            (rank, std::cmp::Reverse(part.pins.len()), *i)
        });
        for i in edge {
            self.seat_on_edge(&mut st, i);
        }
        if eager {
            for i in 0..n {
                if self.parts[i].on_edge() && st.seats[i].is_some() {
                    self.seat_followers(&mut st, i);
                }
            }
        }
        // ICs, then everything else: regulators first, then by connection to what is placed.
        for ics in [true, false] {
            let mut left: Vec<usize> = (0..n)
                .filter(|i| {
                    let part = &self.parts[*i];
                    let anchor = part.role == Role::Ic || !self.followers[*i].is_empty();
                    st.seats[*i].is_none() && !part.on_edge() && (anchor && !part.supports()) == ics
                })
                .collect();
            while !left.is_empty() {
                let next = left.iter().copied().max_by_key(|i| {
                    let part = &self.parts[*i];
                    let regulator = ics && intel::is_regulator(part.def);
                    let ready = part
                        .links
                        .first()
                        .is_some_and(|l| st.seats[l.part].is_some());
                    let pull = self.attraction(&st, *i);
                    (
                        regulator,
                        ready,
                        pull,
                        part.pins.len(),
                        std::cmp::Reverse(*i),
                    )
                });
                let Some(i) = next else { break };
                left.retain(|x| *x != i);
                if st.seats[i].is_some() {
                    continue;
                }
                if self.parts[i].supports() {
                    self.seat_at_pin(&mut st, i);
                } else {
                    self.seat_anywhere(&mut st, i);
                }
                if (eager || !ics) && st.seats[i].is_some() {
                    self.seat_followers(&mut st, i);
                }
            }
        }
        st
    }

    // ------------------------------------------------------------ improvement

    /// Apply `moves` together when every moved part stays legal and the cost drops.
    fn improve(&self, st: &mut State, moves: &[(usize, Seat)]) -> bool {
        let set: Vec<usize> = moves.iter().map(|m| m.0).collect();
        let old: Vec<Option<Seat>> = set.iter().map(|i| st.seats[*i]).collect();
        for (i, s) in moves {
            st.seats[*i] = Some(*s);
        }
        let legal = moves.iter().all(|(i, s)| self.legal(st, *i, *s));
        let after = if legal {
            self.cost(st, &set)
        } else {
            Cost::MAX
        };
        for (i, o) in set.iter().zip(&old) {
            st.seats[*i] = *o;
        }
        if !legal || after >= self.cost(st, &set) {
            return false;
        }
        for (i, s) in moves {
            st.seats[*i] = Some(*s);
        }
        true
    }

    /// Part `i` and the seated parts that follow it, directly or not.
    fn group(&self, st: &State, i: usize) -> Vec<usize> {
        let mut out = vec![i];
        let mut k = 0;
        while k < out.len() {
            for f in &self.followers[out[k]] {
                if !self.parts[*f].fixed && st.seats[*f].is_some() && !out.contains(f) {
                    out.push(*f);
                }
            }
            k += 1;
        }
        out
    }

    /// Bounded local search: shift each part (with the parts that follow it), turn single parts,
    /// slide edge parts along their edge, and swap equal parts, keeping only changes that lower
    /// the cost.
    fn refine(&self, st: &mut State) {
        let movable: Vec<usize> = (0..self.parts.len())
            .filter(|i| {
                let part = &self.parts[*i];
                !part.fixed && part.role != Role::MountingHole && st.seats[*i].is_some()
            })
            .collect();
        let mut trials = 0;
        for _ in 0..MAX_PASSES {
            let mut better = false;
            for &i in &movable {
                better |= self.shift(st, i, &mut trials);
            }
            for (k, &a) in movable.iter().enumerate() {
                for &b in &movable[k + 1..] {
                    if trials >= MAX_TRIALS || !self.swappable(a, b) {
                        continue;
                    }
                    if let (Some(x), Some(y)) = (st.seats[a], st.seats[b]) {
                        trials += 1;
                        better |= self.improve(st, &[(a, y), (b, x)]);
                    }
                }
            }
            if !better || trials >= MAX_TRIALS {
                break;
            }
        }
    }

    fn swappable(&self, a: usize, b: usize) -> bool {
        let (x, y) = (&self.parts[a], &self.parts[b]);
        x.def.id == y.def.id && self.followers[a].is_empty() && self.followers[b].is_empty()
    }

    fn shift(&self, st: &mut State, i: usize, trials: &mut usize) -> bool {
        let part = &self.parts[i];
        let Some(start) = st.seats[i] else {
            return false;
        };
        let group = self.group(st, i);
        let mut better = false;
        if part.on_edge() && group.len() == 1 {
            // Any other place on any edge.
            for s in self.edge_seats(i) {
                *trials += 1;
                if *trials >= MAX_TRIALS {
                    break;
                }
                better |= self.improve(st, &[(i, s)]);
            }
            return better;
        }
        let step = if part.supports() {
            FINE_STEP
        } else {
            self.opt.grid
        };
        let along = part.on_edge().then(|| self.edge_axis(i, start));
        for dx in -1..=1 {
            for dy in -1..=1 {
                let d = Point::new(dx, dy);
                if along.is_some_and(|a| d.x * a.y != 0 || d.y * a.x != 0) {
                    continue;
                }
                for far in [1, 3, 8, 20] {
                    for rot in ROTATIONS {
                        // Only a part with nothing around it may turn.
                        let Some(now) = st.seats[i] else {
                            return better;
                        };
                        let turns = rot != now.rot;
                        if (turns && group.len() > 1) || (d == Point::new(0, 0) && !turns) {
                            continue;
                        }
                        *trials += 1;
                        if *trials >= MAX_TRIALS {
                            return better;
                        }
                        let moves: Vec<(usize, Seat)> = group
                            .iter()
                            .filter_map(|j| {
                                let s = st.seats[*j]?;
                                let at = intel::along(s.at, d, far * step);
                                let rot = if turns { rot } else { s.rot };
                                Some((*j, Seat { at, rot, ..s }))
                            })
                            .collect();
                        better |= self.improve(st, &moves);
                    }
                }
            }
        }
        better
    }

    /// Unit vector along the board edge that edge part `i` stands on.
    fn edge_axis(&self, i: usize, s: Seat) -> Point {
        let vertical = match self.parts[i].facing {
            Some(f) => intel::turned(f.dir, s.rot, s.side).x != 0,
            None => {
                let to_x = (s.at.x - self.bb.min.x).min(self.bb.max.x - s.at.x);
                let to_y = (s.at.y - self.bb.min.y).min(self.bb.max.y - s.at.y);
                to_x < to_y
            }
        };
        if vertical {
            Point::new(0, 1)
        } else {
            Point::new(1, 0)
        }
    }

    fn missing(&self, st: &State) -> usize {
        st.seats.iter().filter(|s| s.is_none()).count()
    }
}

pub fn place(p: &Project, opt: &Options) -> Placement {
    let mut out = Placement::default();
    let opt = Options {
        grid: opt.grid.max(FINE_STEP),
        ..opt.clone()
    };
    let outline = p.pcb.board.outline_path();
    let Some(bb) = Rect::from_points(&outline).filter(|_| outline.len() >= 3) else {
        for fp in p.pcb.footprints.values().filter(|f| !f.locked) {
            out.unplaced
                .push((fp.id.clone(), "board outline missing".into()));
        }
        return out;
    };
    for fp in p.pcb.footprints.values() {
        if !fp.locked && !p.library.contains_key(&fp.component_id) {
            out.unplaced
                .push((fp.id.clone(), "its library part is missing".into()));
        }
    }
    let model = Model::new(p, &opt, outline, bb);
    let mut st = model.construct(true);
    if model.missing(&st) > 0 {
        let packed = model.construct(false);
        if model.missing(&packed) < model.missing(&st) {
            st = packed;
        }
    }
    model.refine(&mut st);
    for (part, seat) in model.parts.iter().zip(&st.seats) {
        match seat {
            _ if part.fixed => {}
            Some(s) => out.moves.push(Move {
                footprint_id: part.id.to_string(),
                position: s.at,
                rotation: s.rot,
                side: s.side,
            }),
            None => {
                let why = "no free position inside the board".to_string();
                out.unplaced.push((part.id.to_string(), why));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{Cutout, FootprintInstance, OutlineArc, Region};

    fn part(p: &mut Project, component: &str, refdes: &str) -> Id {
        let def = eak_core::builtin::get(component).unwrap();
        p.library.insert(def.id.clone(), def);
        let id = format!("fp_{refdes}");
        p.pcb.footprints.insert(
            id.clone(),
            FootprintInstance {
                id: id.clone(),
                symbol_id: format!("sym_{refdes}"),
                component_id: component.into(),
                refdes: refdes.into(),
                position: Point::mm(-20.0, 0.0),
                rotation: Rotation::R0,
                side: Side::Top,
                locked: false,
                pad_nets: Default::default(),
            },
        );
        id
    }

    fn rect_of(p: &Project, m: &Move) -> Rect {
        let fp = &p.pcb.footprints[&m.footprint_id];
        let f = &p.library[&fp.component_id].footprint;
        let (w, h) = m
            .rotation
            .apply_size(f.courtyard_half_w * 2, f.courtyard_half_h * 2);
        Rect::centered(m.position, w, h)
    }

    #[test]
    fn placer_uses_outline_path_and_avoids_cutouts_and_keepouts() {
        let mut p = Project::new("placer-obstacles");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(40.0, 0.0), at(40.0, 30.0), at(0.0, 30.0)];
        p.pcb.board.outline_arcs = vec![OutlineArc {
            edge: 1,
            sweep_deg: 20.0,
        }];
        let cut = vec![
            at(10.0, 10.0),
            at(30.0, 10.0),
            at(30.0, 20.0),
            at(10.0, 20.0),
        ];
        p.pcb.cutouts.insert(
            "cut_1".into(),
            Cutout {
                id: "cut_1".into(),
                outline: cut.clone(),
            },
        );
        let keep = vec![at(2.0, 2.0), at(9.0, 2.0), at(9.0, 28.0), at(2.0, 28.0)];
        p.pcb.regions.insert(
            "reg_1".into(),
            Region {
                id: "reg_1".into(),
                name: "no-parts".into(),
                outline: keep.clone(),
                layers: vec![],
                forbid: [RegionObject::Components].into(),
                min_track_width: None,
                max_track_width: None,
            },
        );
        part(&mut p, "CONN_1x02_P2.54", "J1");
        part(&mut p, "AMS1117-3.3_SOT-223", "U1");
        let opt = Options {
            grid: mm(2.0),
            spacing: mm(0.5),
            ..Options::default()
        };
        let res = place(&p, &opt);
        assert_eq!(res.moves.len(), 2, "{:?}", res.unplaced);
        for m in &res.moves {
            let r = rect_of(&p, m);
            let clearance = p.constraints.board_edge_clearance;
            assert!(rect_clear_of_polygon(&r, &cut, clearance), "{m:?}");
            assert!(rect_clear_of_polygon(&r, &keep, 0), "{m:?}");
            assert!(rect_inside(&r, &p.pcb.board.outline_path(), clearance));
        }
    }

    #[test]
    fn a_dense_ic_keeps_room_for_its_fan_out() {
        let mut p = Project::new("fan-out");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(55.0, 0.0), at(55.0, 40.0), at(0.0, 40.0)];
        // Leaves one pocket for the IC, between the left header and the cut-out.
        let cut = Rect {
            min: at(18.0, 3.0),
            max: at(45.0, 37.0),
        };
        p.pcb.cutouts.insert(
            "cut_1".into(),
            Cutout {
                id: "cut_1".into(),
                outline: rect_corners(&cut).to_vec(),
            },
        );
        let u1 = part(&mut p, "STM32L432KC_QFN-32", "U1");
        let c1 = part(&mut p, "C_0402", "C1");
        let mut join = |id: &str, pad: usize, net: &str| {
            let fp = p.pcb.footprints.get_mut(id).unwrap();
            fp.pad_nets.insert(pad.to_string(), net.into());
        };
        for (pad, net) in [(1, "+3V3"), (2, "GND")] {
            join(&c1, pad, net);
        }
        join(&u1, 1, "+3V3");
        join(&u1, 32, "GND");
        for (refdes, x, first) in [("J1", 3.0, 2), ("J2", 52.0, 18)] {
            let id = part(&mut p, "CONN_1x08_P2.54", refdes);
            for k in 0..8 {
                let net = format!("{refdes}_{k}");
                for (id, pad) in [(&id, k + 1), (&u1, first + k)] {
                    let fp = p.pcb.footprints.get_mut(id).unwrap();
                    fp.pad_nets.insert(pad.to_string(), net.clone());
                }
            }
            let fp = p.pcb.footprints.get_mut(&id).unwrap();
            (fp.position, fp.locked) = (at(x, 20.0), true);
        }
        let res = place(&p, &Options::default());
        assert!(res.unplaced.is_empty(), "{:?}", res.unplaced);
        let seat = |id: &str| {
            let m = res.moves.iter().find(|m| m.footprint_id == id).unwrap();
            rect_of(&p, m)
        };
        let ic = seat(&u1);
        let f = &p.library["CONN_1x08_P2.54"].footprint;
        let (w, h) = (f.courtyard_half_w * 2, f.courtyard_half_h * 2);
        let header = Rect::centered(at(3.0, 20.0), w, h);
        assert!(rect_gap(&ic, &header) >= mm(2.0), "{ic:?}");
        assert!(rect_gap(&ic, &cut) >= mm(2.0), "{ic:?}");
        assert!(rect_gap(&ic, &seat(&c1)) >= mm(0.6), "{ic:?}");
    }

    #[test]
    fn a_sensor_stands_away_from_the_regulator_and_the_processor() {
        let mut p = Project::new("sensor");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(50.0, 0.0), at(50.0, 35.0), at(0.0, 35.0)];
        let ldo = part(&mut p, "AMS1117-3.3_SOT-223", "U1");
        let mcu = part(&mut p, "ATTINY85_SOIC-8", "U2");
        let sensor = part(&mut p, "SHT40_DFN-4", "U3");
        for (id, pad, net) in [
            (&ldo, "1", "GND"),
            (&ldo, "2", "+3V3"),
            (&mcu, "4", "GND"),
            (&mcu, "8", "+3V3"),
            (&mcu, "5", "SDA"),
            (&mcu, "7", "SCL"),
            (&sensor, "1", "SDA"),
            (&sensor, "2", "SCL"),
            (&sensor, "3", "+3V3"),
            (&sensor, "4", "GND"),
        ] {
            let fp = p.pcb.footprints.get_mut(id).unwrap();
            fp.pad_nets.insert(pad.into(), net.into());
        }
        let res = place(&p, &Options::default());
        let seat = |id: &str| {
            let m = res.moves.iter().find(|m| m.footprint_id == id).unwrap();
            rect_of(&p, m)
        };
        let s = seat(&sensor);
        assert!(rect_gap(&s, &seat(&ldo)) >= mm(9.0), "{:?}", res.moves);
        assert!(rect_gap(&s, &seat(&mcu)) >= mm(4.0), "{:?}", res.moves);
    }

    #[test]
    fn a_part_that_does_not_fit_is_reported_and_not_moved() {
        let mut p = Project::new("too-small");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(6.0, 0.0), at(6.0, 6.0), at(0.0, 6.0)];
        let id = part(&mut p, "AMS1117-3.3_SOT-223", "U1");
        let res = place(&p, &Options::default());
        assert!(res.moves.is_empty());
        assert_eq!(res.unplaced[0].0, id);
    }

    #[test]
    fn bottom_side_is_used_only_when_allowed() {
        let mut p = Project::new("bottom");
        let at = Point::mm;
        p.pcb.board.outline = vec![at(0.0, 0.0), at(5.0, 0.0), at(5.0, 4.0), at(0.0, 4.0)];
        for n in 1..=4 {
            part(&mut p, "R_0603", &format!("R{n}"));
        }
        let top = place(&p, &Options::default());
        assert!(top.moves.iter().all(|m| m.side == Side::Top));
        let opt = Options {
            bottom_passives: true,
            ..Options::default()
        };
        let both = place(&p, &opt);
        assert!(both.moves.len() > top.moves.len());
        assert!(both.moves.iter().any(|m| m.side == Side::Bottom));
    }
}
