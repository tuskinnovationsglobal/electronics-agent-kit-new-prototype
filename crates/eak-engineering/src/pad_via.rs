//! Where a via and a short track can join a surface-mount pad to the plane of its net. DRC-042
//! names the place in its suggested fix.

use crate::copper::{core_center, distance, CopperItem, Core, ItemKind, Shape};
use crate::route_rules::BoardRules;
use crate::routing_intel::net_spec;
use eak_core::{Nm, Point, Project};

/// Farthest the edge of the via stands from the pad (mm).
const REACH_MM: f64 = 1.0;
const STEP_MM: f64 = 0.1;
const ANGLES: usize = 24;

/// A through via at `at`, and the width of the track from the middle of the pad to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadVia {
    pub from: Point,
    pub at: Point,
    pub drill: Nm,
    pub diameter: Nm,
    pub width: Nm,
}

/// Looks for such places on one board.
pub struct PadVias<'a> {
    p: &'a Project,
    copper: &'a [CopperItem],
    board: BoardRules<'a>,
}

impl<'a> PadVias<'a> {
    /// `copper` is the copper of `p`.
    pub fn new(p: &'a Project, copper: &'a [CopperItem]) -> PadVias<'a> {
        PadVias {
            p,
            copper,
            board: BoardRules::new(p),
        }
    }

    /// The place nearest to `pad` that keeps the routing rules, stays off the pads and vias of
    /// the net and satisfies `lands` (a via must meet the plane there).
    pub fn beside(&self, pad: &CopperItem, lands: impl Fn(Point) -> bool) -> Option<PadVia> {
        place(self.p, &self.board, self.copper, pad, lands)
    }
}

/// [`PadVias::beside`] on a board that may already hold new copper.
pub(crate) fn place(
    p: &Project,
    board: &BoardRules,
    copper: &[CopperItem],
    pad: &CopperItem,
    lands: impl Fn(Point) -> bool,
) -> Option<PadVia> {
    let spec = net_spec(p, &pad.net);
    let from = core_center(&pad.shape.core);
    let bb = pad.shape.bbox();
    // The track is no wider than the pad.
    let narrow = bb.width().min(bb.height());
    let width = spec
        .track_width
        .min(narrow)
        .max(p.constraints.min_track_width);
    let gap = spec.clearance.max(p.constraints.min_clearance) as f64;
    let via = board.via(&pad.net, spec.via_drill, spec.via_diameter);
    let track = board.track(&pad.net, pad.layer, width);
    let own: Vec<&CopperItem> = copper
        .iter()
        .filter(|i| i.net == pad.net && i.kind != ItemKind::Track)
        .collect();
    let far = bb.width().max(bb.height()) as f64 / 2e6 + REACH_MM;
    let rings = (far / STEP_MM).ceil() as usize + spec.via_diameter as usize / 200_000;
    for ring in 1..=rings {
        let radius = ring as f64 * STEP_MM * 1e6;
        for k in 0..ANGLES {
            let angle = k as f64 * std::f64::consts::TAU / ANGLES as f64;
            let at = Point::new(
                from.x + (radius * angle.cos()).round() as Nm,
                from.y + (radius * angle.sin()).round() as Nm,
            );
            let barrel = Shape {
                core: Core::Segment(at, at),
                radius: spec.via_diameter as f64 / 2.0,
            };
            let reach = distance(&barrel, &pad.shape);
            if reach < gap || reach > REACH_MM * 1e6 || !lands(at) {
                continue;
            }
            if own.iter().all(|i| distance(&barrel, &i.shape) >= gap)
                && via.clear(at, at, 0.0)
                && track.clear(from, at, 0.0)
            {
                return Some(PadVia {
                    from,
                    at,
                    drill: spec.via_drill,
                    diameter: spec.via_diameter,
                    width,
                });
            }
        }
    }
    None
}
