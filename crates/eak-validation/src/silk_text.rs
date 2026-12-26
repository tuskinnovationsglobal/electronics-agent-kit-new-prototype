//! DRC-038: silkscreen text that will not read on the board. The legend is clipped off mask
//! openings and to the board (`eak_engineering::silk`), so text that crosses one of them loses
//! ink; text over other ink is a blot; a designator without a free slot is not printed at all. A
//! part that can be soldered the wrong way round needs its pin-1 dot, outside its outline.

use crate::report::{finding, rule, Finding, RuleInfo, Severity::Warning};
use eak_core::geom::to_mm;
use eak_core::{Project, Side};
use eak_engineering::copper::distance;
use eak_engineering::placement_intel::oriented;
use eak_engineering::silk::{self, BoardEdge, Stroke};

const RULE: &str = "DRC-038";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Silkscreen over pad or exposed copper, overlapping silkscreen, or silkscreen off board",
        format!(
            "every reference designator has a free slot around its part at a height of at least {} mm; PCB text keeps {} mm to mask openings and {} mm to the board edge and crosses no part outline, pin-1 dot or other PCB text; ICs, connectors, diodes, LEDs, crystals with more than two pads and polarised capacitors have a pin-1 mark outside the part outline",
            to_mm(silk::MIN_TEXT_HEIGHT),
            to_mm(silk::MASK_CLEARANCE),
            to_mm(silk::EDGE_CLEARANCE)
        ),
        "EAK default (common fabricator practice; unverified)",
    )
}

pub(crate) fn check(p: &Project) -> Vec<Finding> {
    let mut f = vec![];
    let edge = BoardEdge::new(p);
    let waiting = p.unplaced();
    for side in [Side::Top, Side::Bottom] {
        let dots = silk::pin1_dots(p, side);
        for fp in p.pcb.footprints.values().filter(|x| x.side == side) {
            let def = p.library.get(&fp.component_id);
            let needed = def.is_some_and(|d| oriented(&fp.refdes, d));
            if waiting.contains(&fp.id) || !needed {
                continue;
            }
            if let Some((_, dot)) = dots.iter().find(|(id, _)| *id == fp.id) {
                if silk::dot_inside_outline(p, fp, dot) {
                    f.push(
                        finding(
                            RULE,
                            Warning,
                            format!(
                                "the pin-1 mark of {} is inside the part outline on the {side:?} silkscreen: the body can hide it once the part is soldered, and no place outside the outline near pad 1 is free",
                                fp.refdes
                            ),
                            vec![fp.id.clone()],
                            Some(dot.a),
                        )
                        .key("pin1-inside")
                        .fix(format!("Leave about 0.6 mm free beside pad 1 of {}.", fp.refdes)),
                    );
                }
                continue;
            }
            f.push(
                finding(
                    RULE,
                    Warning,
                    format!(
                        "{} has no pin-1 mark on the {side:?} silkscreen: its footprint has no single pad 1 (or A1), or no place near that pad is free of pads, other parts and the board edge",
                        fp.refdes
                    ),
                    vec![fp.id.clone()],
                    Some(fp.position),
                )
                .key("pin1")
                .fix(format!(
                    "Leave about 0.6 mm free beside pad 1 of {}, or number its first pad 1.",
                    fp.refdes
                )),
            );
        }
        for id in silk::labels(p, side).lost {
            let fp = &p.pcb.footprints[&id];
            f.push(
                finding(
                    RULE,
                    Warning,
                    format!(
                        "no room on the {side:?} silkscreen for the designator of {}: every place around the part is over a pad, another part, other silkscreen or the board edge, so it is not printed",
                        fp.refdes
                    ),
                    vec![id.clone()],
                    Some(fp.position),
                )
                .key("designator")
                .fix(format!(
                    "Leave about {} mm free on one side of {}.",
                    to_mm(silk::TEXT_GAP + silk::TEXT_HEIGHT + silk::EDGE_CLEARANCE),
                    fp.refdes
                )),
            );
        }
        let texts: Vec<_> = p
            .pcb
            .texts
            .values()
            .filter(|t| t.layer.silk_side() == Some(side))
            .map(|t| (t, silk::text_ink(t, side)))
            .collect();
        if texts.is_empty() {
            continue;
        }
        let openings = silk::mask_openings(p, side.copper());
        let outlines = silk::part_strokes(p, side);
        for (i, (t, ink)) in texts.iter().enumerate() {
            let cut = |s: &Stroke, left: Vec<Stroke>| left != [*s];
            let meets = |other: &[Stroke]| {
                let near = |a: &Stroke, b: &Stroke| {
                    a.shape().bbox().intersects(&b.shape().bbox())
                        && distance(&a.shape(), &b.shape()) <= 0.0
                };
                ink.iter().any(|a| other.iter().any(|b| near(a, b)))
            };
            let mut problems = vec![];
            let over_pad = |s: &Stroke| cut(s, silk::clip(s, &openings, silk::MASK_CLEARANCE));
            if ink.iter().any(over_pad) {
                problems.push(("pad", "runs over a pad and is cut there".to_string(), None));
            }
            if ink.iter().any(|s| cut(s, edge.clip(s))) {
                let what = "runs past the board edge or a cut-out and is cut there";
                problems.push(("edge", what.to_string(), None));
            }
            if meets(&outlines) {
                problems.push(("outline", "crosses a part outline".to_string(), None));
            }
            for (other, theirs) in &texts[i + 1..] {
                if meets(theirs) {
                    let what = format!("overlaps the text \"{}\" ({})", other.text, other.id);
                    problems.push(("text", what, Some(other.id.clone())));
                }
            }
            for (key, what, other) in problems {
                let mut objects = vec![t.id.clone()];
                objects.extend(other);
                f.push(
                    finding(
                        RULE,
                        Warning,
                        format!("{side:?} silkscreen text \"{}\" ({}) {what}", t.text, t.id),
                        objects,
                        Some(t.position),
                    )
                    .key(key)
                    .fix(format!("Move or shrink {}.", t.id)),
                );
            }
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{DrawLayer, FootprintInstance, PcbText, Point, Rotation};

    fn text(id: &str, x: f64, y: f64) -> PcbText {
        PcbText {
            id: id.into(),
            layer: DrawLayer::TopSilk,
            position: Point::mm(x, y),
            text: "AB".into(),
            size: silk::TEXT_HEIGHT,
            stroke_width: 0,
            rotation: Rotation::R0,
        }
    }

    /// 20 x 20 mm board with one 0603 resistor in the middle.
    fn board() -> Project {
        let mut p = Project::new("silk-text");
        let c = Point::mm;
        p.pcb.board.outline = vec![c(0.0, 0.0), c(20.0, 0.0), c(20.0, 20.0), c(0.0, 20.0)];
        let def = eak_core::builtin::get("R_0603").unwrap();
        p.pcb.footprints.insert(
            "fp_1".into(),
            FootprintInstance {
                id: "fp_1".into(),
                symbol_id: "sym_1".into(),
                component_id: def.id.clone(),
                refdes: "R1".into(),
                position: c(10.0, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                locked: false,
                pad_nets: Default::default(),
            },
        );
        p.library.insert(def.id.clone(), def);
        p
    }

    fn messages(p: &Project) -> Vec<String> {
        check(p).into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn text_over_a_pad_an_edge_or_other_text_is_reported() {
        let mut p = board();
        p.pcb.texts.insert("ok".into(), text("ok", 4.0, 4.0));
        assert!(messages(&p).is_empty(), "{:?}", messages(&p));

        for (id, x, y) in [("pad", 9.2, 9.5), ("edge", 19.8, 15.0), ("over", 4.5, 4.0)] {
            p.pcb.texts.insert(id.into(), text(id, x, y));
        }
        let m = messages(&p);
        let has = |id: &str, what: &str| m.iter().any(|m| m.contains(id) && m.contains(what));
        assert!(has("(pad)", "over a pad"), "{m:?}");
        assert!(has("(edge)", "past the board edge"), "{m:?}");
        assert!(has("(ok)", "overlaps the text"), "{m:?}");
        assert!(check(&p).iter().all(|f| f.rule_id == RULE));
    }

    #[test]
    fn an_oriented_part_without_a_pin_1_mark_is_reported() {
        let mut p = board();
        let def = eak_core::builtin::get("LED_0603").unwrap();
        let fp = p.pcb.footprints.get_mut("fp_1").unwrap();
        (fp.component_id, fp.refdes) = (def.id.clone(), "D1".into());
        let id = def.id.clone();
        p.library.insert(id.clone(), def);
        assert!(messages(&p).is_empty(), "{:?}", messages(&p));

        // Neither pad is pin 1: no dot is drawn, and the part is named.
        for (pad, name) in [(0, "K"), (1, "A")] {
            let def = p.library.get_mut(&id).unwrap();
            def.footprint.pads[pad].number = name.into();
        }
        let f = check(&p);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].message.starts_with("D1 has no pin-1 mark"), "{f:?}");
        // A part over the board edge is placed (ADR-0132) and judged; one beside the board waits.
        let mut edge = p.clone();
        for (x, found) in [(20.2, 1), (60.0, 0)] {
            edge.pcb.footprints.get_mut("fp_1").unwrap().position = Point::mm(x, 10.0);
            let mark = |m: &&String| m.contains("no pin-1 mark");
            assert_eq!(messages(&edge).iter().filter(mark).count(), found, "{x}");
        }

        // A resistor fits either way round.
        let def = p.library.get_mut("R_0603").unwrap();
        def.footprint.pads[0].number = "X".into();
        let fp = p.pcb.footprints.get_mut("fp_1").unwrap();
        (fp.component_id, fp.refdes) = ("R_0603".into(), "R1".into());
        assert!(messages(&p).is_empty(), "{:?}", messages(&p));
    }

    #[test]
    fn a_pin_1_mark_inside_the_part_outline_is_reported() {
        let mut p = board();
        let c = Point::mm;
        p.pcb.board.outline = vec![c(0.0, 0.0), c(40.0, 0.0), c(40.0, 40.0), c(0.0, 40.0)];
        let def = eak_core::builtin::get("ATTINY85_SOIC-8").unwrap();
        let mut ic = p.pcb.footprints["fp_1"].clone();
        (ic.component_id, ic.refdes) = (def.id.clone(), "U1".into());
        (ic.position, ic.rotation) = (c(20.0, 20.0), Rotation::R90);
        p.library.insert(def.id.clone(), def);
        p.pcb.footprints.insert(ic.id.clone(), ic.clone());
        assert!(messages(&p).is_empty(), "{:?}", messages(&p));

        // The same part all round, 0.2 mm away: the mark of U1 has only the place under its body.
        for i in (0..9).filter(|i| *i != 4) {
            let mut other = ic.clone();
            (other.id, other.refdes) = (format!("near_{i}"), format!("U{}", i + 10));
            let (dx, dy) = ((i % 3 - 1) as f64 * 5.6, (i / 3 - 1) as f64 * 7.6);
            other.position = c(20.0 + dx, 20.0 + dy);
            p.pcb.footprints.insert(other.id.clone(), other);
        }
        let m = messages(&p);
        let inside = |m: &&String| m.starts_with("the pin-1 mark of U1 is inside the part outline");
        assert_eq!(m.iter().filter(inside).count(), 1, "{m:?}");
        assert!(!m.iter().any(|m| m.contains("no pin-1 mark")), "{m:?}");
    }

    #[test]
    fn a_designator_that_is_not_printed_is_reported() {
        let mut p = board();
        let c = Point::mm;
        p.pcb.board.outline = vec![c(8.0, 8.8), c(12.0, 8.8), c(12.0, 11.2), c(8.0, 11.2)];
        let f = check(&p);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].message.contains("designator of R1"));
        assert_eq!(f[0].objects, vec!["fp_1".to_string()]);
    }
}
