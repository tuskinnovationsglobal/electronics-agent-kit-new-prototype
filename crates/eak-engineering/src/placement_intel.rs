//! Placement intelligence: the mental models behind component placement, as deterministic
//! rules over the one EAK-IR (no second design model).
//!
//! Ported (as ideas, in Rust) from the MIT-licensed DESK project's placement engine
//! (`third_party/licenses/DESK/`). The hierarchy, strictly in this order:
//! mechanical integrity (mounting holes, connectors at the board edge) → footprint integrity
//! (courtyards never overlap; enforced by `placer`) → electrical integrity (decoupling
//! capacitors, crystal load capacitors and ESD parts snapped to the pin they serve) →
//! functional clustering (passives grouped around the IC they share nets with) → routability.
//!
//! `plan` feeds `placer::place` (the `AutoPlace` command); `analyze` is the read-only
//! `analyze_placement` harness tool, which measures the board as it is and explains every part.
//! Roles come from the library category first and the reference-designator prefix second; what a
//! part serves comes from the netlist (ADR-0081). Both are heuristics, so every result carries its
//! limitations and is never a certification.

use crate::courtyards::Standing;
use crate::decoupling::{self, Basis};
use crate::netlist;
use crate::power_path::{self, End, Kind, PowerPath};
use eak_core::geom::{mm, point_in_polygon, point_segment_distance, to_mm};
use eak_core::{
    ComponentDef, CopperLayer, FloorZone, FootprintInstance, FootprintKeepout, Id, KeepoutLayer,
    Nm, PadKind, PinType, Point, Project, Rect, Region, RegionObject, Rotation, Side,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A bypass capacitor must sit this close to the IC pad it serves (DESK `decap_max_mm`).
pub const DECAP_MAX_MM: f64 = 2.0;
/// Connectors and screw terminals belong at the board edge: centre within this distance.
pub const CONNECTOR_EDGE_MAX_MM: f64 = 8.0;
/// Mounting holes sit this far in from the board corners (DESK uses 4 mm).
pub const MOUNT_HOLE_INSET_MM: f64 = 4.0;
/// Screw head / standoff keep-out radius around a mounting hole (6 mm standoff + 0.5 mm tool).
pub const MOUNT_HOLE_KEEPOUT_MM: f64 = 3.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    MountingHole,
    Connector,
    /// Radio module with an on-board antenna.
    AntennaModule,
    /// Button or switch a person operates.
    Switch,
    /// Indicator LED.
    Indicator,
    Ic,
    Crystal,
    DecouplingCapacitor,
    CrystalLoadCapacitor,
    Protection,
    Passive,
    Other,
}

impl Role {
    /// Placement phase: lower phases are placed first (mechanical before electrical).
    pub fn phase(self) -> u8 {
        match self {
            Role::MountingHole => 0,
            Role::Connector | Role::AntennaModule | Role::Switch => 1,
            Role::Ic | Role::Crystal => 2,
            _ => 3,
        }
    }
}

/// The pad of another footprint a part must stay close to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorTarget {
    pub footprint_id: Id,
    pub pad: String,
    /// The pad of the part itself that connects to `pad`.
    pub own_pad: String,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub roles: BTreeMap<Id, Role>,
    /// Pads each supporting part must stay close to; the first one decides which part it follows.
    pub anchors: BTreeMap<Id, Vec<AnchorTarget>>,
    pub reasons: BTreeMap<Id, String>,
    /// Pull towards the anchors, for parts whose place matters more or less than their role says.
    pub weights: BTreeMap<Id, i64>,
    /// Connectors the load current enters or leaves through.
    pub power_connectors: BTreeSet<Id>,
}

impl Plan {
    pub fn role(&self, id: &str) -> Role {
        self.roles.get(id).copied().unwrap_or(Role::Other)
    }
}

fn prefix(refdes: &str) -> String {
    refdes
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase()
}

pub fn is_ground(net: &str) -> bool {
    let n = net.to_ascii_uppercase();
    n.contains("GND") || n.starts_with("VSS") || n == "0"
}

pub fn is_power(net: &str) -> bool {
    if net.is_empty() || is_ground(net) {
        return false;
    }
    let n = net.to_ascii_uppercase();
    [
        "VCC", "VDD", "VBAT", "VBUS", "VIN", "VOUT", "3V3", "5V", "1V8", "1V2", "12V",
    ]
    .iter()
    .any(|k| n.contains(k))
        || n.starts_with('+')
}

fn base_role(refdes: &str) -> Role {
    match prefix(refdes).as_str() {
        "MH" | "H" => Role::MountingHole,
        "J" | "P" | "CN" | "USB" | "FPC" | "CON" | "BAT" | "ANT" | "TB" => Role::Connector,
        "U" | "IC" | "Q" => Role::Ic,
        "Y" | "XTAL" => Role::Crystal,
        "SW" | "BTN" | "S" => Role::Switch,
        "LED" => Role::Indicator,
        "D" | "TVS" | "ESD" | "ZD" => Role::Protection,
        "R" | "C" | "L" | "FB" => Role::Passive,
        _ => Role::Other,
    }
}

/// Upper-case identity text of a library part (id, name, MPN, footprint name).
pub(crate) fn identity(def: &ComponentDef) -> String {
    format!(
        "{} {} {} {}",
        def.id,
        def.name,
        def.mpn.as_deref().unwrap_or(""),
        def.footprint.name
    )
    .to_ascii_uppercase()
}

/// Role of a footprint: the library category and identity first, the reference-designator prefix
/// as the fallback for parts whose category says nothing.
pub fn classify(refdes: &str, def: Option<&ComponentDef>) -> Role {
    let base = base_role(refdes);
    let Some(def) = def else { return base };
    if base == Role::MountingHole {
        return base;
    }
    if antenna(def).is_some() {
        return Role::AntennaModule;
    }
    let category = def.category.to_ascii_lowercase();
    let id = identity(def);
    let has = |k: &str| category.contains(k);
    if has("mounting") {
        Role::MountingHole
    } else if has("connector") {
        Role::Connector
    } else if has("switch") || has("button") {
        Role::Switch
    } else if category == "led" || has("indicator") || id.starts_with("LED") {
        Role::Indicator
    } else if has("crystal") || base == Role::Crystal {
        // An oscillator has a supply pin: it is an active part with a capacitor of its own.
        let powered = |pin: &eak_core::SymbolPin| pin.electrical_type == PinType::PowerIn;
        if def.symbol.pins.iter().any(powered) {
            Role::Ic
        } else {
            Role::Crystal
        }
    } else if ["ESD", "TVS", "USBLC"].iter().any(|k| id.contains(k)) {
        Role::Protection
    } else if has("resistor") || has("capacitor") || has("inductor") {
        Role::Passive
    } else {
        base
    }
}

/// Whether a part can be soldered the wrong way round, so its legend needs a pin-1 mark: ICs,
/// connectors, diodes, LEDs, crystals with more than two pads and polarised capacitors. Solder
/// jumpers, net ties, test points and fiducials are copper only: nothing is soldered there.
pub fn oriented(refdes: &str, def: &ComponentDef) -> bool {
    let pads = def.footprint.pads.len();
    match classify(refdes, Some(def)) {
        Role::MountingHole | Role::Switch => false,
        Role::Other if def.category.to_ascii_lowercase().contains("diode") => pads > 1,
        Role::Other if ["JP", "NT", "TP", "FID"].contains(&prefix(refdes).as_str()) => false,
        Role::Crystal | Role::Other => pads > 2,
        Role::Passive | Role::DecouplingCapacitor | Role::CrystalLoadCapacitor => {
            pads > 1 && polarised(def)
        }
        _ => pads > 1,
    }
}

/// Whether a capacitor has a plus side: a pin named `+`, the KiCad footprint prefix `CP_`, or its
/// type in the text. "Non-polarised" says the opposite of the word in it.
fn polarised(def: &ComponentDef) -> bool {
    let id = identity(def);
    let any = |keys: &[&str]| keys.iter().any(|k| id.contains(k));
    if def.symbol.pins.iter().any(|q| q.name == "+") {
        return true;
    }
    if any(&["NON-POLAR", "NON POLAR", "NONPOLAR", "UNPOLAR", "BIPOLAR"]) {
        return false;
    }
    let mut words = id.split([' ', ':']);
    any(&["ELECTROLYTIC", "TANTAL", "POLARI"]) || words.any(|w| w.starts_with("CP_"))
}

/// Which way a part must face at the board edge, in footprint coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facing {
    /// Unit vector out of the board (the mating face or the antenna end).
    pub dir: Point,
    /// Distance from the footprint origin to the board edge along `dir`.
    pub edge_offset: Nm,
}

/// Library rating (unit mm) that states the distance from the footprint origin to the board edge
/// on the mating side; it replaces the inferred overhang.
pub const EDGE_OFFSET_RATING: &str = "board_edge_offset";
/// Panel connectors (USB, HDMI, jacks): how far the courtyard front stands beyond the board edge.
/// A courtyard is about 0.25 to 0.5 mm larger than the body, so the body overhangs about 1 mm.
pub const PANEL_OVERHANG_MM: f64 = 1.5;
/// Side margin of an antenna keep-out, next to and in front of the module.
pub const ANTENNA_MARGIN_MM: f64 = 5.0;
/// A part faces the edge when its expected edge line is this close to the real board edge.
const FACING_TOLERANCE_MM: f64 = 1.5;

const DIRS: [Point; 4] = [
    Point::new(0, 1),
    Point::new(0, -1),
    Point::new(1, 0),
    Point::new(-1, 0),
];

fn dot(p: Point, d: Point) -> Nm {
    p.x * d.x + p.y * d.y
}

/// `p` moved by `d` along the unit vector `dir`.
pub fn along(p: Point, dir: Point, d: Nm) -> Point {
    Point::new(p.x + dir.x * d, p.y + dir.y * d)
}

/// Courtyard half extent along `dir`.
fn half_along(def: &ComponentDef, dir: Point) -> Nm {
    if dir.x != 0 {
        def.footprint.courtyard_half_w
    } else {
        def.footprint.courtyard_half_h
    }
}

/// Outermost pad copper along `dir`.
fn copper_front(def: &ComponentDef, dir: Point) -> Nm {
    def.footprint
        .pads
        .iter()
        .map(|p| {
            let size = if dir.x != 0 { p.size_x } else { p.size_y };
            dot(p.position, dir) + size / 2
        })
        .max()
        .unwrap_or(0)
}

/// Antenna end of a module with an on-board antenna: the pad-free end of its courtyard. `None`
/// for any other part, and for variants with a connector for an external antenna.
pub fn antenna(def: &ComponentDef) -> Option<Facing> {
    let id = identity(def);
    let named = ["ANTENNA", "WROOM", "WROVER", "-MINI-1", "ESP-12"]
        .iter()
        .any(|k| id.contains(k));
    let external = [
        "WROOM-1U",
        "WROOM-32U",
        "WROOM-32UE",
        "WROOM-02U",
        "MINI-1U",
    ]
    .iter()
    .any(|k| id.contains(k));
    if !named || external || def.footprint.pads.len() < 8 {
        return None;
    }
    let gap = |d: Point| half_along(def, d) - copper_front(def, d);
    let dir = DIRS.into_iter().max_by_key(|d| gap(*d))?;
    (gap(dir) >= mm(3.0)).then(|| Facing {
        dir,
        edge_offset: half_along(def, dir),
    })
}

/// The side opposite the one row that holds most contacts, seen from the middle of all pads. A card
/// socket has switch and shield pads all round, which hide the row in the extent of its pads.
fn contact_row_side(def: &ComponentDef, contacts: &[Point]) -> Option<Point> {
    let tol = mm(0.3);
    let row = |along_x: bool| {
        let across = |p: &Point| if along_x { p.y } else { p.x };
        let near = |at: Nm| {
            contacts
                .iter()
                .filter(|q| (across(q) - at).abs() <= tol)
                .count()
        };
        contacts
            .iter()
            .map(|p| (near(across(p)), across(p), along_x))
            .max()
    };
    let (n, at, along_x) = row(true).max(row(false))?;
    let all: Vec<Point> = def.footprint.pads.iter().map(|p| p.position).collect();
    let middle = Rect::from_points(&all)?.center();
    let off = at - if along_x { middle.y } else { middle.x };
    // Clearly one row, and other pads beyond it: a plain header has neither.
    if n < 4 || n * 3 < contacts.len() * 2 || n == all.len() || off.abs() <= mm(1.0) {
        return None;
    }
    Some(if along_x {
        Point::new(0, -off.signum())
    } else {
        Point::new(-off.signum(), 0)
    })
}

/// Mating side of a connector: opposite its row of signal pads, when that row is clearly off the
/// footprint centre. A vertical header has none.
fn mating_side(def: &ComponentDef) -> Option<Point> {
    let pads = &def.footprint.pads;
    let any_smd = pads.iter().any(|p| p.kind == PadKind::Smd);
    // Shell and mounting tabs do not say where the contacts are.
    let contacts: Vec<Point> = pads
        .iter()
        .filter(|p| !any_smd || p.kind == PadKind::Smd)
        .filter(|p| !p.number.starts_with('S') && !p.number.starts_with("MP"))
        .map(|p| p.position)
        .collect();
    if let Some(dir) = contact_row_side(def, &contacts) {
        return Some(dir);
    }
    let bb = Rect::from_points(&contacts)?;
    let c = bb.center();
    let (dir, off, spread, row) = if bb.width() >= bb.height() {
        (Point::new(0, -c.y.signum()), c.y, bb.height(), bb.width())
    } else {
        (Point::new(-c.x.signum(), 0), c.x, bb.width(), bb.height())
    };
    let half = half_along(def, dir);
    (off.abs() > mm(0.4) && off.abs() * 6 > half && spread < row).then_some(dir)
}

/// How a part of this role must face the board edge; `None` when it has no outward side.
pub fn facing(role: Role, def: &ComponentDef, edge_clearance: Nm) -> Option<Facing> {
    match role {
        Role::AntennaModule => antenna(def),
        Role::Connector => {
            let dir = mating_side(def)?;
            let half = half_along(def, dir);
            let stated = def
                .ratings
                .iter()
                .find(|r| r.name == EDGE_OFFSET_RATING && r.unit == "mm" && r.value > 0.0)
                .map(|r| mm(r.value));
            let id = identity(def);
            let panel = ["USB", "HDMI", "JACK", "RJ45"]
                .iter()
                .any(|k| id.contains(k));
            let wanted = stated.unwrap_or(if panel {
                half - mm(PANEL_OVERHANG_MM)
            } else {
                half + edge_clearance
            });
            // Never so far out that a pad breaks the copper-to-edge clearance.
            Some(Facing {
                dir,
                edge_offset: wanted.max(copper_front(def, dir) + edge_clearance),
            })
        }
        _ => None,
    }
}

/// `local` (footprint coordinates) turned to the board: mirrored on the bottom side, then rotated.
pub fn turned(local: Point, rot: Rotation, side: Side) -> Point {
    let x = if side == Side::Bottom {
        -local.x
    } else {
        local.x
    };
    rot.apply(Point::new(x, local.y))
}

/// The area to keep free of parts and copper around the antenna of a module at `at`.
pub fn antenna_keepout(
    def: &ComponentDef,
    at: Point,
    rot: Rotation,
    side: Side,
    margin: Nm,
) -> Option<Rect> {
    let f = antenna(def)?;
    let lateral = Point::new(f.dir.y.abs(), f.dir.x.abs());
    let half = half_along(def, lateral) + margin;
    let near = along(Point::new(0, 0), f.dir, copper_front(def, f.dir));
    let far = along(Point::new(0, 0), f.dir, f.edge_offset + margin);
    let corners = [along(near, lateral, -half), along(far, lateral, half)];
    Rect::from_points(&corners.map(|c| at.plus(turned(c, rot, side))))
}

/// Keep-outs that come with the parts on the board: the antenna areas of radio modules and chip
/// antennas (EAK default, no maker's figure).
///
/// * Module: no track, via or pour in the antenna area of the module itself, and no pour within
///   [`ANTENNA_MARGIN_MM`] of it.
/// * Mounting hole or bolted lug: no pour of another net under the screw head and washer, on both
///   outer layers (`crate::hardware`). The pour of its own net may stay: see [`pour_keepouts`].
/// * Antenna as a part of its own: no pour inside its courtyard; its feed runs there.
/// * The keep-outs of the footprint itself (ADR-0121). They bind everything but its own pads.
pub fn part_keepouts(p: &Project) -> Vec<Region> {
    use RegionObject::{Tracks, Vias, Zones};
    let mut out = vec![];
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for (n, k) in def.footprint.keepouts.iter().enumerate() {
            let layers = keepout_layers(p, k, fp.side);
            if layers.is_empty() && !k.layers.is_empty() {
                continue; // only on inner layers this board does not have
            }
            out.push(Region {
                id: format!("{OWN_KEEPOUT}{n}:{}", fp.id),
                name: format!("keep-out {} of {}", n + 1, fp.refdes),
                outline: k.placed(fp.position, fp.rotation, fp.side),
                layers,
                forbid: k.forbid.clone(),
                min_track_width: None,
                max_track_width: None,
            });
        }
        let mut add = |what: &str, name: &str, r: Rect, forbid: &[RegionObject]| {
            let far = Point::new(r.max.x, r.min.y);
            let near = Point::new(r.min.x, r.max.y);
            out.push(Region {
                id: format!("{what}:{}", fp.id),
                name: format!("the {name} of {}", fp.refdes),
                outline: vec![r.min, far, r.max, near],
                layers: vec![],
                forbid: forbid.iter().copied().collect(),
                min_track_width: None,
                max_track_width: None,
            });
        };
        let area = |margin: Nm| antenna_keepout(def, fp.position, fp.rotation, fp.side, margin);
        if let (Some(own), Some(wide)) = (area(0), area(mm(ANTENNA_MARGIN_MM))) {
            // The pads beside the antenna end at its line: leave them their tracks.
            let own = own.inflate(-p.constraints.min_clearance.max(mm(0.2)));
            if own.width() > 0 && own.height() > 0 {
                add("antenna", "antenna area", own, &[Tracks, Vias, Zones]);
            }
            add("antenna-margin", "antenna margin", wide, &[Zones]);
        } else if let Some(h) = crate::hardware::of(p, fp, def) {
            let Some(d) = h.keepout else { continue };
            out.push(Region {
                id: format!("{SCREW}{}", fp.id),
                name: format!("the screw head area of {}", fp.refdes),
                // A filled cell reaches a little past its centre.
                outline: crate::hardware::circle(h.center, d + mm(0.2)),
                layers: vec![CopperLayer::Top, CopperLayer::Bottom],
                forbid: [Zones].into(),
                min_track_width: None,
                max_track_width: None,
            });
        } else if chip_antenna(def) {
            let f = &def.footprint;
            let half = Point::new(f.courtyard_half_w, f.courtyard_half_h);
            let corners = [Point::new(-half.x, -half.y), half];
            let turn = |c: Point| fp.position.plus(turned(c, fp.rotation, fp.side));
            if let Some(r) = Rect::from_points(&corners.map(turn)) {
                add("antenna", "antenna area", r, &[Zones]);
            }
        }
    }
    out
}

/// Id prefix of the keep-outs a footprint brings; their number, a colon and the footprint id
/// follow.
const OWN_KEEPOUT: &str = "keepout:";

/// The footprint a region of [`part_keepouts`] was drawn in, when it was.
pub fn keepout_owner(r: &Region) -> Option<&str> {
    Some(r.id.strip_prefix(OWN_KEEPOUT)?.split_once(':')?.1)
}

/// The copper layers of `k` for a part on `side`.
fn keepout_layers(p: &Project, k: &FootprintKeepout, side: Side) -> Vec<CopperLayer> {
    let of = |l: &KeepoutLayer| match l {
        KeepoutLayer::Front => vec![side.copper()],
        KeepoutLayer::Back => vec![side.other().copper()],
        KeepoutLayer::Inner => {
            let mut inner = p.pcb.board.stackup.layer_ids();
            inner.retain(|l| !l.is_outer());
            inner
        }
    };
    k.layers.iter().flat_map(of).collect()
}

/// Id prefix of the screw-head regions in [`part_keepouts`]; the footprint id follows.
const SCREW: &str = "screw:";

/// Every region in force except the screw heads, which concern other nets only.
pub fn area_keepouts(p: &Project) -> Vec<Region> {
    let mut out = regions(p);
    out.retain(|r| !r.id.starts_with(SCREW));
    out
}

/// The regions a pour of `net` on `layer` stays out of. A screw may stand on the copper of its own
/// hole.
pub fn pour_keepouts(p: &Project, net: &str, layer: CopperLayer) -> Vec<Region> {
    pour_keepouts_of(p, &regions(p), net, layer)
}

/// [`pour_keepouts`] among `all`, the regions in force ([`regions`]) of `p`.
pub fn pour_keepouts_of(p: &Project, all: &[Region], net: &str, layer: CopperLayer) -> Vec<Region> {
    let own = |r: &Region| {
        let part =
            r.id.strip_prefix(SCREW)
                .and_then(|id| p.pcb.footprints.get(id));
        part.is_some_and(|fp| {
            let def = p.library.get(&fp.component_id);
            let hole = def.and_then(|d| crate::hardware::of(p, fp, d));
            !net.is_empty() && hole.is_some_and(|h| h.net == net)
        })
    };
    let here = |r: &&Region| r.forbids(RegionObject::Zones) && r.applies_to(layer) && !own(r);
    all.iter().filter(here).cloned().collect()
}

/// An antenna that is a part of its own, not a socket for one.
fn chip_antenna(def: &ComponentDef) -> bool {
    let id = identity(def);
    let socket = ["CONN", "U.FL", "UFL", "IPEX", "SMA", "SWITCH", "MODULE"];
    id.contains("ANTENNA") && def.footprint.pads.len() < 8 && !socket.iter().any(|k| id.contains(k))
}

/// Every region in force: those of the project and [`part_keepouts`].
pub fn regions(p: &Project) -> Vec<Region> {
    let drawn = p.pcb.regions.values().cloned();
    drawn.chain(part_keepouts(p)).collect()
}

/// The project as the router has to see it: the keep-outs of the parts are drawn regions too.
pub fn with_part_keepouts(p: &Project) -> Project {
    let mut q = p.clone();
    let own = part_keepouts(p).into_iter().map(|r| (r.id.clone(), r));
    q.pcb.regions.extend(own);
    q
}

/// Pads of `fp` on `net`, supply pins first when the symbol types them. The flag says whether
/// they are supply pins.
fn supply_pads(fp: &FootprintInstance, def: Option<&ComponentDef>, net: &str) -> (Vec<Id>, bool) {
    let on_net: Vec<Id> = fp
        .pad_nets
        .iter()
        .filter(|(_, n)| n.as_str() == net)
        .map(|(pad, _)| pad.clone())
        .collect();
    let typed: Vec<Id> = on_net
        .iter()
        .filter(|pad| {
            def.is_some_and(|d| {
                d.symbol.pins.iter().any(|pin| {
                    matches!(pin.electrical_type, PinType::PowerIn | PinType::PowerOut)
                        && d.pin_map
                            .get(&pin.number)
                            .is_some_and(|pads| pads.contains(pad))
                })
            })
        })
        .cloned()
        .collect();
    if typed.is_empty() {
        (on_net, false)
    } else {
        (typed, true)
    }
}

/// A regulator or converter: the library category, or a supply output pin.
pub fn is_regulator(def: &ComponentDef) -> bool {
    def.category.eq_ignore_ascii_case("power")
        || def
            .symbol
            .pins
            .iter()
            .any(|p| p.electrical_type == PinType::PowerOut)
}

/// Capacitance in farads of a value such as `100n`, `4.7uF` or `10u 16V`.
fn farads(value: &str) -> Option<f64> {
    let v = value.trim();
    let end = v
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(v.len());
    let n: f64 = v[..end].parse().ok()?;
    let scale = match v[end..].trim_start().chars().next()? {
        'p' => 1e-12,
        'n' => 1e-9,
        'u' | 'µ' | 'μ' => 1e-6,
        'm' => 1e-3,
        _ => return None,
    };
    Some(n * scale)
}

/// Capacitors from this value up are bulk: they serve a regulator before a logic supply pin.
const BULK_FARADS: f64 = 0.99e-6;
/// From this value up a capacitor is a reservoir: it stands behind the ceramics, not at the pin.
const RESERVOIR_FARADS: f64 = 33e-6;
/// Pad-to-pin distance allowed for a bulk ceramic and for a reservoir capacitor.
pub const BULK_MAX_MM: f64 = 6.0;
pub const RESERVOIR_MAX_MM: f64 = 15.0;
/// Pull of the parts of a power stage towards each other. A small bypass capacitor (50) still
/// stands nearest to its pin.
const W_RECTIFIER: i64 = 48;
const W_BOOT: i64 = 46;
const W_BRIDGE: i64 = 45;
const W_SHUNT: i64 = 44;
const W_INDUCTOR: i64 = 42;
const W_BULK: i64 = 44;
const W_RESERVOIR: i64 = 20;

/// Capacitance of the capacitor on footprint `id`, from its symbol or its library value.
pub fn capacitance(p: &Project, id: &str) -> Option<f64> {
    let fp = p.pcb.footprints.get(id)?;
    let symbol = p.schematic.symbols.get(&fp.symbol_id);
    let value = match symbol {
        Some(s) => &s.value,
        None => &p.library.get(&fp.component_id)?.default_value,
    };
    farads(value)
}

/// How far a bypass capacitor may stand from the pin it serves, by its value.
pub fn decap_limit_mm(p: &Project, id: &str) -> f64 {
    match capacitance(p, id) {
        Some(f) if f >= RESERVOIR_FARADS => RESERVOIR_MAX_MM,
        Some(f) if f >= 4.0e-6 => BULK_MAX_MM,
        _ => DECAP_MAX_MM,
    }
}

/// Distance between two parts' symbols on the same schematic sheet (nm).
fn symbol_distance(p: &Project, a: &str, b: &str) -> i64 {
    let sym = |id: &str| {
        p.schematic
            .symbols
            .get(&p.pcb.footprints.get(id)?.symbol_id)
    };
    match (sym(a), sym(b)) {
        (Some(x), Some(y)) if x.sheet_id == y.sheet_id => {
            x.position.dist(y.position).round() as i64
        }
        _ => i64::MAX,
    }
}

/// The pin a capacitor serves, as pads of the board.
struct ServedPads {
    part: Id,
    pads: Vec<String>,
    /// Somebody recorded it (`SetServedPin`); otherwise the drawing says so.
    recorded: bool,
}

/// What `decoupling::served_pins` knows (ADR-0113), by the footprint of the capacitor.
fn served_pads(p: &Project) -> BTreeMap<Id, ServedPads> {
    let parts = p.pcb.footprints.values();
    let of: BTreeMap<&str, &FootprintInstance> = parts.map(|f| (f.symbol_id.as_str(), f)).collect();
    let served = decoupling::served_pins(p, &netlist::build(p)).into_iter();
    served
        .filter_map(|(cap, s)| {
            let (cap, part) = (of.get(cap.as_str())?, of.get(s.symbol_id.as_str())?);
            let pads = p.library.get(&part.component_id)?.pin_map.get(&s.pin)?;
            // The board may be behind the schematic.
            let on_net = pads
                .iter()
                .filter(|pad| part.pad_nets.get(*pad) == Some(&s.net));
            let pads: Vec<String> = on_net.cloned().collect();
            let found = ServedPads {
                part: part.id.clone(),
                recorded: s.basis == Basis::Recorded,
                pads,
            };
            (!found.pads.is_empty()).then(|| (cap.id.clone(), found))
        })
        .collect()
}

/// The pad of `pads` on `part` that the pad of `cap` on `net` is nearest to, where both stand now.
fn nearest_pad(p: &Project, cap: &str, net: &str, part: &str, pads: &[String]) -> Option<String> {
    let (cap, part) = (p.pcb.footprints.get(cap)?, p.pcb.footprints.get(part)?);
    let own = pad_at(p, &cap.id, cap.position, cap.rotation, &pad_on(cap, net))?;
    let far = pads.iter().filter_map(|pad| {
        let at = pad_at(p, &part.id, part.position, part.rotation, pad)?;
        Some((own.dist(at), pad))
    });
    far.min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pad)| pad.clone())
}

/// Which IC supply pin each bypass capacitor of `net` serves. The pin in `served` comes first: always
/// when somebody recorded it, and where the drawing says so unless a power stage wants capacitors on
/// the net. For the others every IC gets one capacitor of a kind before any gets a second; bulk values
/// go to regulators first and small values to the other ICs first; the schematic distance decides
/// between equals. Of several pads, `standing` takes the one the capacitor stands nearest to;
/// before a placement they are dealt out in turn.
/// `stages` are the places a power stage needs its capacitors at: a transistor on the rail it
/// switches, the output end of an inductor.
fn attribute_decaps(
    p: &Project,
    net: &str,
    caps: &[Id],
    ics: &[Id],
    stages: &[(Id, Vec<String>)],
    served: &BTreeMap<Id, ServedPads>,
    standing: bool,
) -> Vec<(Id, AnchorTarget)> {
    struct Consumer {
        id: Id,
        pads: Vec<Id>,
        typed: bool,
        regulator: bool,
        given: [usize; 2],
    }
    let mut users: Vec<Consumer> = ics
        .iter()
        .filter_map(|id| {
            let fp = &p.pcb.footprints[id];
            let def = p.library.get(&fp.component_id);
            let (pads, typed) = supply_pads(fp, def, net);
            (!pads.is_empty()).then(|| Consumer {
                id: id.clone(),
                pads,
                typed,
                regulator: def.is_some_and(is_regulator),
                given: [0, 0],
            })
        })
        .collect();
    if users.iter().any(|u| u.typed) {
        users.retain(|u| u.typed);
    }
    users.extend(stages.iter().map(|(id, pads)| Consumer {
        id: id.clone(),
        pads: pads.clone(),
        typed: true,
        regulator: true,
        given: [0, 0],
    }));
    let bulk = |id: &Id| capacitance(p, id).is_some_and(|f| f >= BULK_FARADS);
    let near = |cap: &Id, part: &Id, pads: &[String]| {
        let near = standing.then(|| nearest_pad(p, cap, net, part, pads));
        near.flatten()
    };
    let mut left: Vec<(&Id, bool)> = caps.iter().map(|c| (c, bulk(c))).collect();
    let mut out = vec![];
    left.retain(|(cap, big)| {
        let known = served.get(*cap);
        let Some(s) = known.filter(|s| s.recorded || stages.is_empty()) else {
            return true;
        };
        if let Some(u) = users.iter_mut().find(|u| u.id == s.part) {
            u.given[usize::from(*big)] += 1;
        }
        let target = AnchorTarget {
            footprint_id: s.part.clone(),
            pad: near(cap, &s.part, &s.pads).unwrap_or_else(|| s.pads[0].clone()),
            own_pad: pad_on(&p.pcb.footprints[*cap], net),
        };
        out.push(((*cap).clone(), target));
        false
    });
    while !left.is_empty() {
        let mut best: Option<((usize, bool, i64), usize, usize)> = None;
        for (ci, (cap, big)) in left.iter().enumerate() {
            for (ui, u) in users.iter().enumerate() {
                let key = (
                    u.given[usize::from(*big)],
                    u.regulator != *big,
                    symbol_distance(p, cap, &u.id),
                );
                if best.is_none_or(|b| key < b.0) {
                    best = Some((key, ci, ui));
                }
            }
        }
        let Some((_, ci, ui)) = best else { break };
        let (cap, big) = left.remove(ci);
        let u = &mut users[ui];
        let in_turn = || u.pads[(u.given[0] + u.given[1]) % u.pads.len()].clone();
        let pad = near(cap, &u.id, &u.pads).unwrap_or_else(in_turn);
        u.given[usize::from(big)] += 1;
        out.push((
            cap.clone(),
            AnchorTarget {
                footprint_id: u.id.clone(),
                pad,
                own_pad: pad_on(&p.pcb.footprints[cap], net),
            },
        ));
    }
    out
}

/// Where the capacitors of each rail belong in the power stages: at the supply side of a half bridge
/// and at the output end of an inductor.
fn stage_users(path: &PowerPath) -> BTreeMap<String, Vec<(Id, Vec<String>)>> {
    let mut out: BTreeMap<String, Vec<(Id, Vec<String>)>> = BTreeMap::new();
    let mut add = |part: &Id, end: &End| {
        let list = out.entry(end.net.clone()).or_default();
        if !list.iter().any(|(id, _)| id == part) {
            list.push((part.clone(), end.pads.clone()));
        }
    };
    for (node, high, _) in path.half_bridges() {
        if let Some(rail) = high.across(node) {
            add(&high.part, rail);
        }
    }
    for l in path.elements.iter().filter(|e| e.kind == Kind::Inductor) {
        for node in l
            .ends()
            .into_iter()
            .filter(|e| path.switch_nodes.contains(&e.net))
        {
            if let Some(out) = l.across(&node.net) {
                if !path.switch_nodes.contains(&out.net) {
                    add(&l.part, out);
                }
            }
        }
    }
    out
}

/// The pad of `pads` in the middle of the row, where a wide joint meets the part.
fn middle(pads: &[String]) -> String {
    pads.get(pads.len() / 2).cloned().unwrap_or_default()
}

fn target(part: &Id, pads: &[String], own: &[String]) -> AnchorTarget {
    AnchorTarget {
        footprint_id: part.clone(),
        pad: middle(pads),
        own_pad: middle(own),
    }
}

/// Anchors of the parts of a power stage, in the order the current runs: the low side at the high
/// side, the rectifier and the inductor at the switch, parallel transistors side by side, the
/// shunt at the source it measures.
fn stage_anchors(path: &PowerPath) -> BTreeMap<Id, (Vec<AnchorTarget>, i64, String)> {
    let mut out: BTreeMap<Id, (Vec<AnchorTarget>, i64, String)> = BTreeMap::new();
    for (node, high, low) in path.half_bridges() {
        let (Some(a), Some(b)) = (high.on(node), low.on(node)) else {
            continue;
        };
        let why = format!("closes the switching loop of {node} with {}", high.refdes);
        let weight = if low.kind == Kind::Diode {
            W_RECTIFIER
        } else {
            W_BRIDGE
        };
        let anchor = vec![target(&high.part, &a.pads, &b.pads)];
        out.entry(low.part.clone()).or_insert((anchor, weight, why));
    }
    for e in &path.elements {
        if out.contains_key(&e.part) {
            continue;
        }
        let node = e
            .ends()
            .into_iter()
            .find(|x| path.switch_nodes.contains(&x.net));
        let found = match (e.kind, node) {
            (Kind::Inductor, Some(own)) => path.driver(&own.net).map(|(part, end)| {
                let why = format!("inductor at the switching node {}", own.net);
                (vec![target(part, &end.pads, &own.pads)], W_INDUCTOR, why)
            }),
            (Kind::Diode, Some(own)) => path.driver(&own.net).map(|(part, end)| {
                let why = format!("rectifier at the switching node {}", own.net);
                (vec![target(part, &end.pads, &own.pads)], W_RECTIFIER, why)
            }),
            (Kind::Shunt, _) => {
                let mut fets = path.elements.iter().filter(|x| x.kind == Kind::Transistor);
                fets.find_map(|x| {
                    let own = e
                        .ends()
                        .into_iter()
                        .find(|o| !is_ground(&o.net) && x.on(&o.net).is_some())?;
                    let why = format!("current shunt of {}", x.refdes);
                    Some((
                        vec![target(&x.part, &x.on(&own.net)?.pads, &own.pads)],
                        W_SHUNT,
                        why,
                    ))
                })
            }
            (Kind::Transistor, _) => {
                // The second of two transistors in parallel stands beside the first.
                let twin = path.elements.iter().find(|x| {
                    x.kind == Kind::Transistor
                        && x.refdes < e.refdes
                        && (&x.a.net, &x.b.net) == (&e.a.net, &e.b.net)
                });
                twin.map(|x| {
                    let why = format!("in parallel with {}", x.refdes);
                    (vec![target(&x.part, &x.a.pads, &e.a.pads)], W_BRIDGE, why)
                })
            }
            _ => None,
        };
        if let Some(found) = found.filter(|(t, _, _)| t.iter().all(|t| t.footprint_id != e.part)) {
            out.insert(e.part.clone(), found);
        }
    }
    out
}

/// First pad of `fp` on `net` (empty when it has none).
fn pad_on(fp: &FootprintInstance, net: &str) -> String {
    fp.pad_nets
        .iter()
        .find(|(_, n)| n.as_str() == net)
        .map(|(pad, _)| pad.clone())
        .unwrap_or_default()
}

/// Classify every footprint and compute which pins each supporting part serves, before a placement.
pub fn plan(p: &Project) -> Plan {
    plan_for(p, false)
}

/// `plan`, or with `standing` the same for the parts where they stand now.
fn plan_for(p: &Project, standing: bool) -> Plan {
    let mut out = Plan::default();
    // In refdes order, not id order: ids are random per run and the anchor candidates built from
    // these lists break placement ties, so the same board would place differently each run.
    let mut ids: Vec<Id> = p.pcb.footprints.keys().cloned().collect();
    ids.sort_by_key(|id| p.pcb.footprints[id].refdes.clone());
    for id in &ids {
        let fp = &p.pcb.footprints[id];
        out.roles.insert(
            id.clone(),
            classify(&fp.refdes, p.library.get(&fp.component_id)),
        );
    }
    let of = |wanted: &[Role]| -> Vec<Id> {
        ids.iter()
            .filter(|id| wanted.contains(&out.roles[*id]))
            .cloned()
            .collect()
    };
    let ics = of(&[Role::Ic, Role::AntennaModule]);
    let regulators: Vec<Id> = ics
        .iter()
        .filter(|id| {
            p.library
                .get(&p.pcb.footprints[*id].component_id)
                .is_some_and(is_regulator)
        })
        .cloned()
        .collect();
    let crystals = of(&[Role::Crystal]);
    let connectors = of(&[Role::Connector]);
    // Pads of `targets` on any net of `nets`, each with the pad of `fp` on that net.
    let pads_on = |fp: &FootprintInstance, targets: &[Id], nets: &[String]| -> Vec<AnchorTarget> {
        let mut v = vec![];
        for t in targets.iter().filter(|t| **t != fp.id) {
            for (pad, n) in &p.pcb.footprints[t].pad_nets {
                if nets.contains(n) {
                    v.push(AnchorTarget {
                        footprint_id: t.clone(),
                        pad: pad.clone(),
                        own_pad: pad_on(fp, n),
                    });
                }
            }
        }
        v
    };
    // A rail by name, or a net that feeds a supply pin whatever it is called.
    let is_rail = |net: &str| {
        is_power(net)
            || (!is_ground(net)
                && ics.iter().any(|id| {
                    let fp = &p.pcb.footprints[id];
                    supply_pads(fp, p.library.get(&fp.component_id), net).1
                }))
    };

    let path = power_path::of_board(p);
    let stage_rails = stage_users(&path);
    let stages = stage_anchors(&path);
    let shunts: BTreeSet<&str> = path
        .elements
        .iter()
        .filter(|e| e.kind == Kind::Shunt)
        .flat_map(|e| e.ends().map(|x| x.net.as_str()))
        .filter(|n| !is_ground(n))
        .collect();
    out.power_connectors = power_connectors(&path);

    let mut rail_caps: BTreeMap<String, Vec<Id>> = BTreeMap::new();
    let mut anchors: Vec<(Id, Option<Role>, Vec<AnchorTarget>, String)> = vec![];
    for id in &ids {
        let fp = &p.pcb.footprints[id];
        let role = out.roles[id];
        let mut nets: Vec<String> = fp
            .pad_nets
            .values()
            .filter(|n| !n.is_empty() && !is_ground(n))
            .cloned()
            .collect();
        nets.sort();
        nets.dedup();
        let grounded = fp.pad_nets.values().any(|n| is_ground(n));
        let kind = prefix(&fp.refdes);
        let signals: Vec<String> = nets.iter().filter(|n| !is_rail(n)).cloned().collect();
        if let Some((targets, weight, why)) = stages.get(id) {
            out.weights.insert(id.clone(), *weight);
            anchors.push((id.clone(), None, targets.clone(), why.clone()));
            continue;
        }
        // The bootstrap capacitor bridges two pins of its converter, one of them the switch.
        let boot = path.converters.iter().find(|c| {
            let on = |n: &String| p.pcb.footprints[&c.part].pad_nets.values().any(|x| x == n);
            let node = c.switch.as_ref().map(|s| &s.net);
            kind == "C"
                && nets.len() == 2
                && nets.iter().all(on)
                && nets.iter().any(|n| Some(n) == node)
        });
        if let Some(c) = boot {
            out.weights.insert(id.clone(), W_BOOT);
            let near = pads_on(fp, std::slice::from_ref(&c.part), &nets);
            anchors.push((id.clone(), None, near, "bootstrap capacitor".to_string()));
            continue;
        }
        match role {
            Role::Passive if kind == "C" && grounded && nets.len() == 1 => {
                let net = &nets[0];
                // A capacitor on a supply rail loads no crystal.
                let load = pads_on(fp, &crystals, &nets);
                if !load.is_empty() && !is_rail(net) {
                    let why = format!("crystal load capacitor on {net}");
                    anchors.push((id.clone(), Some(Role::CrystalLoadCapacitor), load, why));
                } else if stage_rails.contains_key(net)
                    || (is_rail(net) && !pads_on(fp, &ics, &nets).is_empty())
                {
                    rail_caps.entry(net.clone()).or_default().push(id.clone());
                } else {
                    let mut near = pads_on(fp, &ics, &nets);
                    if near.is_empty() {
                        near = pads_on(fp, &connectors, &nets);
                    }
                    near.truncate(1);
                    anchors.push((id.clone(), None, near, format!("filter capacitor on {net}")));
                }
            }
            Role::Passive if kind == "L" || kind == "FB" => {
                let mut near = pads_on(fp, &regulators, &signals);
                if near.is_empty() {
                    near = pads_on(fp, &regulators, &nets);
                }
                near.truncate(1);
                let why = "inductor or bead in the regulator loop".to_string();
                anchors.push((id.clone(), None, near, why));
            }
            Role::Passive => {
                // A sense resistor belongs to the amplifier, not to the transistor at the shunt.
                let far = signals.iter().filter(|n| !shunts.contains(n.as_str()));
                let far: Vec<String> = far.cloned().collect();
                let mut near = pads_on(fp, &ics, if far.is_empty() { &signals } else { &far });
                if near.is_empty() {
                    near = pads_on(fp, &ics, &signals);
                }
                if near.is_empty() {
                    near = pads_on(fp, &connectors, &signals);
                }
                near.truncate(1);
                let why = if nets.len() > signals.len() || grounded {
                    "pull or bias part"
                } else {
                    "series part"
                };
                let net = signals.first().map_or("", String::as_str);
                anchors.push((id.clone(), None, near, format!("{why} on {net}")));
            }
            Role::Crystal => {
                let why = "crystal next to its oscillator pins".to_string();
                anchors.push((id.clone(), None, pads_on(fp, &ics, &signals), why));
            }
            Role::Protection => {
                let mut near = pads_on(fp, &connectors, &signals);
                if near.is_empty() {
                    near = pads_on(fp, &connectors, &nets);
                }
                let why = "ESD/protection part behind the connector pin it protects".to_string();
                anchors.push((id.clone(), None, near, why));
            }
            _ => {}
        }
    }
    let served = served_pads(p);
    for (net, caps) in &rail_caps {
        let users = stage_rails.get(net).map_or(&[][..], Vec::as_slice);
        for (id, target) in attribute_decaps(p, net, caps, &ics, users, &served, standing) {
            let why = format!("decoupling on {net}");
            // The smallest capacitor stands nearest to the pin, the reservoir furthest.
            match capacitance(p, &id) {
                Some(f) if f >= RESERVOIR_FARADS => out.weights.insert(id.clone(), W_RESERVOIR),
                Some(f) if f >= 4.0e-6 => out.weights.insert(id.clone(), W_BULK),
                _ => None,
            };
            anchors.push((id, Some(Role::DecouplingCapacitor), vec![target], why));
        }
    }
    for (id, role, targets, why) in anchors {
        if targets.is_empty() {
            continue;
        }
        if let Some(r) = role {
            out.roles.insert(id.clone(), r);
        }
        out.reasons.insert(id.clone(), why);
        out.anchors.insert(id, targets);
    }
    out
}

/// Connectors with a ground and one or two more nets, one of them on the power path or a rail: the
/// supply enters or the load leaves there.
fn power_connectors(path: &PowerPath) -> BTreeSet<Id> {
    let carries = |net: &str| {
        path.elements.iter().any(|e| e.on(net).is_some())
            || path.converters.iter().any(|c| {
                let mut ends = c.inputs.iter().chain(&c.switch).chain(&c.outputs);
                ends.any(|e| e.net == net)
            })
    };
    let feeds = path.terminals.iter().filter(|t| {
        t.ends.len() <= 3 && t.ends.iter().any(|e| !is_ground(&e.net) && carries(&e.net))
    });
    feeds.map(|t| t.part.clone()).collect()
}

/// Absolute position of `pad` on footprint `id` if the footprint stood at `pos`/`rot`.
pub fn pad_at(p: &Project, id: &str, pos: Point, rot: Rotation, pad: &str) -> Option<Point> {
    let fp = p.pcb.footprints.get(id)?;
    let def = p.library.get(&fp.component_id)?;
    let pd = def.footprint.pads.iter().find(|x| x.number == pad)?;
    let mut f = fp.clone();
    f.position = pos;
    f.rotation = rot;
    Some(p.pad_position(&f, pd))
}

/// Distance from `at` to the nearest board edge segment (nm).
pub fn edge_distance(at: Point, outline: &[Point]) -> f64 {
    (0..outline.len())
        .map(|i| point_segment_distance(at, outline[i], outline[(i + 1) % outline.len()]))
        .fold(f64::INFINITY, f64::min)
}

/// The four inset corner targets for mounting holes (bounding box of the outline).
pub fn corner_targets(bb: &Rect, inset: i64) -> [Point; 4] {
    [
        Point::new(bb.min.x + inset, bb.min.y + inset),
        Point::new(bb.max.x - inset, bb.min.y + inset),
        Point::new(bb.max.x - inset, bb.max.y - inset),
        Point::new(bb.min.x + inset, bb.max.y - inset),
    ]
}

// ---------------------------------------------------------------- analysis (read-only tool)

#[derive(Debug, Clone, Serialize)]
pub struct RoleEntry {
    pub refdes: String,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize)]
pub struct SnapEntry {
    pub refdes: String,
    pub role: Role,
    pub anchor: String,
    pub anchor_pad: String,
    pub reason: String,
    /// Pad to pad, centre to centre.
    pub distance_mm: f64,
    pub within_limit: Option<bool>,
}

/// Why one part stands where it stands, measured on the current board.
#[derive(Debug, Clone, Serialize)]
pub struct PartRationale {
    pub refdes: String,
    pub role: Role,
    /// The rule that decided the position: `decoupling`, `edge_connector`, `antenna_edge`, ...
    pub rule: String,
    /// The part it serves, for a supporting part.
    pub serves: Option<String>,
    pub pin: Option<String>,
    pub distance_mm: Option<f64>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cluster {
    pub ic: String,
    pub parts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub rule: String,
    pub refdes: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetLength {
    pub net: String,
    pub airwire_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    /// Measured, recomputed from the IR: sum of per-net minimum-spanning-tree pad distances.
    pub total_airwire_mm: f64,
    pub longest_nets: Vec<NetLength>,
    pub hierarchy: Vec<&'static str>,
    pub roles: Vec<RoleEntry>,
    pub snaps: Vec<SnapEntry>,
    pub clusters: Vec<Cluster>,
    /// One entry per footprint, sorted by reference designator.
    pub rationale: Vec<PartRationale>,
    pub findings: Vec<Finding>,
    /// Designators of the parts that have no place on the board yet (`eak_core::placed`). They
    /// are left out of the distances, the airwire length and the findings.
    pub unplaced: Vec<String>,
    pub limitations: Vec<&'static str>,
}

pub fn analyze(p: &Project) -> Analysis {
    let pl = plan_for(p, true);
    let waiting = p.unplaced();
    let outline = &p.pcb.board.outline;
    let (total, longest) = airwire(p, &waiting);
    let mut a = Analysis {
        total_airwire_mm: total,
        longest_nets: longest,
        hierarchy: vec![
            "1 mechanical integrity: mounting holes in corners, connectors and antennas at the board edge facing out",
            "2 footprint integrity: courtyards never overlap, inside the board edge clearance",
            "3 electrical integrity: decoupling / crystal load / ESD parts snapped to their pin",
            "4 functional clustering: passives grouped around the IC they share nets with",
            "5 routability: connected parts close together, short ratsnest",
        ],
        roles: vec![],
        snaps: vec![],
        clusters: vec![],
        rationale: vec![],
        findings: vec![],
        unplaced: p
            .unplaced_by_sheet()
            .into_iter()
            .flat_map(|(_, parts)| parts)
            .collect(),
        limitations: vec![
            "roles are inferred from the library category, then reference-designator prefixes and net names (heuristic)",
            "distances are pad centre to pad centre on the current placement; no thermal, EMC, RF, impedance or assembly-access analysis",
            "mating faces and antenna ends are inferred from the pad pattern and a courtyard symmetric about the origin; state the library rating board_edge_offset (mm) to fix the overhang",
            "antenna areas keep out parts here, and tracks, vias and pours in DRC-021; the 5 mm margin is an EAK default, not the maker's figure",
            "not evaluated: switching-node separation, analog/digital partitioning, differential pairs beyond swapped members, escape feasibility, copper area",
            "a clean result is not a certification; run DRC / MECH / DFM for verification",
        ],
    };
    for fp in p.pcb.footprints.values() {
        a.roles.push(RoleEntry {
            refdes: fp.refdes.clone(),
            role: pl.role(&fp.id),
        });
    }
    a.roles.sort_by(|x, y| x.refdes.cmp(&y.refdes));

    for (id, cands) in &pl.anchors {
        if waiting.contains(id) {
            continue;
        }
        let fp = &p.pcb.footprints[id];
        let role = pl.role(id);
        let best = cands
            .iter()
            .filter(|c| !waiting.contains(&c.footprint_id))
            .filter_map(|c| {
                let anchor = p.pcb.footprints.get(&c.footprint_id)?;
                let pos = pad_at(p, &c.footprint_id, anchor.position, anchor.rotation, &c.pad)?;
                let own = pad_at(p, id, fp.position, fp.rotation, &c.own_pad)?;
                Some((own.dist(pos), c, anchor.refdes.clone()))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0));
        let Some((d, c, anchor_ref)) = best else {
            continue;
        };
        let dmm = d / 1_000_000.0;
        let limit = decap_limit_mm(p, id);
        let ok = (role == Role::DecouplingCapacitor).then_some(dmm <= limit);
        if ok == Some(false) {
            a.findings.push(Finding {
                rule: "PLACE-DECAP-DISTANCE".into(),
                refdes: fp.refdes.clone(),
                message: format!(
                    "{} is {dmm:.2} mm from {anchor_ref}.{} (limit {limit} mm); run AutoPlace or move it with MoveFootprint",
                    fp.refdes, c.pad
                ),
            });
        }
        a.snaps.push(SnapEntry {
            refdes: fp.refdes.clone(),
            role,
            anchor: anchor_ref,
            anchor_pad: c.pad.clone(),
            reason: pl.reasons.get(id).cloned().unwrap_or_default(),
            distance_mm: dmm,
            within_limit: ok,
        });
    }
    a.snaps.sort_by(|x, y| x.refdes.cmp(&y.refdes));

    if outline.len() >= 3 {
        for fp in p.pcb.footprints.values() {
            if pl.role(&fp.id) == Role::Connector {
                let d = edge_distance(fp.position, outline) / 1_000_000.0;
                if d > CONNECTOR_EDGE_MAX_MM {
                    a.findings.push(Finding {
                        rule: "PLACE-CONNECTOR-EDGE".into(),
                        refdes: fp.refdes.clone(),
                        message: format!(
                            "connector {} centre is {d:.1} mm from the board edge (expected <= {CONNECTOR_EDGE_MAX_MM} mm so cables can mate)",
                            fp.refdes
                        ),
                    });
                }
            }
        }
    }

    // Functional clusters: each passive joins the IC it shares the most signal nets with.
    let ics: Vec<Id> = pl
        .roles
        .iter()
        .filter(|(_, r)| matches!(r, Role::Ic | Role::AntennaModule))
        .map(|(i, _)| i.clone())
        .collect();
    let signal = |id: &str| -> BTreeSet<String> {
        p.pcb.footprints[id]
            .pad_nets
            .values()
            .filter(|n| !is_ground(n))
            .cloned()
            .collect()
    };
    let mut members: BTreeMap<Id, Vec<String>> = ics.iter().map(|i| (i.clone(), vec![])).collect();
    for (id, role) in &pl.roles {
        if !matches!(
            role,
            Role::Passive
                | Role::DecouplingCapacitor
                | Role::CrystalLoadCapacitor
                | Role::Protection
        ) {
            continue;
        }
        let mine = signal(id);
        let best = ics
            .iter()
            .map(|ic| (signal(ic).intersection(&mine).count(), ic))
            .filter(|(n, _)| *n > 0)
            .max_by_key(|(n, _)| *n);
        if let Some((_, ic)) = best {
            if let Some(list) = members.get_mut(ic) {
                list.push(p.pcb.footprints[id].refdes.clone());
            }
        }
    }
    for (ic, mut parts) in members {
        parts.sort();
        a.clusters.push(Cluster {
            ic: p.pcb.footprints[&ic].refdes.clone(),
            parts,
        });
    }
    a.clusters.sort_by(|x, y| x.ic.cmp(&y.ic));
    thermal(p, &mut a);
    power_stage(p, &mut a);
    crossed_pairs(p, &mut a);
    mounting_holes(p, &pl, &mut a);
    use_of_board(p, &pl, &mut a);
    explain(p, &pl, &mut a);
    outside_zone(p, &mut a);
    // Where a part waits says nothing about where it will stand.
    let off: BTreeSet<&str> = a.unplaced.iter().map(String::as_str).collect();
    a.findings.retain(|f| !off.contains(f.refdes.as_str()));
    a
}

/// Name of the board side a position is nearest to.
fn side_name(at: Point, bb: &Rect) -> &'static str {
    [
        (at.y - bb.min.y, "bottom"),
        (bb.max.x - at.x, "right"),
        (bb.max.y - at.y, "top"),
        (at.x - bb.min.x, "left"),
    ]
    .into_iter()
    .min_by_key(|(d, _)| *d)
    .map_or("", |(_, name)| name)
}

/// Whether the edge line of `f` lies on the board edge, facing out of the board.
fn faces_edge(fp: &FootprintInstance, f: Facing, outline: &[Point]) -> bool {
    let dir = turned(f.dir, fp.rotation, fp.side);
    let tol = mm(FACING_TOLERANCE_MM);
    !point_in_polygon(along(fp.position, dir, f.edge_offset + tol), outline)
        && point_in_polygon(along(fp.position, dir, f.edge_offset - tol), outline)
}

/// The per-part rationale, and the findings on edge facing, antenna keep-outs and capacitors that
/// stand nearer to another IC than to their own.
/// Parts that stand outside the floorplan zones of their sheet.
fn outside_zone(p: &Project, a: &mut Analysis) {
    for fp in p.pcb.footprints.values() {
        let Some(sheet) = p.sheet_of(fp) else {
            continue;
        };
        let all = p.pcb.floor_zones.values();
        let own: Vec<_> = all.filter(|z| z.sheets.contains(&sheet.id)).collect();
        let inside = |z: &&FloorZone| point_in_polygon(fp.position, &z.outline);
        if own.is_empty() || own.iter().any(inside) {
            continue;
        }
        let names: Vec<&str> = own.iter().map(|z| z.name.as_str()).collect();
        let there = p.floor_zone_at(fp.position);
        let there = there.map_or("in no zone".into(), |z| format!("in zone {}", z.name));
        a.findings.push(Finding {
            rule: "PLACE-FLOOR-ZONE".into(),
            refdes: fp.refdes.clone(),
            message: format!(
                "{} of sheet {} stands {there}; the floorplan puts it in {}",
                fp.refdes,
                sheet.name,
                names.join(" or ")
            ),
        });
    }
}

fn explain(p: &Project, pl: &Plan, a: &mut Analysis) {
    let outline = p.pcb.board.outline_path();
    let Some(bb) = Rect::from_points(&outline) else {
        return;
    };
    let waiting = p.unplaced();
    let mut fps: Vec<&FootprintInstance> = p.pcb.footprints.values().collect();
    fps.sort_by(|x, y| x.refdes.cmp(&y.refdes));
    let snaps: BTreeMap<String, SnapEntry> = a
        .snaps
        .iter()
        .map(|s| (s.refdes.clone(), s.clone()))
        .collect();
    let mut finding = |rule: &str, refdes: &str, message: String| {
        a.findings.push(Finding {
            rule: rule.into(),
            refdes: refdes.into(),
            message,
        });
    };
    for fp in &fps {
        eak_core::budget::checkpoint();
        let role = pl.role(&fp.id);
        let def = p.library.get(&fp.component_id);
        let on_board = !waiting.contains(&fp.id);
        let mut why = PartRationale {
            refdes: fp.refdes.clone(),
            role,
            rule: "connectivity".into(),
            serves: None,
            pin: None,
            distance_mm: None,
            text: format!("{}: near the parts it connects to", fp.refdes),
        };
        let edge = side_name(fp.position, &bb);
        let front = def.and_then(|d| facing(role, d, p.constraints.board_edge_clearance));
        if !on_board {
            why.rule = "unplaced".into();
            why.text = format!("{}: not on the board", fp.refdes);
        } else if let Some(s) = snaps.get(&fp.refdes) {
            why.rule = match role {
                Role::DecouplingCapacitor => "decoupling",
                Role::Crystal | Role::CrystalLoadCapacitor => "crystal",
                Role::Protection => "protection",
                _ => "supports_pin",
            }
            .into();
            why.serves = Some(s.anchor.clone());
            why.pin = Some(s.anchor_pad.clone());
            why.distance_mm = Some(s.distance_mm);
            why.text = format!(
                "{}: {} for {} pin {}, {:.1} mm from pin",
                fp.refdes, s.reason, s.anchor, s.anchor_pad, s.distance_mm
            );
        } else if let Some(f) = front {
            let faces = faces_edge(fp, f, &outline);
            let (rule, what) = if role == Role::AntennaModule {
                ("antenna_edge", "antenna")
            } else {
                ("edge_connector", "mating face")
            };
            why.rule = rule.into();
            why.text = if faces {
                format!("{}: {edge} edge, {what} outward", fp.refdes)
            } else {
                format!("{}: {what} does not face a board edge", fp.refdes)
            };
            if !faces {
                let rule = if role == Role::AntennaModule {
                    "PLACE-ANTENNA-EDGE"
                } else {
                    "PLACE-CONNECTOR-FACING"
                };
                let message = format!(
                    "the {what} of {} is not at a board edge facing out; rotate and move it to an edge",
                    fp.refdes
                );
                finding(rule, &fp.refdes, message);
            }
        } else if matches!(role, Role::Connector | Role::Switch | Role::Indicator) {
            let d = edge_distance(fp.position, &outline) / 1_000_000.0;
            why.rule = "board_edge".into();
            why.text = format!("{}: centre {d:.1} mm from the {edge} edge", fp.refdes);
        } else if role == Role::MountingHole {
            why.rule = "corner".into();
            why.text = format!("{}: mounting hole near a corner", fp.refdes);
        } else if fp.pad_nets.is_empty() {
            why.rule = "free_area".into();
            why.text = format!("{}: no nets, placed in free area", fp.refdes);
        }
        if fp.locked {
            why.text.push_str(" (locked)");
        }
        a.rationale.push(why);

        // Parts inside the antenna keep-out.
        let margin = mm(ANTENNA_MARGIN_MM);
        let keep = def
            .filter(|_| on_board && role == Role::AntennaModule)
            .and_then(|d| antenna_keepout(d, fp.position, fp.rotation, fp.side, margin));
        if let Some(keep) = keep {
            for other in fps.iter().filter(|o| o.id != fp.id) {
                let Some(od) = p.library.get(&other.component_id) else {
                    continue;
                };
                if Standing::court(other, &od.footprint).area.meets_rect(&keep) {
                    let message = format!(
                        "{} stands in the antenna keep-out of {} (x {:.1} to {:.1} mm, y {:.1} to {:.1} mm)",
                        other.refdes,
                        fp.refdes,
                        to_mm(keep.min.x),
                        to_mm(keep.max.x),
                        to_mm(keep.min.y),
                        to_mm(keep.max.y)
                    );
                    finding("PLACE-ANTENNA-KEEPOUT", &other.refdes, message);
                }
            }
        }

        // A bypass capacitor nearer to another IC on the same rail than to its own.
        if role == Role::DecouplingCapacitor && on_board {
            if let Some((other, own)) = nearer_ic(p, pl, fp) {
                let message = format!(
                    "{} decouples {own} but stands nearer to a supply pin of {other}",
                    fp.refdes
                );
                finding("PLACE-DECAP-IC", &fp.refdes, message);
            }
        }
    }
}

/// The IC on the same rail whose supply pin is nearer to capacitor `fp` than its own IC's pin, as
/// (that IC, own IC).
fn nearer_ic(p: &Project, pl: &Plan, fp: &FootprintInstance) -> Option<(String, String)> {
    let target = pl.anchors.get(&fp.id)?.first()?;
    let net = fp.pad_nets.get(&target.own_pad)?;
    let own_pad = pad_at(p, &fp.id, fp.position, fp.rotation, &target.own_pad)?;
    let own_ic = p.pcb.footprints.get(&target.footprint_id)?;
    let (pos, rot) = (own_ic.position, own_ic.rotation);
    let own = own_pad.dist(pad_at(p, &own_ic.id, pos, rot, &target.pad)?);
    rival_pads(p, pl, &target.footprint_id, net)
        .into_iter()
        .filter_map(|(id, pad)| {
            let ic = &p.pcb.footprints[&id];
            let at = pad_at(p, &id, ic.position, ic.rotation, &pad)?;
            (own_pad.dist(at) < own).then(|| (ic.refdes.clone(), own_ic.refdes.clone()))
        })
        .min()
}

/// Supply pads on `net` of every IC but `own`.
pub fn rival_pads(p: &Project, pl: &Plan, own: &str, net: &str) -> Vec<(Id, String)> {
    let mut out = vec![];
    for (id, role) in &pl.roles {
        if id == own || !matches!(role, Role::Ic | Role::AntennaModule) {
            continue;
        }
        let fp = &p.pcb.footprints[id];
        let (pads, _) = supply_pads(fp, p.library.get(&fp.component_id), net);
        out.extend(pads.into_iter().map(|pad| (id.clone(), pad)));
    }
    out
}

/// Per-net airwire length: minimum spanning tree (Prim) over the pad positions of each net.
fn airwire(p: &Project, waiting: &BTreeSet<Id>) -> (f64, Vec<NetLength>) {
    let mut by_net: BTreeMap<&str, Vec<Point>> = BTreeMap::new();
    let fps = p.pcb.footprints.values();
    for fp in fps.filter(|f| !waiting.contains(&f.id)) {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for pad in &def.footprint.pads {
            if let Some(net) = fp.pad_nets.get(&pad.number) {
                if !net.is_empty() {
                    by_net
                        .entry(net.as_str())
                        .or_default()
                        .push(p.pad_position(fp, pad));
                }
            }
        }
    }
    let mut nets = vec![];
    for (net, pts) in by_net {
        if pts.len() < 2 {
            continue;
        }
        let mut in_tree = vec![false; pts.len()];
        let mut best = vec![f64::INFINITY; pts.len()];
        best[0] = 0.0;
        let mut len = 0.0;
        for _ in 0..pts.len() {
            let Some(i) = (0..pts.len())
                .filter(|i| !in_tree[*i])
                .min_by(|a, b| best[*a].total_cmp(&best[*b]))
            else {
                break;
            };
            in_tree[i] = true;
            len += best[i];
            for j in 0..pts.len() {
                if !in_tree[j] {
                    best[j] = best[j].min(pts[i].dist(pts[j]));
                }
            }
        }
        nets.push(NetLength {
            net: net.to_string(),
            airwire_mm: len / 1_000_000.0,
        });
    }
    let total = nets.iter().map(|n| n.airwire_mm).sum();
    nets.sort_by(|a, b| b.airwire_mm.total_cmp(&a.airwire_mm));
    nets.truncate(5);
    (total, nets)
}

/// Longest allowed path round the switching loop of a discrete stage: supply capacitor, high side,
/// low side and back, pad to pad outside the parts. Its area sets the ringing at every edge. Two
/// SO-8 transistors, a 1210 shunt and a 1210 capacitor in one row measure about 28 mm.
pub const POWER_LOOP_MAX_MM: f64 = 30.0;
/// Longest allowed distance from the switch to the inductor and from the inductor to the nearest
/// output capacitor, pad centre to pad centre.
pub const SWITCH_NODE_MAX_MM: f64 = 12.0;
/// A mounting hole further than this from the nearest corner, along both edges, holds nothing down.
const CORNER_MAX_MM: f64 = 10.0;

/// Shortest pad-to-pad distance (mm) between two groups of pads.
fn gap_mm(p: &Project, a: (&str, &[String]), b: (&str, &[String])) -> Option<f64> {
    let points = |(id, pads): (&str, &[String])| -> Vec<Point> {
        let Some(fp) = p.pcb.footprints.get(id) else {
            return vec![];
        };
        let def = p.library.get(&fp.component_id);
        let own = def.iter().flat_map(|d| &d.footprint.pads);
        own.filter(|x| pads.contains(&x.number))
            .map(|x| p.pad_position(fp, x))
            .collect()
    };
    let (from, to) = (points(a), points(b));
    let all = from.iter().flat_map(|x| to.iter().map(|y| x.dist(*y)));
    all.min_by(f64::total_cmp).map(|d| d / 1e6)
}

/// Declared pairs whose members would have to cross: cheap to put right now, two vias later.
fn crossed_pairs(p: &Project, a: &mut Analysis) {
    for x in crate::length_plan::pairs(p) {
        if x.swapped != Some(true) {
            continue;
        }
        let message = format!(
            "{} / {} arrive swapped at {}: between {} and {} the members have to cross, which takes vias in both and costs symmetry. Turn or flip one of the parts (MoveFootprint), or swap the two nets at one end if the interface allows it, before routing",
            x.positive, x.negative, x.to, x.from, x.to
        );
        a.findings.push(Finding {
            rule: "PLACE-PAIR-SWAPPED".into(),
            refdes: x.to,
            message,
        });
    }
}

/// The switching loops and nodes of the power stages, measured.
fn power_stage(p: &Project, a: &mut Analysis) {
    let path = power_path::of_board(p);
    let mut finding = |rule: &str, refdes: &str, message: String| {
        a.findings.push(Finding {
            rule: rule.into(),
            refdes: refdes.into(),
            message,
        });
    };
    let shunt = |net: &str| {
        let mut all = path.elements.iter().filter(|e| e.kind == Kind::Shunt);
        all.find_map(|e| Some((e, e.on(net)?, e.across(net)?)))
    };
    for (node, high, low) in path.half_bridges() {
        let (Some(rail), Some(hs), Some(ls), Some(back)) = (
            high.across(node),
            high.on(node),
            low.on(node),
            low.across(node),
        ) else {
            continue;
        };
        // Through the shunt when the low side returns through one.
        let (ret, extra) = match shunt(&back.net) {
            Some((e, near, far)) => {
                let d = gap_mm(p, (&low.part, &back.pads), (&e.part, &near.pads));
                ((&e.part, &far.pads), d.unwrap_or(0.0))
            }
            None => ((&low.part, &back.pads), 0.0),
        };
        let middle = gap_mm(p, (&high.part, &hs.pads), (&low.part, &ls.pads)).unwrap_or(0.0);
        let round = path
            .caps
            .iter()
            .filter(|c| c.net == rail.net)
            .filter_map(|c| {
                let pad = [c.pad.clone()];
                let ground = [c.ground_pad.clone()];
                let up = gap_mm(p, (&c.part, &pad), (&high.part, &rail.pads))?;
                let down = gap_mm(p, (ret.0, ret.1), (&c.part, &ground))?;
                Some((up + middle + extra + down, c))
            });
        match round.min_by(|x, y| x.0.total_cmp(&y.0)) {
            Some((d, cap)) if d > POWER_LOOP_MAX_MM => finding(
                "PLACE-POWER-LOOP",
                &high.refdes,
                format!(
                    "the switching loop {} - {} - {} of {node} is {d:.1} mm round (limit {POWER_LOOP_MAX_MM} mm): put the three side by side (MoveFootprint, or AutoPlace)",
                    cap.refdes, high.refdes, low.refdes
                ),
            ),
            Some(_) => {}
            None => finding(
                "PLACE-POWER-LOOP",
                &high.refdes,
                format!(
                    "no capacitor from {} to ground closes the switching loop of {} and {}: add a ceramic one in the schematic",
                    rail.net, high.refdes, low.refdes
                ),
            ),
        }
    }
    for l in path.elements.iter().filter(|e| e.kind == Kind::Inductor) {
        let ends = l.ends().into_iter();
        for own in ends.filter(|e| path.switch_nodes.contains(&e.net)) {
            let Some(output) = l.across(&own.net) else {
                continue;
            };
            let d = path
                .driver(&own.net)
                .and_then(|(part, end)| gap_mm(p, (part, &end.pads), (&l.part, &own.pads)));
            if let Some(d) = d.filter(|d| *d > SWITCH_NODE_MAX_MM) {
                finding(
                    "PLACE-SWITCH-NODE",
                    &l.refdes,
                    format!(
                        "{} is {d:.1} mm from the switch on {} (limit {SWITCH_NODE_MAX_MM} mm): this copper radiates, move the inductor to the switch",
                        l.refdes, own.net
                    ),
                );
            }
            let caps = path.caps.iter().filter(|c| c.net == output.net);
            let near = caps
                .filter_map(|c| {
                    let pad = [c.pad.clone()];
                    gap_mm(p, (&c.part, &pad), (&l.part, &output.pads))
                })
                .min_by(f64::total_cmp);
            if let Some(d) = near.filter(|d| *d > SWITCH_NODE_MAX_MM) {
                finding(
                    "PLACE-OUTPUT-CAP",
                    &l.refdes,
                    format!(
                        "the nearest output capacitor of {} on {} is {d:.1} mm away (limit {SWITCH_NODE_MAX_MM} mm): move one to the output end of the inductor",
                        l.refdes, output.net
                    ),
                );
            }
        }
    }
}

/// Parts crowded into one part of the board: the middle of them stands more than this share of the
/// board's side away from the middle of the board.
const OFF_MIDDLE_MAX: f64 = 0.2;

fn use_of_board(p: &Project, pl: &Plan, a: &mut Analysis) {
    let outline = p.pcb.board.outline_path();
    let Some(bb) = Rect::from_points(&outline) else {
        return;
    };
    let mut extent: Option<Rect> = None;
    let mut parts = 0;
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        if pl.role(&fp.id) == Role::MountingHole || !point_in_polygon(fp.position, &outline) {
            continue;
        }
        let half = Point::new(
            def.footprint.courtyard_half_w,
            def.footprint.courtyard_half_h,
        );
        let half = fp.rotation.apply(half);
        let r = Rect::centered(fp.position, half.x.abs() * 2, half.y.abs() * 2);
        extent = Some(extent.map_or(r, |e| e.union(&r)));
        parts += 1;
    }
    let Some(e) = extent.filter(|_| parts >= 8) else {
        return;
    };
    let (c, m) = (e.center(), bb.center());
    let off = |d: Nm, side: Nm| d.abs() as f64 / side.max(1) as f64;
    let (x, y) = (off(c.x - m.x, bb.width()), off(c.y - m.y, bb.height()));
    if x.max(y) > OFF_MIDDLE_MAX {
        a.findings.push(Finding {
            rule: "PLACE-BOARD-USE".into(),
            refdes: String::new(),
            message: format!(
                "the parts fill {:.0} x {:.0} mm on one side of a {:.0} x {:.0} mm board; run AutoPlace, or make the board smaller (SetBoardOutline)",
                to_mm(e.width()), to_mm(e.height()), to_mm(bb.width()), to_mm(bb.height())
            ),
        });
    }
}

/// Mounting holes away from the corners.
fn mounting_holes(p: &Project, pl: &Plan, a: &mut Analysis) {
    let Some(bb) = Rect::from_points(&p.pcb.board.outline) else {
        return;
    };
    let mut holes: Vec<_> = p
        .pcb
        .footprints
        .values()
        .filter(|f| pl.role(&f.id) == Role::MountingHole)
        .collect();
    holes.sort_by(|x, y| x.refdes.cmp(&y.refdes));
    // Two holes at one corner leave another corner without support.
    let mut corners: BTreeMap<(bool, bool), &str> = BTreeMap::new();
    let middle = bb.center();
    for f in holes.iter().take(4) {
        let corner = (f.position.x > middle.x, f.position.y > middle.y);
        if let Some(first) = corners.get(&corner) {
            a.findings.push(Finding {
                rule: "PLACE-MOUNT-HOLE".into(),
                refdes: f.refdes.clone(),
                message: format!(
                    "mounting holes {first} and {} stand in the same quarter of the board; move {} to a free corner",
                    f.refdes, f.refdes
                ),
            });
        } else {
            corners.insert(corner, &f.refdes);
        }
    }
    // More holes than corners stand along the edges.
    for f in holes.iter().take(4) {
        let dx = (f.position.x - bb.min.x).min(bb.max.x - f.position.x);
        let dy = (f.position.y - bb.min.y).min(bb.max.y - f.position.y);
        let d = to_mm(dx.max(dy));
        if d > CORNER_MAX_MM {
            a.findings.push(Finding {
                rule: "PLACE-MOUNT-HOLE".into(),
                refdes: f.refdes.clone(),
                message: format!(
                    "mounting hole {} is {d:.1} mm from the nearest corner (expected <= {CORNER_MAX_MM} mm); move it to a free corner",
                    f.refdes
                ),
            });
        }
    }
}

/// Two heat-generating parts (regulators, power switches, drivers; classified by library
/// component name) closer than this (centre to centre) share heat: flagged, not failed.
const HOT_SPACING_MM: f64 = 6.0;

fn thermal(p: &Project, a: &mut Analysis) {
    let hot: Vec<_> = p
        .pcb
        .footprints
        .values()
        .filter(|f| {
            let id = f.component_id.to_ascii_uppercase();
            ["LDO", "REG", "BUCK", "BOOST", "MOSFET", "DRIVER", "AMP"]
                .iter()
                .any(|k| id.contains(k))
        })
        .collect();
    for (i, x) in hot.iter().enumerate() {
        for y in &hot[i + 1..] {
            let d = x.position.dist(y.position) / 1_000_000.0;
            if d < HOT_SPACING_MM {
                a.findings.push(Finding {
                    rule: "PLACE-THERMAL-SPACING".into(),
                    refdes: x.refdes.clone(),
                    message: format!(
                        "heat-generating {} and {} are {d:.1} mm apart (< {HOT_SPACING_MM} mm); spread them or add copper area (heuristic: classified by component name)",
                        x.refdes, y.refdes
                    ),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_classes() {
        assert!(is_ground("GND") && is_ground("AGND") && !is_ground("3V3"));
        assert!(is_power("3V3") && is_power("+5V") && is_power("VCC") && !is_power("GND"));
        assert!(!is_power("SCL"));
    }

    #[test]
    fn prefix_roles() {
        assert_eq!(base_role("MH1"), Role::MountingHole);
        assert_eq!(base_role("J12"), Role::Connector);
        assert_eq!(base_role("U3"), Role::Ic);
        assert_eq!(base_role("Y1"), Role::Crystal);
        assert_eq!(base_role("R7"), Role::Passive);
        assert_eq!(base_role("SW2"), Role::Switch);
        assert!(Role::MountingHole.phase() < Role::Connector.phase());
        assert!(Role::Connector.phase() < Role::Ic.phase());
        assert!(Role::Ic.phase() < Role::DecouplingCapacitor.phase());
    }

    #[test]
    fn library_identity_comes_before_the_prefix() {
        let get = |id: &str| eak_core::builtin::get(id).unwrap();
        let role = |refdes: &str, id: &str| classify(refdes, Some(&get(id)));
        assert_eq!(role("U1", "ESP32-C3-MINI-1"), Role::AntennaModule);
        assert_eq!(role("D1", "LED_0603"), Role::Indicator);
        assert_eq!(role("D1", "D_SMA"), Role::Protection);
        assert_eq!(role("X1", "TERM_1x02_P5.08"), Role::Connector);
        assert_eq!(role("K1", "SW_Tactile_6x6_THT"), Role::Switch);
        assert_eq!(role("U2", "SHT40_DFN-4"), Role::Ic);
        // The antenna of the C3 module is its pad-free +Y end; a vertical header faces nowhere.
        let f = antenna(&get("ESP32-C3-MINI-1")).unwrap();
        assert_eq!((f.dir, f.edge_offset), (Point::new(0, 1), mm(8.55)));
        assert!(facing(Role::Connector, &get("CONN_1x04_P2.54"), 300_000).is_none());
    }

    #[test]
    fn only_parts_that_can_be_turned_wrongly_need_a_pin_1_mark() {
        let get = |id: &str| eak_core::builtin::get(id).unwrap();
        for (refdes, id) in [
            ("U1", "ATTINY85_SOIC-8"),
            ("J1", "CONN_1x02_P2.54"),
            ("D1", "D_SMA"),
            ("CR1", "D_SMA"),
            ("D2", "LED_0603"),
            ("Y1", "XTAL_3225"),
            ("C1", "CP_Elec_6.3x5.4"),
        ] {
            assert!(oriented(refdes, &get(id)), "{refdes} {id}");
        }
        for (refdes, id) in [
            ("R1", "R_0603"),
            ("C1", "C_0603"),
            ("Y1", "XTAL_HC-49US"),
            ("H1", "CONN_1x02_P2.54"),
        ] {
            assert!(!oriented(refdes, &get(id)), "{refdes} {id}");
        }

        // The word "polarised" in "non-polarised", and the KiCad name of a polarised land.
        let mut cap = get("C_0603");
        for name in ["Non-polarised capacitor", "Unpolarized capacitor"] {
            cap.name = name.into();
            assert!(!oriented("C1", &cap), "{name}");
        }
        cap.name = "Capacitor".into();
        cap.footprint.name = "CP_Radial_D5.0mm_P2.00mm".into();
        assert!(oriented("C1", &cap));

        // A three-pad solder jumper is copper, not a part.
        let mut jumper = get("ATTINY85_SOIC-8");
        jumper.category = "Jumper".into();
        jumper.footprint.pads.truncate(3);
        assert!(!oriented("JP1", &jumper));
        assert!(oriented("K1", &jumper));
    }

    #[test]
    fn capacitor_values_parse() {
        let near = |v: &str, f: f64| (farads(v).unwrap() / f - 1.0).abs() < 1e-9;
        assert!(near("100n", 1e-7) && near("4.7uF", 4.7e-6) && near("10u 16V", 1e-5));
        assert!(near("22pF", 2.2e-11) && farads("DNP").is_none() && farads("").is_none());
    }

    /// ICs with two supply pins, on opposite sides, and capacitors on one supply; the symbols stand in
    /// one row in the order given. All of it on the schematic too.
    fn supplied(parts: &[(&str, f64, f64)]) -> Project {
        let mut p = Project::new("supplied");
        let mut ic = eak_core::builtin::get("ATTINY85_SOIC-8").unwrap();
        ic.id = "TWO_SUPPLIES".into();
        for pin in &mut ic.symbol.pins {
            if ["1", "8"].contains(&pin.number.as_str()) {
                pin.electrical_type = PinType::PowerIn;
            }
        }
        let cap = eak_core::builtin::get("C_0603").unwrap();
        p.pcb.board.outline = [(0.0, 0.0), (60.0, 0.0), (60.0, 40.0), (0.0, 40.0)]
            .map(|(x, y)| Point::mm(x, y))
            .into();
        let sheet = p.schematic.sheets.keys().next().unwrap().clone();
        for (k, (refdes, x, y)) in parts.iter().enumerate() {
            let (def, nets) = match refdes.starts_with('U') {
                true => (&ic, vec![("1", "+3V3"), ("8", "+3V3"), ("4", "GND")]),
                false => (&cap, vec![("1", "+3V3"), ("2", "GND")]),
            };
            p.library.insert(def.id.clone(), def.clone());
            let symbol = eak_core::SymbolInstance {
                id: format!("sym-{refdes}"),
                sheet_id: sheet.clone(),
                component_id: def.id.clone(),
                refdes: refdes.to_string(),
                value: "100n".into(),
                position: Point::new(mm(50.8) * (k as i64 + 1), mm(50.8)),
                rotation: Rotation::R0,
                mirror: false,
                field_visibility: Default::default(),
                field_placement: Default::default(),
                tolerance_pct: None,
                pin_uses: Default::default(),
                converter_output: None,
            };
            for (pin, net) in &nets {
                let label = eak_core::NetLabel {
                    id: format!("lbl-{refdes}-{pin}"),
                    sheet_id: sheet.clone(),
                    name: net.to_string(),
                    position: p.pin_position(&symbol, pin).unwrap(),
                    kind: eak_core::LabelKind::Power,
                    scope: Default::default(),
                    power_style: None,
                    orientation: None,
                };
                p.schematic.labels.insert(label.id.clone(), label);
            }
            let fp = FootprintInstance {
                id: format!("fp-{refdes}"),
                symbol_id: symbol.id.clone(),
                component_id: def.id.clone(),
                refdes: refdes.to_string(),
                position: Point::mm(*x, *y),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: nets
                    .iter()
                    .map(|(pad, net)| (pad.to_string(), net.to_string()))
                    .collect(),
                locked: false,
            };
            p.schematic.symbols.insert(symbol.id.clone(), symbol);
            p.pcb.footprints.insert(fp.id.clone(), fp);
        }
        p
    }

    fn anchor(p: &Project, refdes: &str) -> String {
        let a = analyze(p);
        let snap = a.snaps.iter().find(|s| s.refdes == refdes).unwrap();
        assert_eq!(snap.role, Role::DecouplingCapacitor);
        format!("{}.{}", snap.anchor, snap.anchor_pad)
    }

    /// Regression: the supply pads were dealt out in turn, so a capacitor at pin 8 was measured to
    /// pin 1 on the other side of the part.
    #[test]
    fn a_capacitor_is_measured_to_the_supply_pad_it_stands_at() {
        // Pin 8 is on the right and pin 1 on the left.
        let p = supplied(&[("U1", 20.0, 20.0), ("C1", 25.0, 21.9), ("C2", 15.0, 21.9)]);
        assert_eq!(
            (anchor(&p, "C1"), anchor(&p, "C2")),
            ("U1.8".into(), "U1.1".into())
        );
        // Before a placement each pad still gets its own.
        let pl = plan(&p);
        let pads: BTreeSet<&str> = ["fp-C1", "fp-C2"]
            .map(|c| pl.anchors[c][0].pad.as_str())
            .into();
        assert_eq!(pads, ["1", "8"].into());
    }

    /// Regression: `SetServedPin` had no effect on `analyze_placement`.
    #[test]
    fn a_recorded_pin_decides_which_part_a_capacitor_serves() {
        let mut p = supplied(&[("U1", 20.0, 20.0), ("C1", 25.0, 21.9), ("U2", 45.0, 20.0)]);
        assert_eq!(anchor(&p, "C1"), "U1.8");
        let pin = eak_core::ServedPin {
            symbol_id: "sym-U2".into(),
            pin: "8".into(),
        };
        p.schematic.serves.insert("sym-C1".into(), pin);
        // The far pin of the far part, although two others are nearer.
        assert_eq!(anchor(&p, "C1"), "U2.8");
        assert_eq!(plan(&p).anchors["fp-C1"][0].footprint_id, "fp-U2");
        let rules: Vec<String> = analyze(&p).findings.into_iter().map(|f| f.rule).collect();
        assert!(
            rules.contains(&"PLACE-DECAP-DISTANCE".to_string()),
            "{rules:?}"
        );
    }

    #[test]
    fn empty_project_analyses_cleanly() {
        let a = analyze(&Project::new("t"));
        assert!(a.roles.is_empty() && a.findings.is_empty());
        assert!(!a.limitations.is_empty());
    }
}
