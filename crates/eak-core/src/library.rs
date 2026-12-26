//! Native component, symbol and footprint definitions.
//!
//! A component definition binds one schematic symbol, one footprint and an explicit
//! symbol-pin -> footprint-pad map. Electrical ratings carry provenance; a rating with
//! no source is never treated as verified.

use crate::courtyard::{BodyCavity, CourtyardRegion, FootprintKeepout};
use crate::geom::{Nm, Point};
use crate::ir::Side;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinType {
    Input,
    Output,
    Bidirectional,
    Passive,
    PowerIn,
    PowerOut,
    OpenCollector,
    NoConnect,
}

/// Direction a pin's line runs from its connection point towards the symbol body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PinOrientation {
    #[default]
    Right,
    Left,
    Up,
    Down,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolPin {
    pub number: String,
    pub name: String,
    pub electrical_type: PinType,
    /// Connection point relative to the symbol origin.
    pub position: Point,
    /// Length of the pin line drawn from the connection point (schema v3; 0 in v2 files until
    /// migrated).
    #[serde(default)]
    pub length: Nm,
    /// Direction from the connection point towards the body (schema v3).
    #[serde(default)]
    pub orientation: PinOrientation,
    #[serde(default = "yes")]
    pub name_visible: bool,
    #[serde(default = "yes")]
    pub number_visible: bool,
}

impl SymbolPin {
    /// A pin at `position` with v3 geometry still to be fitted (see [`SymbolDef::upgrade_box`]).
    pub fn new(number: &str, name: &str, electrical_type: PinType, position: Point) -> SymbolPin {
        SymbolPin {
            number: number.into(),
            name: name.into(),
            electrical_type,
            position,
            length: 0,
            orientation: PinOrientation::default(),
            name_visible: true,
            number_visible: true,
        }
    }

    /// Orientation and length that reach the edge of a centred box body of half-extents
    /// `half_w` x `half_h` from this pin's connection point. A pin on or inside the box keeps
    /// length 0.
    pub fn fit_to_box(&mut self, half_w: Nm, half_h: Nm) {
        let p = self.position;
        let (orientation, length) = if p.x < -half_w {
            (PinOrientation::Right, -half_w - p.x)
        } else if p.x > half_w {
            (PinOrientation::Left, p.x - half_w)
        } else if p.y > half_h {
            (PinOrientation::Down, p.y - half_h)
        } else if p.y < -half_h {
            (PinOrientation::Up, -half_h - p.y)
        } else {
            (self.orientation, 0)
        };
        self.orientation = orientation;
        self.length = length;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolDef {
    pub pins: Vec<SymbolPin>,
    /// Body bounding half-extents (selection, hit testing and the v2 box drawing).
    pub body_half_w: Nm,
    pub body_half_h: Nm,
    /// Body drawing in symbol-local coordinates (schema v3, ADR-0040). A v2 box symbol has none
    /// until [`SymbolDef::upgrade_box`] turns its box into a rectangle.
    #[serde(default)]
    pub graphics: Vec<crate::graphic::Graphic>,
}

impl SymbolDef {
    /// A box symbol: pins plus a rectangle body of the given half-extents, pins fitted to it.
    pub fn boxed(pins: Vec<SymbolPin>, body_half_w: Nm, body_half_h: Nm) -> SymbolDef {
        let mut s = SymbolDef {
            pins,
            body_half_w,
            body_half_h,
            graphics: Vec::new(),
        };
        s.upgrade_box();
        s
    }

    /// v2 → v3: a symbol without graphics and with a positive box gets the rectangle graphic of
    /// exactly that box, and each pin of length 0 gets the orientation and length that reach the
    /// box edge. Pin positions never move, so connectivity is unchanged. Idempotent; a symbol
    /// that already has graphics is left alone.
    pub fn upgrade_box(&mut self) {
        if !self.graphics.is_empty() || self.body_half_w <= 0 || self.body_half_h <= 0 {
            return;
        }
        self.graphics.push(crate::graphic::Graphic::body_box(
            self.body_half_w,
            self.body_half_h,
        ));
        let (w, h) = (self.body_half_w, self.body_half_h);
        for pin in self.pins.iter_mut().filter(|p| p.length == 0) {
            pin.fit_to_box(w, h);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadShape {
    Rect,
    Circle,
    Oval,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadKind {
    /// Surface mount on the component side.
    Smd,
    /// Through-hole on all copper layers: plated, or a bare hole when `PadDef::plated` is false.
    Tht,
}

/// Direction of a slot's long side in the footprint's own frame, before the placed footprint is
/// rotated. Pads turn in quarter steps only, so a slot always lies along one of the two axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotAxis {
    X,
    Y,
}

/// An oblong (routed) hole. Its width is the pad's `drill`, the diameter of the tool that cuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// Overall length, rounded end to rounded end.
    pub length: Nm,
    pub axis: SlotAxis,
}

fn is_true(v: &bool) -> bool {
    *v
}

/// The copper side of a pad relative to its part. Both follow the part to the bottom of the board.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadSide {
    /// The side the part stands on.
    #[default]
    Front,
    /// The other outer side.
    Back,
}

impl PadSide {
    fn is_front(&self) -> bool {
        *self == PadSide::Front
    }

    /// The board side, for a part that stands on `part`.
    pub fn on(self, part: Side) -> Side {
        match self {
            PadSide::Front => part,
            PadSide::Back => part.other(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PadDef {
    pub number: String,
    pub kind: PadKind,
    pub shape: PadShape,
    pub position: Point,
    pub size_x: Nm,
    pub size_y: Nm,
    /// Finished hole diameter for THT pads; the width of the hole when `slot` is set.
    #[serde(default)]
    pub drill: Option<Nm>,
    /// Solder-mask expansion of this pad on each side (negative shrinks the opening). `None`
    /// uses the board-wide `ManufacturingConfig::mask_expansion` (schema v5, ADR-0044).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_expansion: Option<Nm>,
    /// Paste (stencil) expansion of this SMD pad on each side (negative shrinks the aperture).
    /// `None` means 0: the aperture is the pad (schema v5, ADR-0044). THT pads get no paste.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste_expansion: Option<Nm>,
    /// Oblong hole of a THT pad; `None` = a round hole (schema v12, ADR-0079).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<Slot>,
    /// False for a non-plated hole (NPTH): no copper on any layer and no net; the pad size is then
    /// the size of the hole (schema v12, ADR-0079).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub plated: bool,
    /// Copper side of an SMD pad, seen from the part (schema v15, ADR-0121): an edge connector has
    /// pads on both. THT pads are on every layer and stay `Front`.
    #[serde(default, skip_serializing_if = "PadSide::is_front")]
    pub side: PadSide,
}

/// Largest per-pad mask or paste expansion, either way (1 mm): a larger value is a typing slip.
pub const MAX_PAD_EXPANSION: Nm = 1_000_000;

impl PadDef {
    /// The board side of an SMD pad of a part that stands on `part`.
    pub fn side_on(&self, part: Side) -> Side {
        self.side.on(part)
    }

    /// Mask expansion of this pad given the board-wide default.
    pub fn mask_expansion_or(&self, board: Nm) -> Nm {
        self.mask_expansion.unwrap_or(board)
    }

    /// Paste expansion of this pad (0 when not set).
    pub fn paste_or_zero(&self) -> Nm {
        self.paste_expansion.unwrap_or(0)
    }

    /// Whether the pad has copper: every pad except a non-plated hole.
    pub fn has_copper(&self) -> bool {
        self.kind == PadKind::Smd || self.plated
    }

    /// Hole extents (X, Y) in the footprint's frame, `None` for a pad without a hole.
    pub fn hole_size(&self) -> Option<(Nm, Nm)> {
        if self.kind != PadKind::Tht {
            return None;
        }
        let d = self.drill?;
        Some(match self.slot {
            None => (d, d),
            Some(s) if s.axis == SlotAxis::X => (s.length, d),
            Some(s) => (d, s.length),
        })
    }

    /// Narrowest copper left around a plated hole, `None` without a hole or without plating.
    pub fn annular_ring(&self) -> Option<Nm> {
        let (x, y) = self.hole_size().filter(|_| self.plated)?;
        // A circular pad is as wide as its smaller size in every direction.
        let (w, h) = match self.shape {
            PadShape::Circle => {
                let d = self.size_x.min(self.size_y);
                (d, d)
            }
            _ => (self.size_x, self.size_y),
        };
        Some((w - x).min(h - y) / 2)
    }

    /// Problems with the pad's hole: a missing drill, a slot no longer than wide, no copper left
    /// around a plated hole, or hole data on an SMD pad (empty when valid).
    pub fn hole_problems(&self) -> Vec<String> {
        let n = &self.number;
        let mut out = Vec::new();
        if self.kind == PadKind::Smd {
            if self.drill.is_some() {
                out.push(format!("SMD pad {n} has a drill"));
            }
            if self.slot.is_some() || !self.plated {
                out.push(format!("SMD pad {n} has a slot or a non-plated hole"));
            }
            return out;
        }
        let (Some(d), Some((x, y))) = (self.drill, self.hole_size()) else {
            out.push(format!("THT pad {n} has no drill"));
            return out;
        };
        // Round plated holes keep loading as before v12; DRC-006 reports their drill.
        if d <= 0 && (self.slot.is_some() || !self.plated) {
            out.push(format!("pad {n} has a non-positive drill"));
        }
        if self.slot.is_some_and(|s| s.length <= d) {
            out.push(format!("pad {n} slot must be longer than it is wide"));
        }
        if self.annular_ring().is_some_and(|r| r <= 0) {
            out.push(format!("pad {n} drill leaves no annular ring"));
        }
        if !self.plated && (self.size_x < x || self.size_y < y) {
            out.push(format!("non-plated hole {n} is larger than its pad size"));
        }
        out
    }

    /// Problems with the pad's own mask and paste expansion (empty when valid).
    pub fn expansion_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let small = self.size_x.min(self.size_y);
        for (what, e) in [
            ("mask", self.mask_expansion),
            ("paste", self.paste_expansion),
        ] {
            let Some(e) = e else { continue };
            if e.abs() > MAX_PAD_EXPANSION {
                out.push(format!(
                    "pad {} {what} expansion {e} nm is beyond the 1 mm limit",
                    self.number
                ));
            } else if small + 2 * e <= 0 {
                out.push(format!(
                    "pad {} {what} expansion {e} nm closes the opening",
                    self.number
                ));
            }
        }
        if self.kind == PadKind::Tht && self.paste_expansion.is_some() {
            out.push(format!(
                "pad {} is through-hole; paste expansion applies to SMD pads only",
                self.number
            ));
        }
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FootprintDef {
    pub name: String,
    pub pads: Vec<PadDef>,
    /// Courtyard half extents around origin (keep-out between components).
    pub courtyard_half_w: Nm,
    pub courtyard_half_h: Nm,
    /// Body height above board for 3D / mechanical checks; `None` means unknown.
    pub body_height: Option<Nm>,
    /// The height was read from a name or a description, not from a drawing (schema v15, ADR-0121).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_height_assumed: bool,
    /// The real courtyard when it is not the rectangle of the half extents, which then only
    /// enclose it (schema v15, ADR-0121). Empty: the rectangle is the courtyard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub courtyard: Vec<CourtyardRegion>,
    /// Room for other parts under the body, as in a shield can (schema v15, ADR-0121).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_cavity: Option<BodyCavity>,
    /// Areas the part keeps free of copper or parts (schema v15, ADR-0121).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keepouts: Vec<FootprintKeepout>,
}

impl FootprintDef {
    /// Every pad with copper is surface-mount and there is at least one. Locating pegs in
    /// non-plated holes do not make a part through-hole.
    pub fn is_surface_mount(&self) -> bool {
        let mut copper = self.pads.iter().filter(|p| p.has_copper()).peekable();
        copper.peek().is_some() && copper.all(|p| p.kind == PadKind::Smd)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rating {
    pub name: String,
    pub value: f64,
    pub unit: String,
    /// Where the value came from (datasheet URL, standard, or "unverified").
    pub source: String,
    pub verified: bool,
}

/// What stands behind a rating (ADR-0103). A check that rests on an [`RatingBasis::Asserted`]
/// rating has nothing to go on: its result is UNKNOWN, never a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RatingBasis {
    /// A person compared the value with the datasheet.
    Verified,
    /// The part is a real, orderable one and the rating names a source.
    Sourced,
    /// A number somebody wrote down.
    Asserted,
}

/// File format of an attached 3D model. Only STEP is rendered today; WRL and GLB are
/// recorded so a reference survives, and the viewer falls back to the box body for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFormat {
    Step,
    Wrl,
    Glb,
}

impl ModelFormat {
    /// Format implied by a file extension (case-insensitive), if supported.
    pub fn from_extension(ext: &str) -> Option<ModelFormat> {
        match ext.to_ascii_lowercase().as_str() {
            "step" | "stp" => Some(ModelFormat::Step),
            "wrl" => Some(ModelFormat::Wrl),
            "glb" => Some(ModelFormat::Glb),
            _ => None,
        }
    }
}

/// Where the model bytes live. Models are never bundled with EAK: the user points at their
/// own library directory (for example a local copy of the KiCad 3D library).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModelSource {
    /// Absolute path of a file on this machine.
    File { path: String },
}

/// Placement of a model relative to its footprint origin. Offset is in millimetres in
/// footprint coordinates (x right, y down as in the PCB editor, z up from the mounting
/// surface). Rotation is in degrees about the model's own x, y, z axes, applied as
/// `Rz * Ry * Rx` (KiCad convention). Scale is per axis and must be positive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelTransform {
    pub offset_mm: [f64; 3],
    pub rotation_deg: [f64; 3],
    pub scale: [f64; 3],
}

impl Default for ModelTransform {
    fn default() -> Self {
        ModelTransform {
            offset_mm: [0.0; 3],
            rotation_deg: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

/// How far a model is trusted. Declared by whoever attaches the model; EAK does not yet
/// verify model geometry against the footprint, so `None` on a `ModelRef` means
/// "unclassified" and the UI must never present such a model as exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ModelQuality {
    /// Published by the component manufacturer for this exact part.
    VendorExact,
    /// From a trusted library and checked against the footprint/package.
    LibraryVerified,
    /// Generated (for example from package dimensions) and validated against the footprint.
    DerivedValidated,
}

/// Typed reference to a physical 3D model of a component, with its licence and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRef {
    pub source: ModelSource,
    pub format: ModelFormat,
    /// Declared trust level; `None` = unclassified (shown as such, never as exact).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<ModelQuality>,
    #[serde(default)]
    pub transform: ModelTransform,
    /// SPDX identifier or free-text licence of the model file; `None` means not recorded.
    #[serde(default)]
    pub licence: Option<String>,
    /// Where the model came from (library name, URL, author). Required.
    pub provenance: String,
}

impl ModelRef {
    /// Structural problems of the reference; empty when it is usable.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        let ModelSource::File { path } = &self.source;
        if path.trim().is_empty() {
            out.push("3D model path is empty".to_string());
        } else {
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            if ModelFormat::from_extension(ext) != Some(self.format) {
                out.push(format!(
                    "3D model file extension does not match format {:?}",
                    self.format
                ));
            }
        }
        let t = &self.transform;
        if t.offset_mm
            .iter()
            .chain(t.rotation_deg.iter())
            .any(|v| !v.is_finite())
        {
            out.push("3D model offset/rotation must be finite".to_string());
        }
        if t.scale.iter().any(|s| !s.is_finite() || *s <= 0.0) {
            out.push("3D model scale must be positive and finite".to_string());
        }
        if self.provenance.trim().is_empty() {
            out.push("3D model provenance is empty".to_string());
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model3d {
    /// Simple parametric body used when no external model is mapped (also the fallback when
    /// the referenced model cannot be loaded).
    pub kind: String,
    pub color: String,
    #[serde(default)]
    pub external_ref: Option<String>,
    /// Typed reference to a real 3D model; `None` means box body only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_ref: Option<ModelRef>,
}

/// One quantity break of a supplier offer. The price is decimal text exactly as the supplier
/// stated it; EAK never rounds or converts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferPrice {
    pub min_quantity: u64,
    pub unit_price: String,
    pub currency: String,
}

/// What one supplier says about selling a component: its own part number, stock, price and
/// lifecycle status, and when that was fetched.
///
/// This is *commercial* data and is deliberately not part of the component's identity
/// (manufacturer + MPN, package, symbol, footprint, pin map, 3D model). It goes stale, differs
/// per supplier, and is never proof that the part suits the design: nothing here feeds
/// electrical checks. `lifecycle` is the supplier's own wording, not an EAK judgement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupplierOffer {
    /// Lower-case supplier key, for example `distributor`.
    pub supplier: String,
    /// The supplier's own identifier (an Distributor `C` number for `distributor`).
    pub supplier_part: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub stock: Option<u64>,
    #[serde(default)]
    pub price_breaks: Vec<OfferPrice>,
    /// Lifecycle status as the supplier reported it; `None` = not reported.
    #[serde(default)]
    pub lifecycle: Option<String>,
    /// When the supplier data was fetched (Unix seconds); `None` for a bare legacy id.
    #[serde(default)]
    pub fetched_at_unix_s: Option<u64>,
    /// SHA-256 of the raw supplier response this offer was read from, when known.
    #[serde(default)]
    pub source_sha256: Option<String>,
}

impl SupplierOffer {
    /// An offer that records only a supplier part number (no stock, price or fetch time).
    pub fn bare(supplier: &str, supplier_part: &str) -> SupplierOffer {
        SupplierOffer {
            supplier: supplier.trim().to_ascii_lowercase(),
            supplier_part: supplier_part.trim().to_string(),
            url: None,
            stock: None,
            price_breaks: vec![],
            lifecycle: None,
            fetched_at_unix_s: None,
            source_sha256: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentDef {
    pub id: String,
    pub name: String,
    pub category: String,
    pub refdes_prefix: String,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub manufacturer: Option<String>,
    #[serde(default)]
    pub mpn: Option<String>,
    /// Legacy single Distributor part number kept so older project files and the BOM/Fabricator code
    /// keep working. Supplier data lives in `supplier_offers`; read it through
    /// [`ComponentDef::supplier_part`], which prefers the offer and falls back to this field.
    #[serde(default)]
    pub distributor: Option<String>,
    /// Supplier-specific offers, separate from the component's identity (ADR-0028).
    /// Absent in older files (loads as empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supplier_offers: Vec<SupplierOffer>,
    #[serde(default)]
    pub datasheet: Option<String>,
    pub symbol: SymbolDef,
    pub footprint: FootprintDef,
    /// symbol pin number -> footprint pad numbers.
    pub pin_map: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub ratings: Vec<Rating>,
    pub model3d: Model3d,
    /// Provenance of the definition itself.
    pub provenance: String,
}

impl ComponentDef {
    /// The part number `supplier` uses for this component: its offer if present, else (for
    /// `distributor` only) the legacy `distributor` field. A part number is an identifier, never evidence of
    /// electrical suitability.
    pub fn supplier_part(&self, supplier: &str) -> Option<&str> {
        let key = supplier.trim().to_ascii_lowercase();
        self.supplier_offers
            .iter()
            .find(|o| o.supplier == key && !o.supplier_part.trim().is_empty())
            .map(|o| o.supplier_part.as_str())
            .or_else(|| {
                if key == "distributor" {
                    self.distributor.as_deref().filter(|s| !s.trim().is_empty())
                } else {
                    None
                }
            })
    }

    /// Insert or replace this supplier's offer and keep the legacy `distributor` mirror in step.
    pub fn set_offer(&mut self, offer: SupplierOffer) {
        if offer.supplier == "distributor" {
            self.distributor = Some(offer.supplier_part.clone());
        }
        match self
            .supplier_offers
            .iter_mut()
            .find(|o| o.supplier == offer.supplier)
        {
            Some(slot) => *slot = offer,
            None => self.supplier_offers.push(offer),
        }
    }

    /// Migrate a legacy definition: a bare `distributor` id with no matching offer becomes a bare
    /// `distributor` offer. Idempotent. Identity fields are not touched.
    pub fn migrate_offers(&mut self) {
        if let Some(part) = self.distributor.clone().filter(|s| !s.trim().is_empty()) {
            if !self
                .supplier_offers
                .iter()
                .any(|o| o.supplier == "distributor")
            {
                self.supplier_offers
                    .push(SupplierOffer::bare("distributor", &part));
            }
        }
    }

    /// A person has compared the definition with the datasheet and signed it off.
    pub fn is_reviewed(&self) -> bool {
        self.provenance.contains("engineer-verified")
    }

    /// How far `rating` of this part can be relied on.
    pub fn rating_basis(&self, rating: &Rating) -> RatingBasis {
        let stated = |s: &str| !s.trim().is_empty();
        let source = rating.source.trim();
        if rating.verified {
            RatingBasis::Verified
        } else if self.mpn.as_deref().is_some_and(stated)
            && stated(source)
            && !source.to_ascii_lowercase().starts_with("unverified")
        {
            RatingBasis::Sourced
        } else {
            RatingBasis::Asserted
        }
    }

    /// The ceramic of a capacitor, when its id, name or value states one (`X7R`, `C0G`).
    pub fn dielectric(&self) -> Option<&'static str> {
        let text = format!("{} {} {}", self.id, self.name, self.default_value).to_uppercase();
        let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        ["C0G", "NP0", "X7R", "X7S", "X7T", "X6S", "X5R", "Y5V"]
            .into_iter()
            .find(|d| words.contains(d))
    }

    /// The ratings in one line for a parts list: `voltage 50 V, X7R`.
    pub fn rating_text(&self) -> String {
        let shown = self.ratings.iter().take(4);
        let mut words: Vec<String> = shown
            .map(|r| format!("{} {} {}", r.name.replace('_', " "), r.value, r.unit))
            .collect();
        words.extend(self.dielectric().map(String::from));
        words.join(", ")
    }

    pub fn pin(&self, number: &str) -> Option<&SymbolPin> {
        self.symbol.pins.iter().find(|p| p.number == number)
    }
    pub fn pad(&self, number: &str) -> Option<&PadDef> {
        self.footprint.pads.iter().find(|p| p.number == number)
    }

    /// Structural validation of a library definition. Returns human-readable problems.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        // A mounting hole has nothing to connect; any copper needs a pin.
        let pads = &self.footprint.pads;
        let only_holes = !pads.is_empty() && pads.iter().all(|p| !p.has_copper());
        if self.symbol.pins.is_empty() && !only_holes {
            out.push(format!("{}: symbol has no pins", self.id));
        }
        for (i, g) in self.symbol.graphics.iter().enumerate() {
            for problem in g.validate() {
                out.push(format!("{}: symbol graphic {}: {problem}", self.id, i + 1));
            }
        }
        for p in self.symbol.pins.iter().filter(|p| p.length < 0) {
            out.push(format!(
                "{}: pin {} has a negative length",
                self.id, p.number
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for p in &self.symbol.pins {
            if !seen.insert(&p.number) {
                out.push(format!("{}: duplicate symbol pin {}", self.id, p.number));
            }
            match self.pin_map.get(&p.number) {
                None if p.electrical_type != PinType::NoConnect => out.push(format!(
                    "{}: symbol pin {} not mapped to a pad",
                    self.id, p.number
                )),
                Some(pads) => {
                    for pad in pads {
                        if self.pad(pad).is_none() {
                            out.push(format!(
                                "{}: pin {} maps to missing pad {}",
                                self.id, p.number, pad
                            ));
                        }
                    }
                }
                None => {}
            }
        }
        let mut pad_seen = std::collections::BTreeSet::new();
        for pad in &self.footprint.pads {
            if !pad_seen.insert(&pad.number) {
                out.push(format!("{}: duplicate pad {}", self.id, pad.number));
            }
            if pad.size_x <= 0 || pad.size_y <= 0 {
                out.push(format!(
                    "{}: pad {} has non-positive size",
                    self.id, pad.number
                ));
            }
            for problem in pad
                .hole_problems()
                .into_iter()
                .chain(pad.expansion_problems())
            {
                out.push(format!("{}: {problem}", self.id));
            }
            if !pad.has_copper() && self.pin_map.values().flatten().any(|m| *m == pad.number) {
                out.push(format!(
                    "{}: a pin is mapped to non-plated hole {}, which has no copper",
                    self.id, pad.number
                ));
            }
        }
        for problem in self.footprint.shape_problems() {
            out.push(format!("{}: {problem}", self.id));
        }
        if let Some(m) = &self.model3d.model_ref {
            for problem in m.validate() {
                out.push(format!("{}: {problem}", self.id));
            }
        }
        for pin in self.pin_map.keys() {
            if self.pin(pin).is_none() {
                out.push(format!(
                    "{}: pin map references missing symbol pin {}",
                    self.id, pin
                ));
            }
        }
        out
    }
}

impl ComponentDef {
    /// Case-insensitive AND-match of whitespace-separated terms against the fields a user
    /// searches by (id, name, category, footprint, manufacturer, MPN, Distributor number, refdes
    /// prefix). An empty query matches everything.
    pub fn matches_query(&self, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {} {} {} {}",
            self.id,
            own_words(&self.name),
            self.category,
            self.footprint.name,
            self.mpn.as_deref().unwrap_or(""),
            self.distributor.as_deref().unwrap_or(""),
            self.refdes_prefix
        )
        .to_lowercase();
        // A maker is found by the start of its name: a Littelfuse TVS is not a fuse.
        let maker = self.manufacturer.as_deref().unwrap_or("").to_lowercase();
        query.split_whitespace().all(|t| {
            let t = t.to_lowercase();
            hay.contains(&t) || maker.split_whitespace().any(|w| w.starts_with(&t))
        })
    }
}

/// A part name without what it says about features inside the part ("internal ..."): a USB bridge with an internal oscillator is not an oscillator.
fn own_words(name: &str) -> String {
    let mut out = vec![];
    let mut aside = false;
    for word in name.split_whitespace() {
        let bare = word.trim_end_matches(',').to_lowercase();
        aside |= ["internal", "integrated", "built-in"].contains(&&*bare);
        // A comma or a package in brackets ends the aside.
        aside &= !word.starts_with('(');
        if !aside {
            out.push(word);
        }
        aside &= !word.ends_with(',');
    }
    out.join(" ")
}

#[cfg(test)]
mod model_ref_tests {
    use super::*;

    fn good() -> ModelRef {
        ModelRef {
            source: ModelSource::File {
                path: "/lib/R_0603.step".into(),
            },
            format: ModelFormat::Step,
            quality: Some(ModelQuality::LibraryVerified),
            transform: ModelTransform::default(),
            licence: Some("CC-BY-SA-4.0".into()),
            provenance: "user 3D library".into(),
        }
    }

    #[test]
    fn valid_reference_has_no_problems_and_round_trips() {
        let m = good();
        assert!(m.validate().is_empty());
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<ModelRef>(&json).unwrap(), m);
    }

    #[test]
    fn rejects_mismatched_extension_bad_scale_and_missing_provenance() {
        let mut m = good();
        m.format = ModelFormat::Glb;
        m.transform.scale = [1.0, 0.0, 1.0];
        m.provenance = " ".into();
        assert_eq!(m.validate().len(), 3);
    }

    #[test]
    fn legacy_model3d_json_without_model_ref_still_loads() {
        let m: Model3d =
            serde_json::from_str(r##"{"kind":"box","color":"#000","external_ref":null}"##).unwrap();
        assert!(m.model_ref.is_none());
    }
}

#[cfg(test)]
mod search_tests {
    use crate::builtin;

    #[test]
    fn search_matches_all_terms_across_fields() {
        let all = builtin::components();
        let hits = |q: &str| all.iter().filter(|c| c.matches_query(q)).count();
        assert_eq!(hits(""), all.len());
        assert!(hits("resistor") >= 1);
        assert!(hits("RESISTOR 0603") >= 1);
        assert_eq!(hits("resistor no-such-term"), 0);
        // Distributor number and MPN are searchable.
        let with_distributor = all
            .iter()
            .find(|c| c.distributor.is_some())
            .expect("a part with Distributor");
        assert!(with_distributor.matches_query(with_distributor.distributor.as_deref().unwrap()));
        // A bridge that has an oscillator inside is not one.
        assert!(!builtin::get("CH340C_SOP-16")
            .unwrap()
            .matches_query("oscillator"));
        assert!(builtin::get("CH340C_SOP-16")
            .unwrap()
            .matches_query("usb uart sop-16"));
    }
}

#[cfg(test)]
mod supplier_offer_tests {
    use super::*;
    use crate::builtin;

    fn part() -> ComponentDef {
        builtin::components()
            .into_iter()
            .next()
            .expect("a builtin part")
    }

    #[test]
    fn legacy_json_without_offers_loads_and_migrates() {
        let mut v = serde_json::to_value(part()).unwrap();
        v.as_object_mut().unwrap().remove("supplier_offers");
        v["distributor"] = serde_json::json!("C25804");
        let mut def: ComponentDef = serde_json::from_value(v).unwrap();
        assert!(def.supplier_offers.is_empty());
        assert_eq!(def.supplier_part("Distributor"), Some("C25804"));
        def.migrate_offers();
        def.migrate_offers();
        assert_eq!(
            def.supplier_offers,
            vec![SupplierOffer::bare("distributor", "C25804")]
        );
    }

    #[test]
    fn empty_offers_are_not_serialised_and_identity_is_untouched() {
        let def = part();
        let v = serde_json::to_value(&def).unwrap();
        assert!(v.get("supplier_offers").is_none());
        let mut with = def.clone();
        with.set_offer(SupplierOffer::bare("distributor", "C1"));
        assert_eq!(with.distributor.as_deref(), Some("C1"));
        assert_eq!(
            (&with.mpn, &with.manufacturer),
            (&def.mpn, &def.manufacturer)
        );
        let back: ComponentDef =
            serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn set_offer_replaces_the_same_supplier_only() {
        let mut def = part();
        def.set_offer(SupplierOffer::bare("distributor", "C1"));
        def.set_offer(SupplierOffer::bare("mouser", "M9"));
        def.set_offer(SupplierOffer::bare("distributor", "C2"));
        assert_eq!(def.supplier_offers.len(), 2);
        assert_eq!(def.supplier_part("distributor"), Some("C2"));
        assert_eq!(def.supplier_part("mouser"), Some("M9"));
        assert_eq!(def.supplier_part("digikey"), None);
    }
}

#[cfg(test)]
mod symbol_v3_tests {
    use super::*;
    use crate::graphic::Graphic;

    fn v2_box() -> SymbolDef {
        let mm = crate::geom::mm;
        SymbolDef {
            pins: vec![
                SymbolPin::new("1", "A", PinType::Passive, Point::new(-mm(3.81), 0)),
                SymbolPin::new("2", "B", PinType::Passive, Point::new(mm(3.81), 0)),
                SymbolPin::new("3", "VCC", PinType::PowerIn, Point::new(0, mm(5.08))),
                SymbolPin::new("4", "GND", PinType::PowerIn, Point::new(0, -mm(5.08))),
                SymbolPin::new("5", "X", PinType::Input, Point::new(0, 0)),
            ],
            body_half_w: mm(1.27),
            body_half_h: mm(2.54),
            graphics: vec![],
        }
    }

    #[test]
    fn upgrade_box_draws_exactly_the_box_and_fits_pins_without_moving_them() {
        let before = v2_box();
        let mut s = before.clone();
        s.upgrade_box();
        assert_eq!(
            s.graphics,
            vec![Graphic::body_box(before.body_half_w, before.body_half_h)]
        );
        let got: Vec<_> = s.pins.iter().map(|p| (p.orientation, p.length)).collect();
        let mm = crate::geom::mm;
        assert_eq!(
            got,
            vec![
                (PinOrientation::Right, mm(2.54)),
                (PinOrientation::Left, mm(2.54)),
                (PinOrientation::Down, mm(2.54)),
                (PinOrientation::Up, mm(2.54)),
                (PinOrientation::Right, 0),
            ]
        );
        for (a, b) in s.pins.iter().zip(&before.pins) {
            assert_eq!(a.position, b.position);
            assert_eq!(
                (&a.number, a.electrical_type),
                (&b.number, b.electrical_type)
            );
        }
        // Idempotent, and a symbol with its own graphics is left alone.
        let again = {
            let mut t = s.clone();
            t.upgrade_box();
            t
        };
        assert_eq!(again, s);
        assert_eq!(
            SymbolDef::boxed(before.pins.clone(), before.body_half_w, before.body_half_h),
            s
        );
    }

    #[test]
    fn v2_pin_json_loads_with_visible_name_and_number() {
        let p: SymbolPin = serde_json::from_str(
            r#"{"number":"1","name":"A","electrical_type":"passive","position":{"x":0,"y":0}}"#,
        )
        .unwrap();
        assert!(p.name_visible && p.number_visible);
        assert_eq!((p.length, p.orientation), (0, PinOrientation::Right));
        let s: SymbolDef =
            serde_json::from_str(r#"{"pins":[],"body_half_w":1,"body_half_h":1}"#).unwrap();
        assert!(s.graphics.is_empty());
    }

    #[test]
    fn invalid_symbol_graphics_fail_validation() {
        let mut def = crate::builtin::components().into_iter().next().unwrap();
        assert!(def.validate().is_empty(), "{:?}", def.validate());
        def.symbol.graphics.push(Graphic::Circle {
            center: Point::new(0, 0),
            radius: 0,
            fill: false,
            stroke: Default::default(),
        });
        assert!(def
            .validate()
            .iter()
            .any(|m| m.contains("symbol graphic") && m.contains("radius")));
    }
}

#[cfg(test)]
mod rating_basis_tests {
    use super::*;

    #[test]
    fn a_rating_needs_a_real_part_and_a_source() {
        let mut d = crate::builtin::get("C_0603").unwrap();
        let mut r = d.ratings[0].clone();
        assert_eq!(d.rating_basis(&r), RatingBasis::Asserted);
        r.source = "https://example.com/datasheet.pdf".into();
        assert_eq!(d.rating_basis(&r), RatingBasis::Asserted, "no part number");
        d.mpn = Some("ABC123".into());
        assert_eq!(d.rating_basis(&r), RatingBasis::Sourced);
        r.source = "unverified, from memory".into();
        assert_eq!(d.rating_basis(&r), RatingBasis::Asserted);
        r.verified = true;
        assert_eq!(d.rating_basis(&r), RatingBasis::Verified);
    }

    #[test]
    fn the_parts_list_states_voltage_and_dielectric() {
        let mut d = crate::builtin::get("C_0603").unwrap();
        assert_eq!(d.rating_text(), "voltage 16 V");
        d.id = "C_0603_50V_X7R".into();
        d.ratings[0].value = 50.0;
        assert_eq!(d.rating_text(), "voltage 50 V, X7R");
    }
}
