//! EAK-IR: the single canonical engineering representation of a project.
//!
//! Schematic, PCB, 3D, AI and manufacturing all read this one structure. It is only
//! mutated by `eak-runtime`'s command engine.

use crate::geom::{Nm, Point, Rotation};
use crate::library::{ComponentDef, PinType, SymbolPin};
use crate::requirements::RequirementSet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Current on-disk schema version. Bump together with a migration in `migrate.rs`.
pub const SCHEMA_VERSION: u32 = 18;

pub type Id = String;

/// Allocate a fresh stable object identifier with a type prefix (`sym_`, `wir_`, ...).
///
/// Inside [`with_id_script`] the identifier comes from the script's replay queue for that prefix
/// when it holds one, and every identifier handed out is recorded.
pub fn new_id(prefix: &str) -> Id {
    let scripted = ID_SCRIPT.with(|s| {
        let mut s = s.borrow_mut();
        let script = s.as_mut()?;
        let id = script
            .replay
            .get_mut(prefix)
            .and_then(std::collections::VecDeque::pop_front)
            .unwrap_or_else(|| random_id(prefix));
        script.issued.push(id.clone());
        Some(id)
    });
    scripted.unwrap_or_else(|| random_id(prefix))
}

fn random_id(prefix: &str) -> Id {
    let u = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}", &u[..16])
}

struct IdScript {
    replay: BTreeMap<String, std::collections::VecDeque<Id>>,
    issued: Vec<Id>,
}

thread_local! {
    static ID_SCRIPT: std::cell::RefCell<Option<IdScript>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with [`new_id`] replaying `replay` and recording what it hands out (ADR-0051).
///
/// A proposal is computed on a copy of the project and applied later through
/// `Engine::execute`. Re-running its commands would allocate new random ids, so a later step
/// that names an object an earlier step created (by the id the agent was shown) would miss
/// it. Replaying the ids recorded on the copy makes the re-run allocate the same ones. Ids
/// are taken in order per prefix (the part before the last `_`); a prefix with no recorded id
/// left gets a random one. Returns `f`'s result and every id handed out, in order. Scripts do
/// not nest: an inner call replaces the outer script until it returns.
pub fn with_id_script<T>(replay: &[Id], f: impl FnOnce() -> T) -> (T, Vec<Id>) {
    let mut queues: BTreeMap<String, std::collections::VecDeque<Id>> = BTreeMap::new();
    for id in replay {
        let prefix = id.rsplit_once('_').map_or("", |(p, _)| p);
        queues
            .entry(prefix.into())
            .or_default()
            .push_back(id.clone());
    }
    struct Restore(Option<IdScript>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            ID_SCRIPT.with(|s| *s.borrow_mut() = outer);
        }
    }
    let outer = ID_SCRIPT.with(|s| {
        s.borrow_mut().replace(IdScript {
            replay: queues,
            issued: vec![],
        })
    });
    let restore = Restore(outer);
    let out = f();
    let issued = ID_SCRIPT
        .with(|s| {
            s.borrow_mut()
                .as_mut()
                .map(|x| std::mem::take(&mut x.issued))
        })
        .unwrap_or_default();
    drop(restore);
    (out, issued)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub id: Id,
    pub name: String,
    /// Monotonic revision; every committed command increments it by one.
    pub revision: u64,
    /// Free-text requirement notes (`AddRequirement`).
    #[serde(default)]
    pub requirements: Vec<Requirement>,
    /// The structured requirement record (schema v9, ADR-0057; conflicts and the domain
    /// classification in v11, ADR-0060): values with unit, status,
    /// source, owner and timestamp. Omitted from the file when nothing is recorded.
    #[serde(default, skip_serializing_if = "RequirementSet::is_empty")]
    pub requirement_set: RequirementSet,
    /// Project-local copy of every component definition used (self-contained project).
    #[serde(default)]
    pub library: BTreeMap<String, ComponentDef>,
    pub schematic: Schematic,
    pub pcb: Pcb,
    pub constraints: Constraints,
    #[serde(default)]
    pub manufacturing: ManufacturingConfig,
    /// Free project properties (company, drawn by, ...) that title blocks can show (schema v3).
    /// Omitted from the file when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub id: Id,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Schematic {
    pub sheets: BTreeMap<Id, Sheet>,
    pub symbols: BTreeMap<Id, SymbolInstance>,
    pub wires: BTreeMap<Id, Wire>,
    pub labels: BTreeMap<Id, NetLabel>,
    /// Explicit no-connect markers on pins: (symbol id, pin number).
    #[serde(default)]
    pub no_connects: BTreeMap<Id, NoConnect>,
    /// Sheet drawings and text (schema v3). Never part of connectivity.
    #[serde(default)]
    pub graphics: BTreeMap<Id, SheetGraphic>,
    /// Buses (schema v3). A bus is not a conductor; members connect by name (ADR-0040).
    #[serde(default)]
    pub buses: BTreeMap<Id, Bus>,
    /// Bus entries joining a member wire to a bus (schema v3).
    #[serde(default)]
    pub bus_entries: BTreeMap<Id, BusEntry>,
    /// Object groups (schema v6, ADR-0045): sets of symbols, wires and net labels on one sheet
    /// that select and move together. Never part of connectivity.
    #[serde(default)]
    pub groups: BTreeMap<Id, SchematicGroup>,
    /// The pin each decoupling capacitor serves, by capacitor symbol id (ADR-0113). Drawing and
    /// placement follow it; it never changes connectivity. Omitted from the file when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub serves: BTreeMap<Id, ServedPin>,
}

/// A pin that a decoupling capacitor serves (ADR-0113).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServedPin {
    pub symbol_id: Id,
    /// Pin number.
    pub pin: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub id: Id,
    pub name: String,
    pub width: Nm,
    pub height: Nm,
    /// Border, zones and title block (schema v3). `None` = no drawing format (every v2 sheet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<DrawingFormat>,
    /// Place in the sheet order (ADR-0043): sheets list by `(order, id)`. Absent (0) in every
    /// file written before sheets could be reordered, so those keep their id order.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Where a title-block field takes its text from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum FieldSource {
    ProjectName,
    /// The project's committed revision number.
    ProjectRevision,
    SheetName,
    /// 1-based position of the sheet in the project's sheet order.
    SheetNumber,
    SheetCount,
    /// A value of [`Project::properties`]; empty when the property is not set.
    Property {
        key: String,
    },
    /// Fixed text.
    Text {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleBlockField {
    pub label: String,
    pub value: FieldSource,
}

/// A sheet's drawing format: border, reference zones and title block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingFormat {
    pub border: bool,
    /// Reference zones along the border: columns are numbered 1.., rows lettered A.. (0 = none).
    pub zone_columns: u8,
    pub zone_rows: u8,
    pub title_block: Vec<TitleBlockField>,
}

/// Width and height of a new sheet: A4, landscape.
pub const A4_LANDSCAPE: (Nm, Nm) = (297_000_000, 210_000_000);

/// Most reference-zone columns or rows a border may have.
pub const MAX_ZONES: u8 = 26;

impl DrawingFormat {
    /// Border with 6 x 4 zones and a title block of project name, sheet name, sheet n of m and
    /// revision.
    pub fn standard() -> DrawingFormat {
        let f = |label: &str, value| TitleBlockField {
            label: label.into(),
            value,
        };
        DrawingFormat {
            border: true,
            zone_columns: 6,
            zone_rows: 4,
            title_block: vec![
                f("Title", FieldSource::ProjectName),
                f("Sheet", FieldSource::SheetName),
                f("Sheet no.", FieldSource::SheetNumber),
                f("Sheets", FieldSource::SheetCount),
                f("Revision", FieldSource::ProjectRevision),
            ],
        }
    }

    /// Problems that make this format unusable; empty when it is valid.
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        if self.zone_columns > MAX_ZONES || self.zone_rows > MAX_ZONES {
            e.push(format!("at most {MAX_ZONES} zone columns and rows"));
        }
        if !self.border && (self.zone_columns > 0 || self.zone_rows > 0) {
            e.push("reference zones need a border".into());
        }
        for f in &self.title_block {
            if f.label.trim().is_empty() {
                e.push("title-block field label is empty".into());
            }
            if let FieldSource::Property { key } = &f.value {
                if key.trim().is_empty() {
                    e.push(format!(
                        "title-block field {} binds an empty property key",
                        f.label
                    ));
                }
            }
        }
        e
    }
}

/// A drawing or text placed on a sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetGraphic {
    pub id: Id,
    pub sheet_id: Id,
    pub graphic: crate::graphic::Graphic,
}

/// A bus: a named polyline that groups member nets (`D[0..7]`, `{SDA,SCL}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bus {
    pub id: Id,
    pub sheet_id: Id,
    pub name: String,
    pub points: Vec<Point>,
}

impl Bus {
    /// Whether `p` lies on the bus polyline (within `tol` nm).
    pub fn touches(&self, p: Point, tol: f64) -> bool {
        self.points
            .windows(2)
            .any(|w| crate::geom::point_segment_distance(p, w[0], w[1]) <= tol)
    }
}

/// A named set of schematic objects on one sheet that select and move together (schema v6,
/// ADR-0045). Members are symbol, wire and net-label ids; an object belongs to at most one
/// group. Grouping is an editing aid only: it never changes connectivity or any check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchematicGroup {
    pub id: Id,
    pub sheet_id: Id,
    pub name: String,
    /// Member ids, sorted, at least [`MIN_GROUP_MEMBERS`].
    pub members: Vec<Id>,
}

/// Fewest members a group has; a group that would drop below this is dissolved.
pub const MIN_GROUP_MEMBERS: usize = 2;

impl Schematic {
    /// Sheet of a groupable object (symbol, wire or net label), if `id` names one.
    pub fn groupable_sheet(&self, id: &str) -> Option<&Id> {
        self.symbols
            .get(id)
            .map(|s| &s.sheet_id)
            .or_else(|| self.wires.get(id).map(|w| &w.sheet_id))
            .or_else(|| self.labels.get(id).map(|l| &l.sheet_id))
    }

    /// The group `id` belongs to, if any.
    pub fn group_of(&self, id: &str) -> Option<&SchematicGroup> {
        self.groups
            .values()
            .find(|g| g.members.iter().any(|m| m == id))
    }

    /// Drop group members that no longer exist (deleted objects, deleted sheets) and dissolve
    /// groups left with fewer than [`MIN_GROUP_MEMBERS`]. Returns the dissolved groups' names.
    pub fn prune_groups(&mut self) -> Vec<String> {
        let mut dissolved = vec![];
        let ids: Vec<Id> = self.groups.keys().cloned().collect();
        for gid in ids {
            let mut g = self.groups.remove(&gid).expect("key listed above");
            g.members
                .retain(|m| self.groupable_sheet(m).is_some_and(|s| *s == g.sheet_id));
            if g.members.len() < MIN_GROUP_MEMBERS {
                dissolved.push(g.name);
            } else {
                self.groups.insert(gid, g);
            }
        }
        dissolved
    }
}

/// Tolerance for "point lies on a wire or bus" (schematic coordinates are grid-aligned).
pub const ON_SEGMENT_TOL_NM: f64 = 1_000.0;

/// Joins one member wire to a bus: `bus_point` lies on the bus, a wire attaches at `wire_point`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusEntry {
    pub id: Id,
    pub sheet_id: Id,
    pub bus_id: Id,
    pub bus_point: Point,
    pub wire_point: Point,
}

/// Most members a bus name may expand to.
pub const MAX_BUS_MEMBERS: usize = 1024;

/// Member net names of a bus name: `D[0..7]` (or `D[7..0]`) gives `D0`..`D7`; `{SDA,SCL}` or
/// `{SDA SCL}` lists them. `None` when the name is neither form, a range is larger than
/// [`MAX_BUS_MEMBERS`], or a member is empty or repeated.
pub fn bus_members(name: &str) -> Option<Vec<String>> {
    let name = name.trim();
    let members: Vec<String> =
        if let Some(inner) = name.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            inner
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        } else {
            let (prefix, rest) = name.split_once('[')?;
            let range = rest.strip_suffix(']')?;
            let (a, b) = range.split_once("..")?;
            let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            let (lo, hi) = (a.min(b), a.max(b));
            if prefix.trim().is_empty() || (hi - lo) as usize >= MAX_BUS_MEMBERS {
                return None;
            }
            (lo..=hi).map(|i| format!("{}{i}", prefix.trim())).collect()
        };
    let unique: std::collections::BTreeSet<&String> = members.iter().collect();
    if members.is_empty()
        || members.len() > MAX_BUS_MEMBERS
        || unique.len() != members.len()
        || members.iter().any(|m| m.contains(['[', ']', '{', '}']))
    {
        return None;
    }
    Some(members)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolInstance {
    pub id: Id,
    pub sheet_id: Id,
    pub component_id: String,
    pub refdes: String,
    pub value: String,
    pub position: Point,
    pub rotation: Rotation,
    /// Mirrored about the symbol's local Y axis (local X negated) before `rotation` is applied
    /// (ADR-0016). Absent in files written before mirroring existed, and omitted when false so
    /// unmirrored projects keep their exact on-disk form.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
    /// Per-field visibility that differs from [`SymbolField::visible_by_default`] (schema v3).
    /// Omitted from the file when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_visibility: BTreeMap<SymbolField, bool>,
    /// Fields a person moved off their automatic place (ADR-0084). Omitted from the file when
    /// empty; a field without an entry is placed clear of the symbol's own pins and wires.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub field_placement: BTreeMap<SymbolField, FieldPlacement>,
    /// Tolerance of the value in percent (schema v17, ADR-0130), written beside it on the sheet
    /// and in the parts list. Omitted from the file when not stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_pct: Option<f64>,
    /// How this circuit uses pins that can work more than one way, by pin number (schema v17,
    /// ADR-0130). Read it through [`SymbolInstance::pin_type`]. Omitted from the file when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pin_uses: BTreeMap<String, PinUse>,
    /// The output net of a converter, as a person declared it (schema v17, ADR-0130). Omitted from
    /// the file when nobody did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converter_output: Option<String>,
}

/// How one placed part uses a pin (ADR-0130).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinUse {
    Input,
    Output,
    Bidirectional,
    OpenDrain,
}

impl PinUse {
    /// Whether a pin of library type `pin` can work this way.
    pub fn possible(self, pin: PinType) -> bool {
        pin == PinType::Bidirectional || pin == self.pin_type()
    }

    /// The electrical type of a pin used this way.
    pub fn pin_type(self) -> PinType {
        match self {
            PinUse::Input => PinType::Input,
            PinUse::Output => PinType::Output,
            PinUse::Bidirectional => PinType::Bidirectional,
            PinUse::OpenDrain => PinType::OpenCollector,
        }
    }
}

/// Where a moved symbol field sits (ADR-0084): the middle of its baseline relative to the symbol
/// origin, in sheet axes. The offset turns and mirrors with the symbol; the text does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldPlacement {
    pub offset: Point,
    /// `R0` reads left to right, `R90` bottom to top. Omitted from the file when `R0`.
    #[serde(default, skip_serializing_if = "is_upright")]
    pub rotation: Rotation,
}

fn is_upright(r: &Rotation) -> bool {
    *r == Rotation::R0
}

/// A text field a placed symbol can show next to its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolField {
    Refdes,
    Value,
    /// The component's display name.
    Name,
    Footprint,
    Manufacturer,
    Mpn,
}

impl SymbolField {
    /// Reference designator and value are shown unless hidden; the others are hidden unless shown.
    pub fn visible_by_default(self) -> bool {
        matches!(self, SymbolField::Refdes | SymbolField::Value)
    }
}

impl SymbolInstance {
    /// The electrical type of a pin in this circuit: its declared use, else the library's type. A
    /// use the library no longer allows (the part was edited since) does not count.
    pub fn pin_type(&self, pin: &SymbolPin) -> PinType {
        match self.pin_uses.get(&pin.number) {
            Some(u) if u.possible(pin.electrical_type) => u.pin_type(),
            _ => pin.electrical_type,
        }
    }

    /// The value with its tolerance, as drawings and parts lists show it: `49.9 1%`.
    pub fn value_text(&self) -> String {
        crate::units::with_tolerance(&self.value, self.tolerance_pct)
    }

    /// Whether `field` is shown on the sheet.
    pub fn field_visible(&self, field: SymbolField) -> bool {
        self.field_visibility
            .get(&field)
            .copied()
            .unwrap_or_else(|| field.visible_by_default())
    }

    /// Sheet position of a point given in the symbol's local (library) coordinates.
    pub fn place(&self, local: Point) -> Point {
        let l = if self.mirror {
            Point::new(-local.x, local.y)
        } else {
            local
        };
        self.position.plus(self.rotation.apply(l))
    }
}

/// Axis of a symbol flip, in sheet coordinates through the symbol origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlipAxis {
    /// Left and right swap (sheet X mirrored).
    Horizontal,
    /// Top and bottom swap (sheet Y mirrored).
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: Id,
    pub sheet_id: Id,
    pub a: Point,
    pub b: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LabelKind {
    /// Ordinary net label.
    #[default]
    Net,
    /// Power port: names a supply net and draws it as a port. It is no source (ADR-0105).
    Power,
}

/// How far a net label (net port) reaches (ADR-0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetScope {
    /// Joins same-name labels on its own sheet only.
    Local,
    /// Joins same-name global, off-page and power labels on every sheet (the v2 behaviour).
    #[default]
    Global,
    /// Off-page connector: connects like a global label and is drawn as a page connector.
    OffPage,
}

impl NetScope {
    pub fn is_global(&self) -> bool {
        *self == NetScope::Global
    }
}

/// Symbol drawn for a power port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerStyle {
    Ground,
    /// Supply rail (bar or arrow).
    Rail,
    Chassis,
}

/// Direction a net label's name grows in, away from its connection point (ADR-0084). `Up` and
/// `Down` turn the text a quarter turn, so it reads bottom to top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelOrientation {
    Right,
    Left,
    Up,
    Down,
}

impl LabelOrientation {
    /// The orientation nearest to a direction (Y up); `None` for the zero vector.
    pub fn towards(d: Point) -> Option<LabelOrientation> {
        if d == Point::default() {
            return None;
        }
        Some(if d.x.abs() >= d.y.abs() {
            if d.x > 0 {
                LabelOrientation::Right
            } else {
                LabelOrientation::Left
            }
        } else if d.y > 0 {
            LabelOrientation::Up
        } else {
            LabelOrientation::Down
        })
    }
}

/// A net label, which is also the net port of schema v3 (scope and power style; ADR-0040).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetLabel {
    pub id: Id,
    pub sheet_id: Id,
    pub name: String,
    pub position: Point,
    #[serde(default)]
    pub kind: LabelKind,
    /// Omitted from the file when global (the v2 behaviour).
    #[serde(default, skip_serializing_if = "NetScope::is_global")]
    pub scope: NetScope,
    /// Drawing style of a power port; `None` lets the renderer choose. Omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_style: Option<PowerStyle>,
    /// Direction the name of a net label grows in (ADR-0084); `None` lets the renderer choose.
    /// Omitted when unset. A power port is drawn by its glyph and ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<LabelOrientation>,
}

/// Net ports are net labels: one collection names nets (ADR-0040).
pub type NetPort = NetLabel;

impl NetLabel {
    /// Whether this label joins same-name labels on other sheets: global and off-page labels,
    /// and every power port (power flags are global).
    pub fn connects_globally(&self) -> bool {
        self.kind == LabelKind::Power || self.scope != NetScope::Local
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoConnect {
    pub id: Id,
    pub symbol_id: Id,
    pub pin: String,
}

/// One copper layer. `Inner(n)` is the n-th inner layer counted from the top (1-based), so a
/// 4-layer board has `Top, Inner(1), Inner(2), Bottom`. Stack order is defined by the position
/// in [`Stackup::layers`], not by the derived `Ord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopperLayer {
    Top,
    Inner(u8),
    Bottom,
}

impl CopperLayer {
    /// The two outer layers (a 2-layer board's whole stack).
    pub const OUTER: [CopperLayer; 2] = [CopperLayer::Top, CopperLayer::Bottom];
    pub fn is_outer(self) -> bool {
        !matches!(self, CopperLayer::Inner(_))
    }
    /// KiCad-style display name: `F.Cu`, `In1.Cu`, `B.Cu`.
    pub fn name(self) -> String {
        match self {
            CopperLayer::Top => "F.Cu".into(),
            CopperLayer::Inner(n) => format!("In{n}.Cu"),
            CopperLayer::Bottom => "B.Cu".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Top,
    Bottom,
}

impl Side {
    pub fn copper(self) -> CopperLayer {
        match self {
            Side::Top => CopperLayer::Top,
            Side::Bottom => CopperLayer::Bottom,
        }
    }

    pub fn other(self) -> Side {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

/// Copper foil thickness per ounce of weight (1 oz/ft² ≈ 34.8 µm).
pub const COPPER_UM_PER_OZ: f64 = 34.8;
/// Nominal relative permittivity assumed for FR-4 when none is given (v1 files, default).
pub const FR4_ER: f64 = 4.5;
/// Allowed mismatch between the per-layer build-up and the declared finished thickness
/// (the usual ±10 % fabrication tolerance).
pub const STACKUP_THICKNESS_TOLERANCE: f64 = 0.10;

/// What a copper layer is used for. A plane layer is a (mostly) solid power or ground pour;
/// a signal layer carries routing. Both can hold tracks, vias and zones, but DRC treats a
/// plane without a zone as a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    #[default]
    Signal,
    Plane,
}

/// How a dielectric layer is made (ADR-0082). A core arrives cured with copper on both faces; a
/// prepreg is laid up between cores and foils and flows when pressed, so its finished thickness
/// depends on the copper around it. Cores and prepregs alternate through a real build-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DielectricType {
    Core,
    Prepreg,
}

/// One copper layer of the build-up and the dielectric beneath it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StackupLayer {
    pub layer: CopperLayer,
    /// Signal or plane (absent in older files = signal).
    #[serde(default)]
    pub kind: LayerKind,
    /// Copper weight in ounces per square foot (drives IPC trace-width sizing).
    pub copper_oz: f64,
    /// Dielectric thickness between this copper layer and the next one, in µm.
    /// Zero for the last (bottom) layer.
    pub dielectric_after_um: u32,
    /// Relative permittivity of that dielectric.
    pub er: f64,
    /// Core or prepreg (ADR-0082). `None` = not recorded (older files); omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dielectric_type: Option<DielectricType>,
}

/// Most copper layers the editor and the Gerber writer support.
pub const MAX_COPPER_LAYERS: usize = 16;

/// Smallest share of its template thickness a dielectric may be squeezed to when user-edited gaps
/// are kept through a layer-count change; below it the edited gaps do not fit.
const MIN_GAP_SQUEEZE: f64 = 0.6;

/// Share of the board thickness the build-up may be off by before the unedited gaps are scaled to
/// make up for kept ones: half the fabrication tolerance.
const KEPT_GAP_DRIFT: f64 = STACKUP_THICKNESS_TOLERANCE / 2.0;

/// Plane positions (0 = top copper) of the `n`-layer template (ADR-0082). Every template is
/// symmetric about the centre and every inner signal layer lies between two planes, one of them
/// adjacent; the outer signal layers are microstrip over the plane next to them. A 2-layer board
/// has no plane layer.
fn template_planes(n: usize) -> &'static [usize] {
    match n {
        4 => &[1, 2],
        6 => &[1, 4],
        8 => &[1, 3, 4, 6],
        10 => &[1, 4, 5, 8],
        12 => &[1, 4, 7, 10],
        14 => &[1, 4, 6, 7, 9, 12],
        16 => &[1, 4, 6, 9, 11, 14],
        _ => &[],
    }
}

/// Dielectric gaps (µm) of the `n`-layer template when `budget_um` of dielectric is left by the
/// copper. The outer prepregs and the gaps beside a plane take nominal thicknesses (stated for a
/// 1.6 mm board, scaled with the budget, to 5 µm); the rest goes to the gaps between two signal
/// layers, where more distance means less crosstalk, or to the centre core if there are none.
fn template_gaps(n: usize, budget_um: f64) -> Vec<u32> {
    let n = n.max(2);
    let (outer, near) = match n {
        4 => (210.0, 0.0),
        6 => (200.0, 360.0),
        8 => (120.0, 200.0),
        10 => (120.0, 150.0),
        12 => (110.0, 110.0),
        14 => (90.0, 90.0),
        16 => (75.0, 75.0),
        _ => (0.0, 0.0),
    };
    // What the default copper (1 oz outer, 0.5 oz inner) leaves of 1.6 mm.
    let nominal_um = 1_600.0 - n as f64 / 2.0 * COPPER_UM_PER_OZ - COPPER_UM_PER_OZ;
    let scaled = |um: f64| (um * budget_um / nominal_um / 5.0).round() * 5.0;
    let planes = template_planes(n);
    let mut fill: Vec<usize> = (0..n - 1)
        .filter(|i| !planes.contains(i) && !planes.contains(&(i + 1)))
        .collect();
    if fill.is_empty() {
        fill.push((n - 2) / 2);
    }
    let mut gaps: Vec<f64> = (0..n - 1)
        .map(|i| match i {
            i if fill.contains(&i) => 0.0,
            i if i == 0 || i == n - 2 => scaled(outer),
            // Cores thinner than the prepregs: centred, these layers would need a 50 ohm track
            // wider than the centred stripline model covers.
            1 | 5 if n == 8 => scaled(150.0),
            _ => scaled(near),
        })
        .collect();
    let each = (budget_um - gaps.iter().sum::<f64>()) / fill.len() as f64;
    for i in fill {
        gaps[i] = each;
    }
    gaps.iter().map(|g| g.round().max(0.0) as u32).collect()
}

/// Core or prepreg below layer `i` of an `n`-layer foil build: the outer copper is foil on
/// prepreg and cores alternate with prepregs inside; a 2-layer board is one core.
fn template_dielectric(n: usize, i: usize) -> Option<DielectricType> {
    match i {
        i if i + 1 >= n => None,
        _ if n == 2 => Some(DielectricType::Core),
        i if i.is_multiple_of(2) => Some(DielectricType::Prepreg),
        _ => Some(DielectricType::Core),
    }
}

/// Board build-up, ordered top to bottom: one entry per copper layer. The layer count and
/// every copper weight come from `layers`; there is no separate summary field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stackup {
    pub layers: Vec<StackupLayer>,
    /// Declared finished board thickness (what is ordered from the fab).
    pub board_thickness: Nm,
    /// Dielectric material name.
    pub dielectric: String,
}

impl Stackup {
    /// A two-layer board of `board_thickness` with `copper_oz` on both sides; the core
    /// thickness is whatever the copper leaves of the finished thickness.
    pub fn two_layer(board_thickness: Nm, copper_oz: f64, dielectric: &str, er: f64) -> Stackup {
        Stackup::multilayer(2, board_thickness, copper_oz, copper_oz, dielectric, er)
    }

    /// The build-up an engineer would order for `n` copper layers (ADR-0082): 1 oz finished outer
    /// and 0.5 oz inner copper, symmetric, a reference plane next to every signal layer (from 4
    /// layers up), cores and prepregs alternating. The thicknesses are nominal, not a
    /// fabricator's verified stack: the fabricator's own build-up is authoritative.
    pub fn template(n: usize, board_thickness: Nm, dielectric: &str, er: f64) -> Stackup {
        let mut s = Stackup::multilayer(n, board_thickness, 1.0, 0.5, dielectric, er);
        let n = s.layers.len();
        let gaps = template_gaps(n, s.dielectric_budget_um());
        let planes = template_planes(n);
        for (i, l) in s.layers.iter_mut().enumerate() {
            l.kind = if planes.contains(&i) {
                LayerKind::Plane
            } else {
                LayerKind::Signal
            };
            l.dielectric_after_um = gaps.get(i).copied().unwrap_or(0);
            l.dielectric_type = template_dielectric(n, i);
        }
        s
    }

    /// Finished thickness less the copper: what the dielectrics must add up to, in µm.
    fn dielectric_budget_um(&self) -> f64 {
        let copper: f64 = self.layers.iter().map(|l| l.copper_oz).sum();
        self.board_thickness as f64 / 1000.0 - copper * COPPER_UM_PER_OZ
    }

    /// This stackup changed to `n` layers and `board_thickness` without losing edits, with notes
    /// on what could not be kept (ADR-0082). New inner layers go in above the bottom layer and
    /// removed ones are taken from there, so a layer that stays keeps its name.
    ///
    /// A layer that stays keeps its copper weight and permittivity. It keeps its kind when that
    /// was changed from the template's or the layer is `in_use` (carries copper), and its
    /// dielectric thickness when that was edited; everything else follows the `n`-layer template.
    /// The dielectric above the bottom layer stays above the bottom layer.
    pub fn with_layer_count(
        &self,
        n: usize,
        board_thickness: Nm,
        in_use: &[CopperLayer],
    ) -> (Stackup, Vec<String>) {
        let er = self.layers.first().map_or(FR4_ER, |l| l.er);
        let mut s = Stackup::template(n, board_thickness, &self.dielectric, er);
        let was = Stackup::template(self.layers.len(), self.board_thickness, "", er);
        for l in &mut s.layers {
            let Some(i) = self.index_of(l.layer) else {
                continue;
            };
            let old = &self.layers[i];
            l.copper_oz = old.copper_oz;
            if old.kind != was.layers[i].kind || in_use.contains(&l.layer) {
                l.kind = old.kind;
            }
        }
        let (n, m) = (s.layers.len(), self.layers.len());
        let budget = s.dielectric_budget_um();
        let base = template_gaps(n, budget);
        let mut kept: Vec<Option<u32>> = vec![None; n - 1];
        // The only dielectric of a 2-layer board follows from its thickness: never an edit.
        if n > 2 && m > 2 {
            let old_budget = self.dielectric_budget_um();
            let old_base = template_gaps(m, old_budget);
            let even = old_budget / (m - 1) as f64;
            for (i, slot) in kept.iter_mut().enumerate() {
                let j = match i {
                    i if i == n - 2 => m - 2,
                    i if i < m - 2 => i,
                    _ => continue,
                };
                let old = &self.layers[j];
                s.layers[i].er = old.er;
                if old.dielectric_type.is_some() && old.dielectric_type != template_dielectric(m, j)
                {
                    s.layers[i].dielectric_type = old.dielectric_type;
                }
                // Unedited: the template's gap, or the even split older versions gave.
                let differs = |from: f64| {
                    (f64::from(old.dielectric_after_um) - from).abs() > (from * 0.03).max(5.0)
                };
                if differs(f64::from(old_base[j])) && differs(even) {
                    *slot = Some(old.dielectric_after_um);
                }
            }
        }
        let mut notes = Vec::new();
        let mut gaps = base.clone();
        if kept.iter().any(Option::is_some) {
            let fixed: f64 = kept.iter().flatten().map(|g| f64::from(*g)).sum();
            let free: f64 = base
                .iter()
                .zip(&kept)
                .filter(|(_, k)| k.is_none())
                .map(|(g, _)| f64::from(*g))
                .sum();
            let declared_um = board_thickness as f64 / 1000.0;
            let drift = (budget - fixed - free).abs();
            let scale = if drift <= declared_um * KEPT_GAP_DRIFT {
                1.0
            } else {
                (budget - fixed) / free.max(1.0)
            };
            let fits = if free > 0.0 {
                scale >= MIN_GAP_SQUEEZE
            } else {
                drift <= declared_um * STACKUP_THICKNESS_TOLERANCE
            };
            if fits {
                for (g, k) in gaps.iter_mut().zip(&kept) {
                    *g = k.unwrap_or_else(|| (f64::from(*g) * scale).round() as u32);
                }
            } else {
                notes.push(format!(
                    "the edited dielectric thicknesses do not fit {n} layers in {:.2} mm, so the template's are used",
                    declared_um / 1000.0
                ));
            }
        }
        for (l, g) in s.layers.iter_mut().zip(&gaps) {
            l.dielectric_after_um = *g;
        }
        (s, notes)
    }

    /// An `n`-layer board (`n` even, 2..=[`MAX_COPPER_LAYERS`]) with even spacing. Copper is
    /// `outer_oz` on the two outer layers and `inner_oz` inside; the dielectric between adjacent
    /// copper layers is the same everywhere (whatever the copper leaves of `board_thickness`,
    /// split evenly). The first and last inner layers are planes (ground and power), any others
    /// are signal. This is a plain construction, not a build-up to order: see
    /// [`Stackup::template`]. Callers pass it to `SetStackup`, which validates it.
    pub fn multilayer(
        n: usize,
        board_thickness: Nm,
        outer_oz: f64,
        inner_oz: f64,
        dielectric: &str,
        er: f64,
    ) -> Stackup {
        let n = n.max(2);
        let copper_um: f64 = (0..n)
            .map(|i| {
                let oz = if i == 0 || i == n - 1 {
                    outer_oz
                } else {
                    inner_oz
                };
                oz * COPPER_UM_PER_OZ
            })
            .sum();
        let gaps = (n - 1) as f64;
        let gap_um = ((board_thickness as f64 / 1000.0 - copper_um) / gaps)
            .round()
            .max(0.0) as u32;
        let layers = (0..n)
            .map(|i| {
                let (layer, oz, kind) = if i == 0 {
                    (CopperLayer::Top, outer_oz, LayerKind::Signal)
                } else if i == n - 1 {
                    (CopperLayer::Bottom, outer_oz, LayerKind::Signal)
                } else {
                    let kind = if i == 1 || i == n - 2 {
                        LayerKind::Plane
                    } else {
                        LayerKind::Signal
                    };
                    (CopperLayer::Inner(i as u8), inner_oz, kind)
                };
                StackupLayer {
                    layer,
                    kind,
                    copper_oz: oz,
                    dielectric_after_um: if i == n - 1 { 0 } else { gap_um },
                    er,
                    dielectric_type: None,
                }
            })
            .collect();
        Stackup {
            layers,
            board_thickness,
            dielectric: dielectric.into(),
        }
    }

    pub fn copper_layers(&self) -> usize {
        self.layers.len()
    }

    /// The copper layers, top to bottom.
    pub fn layer_ids(&self) -> Vec<CopperLayer> {
        self.layers.iter().map(|l| l.layer).collect()
    }

    /// Position of `layer` in the stack (0 = top), or `None` if the stackup lacks it.
    pub fn index_of(&self, layer: CopperLayer) -> Option<usize> {
        self.layers.iter().position(|l| l.layer == layer)
    }

    pub fn contains(&self, layer: CopperLayer) -> bool {
        self.index_of(layer).is_some()
    }

    /// Signal or plane, or `None` if the stackup lacks the layer.
    pub fn kind_of(&self, layer: CopperLayer) -> Option<LayerKind> {
        self.layers
            .iter()
            .find(|l| l.layer == layer)
            .map(|l| l.kind)
    }

    /// Every copper layer from `a` to `b` inclusive, in stack order (`a`/`b` in either order);
    /// empty if either is not in the stackup.
    pub fn layers_between(&self, a: CopperLayer, b: CopperLayer) -> Vec<CopperLayer> {
        match (self.index_of(a), self.index_of(b)) {
            (Some(i), Some(j)) => self.layers[i.min(j)..=i.max(j)]
                .iter()
                .map(|l| l.layer)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Copper weight of `layer`, or `None` if the stackup does not contain it.
    pub fn copper_oz(&self, layer: CopperLayer) -> Option<f64> {
        self.layers
            .iter()
            .find(|l| l.layer == layer)
            .map(|l| l.copper_oz)
    }

    /// Problems that make this stackup unusable; empty when it is valid.
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        let n = self.layers.len();
        if !(2..=MAX_COPPER_LAYERS).contains(&n) || !n.is_multiple_of(2) {
            e.push(format!(
                "copper layer count must be even and between 2 and {MAX_COPPER_LAYERS}, got {n}"
            ));
        } else {
            let want: Vec<CopperLayer> = (0..n)
                .map(|i| match i {
                    0 => CopperLayer::Top,
                    i if i == n - 1 => CopperLayer::Bottom,
                    i => CopperLayer::Inner(i as u8),
                })
                .collect();
            if self.layer_ids() != want {
                e.push(format!(
                    "layers must be listed top to bottom as F.Cu, In1.Cu … In{}.Cu, B.Cu, got {:?}",
                    n.saturating_sub(2),
                    self.layer_ids()
                ));
            }
        }
        if self
            .layers
            .first()
            .is_some_and(|l| l.kind == LayerKind::Plane)
            || self
                .layers
                .last()
                .is_some_and(|l| l.kind == LayerKind::Plane)
        {
            e.push("the outer layers carry components and cannot be plane layers".into());
        }
        if self.board_thickness <= 0 {
            e.push("board thickness must be positive".into());
        }
        let last = self.layers.len().saturating_sub(1);
        let mut total_um = 0.0;
        for (i, l) in self.layers.iter().enumerate() {
            if !(l.copper_oz.is_finite() && l.copper_oz > 0.0) {
                e.push(format!("{} copper weight must be positive", l.layer.name()));
            }
            if !(l.er.is_finite() && l.er >= 1.0) {
                e.push(format!("{} dielectric er must be ≥ 1", l.layer.name()));
            }
            if i == last && l.dielectric_after_um != 0 {
                e.push("the last copper layer has no dielectric after it".into());
            }
            if i < last && l.dielectric_after_um == 0 {
                e.push(format!(
                    "{} dielectric thickness must be positive",
                    l.layer.name()
                ));
            }
            total_um += l.copper_oz * COPPER_UM_PER_OZ + f64::from(l.dielectric_after_um);
        }
        let declared_um = self.board_thickness as f64 / 1000.0;
        if self.board_thickness > 0
            && ((total_um - declared_um).abs() > declared_um * STACKUP_THICKNESS_TOLERANCE)
        {
            e.push(format!(
                "layer build-up totals {total_um:.0} µm but the declared board thickness is {declared_um:.0} µm (more than ±{:.0} % apart)",
                STACKUP_THICKNESS_TOLERANCE * 100.0
            ));
        }
        e
    }
}

impl Default for Stackup {
    /// 2-layer, 1.6 mm FR-4, 1 oz copper on both sides.
    fn default() -> Self {
        Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Board {
    /// Closed outline polygon (counter-clockwise preferred). Empty = no outline yet.
    pub outline: Vec<Point>,
    pub stackup: Stackup,
    /// Arc edges of the outline (schema v4, ADR-0042); every other edge is straight. Omitted
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline_arcs: Vec<crate::pcb_objects::OutlineArc>,
}

impl Board {
    /// The outline with its arc edges flattened (chord error ≤ 10 µm): the board shape that DRC,
    /// the zone fill and the edge checks use. Equal to `outline` when no edge is an arc.
    pub fn outline_path(&self) -> Vec<Point> {
        crate::pcb_objects::flatten_outline(&self.outline, &self.outline_arcs)
    }

    /// Sweep of outline edge `edge`, if it is an arc.
    pub fn edge_sweep(&self, edge: usize) -> Option<f64> {
        self.outline_arcs
            .iter()
            .find(|a| a.edge == edge)
            .map(|a| a.sweep_deg)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintInstance {
    pub id: Id,
    /// Schematic symbol this footprint realises (cross-probe identity).
    pub symbol_id: Id,
    pub component_id: String,
    pub refdes: String,
    pub position: Point,
    pub rotation: Rotation,
    pub side: Side,
    /// pad number -> net name, set by schematic-to-PCB synchronisation.
    #[serde(default)]
    pub pad_nets: BTreeMap<String, String>,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub layer: CopperLayer,
    pub width: Nm,
    pub a: Point,
    pub b: Point,
    pub net: String,
    /// Arc track (schema v4, ADR-0042): the track runs from `a` to `b` along a circular arc of
    /// this sweep in degrees, positive counter-clockwise. `None` = straight; omitted when straight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arc_deg: Option<f64>,
}

impl Track {
    /// Centre line: `[a, b]` for a straight track, the flattened arc (chord error ≤ 10 µm) for
    /// an arc track.
    pub fn path(&self) -> Vec<Point> {
        match self.arc_deg {
            Some(s) => crate::pcb_objects::arc_points(
                self.a,
                self.b,
                s,
                crate::pcb_objects::ARC_FLATTEN_ERR_NM,
            ),
            None => vec![self.a, self.b],
        }
    }

    /// Centre-line length in nanometres (the true arc length for an arc track).
    pub fn length(&self) -> f64 {
        match self.arc_deg {
            Some(s) => crate::pcb_objects::arc_length(self.a, self.b, s),
            None => self.a.dist(self.b),
        }
    }
}

fn via_top() -> CopperLayer {
    CopperLayer::Top
}
fn via_bottom() -> CopperLayer {
    CopperLayer::Bottom
}

/// How far a via reaches through the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViaKind {
    /// Top to bottom.
    Through,
    /// From one outer layer to an inner layer.
    Blind,
    /// Between two inner layers; not visible from outside the board.
    Buried,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Via {
    pub id: Id,
    pub position: Point,
    pub drill: Nm,
    pub diameter: Nm,
    pub net: String,
    /// First copper layer of the barrel (absent in older files = top).
    #[serde(default = "via_top")]
    pub from: CopperLayer,
    /// Last copper layer of the barrel (absent in older files = bottom).
    #[serde(default = "via_bottom")]
    pub to: CopperLayer,
}

impl Via {
    pub fn kind(&self) -> ViaKind {
        match (self.from.is_outer(), self.to.is_outer()) {
            (true, true) => ViaKind::Through,
            (false, false) => ViaKind::Buried,
            _ => ViaKind::Blind,
        }
    }

    /// Copper layers the barrel touches in `stackup` (pads and connections exist on each).
    pub fn layers(&self, stackup: &Stackup) -> Vec<CopperLayer> {
        stackup.layers_between(self.from, self.to)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub id: Id,
    pub layer: CopperLayer,
    pub net: String,
    pub outline: Vec<Point>,
    /// Clearance kept from copper of other nets.
    pub clearance: Nm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Pcb {
    pub board: Board,
    pub footprints: BTreeMap<Id, FootprintInstance>,
    pub tracks: BTreeMap<Id, Track>,
    pub vias: BTreeMap<Id, Via>,
    pub zones: BTreeMap<Id, Zone>,
    /// Keep-out and constraint regions (schema v4, ADR-0042).
    #[serde(default)]
    pub regions: BTreeMap<Id, crate::pcb_objects::Region>,
    /// The floorplan: which sheets' parts go where (schema v18, ADR-0132).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub floor_zones: BTreeMap<Id, crate::pcb_objects::FloorZone>,
    /// Text on silk or documentation layers (schema v4).
    #[serde(default)]
    pub texts: BTreeMap<Id, crate::pcb_objects::PcbText>,
    /// Linear dimensions on silk or documentation layers (schema v4).
    #[serde(default)]
    pub dimensions: BTreeMap<Id, crate::pcb_objects::PcbDimension>,
    /// Holes milled through the board (schema v4).
    #[serde(default)]
    pub cutouts: BTreeMap<Id, crate::pcb_objects::Cutout>,
    /// Interactive-router options saved with the board (schema v5, ADR-0044).
    #[serde(default)]
    pub routing: RoutingOptions,
}

/// Corner style of an interactively routed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BendMode {
    /// Horizontal, vertical and 45-degree segments.
    #[default]
    Diagonal45,
    /// Horizontal and vertical segments only.
    Orthogonal90,
}

/// How the interactive router treats other-net copper in the way of the direct path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictMode {
    /// Go around obstacles (local A* walkaround), else stop before them.
    #[default]
    Walkaround,
    /// Stop before the first obstacle (no walkaround).
    Block,
    /// Push (shove) other-net tracks out of the direct path, keeping their ends and every
    /// clearance; when that is not possible, walk around as in `Walkaround`.
    Push,
}

/// A via size chosen for a layer switch (a preset or the net class).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaSize {
    pub drill: Nm,
    pub diameter: Nm,
}

/// The route tool's options as the user last set them (schema v5, ADR-0044). They change
/// only through `SetRoutingOptions`; the router itself takes them per request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingOptions {
    #[serde(default)]
    pub bend: BendMode,
    #[serde(default)]
    pub conflict: ConflictMode,
    /// Track width for new routes; `None` uses the net-class width.
    #[serde(default)]
    pub width: Option<Nm>,
    /// Via for layer switches; `None` uses the net-class via.
    #[serde(default)]
    pub via: Option<ViaSize>,
    /// Delete the redundant track chain a finished route makes into a loop.
    #[serde(default = "yes")]
    pub remove_loops: bool,
}

fn yes() -> bool {
    true
}

impl Default for RoutingOptions {
    fn default() -> Self {
        RoutingOptions {
            bend: BendMode::default(),
            conflict: ConflictMode::default(),
            width: None,
            via: None,
            remove_loops: true,
        }
    }
}

impl RoutingOptions {
    /// Why these options cannot be saved, if they are invalid.
    pub fn problem(&self) -> Option<String> {
        if self.width.is_some_and(|w| w <= 0) {
            return Some("route width must be positive".into());
        }
        if let Some(v) = self.via {
            if v.drill <= 0 || v.diameter <= v.drill {
                return Some("the via diameter must be larger than its positive drill".into());
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetClass {
    pub name: String,
    pub track_width: Nm,
    pub clearance: Nm,
    pub via_drill: Nm,
    pub via_diameter: Nm,
    #[serde(default)]
    pub nets: Vec<String>,
    /// Single-ended target impedance (ohm) of the class (schema v8, ADR-0055); `None` = no
    /// impedance requirement declared, so impedance checks are UNKNOWN, never a pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_z0_ohm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Constraints {
    pub min_track_width: Nm,
    pub min_clearance: Nm,
    pub min_drill: Nm,
    pub min_annular_ring: Nm,
    pub board_edge_clearance: Nm,
    pub default_class: NetClass,
    #[serde(default)]
    pub net_classes: Vec<NetClass>,
    /// Declared continuous current per net (A) – drives IPC-2221 width checks.
    #[serde(default)]
    pub net_currents_a: BTreeMap<String, f64>,
    /// Declared current of single pins (schema v15, ADR-0127), by symbol id and pin number: what a
    /// load draws or a source delivers there. The copper of a net is judged by these where they are
    /// known, and by the total of the net where they are not.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pin_currents: BTreeMap<Id, BTreeMap<String, PinCurrent>>,
    /// Declared peak working voltage per net (V) – drives voltage clearance checks.
    #[serde(default)]
    pub net_voltages_v: BTreeMap<String, f64>,
    /// Allowed conductor temperature rise for current sizing (°C).
    pub temp_rise_c: f64,
    /// Maximum component height above board (enclosure constraint), if any.
    #[serde(default)]
    pub max_component_height: Option<Nm>,
    /// Per-rule enable flag and severity override, by rule id (schema v7, ADR-0046 / AD-8).
    /// A rule without an entry runs with its default severity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, RuleConfig>,
    /// Object-class x object-class minimum clearances (schema v7, Phase 1 C5). One entry per
    /// unordered pair; DRC applies the larger of a cell and the other clearance rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clearance_matrix: Vec<ClearanceCell>,
    /// Minimum clearance between two named nets (schema v7, Phase 1 C5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub net_pair_rules: Vec<NetPairRule>,
    /// Declared differential pairs (schema v8, ADR-0055).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff_pairs: Vec<DiffPairRule>,
    /// Nets whose tracks have to be equally long, such as a memory bus (schema v14, ADR-0099).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub length_groups: Vec<LengthGroupRule>,
    /// Via layer spans allowed besides through vias (schema v8, ADR-0055); empty = through vias
    /// only. The autorouter, `AddVia` and DRC-033 all keep to them (ADR-0070).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via_spans: Vec<ViaSpanRule>,
    /// Engineering-check inputs (schema v8, ADR-0055), set together by `SetEngineeringInputs`.
    /// Absent = not declared: a check that needs one reports UNKNOWN or BLOCKED, never a pass.
    /// Ambient temperature (°C) for thermal and junction estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient_temp_c: Option<f64>,
    /// Via barrel plating thickness (µm) for via current capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_plating_um: Option<f64>,
    /// Largest allowed voltage drop per net (V).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub net_max_drop_v: BTreeMap<String, f64>,
    /// Declared power dissipation per part (W), by reference designator.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub part_dissipation_w: BTreeMap<String, f64>,
    /// Insulation coordination basis for creepage and clearance checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insulation: Option<Insulation>,
    /// Enclosure limits for mechanical checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enclosure: Option<Enclosure>,
    /// Largest distance from a declared high-speed layer change to the return via joining its
    /// reference planes (schema v10, ADR-0059; DRC-030).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_via_max_distance: Option<Nm>,
    /// Narrowest allowed neck of a plane zone's fill (schema v10, ADR-0059; DRC-031).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plane_min_neck_width: Option<Nm>,
    /// Share of an area, in percent, that courtyards may take before it counts as full in the area
    /// budget (schema v18, ADR-0132); absent = EAK's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub courtyard_fill_limit_pct: Option<f64>,
    /// Circuits kept apart by insulation, by name (ADR-0110). Nets named here are assigned; the
    /// checks follow ordinary parts from them to the rest of each circuit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isolation_domains: Vec<IsolationDomain>,
    /// The insulation each pair of domains needs (ADR-0110), one entry per pair, `a < b`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isolation_barriers: Vec<IsolationBarrier>,
}

/// Which way the current of a pin runs, seen from the net.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinFlow {
    /// The pin draws the current from the net: a load.
    #[default]
    Sink,
    /// The pin delivers it to the net: a supply.
    Source,
}

/// Highest continuous current of one pin (schema v15, ADR-0127). Zero says that the pin only senses.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PinCurrent {
    pub amps: f64,
    #[serde(default)]
    pub flow: PinFlow,
}

/// Report severity a rule override may set (EasyEDA's ladder maps onto it: Fatal and Error
/// -> `Error`, Note -> `Info`; Ignore is `enabled: false`). Mirrors `eak_validation::Severity`,
/// which eak-core cannot depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSeverity {
    Info,
    Warning,
    Error,
}

/// Rule families and how many rules each declares (`ERC-001` .. `ERC-021`, ...). Kept equal to
/// the checks' rule tables by an eak-validation test, so the engine can refuse a configuration for
/// a rule that does not exist.
pub const RULE_FAMILIES: [(&str, u32); 5] = [
    ("ERC", 36),
    ("DRC", 48),
    ("DFM", 12),
    ("MECH", 5),
    ("SRC", 12),
];

/// Numbers inside a family that no check declares yet.
pub const RESERVED_RULES: [&str; 0] = [];

/// Whether some check declares `id` (see [`RULE_FAMILIES`]).
pub fn known_rule_id(id: &str) -> bool {
    let Some((family, n)) = id.split_once('-') else {
        return false;
    };
    let Some(&(_, count)) = RULE_FAMILIES.iter().find(|(f, _)| *f == family) else {
        return false;
    };
    n.len() == 3
        && !RESERVED_RULES.contains(&id)
        && n.bytes().all(|b| b.is_ascii_digit())
        && n.parse::<u32>().is_ok_and(|n| (1..=count).contains(&n))
}

fn enabled_default() -> bool {
    true
}

/// One rule's project configuration. A disabled rule is reported as disabled, never as passing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleConfig {
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<RuleSeverity>,
}

/// Object classes of the clearance matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectClass {
    Track,
    SmdPad,
    ThPad,
    Via,
    Zone,
    Hole,
    Outline,
    Silk,
}

impl ObjectClass {
    pub const ALL: [ObjectClass; 8] = [
        ObjectClass::Track,
        ObjectClass::SmdPad,
        ObjectClass::ThPad,
        ObjectClass::Via,
        ObjectClass::Zone,
        ObjectClass::Hole,
        ObjectClass::Outline,
        ObjectClass::Silk,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ObjectClass::Track => "track",
            ObjectClass::SmdPad => "SMD pad",
            ObjectClass::ThPad => "TH pad",
            ObjectClass::Via => "via",
            ObjectClass::Zone => "zone",
            ObjectClass::Hole => "hole",
            ObjectClass::Outline => "board outline",
            ObjectClass::Silk => "silkscreen",
        }
    }
}

/// One clearance-matrix cell: the minimum distance between objects of classes `a` and `b`.
/// Stored with `a <= b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearanceCell {
    pub a: ObjectClass,
    pub b: ObjectClass,
    pub clearance: Nm,
}

/// Minimum clearance between copper of two named nets. Stored with `net_a < net_b`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetPairRule {
    pub net_a: String,
    pub net_b: String,
    pub clearance: Nm,
}

/// A declared differential pair (schema v8, ADR-0055). Every figure is optional. With a target
/// impedance the router works out an absent width and gap and stores them, and EAK's defaults stand
/// in for an absent tolerance and skew limit (ADR-0087); a check that needs any other absent figure
/// reports UNKNOWN (never a pass).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffPairRule {
    pub positive: String,
    pub negative: String,
    /// Track width of each member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<Nm>,
    /// Edge-to-edge gap between the members where they run coupled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Nm>,
    /// Target differential impedance (ohm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_zdiff_ohm: Option<f64>,
    /// Allowed deviation from the target, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zdiff_tolerance_pct: Option<f64>,
    /// Largest allowed length difference between the members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_skew: Option<Nm>,
}

impl DiffPairRule {
    pub fn has(&self, net: &str) -> bool {
        self.positive == net || self.negative == net
    }
}

/// Nets whose track lengths have to match (schema v14, ADR-0099): AutoRoute lengthens the short ones,
/// DRC-040 checks them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LengthGroupRule {
    pub name: String,
    pub nets: Vec<String>,
    /// Largest allowed difference between the longest and the shortest net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<Nm>,
    /// Largest allowed difference in delay, from the timing budget: to the clock where one is named,
    /// else between any two nets. Without this and `tolerance` nothing is matched, and the check is
    /// UNKNOWN.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_skew_ps: Option<f64>,
    /// Clock or strobe the nets are sampled with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_net: Option<String>,
}

impl LengthGroupRule {
    /// The nets, the clock included.
    pub fn members(&self) -> Vec<&String> {
        let clock = self.clock_net.iter().filter(|c| !self.nets.contains(c));
        self.nets.iter().chain(clock).collect()
    }
}

/// A via layer span the router may use (schema v8, ADR-0055).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaSpanRule {
    pub from: CopperLayer,
    pub to: CopperLayer,
    pub drill: Nm,
    pub diameter: Nm,
}

/// Standard an insulation (creepage / clearance) check is made against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(non_camel_case_types)] // the variant spells the standard's own number
pub enum InsulationStandard {
    Ipc2221b,
    Iec60664_1,
}

/// Insulation coordination basis (schema v8, ADR-0055).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Insulation {
    pub standard: InsulationStandard,
    /// 1..=4 (IEC 60664-1 pollution degree).
    pub pollution_degree: u8,
    /// Material group by CTI: one of [`MATERIAL_GROUPS`].
    pub material_group: String,
    pub altitude_m: f64,
    /// Conformal coating over the conductors.
    pub coated: bool,
}

/// Material groups `Insulation::material_group` may name.
pub const MATERIAL_GROUPS: [&str; 4] = ["I", "II", "IIIa", "IIIb"];

/// What an insulation has to do (IEC 60664-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsulationKind {
    /// The circuit only has to work.
    Functional,
    /// Protects against electric shock as long as nothing fails.
    Basic,
    /// Protects like two independent layers: needed towards what a person can touch.
    Reinforced,
}

impl InsulationKind {
    pub fn label(self) -> &'static str {
        match self {
            InsulationKind::Functional => "functional",
            InsulationKind::Basic => "basic",
            InsulationKind::Reinforced => "reinforced",
        }
    }
}

/// A circuit that insulation separates from the others (ADR-0110).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IsolationDomain {
    pub name: String,
    /// Nets assigned by hand, sorted. One net of each part of the circuit is enough.
    pub nets: Vec<String>,
    /// Highest working voltage between this circuit and the others (V rms, or DC).
    pub working_v_rms: f64,
    /// Overvoltage category of the circuit's supply, 1 to 4.
    pub ovc: u8,
    /// The net the circuit's voltages are measured from, one of `nets`. It counts as a ground at
    /// 0 V whatever its name, and it is not the ground of any other circuit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<String>,
}

/// The insulation between two isolation domains (ADR-0110).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IsolationBarrier {
    pub a: String,
    pub b: String,
    pub insulation: InsulationKind,
    /// Test voltage the barrier must withstand (V rms), such as 1500 V for an Ethernet port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_v_rms: Option<f64>,
}

/// A mounting hole the enclosure requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountingHoleSpec {
    pub position: Point,
    pub drill: Nm,
    /// Allowed position error.
    pub tolerance: Nm,
    /// Copper and component keep-out radius around the hole centre.
    pub keepout_radius: Nm,
}

/// Enclosure limits (schema v8, ADR-0055); the top-side height limit stays
/// `Constraints::max_component_height`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Enclosure {
    /// Tallest part allowed on the bottom side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height_bottom: Option<Nm>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mounting_holes: Vec<MountingHoleSpec>,
}

impl Default for Constraints {
    fn default() -> Self {
        // Defaults sized for common low-cost 2-layer fabrication (0.15 mm / 0.15 mm, 0.3 mm drill).
        Constraints {
            min_track_width: 150_000,
            min_clearance: 150_000,
            min_drill: 300_000,
            min_annular_ring: 130_000,
            board_edge_clearance: 300_000,
            default_class: NetClass {
                name: "Default".into(),
                track_width: 250_000,
                clearance: 200_000,
                via_drill: 300_000,
                via_diameter: 600_000,
                nets: vec![],
                target_z0_ohm: None,
            },
            net_classes: vec![],
            net_currents_a: BTreeMap::new(),
            pin_currents: BTreeMap::new(),
            net_voltages_v: BTreeMap::new(),
            temp_rise_c: 10.0,
            max_component_height: None,
            rules: BTreeMap::new(),
            clearance_matrix: vec![],
            net_pair_rules: vec![],
            diff_pairs: vec![],
            length_groups: vec![],
            via_spans: vec![],
            ambient_temp_c: None,
            via_plating_um: None,
            net_max_drop_v: BTreeMap::new(),
            part_dissipation_w: BTreeMap::new(),
            insulation: None,
            enclosure: None,
            return_via_max_distance: None,
            plane_min_neck_width: None,
            courtyard_fill_limit_pct: None,
            isolation_domains: vec![],
            isolation_barriers: vec![],
        }
    }
}

impl Constraints {
    /// The configured cell for an unordered class pair, if any.
    pub fn matrix_cell(&self, a: ObjectClass, b: ObjectClass) -> Option<Nm> {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.clearance_matrix
            .iter()
            .find(|c| c.a == a && c.b == b)
            .map(|c| c.clearance)
    }

    /// The configured clearance between two nets, if any (order does not matter).
    pub fn net_pair_clearance(&self, x: &str, y: &str) -> Option<Nm> {
        self.net_pair_rules
            .iter()
            .find(|r| (r.net_a == x && r.net_b == y) || (r.net_a == y && r.net_b == x))
            .map(|r| r.clearance)
    }

    /// The isolation domain `net` is assigned to, if any.
    pub fn isolation_domain(&self, net: &str) -> Option<&IsolationDomain> {
        let has = |d: &&IsolationDomain| d.nets.binary_search_by(|n| n.as_str().cmp(net)).is_ok();
        self.isolation_domains.iter().find(has)
    }

    /// The insulation declared between two isolation domains (order does not matter).
    pub fn isolation_barrier(&self, x: &str, y: &str) -> Option<&IsolationBarrier> {
        self.isolation_barriers
            .iter()
            .find(|b| (b.a == x && b.b == y) || (b.a == y && b.b == x))
    }

    /// Whether `net` is the declared ground of an isolation domain.
    pub fn is_domain_ground(&self, net: &str) -> bool {
        let mut grounds = self
            .isolation_domains
            .iter()
            .filter_map(|d| d.ground.as_ref());
        grounds.any(|g| g == net)
    }

    /// Whether a via between `a` and `b` (either order) may be used on `stackup` (ADR-0070): a
    /// through via always, any other span only when `via_spans` declares it.
    pub fn via_span_allowed(&self, stackup: &Stackup, a: CopperLayer, b: CopperLayer) -> bool {
        let (Some(i), Some(j)) = (stackup.index_of(a), stackup.index_of(b)) else {
            return false;
        };
        let through = i.min(j) == 0 && i.max(j) + 1 == stackup.copper_layers();
        let declared = |s: &ViaSpanRule| (s.from, s.to) == (a, b) || (s.from, s.to) == (b, a);
        i != j && (through || self.via_spans.iter().any(declared))
    }

    /// The spans [`Constraints::via_span_allowed`] accepts, for messages.
    pub fn allowed_via_spans(&self) -> String {
        let mut out = "F.Cu-B.Cu (through)".to_string();
        for s in &self.via_spans {
            out.push_str(&format!(", {}-{}", s.from.name(), s.to.name()));
        }
        out
    }

    pub fn class_for(&self, net: &str) -> &NetClass {
        self.net_classes
            .iter()
            .find(|c| c.nets.iter().any(|n| n == net))
            .unwrap_or(&self.default_class)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManufacturingConfig {
    pub fabricator_profile: String,
    pub surface_finish: String,
    pub solder_mask_color: String,
    /// Solder mask expansion around pads.
    pub mask_expansion: Nm,
    /// The fabricator fills and caps the vias (IPC-4761 type VII), so they may stand in SMD pads
    /// (schema v14).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vias_filled_capped: bool,
}

impl Default for ManufacturingConfig {
    fn default() -> Self {
        ManufacturingConfig {
            fabricator_profile: "generic-2layer".into(),
            surface_finish: "HASL".into(),
            solder_mask_color: "Green".into(),
            mask_expansion: 50_000,
            vias_filled_capped: false,
        }
    }
}

impl Project {
    pub fn new(name: &str) -> Project {
        let sheet_id = new_id("sht");
        let mut sheets = BTreeMap::new();
        sheets.insert(
            sheet_id.clone(),
            Sheet {
                id: sheet_id,
                name: "Sheet 1".into(),
                width: A4_LANDSCAPE.0,
                height: A4_LANDSCAPE.1,
                format: Some(DrawingFormat::standard()),
                order: 0,
            },
        );
        Project {
            schema_version: SCHEMA_VERSION,
            id: new_id("prj"),
            name: name.to_string(),
            revision: 0,
            requirements: vec![],
            requirement_set: RequirementSet::default(),
            library: BTreeMap::new(),
            schematic: Schematic {
                sheets,
                ..Default::default()
            },
            pcb: Pcb::default(),
            constraints: Constraints::default(),
            manufacturing: ManufacturingConfig::default(),
            properties: BTreeMap::new(),
        }
    }

    /// 1-based position of a sheet in the project's sheet order, if it exists.
    pub fn sheet_number(&self, sheet_id: &str) -> Option<usize> {
        self.sheets_in_order()
            .iter()
            .position(|s| s.id == sheet_id)
            .map(|i| i + 1)
    }

    /// The sheets in the project's sheet order: by `order`, then id (ADR-0043).
    pub fn sheets_in_order(&self) -> Vec<&Sheet> {
        let mut v: Vec<&Sheet> = self.schematic.sheets.values().collect();
        v.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// Text a title-block field shows on `sheet`.
    pub fn title_block_value(&self, sheet: &Sheet, source: &FieldSource) -> String {
        match source {
            FieldSource::ProjectName => self.name.clone(),
            FieldSource::ProjectRevision => self.revision.to_string(),
            FieldSource::SheetName => sheet.name.clone(),
            FieldSource::SheetNumber => self
                .sheet_number(&sheet.id)
                .map(|n| n.to_string())
                .unwrap_or_default(),
            FieldSource::SheetCount => self.schematic.sheets.len().to_string(),
            FieldSource::Property { key } => self.properties.get(key).cloned().unwrap_or_default(),
            FieldSource::Text { text } => text.clone(),
        }
    }

    pub fn first_sheet_id(&self) -> Option<&Id> {
        self.sheets_in_order().into_iter().next().map(|s| &s.id)
    }

    /// Absolute position of a symbol pin.
    pub fn pin_position(&self, sym: &SymbolInstance, pin: &str) -> Option<Point> {
        let def = self.library.get(&sym.component_id)?;
        let p = def.pin(pin)?;
        Some(sym.place(p.position))
    }

    /// Absolute position of a footprint pad (bottom side mirrors X).
    pub fn pad_position(&self, fp: &FootprintInstance, pad: &crate::library::PadDef) -> Point {
        let mut local = pad.position;
        if fp.side == Side::Bottom {
            local.x = -local.x;
        }
        fp.position.plus(fp.rotation.apply(local))
    }

    /// Centres of the two rounded ends of a pad's hole on the board: the same point twice for a
    /// round hole. The hole is that segment widened by half the pad's `drill`.
    pub fn pad_hole(
        &self,
        fp: &FootprintInstance,
        pad: &crate::library::PadDef,
    ) -> Option<(Point, Point)> {
        let (x, y) = pad.hole_size()?;
        let d = x.min(y);
        // A slot is symmetric about the pad centre, so mirroring to the bottom changes nothing.
        let half = fp.rotation.apply(Point::new((x - d) / 2, (y - d) / 2));
        let half = Point::new(half.x.abs(), half.y.abs());
        let c = self.pad_position(fp, pad);
        Some((c.minus(half), c.plus(half)))
    }
}

#[cfg(test)]
mod multilayer_tests {
    use super::*;

    #[test]
    fn copper_layer_json_shape_is_stable() {
        assert_eq!(serde_json::to_string(&CopperLayer::Top).unwrap(), "\"top\"");
        assert_eq!(
            serde_json::to_string(&CopperLayer::Inner(2)).unwrap(),
            "{\"inner\":2}"
        );
        let l: CopperLayer = serde_json::from_str("{\"inner\":3}").unwrap();
        assert_eq!(l, CopperLayer::Inner(3));
    }

    #[test]
    fn multilayer_builder_makes_valid_stackups() {
        for n in [2usize, 4, 6, 8, 16] {
            let s = Stackup::multilayer(n, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
            assert_eq!(s.copper_layers(), n);
            assert!(s.validate().is_empty(), "{n}: {:?}", s.validate());
        }
        let s = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
        assert_eq!(s.kind_of(CopperLayer::Inner(1)), Some(LayerKind::Plane));
        assert_eq!(s.kind_of(CopperLayer::Top), Some(LayerKind::Signal));
        assert_eq!(
            s.layers_between(CopperLayer::Inner(2), CopperLayer::Top)
                .len(),
            3
        );
    }

    /// Every template is what ADR-0082 promises: valid, symmetric, on thickness, cores and
    /// prepregs alternating, and an adjacent reference plane for every signal layer.
    #[test]
    fn templates_give_every_signal_layer_an_adjacent_plane() {
        let mut cases: Vec<(usize, Nm)> = (1..=8).map(|half| (2 * half, 1_600_000)).collect();
        for n in [12, 14, 16] {
            cases.extend([(n, 2_000_000), (n, 2_400_000)]);
        }
        for (n, thickness) in cases {
            let s = Stackup::template(n, thickness, "FR-4", FR4_ER);
            let l = &s.layers;
            assert_eq!(l.len(), n);
            assert!(s.validate().is_empty(), "{n}: {:?}", s.validate());
            let total: f64 = l
                .iter()
                .map(|l| l.copper_oz * COPPER_UM_PER_OZ + f64::from(l.dielectric_after_um))
                .sum();
            let want = thickness as f64 / 1000.0;
            assert!((total - want).abs() <= 3.0, "{n}: {total} µm of {want}");
            for i in 0..n {
                assert_eq!(l[i].kind, l[n - 1 - i].kind, "{n}: kind of {i}");
                assert_eq!(l[i].copper_oz, l[n - 1 - i].copper_oz, "{n}: copper {i}");
            }
            for i in 0..n - 1 {
                let mirror = &l[n - 2 - i];
                assert_eq!(
                    l[i].dielectric_after_um, mirror.dielectric_after_um,
                    "{n}: gap {i}"
                );
                assert_eq!(l[i].dielectric_type, mirror.dielectric_type, "{n}: {i}");
                assert!(l[i].dielectric_after_um >= 70, "{n}: gap {i} is too thin");
                if i > 0 {
                    assert_ne!(l[i].dielectric_type, l[i - 1].dielectric_type, "{n}: {i}");
                }
            }
            assert_eq!(l[n - 1].dielectric_type, None);
            if n == 2 {
                continue; // no plane layer exists on a 2-layer board
            }
            assert_eq!(l[0].dielectric_type, Some(DielectricType::Prepreg));
            let plane = |i: usize| l[i].kind == LayerKind::Plane;
            for i in (0..n).filter(|&i| !plane(i)) {
                let beside = (i > 0 && plane(i - 1)) || (i + 1 < n && plane(i + 1));
                assert!(beside, "{n}: signal layer {i} has no adjacent plane");
            }
        }
    }

    #[test]
    fn a_layer_count_change_keeps_edits_and_layer_names() {
        let mut four = Stackup::template(4, 1_600_000, "FR-4", FR4_ER);
        four.layers[0].copper_oz = 2.0;
        four.layers[0].dielectric_after_um = 150;
        four.layers[2].er = 3.9;
        let (eight, notes) = four.with_layer_count(8, 1_600_000, &[CopperLayer::Inner(2)]);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(eight.validate().is_empty(), "{:?}", eight.validate());
        assert_eq!(eight.layers[0].copper_oz, 2.0);
        assert_eq!(eight.layers[0].dielectric_after_um, 150);
        // The dielectric above the bottom layer stays there.
        assert_eq!(eight.layers[6].er, 3.9);
        // In2 carries copper, so it stays the plane it was; In5 follows the template.
        let kind = |i| eight.kind_of(CopperLayer::Inner(i));
        assert_eq!(kind(2), Some(LayerKind::Plane));
        assert_eq!(kind(5), Some(LayerKind::Signal));

        // An unedited stackup becomes exactly the next template, there and back; so does the even
        // split older versions made, apart from the kinds that differ.
        let t = |n| Stackup::template(n, 1_600_000, "FR-4", FR4_ER);
        assert_eq!(t(4).with_layer_count(16, 1_600_000, &[]).0, t(16));
        assert_eq!(t(16).with_layer_count(8, 1_600_000, &[]).0, t(8));
        assert_eq!(t(8).with_layer_count(2, 1_600_000, &[]).0, t(2));
        let even = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
        assert_eq!(even.with_layer_count(6, 1_600_000, &[]).0, t(6));

        // Edited gaps that cannot fit are reported, not squeezed into a wrong build-up.
        let mut thick = t(4);
        thick.layers[0].dielectric_after_um = 700;
        thick.layers[1].dielectric_after_um = 250;
        thick.layers[2].dielectric_after_um = 540;
        let (s, notes) = thick.with_layer_count(16, 1_600_000, &[]);
        assert_eq!(notes.len(), 1);
        assert_eq!(s, t(16));
    }

    #[test]
    fn the_dielectric_type_is_optional_in_the_file() {
        let old = r#"{"layer":"top","copper_oz":1.0,"dielectric_after_um":100,"er":4.5}"#;
        let l: StackupLayer = serde_json::from_str(old).unwrap();
        assert_eq!(l.dielectric_type, None);
        let back = serde_json::to_string(&l).unwrap();
        assert!(!back.contains("dielectric_type"), "{back}");
        let s = Stackup::template(4, 1_600_000, "FR-4", FR4_ER);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""dielectric_type":"prepreg""#), "{json}");
        assert_eq!(serde_json::from_str::<Stackup>(&json).unwrap(), s);
    }

    #[test]
    fn invalid_stackups_are_rejected() {
        let ok = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
        let mut odd = ok.clone();
        odd.layers.remove(1);
        assert!(!odd.validate().is_empty(), "3 layers");
        let mut swapped = ok.clone();
        swapped.layers.swap(1, 2);
        assert!(!swapped.validate().is_empty(), "inner order");
        let mut plane_outer = ok.clone();
        plane_outer.layers[0].kind = LayerKind::Plane;
        assert!(!plane_outer.validate().is_empty(), "outer plane");
        assert!(Stackup::multilayer(18, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER)
            .validate()
            .iter()
            .any(|m| m.contains("count")));
    }

    #[test]
    fn older_via_and_layer_json_defaults_to_through_signal() {
        let v: Via = serde_json::from_str(
            r#"{"id":"v","position":{"x":0,"y":0},"drill":300000,"diameter":600000,"net":"N"}"#,
        )
        .unwrap();
        assert_eq!(v.kind(), ViaKind::Through);
        let l: StackupLayer = serde_json::from_str(
            r#"{"layer":"top","copper_oz":1.0,"dielectric_after_um":100,"er":4.5}"#,
        )
        .unwrap();
        assert_eq!(l.kind, LayerKind::Signal);
    }

    #[test]
    fn via_kinds_follow_the_span() {
        let mk = |from, to| Via {
            id: "v".into(),
            position: Point::default(),
            drill: 1,
            diameter: 2,
            net: String::new(),
            from,
            to,
        };
        assert_eq!(
            mk(CopperLayer::Top, CopperLayer::Bottom).kind(),
            ViaKind::Through
        );
        assert_eq!(
            mk(CopperLayer::Top, CopperLayer::Inner(1)).kind(),
            ViaKind::Blind
        );
        assert_eq!(
            mk(CopperLayer::Inner(2), CopperLayer::Bottom).kind(),
            ViaKind::Blind
        );
        assert_eq!(
            mk(CopperLayer::Inner(1), CopperLayer::Inner(2)).kind(),
            ViaKind::Buried
        );
    }
}

#[cfg(test)]
mod id_script_tests {
    use super::*;

    #[test]
    fn a_script_replays_recorded_ids_per_prefix_and_records_what_it_hands_out() {
        let ((), first) = with_id_script(&[], || {
            new_id("sym");
            new_id("wir");
            new_id("sym");
        });
        assert_eq!(first.len(), 3);
        // Replayed in order per prefix; an interleaved other prefix does not shift them, and a
        // prefix with nothing recorded gets a fresh id.
        let (ids, second) = with_id_script(&first, || {
            [new_id("op"), new_id("sym"), new_id("sym"), new_id("wir")]
        });
        assert_eq!(ids[1], first[0]);
        assert_eq!(ids[2], first[2]);
        assert_eq!(ids[3], first[1]);
        assert!(ids[0].starts_with("op_") && !first.contains(&ids[0]));
        assert_eq!(second, ids.to_vec());
        // Exhausted queue: random again. Outside a script nothing is recorded or replayed.
        let ((), third) = with_id_script(&first[..1], || {
            new_id("sym");
            new_id("sym");
        });
        assert_eq!(third[0], first[0]);
        assert_ne!(third[1], first[2]);
        assert_ne!(new_id("sym"), first[0]);
    }

    #[test]
    fn the_script_is_removed_even_when_the_closure_panics() {
        let r = std::panic::catch_unwind(|| {
            let replay = ["sym_0000000000000001".to_string()];
            with_id_script(&replay, || -> u8 { panic!("boom") })
        });
        assert!(r.is_err());
        assert_ne!(new_id("sym"), "sym_0000000000000001");
    }
}

#[cfg(test)]
mod schematic_v3_tests {
    use super::*;

    #[test]
    fn bus_names_expand_to_members() {
        let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(bus_members("D[0..3]"), s(&["D0", "D1", "D2", "D3"]));
        assert_eq!(bus_members("A[2..0]"), s(&["A0", "A1", "A2"]));
        assert_eq!(bus_members("{SDA,SCL}"), s(&["SDA", "SCL"]));
        assert_eq!(bus_members("{ SDA SCL INT }"), s(&["SDA", "SCL", "INT"]));
        for bad in [
            "D",
            "D[0..]",
            "[0..3]",
            "D[a..b]",
            "{}",
            "{A,A}",
            "D[0..5000]",
            "{A,B[1]}",
        ] {
            assert_eq!(bus_members(bad), None, "{bad}");
        }
    }

    #[test]
    fn v2_label_and_instance_json_load_with_v2_meaning_and_stay_compact() {
        let l: NetLabel = serde_json::from_str(
            r#"{"id":"l","sheet_id":"s","name":"VCC","position":{"x":0,"y":0},"kind":"power"}"#,
        )
        .unwrap();
        assert_eq!((l.scope, l.power_style), (NetScope::Global, None));
        assert!(l.connects_globally());
        let v = serde_json::to_value(&l).unwrap();
        assert!(v.get("scope").is_none() && v.get("power_style").is_none());
        let local = NetLabel {
            scope: NetScope::Local,
            ..l.clone()
        };
        assert!(local.connects_globally(), "power ports are always global");
        let local_net = NetLabel {
            kind: LabelKind::Net,
            ..local
        };
        assert!(!local_net.connects_globally());
        assert_eq!(serde_json::to_value(&local_net).unwrap()["scope"], "local");
    }

    #[test]
    fn field_visibility_defaults_and_overrides() {
        let mut s = SymbolInstance {
            id: "s".into(),
            sheet_id: "sh".into(),
            component_id: "c".into(),
            refdes: "R1".into(),
            value: "1k".into(),
            position: Point::default(),
            rotation: Rotation::R0,
            mirror: false,
            field_visibility: BTreeMap::new(),
            field_placement: Default::default(),
            tolerance_pct: None,
            pin_uses: Default::default(),
            converter_output: None,
        };
        assert!(s.field_visible(SymbolField::Refdes) && s.field_visible(SymbolField::Value));
        assert!(!s.field_visible(SymbolField::Mpn));
        assert!(serde_json::to_value(&s)
            .unwrap()
            .get("field_visibility")
            .is_none());
        s.field_visibility.insert(SymbolField::Value, false);
        s.field_visibility.insert(SymbolField::Mpn, true);
        assert!(!s.field_visible(SymbolField::Value) && s.field_visible(SymbolField::Mpn));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v["field_visibility"],
            serde_json::json!({"value": false, "mpn": true})
        );
        assert_eq!(serde_json::from_value::<SymbolInstance>(v).unwrap(), s);
    }

    /// ADR-0084: both new fields are absent from a file that does not use them, so older files load
    /// unchanged and a project without them keeps its exact on-disk form.
    #[test]
    fn label_orientation_and_field_placement_are_optional_in_the_file() {
        let text = r#"{"id":"l","sheet_id":"s","name":"SDA","position":{"x":0,"y":0}}"#;
        let mut l: NetLabel = serde_json::from_str(text).unwrap();
        assert_eq!(l.orientation, None);
        let v = serde_json::to_value(&l).unwrap();
        assert!(v.get("orientation").is_none());
        l.orientation = LabelOrientation::towards(Point::mm(-2.54, 0.0));
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!(v["orientation"], "left");
        assert_eq!(serde_json::from_value::<NetLabel>(v).unwrap(), l);
        assert_eq!(LabelOrientation::towards(Point::default()), None);

        let place = FieldPlacement {
            offset: Point::new(1, 2),
            rotation: Rotation::R0,
        };
        let v = serde_json::to_value(place).unwrap();
        assert_eq!(v, serde_json::json!({"offset": {"x": 1, "y": 2}}));
        assert_eq!(serde_json::from_value::<FieldPlacement>(v).unwrap(), place);
    }

    #[test]
    fn title_block_fields_resolve_against_the_project() {
        let mut p = Project::new("Board");
        p.revision = 7;
        p.properties.insert("company".into(), "ACME".into());
        let sheet = p.schematic.sheets.values().next().unwrap().clone();
        let v = |s: FieldSource| p.title_block_value(&sheet, &s);
        assert_eq!(v(FieldSource::ProjectName), "Board");
        assert_eq!(v(FieldSource::ProjectRevision), "7");
        assert_eq!(v(FieldSource::SheetName), "Sheet 1");
        assert_eq!(v(FieldSource::SheetNumber), "1");
        assert_eq!(v(FieldSource::SheetCount), "1");
        assert_eq!(
            v(FieldSource::Property {
                key: "company".into()
            }),
            "ACME"
        );
        assert_eq!(v(FieldSource::Property { key: "nope".into() }), "");
        assert_eq!(v(FieldSource::Text { text: "t".into() }), "t");
        assert!(DrawingFormat::standard().validate().is_empty());
        let mut bad = DrawingFormat::standard();
        bad.border = false;
        bad.zone_columns = 30;
        bad.title_block.push(TitleBlockField {
            label: "Co".into(),
            value: FieldSource::Property { key: " ".into() },
        });
        assert_eq!(bad.validate().len(), 3, "{:?}", bad.validate());
    }

    #[test]
    fn a_bus_touches_points_on_its_segments() {
        let b = Bus {
            id: "b".into(),
            sheet_id: "s".into(),
            name: "D[0..1]".into(),
            points: vec![
                Point::new(0, 0),
                Point::new(10_000, 0),
                Point::new(10_000, 10_000),
            ],
        };
        assert!(b.touches(Point::new(5_000, 0), ON_SEGMENT_TOL_NM));
        assert!(b.touches(Point::new(10_000, 4_000), ON_SEGMENT_TOL_NM));
        assert!(!b.touches(Point::new(5_000, 5_000), ON_SEGMENT_TOL_NM));
    }

    #[test]
    fn sheets_list_by_order_then_id_and_order_0_is_not_written() {
        let mut p = Project::new("o");
        let first = p.first_sheet_id().unwrap().clone();
        let mk = |id: &str, order: u32| Sheet {
            id: id.into(),
            name: id.into(),
            width: 1,
            height: 1,
            format: None,
            order,
        };
        p.schematic.sheets.insert("a".into(), mk("a", 0));
        p.schematic.sheets.insert("z".into(), mk("z", 0));
        // Every sheet at order 0 (any file from before reordering): id order.
        let ids = |p: &Project| {
            p.sheets_in_order()
                .iter()
                .map(|s| s.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&p), vec!["a".to_string(), first.clone(), "z".into()]);
        assert!(!crate::to_json(&p).contains("\"order\""));
        p.schematic.sheets.get_mut("z").unwrap().order = 1;
        p.schematic.sheets.get_mut(&first).unwrap().order = 2;
        p.schematic.sheets.get_mut("a").unwrap().order = 3;
        assert_eq!(ids(&p), vec!["z".to_string(), first.clone(), "a".into()]);
        assert_eq!(p.first_sheet_id(), Some(&"z".to_string()));
        assert_eq!(p.sheet_number("a"), Some(3));
        let q = crate::from_json(&crate::to_json(&p)).unwrap();
        assert_eq!(p, q);
    }
}
