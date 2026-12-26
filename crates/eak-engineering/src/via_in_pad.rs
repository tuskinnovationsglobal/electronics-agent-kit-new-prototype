//! Vias on surface-mount pads (DRC-036): solder runs down an unfilled via while the part is
//! soldered. Shared by the autorouter, which keeps off ordinary pads, and the DRC.

use crate::copper::{distance, CopperItem, Core, ItemKind, Shape};
use eak_core::library::{FootprintDef, PadDef, PadShape};
use eak_core::{CopperLayer, Id, Nm, PadKind, Point, Project, Stackup};

/// Round pads a footprint needs to count as a ball grid.
const BALLS: usize = 9;
/// A pad at the centre of its part, at least this wide both ways, is an exposed (thermal) pad.
const EXPOSED_NM: Nm = 1_000_000;
/// So is any pad at least this wide both ways, such as a regulator tab.
const TAB_NM: Nm = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadUse {
    Ordinary,
    /// A ball of a ball grid.
    Ball,
    /// An exposed pad or a tab, which is meant to have thermal vias.
    Thermal,
}

/// An SMD pad on the board.
pub struct SmdPad<'a> {
    pub item: &'a CopperItem,
    pub usage: PadUse,
}

impl SmdPad<'_> {
    pub fn footprint(&self) -> &Id {
        &self.item.object_id
    }
    pub fn shape(&self) -> &Shape {
        &self.item.shape
    }
    /// Whether a round of `diameter` at `at`, on the layers `from` to `to`, overlaps the pad. 2 nm
    /// of slack for rounding: copper that only meets the pad's edge is a joint.
    pub fn under(
        &self,
        stack: &Stackup,
        (at, diameter): (Point, Nm),
        (from, to): (CopperLayer, CopperLayer),
    ) -> bool {
        let span = stack.index_of(from)..=stack.index_of(to);
        let round = Shape {
            core: Core::Segment(at, at),
            radius: diameter as f64 / 2.0,
        };
        span.contains(&stack.index_of(self.item.layer)) && distance(&round, self.shape()) < -2.0
    }
}

impl SmdPad<'_> {
    /// Whether a via of `diameter` never fits on the pad, filled or not: a land narrower than it.
    /// Balls are left out: filled vias in small balls are usual.
    pub fn too_small_for(&self, diameter: Nm) -> bool {
        let bb = self.shape().bbox();
        self.usage == PadUse::Ordinary && bb.width().min(bb.height()) < diameter
    }

    /// Whether a hole of `drill` at `at` lies wholly inside the pad.
    pub fn encloses(&self, at: Point, drill: Nm) -> bool {
        const AROUND: u32 = 32;
        let r = drill as f64 / 2.0 - 2.0;
        (0..AROUND).all(|k| {
            let angle = f64::from(k) * std::f64::consts::TAU / f64::from(AROUND);
            let (x, y) = (r * angle.cos(), r * angle.sin());
            self.shape()
                .contains(Point::new(at.x + x as Nm, at.y + y as Nm))
        })
    }
}

fn usage(def: &FootprintDef, pad: &PadDef) -> PadUse {
    let smd = def.pads.iter().filter(|x| x.kind == PadKind::Smd);
    let round = smd.filter(|x| x.shape == PadShape::Circle).count();
    if pad.shape == PadShape::Circle && round >= BALLS {
        return PadUse::Ball;
    }
    let side = pad.size_x.min(pad.size_y);
    let axis = |of: fn(&PadDef) -> Nm| -> Nm {
        let lo = def.pads.iter().map(of).min().unwrap_or(0);
        let hi = def.pads.iter().map(of).max().unwrap_or(0);
        ((lo + hi) / 2 - of(pad)).abs()
    };
    let (dx, dy) = (axis(|x| x.position.x), axis(|x| x.position.y));
    let central = dx < pad.size_x / 2 && dy < pad.size_y / 2;
    if side >= TAB_NM || (side >= EXPOSED_NM && def.pads.len() >= 5 && central) {
        PadUse::Thermal
    } else {
        PadUse::Ordinary
    }
}

/// The SMD pads among `copper`, the copper of `p`.
pub fn smd_pads<'a>(p: &Project, copper: &'a [CopperItem]) -> Vec<SmdPad<'a>> {
    let pads = copper.iter().filter(|it| it.kind == ItemKind::Pad);
    pads.filter_map(|item| {
        let fp = p.pcb.footprints.get(&item.object_id)?;
        let def = &p.library.get(&fp.component_id)?.footprint;
        let pad = def.pads.iter().find(|x| x.number == item.sub)?;
        (pad.kind == PadKind::Smd).then(|| SmdPad {
            item,
            usage: usage(def, pad),
        })
    })
    .collect()
}
