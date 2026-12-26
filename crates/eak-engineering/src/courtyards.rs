//! Which parts stand in each other's way, by the true shape of their courtyards and bodies
//! (ADR-0121). DRC-007, MECH-002, the placer and the routing gate ask the same functions, so they
//! cannot disagree. A shield can is a wall with room inside: a part in the room is judged by its
//! height, and a missing height is never read as "fits".

use crate::copper;
use eak_core::geom::{polygon_area2, to_mm};
use eak_core::{
    Area, Cavity, FootprintDef, FootprintInstance, Headroom, Id, Nm, Point, Project, Rect,
    Rotation, Side,
};
use std::collections::{BTreeMap, BTreeSet};

/// A solid courtyard around at least this many others is taken for a frame drawn filled.
const FILLED_FRAME_PARTS: usize = 3;

/// A part as it stands on the board.
#[derive(Debug, Clone)]
pub struct Standing<'a> {
    pub id: &'a str,
    pub side: Side,
    /// What no other part may stand on: the courtyard or the body, without the room inside.
    pub area: Area,
    pub cavity: Option<Cavity>,
    pub height: Option<Nm>,
    /// The height was read from a name or a description, not from a drawing.
    pub height_assumed: bool,
}

impl<'a> Standing<'a> {
    /// `fp` with the courtyard of `def`.
    pub fn court(fp: &'a FootprintInstance, def: &FootprintDef) -> Standing<'a> {
        Standing::court_at(&fp.id, def, (fp.position, fp.rotation, fp.side))
    }

    /// The courtyard of `def` at a place where its part may go.
    pub fn court_at(
        id: &'a str,
        def: &FootprintDef,
        seat: (Point, Rotation, Side),
    ) -> Standing<'a> {
        let area = match def.cavity() {
            Some(c) => def.courtyard_area().without(&c.area),
            None => def.courtyard_area(),
        };
        Standing::with(id, def, area, seat)
    }

    /// `fp` with the body of `def`.
    pub fn body(fp: &'a FootprintInstance, def: &FootprintDef) -> Standing<'a> {
        let seat = (fp.position, fp.rotation, fp.side);
        Standing::with(&fp.id, def, def.body_area(), seat)
    }

    fn with(
        id: &'a str,
        def: &FootprintDef,
        area: Area,
        (at, rot, side): (Point, Rotation, Side),
    ) -> Standing<'a> {
        let place = |a: &Area| a.placed(at, rot, side);
        Standing {
            id,
            side,
            area: place(&area),
            cavity: def.cavity().map(|c| Cavity {
                area: place(&c.area),
                headroom: c.headroom,
            }),
            height: def.body_height,
            height_assumed: def.body_height_assumed,
        }
    }
}

/// Why two parts cannot, or may not, share a place.
#[derive(Debug, Clone, PartialEq)]
pub enum Clash {
    /// The courtyards (or bodies) overlap.
    Overlap,
    /// `inner` stands inside `outer` and is not lower than the room there.
    TooTall {
        outer: Id,
        inner: Id,
        height: Nm,
        clear_height: Nm,
    },
    /// `inner` stands inside `outer`; whether it fits is not known for want of `missing`.
    Unknown {
        outer: Id,
        inner: Id,
        missing: Vec<&'static str>,
    },
    /// `inner` stands inside `outer` and fits if its height is what a name or a description says.
    /// Nobody confirmed that, so no check may take it for a fit.
    Assumed {
        outer: Id,
        inner: Id,
        height: Nm,
        clear_height: Nm,
    },
}

/// Two parts in each other's way.
#[derive(Debug, Clone, PartialEq)]
pub struct Meeting {
    pub a: Id,
    pub b: Id,
    /// Bounding box of the overlap on the board.
    pub region: Rect,
    pub clash: Clash,
}

impl Meeting {
    /// Shown to be wrong, not only unknown.
    pub fn is_error(&self) -> bool {
        !matches!(self.clash, Clash::Unknown { .. } | Clash::Assumed { .. })
    }

    /// What is wrong, naming the parts by reference; `what` is "courtyards" or "3D bodies".
    pub fn describe(&self, p: &Project, what: &str) -> String {
        let name = |id: &Id| {
            let fp = p.pcb.footprints.get(id);
            fp.map_or(id.clone(), |f| f.refdes.clone())
        };
        match &self.clash {
            Clash::Overlap => format!("{what} of {} and {} overlap", name(&self.a), name(&self.b)),
            Clash::TooTall {
                outer,
                inner,
                height,
                clear_height,
            } => format!(
                "{} is {:.2} mm tall and stands inside {}, which leaves {:.2} mm",
                name(inner),
                to_mm(*height),
                name(outer),
                to_mm(*clear_height)
            ),
            Clash::Unknown {
                outer,
                inner,
                missing,
            } => format!(
                "{} stands inside {} and whether it fits is unknown: no {}",
                name(inner),
                name(outer),
                missing.join(" and no ")
            ),
            Clash::Assumed {
                outer,
                inner,
                height,
                clear_height,
            } => format!(
                "{} stands inside {}, which leaves {:.2} mm, and whether it fits is unknown: its height of {:.2} mm was read from a name or description; state the height of its datasheet",
                name(inner),
                name(outer),
                to_mm(*clear_height),
                to_mm(*height)
            ),
        }
    }
}

/// How `a` and `b` stand in each other's way; `None` when they do not. Parts on different sides
/// never do.
pub fn meeting(a: &Standing, b: &Standing) -> Option<Meeting> {
    if a.side != b.side {
        return None;
    }
    let found = |region, clash| {
        Some(Meeting {
            a: a.id.into(),
            b: b.id.into(),
            region,
            clash,
        })
    };
    if let Some(region) = a.area.overlap(&b.area) {
        return found(region, Clash::Overlap);
    }
    for (outer, inner) in [(a, b), (b, a)] {
        let Some(room) = &outer.cavity else { continue };
        let Some(region) = room.area.overlap(&inner.area) else {
            continue;
        };
        let clear = match room.headroom {
            Headroom::Open => continue,
            Headroom::Below(h) => Some(h),
            Headroom::Unknown => None,
        };
        let (o, i) = (outer.id.to_string(), inner.id.to_string());
        let clash = match (inner.height, clear) {
            (Some(h), Some(c)) if h < c && !inner.height_assumed => continue,
            (Some(height), Some(clear_height)) if height < clear_height => Clash::Assumed {
                outer: o,
                inner: i,
                height,
                clear_height,
            },
            (Some(height), Some(clear_height)) => Clash::TooTall {
                outer: o,
                inner: i,
                height,
                clear_height,
            },
            (h, c) => {
                let mut missing = vec![];
                if h.is_none() {
                    missing.push("body height of the inner part");
                }
                if c.is_none() {
                    missing.push("clear height of the outer part");
                }
                Clash::Unknown {
                    outer: o,
                    inner: i,
                    missing,
                }
            }
        };
        return found(region, clash);
    }
    None
}

/// Every pair of `parts` in each other's way.
pub fn meetings(parts: &[Standing]) -> Vec<Meeting> {
    let mut out = vec![];
    for (i, a) in parts.iter().enumerate() {
        out.extend(parts[i + 1..].iter().filter_map(|b| meeting(a, b)));
    }
    out
}

/// The courtyards of all parts on the board, by footprint id.
pub fn courtyards<'a>(p: &'a Project) -> Vec<Standing<'a>> {
    let one = |fp: &'a FootprintInstance| {
        let def = p.library.get(&fp.component_id)?;
        Some(Standing::court(fp, &def.footprint))
    };
    p.pcb.footprints.values().filter_map(one).collect()
}

/// One true courtyard conflict of the board and what it blocks.
#[derive(Debug, Clone, PartialEq)]
pub struct CourtyardOverlap {
    pub meeting: Meeting,
    /// Reference designators of `meeting.a` and `meeting.b`.
    pub refdes: [String; 2],
    /// Nets with a pad, track or via in the overlap on that side of the board. Pours are left
    /// out: they flow around what stands there.
    pub nets: BTreeSet<String>,
}

/// The true courtyard overlaps of the board: the geometry DRC-007 reports, with the nets each one
/// touches. Pairs whose fit is only unknown are included; tell them apart with
/// [`Meeting::is_error`].
pub fn courtyard_overlaps(p: &Project) -> Vec<CourtyardOverlap> {
    let found = meetings(&courtyards(p));
    if found.is_empty() {
        return vec![];
    }
    let copper = copper::items(p);
    let one = |meeting: Meeting| {
        let fps = [&meeting.a, &meeting.b].map(|id| &p.pcb.footprints[id]);
        let layer = fps[0].side.copper();
        let touches = |i: &&copper::CopperItem| {
            i.layer == layer && !i.net.is_empty() && i.shape.bbox().intersects(&meeting.region)
        };
        let nets = copper.iter().filter(touches).map(|i| i.net.clone());
        CourtyardOverlap {
            nets: nets.collect(),
            refdes: fps.map(|f| f.refdes.clone()),
            meeting,
        }
    };
    found.into_iter().map(one).collect()
}

/// Parts whose solid courtyard holds the whole courtyards of at least [`FILLED_FRAME_PARTS`]
/// others, with their number. Such a courtyard is nearly always a shield frame that its library
/// draws filled: the part needs its real shape, the parts inside need not move.
pub fn filled_frames(parts: &[Standing]) -> BTreeMap<Id, usize> {
    let mut out = BTreeMap::new();
    for outer in parts.iter().filter(|s| s.cavity.is_none()) {
        let Some(big) = outer.area.bbox() else {
            continue;
        };
        let holds = |s: &&Standing| {
            let inside = s.id != outer.id && s.side == outer.side;
            let boxed = |r: Rect| big.contains(r.min) && big.contains(r.max);
            inside && s.area.bbox().is_some_and(boxed) && outer.area.outside(&s.area).is_none()
        };
        let n = parts.iter().filter(holds).count();
        if n >= FILLED_FRAME_PARTS {
            out.insert(outer.id.to_string(), n);
        }
    }
    out
}

/// What to do about a filled frame, for a finding or a refusal.
pub fn filled_frame_hint(p: &Project, id: &Id, parts: usize) -> String {
    let (name, part) = p
        .pcb
        .footprints
        .get(id)
        .map_or(("", ""), |f| (f.refdes.as_str(), f.component_id.as_str()));
    format!(
        "The courtyard of {name} contains {parts} other parts: library part {part} is probably a shield frame whose courtyard is drawn filled. Give its footprint the real shape instead of moving the parts inside: a \"courtyard\" with a hole, and \"body_cavity\" with the clear_height under the lid."
    )
}

/// Board area a part takes, in mm2: of a hollow part only the wall, because others stand inside.
pub fn land_mm2(def: &FootprintDef) -> f64 {
    let ring = |points: &Vec<Point>| polygon_area2(points).unsigned_abs() as f64 / 2e12;
    let inner = def.cavity().map_or(0.0, |c| c.area.rings().map(ring).sum());
    let outer = def.courtyard_area();
    let whole: f64 = if def.courtyard.is_empty() {
        outer.rings().map(ring).sum()
    } else {
        def.courtyard.iter().map(|r| ring(&r.outline.flat())).sum()
    };
    (whole - inner).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::geom::mm;
    use eak_core::{BodyCavity, CourtyardLoop, CourtyardRegion};

    /// A board with a 20 x 16 mm frame (1 mm wall) at the origin and four resistors in it.
    fn board(shape: impl Fn(&mut FootprintDef)) -> Project {
        let mut p = Project::new("frame");
        let part = eak_core::builtin::get("R_0603").unwrap();
        let mut frame = part.clone();
        frame.id = "FRAME".into();
        let f = &mut frame.footprint;
        (f.courtyard_half_w, f.courtyard_half_h) = (mm(10.0), mm(8.0));
        f.body_height = Some(mm(6.0));
        f.pads.truncate(1);
        f.pads[0].position = Point::mm(-9.5, 0.0);
        shape(f);
        p.library.insert(part.id.clone(), part);
        p.library.insert(frame.id.clone(), frame);
        let mut add = |id: &str, part: &str, x: f64, y: f64| {
            let fp = FootprintInstance {
                id: id.into(),
                symbol_id: format!("s{id}"),
                component_id: part.into(),
                refdes: id.into(),
                position: Point::mm(x, y),
                rotation: Rotation::R0,
                side: Side::Top,
                locked: false,
                pad_nets: [("1".to_string(), format!("N_{id}"))].into(),
            };
            p.pcb.footprints.insert(id.into(), fp);
        };
        add("SH1", "FRAME", 0.0, 0.0);
        for (i, x) in [-5.0, -1.0, 3.0].into_iter().enumerate() {
            add(&format!("R{}", i + 1), "R_0603", x, 2.0);
        }
        p
    }

    fn ring(f: &mut FootprintDef) {
        let inner = Rect::centered(Point::new(0, 0), mm(18.0), mm(14.0));
        f.courtyard = vec![CourtyardRegion {
            outline: CourtyardLoop::rect(f.courtyard_box()),
            holes: vec![CourtyardLoop::rect(inner)],
        }];
    }

    #[test]
    fn a_filled_frame_is_recognised_and_named() {
        let p = board(|_| {});
        let parts = courtyards(&p);
        assert_eq!(meetings(&parts).len(), 3);
        let frames = filled_frames(&parts);
        assert_eq!(frames.get("SH1"), Some(&3));
        assert!(filled_frame_hint(&p, &"SH1".into(), 3).contains("FRAME"));
        assert!((land_mm2(&p.library["FRAME"].footprint) - 320.0).abs() < 0.01);
    }

    #[test]
    fn parts_in_a_ring_are_judged_by_height() {
        let clash = |clear: Option<Nm>, tall: Option<Nm>| {
            let mut p = board(|f| {
                ring(f);
                f.body_cavity = Some(BodyCavity {
                    clear_height: clear,
                    ..Default::default()
                });
            });
            p.library.get_mut("R_0603").unwrap().footprint.body_height = tall;
            assert!(filled_frames(&courtyards(&p)).is_empty());
            let found = meetings(&courtyards(&p));
            found.into_iter().map(|m| m.clash).next()
        };
        // Does a 5.4 mm part fit under a 5.8 mm lid?
        assert_eq!(clash(Some(mm(5.8)), Some(mm(5.4))), None);
        assert!(matches!(
            clash(Some(mm(5.8)), Some(mm(5.8))),
            Some(Clash::TooTall { .. })
        ));
        for (clear, tall, missing) in [
            (None, Some(mm(1.0)), 1),
            (Some(mm(5.8)), None, 1),
            (None, None, 2),
        ] {
            match clash(clear, tall) {
                Some(Clash::Unknown { missing: m, .. }) => assert_eq!(m.len(), missing),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn overlaps_name_the_parts_the_place_and_the_nets() {
        let mut p = board(ring);
        p.library.get_mut("FRAME").unwrap().footprint.body_cavity = Some(BodyCavity {
            open_top: true,
            ..Default::default()
        });
        assert!(courtyard_overlaps(&p).is_empty());
        // R1 now stands across the left wall, over the pad of the frame.
        p.pcb.footprints.get_mut("R1").unwrap().position = Point::mm(-9.5, 0.0);
        let found = courtyard_overlaps(&p);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].refdes, ["R1", "SH1"]);
        assert!(found[0].meeting.is_error());
        assert!(found[0].nets.contains("N_SH1"), "{:?}", found[0].nets);
        let r = found[0].meeting.region;
        assert!(r.min.x >= mm(-10.0) && r.max.x <= mm(-8.0), "{r:?}");
    }
}
