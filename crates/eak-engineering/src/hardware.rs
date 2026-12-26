//! Room for the screw head and washer at mounting holes and bolted lugs. One source for the pours
//! (`placement_intel::part_keepouts`), the autorouter (`copper::hole_obstacles`) and the DRC.
//!
//! The diameter is the library rating [`KEEPOUT_RATING`] (mm) of the part when it states one, else
//! an EAK default for the screw size: a pan head with a plain washer and a little play. The
//! defaults are not taken from a standard. Hexagon spacers and spring washers can need more.

use crate::placement_intel::{classify, identity, Role};
use eak_core::geom::mm;
use eak_core::{ComponentDef, FootprintInstance, Id, Nm, Point, Project};

/// Library rating (mm) that states the diameter to keep free of other copper.
pub const KEEPOUT_RATING: &str = "hardware_keepout_diameter";

/// Screw, largest clearance hole taken for it, keep-out diameter (mm).
static SCREWS: [(&str, f64, f64); 5] = [
    ("M2", 2.6, 4.5),
    ("M2.5", 3.1, 5.5),
    ("M3", 4.0, 7.0),
    ("M4", 5.0, 9.0),
    ("M5", 6.2, 11.0),
];
/// Smaller holes hold alignment pins, not screws.
const MIN_SCREW_HOLE_MM: f64 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Hardware {
    pub footprint_id: Id,
    pub refdes: String,
    /// Net of the hole; empty for a bare or unconnected one.
    pub net: String,
    pub center: Point,
    /// Diameter to keep free on both outer layers; `None` when neither the part nor the size of
    /// its hole gives one.
    pub keepout: Option<Nm>,
    /// Where the diameter comes from, for messages.
    pub basis: String,
}

/// Screw size named in a part's text, such as `LUG_M4_50A`.
fn named_screw(id: &str) -> Option<&'static (&'static str, f64, f64)> {
    id.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .find_map(|w| SCREWS.iter().find(|s| s.0 == w))
}

/// The hardware on `fp`, when it is a mounting hole or a lug for a bolt.
pub fn of(p: &Project, fp: &FootprintInstance, def: &ComponentDef) -> Option<Hardware> {
    let holes = def.footprint.pads.iter().filter(|x| x.drill.is_some());
    let pad = holes.max_by_key(|x| x.drill)?;
    let drill = pad.drill.filter(|d| *d >= mm(MIN_SCREW_HOLE_MM))?;
    let stated = def
        .ratings
        .iter()
        .find(|r| r.name == KEEPOUT_RATING && r.unit == "mm" && r.value.is_finite())
        .filter(|r| r.value > 0.0);
    let id = identity(def);
    let screw = named_screw(&id);
    let lug = screw.is_some()
        && ["LUG", "TERM", "STUD", "BOLT"]
            .iter()
            .any(|k| id.contains(k));
    let mounting = classify(&fp.refdes, Some(def)) == Role::MountingHole
        || id.contains("MOUNTINGHOLE")
        || id.contains("MOUNTING HOLE");
    if stated.is_none() && !mounting && !lug {
        return None;
    }
    let by_hole = || SCREWS.iter().find(|s| drill <= mm(s.1));
    let (keepout, basis) = match (stated, screw.or_else(by_hole)) {
        (Some(r), _) => (Some(mm(r.value)), format!("stated by {}", def.id)),
        (None, Some(s)) => (
            Some(mm(s.2)),
            format!("EAK default for an {} pan head with washer", s.0),
        ),
        (None, None) => (None, "no default for this hole size".into()),
    };
    Some(Hardware {
        footprint_id: fp.id.clone(),
        refdes: fp.refdes.clone(),
        net: fp.pad_nets.get(&pad.number).cloned().unwrap_or_default(),
        center: p.pad_position(fp, pad),
        keepout,
        basis,
    })
}

/// Every mounting hole and bolted lug on the board.
pub fn on_board(p: &Project) -> Vec<Hardware> {
    let parts = p.pcb.footprints.values();
    parts
        .filter_map(|fp| of(p, fp, p.library.get(&fp.component_id)?))
        .collect()
}

/// The circle of diameter `d` round `at` as a polygon that contains it.
pub fn circle(at: Point, d: Nm) -> Vec<Point> {
    const SIDES: usize = 32;
    let step = std::f64::consts::TAU / SIDES as f64;
    let r = d as f64 / 2.0 / (step / 2.0).cos();
    let corner = |i: usize| {
        let a = step * i as f64;
        Point::new(
            at.x + (r * a.cos()).round() as Nm,
            at.y + (r * a.sin()).round() as Nm,
        )
    };
    (0..SIDES).map(corner).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{builtin, Rotation, Side};

    fn hardware(edit: impl Fn(&mut ComponentDef)) -> Option<Hardware> {
        let mut p = Project::new("hardware");
        let mut def = builtin::get("MountingHole_M3").unwrap();
        edit(&mut def);
        let fp = FootprintInstance {
            id: "h1".into(),
            symbol_id: "s1".into(),
            component_id: def.id.clone(),
            refdes: "H1".into(),
            position: Point::mm(10.0, 10.0),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: [("1".to_string(), "GND".to_string())].into(),
            locked: false,
        };
        p.library.insert(def.id.clone(), def.clone());
        of(&p, &fp, &def)
    }

    #[test]
    fn the_keepout_follows_the_screw_and_a_stated_value_wins() {
        let h = hardware(|_| {}).unwrap();
        assert_eq!((h.keepout, h.net.as_str()), (Some(mm(7.0)), "GND"));
        let stated = hardware(|d| {
            d.ratings.push(eak_core::Rating {
                name: KEEPOUT_RATING.into(),
                value: 8.5,
                unit: "mm".into(),
                source: "DIN 125 washer".into(),
                verified: false,
            });
        });
        assert_eq!(stated.unwrap().keepout, Some(mm(8.5)));
        // A bolted lug, by the screw in its name.
        let lug = hardware(|d| {
            d.id = "LUG_M4_50A".into();
            d.name = "Lug".into();
            d.footprint.name = "LUG_M4_50A".into();
        });
        assert_eq!(lug.unwrap().keepout, Some(mm(9.0)));
        // No default for a large hole: unknown, not free.
        let large = hardware(|d| {
            d.id = "HOLE".into();
            d.name = "MountingHole".into();
            d.footprint.name = "HOLE".into();
            d.footprint.pads[0].drill = Some(mm(8.4));
        });
        assert_eq!(large.unwrap().keepout, None);
    }
}
