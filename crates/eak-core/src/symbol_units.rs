//! One symbol from the units of a multi-unit symbol. EAK places a part as one symbol, while a
//! library file draws each unit (the gates of a logic part, the banks of a controller) around its
//! own origin, so units taken as they are lie on top of each other.
//!
//! The units keep their order. They stand in a line across the direction most pins point in: below
//! each other when the pins are at the left and right, beside each other when they are at the top
//! and bottom. That way the pins stay at the outside of the symbol, where a wire reaches them; in
//! the other direction every inner pin would end between two bodies.

use crate::geom::{Nm, Point, Rect, Rotation};
use crate::graphic::Graphic;
use crate::library::{PinOrientation, SymbolPin};
use std::collections::BTreeMap;

/// Units move by whole steps of the schematic grid, so their pins stay on it.
const GRID: Nm = 2_540_000;
/// Least room between two units.
const GAP: Nm = 5_080_000;
/// Text height of a unit's name, and its distance from the unit.
const NAME: Nm = 1_270_000;

/// One unit at its own coordinates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unit {
    /// Drawn above the unit; empty for pins that belong to every unit.
    pub name: String,
    pub pins: Vec<SymbolPin>,
    pub graphics: Vec<Graphic>,
}

/// The units as one symbol, centred on its origin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arranged {
    pub pins: Vec<SymbolPin>,
    pub graphics: Vec<Graphic>,
    /// What a person should know about the result.
    pub notes: Vec<String>,
}

/// The letter schematics give unit `n`, counted from 1.
pub fn unit_name(n: u32) -> String {
    match u8::try_from(n) {
        Ok(k @ 1..=26) => char::from(b'A' + k - 1).to_string(),
        _ => n.to_string(),
    }
}

/// Two pins with different names on one point: a wire to one would join both. Library files stack
/// pins of one name on purpose (several grounds drawn as one), and those are one net anyway.
pub fn clash(pins: &[SymbolPin]) -> Option<(&SymbolPin, &SymbolPin)> {
    let mut seen: BTreeMap<Point, &SymbolPin> = BTreeMap::new();
    pins.iter().find_map(|p| {
        let first = *seen.entry(p.position).or_insert(p);
        (first.name != p.name).then_some((first, p))
    })
}

fn is_level(p: &SymbolPin) -> bool {
    matches!(p.orientation, PinOrientation::Left | PinOrientation::Right)
}

/// The end of the pin line at the body.
fn inner(p: &SymbolPin) -> Point {
    p.position.plus(match p.orientation {
        PinOrientation::Right => Point::new(p.length, 0),
        PinOrientation::Left => Point::new(-p.length, 0),
        PinOrientation::Up => Point::new(0, p.length),
        PinOrientation::Down => Point::new(0, -p.length),
    })
}

/// Corners of the box around a graphic; of a text, its anchor.
fn corners(g: &Graphic) -> Vec<Point> {
    match g {
        Graphic::Line { a, b, .. } => vec![*a, *b],
        Graphic::Polyline { points, .. } | Graphic::Polygon { points, .. } => points.clone(),
        Graphic::Rectangle { min, max, .. } => vec![*min, *max],
        Graphic::Arc { center, radius, .. } | Graphic::Circle { center, radius, .. } => {
            let r = Point::new(*radius, *radius);
            vec![center.minus(r), center.plus(r)]
        }
        Graphic::Text { position, .. } => vec![*position],
    }
}

/// The box around the drawn body, texts left out.
fn body(graphics: &[Graphic]) -> Option<Rect> {
    let drawn = graphics
        .iter()
        .filter(|g| !matches!(g, Graphic::Text { .. }));
    Rect::from_points(&drawn.flat_map(corners).collect::<Vec<_>>())
}

/// The box around pins and drawing.
fn extent(pins: &[SymbolPin], graphics: &[Graphic]) -> Option<Rect> {
    let ends = pins.iter().flat_map(|p| [p.position, inner(p)]);
    let all: Vec<Point> = ends.chain(graphics.iter().flat_map(corners)).collect();
    Rect::from_points(&all)
}

/// `g` a quarter turn counter-clockwise about the origin.
fn turned(g: &Graphic) -> Graphic {
    let turn = |p: Point| Rotation::R90.apply(p);
    let mut g = g.clone();
    match &mut g {
        Graphic::Line { a, b, .. } => (*a, *b) = (turn(*a), turn(*b)),
        Graphic::Polyline { points, .. } | Graphic::Polygon { points, .. } => {
            points.iter_mut().for_each(|p| *p = turn(*p));
        }
        Graphic::Rectangle { min, max, .. } => {
            let (a, b) = (turn(*min), turn(*max));
            *min = Point::new(a.x.min(b.x), a.y.min(b.y));
            *max = Point::new(a.x.max(b.x), a.y.max(b.y));
        }
        Graphic::Arc {
            center,
            start_deg,
            end_deg,
            ..
        } => {
            *center = turn(*center);
            *start_deg += 90.0;
            *end_deg += 90.0;
        }
        Graphic::Circle { center, .. } => *center = turn(*center),
        Graphic::Text {
            position, rotation, ..
        } => {
            *position = turn(*position);
            *rotation = rotation.next();
        }
    }
    g
}

impl Unit {
    fn turned(&self) -> Unit {
        let mut pins = self.pins.clone();
        for p in &mut pins {
            p.position = Rotation::R90.apply(p.position);
            p.orientation = match p.orientation {
                PinOrientation::Right => PinOrientation::Up,
                PinOrientation::Up => PinOrientation::Left,
                PinOrientation::Left => PinOrientation::Down,
                PinOrientation::Down => PinOrientation::Right,
            };
        }
        Unit {
            name: self.name.clone(),
            pins,
            graphics: self.graphics.iter().map(turned).collect(),
        }
    }
}

/// The largest grid step not above `v`.
fn down_to_grid(v: Nm) -> Nm {
    v.div_euclid(GRID) * GRID
}

/// Put the units into one symbol, in the order given.
pub fn arrange(units: &[Unit]) -> Arranged {
    let all = || units.iter().flat_map(|u| &u.pins);
    // Below each other, or beside each other.
    let below = all().filter(|p| is_level(p)).count() * 2 >= all().count();
    let mut out = Arranged::default();
    let mut lists = vec![];
    let mut at: Nm = 0;
    for u in units {
        // A unit whose pins all point along the line (a power unit with its supplies at the top and
        // bottom) is turned, or its pins would end between its neighbours.
        let along = !u.pins.is_empty() && u.pins.iter().all(|p| is_level(p) != below);
        let mut u = if along { u.turned() } else { u.clone() };
        let Some(b) = extent(&u.pins, &u.graphics) else {
            continue;
        };
        let by = match below {
            true => Point::new(0, down_to_grid(-at - b.max.y)),
            false => Point::new(-down_to_grid(b.min.x - at), 0),
        };
        at = match below {
            true => GAP - (b.min.y + by.y),
            false => b.max.x + by.x + GAP,
        };
        if !u.name.is_empty() {
            u.graphics.push(Graphic::Text {
                position: Point::new(b.center().x, b.max.y + NAME),
                text: u.name.clone(),
                size: NAME,
                rotation: Rotation::R0,
            });
        }
        let numbers: Vec<&str> = u.pins.iter().map(|p| p.number.as_str()).collect();
        let name = match u.name.as_str() {
            "" => "pins of every unit".to_string(),
            n => format!("unit {n}"),
        };
        lists.push(format!("{name}: {}", numbers.join(", ")));
        for p in &mut u.pins {
            p.position = p.position.plus(by);
        }
        out.graphics
            .extend(u.graphics.iter().map(|g| g.translated(by)));
        out.pins.append(&mut u.pins);
    }
    out.notes.push(format!(
        "{} units drawn as one symbol, one {} the other ({})",
        units.iter().filter(|u| !u.name.is_empty()).count(),
        if below { "below" } else { "beside" },
        lists.join("; ")
    ));
    if let Some(b) = body(&out.graphics) {
        // The body of a symbol is the box around its whole drawing. A narrow unit's pins get longer
        // until they end outside it.
        for p in &mut out.pins {
            let short = match p.orientation {
                PinOrientation::Right => p.position.x - b.min.x,
                PinOrientation::Left => b.max.x - p.position.x,
                PinOrientation::Up => p.position.y - b.min.y,
                PinOrientation::Down => b.max.y - p.position.y,
            };
            if is_level(p) == below && short > 0 {
                let end = inner(p);
                p.length += -down_to_grid(-short);
                let back = inner(p).minus(end);
                p.position = p.position.minus(back);
            }
        }
        let within = |p: &&SymbolPin| {
            let q = p.position;
            b.min.x < q.x && q.x < b.max.x && b.min.y < q.y && q.y < b.max.y
        };
        let inside = out.pins.iter().filter(within);
        let inside: Vec<&str> = inside.map(|p| p.number.as_str()).collect();
        if !inside.is_empty() {
            out.notes.push(format!(
                "pins {} end between two units: a wire to them crosses the outline of the symbol",
                inside.join(", ")
            ));
        }
    }
    if let Some(b) = extent(&out.pins, &out.graphics) {
        let c = b.center();
        let by = Point::new(-down_to_grid(c.x), -down_to_grid(c.y));
        for p in &mut out.pins {
            p.position = p.position.plus(by);
        }
        out.graphics = out.graphics.iter().map(|g| g.translated(by)).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::PinType;

    fn pin(number: &str, at: (f64, f64), orientation: PinOrientation) -> SymbolPin {
        let at = Point::mm(at.0, at.1);
        SymbolPin {
            length: 2_540_000,
            orientation,
            ..SymbolPin::new(number, number, PinType::Passive, at)
        }
    }

    fn unit(n: u32, half_w: f64, pins: Vec<SymbolPin>) -> Unit {
        Unit {
            name: unit_name(n),
            pins,
            graphics: vec![Graphic::body_box(crate::geom::mm(half_w), 2_540_000)],
        }
    }

    #[test]
    fn pins_at_top_and_bottom_put_the_units_beside_each_other() {
        let contact = |n: u32, a: &str, b: &str| {
            let top = pin(a, (0.0, 5.08), PinOrientation::Down);
            let bottom = pin(b, (0.0, -5.08), PinOrientation::Up);
            unit(n, 2.54, vec![top, bottom])
        };
        let a = arrange(&[contact(1, "1", "2"), contact(2, "3", "4")]);
        let ys: Vec<Nm> = a.pins.iter().map(|p| p.position.y).collect();
        assert_eq!((ys[0], ys[1]), (ys[2], ys[3]));
        assert!(a.pins[2].position.x - a.pins[0].position.x >= 5_080_000 + GAP);
        assert!(a.notes[0].contains("one beside the other"), "{:?}", a.notes);
        assert_eq!(a.notes.len(), 1, "{:?}", a.notes);
    }

    #[test]
    fn a_narrow_units_pins_reach_past_the_widest_body() {
        let gate = |n: u32, half: f64, a: &str, b: &str| {
            let left = pin(a, (-half - 2.54, 0.0), PinOrientation::Right);
            let right = pin(b, (half + 2.54, 0.0), PinOrientation::Left);
            unit(n, half, vec![left, right])
        };
        let a = arrange(&[gate(1, 10.16, "1", "2"), gate(2, 2.54, "3", "4")]);
        let b = body(&a.graphics).unwrap();
        for p in &a.pins {
            assert!(p.position.x <= b.min.x || p.position.x >= b.max.x, "{p:?}");
            assert_eq!(p.position.x % GRID, 0, "{p:?}");
        }
        // The line still starts at its own body.
        assert_eq!(inner(&a.pins[2]).x - inner(&a.pins[3]).x, -5_080_000);
    }

    #[test]
    fn a_pin_that_has_to_end_inside_is_named() {
        let mixed = |n: u32, a: &str, b: &str| {
            let left = pin(a, (-5.08, 0.0), PinOrientation::Right);
            let right = pin(&format!("{a}x"), (5.08, 0.0), PinOrientation::Left);
            unit(
                n,
                2.54,
                vec![left, right, pin(b, (0.0, -5.08), PinOrientation::Up)],
            )
        };
        let a = arrange(&[mixed(1, "1", "2"), mixed(2, "3", "4")]);
        assert!(
            a.notes[1].starts_with("pins 2 end between"),
            "{:?}",
            a.notes
        );
    }

    #[test]
    fn only_pins_of_different_names_clash() {
        let mut two = vec![
            pin("1", (0.0, 0.0), PinOrientation::Right),
            pin("2", (0.0, 0.0), PinOrientation::Right),
        ];
        assert!(clash(&two).is_some());
        two[1].name = "1".into();
        assert!(clash(&two).is_none());
    }

    #[test]
    fn units_are_lettered_as_in_a_schematic() {
        assert_eq!([1, 5, 26, 27].map(unit_name), ["A", "E", "Z", "27"]);
    }
}
