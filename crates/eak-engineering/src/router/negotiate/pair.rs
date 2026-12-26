//! Coupled routing of a declared pair on exact grids, for ends that cannot be left side by side
//! (ball grids, fine-pitch rows, pads on different sides).
//!
//! The pair is routed in two parts. The *core* is one track as wide as both members and their
//! gap, searched on the layers of the pair's impedance band from anywhere near one end to
//! anywhere near the other; the members are its two edges. Then each member escapes from its pad
//! to its end of the core as a single track, with vias where it needs them. Length away from the
//! core is priced several times higher, so the core reaches as close to the pads as it can. When
//! an escape is closed the core is searched again without the place it started from.

use super::super::diffpair::{offset, Coupled};
use super::*;

/// Price of a millimetre between pad and core against one along the core.
const UNCOUPLED_PRICE: f64 = 3.0;
/// How far from the pads the core may start: near first, then far.
const LAUNCH_NM: [f64; 2] = [4_000_000.0, 10_000_000.0];
/// The start and end regions together cover at most this share of the way.
const LAUNCH_SHARE: f64 = 0.35;
const TRIES: usize = 6;
/// A start whose escape failed is not used again within this distance.
const BAN_NM: f64 = 700_000.0;
/// A core shorter than this share of the pair is no coupled pair.
const LEAST_COUPLED: f64 = 0.4;
const WINDOW_NM: Nm = 8_000_000;
/// Members may differ in length by this plus a tenth of the shorter one: more than that is a
/// detour of one escape that no serpentine makes up for.
const UNEVEN_NM: f64 = 5_000_000.0;
/// An id no net has: the core keeps its distance from the pair's own pads as well.
const NOBODY: u16 = CLOSED - 1;

type Fail = (PairFail, String);
/// The routed members and the share of their length that is coupled.
type Pair = ([Placed; 2], f64);
/// Why a core could not be used, and which end of it is to blame.
type Snag = (Option<usize>, Fail);

/// The two nets of a pair and what their tracks and vias look like.
struct Member<'a> {
    net: &'a str,
    id: u16,
    conn: usize,
    profile: Profile,
    spec: &'a NetSpec,
    maps: (Planes, Planes),
}

struct Coupler<'a> {
    env: &'a Env<'a>,
    rule: &'a Coupled,
    placed: &'a [Placed],
    world: World,
    members: [Member<'a>; 2],
    /// Closed cells for the core, per slot.
    core: Planes,
}

/// Route the matched connections `ends` (`[[positive, negative] at one end, at the other]`) of
/// `rule` coupled on `layers`, around the fixed copper and `placed`.
pub(in crate::router) fn couple(
    env: &Env,
    rule: &Coupled,
    conns: [usize; 2],
    ends: [[Point; 2]; 2],
    layers: &[usize],
    placed: &[Placed],
) -> Result<Pair, Fail> {
    let nets = [rule.positive.as_str(), rule.negative.as_str()];
    let nl = env.layers.len();
    let all = [ends[0][0], ends[0][1], ends[1][0], ends[1][1]];
    let far = middle(ends[0]).dist(middle(ends[1]));
    let board = Rect::from_points(&env.geo.outline);
    let (Some(near), Some(board)) = (Rect::from_points(&all), board) else {
        return Err((PairFail::NoCorridor, "NO_BOARD: no board outline".into()));
    };
    let near = near.inflate(WINDOW_NM.max((far * 0.25) as Nm));
    let window = Rect {
        min: Point::new(near.min.x.max(board.min.x), near.min.y.max(board.min.y)),
        max: Point::new(near.max.x.min(board.max.x), near.max.y.min(board.max.y)),
    };
    let slots = env.routable.to_vec();
    let pitch = auto_pitch(&window, slots.len());
    let pads = || {
        let pads = env.geo.copper.iter().filter(|i| i.kind == ItemKind::Pad);
        pads.map(|i| core_center(&i.shape.core))
            .filter(|p| window.contains(*p))
    };
    let origin = Point::new(
        window.min.x + best_phase(pads().map(|p| p.x), window.min.x, pitch),
        window.min.y + best_phase(pads().map(|p| p.y), window.min.y, pitch),
    );
    let field = Field::covering(&window, origin, pitch);
    let member = |m: usize| -> Option<Member> {
        let spec = &env.specs[nets[m]];
        let profile = Profile {
            group: env.rules.of(nets[m]),
            widths: vec![rule.width; nl],
            neck: spec.neck_width.min(rule.width),
            spans: spans_of(env, spec),
            on_pads: env.on_pads.allows(nets[m]),
        };
        Some(Member {
            net: nets[m],
            id: u16::try_from(*env.net_ids.get(nets[m])?).ok()?,
            conn: conns[m],
            maps: fixed_maps(env, &field, &slots, &profile, placed, ALL_PARTS),
            profile,
            spec,
        })
    };
    let (Some(p), Some(n)) = (member(0), member(1)) else {
        return Err((PairFail::NoCorridor, "NO_NET: a member has no net".into()));
    };
    let wide = Profile {
        group: p.profile.group,
        widths: vec![2 * rule.width + rule.gap; nl],
        neck: 0,
        spans: vec![],
        on_pads: false,
    };
    let core = fixed_maps(env, &field, &slots, &wide, placed, ALL_PARTS).0;
    let drill = p.profile.spans.iter().chain(&n.profile.spans);
    let drill = drill.map(|s| s.drill).max().unwrap_or(0) as f64;
    let mut c = Coupler {
        env,
        rule,
        placed,
        world: World::new(env, field, slots, drill),
        members: [p, n],
        core,
    };
    c.world.serial = 1;
    let mut scratch = Scratch::new(c.world.slots.len() * c.world.n);
    c.route(ends, layers, far, &mut scratch)
}

fn middle(e: [Point; 2]) -> Point {
    Point::new((e[0].x + e[1].x) / 2, (e[0].y + e[1].y) / 2)
}

impl Coupler<'_> {
    fn units(&self, nm: f64) -> f64 {
        nm * f64::from(STEP) / self.world.field.pitch as f64
    }

    fn route(
        &mut self,
        ends: [[Point; 2]; 2],
        layers: &[usize],
        far: f64,
        scratch: &mut Scratch,
    ) -> Result<Pair, Fail> {
        let mut why = (
            PairFail::NoCorridor,
            "NO_LEGAL_PATH: no corridor wide enough for both members".to_string(),
        );
        let mut bans: [Vec<(usize, Point)>; 2] = [vec![], vec![]];
        for radius in LAUNCH_NM {
            let radius = radius.min(far * LAUNCH_SHARE);
            for _ in 0..TRIES {
                let from = self.launch(ends[0], radius, layers, &bans[0]);
                let to = self.launch(ends[1], radius, layers, &bans[1]);
                let Some((l, pts)) = self.find_core(&from, &to, scratch) else {
                    break;
                };
                match self.finish(ends, l, &pts, scratch) {
                    Ok(done) => return Ok(done),
                    Err((end, reason)) => {
                        why = reason;
                        let tips = [pts[0], pts[pts.len() - 1]];
                        for e in (0..2).filter(|e| end.is_none_or(|x| x == *e)) {
                            bans[e].push((l, tips[e]));
                        }
                    }
                }
            }
        }
        Err(why)
    }

    /// Grid points where the core may start near the pads `end`.
    fn launch(
        &self,
        end: [Point; 2],
        radius: f64,
        layers: &[usize],
        bans: &[(usize, Point)],
    ) -> Vec<PortRef> {
        let at = middle(end);
        let on: Vec<usize> = pad_layers(self.env, end[0], self.members[0].net)
            .into_iter()
            .chain(pad_layers(self.env, end[1], self.members[1].net))
            .collect();
        let mut out = vec![];
        for (k, &l) in self.world.slots.iter().enumerate() {
            if !layers.contains(&l) {
                continue;
            }
            // Members whose pad is not on the layer need a via each.
            let vias = 2 - on.iter().filter(|&&x| x == l).count().min(2) as u32;
            let field = &self.world.field;
            field.cells(&Core::Segment(at, at), radius, |i| {
                let p = field.center(i);
                let banned = bans.iter().any(|(b, q)| *b == l && q.dist(p) < BAN_NM);
                if banned || !open_for(self.core[k][i], NOBODY) {
                    return;
                }
                let away = (p.dist(end[0]) + p.dist(end[1])) / 2.0;
                out.push(PortRef {
                    state: (k * self.world.n + i) as u32,
                    cost: (self.units(away) * UNCOUPLED_PRICE) as u32 + vias * self.world.via_cost,
                    piece: NONE,
                    index: 0,
                });
            });
        }
        out
    }

    /// The cheapest core between two launch regions: its plane and centreline.
    fn find_core(
        &mut self,
        from: &[PortRef],
        to: &[PortRef],
        scratch: &mut Scratch,
    ) -> Option<(usize, Vec<Point>)> {
        // Both members have to follow every bend: few and shallow ones.
        let dear = |nm: f64| self.units(nm) as u32;
        let turns = [
            0,
            dear(1_000_000.0),
            dear(4_000_000.0),
            dear(30_000_000.0),
            0,
        ];
        let tracks = std::mem::replace(&mut self.world.turn, turns);
        let maps = Maps {
            track: self.core.clone(),
            via: vec![],
            routes: vec![vec![0; self.world.n]; self.core.len()],
            routes_via: vec![],
        };
        let query = Query {
            id: NOBODY,
            maps: &maps,
            spans: &[],
            from,
            to,
            pours: &[],
            mode: HARD,
            limit: (self.world.slots.len() * self.world.n) as u64,
        };
        let end = search(&self.world, &query, scratch).0;
        self.world.turn = tracks;
        let End::Found(f) = end else {
            return None;
        };
        let n = self.world.n;
        let l = self.world.slots[f.states[0] as usize / n];
        let run: Vec<Point> = f
            .states
            .iter()
            .map(|&s| self.world.field.center(s as usize % n))
            .collect();
        let mut segs = vec![];
        push_run(&mut segs, l, &run);
        let mut pts: Vec<Point> = segs.iter().map(|s| s.1).collect();
        pts.push(segs.last()?.2);
        Some((l, pts))
    }

    /// The members along a core, joined to their pads. An error names the end that failed.
    fn finish(
        &self,
        ends: [[Point; 2]; 2],
        l: usize,
        pts: &[Point],
        scratch: &mut Scratch,
    ) -> Result<Pair, Snag> {
        // A little more than the gap: the offset points are rounded to whole nanometres.
        let o = (self.rule.gap + self.rule.width) as f64 / 2.0 + 1.5;
        let slot = self.world.slots.iter().position(|&s| s == l).unwrap_or(0);
        let edges = both_sides(pts, o).or_else(|| both_sides(&self.pull(slot, pts), o));
        let Some([left, right]) = edges else {
            let why = "the pair's centreline turns too sharply to offset the members";
            return Err((None, (PairFail::NoCorridor, why.into())));
        };
        // Which member runs on which side: the one that crosses least on the way to the pads.
        let cost = |p: &[Point], n: &[Point]| {
            p[0].dist(ends[0][0])
                + n[0].dist(ends[0][1])
                + p[p.len() - 1].dist(ends[1][0])
                + n[n.len() - 1].dist(ends[1][1])
        };
        let mut sides = [[&left[..], &right[..]], [&right[..], &left[..]]];
        if cost(&right, &left) < cost(&left, &right) {
            sides.reverse();
        }
        let mut why = None;
        for side in sides {
            match self.escape_all(ends, l, side, scratch) {
                Ok(done) => return Ok(done),
                Err(e) => {
                    why.get_or_insert(e);
                }
            }
        }
        Err(why.unwrap_or((None, (PairFail::NoEscape, String::new()))))
    }

    /// Drop the corners of `pts` that a straight core can cut.
    fn pull(&self, slot: usize, pts: &[Point]) -> Vec<Point> {
        let field = &self.world.field;
        let free = |a: Point, b: Point| {
            let n = (2.0 * a.dist(b) / field.pitch as f64).ceil().max(1.0) as i64;
            (0..=n).all(|k| {
                let p = Point::new(a.x + (b.x - a.x) * k / n, a.y + (b.y - a.y) * k / n);
                let cell = field.nearest(p).map(|i| self.core[slot][i]);
                cell.is_some_and(|c| open_for(c, NOBODY))
            })
        };
        let mut out = vec![pts[0]];
        let mut i = 0;
        while i + 1 < pts.len() {
            let next = (i + 1..pts.len()).rev().find(|&j| free(pts[i], pts[j]));
            i = next.unwrap_or(i + 1);
            out.push(pts[i]);
        }
        out
    }

    fn escape_all(
        &self,
        ends: [[Point; 2]; 2],
        l: usize,
        side: [&[Point]; 2],
        scratch: &mut Scratch,
    ) -> Result<Pair, Snag> {
        let core: Vec<Placed> = (0..2)
            .map(|m| {
                let segs = side[m].windows(2).map(|w| (l, w[0], w[1])).collect();
                self.piece(m, segs, vec![], &[])
            })
            .collect();
        let mut legs: [Vec<Leg>; 2] = [vec![], vec![]];
        let mut done = core.clone();
        for (e, pads) in ends.iter().enumerate() {
            let tip = |m: usize| {
                let p = side[m];
                match e {
                    0 => (p[0], p[1]),
                    _ => (p[p.len() - 1], p[p.len() - 2]),
                }
            };
            // The second member may find its way closed by the first: then the other order.
            let both = [[0, 1], [1, 0]].into_iter().find_map(|order| {
                let mut now = done.clone();
                let mut found: [Option<Leg>; 2] = [None, None];
                for m in order {
                    let leg = self.escape(m, pads[m], l, tip(m), &now, scratch)?;
                    let necks = leg.necks_as(self.members[m].profile.neck);
                    now.push(self.piece(m, leg.segs.clone(), necks, &leg.vias));
                    found[m] = Some(leg);
                }
                Some((found, now))
            });
            let Some((found, now)) = both else {
                let at = super::super::at(self.env, l, tip(0).0);
                let why = format!(
                    "NO_ESCAPE: the members cannot both get from their pads to the coupled part at {at}"
                );
                return Err((Some(e), (PairFail::NoEscape, why)));
            };
            done = now;
            for (m, leg) in found.into_iter().enumerate() {
                legs[m].extend(leg);
            }
        }
        // One route per member, checked exactly against everything and each other.
        let whole = |m: usize| {
            let mut segs = legs[m][0].segs.clone();
            segs.extend(core[m].segs.iter().copied());
            segs.extend(legs[m][1].segs.iter().copied());
            let vias: Vec<_> = legs[m].iter().flat_map(|g| g.vias.clone()).collect();
            let neck = self.members[m].profile.neck;
            let necks = legs[m].iter().flat_map(|g| g.necks_as(neck)).collect();
            self.piece(m, segs, necks, &vias)
        };
        let pair = [whole(0), whole(1)];
        let mut others = self.placed.to_vec();
        for (m, pl) in pair.iter().enumerate() {
            if let Some(v) = conflict(self.env, pl, &others) {
                let why = format!("CLEARANCE_CONFLICT: {}: {v}", self.members[m].net);
                return Err((None, (PairFail::NoEscape, why)));
            }
            others.push(pl.clone());
        }
        let other: Vec<_> = pair[1].tracks().collect();
        let clear = |&(l, a, b, w): &_| self.apart(0, &pair[..1], (l, w), &[a, b]);
        if !other.iter().all(clear) {
            let why = "PAIR_GAP: the members come closer than the pair gap".to_string();
            return Err((None, (PairFail::NoEscape, why)));
        }
        let (a, b) = (pair[0].length(), pair[1].length());
        let (long, short) = (a.max(b), a.min(b));
        if long - short > UNEVEN_NM + short * 0.1 {
            let why = format!(
                "UNEVEN: one member would be {:.1} mm longer than the other",
                (long - short) / 1e6
            );
            return Err((None, (PairFail::NoEscape, why)));
        }
        let share = (core[0].length() + core[1].length()) / (a + b);
        if share < LEAST_COUPLED {
            let why = format!(
                "TOO_SHORT: only {:.0} % of the pair could run coupled",
                share * 100.0
            );
            return Err((None, (PairFail::NoCorridor, why)));
        }
        Ok((pair, share))
    }

    /// Whether a track of a pair member along `pts` on plane `l`, `width` wide, keeps the pair gap
    /// from the tracks of member `m` in `now`.
    fn apart(&self, m: usize, now: &[Placed], (l, width): (usize, Nm), pts: &[Point]) -> bool {
        let bar = |a: Point, b: Point, width: Nm| Shape {
            core: Core::Segment(a, b),
            radius: width as f64 / 2.0,
        };
        let theirs = now.iter().filter(|p| p.net == self.members[m].net);
        let mut theirs = theirs.flat_map(Placed::tracks).filter(|s| s.0 == l);
        theirs.all(|(_, a, b, w)| {
            let near = bar(a, b, w);
            let mut own = pts.windows(2);
            own.all(|p| distance(&bar(p[0], p[1], width), &near) >= self.rule.gap as f64 - 1.0)
        })
    }

    /// Copper of member `m`.
    fn piece(
        &self,
        m: usize,
        segs: Vec<(usize, Point, Point)>,
        necks: Vec<(usize, Point, Point, Nm)>,
        vias: &[(Point, usize)],
    ) -> Placed {
        let q = &self.members[m];
        let blind = vias.iter().filter(|v| v.1 > 0);
        let mut pl = Placed {
            conn: q.conn,
            net: q.net.to_string(),
            id: u32::from(q.id),
            widths: q.profile.widths.clone(),
            via_drill: q.spec.via_drill,
            via_diameter: q.spec.via_diameter,
            segs,
            necks,
            vias: vias.iter().filter(|v| v.1 == 0).map(|v| v.0).collect(),
            blind: blind.map(|v| (v.0, q.profile.spans[v.1])).collect(),
            shapes: vec![],
            pair: true,
            moved: None,
        };
        pl.shapes = placed_shapes(&pl, self.env.layers.len());
        pl
    }

    /// Member `m` from its pad at `pad` to the core's end `tip` (`next` is the core's second
    /// point) on plane `l`, around `now` as well.
    fn escape(
        &self,
        m: usize,
        pad: Point,
        l: usize,
        (tip, next): (Point, Point),
        now: &[Placed],
        scratch: &mut Scratch,
    ) -> Option<Leg> {
        let (q, w) = (&self.members[m], &self.world);
        let (mut track, mut via) = q.maps.clone();
        close_placed(
            self.env, &w.field, &w.slots, &q.profile, now, &mut track, &mut via,
        );
        // The pair gap may be wider than the clearance the maps keep.
        let keep = on_grid(
            (self.rule.gap + q.profile.widths[l]) as f64 + 1.0,
            w.field.pitch,
        );
        for pl in now.iter().filter(|p| p.net != q.net) {
            for (k, a, b, _) in pl.tracks() {
                if let Some(s) = w.slots.iter().position(|x| *x == k) {
                    let map = &mut track[s];
                    w.field
                        .cells(&Core::Segment(a, b), keep, |i| map[i] = CLOSED);
                }
            }
        }
        let fixed: Vec<Placed> = self.placed.iter().chain(now).cloned().collect();
        let width = q.profile.widths[l];
        let mut ports: Vec<Vec<Port>> = vec![];
        for it in self.env.geo.copper.iter() {
            let here = it.kind == ItemKind::Pad && it.net == q.net;
            if !here || core_center(&it.shape.core) != pad {
                continue;
            }
            let plane = self.env.p.pcb.board.stackup.index_of(it.layer)?;
            let Some(slot) = w.slots.iter().position(|&s| s == plane) else {
                continue;
            };
            let piece = Piece {
                plane,
                shape: it.shape.clone(),
                pad: true,
            };
            let mut found = ports_of(
                (self.env, &fixed, w),
                (slot, &piece),
                (q.id, q.net, (width, q.profile.neck)),
                &track[slot],
            );
            found.retain(|port| {
                let mut way = port.stub.clone();
                way.push(w.field.center(port.state as usize % w.n));
                let wide = if port.neck { q.profile.neck } else { width };
                self.apart(1 - m, now, (plane, wide), &way)
            });
            ports.push(found);
        }
        // The core's end is off the grid: open points just outside it, each with a clear stub.
        let slot = w.slots.iter().position(|&s| s == l)?;
        let mut tails: Vec<Port> = vec![];
        w.field
            .cells(&Core::Segment(tip, tip), 5.0 * w.field.pitch as f64, |i| {
                let (d, along) = (w.field.center(i).minus(tip), next.minus(tip));
                let ahead = d.x as f64 * along.x as f64 + d.y as f64 * along.y as f64;
                if ahead <= 0.0 && open_for(track[slot][i], q.id) {
                    tails.push(Port {
                        state: (slot * w.n + i) as u32,
                        cost: (self.units(w.field.center(i).dist(tip)) * 1.2) as u32,
                        stub: vec![tip],
                        neck: false,
                    });
                }
            });
        tails.retain(|t| {
            let g = w.field.center(t.state as usize % w.n);
            clear(self.env, &fixed, l, (tip, g), width, q.net)
                && self.apart(1 - m, now, (l, width), &[tip, g])
        });
        ports.push(tails);
        let refs = |set: &[Vec<Port>], first: usize| -> Vec<PortRef> {
            let all = set.iter().enumerate();
            all.flat_map(|(k, ps)| {
                ps.iter().enumerate().map(move |(index, p)| PortRef {
                    state: p.state,
                    cost: p.cost,
                    piece: (first + k) as u32,
                    index: index as u32,
                })
            })
            .collect()
        };
        let pads = ports.len() - 1;
        let (from, to) = (refs(&ports[..pads], 0), refs(&ports[pads..], pads));
        let maps = Maps {
            routes: vec![vec![0; w.n]; track.len()],
            routes_via: vec![vec![0; w.n]; via.len()],
            track,
            via,
        };
        let query = Query {
            id: q.id,
            maps: &maps,
            spans: &q.profile.spans,
            from: &from,
            to: &to,
            pours: &[],
            mode: HARD,
            limit: (w.slots.len() * w.n) as u64,
        };
        let End::Found(f) = search(w, &query, scratch).0 else {
            return None;
        };
        let stub = |set: &[PortRef], state: u32| {
            let best = set.iter().filter(|p| p.state == state);
            best.min_by_key(|p| p.cost).map_or_else(Stub::default, |p| {
                let port = &ports[p.piece as usize][p.index as usize];
                (port.stub.clone(), port.neck)
            })
        };
        let (head, tail) = (
            stub(&from, f.states[0]),
            stub(&to, f.states[f.states.len() - 1]),
        );
        Some(trace(w, &q.profile, &f, head, tail))
    }
}

/// `pts` offset by `o` to the left and to the right, `None` where an offset would fold over.
fn both_sides(pts: &[Point], o: f64) -> Option<[Vec<Point>; 2]> {
    if pts.len() < 2 {
        return None;
    }
    let side = |s: f64| -> Option<Vec<Point>> {
        let out = offset(pts, s * o)?;
        let straight = out.windows(2).zip(pts.windows(2)).all(|(a, b)| {
            let (u, v) = (a[1].minus(a[0]), b[1].minus(b[0]));
            u.x as f64 * v.x as f64 + u.y as f64 * v.y as f64 > 0.0
        });
        straight.then_some(out)
    };
    Some([side(1.0)?, side(-1.0)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jog_shorter_than_the_offset_takes_folds_over() {
        let p = |x: Nm, y: Nm| Point::new(x, y);
        // 45 degrees out and back after 0.05 mm, members 0.15 mm off the centreline.
        let jog = [
            p(0, 0),
            p(1_000_000, 0),
            p(1_050_000, 50_000),
            p(2_000_000, 50_000),
        ];
        assert!(
            both_sides(&jog, 150_000.0).is_some(),
            "an S bend keeps its order"
        );
        let bend = [
            p(0, 0),
            p(1_000_000, 0),
            p(1_050_000, 50_000),
            p(1_050_000, 1_000_000),
        ];
        assert!(
            both_sides(&bend, 150_000.0).is_none(),
            "a tight bend does not"
        );
        assert!(both_sides(&bend[..1], 150_000.0).is_none());
    }
}
