//! `LayoutSchematic`: place and wire one sheet again from its netlist (ADR-0076).
//!
//! 1. **Cluster.** Every part with more than two pins and every connector anchors a block. A
//!    decoupling capacitor joins the IC supply pin it serves; any other two-pin part joins the
//!    block it shares the most signal nets with. A schematic group, such as a circuit block, stays
//!    together: its parts join only blocks of the group, and those are packed as one unit.
//! 2. **Build each block on its own canvas.** Anchor first, then its parts one at a time at the
//!    nearest free place where they can really be wired, grounds down and supplies up. A grid
//!    router draws the wires; nets that leave the block get a label on a short stub, supplies and
//!    grounds a power port.
//!    Two or more capacitors of one supply stand in a row between a supply and a ground line.
//! 3. **Arrange** the finished blocks in framed, titled functions (ADR-0112): power entry and
//!    regulators left, the main IC in the middle, outputs right. Blocks meet only through labels,
//!    so this cannot touch a connection. What does not fit gets a larger sheet, then more sheets.
//! 4. **Prove** that the netlist is the one before. Any difference refuses the command. All work
//!    happens on a copy.
//!
//! Symbols the command keeps (ADR-0134) count as parts of another sheet that happen to be drawn on
//! this one: they and the wires between them stay, the rest is packed round them, and a net that
//! goes from one to the other is joined by labels.
//!
//! The shapes that must not overlap are those of `eak_engineering::schematic_draw`, the same ones
//! the readability report measures. The result does not depend on where the parts were, except
//! that a capacitor drawn at an IC stays with that IC.

use crate::command::{pin_stub, Applied, CommandError};
use crate::sheet_arrange::{arrange, Cell, HEAD, PAD};
use crate::tidy::{islands, natural_key, near, prove_unchanged, wires_join};
use eak_core::geom::{segments_intersect, to_mm};
use eak_core::*;
use eak_engineering::decoupling;
use eak_engineering::netlist::{self, Netlist, PinRef};
use eak_engineering::schematic_draw::{self as draw, pos, Bounds, Pos, Role, Shape};
use eak_validation::{readability, Severity};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Schematic grid: every symbol origin and wire end is a multiple of it.
const G: Nm = 1_270_000;
const G_MM: f64 = 1.27;
/// Free space between a new symbol and anything else, mm. The next one is used when a block has
/// no room for all its labels with the first.
const GAPS: [f64; 6] = [1.0, 1.8, 3.2, 5.6, 0.4, 9.0];
/// Free space between the symbol of a port and the wires, pins and parts of other nets, mm.
const CLEAR: f64 = 0.3;
/// Free space between the blocks of one unit, mm.
const UNIT_GAP: f64 = 5.0;
/// A capacitor drawn this close to a supply pin belongs to that IC, mm.
const BESIDE: f64 = 20.0;
/// Most capacitors in one row between a supply and a ground line.
const ROW: usize = 6;
/// How far from its supply pin, in grid steps, a row of capacitors is tried.
const ROW_WINDOW: Nm = 64;
/// Least distance of a row in line with its pin, in grid steps.
const ROW_NEAR: Nm = 4;
/// Cost, in grid steps, of a part in no line with another one of its block.
const RAGGED: Nm = 9;
/// Extra cost of a part of a current path to the left of the part it starts from.
const BACKWARDS: Nm = 40;
/// Readability findings named in the answer to a layout.
const TOLD: usize = 4;
/// Most pins of a supply that is wired as part of a current path.
const PATH_PINS: usize = 8;
/// Longest wire of a supply on a current path.
const PATH_LIMIT: u32 = 90;
/// A chain of larger parts: most parts, most pins of the part that follows and of the one it
/// follows, and most parts on a net that joins them.
const CHAIN_PARTS: usize = 6;
const CHAIN_SMALL: usize = 10;
const CHAIN_PINS: usize = 24;
const CHAIN_NET: usize = 3;
/// Landscape sheets a crowded layout may move to: A4 and A3, and A2 and A1 when it cannot be
/// split over several sheets.
pub(crate) const SHEETS: [(Nm, Nm); 2] = [A4_LANDSCAPE, (420_000_000, 297_000_000)];
pub(crate) const LARGE_SHEETS: [(Nm, Nm); 2] =
    [(594_000_000, 420_000_000), (841_000_000, 594_000_000)];
/// Ids of the frame and the title around a function. The layout owns these drawings: it draws them
/// again each time and leaves all others alone.
const FRAME: &str = "frm_";
const TITLE: &str = "frt_";
/// Longest title of a function, characters.
const TITLE_LENGTH: usize = 32;
/// How sure the place of a capacitor is that is wired to an IC but not drawn beside it.
const WIRED: u8 = 2;
/// Grid steps kept free in front of a pin that is not wired yet: while the stubs of the anchor are
/// drawn, and while parts are placed around it.
const HOLD_LONG: Nm = 8;
const HOLD: Nm = 4;
/// How far, in grid steps, parts are tried around the pins they connect to.
const WINDOW: Nm = 26;
/// Free places tried with real wiring: the nearest ones, then as many that are `SPREAD` grid
/// steps away from every place that failed.
const ATTEMPTS: usize = 24;
const SPREAD: Nm = 4;
/// Router costs: grid step, bend, crossing of another net.
const STEP: u32 = 2;
const BEND: u32 = 5;
const CROSS: u32 = 20;
/// Ways to draw a block that are tried side by side; the neatest result stays.
const STYLES: [Style; 8] = [
    Style::new(RAGGED, 8, CROSS, false),
    Style::new(RAGGED, 8, CROSS, true),
    Style::new(2, 8, 3 * CROSS, false),
    Style::new(RAGGED, 20, 2 * CROSS, false),
    Style::new(2 * RAGGED, 3, CROSS, true),
    Style::new(2, 14, CROSS / 2, true),
    Style::new(RAGGED, 8, CROSS, false).avoiding([true, true, false, false]),
    Style::new(RAGGED, 8, CROSS, false).avoiding([false, false, true, true]),
];
/// Neighbours on a wire up to so many grid steps apart and off each other look like a crooked row.
const ROW_WIDE: Nm = 20;
const ROW_OFF: Nm = 10;
/// Cost of a part beside one it is in series with.
const FOLDED: Nm = 16;
/// Cost of a turn a style avoids.
const TURNED: Nm = 12;
/// Longest way round a part to join two of its own pins, instead of naming both (cost).
const ROUND_LIMIT: u32 = 60;
/// Free space around a larger part that joins the function of another one, mm.
const AIR: f64 = 7.0;
/// Longest wire inside a block, and longest wire between two pins of one supply (cost).
const WIRE_LIMIT: u32 = 220;
const SUPPLY_LIMIT: u32 = 24;
/// Longest stub of a label or port (cost in grid steps).
const STUB_LIMIT: Nm = 44;
/// How far a stub may turn aside, in grid steps.
const SIDEWAYS: Nm = 8;

/// A unit step on the sheet, Y up.
type Dir = (Nm, Nm);
const DIRS: [Dir; 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
const UP: Dir = (0, 1);
const DOWN: Dir = (0, -1);

fn step(at: Point, d: Dir, n: Nm) -> Point {
    Point::new(at.x + d.0 * n * G, at.y + d.1 * n * G)
}

fn on_grid(p: Point) -> bool {
    p.x % G == 0 && p.y % G == 0
}

fn moved(b: Bounds, (dx, dy): Pos) -> Bounds {
    Bounds::new(b.x0 + dx, b.y0 + dy, b.x1 + dx, b.y1 + dy)
}

/// Whether segment `a`-`b` runs through the box.
fn runs_through(b: &Bounds, s: &Seg) -> bool {
    b.length_inside(pos(s.a), pos(s.b)) > 0.0
}

/// The symbols of `sheet` that stay where they are: those in `keep`, or all but those in `only`.
pub(crate) fn kept_symbols(
    p: &Project,
    sheet: &Id,
    keep: &[Id],
    only: Option<&[Id]>,
) -> Result<BTreeSet<Id>, CommandError> {
    if !keep.is_empty() && only.is_some() {
        return Err(CommandError::Invalid(
            "layout: give `keep` or `only`, not both".into(),
        ));
    }
    let symbols = &p.schematic.symbols;
    for id in keep.iter().chain(only.unwrap_or_default()) {
        let Some(s) = symbols.get(id) else {
            return Err(CommandError::NotFound(format!("symbol {id}")));
        };
        if s.sheet_id != *sheet {
            return Err(CommandError::Invalid(format!(
                "layout: {} is on sheet {}, not on sheet {sheet} that is laid out",
                s.refdes, s.sheet_id
            )));
        }
    }
    let Some(only) = only else {
        return Ok(keep.iter().cloned().collect());
    };
    let here = symbols.values().filter(|s| s.sheet_id == *sheet);
    let stays = here.filter(|s| !only.contains(&s.id));
    Ok(stays.map(|s| s.id.clone()).collect())
}

/// Re-draw `sheet`. The project changes only when the whole layout succeeds.
pub(crate) fn layout_sheet(p: &mut Project, sheet: &Id) -> Result<Applied, CommandError> {
    layout_around(p, sheet, &BTreeSet::new())
}

/// Re-draw what is on `sheet` apart from the symbols in `kept` and the wiring between them.
pub(crate) fn layout_around(
    p: &mut Project,
    sheet: &Id,
    kept: &BTreeSet<Id>,
) -> Result<Applied, CommandError> {
    // Larger parts that follow each other are drawn wired as one function; each on its own when
    // that finds no place or has an error.
    let mut best: Option<(usize, Project, Applied)> = None;
    let mut failed = None;
    for chained in [true, false] {
        let mut next = p.clone();
        match draw_again(&mut next, sheet, kept, true, chained) {
            Ok(done) => {
                let errors = readability::run(&next, Some(sheet)).report.errors;
                if best.as_ref().is_none_or(|b| errors < b.0) {
                    best = Some((errors, next, done));
                }
                if errors == 0 {
                    break;
                }
            }
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    let (_, next, mut done) = match (best, failed) {
        (Some(b), _) => b,
        (None, Some(e)) => return Err(e),
        (None, None) => return Err(CommandError::NothingTo("lay out: nothing to draw".into())),
    };
    if next.schematic == p.schematic {
        return Err(CommandError::NothingTo(
            "lay out: the sheet already has this layout".into(),
        ));
    }
    let others = |g: &&SheetGraphic| g.sheet_id == *sheet && !drawn_by_layout(&g.id);
    if p.schematic.graphics.values().any(|g| others(&g)) {
        let text = "layout: sheet drawings and texts were left where they are";
        done.warnings.push(text.into());
    }
    let sch = &next.schematic;
    done.created.retain(|id| {
        sch.groupable_sheet(id).is_some()
            || sch.sheets.contains_key(id)
            || sch.graphics.contains_key(id)
    });
    let made = done
        .created
        .iter()
        .filter(|id| sch.sheets.contains_key(*id));
    for id in std::iter::once(sheet).chain(made) {
        done.warnings.extend(not_neat(&next, id));
    }
    *p = next;
    Ok(done)
}

/// What is still not neat on a sheet, the worst first, with the way to fix it.
fn not_neat(p: &Project, sheet: &Id) -> Option<String> {
    let r = readability::run(p, Some(sheet));
    let of = |s: Severity| r.report.findings.iter().filter(move |f| f.severity == s);
    let all: Vec<_> = of(Severity::Error).chain(of(Severity::Warning)).collect();
    let name = &p.schematic.sheets.get(sheet)?.name;
    let told: Vec<String> = all
        .iter()
        .take(TOLD)
        .map(|f| {
            let fix = f.suggested_fix.as_deref().unwrap_or_default();
            format!("{} {}. {fix}", f.rule_id, f.message)
        })
        .collect();
    (!all.is_empty()).then(|| {
        format!(
            "readability: sheet '{name}' is not neat yet, {} finding(s), {} of them error(s) that hold the PCB gate: {} Run schematic_readability for all of them",
            all.len(),
            r.report.errors,
            told.join(" | ")
        )
    })
}

/// Whether a sheet drawing is a frame or title this layout made.
pub(crate) fn drawn_by_layout(graphic: &str) -> bool {
    graphic.starts_with(FRAME) || graphic.starts_with(TITLE)
}

/// Whether a sheet drawing is the frame around a function.
pub(crate) fn is_frame(graphic: &str) -> bool {
    graphic.starts_with(FRAME)
}

/// What one sheet of the result holds: units of blocks and their frames.
struct Plan {
    size: (Nm, Nm),
    units: Vec<usize>,
    frames: Vec<Bounds>,
}

/// Lay out one sheet of `p`, over several sheets when it does not fit and `may_split`. `p` is
/// unchanged after an error.
fn draw_again(
    p: &mut Project,
    sheet: &Id,
    kept: &BTreeSet<Id>,
    may_split: bool,
    chained: bool,
) -> Result<Applied, CommandError> {
    let on = |id: &Id| id == sheet;
    if !p.schematic.symbols.values().any(|s| on(&s.sheet_id)) {
        return Err(CommandError::NothingTo(
            "lay out: sheet has no symbols".into(),
        ));
    }
    let moves = |s: &SymbolInstance| on(&s.sheet_id) && !kept.contains(&s.id);
    if !p.schematic.symbols.values().any(moves) {
        return Err(CommandError::NothingTo(
            "lay out: every symbol of the sheet is kept".into(),
        ));
    }
    let bus = p.schematic.buses.values().any(|b| on(&b.sheet_id));
    if bus || p.schematic.bus_entries.values().any(|e| on(&e.sheet_id)) {
        return Err(CommandError::Precondition(
            "layout: sheets with buses are not supported yet; use TidySheet, or connect the members by net labels. Nothing was changed".into(),
        ));
    }
    let before = netlist::build(p);
    let geometry = islands(p, sheet);
    let ctx = Ctx::new(p, sheet, kept, &before, &geometry)?;
    let (blocks, canvases) = ctx.draw_blocks(chained)?;
    for (canvas, block) in canvases.iter().zip(&blocks) {
        if let Some(net) = canvas.blocked {
            return Err(CommandError::Precondition(format!(
                "layout: no place around {} for the port of net '{}' that is clear of other nets; move parts of that function to another sheet. Nothing was changed",
                ctx.parts[block.anchor].s.refdes, ctx.nets[net].name
            )));
        }
    }

    let mut next = p.clone();
    let assumed = ctx.record_served(&blocks, &mut next);
    let old = take_wiring(&mut next, &geometry, kept);
    let named = ctx.name_kept(&mut next, sheet, &before)?;
    // The frame round a kept part stays with it.
    let stays = |id: &str| {
        let lead = id.strip_prefix(FRAME).or_else(|| id.strip_prefix(TITLE));
        lead.is_some_and(|lead| kept.contains(lead))
    };
    next.schematic
        .graphics
        .retain(|id, g| !(on(&g.sheet_id) && drawn_by_layout(id)) || stays(id));
    let units = ctx.units(&blocks);
    let sizes: Vec<(u8, Bounds)> = blocks
        .iter()
        .zip(&canvases)
        .map(|(b, c)| (b.rank, c.extent()))
        .collect();
    let (inner, holds) = stand_together(&units, &sizes);
    let titles: Vec<String> = units.iter().map(|u| ctx.title(&blocks[u[0]])).collect();
    let cells: Vec<Cell> = holds
        .iter()
        .zip(&titles)
        .map(|((rank, b), title)| Cell {
            rank: *rank,
            w: (b.x1 - b.x0 + 2.0 * PAD).max(draw::text_width(title, TITLE_TEXT, false) + 4.0),
            h: b.y1 - b.y0 + 2.0 * PAD + HEAD,
        })
        .collect();

    // The drawing on the planned sheets, with the ids that are new, or why it is not the circuit.
    let compose = |plans: &[Plan]| -> Result<(Project, Vec<Id>, Vec<Id>), CommandError> {
        let mut q = next.clone();
        let mut old = Some(old.clone());
        let (mut created, mut sheets) = (named.clone(), vec![sheet.clone()]);
        for (n, plan) in plans.iter().enumerate() {
            if n > 0 {
                let id = add_sheet(&mut q, sheet, &sheets[n - 1]);
                created.push(id.clone());
                sheets.push(id);
            }
            let id = &sheets[n];
            if let Some(s) = q.schematic.sheets.get_mut(id) {
                (s.width, s.height) = plan.size;
            }
            let mut wires = vec![];
            let mut labels = vec![];
            for (&u, frame) in plan.units.iter().zip(&plan.frames) {
                let hold = holds[u].1;
                let dx = frame.center().0 - hold.center().0;
                let dy = frame.y1 - HEAD - PAD - hold.y1;
                let grid = |v: f64| (v / G_MM).round() as Nm * G;
                let unit_shift = Point::new(grid(dx), grid(dy));
                for &i in &units[u] {
                    let (canvas, shift) = (&canvases[i], inner[i].plus(unit_shift));
                    for put in &canvas.placed {
                        if let Some(s) = q.schematic.symbols.get_mut(&ctx.parts[put.part].s.id) {
                            s.sheet_id = id.clone();
                            s.position = put.at.plus(shift);
                            s.rotation = put.pose.0;
                            s.mirror = put.pose.1;
                            s.field_placement.clear();
                        }
                    }
                    let drawn = canvas.wires.iter();
                    wires.extend(drawn.map(|w| (w.a.plus(shift), w.b.plus(shift))));
                    labels.extend(canvas.labels.iter().map(|(l, _)| NetLabel {
                        position: l.position.plus(shift),
                        sheet_id: id.clone(),
                        ..l.clone()
                    }));
                }
                let lead = &ctx.parts[blocks[units[u][0]].anchor].s.id;
                draw_frame(&mut q, id, lead, &titles[u], frame);
            }
            let old = old.take().unwrap_or_default();
            created.extend(put_wiring(&mut q, id, old, wires, labels));
        }
        if plans.len() > 1 {
            regroup(&mut q);
        }
        prove_unchanged(&before, &netlist::build(&q))?;
        Ok((q, created, sheets))
    };

    let own = next.schematic.sheets[sheet].clone();
    let has = (own.width, own.height);
    let larger = |s: &(Nm, Nm)| s.0 >= has.0 && s.1 >= has.1 && *s != has;
    let whole = |size: (Nm, Nm)| {
        let frames = frames_on(&next, &own, size, &cells, kept)?;
        let units = (0..cells.len()).collect();
        Some(vec![Plan {
            size,
            units,
            frames,
        }])
    };
    let mut result = None;
    for size in [has].into_iter().chain(SHEETS.into_iter().filter(larger)) {
        if let Some(plans) = whole(size) {
            result = Some(compose(&plans)?);
            break;
        }
    }
    if result.is_none() && may_split {
        let size = SHEETS.into_iter().rfind(larger).unwrap_or(has);
        // Nets named by local labels cannot leave their sheet: then the proof fails.
        result = split(&next, &own, size, &cells, kept).and_then(|plans| compose(&plans).ok());
    }
    if result.is_none() {
        for size in LARGE_SHEETS.into_iter().filter(larger) {
            if let Some(plans) = whole(size) {
                result = Some(compose(&plans)?);
                break;
            }
        }
    }
    let Some((mut next, mut created, sheets)) = result else {
        return Err(CommandError::Precondition(format!(
            "layout: the {} part(s) of sheet '{}' in {} function(s) fit neither on a sheet of {:.0} x {:.0} mm nor on several; use a larger sheet or move a function to another sheet. Nothing was changed",
            ctx.parts.len(),
            own.name,
            cells.len(),
            to_mm(LARGE_SHEETS[1].0),
            to_mm(LARGE_SHEETS[1].1),
        )));
    };

    let mut warnings = joined_supplies(&before);
    warnings.extend(assumed);
    warnings.extend(ctx.drawn_apart());
    let crowded: BTreeSet<&str> = canvases
        .iter()
        .flat_map(|c| &c.crowded)
        .map(|n| ctx.nets[*n].name.as_str())
        .collect();
    if !crowded.is_empty() {
        let names: Vec<&str> = crowded.into_iter().collect();
        warnings.push(format!(
            "layout: no free place for a stub; the label sits on the pin or wire it names: {}. Run the readability report",
            names.join(", ")
        ));
    }
    let now = &next.schematic.sheets[sheet];
    if (now.width, now.height) != has {
        warnings.push(format!(
            "layout: sheet '{}' is now {:.0} x {:.0} mm, because its {} functions do not fit side by side on {:.0} x {:.0} mm",
            own.name,
            to_mm(now.width),
            to_mm(now.height),
            cells.len(),
            to_mm(has.0),
            to_mm(has.1)
        ));
    }
    if sheets.len() > 1 {
        let name = |id: &Id| format!("'{}'", next.schematic.sheets[id].name);
        let names: Vec<String> = sheets[1..].iter().map(name).collect();
        warnings.push(format!(
            "layout: the {} functions of sheet '{}' do not fit on one sheet; it continues on {} new sheet(s): {}. Net labels join them",
            cells.len(),
            own.name,
            names.len(),
            names.join(", ")
        ));
        // Each sheet on its own, so that laying one out again finds nothing to do.
        for id in &sheets {
            if let Ok(done) = draw_again(&mut next, id, kept, false, chained) {
                created.extend(done.created);
                warnings.extend(done.warnings);
            }
        }
    }
    *p = next;
    Ok(Applied {
        created,
        warnings,
        route: None,
        replication: None,
    })
}

/// Nets that a ground and a supply both name: pins or labels that touch by accident, as when a
/// part was dropped on another one. The layout keeps such a net as it is.
fn joined_supplies(nets: &Netlist) -> Vec<String> {
    let mut v = vec![];
    for n in nets.nets.values() {
        let base = |l: &String| l.rsplit('/').next().unwrap_or_default().to_string();
        let names: BTreeSet<String> = n.label_names.iter().map(base).collect();
        let ground = names.iter().find(|l| draw::looks_like_ground(l));
        let supply = names.iter().find(|l| named_like_a_supply(l));
        if let (Some(g), Some(s)) = (ground, supply) {
            v.push(format!(
                "layout: {g} and {s} are ONE net ({} pins). Parts or labels were probably placed on top of each other; Undo to before that, place them apart and connect again",
                n.pins.len()
            ));
        }
    }
    v
}

/// Text height of a function's title, mm.
const TITLE_TEXT: f64 = 2.0;

/// The frames of `cells` on `sheet` when that has `size`.
fn frames_on(
    next: &Project,
    sheet: &Sheet,
    size: (Nm, Nm),
    cells: &[Cell],
    kept: &BTreeSet<Id>,
) -> Option<Vec<Bounds>> {
    let sheet = Sheet {
        width: size.0,
        height: size.1,
        ..sheet.clone()
    };
    let (area, fixed) = free_area(next, &sheet, kept);
    let (block, drawings) = fixed.split_first()?;
    let done = arrange(cells, area, *block, drawings);
    if done.is_some() || drawings.is_empty() {
        return done;
    }
    // Around a drawing of the user or a kept part, wherever there is room.
    let sizes: Vec<(u8, Bounds)> = cells
        .iter()
        .map(|c| (c.rank, Bounds::new(0.0, 0.0, c.w, c.h)))
        .collect();
    let shifts = pack(&sizes, area, &fixed)?;
    let at = sizes.iter().zip(shifts);
    Some(at.map(|((_, b), s)| moved(*b, pos(s))).collect())
}

/// The units in rank order over as many sheets of `size` as they need, the first one `sheet`
/// itself. `None` when one alone does not fit.
fn split(
    next: &Project,
    sheet: &Sheet,
    size: (Nm, Nm),
    cells: &[Cell],
    kept: &BTreeSet<Id>,
) -> Option<Vec<Plan>> {
    let mut rest: Vec<usize> = (0..cells.len()).collect();
    rest.sort_by_key(|&i| (cells[i].rank, i));
    let mut empty = next.clone();
    empty.schematic = Schematic::default();
    let mut plans: Vec<Plan> = vec![];
    while !rest.is_empty() {
        let on = if plans.is_empty() { next } else { &empty };
        let (n, frames) = (1..=rest.len()).rev().find_map(|n| {
            let some: Vec<Cell> = rest[..n].iter().map(|&i| cells[i]).collect();
            Some((n, frames_on(on, sheet, size, &some, kept)?))
        })?;
        let units = rest.drain(..n).collect();
        plans.push(Plan {
            size,
            units,
            frames,
        });
    }
    Some(plans)
}

/// A sheet like `of`, right after `after` in the sheet order.
fn add_sheet(p: &mut Project, of: &Id, after: &Id) -> Id {
    let model = p.schematic.sheets[of].clone();
    let taken = |n: &String| {
        let mut all = p.schematic.sheets.values();
        all.any(|s| s.name.eq_ignore_ascii_case(n))
    };
    let mut names = (2..).map(|k| format!("{} ({k})", model.name));
    let name = names.find(|n| !taken(n)).unwrap_or_default();
    let mut order: Vec<Id> = p.sheets_in_order().iter().map(|s| s.id.clone()).collect();
    let id = new_id("sht");
    let place = order.iter().position(|x| x == after).unwrap_or(0) + 1;
    order.insert(place, id.clone());
    let sheet = Sheet {
        id: id.clone(),
        name,
        ..model
    };
    p.schematic.sheets.insert(id.clone(), sheet);
    for (i, x) in order.iter().enumerate() {
        if let Some(s) = p.schematic.sheets.get_mut(x) {
            s.order = i as u32 + 1;
        }
    }
    id
}

/// Groups follow their symbols to another sheet.
fn regroup(p: &mut Project) {
    let sch = &mut p.schematic;
    for g in sch.groups.values_mut() {
        let first = g.members.iter().find_map(|m| sch.symbols.get(m));
        if let Some(s) = first {
            g.sheet_id = s.sheet_id.clone();
        }
    }
    sch.prune_groups();
}

/// The frame and title of a function; their ids follow from its lead symbol.
fn draw_frame(p: &mut Project, sheet: &Id, lead: &Id, title: &str, b: &Bounds) {
    let r = b.to_rect();
    let frame = Graphic::Rectangle {
        min: r.min,
        max: r.max,
        fill: false,
        stroke: Stroke {
            width: 150_000,
            style: LineStyle::Dashed,
        },
    };
    let text = Graphic::Text {
        position: Point::mm(b.x0 + 2.0, b.y1 - HEAD + 1.2),
        text: title.into(),
        size: Point::mm(TITLE_TEXT, 0.0).x,
        rotation: Rotation::R0,
    };
    for (prefix, graphic) in [(FRAME, frame), (TITLE, text)] {
        let id = format!("{prefix}{lead}");
        let drawing = SheetGraphic {
            id: id.clone(),
            sheet_id: sheet.clone(),
            graphic,
        };
        p.schematic.graphics.insert(id, drawing);
    }
}

// ---- the sheet's wiring in the project

/// The wires and labels that reach a pin, taken off the sheet so their ids can be used again.
#[derive(Clone, Default)]
struct OldWiring {
    wires: Vec<Wire>,
    labels: Vec<NetLabel>,
}

/// What joins kept parts stays: an island that has only those as it is, one that goes on to a part
/// that moves cut back to them.
fn take_wiring(next: &mut Project, geometry: &Netlist, kept: &BTreeSet<Id>) -> OldWiring {
    let mut old = OldWiring {
        wires: vec![],
        labels: vec![],
    };
    for net in geometry.nets.values().filter(|n| !n.pins.is_empty()) {
        let at = |q: &PinRef| {
            let s = next.schematic.symbols.get(&q.symbol_id)?;
            next.pin_position(s, &q.pin)
        };
        let (stay, go): (Vec<_>, Vec<_>) =
            net.pins.iter().partition(|q| kept.contains(&q.symbol_id));
        let go: Vec<Point> = go.into_iter().filter_map(at).collect();
        let stay: Vec<Point> = stay.into_iter().filter_map(at).collect();
        let s = &mut next.schematic;
        if !stay.is_empty() {
            if !go.is_empty() {
                cut_back(s, net, &stay, &go, &mut old);
            }
            continue;
        }
        let wires = net.wire_ids.iter().filter_map(|id| s.wires.remove(id));
        old.wires.extend(wires);
        let labels = net.label_ids.iter().filter_map(|id| s.labels.remove(id));
        old.labels.extend(labels);
    }
    old.wires.sort_by(|a, b| a.id.cmp(&b.id));
    old.labels.sort_by(|a, b| a.id.cmp(&b.id));
    old
}

/// Cut the wiring of an island back to what joins the pins at `stay` and the labels that are nearer
/// to them than to the pins at `go`.
fn cut_back(
    s: &mut Schematic,
    net: &netlist::Net,
    stay: &[Point],
    go: &[Point],
    old: &mut OldWiring,
) {
    let nearest = |q: Point, to: &[Point]| {
        let all = to.iter().map(|t| q.dist(*t));
        all.fold(f64::INFINITY, f64::min)
    };
    let mut held = stay.to_vec();
    for id in &net.label_ids {
        let Some(at) = s.labels.get(id).map(|l| l.position) else {
            continue;
        };
        if nearest(at, stay) <= nearest(at, go) {
            held.push(at);
        } else {
            old.labels.extend(s.labels.remove(id));
        }
    }
    let mut wires: Vec<Wire> = net
        .wire_ids
        .iter()
        .filter_map(|id| s.wires.remove(id))
        .collect();
    // Each wire reaches from the first to the last thing on it, until nothing hangs loose.
    loop {
        let span = |(i, w): (usize, &Wire)| {
            let mut on: Vec<Point> = held
                .iter()
                .copied()
                .filter(|q| near(*q, w.a, w.b))
                .collect();
            for (j, o) in wires.iter().enumerate() {
                if i != j {
                    on.extend([o.a, o.b].into_iter().filter(|q| near(*q, w.a, w.b)));
                    on.extend([w.a, w.b].into_iter().filter(|q| near(*q, o.a, o.b)));
                }
            }
            let far = |q: &Point| w.a.dist(*q);
            let first = on.iter().copied().min_by(|x, y| far(x).total_cmp(&far(y)));
            let last = on.iter().copied().max_by(|x, y| far(x).total_cmp(&far(y)));
            let ends = first.zip(last).filter(|(a, b)| a != b);
            (ends != Some((w.a, w.b))).then_some((i, ends))
        };
        let loose = wires.iter().enumerate().find_map(span);
        match loose {
            None => break,
            Some((i, Some((a, b)))) => (wires[i].a, wires[i].b) = (a, b),
            Some((i, None)) => old.wires.push(wires.remove(i)),
        }
    }
    s.wires.extend(wires.into_iter().map(|w| (w.id.clone(), w)));
}

/// Whether two labels say the same, wherever they are.
fn alike(a: &NetLabel, b: &NetLabel) -> bool {
    a.name == b.name && a.kind == b.kind && a.scope == b.scope && a.power_style == b.power_style
}

/// Put the new wiring on the sheet. An object that was there before keeps its id; the others use
/// up the old ids, so groups keep their members. Returns the ids that are new.
fn put_wiring(
    next: &mut Project,
    sheet: &Id,
    mut old: OldWiring,
    wires: Vec<(Point, Point)>,
    labels: Vec<NetLabel>,
) -> Vec<Id> {
    let mut created = vec![];
    let mut moved_wires = vec![];
    for (a, b) in wires {
        let same = |w: &Wire| (w.a, w.b) == (a, b) || (w.a, w.b) == (b, a);
        match old.wires.iter().position(same) {
            Some(i) => {
                let w = old.wires.remove(i);
                next.schematic.wires.insert(w.id.clone(), w);
            }
            None => moved_wires.push((a, b)),
        }
    }
    let mut free = old.wires.into_iter().map(|w| w.id);
    for (a, b) in moved_wires {
        let id = free.next().unwrap_or_else(|| {
            let id = new_id("wir");
            created.push(id.clone());
            id
        });
        let wire = Wire {
            id: id.clone(),
            sheet_id: sheet.clone(),
            a,
            b,
        };
        next.schematic.wires.insert(id, wire);
    }
    let mut moved_labels = vec![];
    for l in labels {
        let same = |o: &NetLabel| {
            o.position == l.position && o.orientation == l.orientation && alike(o, &l)
        };
        match old.labels.iter().position(same) {
            Some(i) => {
                let o = old.labels.remove(i);
                next.schematic.labels.insert(o.id.clone(), o);
            }
            None => moved_labels.push(l),
        }
    }
    for l in moved_labels {
        let id = match old.labels.iter().position(|o| alike(o, &l)) {
            Some(i) => old.labels.remove(i).id,
            None => {
                let id = new_id("lbl");
                created.push(id.clone());
                id
            }
        };
        let label = NetLabel {
            id: id.clone(),
            sheet_id: sheet.clone(),
            ..l
        };
        next.schematic.labels.insert(id, label);
    }
    created
}

/// The part of the sheet a layout may use, and what is in the way on it: the title block, texts,
/// wiring that reaches no pin, and the kept parts with their wiring and frames. `next` no longer
/// holds the wiring that is drawn again.
fn free_area(next: &Project, sheet: &Sheet, kept: &BTreeSet<Id>) -> (Bounds, Vec<Bounds>) {
    let size = draw::page_size(sheet);
    let page = draw::border(size);
    let own = draw::border((to_mm(sheet.width), to_mm(sheet.height)));
    let area = Bounds::new(page.x0, page.y0, page.x1.min(own.x1), page.y1.min(own.y1));
    let rows = draw::title_rows(sheet.format.as_ref()).len();
    let mut fixed = vec![draw::title_block(size, rows).0];
    let mut bare = next.clone();
    bare.schematic
        .symbols
        .retain(|id, s| s.sheet_id != sheet.id || kept.contains(id));
    for d in draw::draw_sheet(&bare, Some(&sheet.id)) {
        let frame = |id: &String| is_frame(id);
        if d.object.is_some() && (d.role != Role::Drawing || d.object.as_ref().is_some_and(frame)) {
            fixed.push(d.shape.bounds());
        }
    }
    (area.inflate(-5.0), fixed)
}

/// The blocks of a unit side by side, the first one left and the others in a column beside it: the
/// shift of every block, and the rank and extent of every unit.
fn stand_together(units: &[Vec<usize>], sizes: &[(u8, Bounds)]) -> (Vec<Point>, Vec<(u8, Bounds)>) {
    let mut inner = vec![Point::new(0, 0); sizes.len()];
    let mut whole = vec![];
    for unit in units {
        let (rank, lead) = sizes[unit[0]];
        let (mut all, mut top) = (lead, lead.y1);
        for &i in &unit[1..] {
            let b = sizes[i].1;
            let nx = ((lead.x1 + UNIT_GAP - b.x0) / G_MM).ceil();
            let ny = ((top - b.y1) / G_MM).floor();
            inner[i] = Point::new(nx as Nm * G, ny as Nm * G);
            let at = moved(b, (nx * G_MM, ny * G_MM));
            all = all.union(at);
            top = at.y0 - UNIT_GAP;
        }
        whole.push((rank, all));
    }
    (inner, whole)
}

/// Where each block goes (the shift of its canvas), or `None` when they do not fit. Tried in
/// order: one column per rank, then rank order without columns, then tallest first; roomy before
/// tight.
fn pack(sizes: &[(u8, Bounds)], area: Bounds, fixed: &[Bounds]) -> Option<Vec<Point>> {
    let ranked: Vec<usize> = {
        let mut v: Vec<usize> = (0..sizes.len()).collect();
        v.sort_by_key(|&i| (sizes[i].0, i));
        v
    };
    let tall: Vec<usize> = {
        let height = |i: usize| ((sizes[i].1.y1 - sizes[i].1.y0) * 100.0) as i64;
        let mut v = ranked.clone();
        v.sort_by_key(|&i| (Reverse(height(i)), sizes[i].0, i));
        v
    };
    for gap in [8.0, 5.0, 3.0, 1.5] {
        for (order, columns) in [(&ranked, true), (&ranked, false), (&tall, false)] {
            let done = pack_in(sizes, order, columns, area, fixed, gap);
            if done.is_some() {
                return done;
            }
        }
    }
    None
}

fn pack_in(
    sizes: &[(u8, Bounds)],
    order: &[usize],
    columns: bool,
    area: Bounds,
    fixed: &[Bounds],
    gap: f64,
) -> Option<Vec<Point>> {
    let mut out = vec![Point::new(0, 0); sizes.len()];
    let mut taken: Vec<Bounds> = fixed.to_vec();
    let mut left = area.x0;
    let mut right = area.x0;
    let mut rank = None;
    for &i in order {
        let (r, b) = sizes[i];
        if columns && rank != Some(r) {
            left = right;
            rank = Some(r);
        }
        let mut nx = ((left - b.x0) / G_MM).ceil();
        let at = 'place: loop {
            if b.x1 + nx * G_MM > area.x1 {
                return None;
            }
            let mut ny = ((area.y1 - b.y1) / G_MM).floor();
            while b.y0 + ny * G_MM >= area.y0 {
                let at = moved(b, (nx * G_MM, ny * G_MM));
                let wide = at.inflate(gap);
                match taken.iter().find(|o| o.overlaps(&wide)) {
                    None => {
                        out[i] = Point::new(nx as Nm * G, ny as Nm * G);
                        break 'place at;
                    }
                    Some(o) => ny = (ny - 1.0).min(((o.y0 - gap - b.y1) / G_MM).floor()),
                }
            }
            nx += 2.0;
        };
        right = right.max(at.x1 + gap);
        taken.push(at);
    }
    Some(out)
}

// ---- the circuit

struct Net {
    name: String,
    ground: bool,
    /// A ground or a negative supply: its ports hang down.
    down: bool,
    /// Feeds parts: a supply name, a power port, or a power pin on it.
    supply: bool,
    /// A ground or a named supply: says nothing about which parts belong together, and is
    /// repeated by ports instead of being wired across a block.
    common: bool,
    /// Pins on this sheet, those of kept parts aside.
    pins: usize,
    /// It also has pins on kept parts.
    stays: bool,
    /// It also has pins on another sheet.
    leaves: bool,
    /// A supply that another sheet makes.
    comes_in: bool,
    /// The different labels the net has on this sheet, the one that is repeated first.
    labels: Vec<NetLabel>,
}

struct Part {
    s: SymbolInstance,
    key: (String, u64, String),
    /// Net of each pin in library order; `None` for a pin with nothing to draw.
    nets: Vec<Option<usize>>,
    types: Vec<PinType>,
    connector: bool,
    antenna: bool,
    crystal: bool,
    /// Lower-case library category.
    category: String,
    /// The schematic group it shares with other parts of the sheet.
    group: Option<Id>,
    /// Where its pins were, and the piece of wiring each was on.
    old: Vec<(Point, Option<String>)>,
    /// The kept part it serves as a capacitor. It cannot be drawn there.
    apart: Option<Id>,
}

impl Part {
    fn is_anchor(&self) -> bool {
        self.nets.len() > 2 || self.connector
    }

    /// Mounting holes and fiducials: on the sheet, not in the circuit.
    fn mechanical(&self) -> bool {
        let is = |k: &str| self.category.contains(k);
        is("mechanical") || is("fiducial") || is("mounting")
    }

    fn has(&self, t: PinType) -> bool {
        self.types.contains(&t)
    }
}

/// Parts drawn together.
struct Block {
    rank: u8,
    anchor: usize,
    members: Vec<usize>,
    /// (part, pin of the anchor it decouples).
    decaps: Vec<(usize, usize)>,
    /// The schematic group its anchor is in.
    group: Option<Id>,
}

impl Block {
    fn parts(&self) -> impl Iterator<Item = usize> + '_ {
        let decaps = self.decaps.iter().map(|(i, _)| *i);
        std::iter::once(self.anchor)
            .chain(decaps)
            .chain(self.members.iter().copied())
    }
}

struct Ctx<'a> {
    p: &'a Project,
    /// Symbols of the sheet that stay as they are; they are not among the `parts`.
    kept: &'a BTreeSet<Id>,
    /// Frames of an earlier layout on this sheet.
    frames: Vec<Rect>,
    nets: Vec<Net>,
    parts: Vec<Part>,
    /// Pins marked not connected.
    open: BTreeSet<(&'a Id, &'a str)>,
}

/// A crystal circuit drawn as a group of its own joins the group of the IC it clocks, so that it
/// can be wired to its pins.
fn adopt_crystals(parts: &mut [Part], nets: &[Net]) {
    let signals = |q: &Part| -> BTreeSet<usize> {
        let all = q.nets.iter().flatten().copied();
        all.filter(|&n| !nets[n].common && !nets[n].ground)
            .collect()
    };
    for i in 0..parts.len() {
        let Some(own) = parts[i].group.clone().filter(|_| parts[i].crystal) else {
            continue;
        };
        let mine = signals(&parts[i]);
        let large = |q: &Part| q.nets.len() > 4 && !q.connector;
        let member = |q: &Part| q.group.as_ref() == Some(&own);
        if parts.iter().any(|q| member(q) && large(q)) {
            continue;
        }
        let clocked = |q: &&Part| large(q) && signals(q).intersection(&mine).count() > 1;
        let Some(to) = parts.iter().find(clocked).map(|q| q.group.clone()) else {
            continue;
        };
        for q in parts.iter_mut().filter(|q| q.group.as_ref() == Some(&own)) {
            q.group = to.clone();
        }
    }
}

/// Whether a net name reads as a positive supply.
pub(crate) fn named_like_a_supply(base: &str) -> bool {
    let n = base.trim().to_ascii_uppercase();
    let volts = n.starts_with(|c: char| c.is_ascii_digit()) && n.contains('V');
    n.starts_with('+')
        || volts
        || ["VCC", "VDD", "VIN", "VBUS", "VBAT", "VSYS"]
            .iter()
            .any(|p| n.starts_with(p))
}

impl<'a> Ctx<'a> {
    fn new(
        p: &'a Project,
        sheet: &Id,
        kept: &'a BTreeSet<Id>,
        before: &Netlist,
        geometry: &Netlist,
    ) -> Result<Ctx<'a>, CommandError> {
        let mut labels: BTreeMap<&str, Vec<NetLabel>> = BTreeMap::new();
        for island in geometry.nets.values() {
            let Some(pin) = island.pins.first() else {
                continue;
            };
            let key = (pin.symbol_id.clone(), pin.pin.clone());
            if let Some(name) = before.pin_net.get(&key) {
                let found = island.label_ids.iter().map(|id| &p.schematic.labels[id]);
                labels.entry(name).or_default().extend(found.cloned());
            }
        }
        let here = |id: &Id| {
            let s = p.schematic.symbols.get(id);
            s.is_some_and(|s| s.sheet_id == *sheet && !kept.contains(id))
        };
        let mut nets = vec![];
        let mut index: BTreeMap<&str, usize> = BTreeMap::new();
        for n in before.nets.values() {
            let pins: Vec<_> = n.pins.iter().filter(|q| here(&q.symbol_id)).collect();
            let labels = distinct(labels.remove(n.name.as_str()).unwrap_or_default());
            let stays = n.pins.iter().any(|q| kept.contains(&q.symbol_id));
            // A single pin without a label has nothing to connect to.
            if pins.is_empty() || (pins.len() == 1 && labels.is_empty() && !stays) {
                continue;
            }
            let base = n.name.rsplit('/').next().unwrap_or_default();
            let styled = labels.iter().any(|l| {
                matches!(
                    l.power_style,
                    Some(PowerStyle::Ground | PowerStyle::Chassis)
                )
            });
            let ground = styled || draw::looks_like_ground(base);
            let named = !ground && (n.has_power_port || named_like_a_supply(base));
            let fed = pins
                .iter()
                .any(|q| matches!(q.electrical_type, PinType::PowerIn | PinType::PowerOut));
            index.insert(&n.name, nets.len());
            nets.push(Net {
                name: n.name.clone(),
                ground,
                down: ground || draw::looks_negative(base),
                supply: named || (!ground && fed),
                common: (ground || named) && !labels.is_empty(),
                pins: pins.len(),
                stays,
                leaves: n.pins.len() > pins.len(),
                comes_in: n.pins.iter().any(|q| {
                    let part = p.schematic.symbols.get(&q.symbol_id);
                    let kind = part.and_then(|s| p.library.get(&s.component_id));
                    let kind = kind.map(|d| d.category.to_ascii_lowercase());
                    let choke = kind.is_some_and(|k| {
                        ["inductor", "ferrite", "fuse"]
                            .iter()
                            .any(|w| k.contains(w))
                    });
                    !here(&q.symbol_id) && (choke || q.electrical_type == PinType::PowerOut)
                }),
                labels,
            });
        }
        let mut group_of: BTreeMap<&Id, &Id> = BTreeMap::new();
        for g in p.schematic.groups.values() {
            let symbols: Vec<&Id> = g.members.iter().filter(|id| here(id)).collect();
            if symbols.len() > 1 {
                group_of.extend(symbols.into_iter().map(|id| (id, &g.id)));
            }
        }
        let served = if kept.is_empty() {
            BTreeMap::new()
        } else {
            decoupling::served_pins(p, before)
        };
        let mut parts = vec![];
        for s in p.schematic.symbols.values().filter(|s| here(&s.id)) {
            let Some(def) = p.library.get(&s.component_id) else {
                return Err(CommandError::Precondition(format!(
                    "layout: {} has no library definition ({}). Nothing was changed",
                    s.refdes, s.component_id
                )));
            };
            let net_of = |pin: &SymbolPin| {
                let key = (s.id.clone(), pin.number.clone());
                let name = before.pin_net.get(&key)?;
                index.get(name.as_str()).copied()
            };
            let category = def.category.to_ascii_lowercase();
            let old = |pin: &SymbolPin| {
                let key = (s.id.clone(), pin.number.clone());
                (s.place(pin.position), geometry.pin_net.get(&key).cloned())
            };
            parts.push(Part {
                key: natural_key(&s.refdes),
                nets: def.symbol.pins.iter().map(net_of).collect(),
                types: def.symbol.pins.iter().map(|q| q.electrical_type).collect(),
                connector: category.contains("connector"),
                antenna: category.contains("antenna") || s.refdes.starts_with("ANT"),
                crystal: category.contains("crystal") || category.contains("resonator"),
                category,
                group: group_of.get(&s.id).map(|g| (*g).clone()),
                old: def.symbol.pins.iter().map(old).collect(),
                apart: served
                    .get(&s.id)
                    .map(|at| at.symbol_id.clone())
                    .filter(|to| kept.contains(to)),
                s: s.clone(),
            });
        }
        parts.sort_by(|a, b| (&a.key, &a.s.id).cmp(&(&b.key, &b.s.id)));
        adopt_crystals(&mut parts, &nets);
        let open = p.schematic.no_connects.values();
        let frame = |g: &SheetGraphic| match &g.graphic {
            Graphic::Rectangle { min, max, .. } if g.id.starts_with(FRAME) => Some(Rect {
                min: *min,
                max: *max,
            }),
            _ => None,
        };
        let drawings = p.schematic.graphics.values();
        Ok(Ctx {
            p,
            kept,
            frames: drawings
                .filter(|g| g.sheet_id == *sheet)
                .filter_map(frame)
                .collect(),
            nets,
            parts,
            open: open.map(|n| (&n.symbol_id, n.pin.as_str())).collect(),
        })
    }

    /// The label that names a net on a stub: its own, or its automatic name spelled out. That one
    /// is global because the net of a global label has exactly the label's name.
    fn label_of(&self, net: usize) -> Result<NetLabel, CommandError> {
        let n = &self.nets[net];
        if let Some(l) = n.labels.first() {
            return Ok(l.clone());
        }
        let sch = &self.p.schematic;
        if sch.labels.values().any(|l| l.name == n.name) {
            return Err(CommandError::Precondition(format!(
                "layout: net '{}' needs a label and its automatic name is already used by one; label the net first. Nothing was changed",
                n.name
            )));
        }
        Ok(NetLabel {
            id: String::new(),
            sheet_id: self.parts[0].s.sheet_id.clone(),
            name: n.name.clone(),
            position: Point::new(0, 0),
            kind: LabelKind::Net,
            scope: NetScope::Global,
            power_style: None,
            orientation: None,
        })
    }

    /// Name the wiring that stays at kept parts where its net goes on to parts that are drawn
    /// again. Returns the ids that are new.
    fn name_kept(
        &self,
        next: &mut Project,
        sheet: &Id,
        before: &Netlist,
    ) -> Result<Vec<Id>, CommandError> {
        let mut created = vec![];
        if self.kept.is_empty() {
            return Ok(created);
        }
        // Only what stays is in the way of a label.
        let mut rest = next.clone();
        rest.schematic
            .symbols
            .retain(|id, s| s.sheet_id != *sheet || self.kept.contains(id));
        for piece in islands(&rest, sheet).nets.values() {
            let Some(q) = piece.pins.first().filter(|_| piece.label_ids.is_empty()) else {
                continue;
            };
            let name = before.pin_net.get(&(q.symbol_id.clone(), q.pin.clone()));
            let net = name.and_then(|name| self.nets.iter().position(|n| n.name == *name));
            let Some(net) = net else { continue };
            let free = piece.pins.iter().find_map(|q| {
                let s = rest.schematic.symbols.get(&q.symbol_id)?;
                let (end, out) = pin_stub(&rest, s, &q.pin)?;
                Some((
                    rest.pin_position(s, &q.pin)?,
                    end,
                    LabelOrientation::towards(out),
                ))
            });
            let on_pin = || {
                let s = rest.schematic.symbols.get(&q.symbol_id)?;
                let at = rest.pin_position(s, &q.pin)?;
                Some((at, at, None))
            };
            let Some((at, end, out)) = free.or_else(on_pin) else {
                continue;
            };
            let model = self.label_of(net)?;
            let label = NetLabel {
                id: new_id("lbl"),
                sheet_id: sheet.clone(),
                position: end,
                orientation: out.filter(|_| model.kind == LabelKind::Net),
                ..model
            };
            created.push(label.id.clone());
            for q in [&mut *next, &mut rest] {
                q.schematic.labels.insert(label.id.clone(), label.clone());
            }
            if at != end {
                let wire = Wire {
                    id: new_id("wir"),
                    sheet_id: sheet.clone(),
                    a: at,
                    b: end,
                };
                created.push(wire.id.clone());
                for q in [&mut *next, &mut rest] {
                    q.schematic.wires.insert(wire.id.clone(), wire.clone());
                }
            }
        }
        Ok(created)
    }

    /// A note on the capacitors that serve a part that stays, so that they stand apart from it.
    fn drawn_apart(&self) -> Option<String> {
        let refdes = |id: &Id| {
            let s = self.p.schematic.symbols.get(id);
            s.map_or("", |s| s.refdes.as_str())
        };
        let all: Vec<String> = self
            .parts
            .iter()
            .filter_map(|q| Some(format!("{} of {}", q.s.refdes, refdes(q.apart.as_ref()?))))
            .collect();
        (!all.is_empty()).then(|| {
            format!(
                "layout: these capacitors serve a kept part and are drawn apart from it: {}. Keep them too, or lay out both",
                all.join(", ")
            )
        })
    }

    /// The signal nets of a part.
    fn signals(&self, part: usize) -> BTreeSet<usize> {
        let nets = self.parts[part].nets.iter().flatten().copied();
        nets.filter(|&n| !self.nets[n].common).collect()
    }

    /// Whether a part carries the current of a supply through itself: an inductor, a ferrite, a
    /// fuse, or anything between two supplies.
    fn in_series(&self, part: usize) -> bool {
        let q = &self.parts[part];
        let [Some(a), Some(b)] = q.nets[..] else {
            return false;
        };
        let kind = ["inductor", "ferrite", "fuse"];
        !self.nets[a].ground
            && !self.nets[b].ground
            && (kind.iter().any(|k| q.category.contains(k))
                || (self.bridges(part) && self.nets[a].down == self.nets[b].down))
    }

    /// Whether a two-pin part is between two supplies.
    fn bridges(&self, part: usize) -> bool {
        let rail =
            |n: &Option<usize>| n.is_some_and(|n| self.nets[n].common && !self.nets[n].ground);
        let nets = &self.parts[part].nets;
        nets.len() == 2 && nets.iter().all(rail)
    }

    /// Whether the current of the design runs through a larger part from pin to pin: a transistor,
    /// a shunt, or a terminal.
    fn on_path(&self, part: usize) -> bool {
        let q = &self.parts[part];
        let is = |k: &str| q.category.contains(k);
        let nets: BTreeSet<&usize> = q.nets.iter().flatten().collect();
        (q.connector && nets.len() <= 2)
            || q.nets.len() > 2
                && ["transistor", "mosfet", "resistor", "shunt"]
                    .into_iter()
                    .any(is)
    }

    /// The part in whose block each larger part is drawn, mostly its own: parts on one current
    /// path are drawn together and wired, and so is a crystal with its IC.
    fn leads(&self) -> Vec<usize> {
        let n = self.parts.len();
        let mut lead: Vec<usize> = (0..n).collect();
        let path: Vec<usize> = (0..n)
            .filter(|&i| self.parts[i].is_anchor() && self.on_path(i))
            .collect();
        // The parts of the path on each net; none where another large part is on a supply too.
        let mut on: Vec<Vec<usize>> = vec![vec![]; self.nets.len()];
        for (k, parts) in on.iter_mut().enumerate() {
            let net = &self.nets[k];
            let has = |i: &usize| self.parts[*i].nets.contains(&Some(k));
            let all: Vec<usize> = (0..n)
                .filter(|&i| self.parts[i].is_anchor() && has(&i))
                .collect();
            let only = all.iter().all(|i| path.contains(i));
            if !net.ground && (!net.common || only && net.pins <= PATH_PINS) {
                *parts = all.into_iter().filter(|i| path.contains(i)).collect();
            }
        }
        let mut join = |a: usize, b: usize| {
            let (x, y) = (lead[a], lead[b]);
            if self.parts[a].group == self.parts[b].group {
                for l in lead.iter_mut().filter(|l| **l == x) {
                    *l = y;
                }
            }
        };
        for (k, parts) in on.iter().enumerate() {
            let terminal = |i: &usize| {
                let nets: BTreeSet<&usize> = self.parts[*i].nets.iter().flatten().collect();
                nets.len() == 1
            };
            let plugs = parts.iter().filter(|i| self.parts[**i].connector).count();
            let entry = plugs == 1 && parts.len() > 1;
            if !self.nets[k].common || entry || parts.iter().any(terminal) {
                for w in parts.windows(2) {
                    join(w[0], w[1]);
                }
            }
        }
        for i in 0..n {
            if let ([Some(a), Some(b)], true) = (&self.parts[i].nets[..], self.in_series(i)) {
                if let (Some(&x), Some(&y)) = (on[*a].first(), on[*b].first()) {
                    join(x, y);
                }
            }
        }
        // A small part follows the IC or connector it shares most of its signals with: a bus
        // transceiver, its protection and its connector are one chain. Nets that many parts share,
        // or that go to a big IC, do not make a chain.
        let pins = |i: usize| self.parts[i].nets.len();
        let chain = |k: &usize| {
            let on: Vec<usize> = (0..n)
                .filter(|&i| self.parts[i].is_anchor() && self.parts[i].nets.contains(&Some(*k)))
                .collect();
            on.len() <= CHAIN_NET
                && on.iter().all(|&i| pins(i) <= CHAIN_PINS)
                && !self.nets[*k].leaves
        };
        let own: Vec<BTreeSet<usize>> = (0..n)
            .map(|i| self.signals(i).into_iter().filter(chain).collect())
            .collect();
        // An IC with a supply of its own keeps its own function, and its capacitors with it. What
        // only protects the lines of another part does not.
        let fed = |i: usize| {
            let q = &self.parts[i];
            let guards = ["esd", "tvs", "protection"];
            let guard = guards.iter().any(|k| q.category.contains(k));
            let supply = |(net, t): (&Option<usize>, &PinType)| {
                *t == PinType::PowerIn
                    && net.is_some_and(|n| self.nets[n].common && !self.nets[n].ground)
            };
            !q.connector && !guard && q.nets.iter().zip(&q.types).any(supply)
        };
        for i in 0..n {
            let q = &self.parts[i];
            let all = self.signals(i).len();
            if !q.is_anchor() || q.crystal || pins(i) > CHAIN_SMALL || all == 0 {
                continue;
            }
            let shared = |j: usize| own[i].intersection(&own[j]).count();
            let next = (0..n)
                .filter(|&j| j != i && self.parts[j].is_anchor() && lead[j] != lead[i])
                .map(|j| (shared(j), Reverse(j)))
                .max();
            if let Some((most, Reverse(j))) = next.filter(|(most, _)| 2 * most >= all) {
                let size = |l: usize| lead.iter().filter(|x| **x == l).count();
                let both = |l: &usize| *l == lead[i] || *l == lead[j];
                let ics = (0..n).filter(|&x| both(&lead[x]) && fed(x)).count();
                if most > 0
                    && ics < 2
                    && size(lead[i]) + size(lead[j]) <= CHAIN_PARTS
                    && q.group == self.parts[j].group
                {
                    let (x, y) = (lead[i], lead[j]);
                    for l in lead.iter_mut().filter(|l| **l == x) {
                        *l = y;
                    }
                }
            }
        }
        // Around the part with the most pins, a terminal last.
        for root in 0..n {
            let all: Vec<usize> = (0..n).filter(|&i| lead[i] == root).collect();
            let size = |i: &usize| (!self.parts[*i].connector, self.parts[*i].nets.len());
            if let Some(&best) = all.iter().max_by_key(|i| (size(i), Reverse(**i))) {
                for i in all {
                    lead[i] = n + best;
                }
            }
        }
        for l in &mut lead {
            *l -= n;
        }
        for i in (0..n).filter(|&i| self.parts[i].crystal && self.parts[i].is_anchor()) {
            let mine = self.signals(i);
            let ic = |j: &usize| {
                let q = &self.parts[*j];
                let both = self.signals(*j).intersection(&mine).count() > 1;
                both && q.is_anchor()
                    && !q.connector
                    && !q.crystal
                    && q.group == self.parts[i].group
            };
            if let Some(j) = (0..n).find(ic) {
                lead[i] = lead[j];
            }
        }
        lead
    }

    /// The inductors between a switching pin of an IC and a supply: (part, block, pin, supply).
    fn chokes(&self, blocks: &[Block]) -> Vec<(usize, usize, usize, usize)> {
        let mut v = vec![];
        for (i, q) in self.parts.iter().enumerate() {
            let [Some(x), Some(y)] = q.nets[..] else {
                continue;
            };
            if !q.category.contains("inductor") {
                continue;
            }
            for (from, to) in [(x, y), (y, x)] {
                let (sw, out) = (&self.nets[from], &self.nets[to]);
                if sw.common || sw.ground || !out.supply && !out.common || out.ground {
                    continue;
                }
                for (b, block) in blocks.iter().enumerate() {
                    let a = &self.parts[block.anchor];
                    let pin = a.nets.iter().position(|n| *n == Some(from));
                    if let Some(k) = pin.filter(|_| !a.connector && a.is_anchor()) {
                        v.push((i, b, k, to));
                    }
                }
            }
        }
        v
    }

    /// The title of a function: the name of its group, else what its main part is.
    fn title(&self, block: &Block) -> String {
        let q = &self.parts[block.anchor];
        let group = block.group.as_ref();
        let group = group.and_then(|g| self.p.schematic.groups.get(g));
        let kind = self
            .p
            .library
            .get(&q.s.component_id)
            .map_or("Part", |d| d.category.as_str());
        let value = q.s.value.trim();
        let path: Vec<usize> = block.parts().filter(|&i| self.on_path(i)).collect();
        let plug = path.iter().copied().find(|&i| self.parts[i].connector);
        let fets = path.len() - path.iter().filter(|i| self.parts[**i].connector).count();
        let fuse = block
            .parts()
            .any(|i| self.parts[i].category.contains("fuse"));
        let title = match group {
            Some(g) => g.name.clone(),
            None if q.mechanical() => "Mechanical".to_string(),
            None if path.len() > 1 && (fuse || fets > 1) => "Power path".to_string(),
            None if fets == 1 && plug.is_some() => {
                let plug = plug.map_or("", |i| self.parts[i].s.refdes.as_str());
                let entry = block.rank == 0;
                format!("{} {plug}", if entry { "Power input" } else { "Output" })
            }
            None if !q.connector && q.nets.len() > 4 && !value.is_empty() => {
                format!("{value} {}", q.s.refdes)
            }
            None if q.connector && self.on_path(block.anchor) => {
                let entry = block.rank == 0;
                let what = if entry { "Power input" } else { "Output" };
                format!("{what} {}", q.s.refdes)
            }
            None => format!("{kind} {}", q.s.refdes),
        };
        title.chars().take(TITLE_LENGTH).collect()
    }

    /// The supply net of a two-pin part between a supply and ground.
    fn decoupled(&self, part: usize) -> Option<usize> {
        let [Some(a), Some(b)] = self.parts[part].nets[..] else {
            return None;
        };
        match (self.nets[a].ground, self.nets[b].ground) {
            (false, true) if self.nets[a].supply => Some(a),
            (true, false) if self.nets[b].supply => Some(b),
            _ => None,
        }
    }

    /// The blocks with their drawings; `chained` puts larger parts that follow each other in one.
    fn draw_blocks(&self, chained: bool) -> Result<(Vec<Block>, Vec<Canvas>), CommandError> {
        let blocks = self.cluster(chained);
        let mut named: BTreeSet<usize> = BTreeSet::new();
        let mut canvases = vec![];
        for block in &blocks {
            canvases.push(self.build(block, &mut named)?);
        }
        Ok((blocks, canvases))
    }

    fn cluster(&self, chained: bool) -> Vec<Block> {
        let n = self.parts.len();
        let mut home: Vec<Option<usize>> = vec![None; n];
        let mut blocks: Vec<Block> = vec![];
        let leads = if chained {
            self.leads()
        } else {
            (0..n).collect()
        };
        for (i, slot) in home.iter_mut().enumerate() {
            if self.parts[i].is_anchor() && leads[i] == i {
                *slot = Some(blocks.len());
                blocks.push(self.block(i));
            }
        }
        for (i, &lead) in leads.iter().enumerate() {
            if self.parts[i].is_anchor() && lead != i {
                if let Some(b) = home[lead] {
                    home[i] = Some(b);
                    blocks[b].members.push(i);
                }
            }
        }
        // A group of two-pin parts is a block too: around its crystal, else the part with the
        // most signals.
        let mut groups: BTreeMap<&Id, usize> = BTreeMap::new();
        for (i, q) in self.parts.iter().enumerate() {
            let Some(g) = &q.group else { continue };
            if blocks.iter().any(|b| b.group.as_ref() == Some(g)) {
                continue;
            }
            let key = |i: usize| (self.parts[i].crystal, self.signals(i).len());
            let lead = groups.entry(g).or_insert(i);
            if key(i) > key(*lead) {
                *lead = i;
            }
        }
        let mut leads: Vec<usize> = groups.into_values().collect();
        leads.sort_unstable();
        for i in leads {
            home[i] = Some(blocks.len());
            blocks.push(self.block(i));
        }
        // A capacitor goes to the pin of its IC that has the fewest.
        let known = self.known_pins(&blocks);
        let to = self.allot(&home, &blocks, &known);
        let mut load: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for at in known.values() {
            *load.entry(*at).or_default() += 1;
        }
        for (i, slot) in home.iter_mut().enumerate() {
            let (Some(rail), Some(b)) = (self.decoupled(i), to[i]) else {
                continue;
            };
            if let Some(&(_, k)) = known.get(&i) {
                *slot = Some(b);
                blocks[b].decaps.push((i, k));
                continue;
            }
            let served = self.served(i, rail, &blocks).into_iter();
            let pins = served.filter(|s| s.0 == b);
            let have = |s: &(usize, usize)| (load.get(s).copied().unwrap_or(0), s.1);
            if let Some((_, k)) = pins.min_by_key(have) {
                *load.entry((b, k)).or_default() += 1;
                *slot = Some(b);
                blocks[b].decaps.push((i, k));
            }
        }
        loop {
            self.adopt(&mut home, &mut blocks);
            if self.adopt_series(&mut home, &mut blocks) {
                continue;
            }
            // What shares no signal with any block starts one of its own.
            let Some(i) = home.iter().position(Option::is_none) else {
                break;
            };
            let own = |b: &Block| self.parts[i].group.is_some() && self.may_join(i, b);
            if let Some(b) = blocks.iter().position(own) {
                home[i] = Some(b);
                blocks[b].members.push(i);
                continue;
            }
            home[i] = Some(blocks.len());
            blocks.push(self.block(i));
        }
        self.rank(&mut blocks);
        blocks
    }

    fn block(&self, anchor: usize) -> Block {
        Block {
            rank: 4,
            anchor,
            members: vec![],
            decaps: vec![],
            group: self.parts[anchor].group.clone(),
        }
    }

    /// Whether a part may be drawn in a block: one of a group only in a block of that group.
    fn may_join(&self, part: usize, block: &Block) -> bool {
        let group = &self.parts[part].group;
        group.is_none() || *group == block.group
    }

    /// The pins a capacitor on `rail` can serve, as (block, pin of its anchor): supply pins, or
    /// any pin on the rail when there is none.
    /// An output capacitor of a switching regulator serves the pin its inductor is on.
    fn served(&self, cap: usize, rail: usize, blocks: &[Block]) -> Vec<(usize, usize)> {
        if self.parts[cap].apart.is_some() {
            return vec![];
        }
        let pins = |power_only: bool| {
            let mut v = vec![];
            for (b, block) in blocks.iter().enumerate() {
                if !self.may_join(cap, block) {
                    continue;
                }
                let a = &self.parts[block.anchor];
                for (k, net) in a.nets.iter().enumerate() {
                    let power = matches!(a.types[k], PinType::PowerIn | PinType::PowerOut);
                    if *net == Some(rail) && (power || !power_only) {
                        v.push((b, k));
                    }
                }
            }
            v
        };
        // What protects a supply stands where the supply comes in.
        if !self.parts[cap].category.contains("capacitor") {
            let mut plugs = pins(false);
            plugs.retain(|&(b, _)| self.parts[blocks[b].anchor].connector);
            if !plugs.is_empty() {
                return plugs;
            }
        }
        let mut supply = pins(true);
        for (_, b, k, out) in self.chokes(blocks) {
            if out == rail && self.may_join(cap, &blocks[b]) {
                supply.push((b, k));
            }
        }
        if supply.is_empty() {
            pins(false)
        } else {
            supply
        }
    }

    /// The pin of a block's anchor that a capacitor serves, where that is recorded or its wiring or
    /// group says so: capacitor -> (block, pin).
    fn known_pins(&self, blocks: &[Block]) -> BTreeMap<usize, (usize, usize)> {
        let served = decoupling::served_pins(self.p, &netlist::build(self.p));
        let mut known = BTreeMap::new();
        for (i, q) in self.parts.iter().enumerate() {
            let Some(at) = served.get(&q.s.id).filter(|_| self.decoupled(i).is_some()) else {
                continue;
            };
            let own = |b: &Block| self.parts[b.anchor].s.id == at.symbol_id;
            let Some(b) = blocks.iter().position(own) else {
                continue;
            };
            let pins = &self.p.library[&self.parts[blocks[b].anchor].s.component_id];
            let k = pins.symbol.pins.iter().position(|x| x.number == at.pin);
            if let Some(k) = k.filter(|_| self.may_join(i, &blocks[b])) {
                known.insert(i, (b, k));
            }
        }
        known
    }

    /// Record the pin each capacitor is drawn at, so that the next layout and the placement keep it.
    /// Returns a note on those that could as well serve another part.
    fn record_served(&self, blocks: &[Block], next: &mut Project) -> Option<String> {
        let known = self.known_pins(blocks);
        let mut assumed = vec![];
        for (b, block) in blocks.iter().enumerate() {
            let anchor = &self.parts[block.anchor];
            for &(i, k) in &block.decaps {
                let cap = &self.parts[i].s;
                let rail = self.decoupled(i);
                // An output capacitor behind an inductor has no pin of the IC on its net.
                if anchor.nets[k] != rail || !decoupling::is_capacitor(self.p, cap) {
                    continue;
                }
                let pin = self.p.library[&anchor.s.component_id].symbol.pins[k]
                    .number
                    .clone();
                if !known.contains_key(&i) {
                    let others = rail.map(|r| self.served(i, r, blocks)).unwrap_or_default();
                    if others.iter().any(|(o, _)| *o != b) {
                        assumed.push(format!("{} at {}.{pin}", cap.refdes, anchor.s.refdes));
                    }
                }
                // A pin recorded in another group stays recorded.
                let symbol_id = anchor.s.id.clone();
                let serves = &mut next.schematic.serves;
                if known.contains_key(&i) || !serves.contains_key(&cap.id) {
                    serves.insert(cap.id.clone(), ServedPin { symbol_id, pin });
                }
            }
        }
        (!assumed.is_empty()).then(|| {
            format!(
                "layout: nothing says which part these capacitors serve, so this was assumed: {}. SetServedPin records another pin",
                assumed.join(", ")
            )
        })
    }

    /// The block of each decoupling capacitor. One with a known pin goes there. One of a
    /// group stays in it, one drawn beside an IC stays there, one that was only wired to an IC does too. Any other goes first to an IC that
    /// has none on the rail, then to a supply pin without one, then where there are the fewest per
    /// pin of the part. At last an IC still without one gets a wired one from an IC that has more
    /// than it has supply pins.
    fn allot(
        &self,
        home: &[Option<usize>],
        blocks: &[Block],
        known: &BTreeMap<usize, (usize, usize)>,
    ) -> Vec<Option<usize>> {
        let mut to = vec![None; self.parts.len()];
        // (how sure its place is, capacitor, rail, the block it was drawn at)
        let mut caps: Vec<(u8, usize, usize, Option<usize>)> = vec![];
        for (i, slot) in home.iter().enumerate() {
            let Some(rail) = self.decoupled(i).filter(|_| slot.is_none()) else {
                continue;
            };
            let known = known.get(&i).map(|(b, _)| (*b, true));
            let served = self.served(i, rail, blocks);
            let drawn = known.or_else(|| self.drawn_at(i, rail, &served, blocks));
            let sure = match drawn {
                _ if known.is_some() => 0,
                _ if self.parts[i].group.is_some() => 0,
                Some((_, true)) => 1,
                Some((_, false)) => WIRED,
                None => 3,
            };
            caps.push((sure, i, rail, drawn.map(|(b, _)| b)));
        }
        caps.sort_unstable();
        let mut have: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for &(_, i, rail, drawn) in &caps {
            let mut pins: BTreeMap<usize, usize> = BTreeMap::new();
            for (b, _) in self.served(i, rail, blocks) {
                *pins.entry(b).or_default() += 1;
            }
            let share = |&(b, pins): &(usize, usize)| {
                let have = have.get(&(b, rail)).copied().unwrap_or(0);
                let size = self.parts[blocks[b].anchor].nets.len();
                let each = (have / pins + 1) * 1000 / size.max(1);
                (have > 0, have >= pins, each, b)
            };
            let best = pins.into_iter().min_by_key(share).map(|(b, _)| b);
            if let Some(b) = drawn.or(best) {
                to[i] = Some(b);
                *have.entry((b, rail)).or_default() += 1;
            }
        }
        let rails: BTreeSet<usize> = caps.iter().map(|c| c.2).collect();
        for rail in rails {
            for (b, block) in blocks.iter().enumerate() {
                let bare = !have.contains_key(&(b, rail)) && !self.parts[block.anchor].connector;
                if !bare || self.supply_pins(block, rail) == 0 {
                    continue;
                }
                let spare = |c: &&(u8, usize, usize, Option<usize>)| {
                    let from = to[c.1].filter(|_| c.0 == WIRED && c.2 == rail);
                    from.is_some_and(|d| have[&(d, rail)] > self.supply_pins(&blocks[d], rail))
                };
                let Some(i) = caps.iter().rev().find(spare).map(|c| c.1) else {
                    continue;
                };
                if let Some(n) = to[i].and_then(|d| have.get_mut(&(d, rail))) {
                    *n -= 1;
                }
                to[i] = Some(b);
                have.insert((b, rail), 1);
            }
        }
        to
    }

    /// How many supply pins the anchor of a block has on a rail.
    fn supply_pins(&self, block: &Block, rail: usize) -> usize {
        let a = &self.parts[block.anchor];
        let pins = a.nets.iter().zip(&a.types);
        pins.filter(|(n, t)| **n == Some(rail) && matches!(t, PinType::PowerIn | PinType::PowerOut))
            .count()
    }

    /// The block whose supply pin a capacitor without a group was wired to, else was drawn close
    /// to, and whether it was close.
    fn drawn_at(
        &self,
        cap: usize,
        rail: usize,
        served: &[(usize, usize)],
        blocks: &[Block],
    ) -> Option<(usize, bool)> {
        let q = &self.parts[cap];
        if q.group.is_some() {
            return None;
        }
        let (at, wiring) = &q.old[q.nets.iter().position(|n| *n == Some(rail))?];
        let pin = |&(b, k): &(usize, usize)| &self.parts[blocks[b].anchor].old[k];
        // An earlier layout drew it in the frame of an IC.
        let frame = self.frames.iter().find(|f| f.contains(*at));
        if let Some(frame) = frame {
            let framed = served.iter().filter(|s| frame.contains(pin(s).0));
            let framed = framed.min_by(|x, y| pin(x).0.dist(*at).total_cmp(&pin(y).0.dist(*at)));
            if let Some((b, _)) = framed {
                return Some((*b, true));
            }
        }
        let wired = |s: &&(usize, usize)| wiring.is_some() && pin(s).1 == *wiring;
        let near = served.iter().map(|s| (pin(s).0.dist(*at) / 1e6, s.0));
        let wired = served.iter().filter(wired);
        let wired = wired.map(|s| (pin(s).0.dist(*at) / 1e6, s.0));
        let first = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        wired
            .min_by(first)
            .or_else(|| near.filter(|(d, _)| *d <= BESIDE).min_by(first))
            .map(|(d, b)| (b, d <= BESIDE))
    }

    /// The blocks that stay together, the one with the biggest anchor first.
    fn units(&self, blocks: &[Block]) -> Vec<Vec<usize>> {
        let mut units: Vec<Vec<usize>> = vec![];
        for (i, b) in blocks.iter().enumerate() {
            let fixing = |b: &Block| b.group.is_none() && self.parts[b.anchor].mechanical();
            let same = |u: &Vec<usize>| {
                let o = &blocks[u[0]];
                b.group.is_some() && o.group == b.group || fixing(b) && fixing(o)
            };
            match units.iter().position(same) {
                Some(u) => units[u].push(i),
                None => units.push(vec![i]),
            }
        }
        for u in &mut units {
            u.sort_by_key(|&i| (Reverse(self.parts[blocks[i].anchor].nets.len()), i));
        }
        units
    }

    /// Give every part without a block to the one it shares the most signal nets with, in rounds
    /// from the anchors outwards. A net with few pins says more than one with many.
    fn adopt(&self, home: &mut [Option<usize>], blocks: &mut [Block]) {
        loop {
            let nets: Vec<BTreeSet<usize>> = blocks
                .iter()
                .map(|b| b.parts().flat_map(|i| self.signals(i)).collect())
                .collect();
            let mut found = false;
            for (i, slot) in home.iter_mut().enumerate() {
                if slot.is_some() {
                    continue;
                }
                let mine = self.signals(i);
                let score = |b: usize| -> usize {
                    let shared = mine.intersection(&nets[b]);
                    shared.map(|&n| 1_000_000 / self.nets[n].pins).sum()
                };
                // A crystal keeps its load capacitors. Of equals, an IC takes a part before a
                // connector does.
                let anchor = |b: usize| &self.parts[blocks[b].anchor];
                let best = (0..blocks.len())
                    .filter(|&b| self.may_join(i, &blocks[b]))
                    .map(|b| {
                        (
                            score(b),
                            anchor(b).crystal,
                            !anchor(b).connector,
                            Reverse(b),
                        )
                    })
                    .filter(|(s, ..)| *s > 0)
                    .max();
                if let Some((_, _, _, Reverse(b))) = best {
                    *slot = Some(b);
                    blocks[b].members.push(i);
                    found = true;
                }
            }
            if !found {
                return;
            }
        }
    }

    /// Give one part in series with a supply to the block that has that supply, the rarer net
    /// first and a connector before an IC. False when there is none.
    fn adopt_series(&self, home: &mut [Option<usize>], blocks: &mut [Block]) -> bool {
        for (i, slot) in home.iter_mut().enumerate() {
            if slot.is_some() || !(self.in_series(i) || self.bridges(i)) {
                continue;
            }
            let score = |b: &Block| -> usize {
                let nets = self.parts[i].nets.iter().flatten();
                let shared =
                    nets.filter(|n| b.parts().any(|j| self.parts[j].nets.contains(&Some(**n))));
                shared.map(|&n| 1_000_000 / self.nets[n].pins.max(1)).sum()
            };
            let best = (0..blocks.len())
                .filter(|&b| self.may_join(i, &blocks[b]))
                .map(|b| {
                    let connector = self.parts[blocks[b].anchor].connector;
                    (score(&blocks[b]), connector, Reverse(b))
                })
                .filter(|(s, ..)| *s > 0)
                .max();
            if let Some((_, _, Reverse(b))) = best {
                *slot = Some(b);
                blocks[b].members.push(i);
                return true;
            }
        }
        false
    }

    /// Columns from left to right: 0 power entry, 1 regulators, 2 crystal and buttons of the main
    /// IC, 3 the main IC, 4 other ICs, 5 other connectors, indicators and loose parts, 6 fixings.
    fn rank(&self, blocks: &mut [Block]) {
        let chokes = self.chokes(blocks);
        let switcher: BTreeSet<usize> = chokes.iter().map(|c| blocks[c.1].anchor).collect();
        let mut driven: BTreeSet<usize> = self
            .parts
            .iter()
            .flat_map(|q| q.nets.iter().zip(&q.types))
            .filter(|(_, t)| **t == PinType::PowerOut)
            .filter_map(|(n, _)| *n)
            .collect();
        driven.extend(chokes.iter().map(|c| c.3));
        // A supply made from another one stands to the right of its source.
        let out: Vec<BTreeSet<usize>> = blocks
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let q = &self.parts[b.anchor];
                let own = q.nets.iter().zip(&q.types);
                let own = own.filter(|(_, t)| **t == PinType::PowerOut);
                let choked = chokes.iter().filter(|c| c.1 == i).map(|c| c.3);
                own.filter_map(|(n, _)| *n).chain(choked).collect()
            })
            .collect();
        let fed = |i: usize, j: usize| {
            let own = &out[j];
            let nets = self.parts[blocks[j].anchor].nets.iter().flatten();
            nets.copied()
                .any(|n| out[i].contains(&n) && !own.contains(&n))
        };
        let mut depth = vec![0u8; blocks.len()];
        for _ in 0..blocks.len().min(8) {
            for j in 0..blocks.len() {
                let before = (0..blocks.len()).filter(|&i| i != j && fed(i, j));
                depth[j] = before.map(|i| depth[i] + 1).max().unwrap_or(0).min(9);
            }
        }
        let main = blocks
            .iter()
            .map(|b| b.anchor)
            .filter(|&a| {
                let q = &self.parts[a];
                let source = q.has(PinType::PowerOut) || switcher.contains(&a);
                q.is_anchor() && !q.connector && !q.category.contains("switch") && !source
            })
            .max_by_key(|&a| (self.parts[a].nets.len(), Reverse(a)));
        for (b, depth) in blocks.iter_mut().zip(depth) {
            let q = &self.parts[b.anchor];
            let entry = b.parts().any(|i| {
                let nets = self.parts[i].nets.iter().flatten();
                let fresh = |n: &usize| self.nets[*n].supply && !self.nets[*n].comes_in;
                let mut nets = nets.filter(|n| fresh(n) && !driven.contains(n));
                self.parts[i].connector && nets.next().is_some()
            });
            let feeds =
                |n: &usize| self.nets[*n].supply && !self.nets[*n].comes_in && !driven.contains(n);
            let plug = b.parts().any(|i| self.parts[i].connector);
            let source = q.has(PinType::PowerOut) || switcher.contains(&b.anchor);
            let rank = if q.antenna {
                // Radio signals run from the IC on the left to the antenna on the right.
                5
            } else if entry && !q.connector && !source && main != Some(b.anchor) {
                0
            } else if q.mechanical() {
                6
            } else if q.connector {
                // A connector on a rail a regulator drives is an output, unless it feeds another.
                let fed = q.nets.iter().flatten().any(|n| driven.contains(n));
                if q.nets.iter().flatten().any(feeds) || (main.is_none() && !fed) {
                    0
                } else {
                    5
                }
            } else if q.has(PinType::PowerOut) || switcher.contains(&b.anchor) {
                1
            } else if main == Some(b.anchor) {
                3
            } else if main.is_some() && (q.crystal || q.category.contains("switch")) {
                2
            } else if plug && self.on_path(b.anchor) {
                5
            } else if q.is_anchor() || q.group.is_some() && !q.category.contains("led") {
                4
            } else {
                5
            };
            b.rank = 10 * rank + if rank == 1 { depth } else { 0 };
        }
    }

    // ---- symbols

    /// Everything a part draws around the origin.
    fn outline(&self, part: usize, (rotation, mirror): Pose) -> Outline {
        let mut s = self.parts[part].s.clone();
        s.position = Point::new(0, 0);
        s.rotation = rotation;
        s.mirror = mirror;
        // Texts moved by hand go back to their automatic places, like the part itself.
        s.field_placement.clear();
        let def = &self.p.library[&s.component_id].symbol;
        let body = draw::symbol_body(def, &s);
        let center = body.center();
        let mut o = Outline::default();
        let mut shortest = f64::INFINITY;
        for pin in draw::placed_pins(def, &s) {
            let (x, y) = pos(pin.at);
            let (dx, dy) = pin.direction();
            let length = (pin.inner.0 - x).abs() + (pin.inner.1 - y).abs();
            shortest = shortest.min(length);
            if length > 0.3 {
                // The tip itself stays free: wires end there.
                let from = (x + dx * 0.2, y + dy * 0.2);
                o.leads.push(Bounds::of(&[from, pin.inner]));
            }
            let (dx, dy) = if length > 0.0 {
                (dx, dy)
            } else {
                (center.0 - x, center.1 - y)
            };
            let out = if dx.abs() >= dy.abs() {
                (if dx > 0.0 { -1 } else { 1 }, 0)
            } else {
                (0, if dy > 0.0 { -1 } else { 1 })
            };
            o.tips.push((pin.at, out));
            if self.open.contains(&(&s.id, pin.number.as_str())) {
                o.boxes.push(Bounds::of(&[(x, y)]).inflate(1.0));
            }
        }
        // Wires keep clear of the body, but must reach pins that end on it.
        o.boxes
            .push(body.inflate((shortest - 0.1).clamp(-0.05, 0.6)));
        for d in draw::draw_symbol(self.p, &s) {
            if matches!(d.shape, Shape::Text { .. }) {
                let pin = matches!(d.role, Role::PinName | Role::PinNumber);
                let room = if pin { 0.1 } else { draw::TEXT_CLEAR + 0.15 };
                o.boxes.push(d.shape.bounds().inflate(room));
            }
        }
        o
    }

    /// The turns of a two-pin part that put its ground pin down and its supply pin up; all four
    /// when nothing decides.
    fn poses(&self, part: usize) -> Vec<Pose> {
        let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
        let all = turns.map(|r| (r, false));
        let nets = &self.parts[part].nets;
        if nets.len() != 2 || self.parts[part].connector {
            // Texts of a larger part stay beside it as long as it is upright.
            return vec![(Rotation::R0, false), (Rotation::R0, true)];
        }
        if self.in_series(part) {
            let lying = |pose: &Pose| {
                let o = self.outline(part, *pose);
                o.tips.iter().all(|(_, out)| out.1 == 0)
            };
            let lying: Vec<Pose> = all.iter().copied().filter(lying).collect();
            if !lying.is_empty() {
                return lying;
            }
        }
        let right = |pose: &Pose| {
            let o = self.outline(part, *pose);
            o.tips.iter().zip(nets).all(|((_, out), net)| match net {
                Some(n) if self.nets[*n].down => *out == DOWN,
                Some(n) if self.nets[*n].common => *out == UP,
                _ => true,
            })
        };
        let good: Vec<Pose> = all.iter().copied().filter(right).collect();
        if good.is_empty() {
            all.to_vec()
        } else {
            good
        }
    }

    fn anchor_pose(&self, block: &Block) -> Pose {
        let q = &self.parts[block.anchor];
        if !q.is_anchor() {
            return self.poses(block.anchor)[0];
        }
        if q.connector {
            // The pins of a connector face the circuit: right on the left of the sheet.
            let want: Dir = if block.rank == 0 { (1, 0) } else { (-1, 0) };
            let faces = |m: bool| {
                let o = self.outline(block.anchor, (Rotation::R0, m));
                o.tips.iter().all(|(_, out)| *out == want)
            };
            if let Some(m) = [false, true].into_iter().find(|m| faces(*m)) {
                return (Rotation::R0, m);
            }
        }
        (Rotation::R0, q.s.mirror)
    }

    // ---- one block

    /// Draw a block, with more room between its parts while a label finds no place.
    fn build(&self, b: &Block, named: &mut BTreeSet<usize>) -> Result<Canvas, CommandError> {
        let mut best: Option<(Canvas, BTreeSet<usize>)> = None;
        let mut failed = None;
        for (round, gap) in GAPS.into_iter().enumerate() {
            let draw = |style: Style| -> Result<(Canvas, BTreeSet<usize>), CommandError> {
                let mut names = named.clone();
                let c = self.build_with(b, &mut names, gap, style)?;
                Ok((c, names))
            };
            let draw = &draw;
            let drawn: Vec<_> = std::thread::scope(|s| {
                let all = STYLES.map(|style| s.spawn(move || draw(style)));
                all.into_iter()
                    .map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            });
            let bad = |c: &Canvas| (c.blocked.is_some(), c.crowded.len(), c.mess());
            for one in drawn {
                match one {
                    Ok((c, names)) => {
                        if best.as_ref().is_none_or(|(o, _)| bad(&c) < bad(o)) {
                            best = Some((c, names));
                        }
                    }
                    Err(e) => failed = failed.or(Some(e)),
                }
            }
            // Parts at different heights are worth one more try with more room.
            let done = |c: &Canvas| c.crowded.is_empty() && (round > 0 || c.ragged() == 0);
            if best.as_ref().is_some_and(|(c, _)| done(c)) {
                break;
            }
        }
        match (best, failed) {
            (Some((c, names)), _) => {
                *named = names;
                Ok(c)
            }
            (None, Some(e)) => Err(e),
            (None, None) => Ok(Canvas::default()),
        }
    }

    fn build_with(
        &self,
        b: &Block,
        named: &mut BTreeSet<usize>,
        gap: f64,
        style: Style,
    ) -> Result<Canvas, CommandError> {
        let mut c = Canvas {
            gap,
            style,
            ..Canvas::default()
        };
        let mut inner: BTreeMap<usize, usize> = BTreeMap::new();
        for i in b.parts() {
            for n in self.parts[i].nets.iter().flatten() {
                *inner.entry(*n).or_default() += 1;
            }
        }
        let leaves = |n: usize| inner[&n] < self.nets[n].pins || self.nets[n].stays;
        // The connector the power comes in on stands on the left.
        let plug = b.parts().filter(|&i| self.parts[i].connector).min();
        let source = plug.filter(|_| b.rank == 0);
        let anchor = &self.parts[b.anchor];
        let pose = self.anchor_pose(b);
        let outline = self.outline(b.anchor, pose);
        c.put(b.anchor, &outline, Point::new(0, 0), pose, &anchor.nets);
        for ((at, out), net) in outline.tips.iter().zip(&anchor.nets) {
            if let Some(n) = net {
                c.hold(*at, *out, HOLD_LONG, *n);
                c.corridors.push(Seg::new(*at, step(*at, *out, 14), *n));
            }
        }

        // The anchor's own stubs, as long as there is room: first nets no other part here has.
        let own: BTreeMap<usize, usize> =
            anchor
                .nets
                .iter()
                .flatten()
                .fold(BTreeMap::new(), |mut m, n| {
                    *m.entry(*n).or_default() += 1;
                    m
                });
        for n in self.in_drawing_order(&outline, &anchor.nets) {
            if !self.nets[n].common && own[&n] == inner[&n] {
                self.finish(&mut c, n, leaves(n), false, true)?;
            }
        }
        let mut supplies: Vec<(Nm, usize)> = vec![];
        for (k, ((at, _), net)) in outline.tips.iter().zip(&anchor.nets).enumerate() {
            if let Some(n) = net.filter(|n| self.nets[*n].common) {
                // Ports hang below the lowest ground pin and stand on the highest supply pin.
                supplies.push((if self.nets[n].ground { at.y } else { -at.y }, k));
            }
        }
        supplies.sort_unstable();
        for (_, k) in supplies {
            if let Some(n) = anchor.nets[k] {
                let (at, out) = outline.tips[k];
                // A pin with a row of capacitors is wired to the row, which has the port.
                let row = b.decaps.iter().filter(|(_, j)| anchor.nets[*j] == Some(n));
                if !c.link(at, out, n, SUPPLY_LIMIT) && row.count() < 2 {
                    let label = self.label_of(n)?;
                    c.stub(&Comp::pin(at, out), n, &label, 6, false);
                }
            }
        }
        for h in &mut c.holds {
            h.seg.b = step(h.seg.a, h.out, HOLD);
        }
        // Capacitors that share a supply and a ground, or follow an inductor, stand in rows.
        let mut rails: BTreeMap<Vec<usize>, Vec<(usize, usize)>> = BTreeMap::new();
        for &(i, k) in &b.decaps {
            let mut key: Vec<usize> = self.parts[i].nets.iter().flatten().copied().collect();
            key.sort_unstable();
            rails.entry(key).or_default().push((i, k));
        }
        // Supply pins without a capacitor get their port first, before parts close them in, then
        // the pins with capacitors are wired to them, and the grounds hang down where room is left.
        self.port_pins(&mut c, b, &outline, |k, n| {
            !self.nets[n].down
                && !b
                    .decaps
                    .iter()
                    .any(|(_, j)| anchor.nets[*j] == anchor.nets[k])
        })?;
        let mut outputs = vec![];
        for (nets, caps) in rails {
            let direct = caps
                .iter()
                .all(|(_, k)| anchor.nets[*k].is_some_and(|n| nets.contains(&n)));
            if !direct {
                outputs.push(caps);
            } else if caps.len() == 1 {
                self.settle(&mut c, caps[0].0, Some(outline.tips[caps[0].1]), source)?;
            } else {
                self.stand_in_rows(&mut c, &caps, &outline, None)?;
                for (k, (at, out)) in outline.tips.iter().enumerate() {
                    if let Some(n) = anchor.nets[k].filter(|n| nets.contains(n)) {
                        if !self.nets[n].ground {
                            c.link(*at, *out, n, PATH_LIMIT);
                        }
                    }
                }
            }
        }
        self.port_pins(&mut c, b, &outline, |_, _| true)?;
        // An inductor and the capacitors behind it come before what surrounds them.
        let mut rest = b.members.clone();
        for caps in outputs {
            let (first, k) = caps[0];
            let rail = self.decoupled(first);
            let choke = rest.iter().position(|&i| {
                let nets = &self.parts[i].nets;
                nets.len() == 2 && nets.contains(&anchor.nets[k]) && nets.contains(&rail)
            });
            let choke = choke.map(|j| rest.remove(j));
            if let Some(i) = choke {
                // The capacitors have the port of the output.
                c.mute = rail;
                self.settle(&mut c, i, None, source)?;
                c.mute = None;
            }
            self.stand_in_rows(&mut c, &caps, &outline, anchor.nets[k])?;
            if let (Some(n), Some(put)) = (rail, c.placed.iter().find(|q| Some(q.part) == choke)) {
                let tips = self.outline(put.part, put.pose).tips;
                let nets = &self.parts[put.part].nets;
                let end = tips.iter().zip(nets).find(|(_, m)| **m == Some(n));
                if let Some(((at, out), _)) = end {
                    let at = at.plus(put.at);
                    c.link(at, *out, n, PATH_LIMIT);
                }
            }
        }
        // Capacitors of a supply that the anchor has no pin on, such as the bus of a half bridge,
        // wait for the part they serve.
        let mut bus: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        rest.retain(|&i| {
            let rail = self
                .decoupled(i)
                .filter(|r| self.nets[*r].common && !anchor.nets.contains(&Some(*r)))
                .filter(|_| self.parts[i].category.contains("capacitor"));
            let on = |r: usize| {
                let mut parts = b.parts().map(|j| &self.parts[j].nets);
                parts.any(|nets| nets.len() > 2 && nets.contains(&Some(r)))
            };
            match rail.filter(|r| on(*r)) {
                Some(r) => bus.entry(r).or_default().push(i),
                None => return true,
            }
            false
        });
        while !rest.is_empty() {
            // The part with the most pins to connect goes next.
            let ready = |i: usize| {
                let nets = self.signals(i);
                nets.iter()
                    .filter(|n| !c.goals(**n, None).is_empty())
                    .count()
            };
            let next = (0..rest.len()).max_by_key(|&j| {
                (
                    ready(rest[j]),
                    Reverse(if style.last { rest.len() - j } else { j }),
                )
            });
            let i = rest.remove(next.unwrap_or_default());
            self.settle(&mut c, i, None, source)?;
            // Name a net as soon as its last part is there, while there is room for the label.
            for n in self.signals(i) {
                if !rest.iter().any(|&j| self.parts[j].nets.contains(&Some(n))) {
                    self.finish(&mut c, n, leaves(n), false, false)?;
                }
            }
        }

        for (rail, caps) in bus {
            let pin = c.placed.iter().find_map(|put| {
                let nets = &self.parts[put.part].nets;
                let k = nets.iter().position(|n| *n == Some(rail))?;
                let (at, out) = *self.outline(put.part, put.pose).tips.get(k)?;
                (nets.len() > 2).then(|| (at.plus(put.at), out))
            });
            let row = match pin {
                Some(pin) if caps.len() > 1 => self.stand_in_row(&mut c, &caps, pin)?,
                _ => false,
            };
            if !row {
                for i in caps {
                    self.settle(&mut c, i, pin, source)?;
                }
            }
        }

        let nets: Vec<usize> = inner.keys().copied().collect();
        for &n in &nets {
            let alone = own.get(&n) == Some(&inner[&n]);
            self.finish(&mut c, n, leaves(n), true, alone)?;
        }
        // A net's other labels appear once on the sheet.
        for n in nets {
            if !named.insert(n) {
                continue;
            }
            for l in self.nets[n].labels.iter().skip(1) {
                if let Some(comp) = c.components(n).first() {
                    c.name(comp, n, l);
                }
            }
        }
        Ok(c)
    }

    /// Give the pins of the anchor that `which` (pin, net) picks and no wire reaches their ports.
    fn port_pins(
        &self,
        c: &mut Canvas,
        b: &Block,
        outline: &Outline,
        which: impl Fn(usize, usize) -> bool,
    ) -> Result<(), CommandError> {
        let nets = &self.parts[b.anchor].nets;
        for (k, (at, out)) in outline.tips.iter().enumerate() {
            let common = |n: &usize| self.nets[*n].common && which(k, *n);
            let Some(n) = nets[k].filter(common) else {
                continue;
            };
            if c.is_wired(*at, n) {
                continue;
            }
            let label = self.label_of(n)?;
            let pin = Comp::pin(*at, *out);
            if !c.stub(&pin, n, &label, STUB_LIMIT / 2, false) {
                c.stub(&pin, n, &label, STUB_LIMIT, true);
            }
        }
        Ok(())
    }

    /// Draw capacitors in rows near the pin they serve, or near the output of the inductor on
    /// `switching`; one by one where a row has no room.
    fn stand_in_rows(
        &self,
        c: &mut Canvas,
        caps: &[(usize, usize)],
        outline: &Outline,
        switching: Option<usize>,
    ) -> Result<(), CommandError> {
        let parts = caps.len().div_ceil(ROW);
        for some in caps.chunks(caps.len().div_ceil(parts)) {
            let (first, k) = some[0];
            let near = switching.and_then(|_| self.output_of(c, first, switching));
            let near = near.unwrap_or(outline.tips[k]);
            let row: Vec<usize> = some.iter().map(|(i, _)| *i).collect();
            if !self.stand_in_row(c, &row, near)? {
                for &(i, k) in some {
                    self.settle(c, i, Some(outline.tips[k]), None)?;
                }
            }
        }
        Ok(())
    }

    /// Where the inductor between `switching` and the supply of a capacitor delivers that supply.
    fn output_of(&self, c: &Canvas, cap: usize, switching: Option<usize>) -> Option<(Point, Dir)> {
        let rail = self.decoupled(cap).filter(|r| switching != Some(*r))?;
        let choke = |put: &&Put| {
            let nets = &self.parts[put.part].nets;
            nets.len() == 2 && nets.contains(&switching) && nets.contains(&Some(rail))
        };
        let put = c.placed.iter().find(choke)?;
        let pin = self.parts[put.part]
            .nets
            .iter()
            .position(|n| *n == Some(rail))?;
        let tips = self.outline(put.part, put.pose).tips;
        let (at, out) = tips.get(pin)?;
        Some((at.plus(put.at), *out))
    }

    /// Draw capacitors of one supply upright at one height and one pitch, between a supply line
    /// with its port above and a ground line with its port below, on the free place nearest to
    /// `near`. False, with nothing drawn, when there is none.
    fn stand_in_row(
        &self,
        c: &mut Canvas,
        caps: &[usize],
        (near, out): (Point, Dir),
    ) -> Result<bool, CommandError> {
        struct Leg {
            part: usize,
            pose: Pose,
            outline: Outline,
            top: Point,
            bottom: Point,
        }
        let mut legs: Vec<Leg> = vec![];
        for &part in caps {
            let pose = self.poses(part)[0];
            let outline = self.outline(part, pose);
            let ground = |n: &Option<usize>| n.is_some_and(|n| self.nets[n].ground);
            let low = usize::from(!ground(&self.parts[part].nets[0]));
            let ((top, up), (bottom, down)) = (outline.tips[1 - low], outline.tips[low]);
            if up != UP || down != DOWN || top.x != bottom.x || !on_grid(top) || !on_grid(bottom) {
                return Ok(false);
            }
            legs.push(Leg {
                part,
                pose,
                outline,
                top,
                bottom,
            });
        }
        let Some(rail) = self.decoupled(caps[0]) else {
            return Ok(false);
        };
        let Some(ground) = self.parts[caps[0]]
            .nets
            .iter()
            .flatten()
            .find(|n| **n != rail)
        else {
            return Ok(false);
        };
        // One pitch for all, as wide as the widest part with its texts.
        let reach = |l: &Leg| {
            let (hull, (x, _)) = (l.outline.hull(), pos(l.top));
            (hull.x0 - x, hull.x1 - x)
        };
        let left = legs.iter().map(|l| reach(l).0).fold(0.0, f64::min);
        let right = legs.iter().map(|l| reach(l).1).fold(0.0, f64::max);
        let pitch = ((right - left + 1.0) / G_MM).ceil() as Nm;
        let depth = legs.iter().map(|l| (l.top.y - l.bottom.y) / G).max();
        let depth = depth.unwrap_or(0);

        let mut row = Canvas::default();
        for (j, l) in legs.iter().enumerate() {
            let at = Point::new(j as Nm * pitch * G, 0);
            let nets = &self.parts[l.part].nets;
            row.put(l.part, &l.outline, at.minus(l.top), l.pose, nets);
            // The lines run one step beyond the pins, where the wires of other parts meet them.
            let (foot, base) = (at.minus(l.top).plus(l.bottom), step(at, DOWN, depth + 1));
            let head = step(at, UP, 1);
            row.wires.push(Seg::new(foot, base, *ground));
            row.wires.push(Seg::new(at, head, rail));
            if j + 1 < legs.len() {
                let across = |p: Point, net: usize| Seg::new(p, step(p, DIRS[0], pitch), net);
                row.wires.push(across(head, rail));
                row.wires.push(across(base, *ground));
            }
        }
        // The ports stand at the end away from the pin.
        let length = (legs.len() as Nm - 1) * pitch;
        let first = Point::new(if out == DIRS[0] { length * G } else { 0 }, 0);
        for (net, from, way) in [
            (rail, step(first, UP, 1), UP),
            (*ground, step(first, DOWN, depth + 1), DOWN),
        ] {
            let label = self.label_of(net)?;
            let stub = if label.kind == LabelKind::Power { 1 } else { 2 };
            let position = step(from, way, stub);
            row.wires.push(Seg::new(from, position, net));
            let port = label.kind == LabelKind::Power;
            let label = NetLabel {
                position,
                orientation: (!port).then_some(LabelOrientation::Right),
                ..label
            };
            let ink = draw::draw_label(&label);
            row.boxes.extend(ink.iter().map(|d| d.shape.bounds()));
            let keep = keep_out(&label).into_iter();
            row.keeps.extend(keep.map(|b| (b, net)));
            row.labels.push((label, net));
        }

        let hull = row.extent().inflate(c.gap);
        let origin = Point::new(near.x - near.x.rem_euclid(G), near.y - near.y.rem_euclid(G));
        let goal = pos(near);
        // Best in line with the pin, so that the supply runs straight past the capacitors into it.
        let mut straight: Vec<(Nm, Point)> = vec![];
        for d in ROW_NEAR..=ROW_WINDOW {
            let at = match out {
                (1, 0) => near.plus(Point::new(d * G, -G)),
                (-1, 0) => near.minus(Point::new((d + length) * G, G)),
                _ => break,
            };
            if !on_grid(at) {
                break;
            }
            let b = moved(hull, pos(at));
            let crossed = c.corridors.iter().filter(|s| s.net != rail);
            let crossed = crossed.filter(|s| runs_through(&b, s)).count();
            if c.is_empty(&b) {
                straight.push((d + 8 * crossed as Nm, at));
            }
        }
        straight.sort_unstable();
        for (_, at) in straight {
            let end = step(at, DIRS[0], if out == DIRS[0] { 0 } else { length });
            let line = Seg::new(near, step(end, UP, 1), rail);
            let other = |n: Option<usize>| n != Some(rail);
            let struck = c.wires.iter().any(|w| other(Some(w.net)) && line.joins(w))
                || c.tips.iter().any(|t| other(t.net) && line.touches(t.at))
                || c.labels
                    .iter()
                    .any(|(l, n)| other(Some(*n)) && line.touches(l.position))
                || (c.holds.iter()).any(|h| other(Some(h.seg.net)) && line.touches(h.exit()))
                || c.over_ink(&line);
            if !struck {
                c.add(row, at);
                c.wires.push(line);
                c.holds.retain(|h| h.seg.a != near);
                return Ok(true);
            }
        }
        let mut places: Vec<(Nm, Nm, Point)> = vec![];
        for x in -ROW_WINDOW..=ROW_WINDOW {
            for y in -ROW_WINDOW..=ROW_WINDOW {
                let at = origin.plus(Point::new(x * G, y * G));
                let b = moved(hull, pos(at));
                let away = |v: f64, lo: f64, hi: f64| (lo - v).max(v - hi).max(0.0);
                let far = away(goal.0, b.x0, b.x1) + away(goal.1, b.y0, b.y1);
                let crossed = c.corridors.iter().filter(|s| runs_through(&b, s)).count();
                let (cx, cy) = b.center();
                let middle = (cx - goal.0).abs() + (cy - goal.1).abs();
                let cost = (far / G_MM) as Nm + 8 * crossed as Nm;
                places.push((cost, middle as Nm, at));
            }
        }
        places.sort_unstable();
        let place = places
            .iter()
            .find(|(_, _, at)| c.is_empty(&moved(hull, pos(*at))));
        let Some(&(_, _, at)) = place else {
            return Ok(false);
        };
        c.add(row, at);
        Ok(true)
    }

    /// Nets of the anchor, pins that leave up or down from right to left (their labels read to the
    /// right), then the rows from top to bottom.
    fn in_drawing_order(&self, o: &Outline, nets: &[Option<usize>]) -> Vec<usize> {
        let mut v: Vec<(bool, Nm, usize)> = vec![];
        for ((at, out), net) in o.tips.iter().zip(nets) {
            if let Some(n) = net {
                let row = out.1 == 0;
                v.push((row, if row { -at.y } else { -at.x }, *n));
            }
        }
        v.sort_unstable();
        let mut seen = BTreeSet::new();
        v.into_iter()
            .map(|(_, _, n)| n)
            .filter(|n| seen.insert(*n))
            .collect()
    }

    /// Wire what is still apart and name every piece that needs a name. `last` also uses places
    /// that cross wires, and in the end the pin itself. The pins of a net that is `alone` on one
    /// part are each named rather than joined round the part.
    fn finish(
        &self,
        c: &mut Canvas,
        net: usize,
        leaves: bool,
        last: bool,
        alone: bool,
    ) -> Result<(), CommandError> {
        let n = &self.nets[net];
        let named = !n.labels.is_empty() || leaves;
        let limit = match (n.common, named && alone) {
            (true, _) => SUPPLY_LIMIT,
            (_, true) => ROUND_LIMIT,
            _ => WIRE_LIMIT,
        };
        for (at, out) in c.tips_of(net) {
            c.link(at, out, net, limit);
        }
        let comps = c.components(net);
        if n.labels.is_empty() && !leaves && comps.len() < 2 {
            return Ok(());
        }
        let label = self.label_of(net)?;
        for comp in &comps {
            if c.is_named(comp, net) {
                continue;
            }
            if last {
                c.name(comp, net, &label);
            } else {
                c.stub(comp, net, &label, STUB_LIMIT, false);
            }
        }
        Ok(())
    }

    /// Whether a part stands at a supply of its block, wired to it, instead of having a port.
    fn follows(&self, part: usize, net: usize) -> bool {
        let large = self.parts[part].is_anchor() && self.on_path(part);
        !self.nets[net].ground && (large || self.in_series(part) || self.bridges(part))
    }

    /// Place one part beside the anchor. `serves` is the supply pin a decoupling capacitor belongs to.
    fn settle(
        &self,
        c: &mut Canvas,
        part: usize,
        serves: Option<(Point, Dir)>,
        source: Option<usize>,
    ) -> Result<(), CommandError> {
        let nets = &self.parts[part].nets;
        let mut targets: Vec<Vec<Point>> = vec![];
        for net in nets {
            targets.push(match (net, serves) {
                (Some(n), Some(pin)) if !self.nets[*n].ground => c.around(*n, pin),
                (Some(n), None) if !self.nets[*n].common || self.follows(part, *n) => {
                    c.goals(*n, None).into_keys().collect()
                }
                _ => vec![],
            });
        }
        if targets.iter().all(Vec::is_empty) {
            if let Some(first) = targets.first_mut() {
                first.push(Point::new(0, 0));
            }
        }
        let poses: Vec<(Pose, Outline)> = self
            .poses(part)
            .into_iter()
            .map(|pose| (pose, self.outline(part, pose)))
            .collect();
        let large = nets.len() > 2;
        for (window, air) in [(WINDOW, AIR), (4 * WINDOW, AIR), (4 * WINDOW, 0.0)] {
            // Larger parts of one function stand apart, with room for what goes between them.
            let crowds = |o: &Outline, at: Point| {
                let b = moved(o.hull(), pos(at)).inflate(air);
                large && air > 0.0 && c.boxes.iter().any(|x| x.overlaps(&b))
            };
            let mut first: Option<(usize, Point)> = None;
            let path = self.parts[part].nets.len() != 2 && self.on_path(part);
            let flows = match source {
                Some(plug) if plug == part => -1.0,
                _ if self.in_series(part) || path || self.parts[part].antenna => 1.0,
                _ => 0.0,
            };
            let spots = self.spots(c, nets, &targets, &poses, window, flows);
            // All pins wired, else a signal without a way to its net on a label.
            for loose in [false, true] {
                let mut tried: Vec<Point> = vec![];
                for spot in &spots {
                    let close = |q: &Point| {
                        (q.x - spot.at.x).abs().max((q.y - spot.at.y).abs()) < SPREAD * G
                    };
                    if tried.len() >= ATTEMPTS && tried.iter().any(close) {
                        continue;
                    }
                    let (pose, outline) = &poses[spot.pose];
                    if crowds(outline, spot.at) || !c.fits(outline, spot.at, nets) {
                        continue;
                    }
                    first.get_or_insert((spot.pose, spot.at));
                    if let Some(done) = self.attempt(c, part, outline, spot.at, *pose, loose)? {
                        *c = done;
                        return Ok(());
                    }
                    tried.push(spot.at);
                    if tried.len() == 2 * ATTEMPTS {
                        break;
                    }
                }
            }
            if let Some((k, at)) = first {
                let (pose, outline) = &poses[k];
                c.put(part, outline, at, *pose, nets);
                return Ok(());
            }
        }
        Err(CommandError::Precondition(format!(
            "layout: no free place for {} beside the parts it connects to; split the sheet. Nothing was changed",
            self.parts[part].s.refdes
        )))
    }

    /// Places for a part, best first: short wires, no pin of the anchor walled in, compact.
    fn spots(
        &self,
        c: &Canvas,
        nets: &[Option<usize>],
        targets: &[Vec<Point>],
        poses: &[(Pose, Outline)],
        window: Nm,
        flows: f64,
    ) -> Vec<Spot> {
        let Some(lead) = targets.iter().position(|t| !t.is_empty()) else {
            return vec![];
        };
        let Some(frame) = Rect::from_points(&targets[lead]) else {
            return vec![];
        };
        let frame = frame.inflate(window * G);
        let mut out = vec![];
        let across = |r: Rotation| matches!(r, Rotation::R0 | Rotation::R180);
        let small = |q: &&Put| self.parts[q.part].nets.len() == 2;
        let lines: Vec<&Put> = c.placed.iter().filter(small).collect();
        // How far the pins of the anchor reach to the side the current runs to, mm.
        let beyond = |s: &Seg| flows * pos(s.b.minus(s.a)).0 > 0.0;
        let edge = c.corridors.iter().filter(|s| beyond(s));
        let edge = edge.map(|s| flows * pos(s.a).0).fold(0.0, f64::max);
        for (k, (pose, o)) in poses.iter().enumerate() {
            let reach: Vec<Point> = o.tips.iter().map(|(at, d)| step(*at, *d, 1)).collect();
            let hull = o.hull();
            let mut x = frame.min.x;
            while x <= frame.max.x {
                let mut y = frame.min.y;
                while y <= frame.max.y {
                    let at = Point::new(x, y).minus(reach[lead]);
                    y += G;
                    // An off-grid pin must not take its part off the grid.
                    let at = Point::new(at.x - at.x.rem_euclid(G), at.y - at.y.rem_euclid(G));
                    let mut cost = 0;
                    for (r, goals) in reach.iter().zip(targets) {
                        let q = r.plus(at);
                        let near = goals.iter().map(|g| {
                            let (dx, dy) = ((g.x - q.x).abs() / G, (g.y - q.y).abs() / G);
                            dx + dy + if dx > 0 && dy > 0 { 3 } else { 0 }
                        });
                        cost += near.min().unwrap_or(0);
                    }
                    let b = moved(hull, pos(at));
                    let walled = c
                        .corridors
                        .iter()
                        .filter(|s| !nets.contains(&Some(s.net)) && runs_through(&b, s))
                        .count();
                    let (cx, cy) = b.center();
                    // In a row or a column with a part that stands the same way.
                    let in_line = |q: &&Put| {
                        let same = across(q.pose.0) == across(pose.0);
                        same && (q.at.x == at.x || q.at.y == at.y)
                    };
                    // Or hanging on a line with another part at the same height.
                    let level = o.tips.iter().zip(nets).any(|((tip, out), n)| {
                        let mut tips = c.tips.iter().filter(|t| n.is_some() && t.net == *n);
                        // Parts in series belong below each other, not side by side.
                        let line = n.is_some_and(|n| self.nets[n].common);
                        line && out.0 == 0 && tips.any(|t| t.out == *out && t.at.y == tip.y + at.y)
                    });
                    // Beside a part it is in series with, instead of above or below it.
                    let folded = o
                        .tips
                        .iter()
                        .zip(nets)
                        .enumerate()
                        .any(|(k, ((_, out), n))| {
                            let signal = |n: usize| !self.nets[n].common && self.nets[n].pins == 2;
                            let signal = n.is_some_and(signal);
                            let same = |t: &Tip| t.net == *n && t.out == *out && t.mate.is_some();
                            let mate = nets.get(1 - k.min(1)).copied().flatten();
                            let series = |t: &Tip| same(t) && t.mate != mate;
                            nets.len() == 2 && signal && out.0 == 0 && c.tips.iter().any(series)
                        });
                    let ragged = !lines.is_empty() && !level && !lines.iter().any(in_line);
                    // Current runs from left to right.
                    let turned = o.tips.len() == 2 && o.tips[lead].1 .0 as f64 * cx > 0.0;
                    let back = flows * cx < edge || flows != 0.0 && turned;
                    let turn = match pose.0 {
                        Rotation::R0 => 0,
                        Rotation::R90 => 1,
                        Rotation::R180 => 2,
                        Rotation::R270 => 3,
                    };
                    let avoided = nets.len() == 2 && c.style.avoid[turn];
                    let when = |yes: bool, cost: Nm| if yes { cost } else { 0 };
                    let extra = when(folded, FOLDED)
                        + when(ragged, c.style.ragged)
                        + when(back, BACKWARDS)
                        + when(avoided, TURNED);
                    out.push(Spot {
                        cost: cost + c.style.walled * walled as Nm + extra,
                        far: ((cx.abs() + cy.abs()) * 10.0) as Nm,
                        pose: k,
                        at,
                    });
                }
                x += G;
            }
        }
        out.sort_unstable();
        out
    }

    /// The canvas with the part in place and its pins connected, or `None` when that needs a
    /// detour or a label that does not fit. `loose` allows a label where a signal has no way.
    fn attempt(
        &self,
        c: &Canvas,
        part: usize,
        outline: &Outline,
        at: Point,
        pose: Pose,
        loose: bool,
    ) -> Result<Option<Canvas>, CommandError> {
        let mut t = c.clone();
        let nets = &self.parts[part].nets;
        t.put(part, outline, at, pose, nets);
        for common in [false, true] {
            for ((tip, out), net) in outline.tips.iter().zip(nets) {
                let Some(n) = net.filter(|n| self.nets[*n].common == common) else {
                    continue;
                };
                let tip = tip.plus(at);
                if common && t.mute == Some(n) {
                    t.hold(tip, *out, HOLD, n);
                } else if common {
                    let near = !self.follows(part, n);
                    let limit = if near { SUPPLY_LIMIT } else { PATH_LIMIT };
                    if t.link(tip, *out, n, limit) {
                        continue;
                    }
                    let label = self.label_of(n)?;
                    if !t.stub(&Comp::pin(tip, *out), n, &label, 6, false) {
                        return Ok(None);
                    }
                } else if t.goals(n, Some(tip)).is_empty() {
                    t.hold(tip, *out, HOLD, n);
                } else if !t.link(tip, *out, n, WIRE_LIMIT) {
                    let label = self.label_of(n).ok().filter(|_| loose);
                    let comp = Comp::pin(tip, *out);
                    if !label.is_some_and(|l| t.stub(&comp, n, &l, STUB_LIMIT / 2, false)) {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(Some(t))
    }
}

/// The different labels among `labels`: power ports first, then by reach and name.
fn distinct(labels: Vec<NetLabel>) -> Vec<NetLabel> {
    let mut v: Vec<NetLabel> = labels
        .into_iter()
        .map(|l| NetLabel {
            id: String::new(),
            position: Point::new(0, 0),
            orientation: None,
            ..l
        })
        .collect();
    let looks = |l: &NetLabel| format!("{:?} {:?}", l.scope, l.power_style);
    v.sort_by_cached_key(|l| {
        (
            l.kind != LabelKind::Power,
            !l.connects_globally(),
            l.name.clone(),
            looks(l),
        )
    });
    // A port that spells out the style its name implies is the same port.
    v.dedup_by(|b, a| {
        let same = (&a.name, a.kind, a.scope) == (&b.name, b.kind, b.scope);
        same && draw::power_style(a) == draw::power_style(b)
    });
    v
}

// ---- the canvas of one block

type Pose = (Rotation, bool);

/// What a symbol draws, relative to its origin.
#[derive(Default)]
struct Outline {
    /// Body and texts.
    boxes: Vec<Bounds>,
    /// Pin lines without their tips.
    leads: Vec<Bounds>,
    /// Connection point and the direction away from the body of each pin.
    tips: Vec<(Point, Dir)>,
}

impl Outline {
    fn hull(&self) -> Bounds {
        let all = self.boxes.iter().chain(&self.leads).copied();
        all.reduce(Bounds::union)
            .unwrap_or(Bounds::new(0.0, 0.0, 0.0, 0.0))
    }
}

/// A place for a part; the order is the preference.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    cost: Nm,
    far: Nm,
    pose: usize,
    at: Point,
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    a: Point,
    b: Point,
    net: usize,
}

impl Seg {
    fn new(a: Point, b: Point, net: usize) -> Seg {
        Seg { a, b, net }
    }

    fn touches(&self, p: Point) -> bool {
        near(p, self.a, self.b)
    }

    fn joins(&self, o: &Seg) -> bool {
        wires_join(self.a, self.b, o.a, o.b)
    }

    /// The grid points on it; none when it is off the grid.
    fn nodes(&self) -> Vec<Point> {
        if !on_grid(self.a) || !on_grid(self.b) {
            return vec![];
        }
        let d = (
            (self.b.x - self.a.x).signum(),
            (self.b.y - self.a.y).signum(),
        );
        let n = ((self.b.x - self.a.x).abs() + (self.b.y - self.a.y).abs()) / G;
        (0..=n).map(|i| step(self.a, d, i)).collect()
    }
}

#[derive(Clone)]
struct Put {
    part: usize,
    at: Point,
    pose: Pose,
}

#[derive(Clone, Copy)]
struct Tip {
    at: Point,
    out: Dir,
    net: Option<usize>,
    /// The net at the other end of a two-pin part.
    mate: Option<usize>,
}

/// Room kept in front of a pin that is not connected yet.
#[derive(Clone, Copy)]
struct Hold {
    seg: Seg,
    out: Dir,
}

impl Hold {
    /// The point right in front of the pin. A wire of another net there would seal the pin in.
    fn exit(&self) -> Point {
        step(self.seg.a, self.out, 1)
    }
}

/// Pins and wires of one net that hang together.
#[derive(Default)]
struct Comp {
    tips: Vec<(Point, Dir)>,
    wires: Vec<Seg>,
}

impl Comp {
    fn pin(at: Point, out: Dir) -> Comp {
        Comp {
            tips: vec![(at, out)],
            wires: vec![],
        }
    }

    fn holds(&self, p: Point) -> bool {
        self.tips.iter().any(|(t, _)| *t == p) || self.wires.iter().any(|w| w.touches(p))
    }
}

/// A stub that can be drawn: a wire of at most two legs with a label at its end.
struct Stub {
    legs: Vec<Seg>,
    label: NetLabel,
    ink: Vec<Bounds>,
    keep: Vec<Bounds>,
}

/// What counts how much while a block is drawn.
#[derive(Clone, Copy)]
struct Style {
    /// Cost of a part out of line with the others.
    ragged: Nm,
    /// Cost of a part in front of a foreign pin of the anchor.
    walled: Nm,
    /// Cost of a wire crossing another one.
    cross: u32,
    /// Of parts that are equally well connected the last one goes first.
    last: bool,
    /// Turns of a two-pin part to take only where they are clearly better, so that a part is also
    /// tried the other way round.
    avoid: [bool; 4],
}

impl Style {
    const fn new(ragged: Nm, walled: Nm, cross: u32, last: bool) -> Style {
        Style {
            ragged,
            walled,
            cross,
            last,
            avoid: [false; 4],
        }
    }

    const fn avoiding(self, avoid: [bool; 4]) -> Style {
        Style { avoid, ..self }
    }
}

impl Default for Style {
    fn default() -> Style {
        STYLES[0]
    }
}

#[derive(Clone, Default)]
struct Canvas {
    placed: Vec<Put>,
    boxes: Vec<Bounds>,
    leads: Vec<Bounds>,
    tips: Vec<Tip>,
    wires: Vec<Seg>,
    labels: Vec<(NetLabel, usize)>,
    /// Areas of the ports and labels that no other net may touch.
    keeps: Vec<(Bounds, usize)>,
    holds: Vec<Hold>,
    /// Straight out of the anchor's pins: not blocked, but better left free by parts.
    corridors: Vec<Seg>,
    /// Nets with a label that found no free place.
    crowded: Vec<usize>,
    /// A net whose port has no place clear of other nets.
    blocked: Option<usize>,
    /// Free space between a new symbol and anything else, mm.
    gap: f64,
    style: Style,
    /// A supply whose port is still to come: its pins are left open.
    mute: Option<usize>,
}

impl Canvas {
    /// How many neighbours that hang on one wire do so at different heights.
    fn ragged(&self) -> usize {
        let upright = |t: &&Tip| t.mate.is_some() && t.out.0 == 0;
        let hanging: Vec<&Tip> = self.tips.iter().filter(upright).collect();
        let nets: BTreeSet<usize> = hanging.iter().filter_map(|t| t.net).collect();
        let mut n = 0;
        for net in nets {
            for comp in self.components(net) {
                let on = |t: &&&Tip| t.net == Some(net) && comp.holds(t.at);
                let mut row: Vec<(Nm, Nm, Dir)> = hanging
                    .iter()
                    .filter(on)
                    .map(|t| (t.at.x, t.at.y, t.out))
                    .collect();
                row.sort_unstable();
                let off = |w: &&[(Nm, Nm, Dir)]| {
                    let (dx, dy) = (w[1].0 - w[0].0, (w[1].1 - w[0].1).abs());
                    w[0].2 == w[1].2 && dx > 0 && dx <= ROW_WIDE * G && dy > 0 && dy <= ROW_OFF * G
                };
                n += row.windows(2).filter(off).count();
            }
        }
        n
    }

    /// How untidy the drawing looks: crossings, corners, names instead of wires, length and size.
    fn mess(&self) -> Nm {
        let mut crossings = 0;
        for (i, a) in self.wires.iter().enumerate() {
            let over = |b: &&Seg| b.net != a.net && segments_intersect(a.a, a.b, b.a, b.b);
            crossings += self.wires[i + 1..].iter().filter(over).count();
        }
        let long = |s: &Seg| ((s.a.x - s.b.x).abs() + (s.a.y - s.b.y).abs()) / G;
        let long: Nm = self.wires.iter().map(long).sum();
        let b = self.extent();
        let size = ((b.x1 - b.x0 + b.y1 - b.y0) / G_MM) as Nm;
        let count = |n: usize, each: Nm| n as Nm * each;
        let names = count(self.labels.len(), 12);
        count(self.ragged(), 40)
            + count(crossings, 24)
            + count(self.wires.len(), 3)
            + names
            + long
            + size
    }

    fn extent(&self) -> Bounds {
        let wires = self.wires.iter().map(|w| Bounds::of(&[pos(w.a), pos(w.b)]));
        let tips = self.tips.iter().map(|t| Bounds::of(&[pos(t.at)]));
        let ink = self.boxes.iter().chain(&self.leads).copied();
        ink.chain(wires)
            .chain(tips)
            .reduce(Bounds::union)
            .unwrap_or(Bounds::new(0.0, 0.0, 0.0, 0.0))
    }

    /// Whether nothing at all is drawn or held free in a box.
    fn is_empty(&self, b: &Bounds) -> bool {
        let inked = self.boxes.iter().chain(&self.leads).any(|x| x.overlaps(b));
        let kept = self.keeps.iter().any(|(k, _)| k.overlaps(b));
        let wired = self.wires.iter().any(|w| runs_through(b, w));
        let held = self.holds.iter().any(|h| runs_through(b, &h.seg));
        let dot = |t: &Tip| Bounds::of(&[pos(t.at)]).inflate(0.01);
        !(inked || kept || wired || held || self.tips.iter().any(|t| dot(t).overlaps(b)))
    }

    /// Draw another canvas at `at` on this one.
    fn add(&mut self, o: Canvas, at: Point) {
        let d = pos(at);
        let on = |p: Point| p.plus(at);
        self.placed
            .extend(o.placed.into_iter().map(|q| Put { at: on(q.at), ..q }));
        self.boxes.extend(o.boxes.into_iter().map(|b| moved(b, d)));
        self.leads.extend(o.leads.into_iter().map(|b| moved(b, d)));
        self.tips
            .extend(o.tips.into_iter().map(|t| Tip { at: on(t.at), ..t }));
        let wires = o.wires.into_iter();
        self.wires
            .extend(wires.map(|w| Seg::new(on(w.a), on(w.b), w.net)));
        let labels = o.labels.into_iter();
        self.labels.extend(labels.map(|(l, n)| {
            let position = on(l.position);
            (NetLabel { position, ..l }, n)
        }));
        self.keeps
            .extend(o.keeps.into_iter().map(|(b, n)| (moved(b, d), n)));
    }

    fn put(&mut self, part: usize, o: &Outline, at: Point, pose: Pose, nets: &[Option<usize>]) {
        let d = pos(at);
        self.placed.push(Put { part, at, pose });
        self.boxes.extend(o.boxes.iter().map(|b| moved(*b, d)));
        self.leads.extend(o.leads.iter().map(|b| moved(*b, d)));
        for (k, ((tip, out), net)) in o.tips.iter().zip(nets).enumerate() {
            let mate = if nets.len() == 2 { nets[1 - k] } else { None };
            self.tips.push(Tip {
                at: tip.plus(at),
                out: *out,
                net: *net,
                mate,
            });
        }
    }

    fn hold(&mut self, at: Point, out: Dir, steps: Nm, net: usize) {
        let seg = Seg::new(at, step(at, out, steps), net);
        self.holds.push(Hold { seg, out });
    }

    /// Whether a symbol can stand at `at`.
    fn fits(&self, o: &Outline, at: Point, nets: &[Option<usize>]) -> bool {
        let d = pos(at);
        for b in o.boxes.iter().chain(&o.leads) {
            let wide = moved(*b, d).inflate(self.gap);
            let mut ink = self.boxes.iter().chain(&self.leads);
            if ink.any(|x| x.overlaps(&wide)) || self.wires.iter().any(|w| runs_through(&wide, w)) {
                return false;
            }
            let mut held = self.holds.iter().map(|h| &h.seg);
            if held.any(|s| !nets.contains(&Some(s.net)) && runs_through(&wide, s)) {
                return false;
            }
        }
        o.tips.iter().all(|(tip, _)| {
            let q = tip.plus(at);
            let apart = |t: &Tip| (t.at.x - q.x).abs() + (t.at.y - q.y).abs() >= 2 * G;
            let held = |h: &Hold| !nets.contains(&Some(h.seg.net)) && h.seg.touches(q);
            self.tips.iter().all(apart)
                && !self.wires.iter().any(|w| w.touches(q))
                && !self.holds.iter().any(held)
        })
    }

    fn tips_of(&self, net: usize) -> Vec<(Point, Dir)> {
        let own = self.tips.iter().filter(|t| t.net == Some(net));
        own.map(|t| (t.at, t.out)).collect()
    }

    fn is_wired(&self, at: Point, net: usize) -> bool {
        self.wires.iter().any(|w| w.net == net && w.touches(at))
    }

    /// Where a wire of `net` may end: the net's wires, and the grid point in front of its pins
    /// that have no wire (with the pin). Pins at `from` do not count.
    fn goals(&self, net: usize, from: Option<Point>) -> BTreeMap<Point, Option<Point>> {
        let mut m = BTreeMap::new();
        for w in self.wires.iter().filter(|w| w.net == net) {
            m.extend(w.nodes().into_iter().map(|q| (q, None)));
        }
        for (at, _) in self.tips_of(net) {
            m.remove(&at);
        }
        for (at, out) in self.tips_of(net) {
            if Some(at) != from && on_grid(at) && !self.is_wired(at, net) {
                m.entry(step(at, out, 1)).or_insert(Some(at));
            }
        }
        m
    }

    /// The places to wire to around one pin: the wires it is on, else the point in front of it.
    fn around(&self, net: usize, (at, out): (Point, Dir)) -> Vec<Point> {
        let comps = self.components(net);
        let wires = comps.iter().find(|c| c.holds(at)).map(|c| &c.wires);
        let mut v: Vec<Point> = wires.into_iter().flatten().flat_map(Seg::nodes).collect();
        v.retain(|q| *q != at);
        if v.is_empty() {
            v.push(step(at, out, 1));
        }
        v
    }

    fn components(&self, net: usize) -> Vec<Comp> {
        let own = self.wires.iter().filter(|w| w.net == net);
        let mut wires: Vec<Seg> = own.copied().collect();
        let mut tips = self.tips_of(net);
        let mut out = vec![];
        while !tips.is_empty() || !wires.is_empty() {
            let mut c = Comp::default();
            if tips.is_empty() {
                c.wires.push(wires.remove(0));
            } else {
                c.tips.push(tips.remove(0));
            }
            loop {
                let left = tips.len() + wires.len();
                let joined = |w: &Seg| {
                    c.wires.iter().any(|x| x.joins(w)) || c.tips.iter().any(|(t, _)| w.touches(*t))
                };
                let (hit, rest): (Vec<Seg>, Vec<Seg>) = wires.into_iter().partition(joined);
                wires = rest;
                c.wires.extend(hit);
                let (hit, rest): (Vec<_>, Vec<_>) = tips.into_iter().partition(|t| c.holds(t.0));
                tips = rest;
                c.tips.extend(hit);
                if tips.len() + wires.len() == left {
                    break;
                }
            }
            out.push(c);
        }
        out
    }

    fn is_named(&self, c: &Comp, net: usize) -> bool {
        let mut own = self.labels.iter().filter(|(_, n)| *n == net);
        own.any(|(l, _)| c.holds(l.position))
    }

    // ---- wires

    /// Whether a wire would run over a symbol or a text, or touch a port or label of another net.
    fn over_ink(&self, s: &Seg) -> bool {
        let line = Bounds::of(&[pos(s.a), pos(s.b)]).inflate(0.15);
        let mut keeps = self.keeps.iter().filter(|(_, n)| *n != s.net);
        if keeps.any(|(b, _)| runs_through(b, s)) {
            return true;
        }
        self.boxes
            .iter()
            .any(|b| runs_through(&b.inflate(-0.05), s))
            || self.leads.iter().any(|b| line.overlaps(b))
    }

    /// Wire the pin at `at` to the rest of its net. False when it has no way within `limit`.
    fn link(&mut self, at: Point, out: Dir, net: usize, limit: u32) -> bool {
        if self.is_wired(at, net) {
            return true;
        }
        let Some(path) = self.route(at, out, net, limit) else {
            return false;
        };
        for w in path.windows(2) {
            self.wires.push(Seg::new(w[0], w[1], net));
        }
        let ends = [path.first().copied(), path.last().copied()];
        self.holds.retain(|h| !ends.contains(&Some(h.seg.a)));
        true
    }

    /// Cheapest wire on the grid from a pin to its net. It keeps clear of symbols and texts,
    /// never touches another net, and crosses other wires only at right angles.
    fn route(&self, from: Point, out: Dir, net: usize, limit: u32) -> Option<Vec<Point>> {
        let mut goals = self.goals(net, Some(from));
        // A power port takes wires from the side only, so none runs through its drawing.
        let mut ports = BTreeSet::new();
        for (l, _) in &self.labels {
            if l.kind == LabelKind::Power {
                ports.insert(l.position);
            }
        }
        let start = step(from, out, 1);
        goals.remove(&from);
        if goals.is_empty() || !on_grid(from) {
            return None;
        }
        let first = Seg::new(from, start, net);
        let foreign = |s: &Seg| s.net != net;
        let mut others = self.wires.iter().filter(|w| foreign(w));
        let pins = self.tips.iter().filter(|t| t.net != Some(net));
        if self.over_ink(&first)
            || others.any(|w| w.joins(&first))
            || pins.clone().any(|t| first.touches(t.at))
        {
            return None;
        }

        let grid = Grid::around(start, goals.keys());
        let mut walls: Vec<Bounds> = self.boxes.iter().map(|b| b.inflate(-0.05)).collect();
        walls.extend(self.leads.iter().map(|b| b.inflate(0.15)));
        let keeps = self.keeps.iter().filter(|(_, n)| *n != net);
        walls.extend(keeps.map(|(b, _)| *b));
        let mut points: Vec<Point> = self.tips.iter().map(|t| t.at).collect();
        for w in self.wires.iter().filter(|w| foreign(w)) {
            points.extend([w.a, w.b]);
        }
        // A label in the middle of a wire would name whatever crosses there.
        let names = self.labels.iter().filter(|(_, n)| *n != net);
        points.extend(names.map(|(l, _)| l.position));
        let held = self.holds.iter().filter(|h| foreign(&h.seg));
        points.extend(held.map(Hold::exit));
        walls.extend(points.iter().map(|q| Bounds::of(&[pos(*q)]).inflate(0.3)));
        let mut map = Map::new(&grid);
        map.cross = self.style.cross;
        for b in &walls {
            map.wall(&grid, b);
        }
        for w in self.wires.iter().filter(|w| foreign(w)) {
            map.wire(&grid, w);
        }
        for h in self.holds.iter().filter(|h| foreign(&h.seg)) {
            map.wire(&grid, &h.seg);
        }
        let end = |q: Point, horizontal: bool| -> bool {
            goals.contains_key(&q) && (horizontal || !ports.contains(&q))
        };
        let way = map.search(&grid, start, out, limit, &end)?;
        let mut path = vec![from];
        path.extend(&way);
        if let Some(Some(pin)) = way.last().and_then(|q| goals.get(q)) {
            path.push(*pin);
        }
        Some(corners(&path))
    }

    // ---- labels and ports

    /// Name a piece of a net: on a stub if at all possible, else on the wire or pin itself, where
    /// the drawing of a port is clear of every other net.
    fn name(&mut self, c: &Comp, net: usize, label: &NetLabel) {
        if self.stub(c, net, label, STUB_LIMIT, false) || self.stub(c, net, label, STUB_LIMIT, true)
        {
            return;
        }
        let at = |position: Point| NetLabel {
            position,
            ..label.clone()
        };
        let ends = c.wires.iter().flat_map(|w| [w.a, w.b]);
        let mut nodes: Vec<Point> = c.wires.iter().flat_map(Seg::nodes).chain(ends).collect();
        // Where another net crosses, a label would join the two.
        nodes.retain(|q| !self.wires.iter().any(|w| w.net != net && w.touches(*q)));
        let tips = c.tips.iter().map(|(t, _)| *t);
        let places: Vec<Point> = tips.chain(nodes).collect();
        let clear = |q: &&Point| self.keep_clear(&keep_out(&at(**q)), net, **q);
        let open = |q: &&Point| {
            let ink = draw::draw_label(&at(**q));
            let mut ink = ink.iter().map(|d| d.shape.bounds());
            clear(q) && !ink.any(|b| self.boxes.iter().any(|o| o.overlaps(&b)))
        };
        let good = places
            .iter()
            .find(open)
            .or_else(|| places.iter().find(clear));
        let good = good.copied();
        let port = label.kind == LabelKind::Power || label.scope == NetScope::OffPage;
        if good.is_none() && label.kind == LabelKind::Power {
            // The same net by a plain name, where its port has no room.
            let plain = NetLabel {
                kind: LabelKind::Net,
                scope: NetScope::Global,
                power_style: None,
                ..label.clone()
            };
            if self.stub(c, net, &plain, STUB_LIMIT, false)
                || self.stub(c, net, &plain, STUB_LIMIT, true)
            {
                return;
            }
        }
        if good.is_none() && port {
            self.blocked = Some(net);
        }
        if let Some(position) = good.or(places.first().copied()) {
            let l = at(position);
            let ink = draw::draw_label(&l);
            self.boxes.extend(ink.iter().map(|d| d.shape.bounds()));
            self.keeps
                .extend(keep_out(&l).into_iter().map(|b| (b, net)));
            self.labels.push((l, net));
            self.crowded.push(net);
        }
    }

    /// Whether no pin, wire, port or label of another net is in the areas of a label at `at`.
    fn keep_clear(&self, areas: &[Bounds], net: usize, at: Point) -> bool {
        areas.iter().all(|b| self.area_clear(b, net, at))
    }

    fn area_clear(&self, b: &Bounds, net: usize, at: Point) -> bool {
        let dot = |q: Point| Bounds::of(&[pos(q)]).inflate(0.01);
        let over = |q: Point| dot(q).overlaps(b);
        let mut wires = self.wires.iter().filter(|w| w.net != net);
        let mut tips = self.tips.iter().filter(|t| t.net != Some(net));
        let mut held = self.holds.iter().filter(|h| h.seg.net != net);
        let mut keeps = self.keeps.iter().filter(|(_, n)| *n != net);
        // Not the pin the port itself sits on.
        let mut leads = self
            .leads
            .iter()
            .filter(|l| !l.inflate(0.25).overlaps(&dot(at)));
        !(wires.any(|w| runs_through(b, w))
            || tips.any(|t| over(t.at))
            || held.any(|h| over(h.exit()))
            || keeps.any(|(k, _)| k.overlaps(b))
            || leads.any(|l| l.overlaps(b)))
    }

    /// Draw the shortest free stub with `label` at its end. False when there is none.
    fn stub(&mut self, c: &Comp, net: usize, label: &NetLabel, limit: Nm, crossing: bool) -> bool {
        let Some(s) = self.find_stub(c, net, label, limit, crossing) else {
            return false;
        };
        self.wires.extend(s.legs);
        self.boxes.extend(s.ink);
        self.keeps.extend(s.keep.into_iter().map(|b| (b, net)));
        self.labels.push((s.label, net));
        self.holds
            .retain(|h| !c.tips.iter().any(|(t, _)| *t == h.seg.a));
        true
    }

    fn find_stub(
        &self,
        c: &Comp,
        net: usize,
        label: &NetLabel,
        limit: Nm,
        crossing: bool,
    ) -> Option<Stub> {
        use LabelOrientation::{Left, Right};
        let port = label.kind == LabelKind::Power;
        let up = draw::points_up(label);
        // (cost, order, start, direction, length, sideways)
        let mut tries: Vec<(Nm, usize, Point, Dir, Nm, Nm)> = vec![];
        if c.wires.is_empty() {
            let (at, out) = *c.tips.first()?;
            for l in 1..=limit {
                for turn in -SIDEWAYS..=SIDEWAYS {
                    // Straight out, a port or a name needs a little wire.
                    if l == 1 && turn == 0 && !(port && out.0 == 0) || l == 1 && !port {
                        continue;
                    }
                    let mut cost = l + turn.abs() + if turn == 0 { 0 } else { 3 };
                    // A bend goes the way the port points.
                    if port && turn != 0 && (turn > 0) != up {
                        cost += 2;
                    }
                    if cost <= limit {
                        tries.push((cost, 0, at, out, l, turn));
                    }
                }
            }
        } else {
            let mut nodes: Vec<Point> = c.wires.iter().flat_map(Seg::nodes).collect();
            nodes.sort_unstable();
            nodes.dedup();
            nodes.retain(|q| !self.tips.iter().any(|t| t.at == *q));
            nodes.retain(|q| !self.labels.iter().any(|(l, _)| l.position == *q));
            for q in nodes {
                tries.push((1, 0, q, DIRS[0], 0, 0));
                for (k, d) in DIRS.into_iter().enumerate() {
                    for l in 1..=limit {
                        tries.push((l, k, q, d, l, 0));
                    }
                    for l in 1..=SIDEWAYS {
                        for turn in (-SIDEWAYS..=SIDEWAYS).filter(|m| *m != 0) {
                            tries.push((l + turn.abs() + 3, k, q, d, l, turn));
                        }
                    }
                }
            }
        }
        tries.sort_unstable();
        tries.into_iter().find_map(|(_, _, at, d, l, m)| {
            let corner = step(at, d, l);
            let side = if d.0 == 0 { (1, 0) } else { (0, 1) };
            let end = step(corner, side, m);
            let mut legs = vec![Seg::new(at, corner, net), Seg::new(corner, end, net)];
            legs.retain(|s| s.a != s.b);
            if !legs.iter().all(|s| self.leg_clear(s, crossing)) {
                return None;
            }
            // A name grows away from its stub (ADR-0084); over a stub to the left only where
            // that has no room.
            let from = if m == 0 { at } else { corner };
            let ways: &[Option<LabelOrientation>] = if port {
                &[None]
            } else if end.x < from.x {
                &[Some(Left), Some(Right)]
            } else {
                &[Some(Right)]
            };
            ways.iter().find_map(|orientation| {
                let label = NetLabel {
                    position: end,
                    orientation: *orientation,
                    ..label.clone()
                };
                let ink = self.label_clear(&label, net, &legs, crossing)?;
                let (legs, keep) = (legs.clone(), keep_out(&label));
                Some(Stub {
                    legs,
                    label,
                    ink,
                    keep,
                })
            })
        })
    }

    /// Whether a stub's leg touches nothing but its own start. Crossing another net's wire at a
    /// right angle is allowed when `crossing`.
    fn leg_clear(&self, s: &Seg, crossing: bool) -> bool {
        if self.over_ink(s) || self.tips.iter().any(|t| t.at != s.a && s.touches(t.at)) {
            return false;
        }
        let mut names = self.labels.iter().filter(|(_, n)| *n != s.net);
        if names.any(|(l, _)| s.touches(l.position)) {
            return false;
        }
        for w in &self.wires {
            let bad = if w.net == s.net {
                w.touches(s.b)
                    || [w.a, w.b].iter().any(|e| *e != s.a && s.touches(*e))
                    || (!w.touches(s.a) && segments_intersect(s.a, s.b, w.a, w.b))
            } else {
                w.joins(s) || (!crossing && segments_intersect(s.a, s.b, w.a, w.b))
            };
            if bad {
                return false;
            }
        }
        let mut held = self.holds.iter().filter(|h| h.seg.net != s.net);
        if held.clone().any(|h| s.touches(h.exit())) {
            return false;
        }
        crossing || !held.any(|h| segments_intersect(s.a, s.b, h.seg.a, h.seg.b))
    }

    /// The ink of a label when it is clear of everything drawn, its own stub included.
    fn label_clear(
        &self,
        l: &NetLabel,
        net: usize,
        legs: &[Seg],
        crossing: bool,
    ) -> Option<Vec<Bounds>> {
        let foreign = |s: &Seg| s.net != net;
        let mut others = self.wires.iter().filter(|w| foreign(w));
        if others.any(|w| w.touches(l.position)) {
            return None;
        }
        if !self.keep_clear(&keep_out(l), net, l.position) {
            return None;
        }
        let drawn = draw::draw_label(l);
        let of = |role: Role| {
            let shapes = drawn.iter().filter(|d| d.role == role);
            shapes.map(|d| d.shape.bounds()).reduce(Bounds::union)
        };
        let roles = [Role::LabelText, Role::PortShape, Role::PowerPort];
        let ink: Vec<Bounds> = roles.into_iter().filter_map(of).collect();
        for b in &ink {
            let wide = Bounds::new(b.x0 - 0.5, b.y0 - 0.15, b.x1 + 0.5, b.y1 + 0.15);
            let thin = b.inflate(-0.1);
            let mut solid = self.boxes.iter().chain(&self.leads);
            let mut lines = self.wires.iter().chain(legs);
            let mut held = self.holds.iter().filter(|h| foreign(&h.seg));
            let on_pin = |t: &Tip| Bounds::of(&[pos(t.at)]).inflate(0.1).overlaps(b);
            if solid.any(|o| o.overlaps(&wide))
                || lines.any(|s| runs_through(&thin, s))
                || self.tips.iter().any(on_pin)
                || (!crossing && held.any(|h| runs_through(&thin, &h.seg)))
            {
                return None;
            }
        }
        Some(ink)
    }
}

/// The areas of a label that no other net may touch: the symbol of a port with some room, and the
/// box around all it draws, so that no wire passes between the symbol and its name.
fn keep_out(l: &NetLabel) -> Vec<Bounds> {
    let drawn = draw::draw_label(l);
    let symbol = drawn
        .iter()
        .filter(|d| matches!(d.role, Role::PowerPort | Role::PortShape));
    let symbol = symbol.map(|d| d.shape.bounds()).reduce(Bounds::union);
    let all = drawn.iter().map(|d| d.shape.bounds());
    let all = all.reduce(Bounds::union);
    symbol
        .map(|b| b.inflate(CLEAR))
        .into_iter()
        .chain(all)
        .collect()
}

// ---- the router

/// The part of the canvas a wire may use, in grid steps.
struct Grid {
    x0: Nm,
    y0: Nm,
    w: usize,
    h: usize,
}

impl Grid {
    fn around<'p>(start: Point, goals: impl Iterator<Item = &'p Point>) -> Grid {
        const MARGIN: Nm = 14;
        let (mut lo, mut hi) = (start, start);
        for q in goals {
            lo = Point::new(lo.x.min(q.x), lo.y.min(q.y));
            hi = Point::new(hi.x.max(q.x), hi.y.max(q.y));
        }
        Grid {
            x0: lo.x / G - MARGIN,
            y0: lo.y / G - MARGIN,
            w: ((hi.x - lo.x) / G + 2 * MARGIN + 1) as usize,
            h: ((hi.y - lo.y) / G + 2 * MARGIN + 1) as usize,
        }
    }

    fn point(&self, i: usize) -> Point {
        let (x, y) = ((i % self.w) as Nm, (i / self.w) as Nm);
        Point::new((x + self.x0) * G, (y + self.y0) * G)
    }

    fn index(&self, p: Point) -> Option<usize> {
        let x = usize::try_from(p.x / G - self.x0).ok()?;
        let y = usize::try_from(p.y / G - self.y0).ok()?;
        (x < self.w && y < self.h).then_some(y * self.w + x)
    }

    /// Range of columns or rows that a box from `lo` to `hi` mm can touch.
    fn span(lo: f64, hi: f64, origin: Nm, n: usize) -> std::ops::Range<usize> {
        let clamp = |v: f64| (v as Nm - origin).clamp(0, n as Nm) as usize;
        clamp((lo / G_MM).floor() - 1.0)..clamp((hi / G_MM).ceil() + 2.0)
    }
}

/// A wire of another net passes a grid point horizontally, or vertically.
const PASSES_H: u8 = 1;
const PASSES_V: u8 = 2;

/// What is in the way of one wire.
struct Map {
    /// Blocked steps to the right of, and up from, each grid point.
    right: Vec<bool>,
    up: Vec<bool>,
    passes: Vec<u8>,
    /// Cost of crossing a wire.
    cross: u32,
}

impl Map {
    fn new(g: &Grid) -> Map {
        let n = g.w * g.h;
        Map {
            right: vec![false; n],
            up: vec![false; n],
            passes: vec![0; n],
            cross: CROSS,
        }
    }

    fn wall(&mut self, g: &Grid, b: &Bounds) {
        for y in Grid::span(b.y0, b.y1, g.y0, g.h) {
            for x in Grid::span(b.x0, b.x1, g.x0, g.w) {
                let i = y * g.w + x;
                let at = g.point(i);
                self.right[i] |= runs_through(b, &Seg::new(at, step(at, (1, 0), 1), 0));
                self.up[i] |= runs_through(b, &Seg::new(at, step(at, UP, 1), 0));
            }
        }
    }

    fn wire(&mut self, g: &Grid, s: &Seg) {
        let horizontal = s.a.y == s.b.y;
        let nodes = s.nodes();
        for q in &nodes {
            if let Some(i) = g.index(*q) {
                self.passes[i] |= if horizontal { PASSES_H } else { PASSES_V };
            }
        }
        for w in nodes.windows(2) {
            if let Some(i) = g.index(w[0].min(w[1])) {
                if horizontal {
                    self.right[i] = true;
                } else {
                    self.up[i] = true;
                }
            }
        }
    }

    /// Dijkstra over (grid point, direction). `end` tells whether a wire arriving horizontally or
    /// not may stop at a point. Returns the grid points from `start` to the end.
    fn search(
        &self,
        g: &Grid,
        start: Point,
        out: Dir,
        limit: u32,
        end: &dyn Fn(Point, bool) -> bool,
    ) -> Option<Vec<Point>> {
        let heading = DIRS.iter().position(|d| *d == out)?;
        let n = g.w * g.h;
        let mut best = vec![u32::MAX; 4 * n];
        let mut prev = vec![usize::MAX; 4 * n];
        let mut queue = BinaryHeap::new();
        let first = 4 * g.index(start)? + heading;
        best[first] = 0;
        queue.push(Reverse((0_u32, first)));
        while let Some(Reverse((cost, state))) = queue.pop() {
            if cost > best[state] {
                continue;
            }
            if cost > limit {
                return None;
            }
            let (i, d) = (state / 4, state % 4);
            let free = self.passes[i] == 0;
            if free && end(g.point(i), d % 2 == 0) {
                let mut way = vec![g.point(i)];
                let mut s = state;
                while prev[s] != usize::MAX {
                    s = prev[s];
                    way.push(g.point(s / 4));
                }
                way.reverse();
                return Some(way);
            }
            let (x, y) = (i % g.w, i / g.w);
            for to in 0..4 {
                if to == (d + 2) % 4 || (to != d && !free) {
                    continue;
                }
                let next = match to {
                    0 if x + 1 < g.w && !self.right[i] => i + 1,
                    1 if y + 1 < g.h && !self.up[i] => i + g.w,
                    2 if x > 0 && !self.right[i - 1] => i - 1,
                    3 if y > 0 && !self.up[i - g.w] => i - g.w,
                    _ => continue,
                };
                let along = if to % 2 == 0 { PASSES_H } else { PASSES_V };
                if self.passes[next] & along != 0 {
                    continue;
                }
                let mut c = cost + STEP;
                if to != d {
                    c += BEND;
                }
                if self.passes[next] != 0 {
                    c += self.cross;
                }
                let s = 4 * next + to;
                if c < best[s] {
                    best[s] = c;
                    prev[s] = state;
                    queue.push(Reverse((c, s)));
                }
            }
        }
        None
    }
}

/// The path without repeated points and points in the middle of a straight run.
fn corners(path: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = vec![];
    for &q in path {
        if out.last() == Some(&q) {
            continue;
        }
        if let [.., u, v] = out[..] {
            if (u.x == v.x && v.x == q.x) || (u.y == v.y && v.y == q.y) {
                out.pop();
            }
        }
        out.push(q);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(x: Nm, y: Nm) -> Point {
        Point::new(x * G, y * G)
    }

    fn pin(at: Point, out: Dir, net: usize) -> Tip {
        Tip {
            at,
            out,
            net: Some(net),
            mate: None,
        }
    }

    #[test]
    fn corners_keep_only_the_bends() {
        let path = [g(0, 0), g(1, 0), g(1, 0), g(3, 0), g(3, 2)];
        assert_eq!(corners(&path), [g(0, 0), g(3, 0), g(3, 2)]);
    }

    #[test]
    fn a_wire_goes_around_a_box_and_never_over_a_foreign_pin() {
        let mut c = Canvas {
            tips: vec![
                pin(g(0, 0), (1, 0), 0),
                pin(g(20, 0), (-1, 0), 0),
                pin(g(5, 0), (0, 1), 1),
            ],
            boxes: vec![Bounds::new(10.0, -5.0, 15.0, 5.0)],
            ..Canvas::default()
        };
        assert!(c.link(g(0, 0), (1, 0), 0, WIRE_LIMIT));
        assert!(c.wires.len() > 1, "a straight wire would hit both");
        for w in &c.wires {
            assert!(w.a.x == w.b.x || w.a.y == w.b.y);
            assert!(!w.touches(g(5, 0)));
            assert!(!runs_through(&c.boxes[0], w));
        }
        assert_eq!(c.components(0).len(), 1);
    }

    #[test]
    fn wires_of_two_nets_cross_at_right_angles_without_joining() {
        let mut c = Canvas {
            tips: vec![pin(g(0, 0), (1, 0), 0), pin(g(20, 0), (-1, 0), 0)],
            wires: vec![Seg::new(g(10, -40), g(10, 40), 1)],
            ..Canvas::default()
        };
        assert!(c.link(g(0, 0), (1, 0), 0, WIRE_LIMIT));
        let new = c.wires[1];
        assert!(!new.joins(&c.wires[0]));
        assert_eq!((new.a, new.b), (g(0, 0), g(20, 0)));
    }

    #[test]
    fn a_wire_never_seals_in_a_pin_that_is_not_wired_yet() {
        let mut c = Canvas {
            tips: vec![
                pin(g(0, -10), (0, 1), 0),
                pin(g(0, 10), (0, -1), 0),
                pin(g(1, 0), (-1, 0), 1),
            ],
            ..Canvas::default()
        };
        c.hold(g(1, 0), (-1, 0), HOLD, 1);
        assert!(c.link(g(0, -10), (0, 1), 0, WIRE_LIMIT));
        assert!(!c.wires.iter().any(|w| w.touches(g(0, 0))), "sealed in");
    }

    #[test]
    fn no_other_net_touches_the_drawing_of_a_port() {
        // A supply port at (10, 0): its bar lies on the grid line above, from (9, 1) to (11, 1).
        let label = NetLabel {
            id: String::new(),
            sheet_id: String::new(),
            name: "+3V3".into(),
            position: g(10, 0),
            kind: LabelKind::Power,
            scope: NetScope::Global,
            power_style: Some(PowerStyle::Rail),
            orientation: None,
        };
        let keep = keep_out(&label);
        assert_eq!(keep.len(), 2);
        let mut c = Canvas {
            tips: vec![pin(g(0, 1), (1, 0), 0), pin(g(20, 1), (-1, 0), 0)],
            ..Canvas::default()
        };
        // The wire first: the port has no place there.
        let wired = Canvas {
            wires: vec![Seg::new(g(0, 1), g(20, 1), 0)],
            ..c.clone()
        };
        assert!(!wired.keep_clear(&keep, 1, g(10, 0)));
        assert!(
            wired.keep_clear(&keep, 0, g(10, 0)),
            "its own net may touch it"
        );
        assert!(wired.label_clear(&label, 1, &[], true).is_none());
        // The port first: the wire goes around it.
        c.keeps.extend(keep.iter().map(|b| (*b, 1)));
        assert!(c.link(g(0, 1), (1, 0), 0, WIRE_LIMIT));
        assert!(c.wires.len() > 1);
        for w in &c.wires {
            assert!(!keep.iter().any(|b| runs_through(b, w)), "{w:?}");
        }
        // Between the symbol of a ground port and its name there is one free grid line.
        let ground = NetLabel {
            name: "GND".into(),
            power_style: Some(PowerStyle::Ground),
            ..label
        };
        let between = Seg::new(g(0, -2), g(20, -2), 0);
        let mut areas = keep_out(&ground).into_iter();
        assert!(areas.any(|b| runs_through(&b, &between)));
    }

    #[test]
    fn the_blocks_of_a_unit_stand_side_by_side() {
        let block = |rank: u8| (rank, Bounds::new(-10.0, -10.0, 10.0, 10.0));
        let sizes = [block(0), block(2), block(4)];
        let (at, whole) = stand_together(&[vec![0, 2], vec![1]], &sizes);
        let apart = to_mm(at[2].x - at[0].x);
        assert!(
            (20.0 + UNIT_GAP..20.0 + UNIT_GAP + G_MM).contains(&apart),
            "{at:?}"
        );
        assert_eq!((whole[0].0, whole[1].0), (0, 2));
        assert!(whole[0].1.x1 > 20.0 + UNIT_GAP, "{whole:?}");
    }

    #[test]
    fn blocks_that_do_not_fit_are_reported_and_the_rest_keep_their_order() {
        let area = Bounds::new(0.0, 0.0, 100.0, 60.0);
        let block = |rank: u8| (rank, Bounds::new(-10.0, -10.0, 10.0, 10.0));
        let at = pack(&[block(4), block(0), block(2)], area, &[]).expect("fits");
        assert!(at[1].x < at[2].x && at[2].x < at[0].x, "{at:?}");
        let many: Vec<_> = (0..40).map(|_| block(1)).collect();
        assert_eq!(pack(&many, area, &[]), None);
    }
}
