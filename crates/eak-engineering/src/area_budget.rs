//! Does it fit? The courtyard area the parts on the schematic need against the area the board has
//! (ADR-0132), before a single part is placed: every part and courtyard is known once the
//! schematic is drawn, so a board that is too small shows here and not after an hour of placing.
//!
//! This is a budget, not a placement. Courtyards never fill an area completely, so an area counts
//! as full at [`FILL_LIMIT`]. A part without a footprint has an unknown area and is named, never
//! counted as zero.

use crate::placement_intel::{classify, Role};
use eak_core::geom::{polygon_area2, to_mm};
use eak_core::placed::courtyard_area_mm2;
use eak_core::{ComponentDef, FloorZone, Id, PadKind, Project, Rect, Side};
use serde::Serialize;
use std::collections::BTreeMap;

/// Share of an area its courtyards can take in practice, the rest being room for tracks, vias and
/// the shapes that do not tile. EAK default from dense designs; not a fabricator's figure.
/// `SetCourtyardFillLimit` replaces it for a project.
pub const FILL_LIMIT: f64 = 0.70;

/// What a set of parts needs, in courtyard area.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Need {
    pub parts: usize,
    /// Every courtyard, wherever the part goes.
    pub total_mm2: f64,
    /// Small surface-mount passives: likely able to go on the bottom.
    pub can_go_below_mm2: f64,
    /// Through-hole parts, whose pins take their room on both sides.
    pub both_sides_mm2: f64,
    /// Designators of parts without a footprint: their area is unknown and not in the sums.
    pub unknown: Vec<String>,
}

impl Need {
    /// Add `share` of what another set needs.
    fn take(&mut self, other: &Need, share: f64) {
        self.parts += other.parts;
        self.total_mm2 += other.total_mm2 * share;
        self.can_go_below_mm2 += other.can_go_below_mm2 * share;
        self.both_sides_mm2 += other.both_sides_mm2 * share;
        self.unknown.extend(other.unknown.iter().cloned());
    }

    fn add(&mut self, refdes: &str, def: Option<&ComponentDef>, below: bool) {
        self.parts += 1;
        let Some((def, area)) = def.and_then(|d| Some((d, courtyard_area_mm2(&d.footprint)?)))
        else {
            self.unknown.push(refdes.into());
            return;
        };
        self.total_mm2 += area;
        if def.footprint.pads.iter().any(|x| x.kind == PadKind::Tht) {
            self.both_sides_mm2 += area;
        } else if below || matches!(classify(refdes, Some(def)), Role::Passive) {
            self.can_go_below_mm2 += area;
        }
    }

    /// The fuller side when the passives are shared out between both sides as well as they can be.
    fn fuller_side_mm2(&self) -> f64 {
        let stays = self.total_mm2 - self.can_go_below_mm2;
        stays.max((self.total_mm2 + self.both_sides_mm2) / 2.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Every part fits on the top side.
    Fits,
    /// Only with passives on the bottom side.
    NeedsBothSides,
    /// Not even then.
    TooSmall,
    /// There is no outline to compare with.
    NoOutline,
    /// The known parts fit, but some parts have no footprint.
    Unknown,
}

/// The parts of one sheet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SheetNeed {
    pub sheet: String,
    #[serde(flatten)]
    pub need: Need,
    /// Share of the board's one side the courtyards of this sheet take.
    pub share_of_board_pct: Option<f64>,
}

/// A floorplan zone against the parts of its sheets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ZoneNeed {
    pub zone: String,
    pub owner: Option<String>,
    pub fit: Fit,
    /// One side of the zone.
    pub zone_mm2: f64,
    /// The parts of its sheets. The area of a sheet with several zones is shared out by their size.
    #[serde(flatten)]
    pub need: Need,
    pub fill_top_only_pct: f64,
    pub fill_both_sides_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Budget {
    pub fit: Fit,
    /// Fill of an area that counts as full.
    pub fill_limit_pct: f64,
    /// One side of the board, inside the outline and less its cut-outs.
    pub board_mm2: Option<f64>,
    pub need: Need,
    /// Everything on the top side.
    pub fill_top_only_pct: Option<f64>,
    /// The fuller side with passives on the bottom.
    pub fill_both_sides_pct: Option<f64>,
    /// Smallest board (width, height in mm) in the shape of the present one, or 4:3, that keeps to
    /// the limit with passives on both sides, and with every part on top.
    pub smallest_board_both_sides_mm: (f64, f64),
    pub smallest_board_top_only_mm: (f64, f64),
    pub sheets: Vec<SheetNeed>,
    /// The floorplan, zone by zone, by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<ZoneNeed>,
    /// Sheets with parts that no zone names, when there is a floorplan.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sheets_without_zone: Vec<String>,
    /// What to settle before placement starts; empty when everything fits.
    pub warnings: Vec<String>,
}

fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn percent(part: f64, whole: f64) -> f64 {
    tenth(part / whole.max(1e-9) * 100.0)
}

/// The smallest board with `room_mm2` on one side, in the shape of `shape` (width, height).
fn smallest(room_mm2: f64, share: f64, shape: (f64, f64)) -> (f64, f64) {
    // `share` of the box around the outline is board: an L-shaped one needs a larger box.
    let area = room_mm2 / share;
    let w = (area * shape.0 / shape.1).sqrt();
    (w.ceil(), (w * shape.1 / shape.0).ceil())
}

fn some_of(names: &[String]) -> String {
    const SHOWN: usize = 8;
    let head = names[..names.len().min(SHOWN)].join(", ");
    match names.len().saturating_sub(SHOWN) {
        0 => head,
        more => format!("{head} and {more} more"),
    }
}

/// The budget of `p`: the parts on its schematic against its board as it is now.
pub fn budget(p: &Project) -> Budget {
    let placed: BTreeMap<&Id, Side> = {
        let waiting = p.unplaced();
        let all = p.pcb.footprints.values();
        all.filter(|f| !waiting.contains(&f.id))
            .map(|f| (&f.symbol_id, f.side))
            .collect()
    };
    let mut need = Need::default();
    let mut by_sheet: BTreeMap<&Id, Need> = BTreeMap::new();
    let mut symbols: Vec<_> = p.schematic.symbols.values().collect();
    symbols.sort_by(|a, b| (&a.refdes, &a.id).cmp(&(&b.refdes, &b.id)));
    for s in symbols {
        let def = p.library.get(&s.component_id);
        let below = placed.get(&s.id) == Some(&Side::Bottom);
        need.add(&s.refdes, def, below);
        let sheet = by_sheet.entry(&s.sheet_id).or_default();
        sheet.add(&s.refdes, def, below);
    }
    let board = p.board_area_mm2().filter(|a| *a > 0.0);
    let bounds = Rect::from_points(&p.pcb.board.outline_path()).filter(|_| board.is_some());
    let shape = bounds.map_or((4.0, 3.0), |b| (to_mm(b.width()), to_mm(b.height())));
    let share = board.map_or(1.0, |a| (a / (shape.0 * shape.1)).clamp(0.05, 1.0));
    let (top, both) = (need.total_mm2, need.fuller_side_mm2());
    let limit = p
        .constraints
        .courtyard_fill_limit_pct
        .map_or(FILL_LIMIT, |v| v / 100.0);
    let fit = board.map_or(Fit::NoOutline, |a| fit_in(&need, a, limit));
    let zones = zones(p, &by_sheet, limit);
    let planned = |id: &Id| {
        let mut all = p.pcb.floor_zones.values();
        all.any(|z| z.sheets.contains(id))
    };
    let sheets_without_zone: Vec<String> = p
        .sheets_in_order()
        .into_iter()
        .filter(|s| !zones.is_empty() && by_sheet.contains_key(&s.id) && !planned(&s.id))
        .map(|s| s.name.clone())
        .collect();
    let sheets: Vec<SheetNeed> = p
        .sheets_in_order()
        .into_iter()
        .filter_map(|s| {
            let need = by_sheet.remove(&s.id)?;
            Some(SheetNeed {
                sheet: s.name.clone(),
                share_of_board_pct: board.map(|a| percent(need.total_mm2, a)),
                need: rounded(need),
            })
        })
        .collect();
    let mut b = Budget {
        fit,
        fill_limit_pct: tenth(limit * 100.0),
        board_mm2: board.map(tenth),
        fill_top_only_pct: board.map(|a| percent(top, a)),
        fill_both_sides_pct: board.map(|a| percent(both, a)),
        smallest_board_both_sides_mm: smallest(both / limit, share, shape),
        smallest_board_top_only_mm: smallest(top / limit, share, shape),
        need: rounded(need),
        sheets,
        zones,
        sheets_without_zone,
        warnings: vec![],
    };
    b.warnings = warnings(&b);
    b
}

/// Whether `need` fits an area of `mm2` a side.
fn fit_in(need: &Need, mm2: f64, limit: f64) -> Fit {
    if need.fuller_side_mm2() > mm2 * limit {
        Fit::TooSmall
    } else if need.total_mm2 > mm2 * limit {
        Fit::NeedsBothSides
    } else if !need.unknown.is_empty() {
        Fit::Unknown
    } else {
        Fit::Fits
    }
}

fn zones(p: &Project, by_sheet: &BTreeMap<&Id, Need>, limit: f64) -> Vec<ZoneNeed> {
    let size = |z: &FloorZone| polygon_area2(&z.outline).unsigned_abs() as f64 / 2e12;
    let mut of_sheet: BTreeMap<&Id, f64> = BTreeMap::new();
    for z in p.pcb.floor_zones.values() {
        for s in &z.sheets {
            *of_sheet.entry(s).or_default() += size(z);
        }
    }
    let one = |z: &FloorZone| {
        let mm2 = size(z);
        let mut need = Need::default();
        for s in &z.sheets {
            if let Some(n) = by_sheet.get(s) {
                need.take(n, mm2 / of_sheet[s].max(1e-9));
            }
        }
        ZoneNeed {
            zone: z.name.clone(),
            owner: z.owner.clone(),
            fit: fit_in(&need, mm2, limit),
            zone_mm2: tenth(mm2),
            fill_top_only_pct: percent(need.total_mm2, mm2),
            fill_both_sides_pct: percent(need.fuller_side_mm2(), mm2),
            need: rounded(need),
        }
    };
    let mut out: Vec<ZoneNeed> = p.pcb.floor_zones.values().map(one).collect();
    out.sort_by(|a, b| a.zone.cmp(&b.zone));
    out
}

fn rounded(mut n: Need) -> Need {
    for v in [
        &mut n.total_mm2,
        &mut n.can_go_below_mm2,
        &mut n.both_sides_mm2,
    ] {
        *v = tenth(*v);
    }
    n
}

fn warnings(b: &Budget) -> Vec<String> {
    let mut out = vec![];
    let (tw, th) = b.smallest_board_top_only_mm;
    let (bw, bh) = b.smallest_board_both_sides_mm;
    let limit = b.fill_limit_pct;
    let (top, both) = (
        b.fill_top_only_pct.unwrap_or(0.0),
        b.fill_both_sides_pct.unwrap_or(0.0),
    );
    let mut largest: Vec<&SheetNeed> = b.sheets.iter().collect();
    largest.sort_by(|x, y| y.need.total_mm2.total_cmp(&x.need.total_mm2));
    let largest: Vec<String> = largest
        .iter()
        .take(3)
        .map(|s| {
            let pct = s.share_of_board_pct.unwrap_or(0.0);
            format!("{} {pct:.0} %", s.sheet)
        })
        .collect();
    match b.fit {
        Fit::TooSmall => out.push(format!(
            "the parts do not fit this board: their courtyards fill {both:.0} % of the fuller side even with passives on the bottom ({top:.0} % with every part on top), and {limit:.0} % is the practical limit. Before placing, enlarge the board to at least {bw:.0} x {bh:.0} mm with parts on both sides or {tw:.0} x {th:.0} mm with every part on top, or drop parts. Largest: {}",
            largest.join(", ")
        )),
        Fit::NeedsBothSides => out.push(format!(
            "the parts do not fit on the top side alone: their courtyards fill {top:.0} % of it, and {limit:.0} % is the practical limit. Plan passives on the bottom ({both:.0} % on the fuller side), or enlarge the board to at least {tw:.0} x {th:.0} mm. Largest: {}",
            largest.join(", ")
        )),
        _ => {}
    }
    for z in &b.zones {
        let (name, top, both) = (&z.zone, z.fill_top_only_pct, z.fill_both_sides_pct);
        // One side of the zone at the limit, against what it has now.
        let wanted = z.zone_mm2 * both / limit;
        match z.fit {
            Fit::TooSmall => out.push(format!(
                "floorplan zone {name} is too small: the parts of its sheets fill {both:.0} % of its fuller side even with passives on the bottom ({top:.0} % with every part on top), and {limit:.0} % is the practical limit. Enlarge it from {:.0} to at least {wanted:.0} mm2, or give a sheet to another zone",
                z.zone_mm2
            )),
            Fit::NeedsBothSides => out.push(format!(
                "floorplan zone {name} takes its parts only with passives on the bottom: with every part on top they fill {top:.0} % of it, and {limit:.0} % is the practical limit"
            )),
            _ => {}
        }
    }
    if !b.sheets_without_zone.is_empty() {
        out.push(format!(
            "no floorplan zone names these sheets: {}",
            some_of(&b.sheets_without_zone)
        ));
    }
    if !b.need.unknown.is_empty() {
        out.push(format!(
            "the area of {} part(s) without a footprint is unknown and not counted: {}",
            b.need.unknown.len(),
            some_of(&b.need.unknown)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{Point, Rotation, SymbolInstance};

    fn project(parts: &[(&str, usize)], w: f64, h: f64) -> Project {
        let mut p = Project::new("budget");
        let sheet_id = p.first_sheet_id().unwrap().clone();
        for (part, count) in parts {
            let def = eak_core::builtin::get(part).unwrap();
            for _ in 0..*count {
                let id = format!("s{:03}", p.schematic.symbols.len());
                let refdes = format!("{}{}", def.refdes_prefix, p.schematic.symbols.len() + 1);
                let s = SymbolInstance {
                    id: id.clone(),
                    sheet_id: sheet_id.clone(),
                    component_id: def.id.clone(),
                    refdes,
                    value: String::new(),
                    position: Point::new(0, 0),
                    rotation: Rotation::R0,
                    mirror: false,
                    field_visibility: Default::default(),
                    field_placement: Default::default(),
                    tolerance_pct: None,
                    pin_uses: Default::default(),
                    converter_output: None,
                };
                p.schematic.symbols.insert(id, s);
            }
            p.library.insert(def.id.clone(), def);
        }
        if w > 0.0 {
            p.pcb.board.outline = vec![
                Point::mm(0.0, 0.0),
                Point::mm(w, 0.0),
                Point::mm(w, h),
                Point::mm(0.0, h),
            ];
        }
        p
    }

    fn area(part: &str) -> f64 {
        courtyard_area_mm2(&eak_core::builtin::get(part).unwrap().footprint).unwrap()
    }

    /// Regression: a board its parts could not fit on was found out after the synchronisation and
    /// an hour of placing; the schematic alone says it.
    #[test]
    fn a_board_too_small_for_its_parts_is_known_from_the_schematic() {
        let parts = [("AO4406A_SO-8", 10)];
        let need = 10.0 * area("AO4406A_SO-8");
        // A square board that ten of them fill to 108 %.
        let side = (need / 1.08).sqrt();
        let p = project(&parts, side, side);
        assert!(p.pcb.footprints.is_empty(), "nothing is synchronised");
        let b = budget(&p);
        assert_eq!(b.fit, Fit::TooSmall);
        assert_eq!(b.fill_both_sides_pct.unwrap().round(), 108.0);
        assert!(b.warnings[0].contains("108 %"), "{:?}", b.warnings);
        // The size it asks for is enough, and not wasteful.
        let (w, h) = b.smallest_board_both_sides_mm;
        let again = budget(&project(&parts, w, h));
        assert_eq!(again.fit, Fit::Fits, "{again:?}");
        assert!(again.fill_both_sides_pct.unwrap() > 60.0);
        assert!(again.warnings.is_empty());
    }

    #[test]
    fn passives_may_go_below_and_through_hole_parts_take_both_sides() {
        let need = 100.0 * area("R_0603");
        let side = (need / 1.2).sqrt();
        let b = budget(&project(&[("R_0603", 100)], side, side));
        assert_eq!(b.fit, Fit::NeedsBothSides);
        assert_eq!(b.fill_both_sides_pct.unwrap().round(), 60.0);
        let need = 20.0 * area("CONN_1x02_P2.54");
        let side = (need / 0.9).sqrt();
        let b = budget(&project(&[("CONN_1x02_P2.54", 20)], side, side));
        assert_eq!(b.fit, Fit::TooSmall, "{b:?}");
        assert_eq!(b.fill_both_sides_pct, b.fill_top_only_pct);
    }

    #[test]
    fn a_zone_too_small_for_its_sheets_is_named_and_a_shared_sheet_is_split() {
        let mut p = project(&[("AO4406A_SO-8", 10)], 200.0, 200.0);
        let sheet = p.first_sheet_id().unwrap().clone();
        let need = 10.0 * area("AO4406A_SO-8");
        let side = (need / 1.08).sqrt();
        let square = |id: &str, name: &str, at: f64, side: f64| FloorZone {
            id: id.into(),
            name: name.into(),
            outline: vec![
                Point::mm(at, 0.0),
                Point::mm(at + side, 0.0),
                Point::mm(at + side, side),
                Point::mm(at, side),
            ],
            owner: None,
            sheets: vec![sheet.clone()],
        };
        let zone = square("z1", "Power", 0.0, side);
        p.pcb.floor_zones.insert("z1".into(), zone);
        let b = budget(&p);
        assert_eq!((b.fit, b.zones[0].fit), (Fit::Fits, Fit::TooSmall));
        assert_eq!(b.zones[0].fill_top_only_pct.round(), 108.0);
        let named = |w: &String| w.contains("Power") && w.contains("108 %");
        assert!(b.warnings.iter().any(named), "{:?}", b.warnings);

        // A second zone of the same size takes half.
        let zone = square("z2", "Power 2", 100.0, side);
        p.pcb.floor_zones.insert("z2".into(), zone);
        let b = budget(&p);
        assert_eq!(b.zones[0].fill_top_only_pct.round(), 54.0);
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        // A stricter limit of the project counts for board and zones.
        p.constraints.courtyard_fill_limit_pct = Some(50.0);
        let b = budget(&p);
        assert_eq!((b.fill_limit_pct, b.zones[1].fit), (50.0, Fit::TooSmall));
        // A sheet no zone names is said so.
        for z in p.pcb.floor_zones.values_mut() {
            z.sheets.clear();
        }
        assert_eq!(budget(&p).sheets_without_zone.len(), 1);
    }

    #[test]
    fn a_part_without_a_footprint_is_unknown_and_not_zero() {
        let mut p = project(&[("R_0603", 3), ("C_0603", 1)], 50.0, 50.0);
        let f = &mut p.library.get_mut("C_0603").unwrap().footprint;
        f.pads.clear();
        (f.courtyard_half_w, f.courtyard_half_h) = (0, 0);
        let b = budget(&p);
        assert_eq!(b.fit, Fit::Unknown);
        assert_eq!(b.need.unknown, ["C4"]);
        assert!(b.warnings[0].contains("C4"), "{:?}", b.warnings);
    }

    #[test]
    fn without_an_outline_it_says_what_board_is_needed() {
        let b = budget(&project(&[("R_0603", 40)], 0.0, 0.0));
        assert_eq!(b.fit, Fit::NoOutline);
        assert_eq!(b.fill_top_only_pct, None);
        let (w, h) = b.smallest_board_top_only_mm;
        assert!(w * h * FILL_LIMIT >= b.need.total_mm2 && w >= h);
    }
}
