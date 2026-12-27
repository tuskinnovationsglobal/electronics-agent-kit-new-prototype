//! Typed design commands. The UI and the AI agent submit exactly these values; there is
//! no other mutation path into EAK-IR.

use crate::conflict::Conflict;
use crate::replicate::{self, Replicate, Replication};
use crate::{schematic_layout, schematic_wires};
use eak_core::geom::{
    point_in_polygon, point_segment_distance, polygon_self_intersects, segments_intersect, to_mm,
};
use eak_core::land_check::{self, Level};
use eak_core::*;
use eak_engineering::circuit_blocks::CircuitBlock;
use eak_engineering::{decoupling, netlist, placer, route_rules, router, schematic_draw};
use eak_validation::fast::{self, State};
use eak_validation::Finding;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Command {
    // ---- project
    SetProjectName {
        name: String,
    },
    AddRequirement {
        text: String,
    },
    /// Set (or, with a null or blank value, remove) a free project property that title blocks
    /// can show (ADR-0040).
    SetProjectProperty {
        key: String,
        #[serde(default)]
        value: Option<String>,
    },
    // ---- structured requirements (schema v9, ADR-0057)
    /// Record one requirement field. `path` is a catalogue key (`supply.input_voltage`), a domain
    /// class (`domain.rf_wireless`) or `<item id>/<field>` (`rail_1a2b/voltage`). The entry is
    /// stamped with the time and the new revision. A value that differs from the recorded one is
    /// kept beside it as a conflict (schema v11, ADR-0060) unless `supersede` replaces it. An agent
    /// can never record CONFIRMED or NOT_APPLICABLE, nor replace a person's decision, and only
    /// `ClassifyDomain` records DERIVED.
    SetRequirementField {
        path: String,
        status: ReqStatus,
        #[serde(default)]
        value: Option<ReqValue>,
        #[serde(default)]
        source: Option<ReqSource>,
        /// Paths a DERIVED value is computed from.
        #[serde(default)]
        derived_from: Vec<String>,
        #[serde(default)]
        owner: Option<String>,
        /// What goes wrong if a NEEDS_CONFIRMATION value is wrong (required for that status).
        #[serde(default)]
        risk_if_wrong: Option<String>,
        #[serde(default)]
        note: Option<String>,
        /// Replace a recorded value (and drop its open conflicts) instead of recording a
        /// different value beside it as a conflict.
        #[serde(default)]
        supersede: bool,
    },
    /// Remove the entry at `path`: the field is UNKNOWN again.
    ClearRequirementField {
        path: String,
    },
    /// Resolve the conflicting values of a requirement (ADR-0060): `keep` 0 keeps the recorded
    /// value, n the n-th conflicting value. The kept value becomes CONFIRMED by `owner`, the person
    /// who resolved it; the others are dropped (undo and the journal keep them). Only a person.
    ResolveRequirementConflict {
        path: String,
        keep: usize,
        owner: String,
        #[serde(default)]
        note: Option<String>,
    },
    /// Run the deterministic domain classifier (`eak_engineering::domain`, ADR-0060) on the
    /// requirement record and record its result as the `domain.*` entries: DERIVED where strong
    /// firm evidence exists, NEEDS_CONFIRMATION where it is weak, and a conflict where evidence
    /// points both ways. A person's decision is never replaced; a disagreement is kept beside it.
    ClassifyDomain,
    /// Add a rail or interface (no `item_id`), or rename / re-parent one. Only a rail has a
    /// parent: the rail it is generated from.
    UpsertRequirementItem {
        #[serde(default)]
        item_id: Option<Id>,
        kind: ReqItemKind,
        name: String,
        #[serde(default)]
        parent: Option<Id>,
    },
    /// Remove a rail or interface and its recorded fields.
    DeleteRequirementItem {
        item_id: Id,
    },
    // ---- library
    /// Copy a built-in library component definition into the project library.
    ImportLibraryComponent {
        component_id: String,
    },
    /// Add or replace a user-authored component definition (symbol + footprint editor output).
    UpsertComponentDefinition {
        definition: Box<ComponentDef>,
    },
    /// Edit the supplier-facing properties of a project library component. `None` (or a blank
    /// string) clears a field. Provenance, ratings and geometry are never touched.
    SetComponentProperties {
        component_id: String,
        manufacturer: Option<String>,
        mpn: Option<String>,
        distributor: Option<String>,
        datasheet: Option<String>,
    },
    /// Assign a different footprint (with its symbol-pin -> pad map) to a project library
    /// component. Refused while PCB footprints of the component exist (re-sync first).
    AssignComponentFootprint {
        component_id: String,
        footprint: FootprintDef,
        pin_map: BTreeMap<String, Vec<String>>,
    },
    /// Set (or clear with null, back to the board default) one pad's solder-mask and paste
    /// expansion in a project library footprint (schema v5, ADR-0044). Allowed while the part is
    /// placed: mask openings and stencil apertures change, copper and connectivity do not.
    SetPadExpansion {
        component_id: String,
        pad: String,
        mask_expansion: Option<Nm>,
        paste_expansion: Option<Nm>,
    },
    // ---- schematic
    AddSheet {
        name: String,
    },
    /// Rename a sheet (ADR-0043). Names are unique; nets named only by local labels on the
    /// sheet (`<sheet>/<label>`) follow the new name everywhere the PCB and the constraints
    /// refer to them, so connectivity and the board stay as they were.
    RenameSheet {
        sheet_id: Id,
        name: String,
    },
    /// Delete an empty sheet (ADR-0043). Refused while anything is on it and for the last
    /// sheet; to delete a sheet with its contents, submit a `Batch` that deletes them first.
    DeleteSheet {
        sheet_id: Id,
    },
    /// Put the sheets in this order (ADR-0043): every sheet id exactly once.
    ReorderSheets {
        sheet_ids: Vec<Id>,
    },
    /// `LayoutSchematic` (ADR-0112). On a sheet with buses, which that does not take, arrange the
    /// symbols on a 2.54 mm grid; wires and labels follow or are drawn again. Refused, with
    /// nothing changed, when the symbols do not fit or the netlist would differ.
    TidySheet {
        #[serde(default)]
        sheet_id: Option<Id>,
    },
    /// Draw a proven application circuit (USB-C sink, LDO, MCU minimum system, ...) from typed
    /// parameters (ADR-0077). It expands into PlaceSymbol, ConnectPins, LabelPin, SetNoConnect,
    /// SetNetVoltage, SetNetCurrent and Group steps of this one revision; refused, with nothing
    /// changed, when the resulting netlist is not exactly the planned one.
    AddCircuitBlock {
        #[serde(default)]
        sheet_id: Option<Id>,
        block: Box<CircuitBlock>,
        /// Block port -> net name; omitted ports use their default net.
        #[serde(default)]
        net_bindings: BTreeMap<String, String>,
        /// Top-left corner; omit for the first free area of the sheet.
        #[serde(default)]
        position: Option<Point>,
        /// Chip size of resistors and capacitors (0402 to 1210); omit for 0603.
        #[serde(default)]
        passive_size: Option<String>,
    },
    /// Place and wire a sheet again from its netlist (ADR-0076): functional blocks, decoupling
    /// capacitors beside the pins they serve, orthogonal wires, labels and power ports on stubs.
    /// It takes a larger sheet or adds sheets when the parts need them (ADR-0112). Refused, with
    /// nothing changed, when the sheet has buses or the netlist would differ. The symbols in
    /// `keep`, or all but those in `only`, stay as they are with the wires between them, and the
    /// rest is arranged round them (ADR-0134). Give one of the two or neither.
    LayoutSchematic {
        #[serde(default)]
        sheet_id: Option<Id>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keep: Vec<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<Vec<Id>>,
    },
    /// Place a symbol. Refused when `position` is off the sheet (ADR-0084).
    PlaceSymbol {
        sheet_id: Option<Id>,
        component_id: String,
        position: Point,
        #[serde(default)]
        rotation: Rotation,
        #[serde(default)]
        refdes: Option<String>,
        #[serde(default)]
        value: Option<String>,
        /// Mirror the symbol about its local Y axis before it is rotated, as the IR stores it.
        #[serde(default, skip_serializing_if = "is_false")]
        mirror: bool,
        /// Pin numbers to mark as intentionally unconnected in the same step (a pasted copy).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        no_connects: Vec<String>,
    },
    /// Move a symbol; its wires and labels follow, so every pin stays on its net. The same holds
    /// for `RotateSymbol` and `FlipSymbol`. In a `Batch` that edits wires, labels or buses itself
    /// (`edits_wiring`) nothing follows: the batch says where they go.
    MoveSymbol {
        symbol_id: Id,
        position: Point,
    },
    RotateSymbol {
        symbol_id: Id,
        rotation: Rotation,
    },
    /// Mirror a symbol about a sheet axis through its origin (ADR-0016). Pins move with the body
    /// and the wires follow, as for a move.
    FlipSymbol {
        symbol_id: Id,
        axis: FlipAxis,
    },
    /// Set the value. A tolerance in the text (`49.9 1%`) or in `tolerance_pct` is stored beside it
    /// (ADR-0130); stated in neither it stays as it was, 0 removes it.
    SetSymbolValue {
        symbol_id: Id,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance_pct: Option<f64>,
    },
    /// State how this circuit uses a pin that can work more than one way (ADR-0130), or null for
    /// what the library says. Refused when the library's pin type cannot work that way.
    SetPinUse {
        symbol_id: Id,
        pin: String,
        #[serde(default, rename = "use")]
        pin_use: Option<PinUse>,
    },
    /// Declare the output net of a converter EAK does not recognise, or null to forget it
    /// (ADR-0130). Only a person: the output capacitor check then looks at that net.
    SetConverterOutput {
        symbol_id: Id,
        #[serde(default)]
        net: Option<String>,
    },
    SetRefdes {
        symbol_id: Id,
        refdes: String,
    },
    DeleteSymbol {
        symbol_id: Id,
    },
    AddWire {
        sheet_id: Option<Id>,
        a: Point,
        b: Point,
    },
    DeleteWire {
        wire_id: Id,
    },
    /// Set both end points of a wire (whole-wire moves and rubber-banding when a selection is
    /// dragged; ADR-0013).
    MoveWire {
        wire_id: Id,
        a: Point,
        b: Point,
    },
    /// Wire two pins with horizontal and vertical segments around symbols and other nets; refused
    /// only when every way touches another net.
    ConnectPins {
        a_symbol: Id,
        a_pin: String,
        b_symbol: Id,
        b_pin: String,
    },
    AddNetLabel {
        sheet_id: Option<Id>,
        name: String,
        position: Point,
        #[serde(default)]
        kind: LabelKind,
        /// How far the label reaches; omit for global (ADR-0040).
        #[serde(default)]
        scope: NetScope,
        /// Drawing style of a power port (power labels only).
        #[serde(default)]
        power_style: Option<PowerStyle>,
        /// Direction the name grows in; omit for automatic (ADR-0084).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orientation: Option<LabelOrientation>,
    },
    /// Connect a label to a pin (ADR-0084): a short wire stub leaves the pin away from the body
    /// and the label sits on its end, its name growing outwards. The label goes on the pin itself
    /// when the pin is already wired or a stub would touch something else. `created` lists the
    /// label first, then the stub.
    LabelPin {
        symbol_id: Id,
        pin: String,
        name: String,
        #[serde(default)]
        kind: LabelKind,
        #[serde(default)]
        scope: NetScope,
        #[serde(default)]
        power_style: Option<PowerStyle>,
    },
    /// Change how far a net label reaches: local (its sheet), global or off-page (ADR-0040).
    SetNetLabelScope {
        label_id: Id,
        scope: NetScope,
    },
    /// Change a net label between a net label and a power port in place: same id, name,
    /// position, scope, power style and group (ADR-0049). A power style is kept but only drawn
    /// while the label is a power port.
    SetNetLabelKind {
        label_id: Id,
        kind: LabelKind,
    },
    /// Set or clear (null) the drawing style of a power port.
    SetPowerPortStyle {
        label_id: Id,
        #[serde(default)]
        style: Option<PowerStyle>,
    },
    /// Show or hide one text field of a placed symbol.
    SetFieldVisibility {
        symbol_id: Id,
        field: SymbolField,
        visible: bool,
    },
    /// Set the direction a net label's name grows in, or null for automatic (ADR-0084).
    SetNetLabelOrientation {
        label_id: Id,
        #[serde(default)]
        orientation: Option<LabelOrientation>,
    },
    /// Move one text field of a placed symbol, or null to place it automatically (ADR-0084).
    SetFieldPlacement {
        symbol_id: Id,
        field: SymbolField,
        #[serde(default)]
        placement: Option<FieldPlacement>,
    },
    /// Record the pin a decoupling capacitor serves, or null to forget it (ADR-0113). The pin must
    /// be on the supply net of the capacitor. Connectivity does not change; `LayoutSchematic`
    /// draws the capacitor there.
    SetServedPin {
        capacitor_id: Id,
        #[serde(default)]
        serves: Option<ServedPin>,
    },
    /// Draw a named bus (`D[0..7]`, `{SDA,SCL}`) as a polyline. A bus is not a conductor:
    /// members connect through named wires on bus entries (ADR-0040).
    AddBus {
        sheet_id: Option<Id>,
        name: String,
        points: Vec<Point>,
        /// Bus entries to add with the bus, each as its bus point and wire point (a pasted copy).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entries: Vec<(Point, Point)>,
    },
    /// Replace a bus's polyline (move or reshape it). Entries left off the new path are
    /// reported by ERC-019.
    MoveBus {
        bus_id: Id,
        points: Vec<Point>,
    },
    /// Delete a bus and its bus entries.
    DeleteBus {
        bus_id: Id,
    },
    /// Join a member wire to a bus: `bus_point` must lie on the bus, a wire attaches at
    /// `wire_point`.
    AddBusEntry {
        bus_id: Id,
        bus_point: Point,
        wire_point: Point,
    },
    MoveBusEntry {
        entry_id: Id,
        bus_point: Point,
        wire_point: Point,
    },
    DeleteBusEntry {
        entry_id: Id,
    },
    /// Draw a line, shape or text on a sheet (drawing only, never connectivity).
    AddSheetGraphic {
        sheet_id: Option<Id>,
        graphic: Graphic,
    },
    /// Move a sheet drawing by `by`.
    MoveSheetGraphic {
        graphic_id: Id,
        by: Point,
    },
    DeleteSheetGraphic {
        graphic_id: Id,
    },
    /// Set a sheet's border, zones and title block, or remove them (null).
    SetSheetFormat {
        sheet_id: Id,
        #[serde(default)]
        format: Option<DrawingFormat>,
    },
    /// Set the page size of a sheet (ADR-0084). Nothing on the sheet moves; symbols left off the
    /// page are reported as a warning.
    SetSheetSize {
        sheet_id: Id,
        width: Nm,
        height: Nm,
    },
    DeleteNetLabel {
        label_id: Id,
    },
    MoveNetLabel {
        label_id: Id,
        position: Point,
    },
    /// Rename a net label in place: same id, position, kind, scope and style (ADR-0045). PCB
    /// copper and constraints that named a net the rename changes follow the new name.
    RenameNetLabel {
        label_id: Id,
        name: String,
    },
    /// Group symbols, wires and net labels of one sheet so they select and move together
    /// (ADR-0045). Refused for fewer than two objects, objects on different sheets, or an
    /// object that is already in a group. Omit `name` for the next free "Group N".
    Group {
        members: Vec<Id>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Dissolve a group; its objects stay exactly where they are.
    Ungroup {
        group_id: Id,
    },
    /// Mark a pin as intentionally unconnected. Refused (nothing to do) when the pin already
    /// carries a no-connect marker, so a pin never gets two.
    SetNoConnect {
        symbol_id: Id,
        pin: String,
    },
    /// Remove a no-connect marker (ADR-0038).
    DeleteNoConnect {
        no_connect_id: Id,
    },
    /// Assign reference designators (options: Phase 1 B5, ADR-0046). `scope`: `unannotated`
    /// (the default: designators ending in '?' or empty), `all`, or `selection` (`symbols`).
    /// Numbering follows the sheet order, then `order` as the sheet is read: `across` (the
    /// default: rows from the top, each left to right) or `down` (columns from the left, each top
    /// to bottom). `reset` returns the designators in scope to `<prefix>?` instead.
    /// A designator outside the scope is never changed or reused. `{"type":"Annotate"}` keeps
    /// its old meaning.
    Annotate {
        #[serde(default)]
        order: AnnotateOrder,
        #[serde(default)]
        scope: AnnotateScope,
        #[serde(default)]
        symbols: Vec<Id>,
        #[serde(default)]
        reset: bool,
    },
    // ---- PCB
    SetBoardOutline {
        points: Vec<Point>,
    },
    SetStackup {
        stackup: Stackup,
    },
    /// Change the board to `count` copper layers (even, 2..=16) on the matching stackup template
    /// (ADR-0082). Layers are added and removed just above the bottom layer, so a layer that stays
    /// keeps its name, its copper and its edited copper weight, permittivity, kind and dielectric
    /// (`Stackup::with_layer_count`). Keeps the declared board thickness unless `board_thickness`
    /// is given. Refused if a removed layer carries tracks, vias, zones or regions, unless `force`
    /// deletes them. `reset` drops the edits and takes the template as it is.
    SetLayerCount {
        count: u8,
        #[serde(default)]
        board_thickness: Option<Nm>,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        reset: bool,
    },
    /// Forward-annotate: create/update/remove footprints and pad nets from the schematic.
    SyncSchematicToPcb,
    /// Forward-annotate only the chosen `changes` of what `SyncSchematicToPcb` would do now,
    /// as one revision (ADR-0042). Refused if a chosen change is not part of the current sync
    /// (the preview it came from is out of date) or a pad net is chosen without its new footprint.
    SyncSchematicToPcbSelected {
        changes: Vec<SyncChange>,
    },
    MoveFootprint {
        footprint_id: Id,
        position: Point,
        #[serde(default)]
        rotation: Option<Rotation>,
        #[serde(default)]
        side: Option<Side>,
    },
    /// Move several footprints as one, keeping their arrangement (ADR-0132): turned by `rotate`
    /// about the middle of the box around them, then shifted by `by`. All of them or none.
    MoveFootprints {
        footprint_ids: Vec<Id>,
        by: Point,
        #[serde(default)]
        rotate: Option<Rotation>,
    },
    /// Lay the placement and routing of one channel again for another one (ADR-0135): the pairing
    /// comes from the circuit or is given. All of it or nothing.
    ReplicateLayout(Box<Replicate>),
    SetFootprintLocked {
        footprint_id: Id,
        locked: bool,
    },
    AddTrack {
        layer: CopperLayer,
        a: Point,
        b: Point,
        #[serde(default)]
        width: Option<Nm>,
        net: String,
        /// Make the track an arc from `a` to `b` of this sweep in degrees (positive
        /// counter-clockwise); omit for a straight track (ADR-0042).
        #[serde(default)]
        arc_deg: Option<f64>,
    },
    /// Lay many straight tracks as one edit (ADR-0133): each path is one track per pair of
    /// neighbouring points. All of them or none; the same rules as `AddTrack`.
    AddTracks {
        tracks: Vec<TrackPath>,
    },
    DeleteTrack {
        track_id: Id,
    },
    /// Drag a track segment by `by`; ends of same-net tracks on the same layer that met its old
    /// ends follow it, so the route stays joined (ADR-0042).
    MoveTrack {
        track_id: Id,
        by: Point,
    },
    /// Change a track's width, layer, end points or arc sweep (`arc_deg: 0` makes it straight).
    /// Omitted fields keep their value (ADR-0042).
    EditTrack {
        track_id: Id,
        #[serde(default)]
        width: Option<Nm>,
        #[serde(default)]
        layer: Option<CopperLayer>,
        #[serde(default)]
        a: Option<Point>,
        #[serde(default)]
        b: Option<Point>,
        #[serde(default)]
        arc_deg: Option<f64>,
    },
    AddVia {
        position: Point,
        net: String,
        #[serde(default)]
        drill: Option<Nm>,
        #[serde(default)]
        diameter: Option<Nm>,
        /// First layer of the barrel; omit for a through via (top to bottom). A blind or buried
        /// span is refused unless `SetViaSpans` declared it (ADR-0070).
        #[serde(default)]
        from: Option<CopperLayer>,
        /// Last layer of the barrel; omit for a through via.
        #[serde(default)]
        to: Option<CopperLayer>,
    },
    /// Place many vias as one edit (ADR-0133). `net`, sizes and span hold for every via that does
    /// not give its own. All of them or none; the same rules as `AddVia`.
    AddVias {
        vias: Vec<ViaSpot>,
        #[serde(default)]
        net: Option<String>,
        #[serde(default)]
        drill: Option<Nm>,
        #[serde(default)]
        diameter: Option<Nm>,
        #[serde(default)]
        from: Option<CopperLayer>,
        #[serde(default)]
        to: Option<CopperLayer>,
    },
    DeleteVia {
        via_id: Id,
    },
    /// Move a via; ends of same-net tracks on the layers it spans that ended on it are dragged
    /// with it (ADR-0042).
    MoveVia {
        via_id: Id,
        position: Point,
    },
    AddZone {
        layer: CopperLayer,
        net: String,
        outline: Vec<Point>,
        clearance: Option<Nm>,
    },
    DeleteZone {
        zone_id: Id,
    },
    /// Change a zone's outline, net, layer or clearance; omitted fields keep their value
    /// (ADR-0042).
    EditZone {
        zone_id: Id,
        #[serde(default)]
        outline: Option<Vec<Point>>,
        #[serde(default)]
        net: Option<String>,
        #[serde(default)]
        layer: Option<CopperLayer>,
        #[serde(default)]
        clearance: Option<Nm>,
    },
    /// Remove a footprint from the board (refused while locked). Its tracks stay; while its
    /// symbol exists, the next schematic → PCB sync places it again (ADR-0042).
    DeleteFootprint {
        footprint_id: Id,
    },
    /// Add a keep-out and/or constraint region (ADR-0042). `layers` empty or omitted = every
    /// copper layer; `forbid` lists what may not be inside; the width limits apply to tracks
    /// inside. At least one keep-out object or width limit is required.
    AddRegion {
        #[serde(default)]
        name: Option<String>,
        outline: Vec<Point>,
        #[serde(default)]
        layers: Vec<CopperLayer>,
        #[serde(default)]
        forbid: Vec<RegionObject>,
        #[serde(default)]
        min_track_width: Option<Nm>,
        #[serde(default)]
        max_track_width: Option<Nm>,
    },
    DeleteRegion {
        region_id: Id,
    },
    /// Plan a part of the board for the parts of some sheets (ADR-0132); replaces the floorplan
    /// zone of the same name. `sheets` are sheet ids or names. The area budget and the placement
    /// analysis follow the floorplan; it restricts nothing.
    UpsertFloorZone {
        name: String,
        outline: Vec<Point>,
        #[serde(default)]
        owner: Option<String>,
        #[serde(default)]
        sheets: Vec<String>,
    },
    /// Remove a floorplan zone, by name or id (ADR-0132).
    DeleteFloorZone {
        zone: String,
    },
    /// How full of courtyards an area may be in the area budget, in percent; null = EAK's default
    /// (ADR-0132).
    SetCourtyardFillLimit {
        percent: Option<f64>,
    },
    /// Add text on a silk or documentation layer (ADR-0042).
    AddPcbText {
        layer: DrawLayer,
        position: Point,
        text: String,
        /// Character height; omit for 1 mm.
        #[serde(default)]
        size: Option<Nm>,
        /// Stroke width; omit for the 0.16 mm legend width.
        #[serde(default)]
        stroke_width: Option<Nm>,
        #[serde(default)]
        rotation: Option<Rotation>,
    },
    MovePcbText {
        text_id: Id,
        position: Point,
        #[serde(default)]
        rotation: Option<Rotation>,
    },
    /// Change a board text; omitted fields keep their value (ADR-0132).
    EditPcbText {
        text_id: Id,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        size: Option<Nm>,
        #[serde(default)]
        stroke_width: Option<Nm>,
        #[serde(default)]
        layer: Option<DrawLayer>,
    },
    DeletePcbText {
        text_id: Id,
    },
    /// Add an aligned linear dimension of `a`-`b` (ADR-0042); defaults: documentation layer,
    /// no offset, millimetres, 2 decimals, 1 mm text.
    AddDimension {
        #[serde(default)]
        layer: Option<DrawLayer>,
        a: Point,
        b: Point,
        #[serde(default)]
        offset: Option<Nm>,
        #[serde(default)]
        unit: Option<DimensionUnit>,
        #[serde(default)]
        precision: Option<u8>,
        #[serde(default)]
        text_size: Option<Nm>,
    },
    DeleteDimension {
        dimension_id: Id,
    },
    /// Add a hole milled through the board, inside the board outline (ADR-0042).
    AddBoardCutout {
        outline: Vec<Point>,
    },
    DeleteBoardCutout {
        cutout_id: Id,
    },
    /// Make board outline edge `edge` (from vertex `edge` to the next) an arc of `sweep_deg`
    /// degrees, positive counter-clockwise; `null` or 0 makes it straight (ADR-0042).
    SetOutlineArc {
        edge: usize,
        #[serde(default)]
        sweep_deg: Option<f64>,
    },
    /// Place the unlocked footprints by layout rules (ADR-0081): connectors, switches and antenna
    /// modules on the board edge facing out, ICs by signal flow, supporting parts at the pin they
    /// serve, then a bounded improvement. Locked footprints never move.
    AutoPlace {
        /// Position grid of ICs and larger parts; default 0.5 mm.
        #[serde(default)]
        grid: Option<Nm>,
        /// Keep every footprint that is already on the board and place only the others.
        #[serde(default)]
        only_unplaced: bool,
        /// Allow surface-mount passives on the bottom side (default: one side).
        #[serde(default)]
        bottom_passives: bool,
    },
    /// Route the open connections (of `nets` only, if given). Every option may be left out.
    AutoRoute {
        #[serde(default)]
        nets: Option<Vec<String>>,
        #[serde(flatten)]
        options: AutoRouteOptions,
    },
    /// Lay the fan-out plan of a ball grid (ADR-0126): a via and a short track for every ball that
    /// needs and has room for them.
    ApplyFanout {
        footprint_id: Id,
        #[serde(default)]
        layers: Option<Vec<CopperLayer>>,
        #[serde(default)]
        via: Option<eak_engineering::fanout::ViaSize>,
        #[serde(default)]
        priority_nets: Vec<String>,
        /// See [`AutoRouteOptions::hold`]: balls of a held net are left alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold: Option<RouteHold>,
    },
    /// Route one declared differential pair coupled (ADR-0126), or refuse with the reason: it is
    /// never routed as two single nets.
    RouteDiffPair {
        /// Either net of the pair.
        pair: String,
        /// Layer for the coupled part; with `via_points` the layer between them.
        #[serde(default)]
        layer: Option<CopperLayer>,
        /// Where the pair changes layer, in order.
        #[serde(default)]
        via_points: Option<Vec<Point>>,
        /// A routed net whose length the pair should have.
        #[serde(default)]
        match_to: Option<String>,
        /// See [`AutoRouteOptions::hold`]; a pair that is held itself never gets here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold: Option<RouteHold>,
    },
    /// Lengthen the tracks of a routed net, or of the short nets of a length group, with bumps
    /// (ADR-0126). Nothing is shortened.
    TuneLength {
        #[serde(default)]
        net: Option<String>,
        /// Name of a length group, instead of `net`.
        #[serde(default)]
        group: Option<String>,
        /// Omit for a group: its longest net.
        #[serde(default)]
        target: Option<Nm>,
        /// Omit for a group: the one it declares.
        #[serde(default)]
        tolerance: Option<Nm>,
        /// See [`AutoRouteOptions::hold`]; a net that is held itself never gets here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold: Option<RouteHold>,
    },
    /// Remove all tracks and vias (optionally of one net).
    ClearRouting {
        #[serde(default)]
        net: Option<String>,
    },
    /// Stitch copper pours (DESK `stitch_orphans`): an escape via and pad-to-via track for each
    /// SMD pad of the zone net its own layer's fill does not reach, and a stitching via for each
    /// fill island with no via. Needs a zone of the net on two or more layers.
    StitchZones {
        #[serde(default)]
        net: Option<String>,
        /// Only the pads and pour islands in here, with all new copper inside, as in `AutoRoute`
        /// (ADR-0126).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<router::RouteRegion>,
        /// Answer with what the run would do and write nothing.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dry_run: bool,
    },
    // ---- constraints / manufacturing
    /// Change board rules: a `None` field is left unchanged. `max_component_height` is optional
    /// in the IR, so `clear_max_component_height` removes the limit (ADR-0050); giving both is
    /// refused.
    SetDesignRules {
        min_track_width: Option<Nm>,
        min_clearance: Option<Nm>,
        min_drill: Option<Nm>,
        min_annular_ring: Option<Nm>,
        board_edge_clearance: Option<Nm>,
        default_track_width: Option<Nm>,
        default_clearance: Option<Nm>,
        temp_rise_c: Option<f64>,
        max_component_height: Option<Nm>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear_max_component_height: bool,
    },
    /// Add a net class or replace the one of the same name. An omitted `target_z0_ohm` keeps the
    /// stored target, so a caller that does not know the field cannot drop it; `clear_target_z0`
    /// removes it (ADR-0082).
    UpsertNetClass {
        class: NetClass,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        clear_target_z0: bool,
    },
    SetNetCurrent {
        net: String,
        amps: Option<f64>,
    },
    /// Declare what single pins draw from their net or deliver to it (ADR-0127), or null to forget
    /// it. `amps` is the current of each pin named, 0 for a pin that only senses. With the loads
    /// known, DRC-008 and DRC-027 hold each track and via to the current it carries.
    SetPinCurrent {
        symbol_id: Id,
        /// Pin numbers; several pins of a part in one call.
        pins: Vec<String>,
        amps: Option<f64>,
        #[serde(default)]
        flow: PinFlow,
    },
    SetNetVoltage {
        net: String,
        volts: Option<f64>,
    },
    /// Enable or disable one rule and/or override its report severity (ADR-0046, AD-8);
    /// `config: None` clears it back to the default. A rule id no check declares is refused,
    /// so a typo cannot silently configure nothing. A disabled rule is reported as `DISABLED`.
    SetRuleConfig {
        rule_id: String,
        #[serde(default)]
        config: Option<RuleConfig>,
    },
    /// Set (`Some`) or clear (`None`) one clearance-matrix cell (Phase 1 C5, ADR-0046). The
    /// pair is unordered.
    SetClearanceCell {
        a: ObjectClass,
        b: ObjectClass,
        #[serde(default)]
        clearance: Option<Nm>,
    },
    /// Set or clear the minimum copper clearance between two nets (Phase 1 C5, ADR-0046).
    SetNetPairClearance {
        net_a: String,
        net_b: String,
        #[serde(default)]
        clearance: Option<Nm>,
    },
    /// Declare a circuit that insulation separates from the others, or replace the one of that name
    /// (ADR-0110). An empty net list removes it and its barriers.
    SetIsolationDomain {
        domain: IsolationDomain,
    },
    /// Set (`Some`) or clear (`None`) the insulation between two isolation domains, in either order
    /// (ADR-0110). `test_v_rms` is the test voltage it must withstand.
    SetIsolationBarrier {
        a: String,
        b: String,
        #[serde(default)]
        insulation: Option<InsulationKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test_v_rms: Option<f64>,
    },
    /// Declare a differential pair (schema v8, ADR-0055); replaces any pair sharing either net.
    SetDiffPair {
        rule: DiffPairRule,
    },
    /// Remove the differential pair that contains `net`.
    DeleteDiffPair {
        net: String,
    },
    /// Declare nets whose track lengths have to match (schema v14, ADR-0099); replaces the group of
    /// the same name.
    SetLengthGroup {
        rule: LengthGroupRule,
    },
    /// Remove the length group `name`.
    DeleteLengthGroup {
        name: String,
    },
    /// Replace the via spans the router may use besides through vias (schema v8, ADR-0055).
    SetViaSpans {
        #[serde(default)]
        spans: Vec<ViaSpanRule>,
    },
    /// Replace the engineering-check inputs (schema v8, ADR-0055): the command carries the whole
    /// set, and an omitted field is cleared (undeclared).
    SetEngineeringInputs {
        #[serde(default)]
        ambient_temp_c: Option<f64>,
        #[serde(default)]
        via_plating_um: Option<f64>,
        #[serde(default)]
        net_max_drop_v: BTreeMap<String, f64>,
        #[serde(default)]
        part_dissipation_w: BTreeMap<String, f64>,
        #[serde(default)]
        insulation: Option<Insulation>,
        #[serde(default)]
        enclosure: Option<Enclosure>,
        /// Largest return-via distance (ADR-0059): omitted = keep the current value, `null` =
        /// clear it, a number = set it. Callers that predate v10 keep it by not sending it.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        return_via_max_distance: Option<Option<Nm>>,
        /// Narrowest plane neck (ADR-0059): omitted = keep, `null` = clear, a number = set.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        plane_min_neck_width: Option<Option<Nm>>,
    },
    SetManufacturing {
        config: ManufacturingConfig,
    },
    /// Save the route tool's options (corners, obstacle mode, width, via, loop removal) with
    /// the board, so they survive closing the project (schema v5, ADR-0044).
    SetRoutingOptions {
        options: RoutingOptions,
    },
    // ---- compound
    /// Apply several commands in order as one transaction: all succeed or nothing changes,
    /// and the result is one revision and one undo step (ADR-0013). Batches do not nest.
    Batch {
        commands: Vec<Command>,
        /// Human-readable description for the history (e.g. "Move 3 objects").
        #[serde(default)]
        label: Option<String>,
        /// Refuse the whole batch when it would bring a new finding of one of these rules of the
        /// fast DRC tier (ADR-0123). Empty: the batch is not judged.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reject_if_new: Vec<String>,
    },
}

/// A finding a batch would bring, with the nets of the objects it names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewFinding {
    #[serde(flatten)]
    pub finding: Finding,
    pub nets: Vec<String>,
}

/// The nets of the objects `f` names; of a part, those the message names.
fn nets_of(p: &Project, f: &Finding) -> Vec<String> {
    let mut out = BTreeSet::new();
    for id in &f.objects {
        let pcb = &p.pcb;
        out.extend(pcb.tracks.get(id).map(|t| t.net.clone()));
        out.extend(pcb.vias.get(id).map(|v| v.net.clone()));
        out.extend(pcb.zones.get(id).map(|z| z.net.clone()));
        let pads = pcb
            .footprints
            .get(id)
            .into_iter()
            .flat_map(|x| x.pad_nets.values());
        out.extend(
            pads.filter(|n| f.message.contains(&format!("({n})")))
                .cloned(),
        );
    }
    out.into_iter().filter(|n| !n.is_empty()).collect()
}

/// The findings of `rules` that `after` has and `before` had not, as a refusal.
pub fn reject_new(before: &Project, after: &Project, rules: &[String]) -> Result<(), CommandError> {
    if rules.is_empty() {
        return Ok(());
    }
    let wanted = guard_rules(rules)?;
    let (a, b) = (State::new(before), State::new(after));
    let findings = fast::changes(&a, &b, &wanted).new;
    if findings.is_empty() {
        return Ok(());
    }
    let shown: Vec<&str> = findings
        .iter()
        .take(3)
        .map(|f| f.message.as_str())
        .collect();
    let more = match findings.len() - shown.len() {
        0 => String::new(),
        n => format!("; and {n} more"),
    };
    Err(CommandError::NewFindings {
        message: format!(
            "it would bring {} new finding(s) of {}: {}{more}",
            findings.len(),
            rules.join(", "),
            shown.join("; ")
        ),
        findings: findings
            .iter()
            .map(|f| NewFinding {
                nets: nets_of(after, f),
                finding: f.clone(),
            })
            .collect(),
    })
}

/// The rules a batch can be held to, or what is wrong with them.
fn guard_rules(rules: &[String]) -> Result<Vec<&str>, CommandError> {
    match rules.iter().find(|r| !fast::RULES.contains(&r.as_str())) {
        None => Ok(rules.iter().map(String::as_str).collect()),
        Some(r) => Err(CommandError::Invalid(format!(
            "reject_if_new: {r} is not a rule a batch can be held to; those are {}",
            fast::RULES.join(", ")
        ))),
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Shortest and longest side of a schematic sheet.
pub const SHEET_SIDE: (Nm, Nm) = (50_000_000, 2_000_000_000);

/// Most commands a single `Batch` may carry.
pub const MAX_BATCH: usize = 1000;
/// Most paths one `AddTracks` may carry.
pub const MAX_TRACK_PATHS: usize = 2000;
/// Most points of one path of `AddTracks`.
pub const MAX_PATH_POINTS: usize = 1000;
/// Most tracks one `AddTracks` may lay, over all its paths.
pub const MAX_TRACKS: usize = 5000;
/// Most vias one `AddVias` may carry.
pub const MAX_VIAS: usize = 5000;

/// One path of `AddTracks`: straight tracks from point to point on one layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackPath {
    pub net: String,
    pub layer: CopperLayer,
    /// Unset = the width of the net's class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<Nm>,
    pub points: Vec<Point>,
}

/// One via of `AddVias`; an unset field takes the command's value, then the net class's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViaSpot {
    pub position: Point,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill: Option<Nm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter: Option<Nm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<CopperLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<CopperLayer>,
}

/// The error of one step or item, saying which one it is about; its kind stays.
fn within(what: &str, e: CommandError) -> CommandError {
    let msg = format!("{what}: {e}");
    match e {
        CommandError::NotFound(_) => CommandError::NotFound(msg),
        CommandError::Precondition(_) => CommandError::Precondition(msg),
        CommandError::NothingTo(_) => CommandError::NothingTo(msg),
        _ => CommandError::Invalid(msg),
    }
}

/// Refuse a list that is empty or longer than `most`.
fn count_ok(what: &str, n: usize, most: usize) -> Result<(), CommandError> {
    if (1..=most).contains(&n) {
        return Ok(());
    }
    Err(CommandError::Invalid(format!(
        "{n} {what}; one command takes 1 to {most}"
    )))
}

/// Warnings of many items, each text once with the first item it is about.
#[derive(Default)]
struct Told(BTreeMap<String, (String, usize)>);

impl Told {
    fn add(&mut self, item: &str, warnings: Vec<String>) {
        for w in warnings {
            self.0.entry(w).or_insert((item.to_string(), 0)).1 += 1;
        }
    }

    fn lines(self) -> impl Iterator<Item = String> {
        self.0.into_iter().map(|(w, (first, n))| match n {
            1 => format!("{first}: {w}"),
            n => format!("{first} and {} more: {w}", n - 1),
        })
    }
}

/// Numbering order of `Annotate` within each sheet (sheets in their order).
/// Optional settings of `AutoRoute` (ADR-0080); an unset field takes the router's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRouteOptions {
    /// Routing grid pitch; unset = chosen by board size (0.05 to 0.25 mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<Nm>,
    /// Most routing passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_passes: Option<usize>,
    /// Search effort in millions of grid steps (a work limit, not seconds, so the result does
    /// not depend on the machine).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<u64>,
    /// Seconds after which the search stops with what it has routed (default 120, or 0.4 for each pad with a
    /// net if that is more).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_seconds: Option<u64>,
    /// Signal layers to route on; unset = all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<CopperLayer>>,
    /// Preferred directions; other layers alternate horizontal and vertical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directions: Option<Vec<router::LayerDirection>>,
    /// Route only between pads whose centres lie inside, and keep new copper inside (ADR-0126).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<router::RouteRegion>,
    /// Never move copper that is already there (default true). False: tracks of less important
    /// nets may be pushed aside for a connection that finds no other way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_existing: Option<bool>,
    /// Keep what was routed when some connections stay open (default true). False: all or nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_partial: Option<bool>,
    /// Answer with what the run would do and write nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_run: bool,
    /// What the routing gate holds back from this run (ADR-0122). The harness sets it; it is in no
    /// tool schema, and it only ever takes nets and room away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<RouteHold>,
}

/// Nets and areas an automatic run leaves alone because of an open placement finding (ADR-0122).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteHold {
    /// Nets with a pad on a part the finding names.
    pub nets: Vec<String>,
    pub areas: Vec<HeldArea>,
}

/// No new track or via enters this area.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldArea {
    /// The finding it belongs to.
    pub finding: String,
    /// Empty = every copper layer.
    pub layers: Vec<CopperLayer>,
    pub outline: Vec<Point>,
}

impl RouteHold {
    /// Whether an area for `net` with this outline would touch what is held.
    fn meets(&self, net: &str, outline: &[Point]) -> bool {
        let Some(b) = Rect::from_points(outline) else {
            return false;
        };
        let mut held = self
            .areas
            .iter()
            .filter_map(|a| Rect::from_points(&a.outline));
        self.nets.iter().any(|n| n == net) || held.any(|a| a.intersects(&b))
    }

    /// The nets the run may route: those asked for (or all) without the held ones.
    fn allowed(&self, p: &Project, asked: &Option<Vec<String>>) -> Vec<String> {
        let all: BTreeSet<String> = match asked {
            Some(nets) => nets.iter().cloned().collect(),
            None => p
                .pcb
                .footprints
                .values()
                .flat_map(|f| f.pad_nets.values().cloned())
                .collect(),
        };
        all.into_iter().filter(|n| !self.nets.contains(n)).collect()
    }

    /// Draw the held areas as keep-outs on the router's copy of the board.
    fn block(&self, board: &mut Project) {
        for (i, a) in self.areas.iter().enumerate() {
            let id = format!("route_hold_{i}");
            let region = Region {
                id: id.clone(),
                name: format!("open placement finding {}", a.finding),
                outline: a.outline.clone(),
                layers: a.layers.clone(),
                forbid: [RegionObject::Tracks, RegionObject::Vias].into(),
                min_track_width: None,
                max_track_width: None,
            };
            board.pcb.regions.insert(id, region);
        }
    }
}

/// Finest and coarsest routing grid `AutoRoute` accepts.
const ROUTE_GRID: std::ops::RangeInclusive<Nm> = 25_000..=1_000_000;
/// Most cells (all layers) a requested routing grid may have.
const ROUTE_GRID_CELLS: Nm = 40_000_000;

/// Refuses a layer the board does not have or that takes no tracks.
fn check_track_layers(
    stack: &Stackup,
    named: impl Iterator<Item = CopperLayer>,
) -> Result<(), CommandError> {
    for l in named {
        if stack.index_of(l).is_none() {
            return Err(CommandError::Invalid(format!(
                "the board has no layer {}",
                l.name()
            )));
        }
        if stack.kind_of(l) == Some(LayerKind::Plane) {
            return Err(CommandError::Invalid(format!(
                "{} is a plane layer: the router does not route on it",
                l.name()
            )));
        }
    }
    Ok(())
}

/// The router's options for an `AutoRoute` command, or why they are refused.
pub fn route_options(
    p: &Project,
    nets: &Option<Vec<String>>,
    o: &AutoRouteOptions,
) -> Result<router::RouterOptions, CommandError> {
    let stack = &p.pcb.board.stackup;
    if let Some(g) = o.grid {
        if !ROUTE_GRID.contains(&g) {
            return Err(CommandError::Invalid(format!(
                "grid must be {} to {} nm",
                ROUTE_GRID.start(),
                ROUTE_GRID.end()
            )));
        }
        let outline = p.pcb.board.outline_path();
        let cells = Rect::from_points(&outline).map_or(0, |b| {
            (b.width() / g + 1) * (b.height() / g + 1) * stack.copper_layers() as Nm
        });
        if cells > ROUTE_GRID_CELLS {
            return Err(CommandError::Invalid(format!(
                "grid {g} nm needs {cells} cells on this board, more than {ROUTE_GRID_CELLS}: use a coarser one"
            )));
        }
    }
    if o.max_passes == Some(0) || o.effort == Some(0) {
        return Err(CommandError::Invalid(
            "max_passes and effort must be at least 1".into(),
        ));
    }
    let ring = match &o.region {
        Some(r) => Some(r.ring().map_err(CommandError::Invalid)?),
        None => None,
    };
    let of_region = o.region.as_ref().and_then(|r| r.layers.as_ref());
    let named = o.layers.iter().chain(of_region).flatten().copied();
    let named = named.chain(o.directions.iter().flatten().map(|d| d.layer));
    check_track_layers(stack, named)?;
    let layers = match (&o.layers, of_region) {
        (Some(a), Some(b)) => Some(a.iter().filter(|l| b.contains(l)).copied().collect()),
        (a, b) => a.as_ref().or(b).cloned(),
    };
    if layers.as_ref().is_some_and(|l: &Vec<_>| l.is_empty()) {
        return Err(CommandError::Invalid(
            "layers and region.layers leave no layer to route on".into(),
        ));
    }
    let d = router::RouterOptions::default();
    Ok(router::RouterOptions {
        nets: nets.clone(),
        grid: o.grid,
        max_passes: o.max_passes.unwrap_or(d.max_passes),
        effort: o.effort.unwrap_or(d.effort),
        max_seconds: o.max_seconds.or(d.max_seconds),
        layers,
        directions: o.directions.clone().unwrap_or_default(),
        region: ring,
        keep_existing: o.keep_existing.unwrap_or(d.keep_existing),
        ..d
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotateOrder {
    /// Rows from the top of the sheet, each left to right.
    #[default]
    Across,
    /// Columns from the left of the sheet, each top to bottom.
    Down,
}

/// Which symbols `Annotate` numbers (or resets).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotateScope {
    /// Symbols whose designator ends in '?' or is empty.
    #[default]
    Unannotated,
    All,
    /// The symbols listed in `symbols`.
    Selection,
}

/// Risk class driving the approval policy (Spec §6.1; Execution Instructions §11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationClass {
    ReadOnly,
    ReversibleLocal,
    EngineeringImpacting,
    Destructive,
}

impl Command {
    /// A run that only says what it would do.
    pub fn is_dry_run(&self) -> bool {
        match self {
            Command::AutoRoute { options, .. } => options.dry_run,
            Command::ReplicateLayout(ask) => ask.dry_run,
            Command::StitchZones { dry_run, .. } => *dry_run,
            _ => false,
        }
    }

    /// `Annotate` with its default options: number the unannotated symbols across each sheet.
    pub fn annotate() -> Command {
        Command::Annotate {
            order: AnnotateOrder::default(),
            scope: AnnotateScope::default(),
            symbols: vec![],
            reset: false,
        }
    }

    pub fn name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(String::from))
            .unwrap_or_default()
    }

    /// The commands inside a batch, each named once; empty for any other command.
    pub fn inner_names(&self) -> Vec<String> {
        let Command::Batch { commands, .. } = self else {
            return vec![];
        };
        let names: std::collections::BTreeSet<String> =
            commands.iter().map(Command::name).collect();
        names.into_iter().collect()
    }

    /// The approval class. A deletion is `Destructive` when it removes work that one or two
    /// commands cannot put back: a part or its placement, a sheet, a copper pour, an area rule, a
    /// board cut-out, a requirement item, or all routing. Deleting one connection or drawing (a
    /// wire, label, track, via, text, dimension) has the class of adding it.
    pub fn class(&self) -> OperationClass {
        use Command::*;
        use OperationClass::*;
        match self {
            SetProjectName { .. }
            | AddRequirement { .. }
            | SetRequirementField { .. }
            | ClearRequirementField { .. }
            | ResolveRequirementConflict { .. }
            | ClassifyDomain
            | UpsertRequirementItem { .. }
            | ImportLibraryComponent { .. }
            | SetComponentProperties { .. }
            | AddSheet { .. }
            | ReorderSheets { .. }
            | TidySheet { .. }
            | LayoutSchematic { .. }
            | PlaceSymbol { .. }
            | MoveSymbol { .. }
            | RotateSymbol { .. }
            | FlipSymbol { .. }
            | AddNetLabel { .. }
            | MoveFootprint { .. }
            | MoveFootprints { .. }
            | SetFootprintLocked { .. }
            | Annotate { .. }
            | SetSymbolValue { .. }
            | SetRefdes { .. }
            | SetProjectProperty { .. }
            | SetPowerPortStyle { .. }
            | SetFieldVisibility { .. }
            | SetFieldPlacement { .. }
            | SetServedPin { .. }
            | SetNetLabelOrientation { .. }
            | SetSheetSize { .. }
            | AddSheetGraphic { .. }
            | MoveSheetGraphic { .. }
            | DeleteSheetGraphic { .. }
            | SetSheetFormat { .. }
            | AddPcbText { .. }
            | MovePcbText { .. }
            | EditPcbText { .. }
            | DeletePcbText { .. }
            | AddDimension { .. }
            | DeleteDimension { .. }
            | SetRoutingOptions { .. }
            | Group { .. }
            | Ungroup { .. } => ReversibleLocal,
            _ if self.is_dry_run() => ReadOnly,
            // Forcing a smaller stack deletes the copper on the layers it removes.
            SetLayerCount { force: true, .. } => Destructive,
            RenameSheet { .. }
            | SetNetLabelScope { .. }
            | SetNetLabelKind { .. }
            | AddBus { .. }
            | MoveBus { .. }
            | DeleteBus { .. }
            | AddBusEntry { .. }
            | MoveBusEntry { .. }
            | DeleteBusEntry { .. }
            | AddWire { .. }
            | AddCircuitBlock { .. }
            | ConnectPins { .. }
            | LabelPin { .. }
            | SetNoConnect { .. }
            | DeleteNoConnect { .. }
            | SetPinUse { .. }
            | SetConverterOutput { .. }
            | DeleteWire { .. }
            | DeleteNetLabel { .. }
            | MoveWire { .. }
            | MoveNetLabel { .. }
            | RenameNetLabel { .. }
            | UpsertComponentDefinition { .. }
            | AssignComponentFootprint { .. }
            | SetPadExpansion { .. }
            | SetBoardOutline { .. }
            | SetStackup { .. }
            | SetLayerCount { .. }
            | SyncSchematicToPcb
            | SyncSchematicToPcbSelected { .. }
            | AddTrack { .. }
            | AddTracks { .. }
            | DeleteTrack { .. }
            | AddVia { .. }
            | AddVias { .. }
            | DeleteVia { .. }
            | AddZone { .. }
            | MoveTrack { .. }
            | EditTrack { .. }
            | MoveVia { .. }
            | EditZone { .. }
            | AddRegion { .. }
            | UpsertFloorZone { .. }
            | DeleteFloorZone { .. }
            | SetCourtyardFillLimit { .. }
            | AddBoardCutout { .. }
            | SetOutlineArc { .. }
            | AutoPlace { .. }
            | AutoRoute { .. }
            | ApplyFanout { .. }
            | RouteDiffPair { .. }
            | TuneLength { .. }
            | ReplicateLayout(_)
            | StitchZones { .. }
            | SetDesignRules { .. }
            | UpsertNetClass { .. }
            | SetNetCurrent { .. }
            | SetPinCurrent { .. }
            | SetNetVoltage { .. }
            | SetRuleConfig { .. }
            | SetClearanceCell { .. }
            | SetNetPairClearance { .. }
            | SetIsolationDomain { .. }
            | SetIsolationBarrier { .. }
            | SetDiffPair { .. }
            | DeleteDiffPair { .. }
            | SetLengthGroup { .. }
            | DeleteLengthGroup { .. }
            | SetViaSpans { .. }
            | SetEngineeringInputs { .. }
            | SetManufacturing { .. } => EngineeringImpacting,
            DeleteSymbol { .. }
            | DeleteSheet { .. }
            | DeleteFootprint { .. }
            | DeleteZone { .. }
            | DeleteRegion { .. }
            | DeleteBoardCutout { .. }
            | ClearRouting { .. }
            | DeleteRequirementItem { .. } => Destructive,
            // A batch carries the risk of its riskiest step, so approval covers every step.
            Batch { commands, .. } => commands
                .iter()
                .map(Command::class)
                .max()
                .unwrap_or(ReversibleLocal),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", content = "message")]
pub enum CommandError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid argument: {0}")]
    Invalid(String),
    #[error("precondition failed: {0}")]
    Precondition(String),
    #[error("stale revision: command expected {expected}, project is at {actual}")]
    StaleRevision { expected: u64, actual: u64 },
    /// The command was planned at `planned_at`, and `objects` changed since in a way that matters to
    /// it (ADR-0125).
    #[error("conflict: planned at revision {planned_at}, the project is at {actual}: {}", crate::conflict::summary(.objects))]
    Conflict {
        planned_at: u64,
        actual: u64,
        objects: Vec<Conflict>,
    },
    #[error("approval required: {0}")]
    ApprovalRequired(String),
    #[error("integrity violation after apply: {0}")]
    Integrity(String),
    #[error("storage failure: {0}")]
    Storage(String),
    #[error("nothing to {0}")]
    NothingTo(String),
    /// A batch with `reject_if_new` that breaks one of its rules (ADR-0123).
    #[error("batch refused, nothing was written: {message}")]
    NewFindings {
        message: String,
        findings: Vec<NewFinding>,
    },
}

/// One change `SyncSchematicToPcb` would make, named by the schematic symbol it is about, so a
/// footprint the sync would create needs no id (ADR-0042). Used to apply part of an ECO preview.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncChange {
    /// Create the footprint of a symbol that has none (parked beside the board).
    AddFootprint { symbol_id: Id },
    /// Remove a footprint whose symbol no longer exists (`symbol_id` is the footprint's).
    RemoveFootprint { symbol_id: Id },
    /// Copy the symbol's reference designator to its footprint.
    Refdes { symbol_id: Id },
    /// Copy the symbol's component (part) to its footprint.
    Part { symbol_id: Id },
    /// Set, change or clear the net of one pad of the symbol's footprint.
    PadNet { symbol_id: Id, pad: String },
}

impl SyncChange {
    fn label(&self) -> String {
        match self {
            SyncChange::AddFootprint { symbol_id } => format!("add footprint for {symbol_id}"),
            SyncChange::RemoveFootprint { symbol_id } => {
                format!("remove footprint of {symbol_id}")
            }
            SyncChange::Refdes { symbol_id } => format!("reference of {symbol_id}"),
            SyncChange::Part { symbol_id } => format!("part of {symbol_id}"),
            SyncChange::PadNet { symbol_id, pad } => format!("net of pad {pad} of {symbol_id}"),
        }
    }
}

/// The changes that turn `before` into `after` (the result of `SyncSchematicToPcb` on it), one
/// per footprint added or removed, reference, part and pad net, in a stable order. Pad nets of a
/// footprint being added are listed too: they apply only with that footprint.
pub fn sync_changes(before: &Project, after: &Project) -> Vec<SyncChange> {
    let by_symbol = |p: &Project| -> BTreeMap<Id, FootprintInstance> {
        p.pcb
            .footprints
            .values()
            .map(|f| (f.symbol_id.clone(), f.clone()))
            .collect()
    };
    let (b, a) = (by_symbol(before), by_symbol(after));
    let mut out = Vec::new();
    let pad_changes = |s: &Id, old: &BTreeMap<String, String>, new: &BTreeMap<String, String>| {
        let mut pads: Vec<&String> = old.keys().chain(new.keys()).collect();
        pads.sort();
        pads.dedup();
        pads.into_iter()
            .filter(|pad| old.get(*pad) != new.get(*pad))
            .map(|pad| SyncChange::PadNet {
                symbol_id: s.clone(),
                pad: pad.clone(),
            })
            .collect::<Vec<_>>()
    };
    let empty = BTreeMap::new();
    for (s, fa) in &a {
        match b.get(s) {
            None => {
                out.push(SyncChange::AddFootprint {
                    symbol_id: s.clone(),
                });
                out.extend(pad_changes(s, &empty, &fa.pad_nets));
            }
            Some(fb) => {
                if fb.refdes != fa.refdes {
                    out.push(SyncChange::Refdes {
                        symbol_id: s.clone(),
                    });
                }
                if fb.component_id != fa.component_id {
                    out.push(SyncChange::Part {
                        symbol_id: s.clone(),
                    });
                }
                out.extend(pad_changes(s, &fb.pad_nets, &fa.pad_nets));
            }
        }
    }
    for s in b.keys().filter(|s| !a.contains_key(*s)) {
        out.push(SyncChange::RemoveFootprint {
            symbol_id: s.clone(),
        });
    }
    out
}

fn parked_note(parts: usize) -> String {
    format!(
        "{parts} new footprint(s) parked beside the board, grouped by sheet; they are not placed yet (AutoPlace with only_unplaced, or MoveFootprint)"
    )
}

pub struct Applied {
    pub created: Vec<Id>,
    pub warnings: Vec<String>,
    /// What `AutoRoute` did, per net (in a batch: the last `AutoRoute`).
    pub route: Option<router::RouteReport>,
    /// What `ReplicateLayout` did (in a batch: the last one).
    pub replication: Option<Box<Replication>>,
}

/// Why an agent may not submit `cmd` against project `p`, looking inside batches: only a person
/// confirms a requirement or declares one not applicable (ADR-0057; the AI never self-certifies),
/// and only a person replaces, clears or resolves what a person decided or what is in conflict
/// (ADR-0060). An agent may still record a different value beside a person's: it becomes a
/// conflict for a person to resolve.
pub fn human_only(p: &Project, cmd: &Command) -> Option<String> {
    let decided = |e: &ReqEntry| e.status.human_only();
    match cmd {
        Command::SetRequirementField { path, status, .. } if status.human_only() => Some(format!(
            "only a person can record {} for requirement {path}; an agent records the value as NEEDS_CONFIRMATION with where it came from (source client, document, datasheet, standard, calculation, assumption or agent_proposal); work goes on with it, listed as unconfirmed, until a person confirms it",
            status.as_str()
        )),
        Command::SetRequirementField {
            path,
            value,
            supersede,
            ..
        } => {
            let old = p.requirement_set.entry(path)?;
            let beside = old.value.is_some() && value.is_some() && old.value != *value;
            if decided(old) && (*supersede || !beside) {
                Some(format!(
                    "requirement {path} is {} by a person; an agent cannot replace it, only record a different value beside it as a conflict",
                    old.status.as_str()
                ))
            } else if *supersede && !old.conflicts.is_empty() {
                Some(format!(
                    "requirement {path} has conflicting values; only a person resolves them"
                ))
            } else {
                None
            }
        }
        Command::ClearRequirementField { path } => {
            let old = p.requirement_set.entry(path)?;
            if decided(old) || !old.conflicts.is_empty() {
                Some(format!(
                    "requirement {path} holds a person's decision or conflicting values; only a person clears it"
                ))
            } else {
                None
            }
        }
        Command::ResolveRequirementConflict { path, .. } => Some(format!(
            "only a person resolves the conflicting values of requirement {path}"
        )),
        Command::SetConverterOutput { symbol_id, net } => {
            let refdes = p.schematic.symbols.get(symbol_id).map(|s| &s.refdes)?;
            let net = net.as_deref().unwrap_or("none");
            Some(format!(
                "only a person declares the output of a converter; ask them to run `eak converter-output {refdes} {net}` in a terminal"
            ))
        }
        Command::Batch { commands, .. } => commands.iter().find_map(|c| human_only(p, c)),
        _ => None,
    }
}

/// A value text without its tolerance, and the tolerance stated in it or beside it.
fn value_and_tolerance(
    text: &str,
    given: Option<f64>,
) -> Result<(String, Option<f64>), CommandError> {
    let (value, written) = units::split_tolerance(text);
    if given.is_some_and(|t| !(0.0..=100.0).contains(&t)) {
        return Err(CommandError::Invalid(
            "tolerance_pct is a percentage from 0 (none) to 100".into(),
        ));
    }
    match (written, given) {
        (Some(a), Some(b)) if a != b => Err(CommandError::Invalid(format!(
            "the value text says {a}% and tolerance_pct {b}%; state one"
        ))),
        (None, _) => Ok((text.to_string(), given)),
        _ => Ok((value, written)),
    }
}

/// The engine's wall clock for requirement stamps (milliseconds since the Unix epoch).
fn now_ms_u64() -> u64 {
    u64::try_from(crate::store::now_ms()).unwrap_or(u64::MAX)
}

fn requirement_error(e: eak_core::requirements::ReqEditError) -> CommandError {
    use eak_core::requirements::ReqEditError as E;
    match e {
        E::NotFound(m) => CommandError::NotFound(m),
        E::Invalid(m) => CommandError::Invalid(m),
        E::Precondition(m) => CommandError::Precondition(m),
        E::Unchanged(m) => CommandError::NothingTo(m),
    }
}

/// Refuse a layer the board's stackup does not have.
fn require_layer(p: &Project, layer: CopperLayer, what: &str) -> Result<(), CommandError> {
    if p.pcb.board.stackup.contains(layer) {
        Ok(())
    } else {
        Err(CommandError::Invalid(format!(
            "{what} is on {}, which this board's stackup ({} copper layers) does not have",
            layer.name(),
            p.pcb.board.stackup.copper_layers()
        )))
    }
}

/// Whether a region applies only to layers `stackup` does not contain (no list = every layer).
fn region_orphaned(r: &Region, stackup: &Stackup) -> bool {
    !r.layers.is_empty() && !r.layers.iter().any(|l| stackup.contains(*l))
}

/// Objects (tracks, vias, zones, regions) that sit only on copper layers `stackup` lacks.
fn orphaned_by(p: &Project, stackup: &Stackup) -> Vec<String> {
    let mut out = Vec::new();
    for t in p.pcb.tracks.values() {
        if !stackup.contains(t.layer) {
            out.push(format!("track {} on {}", t.id, t.layer.name()));
        }
    }
    for z in p.pcb.zones.values() {
        if !stackup.contains(z.layer) {
            out.push(format!("zone {} on {}", z.id, z.layer.name()));
        }
    }
    for v in p.pcb.vias.values() {
        if !stackup.contains(v.from) || !stackup.contains(v.to) {
            out.push(format!("via {} ({}→{})", v.id, v.from.name(), v.to.name()));
        }
    }
    for r in p.pcb.regions.values() {
        if region_orphaned(r, stackup) {
            out.push(format!("region {}", r.id));
        }
    }
    out
}

/// The first few of `items` and how many more there are, for a message.
fn some_of(items: &[String]) -> String {
    const SHOWN: usize = 8;
    let head = items[..items.len().min(SHOWN)].join(", ");
    match items.len().saturating_sub(SHOWN) {
        0 => head,
        more => format!("{head} and {more} more"),
    }
}

/// Replace the stackup. Copper on a layer it lacks refuses it; via spans and region layer lists
/// that name such a layer are trimmed, and the returned warnings say so.
fn set_stackup(p: &mut Project, stackup: &Stackup) -> Result<Vec<String>, CommandError> {
    let problems = stackup.validate();
    if !problems.is_empty() {
        return Err(CommandError::Invalid(problems.join("; ")));
    }
    let orphans = orphaned_by(p, stackup);
    if !orphans.is_empty() {
        return Err(CommandError::Precondition(format!(
            "the new stackup removes layers still in use: {}; delete or move them first, or send SetLayerCount with force to delete them with their layers",
            some_of(&orphans)
        )));
    }
    let mut warnings = Vec::new();
    p.constraints.via_spans.retain(|s| {
        let keep = stackup.contains(s.from) && stackup.contains(s.to);
        if !keep {
            warnings.push(format!(
                "via span {}-{} was removed with its layer",
                s.from.name(),
                s.to.name()
            ));
        }
        keep
    });
    for r in p.pcb.regions.values_mut() {
        let before = r.layers.len();
        r.layers.retain(|l| stackup.contains(*l));
        if r.layers.len() < before {
            warnings.push(format!("region {} lost the removed layers", r.id));
        }
    }
    p.pcb.board.stackup = stackup.clone();
    Ok(warnings)
}

/// `SetLayerCount` (ADR-0082); returns warnings.
fn set_layer_count(
    p: &mut Project,
    count: u8,
    board_thickness: Option<Nm>,
    force: bool,
    reset: bool,
) -> Result<Vec<String>, CommandError> {
    let n = usize::from(count);
    if !(2..=MAX_COPPER_LAYERS).contains(&n) || !n.is_multiple_of(2) {
        return Err(CommandError::Invalid(format!(
            "copper layer count must be even and between 2 and {MAX_COPPER_LAYERS}, got {n}"
        )));
    }
    let cur = &p.pcb.board.stackup;
    let thickness = board_thickness.unwrap_or(cur.board_thickness);
    let (stackup, mut warnings) = if reset {
        let er = cur.layers.first().map_or(FR4_ER, |l| l.er);
        let s = Stackup::template(n, thickness, &cur.dielectric, er);
        (s, Vec::new())
    } else {
        let tracks = p.pcb.tracks.values().map(|t| t.layer);
        let zones = p.pcb.zones.values().map(|z| z.layer);
        let in_use: std::collections::BTreeSet<CopperLayer> = tracks.chain(zones).collect();
        let in_use: Vec<CopperLayer> = in_use.into_iter().collect();
        cur.with_layer_count(n, thickness, &in_use)
    };
    let problems = stackup.validate();
    if !problems.is_empty() {
        return Err(CommandError::Invalid(problems.join("; ")));
    }
    if force {
        let gone = orphaned_by(p, &stackup);
        if !gone.is_empty() {
            let pcb = &mut p.pcb;
            pcb.tracks.retain(|_, t| stackup.contains(t.layer));
            pcb.zones.retain(|_, z| stackup.contains(z.layer));
            pcb.vias
                .retain(|_, v| stackup.contains(v.from) && stackup.contains(v.to));
            pcb.regions.retain(|_, r| !region_orphaned(r, &stackup));
            warnings.push(format!("deleted with their layers: {}", some_of(&gone)));
        }
    }
    warnings.extend(set_stackup(p, &stackup)?);
    Ok(warnings)
}

/// Refuse a power style on a label that is not a power port.
fn check_power_style(kind: LabelKind, style: &Option<PowerStyle>) -> Result<(), CommandError> {
    if style.is_some() && kind != LabelKind::Power {
        return Err(CommandError::Invalid(
            "only power ports (kind power) have a power style".into(),
        ));
    }
    Ok(())
}

/// A bus needs a name and a polyline of 2 or more points without zero-length segments.
fn check_bus(name: &str, points: &[Point]) -> Result<(), CommandError> {
    if name.trim().is_empty() {
        return Err(CommandError::Invalid("bus name is empty".into()));
    }
    if points.len() < 2 || points.windows(2).any(|w| w[0] == w[1]) {
        return Err(CommandError::Invalid(
            "a bus needs at least 2 points and no zero-length segment".into(),
        ));
    }
    Ok(())
}

/// A bus entry must start on its bus and have length.
fn check_bus_entry(b: &Bus, bus_point: Point, wire_point: Point) -> Result<(), CommandError> {
    if bus_point == wire_point {
        return Err(CommandError::Invalid("bus entry has zero length".into()));
    }
    if !b.touches(bus_point, ON_SEGMENT_TOL_NM) {
        return Err(CommandError::Invalid(format!(
            "the bus point must lie on bus {}",
            b.name
        )));
    }
    Ok(())
}

/// Refuse a value whose own validation found problems.
fn refuse_problems(problems: Vec<String>) -> Result<(), CommandError> {
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CommandError::Invalid(problems.join("; ")))
    }
}

fn check_polygon(what: &str, pts: &[Point]) -> Result<(), CommandError> {
    if pts.len() < 3 || polygon_self_intersects(pts) {
        return Err(CommandError::Invalid(format!(
            "{what} outline must be a simple polygon with at least 3 vertices"
        )));
    }
    Ok(())
}

fn check_arc(arc_deg: Option<f64>) -> Result<(), CommandError> {
    if arc_deg.is_some_and(|s| !valid_sweep(s)) {
        return Err(CommandError::Invalid(
            "arc sweep must be finite, non-zero and less than 360 degrees either way".into(),
        ));
    }
    Ok(())
}

/// Whether any edge of closed polygon `a` touches or crosses any edge of closed polygon `b`.
fn edges_cross(a: &[Point], b: &[Point]) -> bool {
    (0..a.len()).any(|i| {
        (0..b.len())
            .any(|j| segments_intersect(a[i], a[(i + 1) % a.len()], b[j], b[(j + 1) % b.len()]))
    })
}

/// Whether two closed polygons share any area or boundary.
fn polygons_overlap(a: &[Point], b: &[Point]) -> bool {
    edges_cross(a, b)
        || a.iter().any(|q| point_in_polygon(*q, b))
        || b.iter().any(|q| point_in_polygon(*q, a))
}

/// Track ends of net `net` on `layers` that sit exactly at `at`, as (track id, is end `a`),
/// leaving out track `skip`.
fn attached_ends(
    p: &Project,
    net: &str,
    layers: &[CopperLayer],
    at: Point,
    skip: &str,
) -> Vec<(Id, bool)> {
    let mut out = Vec::new();
    for t in p.pcb.tracks.values() {
        if t.id == skip || t.net != net || !layers.contains(&t.layer) {
            continue;
        }
        if t.a == at {
            out.push((t.id.clone(), true));
        }
        if t.b == at {
            out.push((t.id.clone(), false));
        }
    }
    out
}

/// Move the listed track ends to `to`; refuses a move that would shrink a track to nothing.
fn set_ends(p: &mut Project, ends: &[(Id, bool)], to: Point) -> Result<(), CommandError> {
    for (id, is_a) in ends {
        let t = p.pcb.tracks.get_mut(id).expect("listed from the project");
        if *is_a {
            t.a = to;
        } else {
            t.b = to;
        }
        if t.a == t.b {
            return Err(CommandError::Invalid(format!(
                "the move would shrink connected track {id} to zero length"
            )));
        }
    }
    Ok(())
}

pub(crate) fn sheet_or_first(p: &Project, s: &Option<Id>) -> Result<Id, CommandError> {
    match s {
        Some(id) if p.schematic.sheets.contains_key(id) => Ok(id.clone()),
        Some(id) => Err(CommandError::NotFound(format!("sheet {id}"))),
        None => p
            .first_sheet_id()
            .cloned()
            .ok_or_else(|| CommandError::Precondition("project has no sheet".into())),
    }
}

/// What is on a sheet, as "N symbol(s)" phrases (empty = nothing).
fn sheet_contents(p: &Project, sheet: &str) -> Vec<String> {
    let s = &p.schematic;
    let counts = [
        (
            s.symbols.values().filter(|x| x.sheet_id == sheet).count(),
            "symbol",
        ),
        (
            s.wires.values().filter(|x| x.sheet_id == sheet).count(),
            "wire",
        ),
        (
            s.labels.values().filter(|x| x.sheet_id == sheet).count(),
            "net label",
        ),
        (
            s.buses.values().filter(|x| x.sheet_id == sheet).count(),
            "bus",
        ),
        (
            s.bus_entries
                .values()
                .filter(|x| x.sheet_id == sheet)
                .count(),
            "bus entry",
        ),
        (
            s.graphics.values().filter(|x| x.sheet_id == sheet).count(),
            "drawing",
        ),
    ];
    counts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}(s)"))
        .collect()
}

/// Old net name -> new net name for every net whose name differs between two netlists of the
/// same connectivity. A net is matched by one of its pins, or else one of its labels.
fn renamed_nets(before: &netlist::Netlist, after: &netlist::Netlist) -> BTreeMap<String, String> {
    let by_label: BTreeMap<&Id, &String> = after
        .nets
        .values()
        .flat_map(|n| n.label_ids.iter().map(move |l| (l, &n.name)))
        .collect();
    let mut out = BTreeMap::new();
    for net in before.nets.values() {
        let new = match net.pins.first() {
            Some(pr) => after.pin_net.get(&(pr.symbol_id.clone(), pr.pin.clone())),
            None => net.label_ids.first().and_then(|l| by_label.get(l).copied()),
        };
        if let Some(new) = new.filter(|n| **n != net.name) {
            out.insert(net.name.clone(), new.clone());
        }
    }
    out
}

/// Rewrite every PCB and constraint reference to a net by `map` (all names at once).
fn rename_nets(p: &mut Project, map: &BTreeMap<String, String>) {
    let re = |n: &mut String| {
        if let Some(new) = map.get(n.as_str()) {
            *n = new.clone();
        }
    };
    for f in p.pcb.footprints.values_mut() {
        f.pad_nets.values_mut().for_each(re);
    }
    for s in p.schematic.symbols.values_mut() {
        s.converter_output.iter_mut().for_each(re);
    }
    p.pcb.tracks.values_mut().for_each(|t| re(&mut t.net));
    p.pcb.vias.values_mut().for_each(|v| re(&mut v.net));
    p.pcb.zones.values_mut().for_each(|z| re(&mut z.net));
    let c = &mut p.constraints;
    c.default_class.nets.iter_mut().for_each(re);
    for class in &mut c.net_classes {
        class.nets.iter_mut().for_each(re);
    }
    for values in [
        &mut c.net_currents_a,
        &mut c.net_voltages_v,
        &mut c.net_max_drop_v,
    ] {
        let old = std::mem::take(values);
        *values = old
            .into_iter()
            .map(|(k, v)| (map.get(&k).cloned().unwrap_or(k), v))
            .collect();
    }
    // Net pair rules follow the rename; a pair the rename merges into one net no longer names
    // two nets and is dropped, and two pairs that become the same keep the larger clearance.
    let mut pairs: BTreeMap<(String, String), Nm> = BTreeMap::new();
    for mut r in std::mem::take(&mut c.net_pair_rules) {
        re(&mut r.net_a);
        re(&mut r.net_b);
        if r.net_a == r.net_b {
            continue;
        }
        let key = if r.net_a < r.net_b {
            (r.net_a, r.net_b)
        } else {
            (r.net_b, r.net_a)
        };
        let v = pairs.entry(key).or_insert(r.clearance);
        *v = (*v).max(r.clearance);
    }
    c.net_pair_rules = pairs
        .into_iter()
        .map(|((net_a, net_b), clearance)| NetPairRule {
            net_a,
            net_b,
            clearance,
        })
        .collect();
    // A net keeps its isolation domain. Two domains that end up with one net keep it both, and the
    // integrity check refuses the edit: joining them removes the isolation.
    for d in &mut c.isolation_domains {
        d.nets.iter_mut().for_each(re);
        d.nets.sort();
        d.nets.dedup();
        d.ground.iter_mut().for_each(re);
    }
    // A differential pair the rename merges into one net is no longer a pair.
    for d in &mut c.diff_pairs {
        re(&mut d.positive);
        re(&mut d.negative);
    }
    c.diff_pairs.retain(|d| d.positive != d.negative);
    // So is a length group with fewer than two nets left.
    for g in &mut c.length_groups {
        g.nets.iter_mut().chain(&mut g.clock_net).for_each(re);
        let mut seen = BTreeSet::new();
        g.nets.retain(|n| seen.insert(n.clone()));
    }
    c.length_groups.retain(|g| g.nets.len() >= 2);
}

fn symbol<'a>(p: &'a Project, id: &str) -> Result<&'a SymbolInstance, CommandError> {
    p.schematic
        .symbols
        .get(id)
        .ok_or_else(|| CommandError::NotFound(format!("symbol {id}")))
}

fn next_refdes(p: &Project, prefix: &str) -> String {
    let mut n = 1;
    loop {
        let r = format!("{prefix}{n}");
        if !p.schematic.symbols.values().any(|s| s.refdes == r) {
            return r;
        }
        n += 1;
    }
}

/// The first free "Group N" name.
fn next_group_name(p: &Project) -> String {
    let mut n = 1;
    loop {
        let name = format!("Group {n}");
        if !p.schematic.groups.values().any(|g| g.name == name) {
            return name;
        }
        n += 1;
    }
}

/// Refuses a new land pattern that cannot work; what is suspect or could not be checked becomes a
/// warning of the command (ADR-0103).
/// `values_only`: the geometry was in the project before; look at ratings and value alone.
fn check_land_pattern(
    def: &ComponentDef,
    values_only: bool,
    warnings: &mut Vec<String>,
) -> Result<(), CommandError> {
    let mut report = land_check::check(def);
    let kept = |code: &str| !values_only || matches!(code, "CERAMIC" | "RATINGS");
    report.checks.retain(|c| kept(c.code));
    let errors = report.messages(Level::Error);
    if !errors.is_empty() {
        return Err(CommandError::Invalid(format!(
            "{}: the definition is wrong. {}",
            def.id,
            errors.join("; ")
        )));
    }
    for m in report.messages(Level::Warning) {
        warnings.push(format!("{}: check the definition. {m}", def.id));
    }
    for m in report.messages(Level::NotChecked) {
        warnings.push(format!("{}: not checked. {m}", def.id));
    }
    Ok(())
}

fn ensure_component(
    p: &mut Project,
    id: &str,
    created_warn: &mut Vec<String>,
) -> Result<(), CommandError> {
    if p.library.contains_key(id) {
        return Ok(());
    }
    match eak_core::builtin::get(id) {
        Some(def) => {
            created_warn.push(format!("imported library component {id} into the project"));
            p.library.insert(id.into(), def);
            Ok(())
        }
        None => Err(CommandError::NotFound(format!(
            "component {id} (not in project or built-in library)"
        ))),
    }
}

/// Points on a sheet that a new wire must not pass through by accident.
fn connection_points(p: &Project, sheet: &str) -> Vec<Point> {
    let mut v = vec![];
    for s in p.schematic.symbols.values().filter(|s| s.sheet_id == sheet) {
        if let Some(def) = p.library.get(&s.component_id) {
            for pin in &def.symbol.pins {
                v.push(s.place(pin.position));
            }
        }
    }
    v
}

/// Absolute connection points of one symbol's pins.
pub(crate) fn connection_points_of(p: &Project, s: &SymbolInstance) -> Vec<Point> {
    p.library
        .get(&s.component_id)
        .map(|def| {
            def.symbol
                .pins
                .iter()
                .map(|pin| s.place(pin.position))
                .collect()
        })
        .unwrap_or_default()
}

/// World-space bounding box `(min_x, min_y, max_x, max_y)` in nanometres for a placed
/// schematic symbol, padded slightly beyond its pin envelope so body + refdes stay clear.
pub(crate) fn symbol_bounds_nm(p: &Project, s: &SymbolInstance) -> (i64, i64, i64, i64) {
    const PAD: i64 = 3_810_000; // 3.81 mm around pin envelope
    let pts = connection_points_of(p, s);
    if pts.is_empty() {
        return (
            s.position.x - 5_080_000,
            s.position.y - 5_080_000,
            s.position.x + 5_080_000,
            s.position.y + 5_080_000,
        );
    }
    let mut min_x = s.position.x;
    let mut max_x = s.position.x;
    let mut min_y = s.position.y;
    let mut max_y = s.position.y;
    for pt in pts {
        min_x = min_x.min(pt.x);
        max_x = max_x.max(pt.x);
        min_y = min_y.min(pt.y);
        max_y = max_y.max(pt.y);
    }
    (min_x - PAD, min_y - PAD, max_x + PAD, max_y + PAD)
}

/// Whether a point is on a sheet's page, edges included.
fn on_page(s: &Sheet, at: Point) -> bool {
    (0..=s.width).contains(&at.x) && (0..=s.height).contains(&at.y)
}

/// Where a label stub from a pin ends, and its offset from the pin: two grid units away from the
/// body, or one where two do not fit. `None` when the pin has no direction, already touches a wire
/// or another pin, or a stub would touch anything it must not connect to.
pub(crate) fn pin_stub(p: &Project, s: &SymbolInstance, pin: &str) -> Option<(Point, Point)> {
    let def = p.library.get(&s.component_id)?;
    let placed = schematic_draw::placed_pins(&def.symbol, s);
    let from = placed.iter().find(|q| q.number == pin)?;
    let at = from.at;
    let (dx, dy) = from.direction();
    let outward = match LabelOrientation::towards(Point::mm(-dx, -dy))? {
        LabelOrientation::Right => Point::new(1, 0),
        LabelOrientation::Left => Point::new(-1, 0),
        LabelOrientation::Up => Point::new(0, 1),
        LabelOrientation::Down => Point::new(0, -1),
    };
    let sch = &p.schematic;
    let sheet = sch.sheets.get(&s.sheet_id)?;
    let here = |id: &Id| *id == s.sheet_id;
    // Points that would join the stub: every other pin, label and bus entry.
    let mut points = connection_points(p, &s.sheet_id);
    let own = points.iter().position(|q| *q == at)?;
    points.swap_remove(own);
    points.extend(
        sch.labels
            .values()
            .filter(|l| here(&l.sheet_id))
            .map(|l| l.position),
    );
    let entries = sch.bus_entries.values().filter(|e| here(&e.sheet_id));
    points.extend(entries.map(|e| e.wire_point));
    let wires: Vec<&Wire> = sch.wires.values().filter(|w| here(&w.sheet_id)).collect();
    let bodies: Vec<schematic_draw::Bounds> = sch
        .symbols
        .values()
        .filter(|o| here(&o.sheet_id) && o.id != s.id)
        .filter_map(|o| {
            let d = p.library.get(&o.component_id)?;
            Some(schematic_draw::symbol_body(&d.symbol, o))
        })
        .collect();
    [2_540_000, 1_270_000].into_iter().find_map(|length| {
        let offset = Point::new(outward.x * length, outward.y * length);
        let end = at.plus(offset);
        let (from_mm, to) = (schematic_draw::pos(at), schematic_draw::pos(end));
        let clear = on_page(sheet, end)
            && passes_through(at, end, &points, &[]).is_empty()
            && !wires.iter().any(|w| {
                segments_intersect(at, end, w.a, w.b)
                    || !passes_through(at, end, &[w.a, w.b], &[]).is_empty()
                    || !passes_through(w.a, w.b, &[at, end], &[]).is_empty()
            })
            && bodies.iter().all(|b| b.length_inside(from_mm, to) < 1e-6);
        clear.then_some((end, offset))
    })
}

fn passes_through(a: Point, b: Point, pts: &[Point], allowed: &[Point]) -> Vec<Point> {
    pts.iter()
        .filter(|q| !allowed.contains(q) && point_segment_distance(**q, a, b) <= 1_000.0)
        .copied()
        .collect()
}

/// Place the return vias controlled nets need at their layer changes (DRC-039); returns their ids.
fn add_return_vias(
    p: &mut Project,
    region: Option<&router::RouteRegion>,
    warnings: &mut Vec<String>,
) -> Vec<Id> {
    let (mut vias, notes) = eak_engineering::reference::return_vias(p);
    vias.retain(|v| region.is_none_or(|r| r.holds(v.position, v.diameter as f64 / 2.0)));
    if !vias.is_empty() {
        warnings.push(format!(
            "router: {} return via(s) placed beside layer changes of controlled nets",
            vias.len()
        ));
    }
    warnings.extend(notes.into_iter().map(|n| format!("router: {n}")));
    let mut ids = vec![];
    for v in vias {
        let id = new_id("via");
        let via = Via {
            id: id.clone(),
            position: v.position,
            drill: v.drill,
            diameter: v.diameter,
            net: v.net,
            from: v.from,
            to: v.to,
        };
        p.pcb.vias.insert(id.clone(), via);
        ids.push(id);
    }
    ids
}

/// Put a route result on the board: the figures the run worked out for its pairs, and its tracks
/// and vias in place of the tracks it replaces. Returns the new ids.
fn lay_routes(p: &mut Project, res: &router::RouteResult, warnings: &mut Vec<String>) -> Vec<Id> {
    // The width, gap and limits the run worked out belong to the tracks laid with them:
    // clearances, DRC and the exports read them from the declaration.
    for rule in &res.sized_pairs {
        let mut pairs = p.constraints.diff_pairs.iter_mut();
        if let Some(d) = pairs.find(|d| d.positive == rule.positive) {
            *d = rule.clone();
        }
        let mm = |v: Option<Nm>| v.map_or(0.0, geom::to_mm);
        warnings.push(format!(
            "router: {} / {} declared with width {:.3} mm, gap {:.3} mm and skew limit {:.3} mm, worked out for {} ohm",
            rule.positive,
            rule.negative,
            mm(rule.width),
            mm(rule.gap),
            mm(rule.max_skew),
            rule.target_zdiff_ohm.unwrap_or(0.0)
        ));
    }
    // Their new polylines are among `res.tracks`.
    for id in &res.replaced_tracks {
        p.pcb.tracks.remove(id);
    }
    let mut created = vec![];
    for t in &res.tracks {
        let id = new_id("trk");
        p.pcb.tracks.insert(
            id.clone(),
            Track {
                id: id.clone(),
                layer: t.layer,
                width: t.width,
                a: t.a,
                b: t.b,
                net: t.net.clone(),
                arc_deg: None,
            },
        );
        created.push(id);
    }
    for v in &res.vias {
        let id = new_id("via");
        p.pcb.vias.insert(
            id.clone(),
            Via {
                id: id.clone(),
                position: v.position,
                drill: v.drill,
                diameter: v.diameter,
                net: v.net.clone(),
                from: v.from,
                to: v.to,
            },
        );
        created.push(id);
    }
    created
}

/// Length of the routed net `to`, or of the pair it is in, and how far off `pair` may be from it: the
/// tolerance of a length group with both, else the skew limit of the pair, else 0.1 mm.
fn length_to_match(p: &Project, pair: &str, to: &str) -> Result<(Nm, Nm), CommandError> {
    use eak_engineering::netlen;
    const DEFAULT: Nm = 100_000;
    let mut pairs = p.constraints.diff_pairs.iter();
    let rule = pairs.clone().find(|d| d.has(pair));
    if rule.is_some_and(|d| d.has(to)) {
        return Err(CommandError::Invalid(format!(
            "match_to {to} is a net of the pair itself: name another net or pair"
        )));
    }
    let nets: Vec<&str> = match pairs.find(|d| d.has(to)) {
        Some(d) => vec![d.positive.as_str(), d.negative.as_str()],
        None => vec![to],
    };
    let copper = eak_engineering::copper::items(p);
    let open = eak_engineering::copper::analyse(p).ratsnest;
    let paths: Vec<_> = nets
        .iter()
        .map(|n| netlen::NetPaths::of(p, &copper, n))
        .collect();
    let lengths = netlen::lengths(&paths).into_iter().flatten();
    let longest = lengths.map(|l| l.nm).fold(0.0, f64::max);
    if longest <= 0.0 || open.iter().any(|x| nets.contains(&x.0.as_str())) {
        return Err(CommandError::Precondition(format!(
            "match_to {to} is not completely routed, so its length is not known: route it first"
        )));
    }
    let mut groups = p.constraints.length_groups.iter();
    let group = groups.find(|g| {
        let has = |n: &str| g.members().iter().any(|m| m.as_str() == n);
        has(pair) && has(to)
    });
    let tolerance = group.and_then(|g| netlen::group_tolerance(p, g));
    let tolerance = tolerance.or(rule.and_then(|d| d.max_skew));
    Ok((longest.round() as Nm, tolerance.unwrap_or(DEFAULT)))
}

/// What `TuneLength` asks for, or why it is refused.
fn tune_request(
    p: &Project,
    net: &Option<String>,
    group: &Option<String>,
    target: Option<Nm>,
    tolerance: Option<Nm>,
) -> Result<router::TuneAsk, CommandError> {
    let invalid = |why: String| Err(CommandError::Invalid(why));
    if target.is_some_and(|t| t <= 0) || tolerance.is_some_and(|t| t <= 0) {
        return invalid("target and tolerance must be above 0".into());
    }
    let (nets, declared) = match (net, group) {
        (Some(net), None) => {
            if target.is_none() {
                return invalid("a single net needs a `target` length".into());
            }
            (vec![net.clone()], None)
        }
        (None, Some(name)) => {
            let mut groups = p.constraints.length_groups.iter();
            let Some(g) = groups.find(|g| &g.name == name) else {
                return Err(CommandError::NotFound(format!("length group {name}")));
            };
            let nets = g.members().into_iter().cloned().collect();
            (nets, eak_engineering::netlen::group_tolerance(p, g))
        }
        _ => return invalid("give either `net` or `group`".into()),
    };
    let Some(tolerance) = tolerance.or(declared) else {
        return invalid(
            "`tolerance` is needed: how far off the target a net may be (a length group can declare one)"
                .into(),
        );
    };
    Ok(router::TuneAsk {
        nets,
        target,
        tolerance,
    })
}

/// What to plan, or why it is refused.
pub fn fanout_request(
    p: &Project,
    footprint: &Id,
    layers: Option<Vec<CopperLayer>>,
    via: Option<eak_engineering::fanout::ViaSize>,
    priority_nets: Vec<String>,
) -> Result<eak_engineering::fanout::FanoutRequest, CommandError> {
    if !p.pcb.footprints.contains_key(footprint) {
        return Err(CommandError::NotFound(format!("footprint {footprint}")));
    }
    // The same rules for layers as in a routing run.
    let options = AutoRouteOptions {
        layers: layers.clone(),
        ..Default::default()
    };
    route_options(p, &None, &options)?;
    if via.is_some_and(|v| v.drill <= 0 || v.diameter <= v.drill) {
        return Err(CommandError::Invalid(
            "via needs a drill above 0 and a diameter larger than the drill".into(),
        ));
    }
    Ok(eak_engineering::fanout::FanoutRequest {
        footprint: footprint.clone(),
        layers,
        via,
        priority_nets,
    })
}

/// Connectivity proof of the board as it now is: every net's pads in one copper group (tracks,
/// vias, pads and zone fills of the one board geometry, the same input as DRC-004), and no shorts.
/// Each open net and short is named; nothing is assumed from what the router reported.
fn connectivity_proof(p: &Project) -> Vec<String> {
    let c = eak_engineering::board::BoardGeometry::build(p).connectivity();
    let mut out: Vec<String> = c
        .net_groups
        .iter()
        .filter(|(_, g)| **g > 1)
        .map(|(net, g)| {
            let links = c.ratsnest.iter().filter(|(n, _, _)| n == net).count();
            format!(
                "connectivity proof: {net} is OPEN: its pads are in {g} separate copper groups ({links} unrouted link(s))"
            )
        })
        .collect();
    out.extend(c.shorts.iter().map(|(a, b, ia, ib)| {
        format!("connectivity proof: SHORT between {a} and {b} ({ia} touches {ib})")
    }));
    if out.is_empty() {
        out.push(format!(
            "connectivity proof: all {} nets with pads are each one copper group, no shorts (board geometry incl. zone fills)",
            c.net_groups.len()
        ));
    }
    out
}

/// Tracks and vias a caller places itself are accepted wherever they are, so that an agent or
/// script can place and then check; the routing rules they break come back as warnings.
pub fn apply(p: &mut Project, cmd: &Command) -> Result<Applied, CommandError> {
    let nets = connects(cmd).then(|| netlist::build(p));
    let before = moved_symbol(cmd).map(|id| (p.clone(), BTreeSet::from([id.clone()])));
    let mut done = apply_step(p, cmd)?;
    if let Some(nets) = nets {
        let found = joined_nets(&nets, p, picks_the_place(cmd))?;
        done.warnings.extend(found);
    }
    // In a batch the pins may be joined by an earlier step, so there it is only a warning.
    if matches!(cmd, Command::ConnectPins { .. }) && done.created.is_empty() {
        return Err(CommandError::NothingTo(done.warnings.join("; ")));
    }
    if let Some((before, moved)) = before {
        let (created, warnings) = schematic_wires::follow(p, &before, &moved)?;
        done.created.extend(created);
        done.warnings.extend(warnings);
    }
    let places = |c: &Command| {
        use Command::*;
        matches!(
            c,
            AddTrack { .. }
                | AddTracks { .. }
                | AddVia { .. }
                | AddVias { .. }
                | ApplyFanout { .. }
                | RouteDiffPair { .. }
        )
    };
    let placed = match cmd {
        Command::Batch { commands, .. } => commands.iter().any(places),
        c => places(c),
    };
    if placed {
        // After the last step: a batch may delete what an earlier step ran into.
        let found = route_rules::placement_warnings(p, &done.created);
        done.warnings.extend(found);
    }
    Ok(done)
}

/// Whether a command places something that can touch the pins and wires of the schematic.
fn connects(cmd: &Command) -> bool {
    use Command::*;
    match cmd {
        AddWire { .. } | AddNetLabel { .. } => true,
        Batch { commands, .. } => commands.iter().any(connects),
        _ => picks_the_place(cmd),
    }
}

/// Whether EAK or a coordinate decides what a command touches, and no hand on the drawing.
fn picks_the_place(cmd: &Command) -> bool {
    use Command::*;
    match cmd {
        PlaceSymbol { .. } | LabelPin { .. } | ConnectPins { .. } => true,
        Batch { commands, .. } => commands.iter().any(picks_the_place),
        _ => false,
    }
}

/// Nets with names of their own that a command made one, usually because a stub or a part landed on
/// a foreign pin. A supply joined with a ground refuses the command, any other pair is a warning.
fn joined_nets(
    before: &netlist::Netlist,
    p: &Project,
    refuse: bool,
) -> Result<Vec<String>, CommandError> {
    use crate::schematic_layout::named_like_a_supply;
    use schematic_draw::looks_like_ground;
    let known: BTreeSet<&String> = before.nets.values().flat_map(|n| &n.label_names).collect();
    let mut warnings = vec![];
    for net in netlist::build(p).nets.values() {
        let old = |n: &&String| known.contains(*n);
        let names: Vec<&String> = net.label_names.iter().filter(old).collect();
        let was_one = |n: &netlist::Net| names.iter().all(|x| n.label_names.contains(*x));
        if net.label_names.len() < 2 || names.len() >= 2 && before.nets.values().any(was_one) {
            continue;
        }
        let base = |n: &String| n.rsplit('/').next().unwrap_or_default().to_string();
        let all: BTreeSet<String> = net.label_names.iter().map(base).collect();
        let ground = all.iter().find(|n| looks_like_ground(n));
        let supply = all
            .iter()
            .find(|n| named_like_a_supply(n) && !looks_like_ground(n));
        let mut at: Vec<String> = net
            .pins
            .iter()
            .map(|q| format!("{}.{}", q.refdes, q.pin))
            .collect();
        at.sort();
        at.truncate(6);
        let list: Vec<&str> = all.iter().map(String::as_str).collect();
        let what = format!("{} become ONE net at {}", list.join(" and "), at.join(", "));
        if refuse && ground.is_some() && supply.is_some() {
            return Err(CommandError::Precondition(format!(
                "this shorts a supply to ground: {what}. A label stub, wire or part touches a pin of the other net; place the parts further apart, then repeat. Nothing was changed"
            )));
        }
        if all.len() > 1 {
            warnings.push(format!(
                "{what}. If that is not intended, a stub, wire or part touches a foreign pin: Undo, place the parts further apart and repeat"
            ));
        }
    }
    Ok(warnings)
}

/// The symbol whose pins a command moves on the sheet.
fn moved_symbol(c: &Command) -> Option<&Id> {
    match c {
        Command::MoveSymbol { symbol_id, .. }
        | Command::RotateSymbol { symbol_id, .. }
        | Command::FlipSymbol { symbol_id, .. } => Some(symbol_id),
        _ => None,
    }
}

/// Commands by which a batch says itself where wires and labels go, as a drag in the app does.
fn edits_wiring(c: &Command) -> bool {
    use Command::*;
    matches!(
        c,
        AddWire { .. }
            | MoveWire { .. }
            | DeleteWire { .. }
            | MoveNetLabel { .. }
            | MoveBus { .. }
            | MoveBusEntry { .. }
    )
}

/// Wire ends on the old pin positions of a symbol, where none of its pins is now.
fn wire_ends_left(p: &Project, symbol: &str, old: &[Point]) -> usize {
    let Some(s) = p.schematic.symbols.get(symbol) else {
        return 0;
    };
    let new = connection_points_of(p, s);
    let wires = p.schematic.wires.values();
    wires
        .filter(|w| w.sheet_id == s.sheet_id)
        .flat_map(|w| [w.a, w.b])
        .filter(|e| old.contains(e) && !new.contains(e))
        .count()
}

fn apply_step(p: &mut Project, cmd: &Command) -> Result<Applied, CommandError> {
    use Command::*;
    let mut created = vec![];
    let mut warnings = vec![];
    let mut route = None;
    let mut replication = None;
    match cmd {
        SetProjectName { name } => {
            if name.trim().is_empty() {
                return Err(CommandError::Invalid("project name is empty".into()));
            }
            p.name = name.trim().into();
        }
        AddRequirement { text } => {
            let id = new_id("req");
            p.requirements.push(Requirement {
                id: id.clone(),
                text: text.clone(),
            });
            created.push(id);
        }
        // Schema-v9 requirement record (ADR-0057): eak-core checks the status rules; the
        // integrity pass after apply checks the whole record again.
        SetRequirementField {
            path,
            status,
            value,
            source,
            derived_from,
            owner,
            risk_if_wrong,
            note,
            supersede,
        } => {
            // DESK study §2.3: DERIVED is written only by a deterministic evaluator (the domain
            // classifier, through ClassifyDomain), never through this command.
            if *status == ReqStatus::Derived {
                return Err(CommandError::Precondition(format!(
                    "requirement {path}: DERIVED is written only by a deterministic evaluator (ClassifyDomain for the domain.* classification); record a computed value as NEEDS_CONFIRMATION with source kind calculation"
                )));
            }
            let entry = ReqEntry {
                status: *status,
                value: value.clone(),
                source: source.clone(),
                derived_from: derived_from.clone(),
                owner: owner.clone(),
                risk_if_wrong: risk_if_wrong.clone(),
                note: note.clone(),
                updated_at_ms: now_ms_u64(),
                updated_revision: p.revision + 1,
                conflicts: vec![],
            };
            let done = p
                .requirement_set
                .record(path, entry, *supersede)
                .map_err(requirement_error)?;
            if done == eak_core::requirements::Recorded::Conflict {
                warnings.push(format!(
                    "requirement {path}: the value differs from the recorded one, so it was recorded beside it as a conflict; a person resolves it (ResolveRequirementConflict)"
                ));
            }
        }
        ClearRequirementField { path } => {
            p.requirement_set.clear(path).map_err(requirement_error)?;
        }
        ResolveRequirementConflict {
            path,
            keep,
            owner,
            note,
        } => {
            let (at, rev) = (now_ms_u64(), p.revision + 1);
            p.requirement_set
                .resolve(path, *keep, owner, note.as_deref(), at, rev)
                .map_err(requirement_error)?;
        }
        ClassifyDomain => {
            use eak_engineering::domain;
            let c = domain::classify(&p.requirement_set);
            let plan = domain::plan(&p.requirement_set, &c, now_ms_u64(), p.revision + 1);
            if plan.is_empty() {
                return Err(CommandError::NothingTo(
                    "classify: the recorded classification already matches the record".into(),
                ));
            }
            for (key, entry) in plan {
                match entry {
                    Some(e) => p.requirement_set.set(key, e).map_err(requirement_error)?,
                    None => {
                        p.requirement_set.fields.remove(key);
                    }
                }
            }
            let open = |v: domain::Verdict| c.classes.iter().filter(|r| r.verdict == v).count();
            let (unsure, disputed) = (
                open(domain::Verdict::NeedsConfirmation),
                open(domain::Verdict::Conflict),
            );
            if unsure + disputed > 0 {
                warnings.push(format!(
                    "classification: {unsure} class(es) need confirmation and {disputed} are in conflict; a person confirms or resolves them"
                ));
            }
        }
        UpsertRequirementItem {
            item_id,
            kind,
            name,
            parent,
        } => {
            let new = p
                .requirement_set
                .upsert_item(item_id.as_deref(), *kind, name, parent.as_deref())
                .map_err(requirement_error)?;
            created.extend(new);
        }
        DeleteRequirementItem { item_id } => {
            p.requirement_set
                .delete_item(item_id)
                .map_err(requirement_error)?;
        }
        SetProjectProperty { key, value } => {
            let key = key.trim();
            if key.is_empty() {
                return Err(CommandError::Invalid("property key is empty".into()));
            }
            match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                Some(v) if p.properties.get(key).is_some_and(|old| old == v) => {
                    return Err(CommandError::NothingTo(format!(
                        "property: {key} already has that value"
                    )));
                }
                Some(v) => {
                    p.properties.insert(key.into(), v.into());
                }
                None => {
                    if p.properties.remove(key).is_none() {
                        return Err(CommandError::NothingTo(format!(
                            "property: {key} is not set"
                        )));
                    }
                }
            }
        }
        ImportLibraryComponent { component_id } => {
            if p.library.contains_key(component_id) {
                return Err(CommandError::NothingTo(format!(
                    "import: {component_id} is already in the project"
                )));
            }
            ensure_component(p, component_id, &mut warnings)?;
        }
        UpsertComponentDefinition { definition } => {
            // A definition without graphics is a v2 box symbol: draw its box (ADR-0040).
            let mut definition = definition.clone();
            definition.symbol.upgrade_box();
            let problems = definition.validate();
            if !problems.is_empty() {
                return Err(CommandError::Invalid(problems.join("; ")));
            }
            // An edit that leaves the land pattern alone (a rating, a name) is not held up by it.
            let same_land = p.library.get(&definition.id).is_some_and(|old| {
                old.footprint == definition.footprint && old.pin_map == definition.pin_map
            });
            check_land_pattern(&definition, same_land, &mut warnings)?;
            if !definition.is_reviewed() {
                warnings.push(format!(
                    "{}: UNVERIFIED part. Nobody has compared its pinout, land pattern and ratings with the manufacturer's datasheet; list it as open until a person has",
                    definition.id
                ));
            }
            if let Some(old) = p.library.get(&definition.id) {
                // Existing instances must keep valid pins.
                for s in p
                    .schematic
                    .symbols
                    .values()
                    .filter(|s| s.component_id == definition.id)
                {
                    for pin in &old.symbol.pins {
                        if definition.pin(&pin.number).is_none() {
                            return Err(CommandError::Precondition(format!(
                                "{} uses pin {} which the new definition removes",
                                s.refdes, pin.number
                            )));
                        }
                    }
                }
            }
            p.library.insert(definition.id.clone(), *definition);
        }
        SetComponentProperties {
            component_id,
            manufacturer,
            mpn,
            distributor,
            datasheet,
        } => {
            let def = p.library.get_mut(component_id).ok_or_else(|| {
                CommandError::NotFound(format!("component {component_id} in the project library"))
            })?;
            let clean = |v: &Option<String>| {
                v.as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            };
            def.manufacturer = clean(manufacturer);
            def.mpn = clean(mpn);
            let new_distributor = clean(distributor);
            if new_distributor != def.distributor {
                // Keep the offer list in step; a different part number drops the old offer's
                // stock/price, which described another part.
                def.supplier_offers.retain(|o| o.supplier != "distributor");
                def.distributor = new_distributor;
                def.migrate_offers();
            }
            def.datasheet = clean(datasheet);
        }
        AssignComponentFootprint {
            component_id,
            footprint,
            pin_map,
        } => {
            if p.pcb
                .footprints
                .values()
                .any(|f| f.component_id == *component_id)
            {
                return Err(CommandError::Precondition(format!(
                    "{component_id} has placed PCB footprints; remove them (and re-sync) before changing its footprint"
                )));
            }
            let def = p.library.get_mut(component_id).ok_or_else(|| {
                CommandError::NotFound(format!("component {component_id} in the project library"))
            })?;
            let mut next = def.clone();
            next.footprint = footprint.clone();
            next.pin_map = pin_map.clone();
            let problems = next.validate();
            if !problems.is_empty() {
                return Err(CommandError::Invalid(problems.join("; ")));
            }
            check_land_pattern(&next, false, &mut warnings)?;
            next.provenance = format!(
                "{}; footprint reassigned to {}",
                def.provenance, footprint.name
            );
            *def = next;
        }
        AddSheet { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CommandError::Invalid("sheet name is empty".into()));
            }
            if let Some(existing) = p
                .schematic
                .sheets
                .values()
                .find(|s| s.name.eq_ignore_ascii_case(trimmed))
            {
                return Err(CommandError::Precondition(format!(
                    "sheet named '{}' already exists (sheet_id: {})",
                    existing.name, existing.id
                )));
            }
            let id = new_id("sht");
            let order = p
                .schematic
                .sheets
                .values()
                .map(|s| s.order)
                .max()
                .unwrap_or(0)
                + 1;
            p.schematic.sheets.insert(
                id.clone(),
                Sheet {
                    id: id.clone(),
                    name: trimmed.to_string(),
                    width: A4_LANDSCAPE.0,
                    height: A4_LANDSCAPE.1,
                    format: Some(DrawingFormat::standard()),
                    order,
                },
            );
            created.push(id);
        }
        RenameSheet { sheet_id, name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(CommandError::Invalid("sheet name is empty".into()));
            }
            let old = p
                .schematic
                .sheets
                .get(sheet_id)
                .ok_or_else(|| CommandError::NotFound(format!("sheet {sheet_id}")))?
                .name
                .clone();
            if old == name {
                return Err(CommandError::Invalid(format!(
                    "sheet is already named {name}"
                )));
            }
            if let Some(other) = p
                .schematic
                .sheets
                .values()
                .find(|s| &s.id != sheet_id && s.name.trim() == name)
            {
                return Err(CommandError::Invalid(format!(
                    "sheet {} is already named {name}",
                    other.id
                )));
            }
            let before = netlist::build(p);
            if let Some(s) = p.schematic.sheets.get_mut(sheet_id) {
                s.name = name.to_string();
            }
            let renamed = renamed_nets(&before, &netlist::build(p));
            if !renamed.is_empty() {
                rename_nets(p, &renamed);
                let list: Vec<String> = renamed.iter().map(|(a, b)| format!("{a} → {b}")).collect();
                warnings.push(format!(
                    "renamed {} net(s) named by this sheet's local labels: {}",
                    renamed.len(),
                    list.join(", ")
                ));
            }
        }
        DeleteSheet { sheet_id } => {
            if !p.schematic.sheets.contains_key(sheet_id) {
                return Err(CommandError::NotFound(format!("sheet {sheet_id}")));
            }
            if p.schematic.sheets.len() == 1 {
                return Err(CommandError::Precondition(
                    "a project keeps at least one sheet".into(),
                ));
            }
            let contents = sheet_contents(p, sheet_id);
            if !contents.is_empty() {
                return Err(CommandError::Precondition(format!(
                    "sheet is not empty ({}); delete its contents first, in the same batch to keep one undo step",
                    contents.join(", ")
                )));
            }
            p.schematic.sheets.remove(sheet_id);
            for z in p.pcb.floor_zones.values_mut() {
                z.sheets.retain(|s| s != sheet_id);
            }
        }
        ReorderSheets { sheet_ids } => {
            let mut given: Vec<&Id> = sheet_ids.iter().collect();
            given.sort();
            given.dedup();
            let have: Vec<&Id> = p.schematic.sheets.keys().collect();
            if given.len() != sheet_ids.len() || given != have {
                return Err(CommandError::Invalid(
                    "the new order must name every sheet exactly once".into(),
                ));
            }
            let now: Vec<Id> = p.sheets_in_order().iter().map(|s| s.id.clone()).collect();
            if now == *sheet_ids {
                return Err(CommandError::Invalid(
                    "sheets are already in this order".into(),
                ));
            }
            for (i, id) in sheet_ids.iter().enumerate() {
                if let Some(s) = p.schematic.sheets.get_mut(id) {
                    s.order = i as u32 + 1;
                }
            }
        }
        TidySheet { sheet_id } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            let done = crate::tidy::tidy_sheet(p, &sheet)?;
            created.extend(done.created);
            warnings.extend(done.warnings);
        }
        AddCircuitBlock { .. } => {
            let done = crate::circuit_block::expand(p, cmd)?;
            created.extend(done.created);
            warnings.extend(done.warnings);
        }
        LayoutSchematic {
            sheet_id,
            keep,
            only,
        } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            let kept = schematic_layout::kept_symbols(p, &sheet, keep, only.as_deref())?;
            let done = schematic_layout::layout_around(p, &sheet, &kept)?;
            created.extend(done.created);
            warnings.extend(done.warnings);
        }
        PlaceSymbol {
            sheet_id,
            component_id,
            position,
            rotation,
            refdes,
            value,
            mirror,
            no_connects,
        } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            if let Some(s) = p.schematic.sheets.get(&sheet) {
                if !on_page(s, *position) {
                    return Err(CommandError::Invalid(format!(
                        "position ({:.2}, {:.2}) mm is outside sheet {} ({} x {} mm, origin at its lower-left corner); place the symbol on the sheet",
                        to_mm(position.x),
                        to_mm(position.y),
                        s.name,
                        to_mm(s.width),
                        to_mm(s.height)
                    )));
                }
            }
            ensure_component(p, component_id, &mut warnings)?;
            let def = &p.library[component_id];
            if let Some(pin) = no_connects
                .iter()
                .find(|n| !def.symbol.pins.iter().any(|q| &q.number == *n))
            {
                return Err(CommandError::NotFound(format!("{component_id} pin {pin}")));
            }
            let refdes = match refdes {
                Some(r) if p.schematic.symbols.values().any(|s| &s.refdes == r) => {
                    return Err(CommandError::Precondition(format!(
                        "reference designator {r} already used"
                    )));
                }
                Some(r) => r.clone(),
                None => next_refdes(p, &def.refdes_prefix),
            };
            let value = value.as_ref().unwrap_or(&def.default_value);
            let (value, tolerance) = value_and_tolerance(value, None)?;
            let id = new_id("sym");
            let new_sym = SymbolInstance {
                id: id.clone(),
                sheet_id: sheet.clone(),
                component_id: component_id.clone(),
                refdes: refdes.clone(),
                value,
                position: *position,
                rotation: *rotation,
                mirror: *mirror,
                field_visibility: BTreeMap::new(),
                field_placement: Default::default(),
                tolerance_pct: tolerance.filter(|t| *t > 0.0),
                pin_uses: Default::default(),
                converter_output: None,
            };
            let new_box = symbol_bounds_nm(p, &new_sym);
            for other in p.schematic.symbols.values().filter(|s| s.sheet_id == sheet) {
                let ob = symbol_bounds_nm(p, other);
                if new_box.0 < ob.2 && new_box.2 > ob.0 && new_box.1 < ob.3 && new_box.3 > ob.1 {
                    warnings.push(format!(
                        "symbol {} overlaps {} on sheet {}; move it to a free spot on the 2.54 mm grid",
                        refdes, other.refdes, sheet
                    ));
                    break;
                }
            }
            p.schematic.symbols.insert(id.clone(), new_sym);
            created.push(id.clone());
            let marked: BTreeSet<&String> = no_connects.iter().collect();
            for pin in marked {
                let nc = new_id("nc");
                p.schematic.no_connects.insert(
                    nc.clone(),
                    NoConnect {
                        id: nc.clone(),
                        symbol_id: id.clone(),
                        pin: pin.clone(),
                    },
                );
                created.push(nc);
            }
        }
        MoveSymbol {
            symbol_id,
            position,
        } => {
            let old = symbol(p, symbol_id)?.clone();
            if old.position == *position {
                return Err(CommandError::NothingTo(
                    "move: symbol already at that position".into(),
                ));
            }
            p.schematic
                .symbols
                .get_mut(symbol_id)
                .expect("checked")
                .position = *position;
            if let Some(s) = p.schematic.sheets.get(&old.sheet_id) {
                if on_page(s, old.position) && !on_page(s, *position) {
                    warnings.push(format!("{} is now outside sheet {}", old.refdes, s.name));
                }
            }
        }
        RotateSymbol {
            symbol_id,
            rotation,
        } => {
            let s = p
                .schematic
                .symbols
                .get_mut(symbol_id)
                .ok_or_else(|| CommandError::NotFound(format!("symbol {symbol_id}")))?;
            let turn = i64::from(rotation.degrees()) - i64::from(s.rotation.degrees());
            let turn = Rotation::from_degrees(turn).unwrap_or_default();
            for place in s.field_placement.values_mut() {
                place.offset = turn.apply(place.offset);
            }
            s.rotation = *rotation;
        }
        FlipSymbol { symbol_id, axis } => {
            // Sheet transform T = R(rotation) . M^mirror. A horizontal flip H = M gives
            // M . R(t) . M^m = R(-t) . M^(m+1); a vertical flip is R180 . H.
            let s = p
                .schematic
                .symbols
                .get_mut(symbol_id)
                .ok_or_else(|| CommandError::NotFound(format!("symbol {symbol_id}")))?;
            let r = s.rotation.inverse();
            s.rotation = match axis {
                FlipAxis::Horizontal => r,
                FlipAxis::Vertical => r.next().next(),
            };
            s.mirror = !s.mirror;
            for place in s.field_placement.values_mut() {
                match axis {
                    FlipAxis::Horizontal => place.offset.x = -place.offset.x,
                    FlipAxis::Vertical => place.offset.y = -place.offset.y,
                }
            }
        }
        SetSymbolValue {
            symbol_id,
            value,
            tolerance_pct,
        } => {
            symbol(p, symbol_id)?;
            let (value, tolerance) = value_and_tolerance(value, *tolerance_pct)?;
            let s = p.schematic.symbols.get_mut(symbol_id).expect("checked");
            s.value = value;
            if let Some(t) = tolerance {
                s.tolerance_pct = Some(t).filter(|t| *t > 0.0);
            }
        }
        SetPinUse {
            symbol_id,
            pin,
            pin_use,
        } => {
            let s = symbol(p, symbol_id)?;
            let name = format!("{}.{pin}", s.refdes);
            let kind = p.library[&s.component_id]
                .pin(pin)
                .ok_or_else(|| CommandError::NotFound(format!("pin {name}")))?
                .electrical_type;
            if s.pin_uses.get(pin) == pin_use.as_ref() {
                return Err(CommandError::NothingTo(format!(
                    "pin use: {name} is already recorded that way"
                )));
            }
            if pin_use.is_some_and(|u| !u.possible(kind)) {
                return Err(CommandError::Invalid(format!(
                    "pin use: {name} is {kind:?} in the library and cannot be used as {:?}; only a bidirectional pin has a choice. If the library is wrong, correct the part (UpsertComponentDefinition)",
                    pin_use.expect("checked")
                )));
            }
            let s = p.schematic.symbols.get_mut(symbol_id).expect("checked");
            match pin_use {
                Some(u) => s.pin_uses.insert(pin.clone(), *u),
                None => s.pin_uses.remove(pin),
            };
        }
        SetConverterOutput { symbol_id, net } => {
            let s = symbol(p, symbol_id)?;
            if s.converter_output == *net {
                return Err(CommandError::NothingTo(format!(
                    "converter output: {} is already recorded that way",
                    s.refdes
                )));
            }
            if let Some(net) = net {
                if let Some(why) = eak_validation::converter_output_problem(p, symbol_id, net) {
                    return Err(CommandError::Invalid(format!("converter output: {why}")));
                }
            }
            let s = p.schematic.symbols.get_mut(symbol_id).expect("checked");
            s.converter_output = net.clone();
        }
        SetRefdes { symbol_id, refdes } => {
            symbol(p, symbol_id)?;
            if refdes.trim().is_empty() {
                return Err(CommandError::Invalid("empty reference designator".into()));
            }
            if p.schematic
                .symbols
                .values()
                .any(|s| &s.refdes == refdes && &s.id != symbol_id)
            {
                return Err(CommandError::Precondition(format!(
                    "reference designator {refdes} already used"
                )));
            }
            p.schematic
                .symbols
                .get_mut(symbol_id)
                .expect("checked")
                .refdes = refdes.clone();
            if let Some(fp) = p
                .pcb
                .footprints
                .values_mut()
                .find(|f| &f.symbol_id == symbol_id)
            {
                fp.refdes = refdes.clone();
            }
        }
        DeleteSymbol { symbol_id } => {
            symbol(p, symbol_id)?;
            p.schematic.symbols.remove(symbol_id);
            p.schematic
                .no_connects
                .retain(|_, n| &n.symbol_id != symbol_id);
            p.schematic
                .serves
                .retain(|cap, at| cap != symbol_id && &at.symbol_id != symbol_id);
            p.constraints.pin_currents.remove(symbol_id);
            let fps: Vec<Id> = p
                .pcb
                .footprints
                .values()
                .filter(|f| &f.symbol_id == symbol_id)
                .map(|f| f.id.clone())
                .collect();
            for f in fps {
                p.pcb.footprints.remove(&f);
                warnings.push(format!(
                    "removed footprint {f} realising the deleted symbol"
                ));
            }
        }
        AddWire { sheet_id, a, b } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            if a == b {
                return Err(CommandError::Invalid("wire has zero length".into()));
            }
            let hits = passes_through(*a, *b, &connection_points(p, &sheet), &[*a, *b]);
            if !hits.is_empty() {
                warnings.push(format!(
                    "wire passes over {} pin(s) and connects them",
                    hits.len()
                ));
            }
            let id = new_id("wir");
            p.schematic.wires.insert(
                id.clone(),
                Wire {
                    id: id.clone(),
                    sheet_id: sheet,
                    a: *a,
                    b: *b,
                },
            );
            created.push(id);
        }
        DeleteWire { wire_id } => {
            p.schematic
                .wires
                .remove(wire_id)
                .ok_or_else(|| CommandError::NotFound(format!("wire {wire_id}")))?;
        }
        MoveWire { wire_id, a, b } => {
            let w = p
                .schematic
                .wires
                .get(wire_id)
                .ok_or_else(|| CommandError::NotFound(format!("wire {wire_id}")))?
                .clone();
            if a == b {
                return Err(CommandError::Invalid("wire has zero length".into()));
            }
            if (w.a, w.b) == (*a, *b) {
                return Err(CommandError::NothingTo(
                    "move: wire already at that position".into(),
                ));
            }
            let hits = passes_through(*a, *b, &connection_points(p, &w.sheet_id), &[*a, *b]);
            if !hits.is_empty() {
                warnings.push(format!(
                    "wire passes over {} pin(s) and connects them",
                    hits.len()
                ));
            }
            let w = p.schematic.wires.get_mut(wire_id).expect("checked");
            w.a = *a;
            w.b = *b;
        }
        ConnectPins {
            a_symbol,
            a_pin,
            b_symbol,
            b_pin,
        } => {
            let sa = symbol(p, a_symbol)?.clone();
            let sb = symbol(p, b_symbol)?.clone();
            if sa.sheet_id != sb.sheet_id {
                return Err(CommandError::Precondition(
                    "pins are on different sheets; use net labels".into(),
                ));
            }
            let pa = p
                .pin_position(&sa, a_pin)
                .ok_or_else(|| CommandError::NotFound(format!("{} pin {a_pin}", sa.refdes)))?;
            let pb = p
                .pin_position(&sb, b_pin)
                .ok_or_else(|| CommandError::NotFound(format!("{} pin {b_pin}", sb.refdes)))?;
            if pa == pb {
                return Err(CommandError::NothingTo(
                    "connect: pins already coincide".into(),
                ));
            }
            let nets = schematic_wires::Nets::of(&netlist::build(p));
            let own = [(a_symbol, a_pin), (b_symbol, b_pin)];
            let own: BTreeSet<String> = own
                .into_iter()
                .filter_map(|(s, pin)| schematic_wires::net_of(&nets, s, pin))
                .collect();
            let route = schematic_wires::connect(p, &sa.sheet_id, &nets, &own, pa, pb);
            let route = route.ok_or_else(|| CommandError::Precondition(format!(
                "no wire from {0}.{a_pin} reaches {1}.{b_pin} without touching another net: a pin of another net shuts one of them in. Call MoveSymbol on {1} to a place with a free grid step around its pins and connect again, or call LabelPin on both pins with one net name",
                sa.refdes, sb.refdes
            )))?;
            if route.legs.is_empty() {
                warnings.push(format!(
                    "{}.{a_pin} and {}.{b_pin} are joined by wires already; nothing was drawn",
                    sa.refdes, sb.refdes
                ));
            }
            if let Some(over) = &route.over {
                warnings.push(format!(
                    "the wire runs over {over}, because there is no way around it; use MoveSymbol to make room, or LayoutSchematic to redraw the sheet"
                ));
            }
            let segs = route.legs;
            for (x, y) in segs {
                let id = new_id("wir");
                p.schematic.wires.insert(
                    id.clone(),
                    Wire {
                        id: id.clone(),
                        sheet_id: sa.sheet_id.clone(),
                        a: x,
                        b: y,
                    },
                );
                created.push(id);
            }
        }
        AddNetLabel {
            sheet_id,
            name,
            position,
            kind,
            scope,
            power_style,
            orientation,
        } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            if name.trim().is_empty() {
                return Err(CommandError::Invalid("net name is empty".into()));
            }
            check_power_style(*kind, power_style)?;
            let id = new_id("lbl");
            p.schematic.labels.insert(
                id.clone(),
                NetLabel {
                    id: id.clone(),
                    sheet_id: sheet,
                    name: name.trim().into(),
                    position: *position,
                    kind: *kind,
                    scope: *scope,
                    power_style: *power_style,
                    orientation: *orientation,
                },
            );
            created.push(id);
        }
        LabelPin {
            symbol_id,
            pin,
            name,
            kind,
            scope,
            power_style,
        } => {
            check_power_style(*kind, power_style)?;
            let s = symbol(p, symbol_id)?.clone();
            let pos = p
                .pin_position(&s, pin)
                .ok_or_else(|| CommandError::NotFound(format!("{} pin {pin}", s.refdes)))?;
            if name.trim().is_empty() {
                return Err(CommandError::Invalid("net name is empty".into()));
            }
            let stub = pin_stub(p, &s, pin);
            let end = stub.map_or(pos, |(end, _)| end);
            let orientation = match kind {
                LabelKind::Power => None,
                _ => stub.and_then(|(_, outward)| LabelOrientation::towards(outward)),
            };
            let id = new_id("lbl");
            p.schematic.labels.insert(
                id.clone(),
                NetLabel {
                    id: id.clone(),
                    sheet_id: s.sheet_id.clone(),
                    name: name.trim().into(),
                    position: end,
                    kind: *kind,
                    scope: *scope,
                    power_style: *power_style,
                    orientation,
                },
            );
            created.push(id);
            if stub.is_some() {
                let id = new_id("wir");
                p.schematic.wires.insert(
                    id.clone(),
                    Wire {
                        id: id.clone(),
                        sheet_id: s.sheet_id,
                        a: pos,
                        b: end,
                    },
                );
                created.push(id);
            }
        }
        DeleteNetLabel { label_id } => {
            p.schematic
                .labels
                .remove(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
        }
        MoveNetLabel { label_id, position } => {
            let l = p
                .schematic
                .labels
                .get_mut(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            if l.position == *position {
                return Err(CommandError::NothingTo(
                    "move: label already at that position".into(),
                ));
            }
            l.position = *position;
        }
        RenameNetLabel { label_id, name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(CommandError::Invalid("net name is empty".into()));
            }
            let l = p
                .schematic
                .labels
                .get(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            if l.name == name {
                return Err(CommandError::NothingTo(format!(
                    "rename: label is already named {name}"
                )));
            }
            let before = netlist::build(p);
            if let Some(l) = p.schematic.labels.get_mut(label_id) {
                l.name = name.to_string();
            }
            let renamed = renamed_nets(&before, &netlist::build(p));
            if !renamed.is_empty() {
                rename_nets(p, &renamed);
                let list: Vec<String> = renamed.iter().map(|(a, b)| format!("{a} → {b}")).collect();
                warnings.push(format!(
                    "renamed {} net(s) on the PCB and in constraints: {}",
                    renamed.len(),
                    list.join(", ")
                ));
                let joined = renamed
                    .values()
                    .any(|t| before.nets.values().any(|n| &n.name == t));
                if joined {
                    warnings.push(format!(
                        "{name} already named a net: the rename joins those nets; run ERC"
                    ));
                }
            }
        }
        Group { members, name } => {
            let mut ids = members.clone();
            ids.sort();
            ids.dedup();
            if ids.len() < MIN_GROUP_MEMBERS {
                return Err(CommandError::Invalid(format!(
                    "a group needs at least {MIN_GROUP_MEMBERS} objects"
                )));
            }
            if ids.len() > MAX_BATCH {
                return Err(CommandError::Invalid(format!(
                    "a group can hold at most {MAX_BATCH} objects"
                )));
            }
            let mut sheet: Option<Id> = None;
            for m in &ids {
                let Some(s) = p.schematic.groupable_sheet(m) else {
                    return Err(CommandError::NotFound(format!(
                        "schematic object {m} (only symbols, wires and net labels group)"
                    )));
                };
                if *sheet.get_or_insert_with(|| s.clone()) != *s {
                    return Err(CommandError::Invalid(
                        "grouped objects must all be on one sheet".into(),
                    ));
                }
                if let Some(g) = p.schematic.group_of(m) {
                    return Err(CommandError::Precondition(format!(
                        "{m} is already in group {}; ungroup it first",
                        g.name
                    )));
                }
            }
            let name = match name.as_deref().map(str::trim) {
                Some(n) if !n.is_empty() => n.to_string(),
                _ => next_group_name(p),
            };
            if name.chars().count() > 100 {
                return Err(CommandError::Invalid(
                    "a group name is longer than 100 characters".into(),
                ));
            }
            let id = new_id("grp");
            p.schematic.groups.insert(
                id.clone(),
                SchematicGroup {
                    id: id.clone(),
                    sheet_id: sheet.expect("at least two members were checked"),
                    name,
                    members: ids,
                },
            );
            created.push(id);
        }
        Ungroup { group_id } => {
            p.schematic
                .groups
                .remove(group_id)
                .ok_or_else(|| CommandError::NotFound(format!("group {group_id}")))?;
        }
        SetNoConnect { symbol_id, pin } => {
            let s = symbol(p, symbol_id)?;
            let def = &p.library[&s.component_id];
            def.pin(pin)
                .ok_or_else(|| CommandError::NotFound(format!("{} pin {pin}", s.refdes)))?;
            if p.schematic
                .no_connects
                .values()
                .any(|n| n.symbol_id == *symbol_id && n.pin == *pin)
            {
                return Err(CommandError::NothingTo(format!(
                    "no-connect: {} pin {pin} is already marked",
                    s.refdes
                )));
            }
            let id = new_id("nc");
            p.schematic.no_connects.insert(
                id.clone(),
                NoConnect {
                    id: id.clone(),
                    symbol_id: symbol_id.clone(),
                    pin: pin.clone(),
                },
            );
            created.push(id);
        }
        DeleteNoConnect { no_connect_id } => {
            p.schematic
                .no_connects
                .remove(no_connect_id)
                .ok_or_else(|| CommandError::NotFound(format!("no-connect {no_connect_id}")))?;
        }
        SetNetLabelScope { label_id, scope } => {
            let l = p
                .schematic
                .labels
                .get_mut(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            if l.scope == *scope {
                return Err(CommandError::NothingTo(format!(
                    "scope: label {} is already {scope:?}",
                    l.name
                )));
            }
            l.scope = *scope;
            if l.kind == LabelKind::Power && *scope == NetScope::Local {
                warnings.push(format!(
                    "{} is a power port; power ports connect on every sheet whatever their scope",
                    l.name
                ));
            }
        }
        SetNetLabelKind { label_id, kind } => {
            let l = p
                .schematic
                .labels
                .get_mut(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            if l.kind == *kind {
                return Err(CommandError::NothingTo(format!(
                    "kind: label {} is already {kind:?}",
                    l.name
                )));
            }
            l.kind = *kind;
            if l.scope == NetScope::Local {
                warnings.push(format!(
                    "{} is a local label: as a power port it connects on every sheet, as a net label only on its own; run ERC",
                    l.name
                ));
            }
        }
        SetPowerPortStyle { label_id, style } => {
            let l = p
                .schematic
                .labels
                .get_mut(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            check_power_style(l.kind, style)?;
            if l.power_style == *style {
                return Err(CommandError::NothingTo(format!(
                    "power style: {} already has that style",
                    l.name
                )));
            }
            l.power_style = *style;
        }
        SetFieldVisibility {
            symbol_id,
            field,
            visible,
        } => {
            let s = p
                .schematic
                .symbols
                .get_mut(symbol_id)
                .ok_or_else(|| CommandError::NotFound(format!("symbol {symbol_id}")))?;
            if s.field_visible(*field) == *visible {
                return Err(CommandError::NothingTo(format!(
                    "field visibility: {} {field:?} is already {}",
                    s.refdes,
                    if *visible { "shown" } else { "hidden" }
                )));
            }
            if *visible == field.visible_by_default() {
                s.field_visibility.remove(field);
            } else {
                s.field_visibility.insert(*field, *visible);
            }
        }
        SetFieldPlacement {
            symbol_id,
            field,
            placement,
        } => {
            if placement.is_some_and(|f| !matches!(f.rotation, Rotation::R0 | Rotation::R90)) {
                return Err(CommandError::Invalid(
                    "field text reads left to right (R0) or bottom to top (R90)".into(),
                ));
            }
            let s = p
                .schematic
                .symbols
                .get_mut(symbol_id)
                .ok_or_else(|| CommandError::NotFound(format!("symbol {symbol_id}")))?;
            if s.field_placement.get(field) == placement.as_ref() {
                return Err(CommandError::NothingTo(format!(
                    "field placement: {} {field:?} is already there",
                    s.refdes
                )));
            }
            match placement {
                Some(f) => s.field_placement.insert(*field, *f),
                None => s.field_placement.remove(field),
            };
        }
        SetServedPin {
            capacitor_id,
            serves,
        } => {
            let cap = symbol(p, capacitor_id)?;
            let refdes = cap.refdes.clone();
            if !decoupling::is_capacitor(p, cap) {
                return Err(CommandError::Invalid(format!(
                    "served pin: {refdes} is not a two-pin capacitor"
                )));
            }
            if p.schematic.serves.get(capacitor_id) == serves.as_ref() {
                return Err(CommandError::NothingTo(format!(
                    "served pin: {refdes} is already recorded that way"
                )));
            }
            if let Some(at) = serves {
                let part = symbol(p, &at.symbol_id)?;
                let name = format!("{}.{}", part.refdes, at.pin);
                p.library[&part.component_id]
                    .pin(&at.pin)
                    .ok_or_else(|| CommandError::NotFound(format!("pin {name}")))?;
                if decoupling::is_capacitor(p, part) {
                    return Err(CommandError::Invalid(format!(
                        "served pin: {} is a capacitor too; name the pin of the part it decouples",
                        part.refdes
                    )));
                }
                let nl = netlist::build(p);
                let Some((_, net)) = decoupling::supply_side(p, &nl, capacitor_id) else {
                    return Err(CommandError::Precondition(format!(
                        "served pin: {refdes} is not between a supply and a ground; connect it first"
                    )));
                };
                let other = nl.pin_net.get(&(at.symbol_id.clone(), at.pin.clone()));
                if other.map(String::as_str) != Some(net) {
                    return Err(CommandError::Precondition(format!(
                        "served pin: {name} is on {}, but {refdes} is on {net}; name a pin on {net}",
                        other.map_or("no net", String::as_str)
                    )));
                }
            }
            match serves {
                Some(at) => p.schematic.serves.insert(capacitor_id.clone(), at.clone()),
                None => p.schematic.serves.remove(capacitor_id),
            };
        }
        SetNetLabelOrientation {
            label_id,
            orientation,
        } => {
            let l = p
                .schematic
                .labels
                .get_mut(label_id)
                .ok_or_else(|| CommandError::NotFound(format!("label {label_id}")))?;
            if l.orientation == *orientation {
                return Err(CommandError::NothingTo(format!(
                    "label orientation: {} already has that orientation",
                    l.name
                )));
            }
            l.orientation = *orientation;
        }
        AddBus {
            sheet_id,
            name,
            points,
            entries,
        } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            check_bus(name, points)?;
            if bus_members(name).is_none() {
                warnings.push(format!(
                    "'{}' is not a legal bus name (NAME[m..n] or {{A,B}}); ERC-017 reports it",
                    name.trim()
                ));
            }
            let id = new_id("bus");
            let bus = Bus {
                id: id.clone(),
                sheet_id: sheet,
                name: name.trim().into(),
                points: points.clone(),
            };
            created.push(id.clone());
            for (bus_point, wire_point) in entries {
                check_bus_entry(&bus, *bus_point, *wire_point)?;
                let entry = new_id("be");
                p.schematic.bus_entries.insert(
                    entry.clone(),
                    BusEntry {
                        id: entry.clone(),
                        sheet_id: bus.sheet_id.clone(),
                        bus_id: id.clone(),
                        bus_point: *bus_point,
                        wire_point: *wire_point,
                    },
                );
                created.push(entry);
            }
            p.schematic.buses.insert(id, bus);
        }
        MoveBus { bus_id, points } => {
            let b = p
                .schematic
                .buses
                .get_mut(bus_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus {bus_id}")))?;
            check_bus(&b.name, points)?;
            if b.points == *points {
                return Err(CommandError::NothingTo(
                    "move: bus already has that path".into(),
                ));
            }
            b.points = points.clone();
            let b = b.clone();
            let off = p
                .schematic
                .bus_entries
                .values()
                .filter(|e| e.bus_id == *bus_id && !b.touches(e.bus_point, ON_SEGMENT_TOL_NM))
                .count();
            if off > 0 {
                warnings.push(format!(
                    "{off} bus entr{} no longer on bus {}; move them (MoveBusEntry) or run ERC (ERC-019)",
                    if off == 1 { "y is" } else { "ies are" },
                    b.name
                ));
            }
        }
        DeleteBus { bus_id } => {
            p.schematic
                .buses
                .remove(bus_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus {bus_id}")))?;
            let before = p.schematic.bus_entries.len();
            p.schematic.bus_entries.retain(|_, e| e.bus_id != *bus_id);
            let removed = before - p.schematic.bus_entries.len();
            if removed > 0 {
                warnings.push(format!(
                    "removed {removed} bus entr{} of the deleted bus",
                    if removed == 1 { "y" } else { "ies" }
                ));
            }
        }
        AddBusEntry {
            bus_id,
            bus_point,
            wire_point,
        } => {
            let b = p
                .schematic
                .buses
                .get(bus_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus {bus_id}")))?;
            check_bus_entry(b, *bus_point, *wire_point)?;
            let id = new_id("be");
            let sheet_id = b.sheet_id.clone();
            p.schematic.bus_entries.insert(
                id.clone(),
                BusEntry {
                    id: id.clone(),
                    sheet_id,
                    bus_id: bus_id.clone(),
                    bus_point: *bus_point,
                    wire_point: *wire_point,
                },
            );
            created.push(id);
        }
        MoveBusEntry {
            entry_id,
            bus_point,
            wire_point,
        } => {
            let e = p
                .schematic
                .bus_entries
                .get(entry_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus entry {entry_id}")))?;
            if (e.bus_point, e.wire_point) == (*bus_point, *wire_point) {
                return Err(CommandError::NothingTo(
                    "move: bus entry already at that position".into(),
                ));
            }
            let b = p
                .schematic
                .buses
                .get(&e.bus_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus {}", e.bus_id)))?;
            check_bus_entry(b, *bus_point, *wire_point)?;
            let e = p.schematic.bus_entries.get_mut(entry_id).expect("checked");
            e.bus_point = *bus_point;
            e.wire_point = *wire_point;
        }
        DeleteBusEntry { entry_id } => {
            p.schematic
                .bus_entries
                .remove(entry_id)
                .ok_or_else(|| CommandError::NotFound(format!("bus entry {entry_id}")))?;
        }
        AddSheetGraphic { sheet_id, graphic } => {
            let sheet = sheet_or_first(p, sheet_id)?;
            let problems = graphic.validate();
            if !problems.is_empty() {
                return Err(CommandError::Invalid(problems.join("; ")));
            }
            let id = new_id("gfx");
            p.schematic.graphics.insert(
                id.clone(),
                SheetGraphic {
                    id: id.clone(),
                    sheet_id: sheet,
                    graphic: graphic.clone(),
                },
            );
            created.push(id);
        }
        MoveSheetGraphic { graphic_id, by } => {
            let g = p
                .schematic
                .graphics
                .get_mut(graphic_id)
                .ok_or_else(|| CommandError::NotFound(format!("sheet graphic {graphic_id}")))?;
            if *by == Point::default() {
                return Err(CommandError::NothingTo("move: the offset is zero".into()));
            }
            g.graphic = g.graphic.translated(*by);
        }
        DeleteSheetGraphic { graphic_id } => {
            p.schematic
                .graphics
                .remove(graphic_id)
                .ok_or_else(|| CommandError::NotFound(format!("sheet graphic {graphic_id}")))?;
        }
        SetSheetFormat { sheet_id, format } => {
            if let Some(f) = format {
                let problems = f.validate();
                if !problems.is_empty() {
                    return Err(CommandError::Invalid(problems.join("; ")));
                }
            }
            let s = p
                .schematic
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| CommandError::NotFound(format!("sheet {sheet_id}")))?;
            if s.format == *format {
                return Err(CommandError::NothingTo(format!(
                    "format: sheet {} already has that drawing format",
                    s.name
                )));
            }
            s.format = format.clone();
        }
        SetSheetSize {
            sheet_id,
            width,
            height,
        } => {
            let sides = SHEET_SIDE.0..=SHEET_SIDE.1;
            if !sides.contains(width) || !sides.contains(height) {
                return Err(CommandError::Invalid(format!(
                    "a sheet side must be {} to {} mm",
                    to_mm(SHEET_SIDE.0),
                    to_mm(SHEET_SIDE.1)
                )));
            }
            let s = p
                .schematic
                .sheets
                .get_mut(sheet_id)
                .ok_or_else(|| CommandError::NotFound(format!("sheet {sheet_id}")))?;
            if (s.width, s.height) == (*width, *height) {
                return Err(CommandError::NothingTo(format!(
                    "size: sheet {} already has that size",
                    s.name
                )));
            }
            (s.width, s.height) = (*width, *height);
            let s = &p.schematic.sheets[sheet_id];
            let off: Vec<&str> = p
                .schematic
                .symbols
                .values()
                .filter(|q| q.sheet_id == *sheet_id && !on_page(s, q.position))
                .map(|q| q.refdes.as_str())
                .collect();
            if !off.is_empty() {
                warnings.push(format!(
                    "{} symbol(s) are now outside sheet {}: {}",
                    off.len(),
                    s.name,
                    off.join(", ")
                ));
            }
        }
        Annotate {
            order,
            scope,
            symbols,
            reset,
        } => {
            let pending = |s: &SymbolInstance| s.refdes.ends_with('?') || s.refdes.is_empty();
            let mut ids: Vec<Id> = match scope {
                AnnotateScope::Unannotated => p
                    .schematic
                    .symbols
                    .values()
                    .filter(|s| pending(s))
                    .map(|s| s.id.clone())
                    .collect(),
                AnnotateScope::All => p.schematic.symbols.keys().cloned().collect(),
                AnnotateScope::Selection => {
                    if symbols.is_empty() {
                        return Err(CommandError::Invalid(
                            "annotate: the selection scope needs the symbols to annotate".into(),
                        ));
                    }
                    for id in symbols {
                        symbol(p, id)?;
                    }
                    let mut v = symbols.clone();
                    v.sort();
                    v.dedup();
                    v
                }
            };
            let placeholder = |p: &Project, id: &Id| {
                let prefix = &p.library[&p.schematic.symbols[id].component_id].refdes_prefix;
                format!("{prefix}?")
            };
            if *reset {
                ids.retain(|id| p.schematic.symbols[id].refdes != placeholder(p, id));
                if ids.is_empty() {
                    return Err(CommandError::NothingTo(
                        "annotate: every designator in scope is already reset".into(),
                    ));
                }
                for id in ids {
                    let r = placeholder(p, &id);
                    p.schematic.symbols.get_mut(&id).expect("exists").refdes = r;
                }
            } else if ids.is_empty() {
                return Err(CommandError::NothingTo(
                    "annotate: every symbol already has a reference designator".into(),
                ));
            } else {
                // Sheet order, then the chosen reading order; the id settles ties.
                let rank = |p: &Project, id: &Id| {
                    let s = &p.schematic.symbols[id];
                    let sheet = p
                        .schematic
                        .sheets
                        .get(&s.sheet_id)
                        .map_or(u32::MAX, |sh| sh.order);
                    // Y points up: the top of the sheet is the largest Y.
                    let (a, b) = match order {
                        AnnotateOrder::Across => (-s.position.y, s.position.x),
                        AnnotateOrder::Down => (s.position.x, -s.position.y),
                    };
                    (sheet, s.sheet_id.clone(), a, b, id.clone())
                };
                ids.sort_by_key(|id| rank(p, id));
                // Free the designators in scope first, so they renumber from the lowest free number.
                for id in &ids {
                    let r = placeholder(p, id);
                    p.schematic.symbols.get_mut(id).expect("exists").refdes = r;
                }
                for id in ids {
                    let prefix = p.library[&p.schematic.symbols[&id].component_id]
                        .refdes_prefix
                        .clone();
                    let r = next_refdes(p, &prefix);
                    p.schematic.symbols.get_mut(&id).expect("exists").refdes = r;
                }
            }
        }
        SetBoardOutline { points } => {
            if points.len() < 3 || polygon_self_intersects(points) {
                return Err(CommandError::Invalid(
                    "board outline must be a simple polygon with at least 3 vertices".into(),
                ));
            }
            // Arc edges stay while every edge still exists and the shape stays simple (a vertex
            // drag); otherwise edge numbers change meaning and the edges become straight.
            let keep = points.len() == p.pcb.board.outline.len()
                && validate_outline_arcs(points, &p.pcb.board.outline_arcs).is_empty();
            let waiting = p.unplaced();
            p.pcb.board.outline = points.clone();
            let moved = crate::parking::step_aside(p, &waiting);
            if moved > 0 {
                warnings.push(format!(
                    "{moved} part(s) without a place on the board were parked where it now reaches; they moved beside it again"
                ));
            }
            if !keep && !p.pcb.board.outline_arcs.is_empty() {
                p.pcb.board.outline_arcs.clear();
                warnings.push(
                    "the outline's arc edges were made straight; shape them again with SetOutlineArc".into(),
                );
            }
        }
        SetStackup { stackup } => warnings.extend(set_stackup(p, stackup)?),
        SetLayerCount {
            count,
            board_thickness,
            force,
            reset,
        } => {
            let more = set_layer_count(p, *count, *board_thickness, *force, *reset)?;
            warnings.extend(more);
        }
        SyncSchematicToPcb => {
            let nl = netlist::build(p);
            // Remove footprints whose symbol no longer exists.
            let orphans: Vec<Id> = p
                .pcb
                .footprints
                .values()
                .filter(|f| !p.schematic.symbols.contains_key(&f.symbol_id))
                .map(|f| f.id.clone())
                .collect();
            for o in orphans {
                warnings.push(format!("removed footprint {o} (symbol deleted)"));
                p.pcb.footprints.remove(&o);
            }
            let symbols: Vec<SymbolInstance> = p.schematic.symbols.values().cloned().collect();
            for s in symbols {
                let def = p.library[&s.component_id].clone();
                let mut pad_nets = BTreeMap::new();
                for (pin, pads) in &def.pin_map {
                    if let Some(net) = nl.pin_net.get(&(s.id.clone(), pin.clone())) {
                        let real = nl
                            .nets
                            .get(net)
                            .is_some_and(|n| n.pins.len() + n.label_ids.len() > 1);
                        if real {
                            for pad in pads {
                                pad_nets.insert(pad.clone(), net.clone());
                            }
                        }
                    }
                }
                match p.pcb.footprints.values_mut().find(|f| f.symbol_id == s.id) {
                    Some(fp) => {
                        fp.refdes = s.refdes.clone();
                        fp.component_id = s.component_id.clone();
                        fp.pad_nets = pad_nets;
                    }
                    None => {
                        // Never stage a footprint whose pin/pad mapping is unusable: report it
                        // instead, so the component stays visibly unresolved (ADR-0035).
                        let report = eak_core::pinmap::check_component(&def);
                        if report.blocking() {
                            warnings.push(format!(
                                "{} not placed on the PCB: {}",
                                s.refdes,
                                report
                                    .messages()
                                    .into_iter()
                                    .filter(|m| !m.starts_with("warning"))
                                    .collect::<Vec<_>>()
                                    .join("; ")
                            ));
                            continue;
                        }
                        let id = new_id("fp");
                        p.pcb.footprints.insert(
                            id.clone(),
                            FootprintInstance {
                                id: id.clone(),
                                symbol_id: s.id.clone(),
                                component_id: s.component_id.clone(),
                                refdes: s.refdes.clone(),
                                position: Point::new(0, 0),
                                rotation: Rotation::R0,
                                side: Side::Top,
                                pad_nets,
                                locked: false,
                            },
                        );
                        created.push(id);
                    }
                }
            }
            crate::parking::park(p, &created);
            if !created.is_empty() {
                warnings.push(parked_note(created.len()));
                warnings.extend(eak_engineering::area_budget::budget(p).warnings);
            }
        }
        SyncSchematicToPcbSelected { changes } => {
            if changes.is_empty() {
                return Err(CommandError::Invalid(
                    "choose at least one change to apply (or run SyncSchematicToPcb for all)"
                        .into(),
                ));
            }
            // The full sync, computed on a copy exactly as SyncSchematicToPcb would do it now.
            let mut full = p.clone();
            let all = apply(&mut full, &SyncSchematicToPcb)?;
            let possible = sync_changes(p, &full);
            let chosen: std::collections::BTreeSet<&SyncChange> = changes.iter().collect();
            if chosen.len() != changes.len() {
                return Err(CommandError::Invalid("a change is listed twice".into()));
            }
            let stale: Vec<String> = chosen
                .iter()
                .filter(|c| !possible.contains(**c))
                .map(|c| c.label())
                .collect();
            if !stale.is_empty() {
                return Err(CommandError::Invalid(format!(
                    "not part of the schematic-to-PCB update at this revision: {}; preview the update again",
                    stale.join(", ")
                )));
            }
            let full_fp = |s: &Id| full.pcb.footprints.values().find(|f| &f.symbol_id == s);
            // Footprints first, so pad nets can land on a footprint added in the same command.
            for c in &chosen {
                match c {
                    SyncChange::AddFootprint { symbol_id } => {
                        let mut fp = full_fp(symbol_id).expect("listed by sync_changes").clone();
                        fp.pad_nets.clear();
                        created.push(fp.id.clone());
                        p.pcb.footprints.insert(fp.id.clone(), fp);
                    }
                    SyncChange::RemoveFootprint { symbol_id } => {
                        let id = p
                            .pcb
                            .footprints
                            .values()
                            .find(|f| &f.symbol_id == symbol_id)
                            .map(|f| f.id.clone())
                            .expect("listed by sync_changes");
                        warnings.push(format!("removed footprint {id} (symbol deleted)"));
                        p.pcb.footprints.remove(&id);
                    }
                    _ => {}
                }
            }
            for c in &chosen {
                let (SyncChange::Refdes { symbol_id }
                | SyncChange::Part { symbol_id }
                | SyncChange::PadNet { symbol_id, .. }) = c
                else {
                    continue;
                };
                let src = full_fp(symbol_id).expect("listed by sync_changes").clone();
                let Some(fp) = p
                    .pcb
                    .footprints
                    .values_mut()
                    .find(|f| &f.symbol_id == symbol_id)
                else {
                    return Err(CommandError::Invalid(format!(
                        "{} needs the footprint it belongs to: choose adding that footprint too",
                        c.label()
                    )));
                };
                match c {
                    SyncChange::Refdes { .. } => fp.refdes = src.refdes,
                    SyncChange::Part { .. } => fp.component_id = src.component_id,
                    SyncChange::PadNet { pad, .. } => match src.pad_nets.get(pad) {
                        Some(net) => {
                            fp.pad_nets.insert(pad.clone(), net.clone());
                        }
                        None => {
                            fp.pad_nets.remove(pad);
                        }
                    },
                    _ => {}
                }
            }
            // Keep the full sync's notes that concern what was applied or left out (parts it
            // would not place), and say how much is left.
            warnings.extend(all.warnings.into_iter().filter(|w| {
                !w.starts_with("removed footprint") && !w.contains("new footprint(s) parked")
            }));
            crate::parking::park(p, &created);
            if !created.is_empty() {
                warnings.push(parked_note(created.len()));
            }
            if chosen.len() < possible.len() {
                warnings.push(format!(
                    "applied {} of {} schematic-to-PCB changes; the PCB still differs from the schematic until the rest are applied",
                    chosen.len(),
                    possible.len()
                ));
            }
        }
        MoveFootprint {
            footprint_id,
            position,
            rotation,
            side,
        } => {
            let fp = p
                .pcb
                .footprints
                .get_mut(footprint_id)
                .ok_or_else(|| CommandError::NotFound(format!("footprint {footprint_id}")))?;
            if fp.locked {
                return Err(CommandError::Precondition(format!(
                    "{} is locked",
                    fp.refdes
                )));
            }
            fp.position = *position;
            if let Some(r) = rotation {
                fp.rotation = *r;
            }
            if let Some(s) = side {
                fp.side = *s;
            }
            if !p.pcb.tracks.is_empty() {
                warnings.push("existing tracks are not dragged with the footprint; run DRC".into());
            }
        }
        ReplicateLayout(ask) => {
            let done = replicate::work_out(p, ask, false)?;
            if ask.dry_run {
                warnings.push("dry run, nothing was written".into());
            } else if done.report.ready {
                *p = done.next;
                created = done.created;
                warnings.extend(replicate::told(&done.report));
            } else {
                return Err(replicate::refusal(&done.report));
            }
            replication = Some(Box::new(done.report));
        }
        MoveFootprints {
            footprint_ids,
            by,
            rotate,
        } => {
            let ids: BTreeSet<&Id> = footprint_ids.iter().collect();
            let mut around: Option<Rect> = None;
            for id in &ids {
                let fp = p.pcb.footprints.get(*id);
                let fp = fp.ok_or_else(|| CommandError::NotFound(format!("footprint {id}")))?;
                if fp.locked {
                    return Err(CommandError::Precondition(format!(
                        "{} is locked; nothing was moved",
                        fp.refdes
                    )));
                }
                let own = p.footprint_box(fp);
                around = Some(around.map_or(own, |a| a.union(&own)));
            }
            let turn = rotate.unwrap_or_default();
            let Some(around) = around else {
                return Err(CommandError::Invalid("footprint_ids is empty".into()));
            };
            if turn == Rotation::R0 && *by == Point::new(0, 0) {
                return Err(CommandError::NothingTo(
                    "move: neither a shift nor a turn is given".into(),
                ));
            }
            let middle = Point::new(
                (around.min.x + around.max.x) / 2,
                (around.min.y + around.max.y) / 2,
            );
            for id in ids {
                if let Some(fp) = p.pcb.footprints.get_mut(id) {
                    let from = fp.position.minus(middle);
                    fp.position = middle.plus(turn.apply(from)).plus(*by);
                    let degrees = fp.rotation.degrees() + turn.degrees();
                    fp.rotation = Rotation::from_degrees(degrees.into()).unwrap_or_default();
                }
            }
            if !p.pcb.tracks.is_empty() {
                warnings
                    .push("existing tracks are not dragged with the footprints; run DRC".into());
            }
        }
        SetFootprintLocked {
            footprint_id,
            locked,
        } => {
            p.pcb
                .footprints
                .get_mut(footprint_id)
                .ok_or_else(|| CommandError::NotFound(format!("footprint {footprint_id}")))?
                .locked = *locked;
        }
        AddTrack {
            layer,
            a,
            b,
            width,
            net,
            arc_deg,
        } => {
            if a == b {
                return Err(CommandError::Invalid("track has zero length".into()));
            }
            check_arc(arc_deg.filter(|s| *s != 0.0))?;
            require_layer(p, *layer, "track")?;
            let w = width.unwrap_or(p.constraints.class_for(net).track_width);
            if w <= 0 {
                return Err(CommandError::Invalid("track width must be positive".into()));
            }
            if w < p.constraints.min_track_width {
                warnings.push(
                    "track is narrower than the minimum track width (DRC will report it)".into(),
                );
            }
            let id = new_id("trk");
            p.pcb.tracks.insert(
                id.clone(),
                Track {
                    id: id.clone(),
                    layer: *layer,
                    width: w,
                    a: *a,
                    b: *b,
                    net: net.clone(),
                    arc_deg: arc_deg.filter(|s| *s != 0.0),
                },
            );
            created.push(id);
        }
        AddTracks { tracks } => {
            count_ok("paths in tracks", tracks.len(), MAX_TRACK_PATHS)?;
            for (i, t) in tracks.iter().enumerate() {
                if !(2..=MAX_PATH_POINTS).contains(&t.points.len()) {
                    return Err(CommandError::Invalid(format!(
                        "tracks[{i}].points has {} point(s); a path takes 2 to {MAX_PATH_POINTS}",
                        t.points.len()
                    )));
                }
            }
            let segments = tracks.iter().map(|t| t.points.len() - 1).sum();
            count_ok("tracks in all paths", segments, MAX_TRACKS)?;
            let mut told = Told::default();
            for (i, t) in tracks.iter().enumerate() {
                for (k, ends) in t.points.windows(2).enumerate() {
                    let item = format!("tracks[{i}], points[{k}] to points[{}]", k + 1);
                    let one = AddTrack {
                        layer: t.layer,
                        a: ends[0],
                        b: ends[1],
                        width: t.width,
                        net: t.net.clone(),
                        arc_deg: None,
                    };
                    let done = apply_step(p, &one).map_err(|e| within(&item, e))?;
                    created.extend(done.created);
                    told.add(&item, done.warnings);
                }
            }
            warnings.extend(told.lines());
        }
        DeleteTrack { track_id } => {
            p.pcb
                .tracks
                .remove(track_id)
                .ok_or_else(|| CommandError::NotFound(format!("track {track_id}")))?;
        }
        AddVia {
            position,
            net,
            drill,
            diameter,
            from,
            to,
        } => {
            let (from, to) = (
                from.unwrap_or(CopperLayer::Top),
                to.unwrap_or(CopperLayer::Bottom),
            );
            require_layer(p, from, "via start")?;
            require_layer(p, to, "via end")?;
            if from == to {
                return Err(CommandError::Invalid(
                    "a via must span at least two copper layers".into(),
                ));
            }
            // Store the span top to bottom whichever way round it was given.
            let (from, to) =
                if p.pcb.board.stackup.index_of(from) <= p.pcb.board.stackup.index_of(to) {
                    (from, to)
                } else {
                    (to, from)
                };
            let stackup = &p.pcb.board.stackup;
            if !p.constraints.via_span_allowed(stackup, from, to) {
                return Err(CommandError::Precondition(format!(
                    "a {}-{} via is blind or buried and this board does not allow that span; allowed: {}. Omit from/to for a through via, or declare the span with SetViaSpans if the fabricator offers it",
                    from.name(),
                    to.name(),
                    p.constraints.allowed_via_spans()
                )));
            }
            let class = p.constraints.class_for(net).clone();
            let (d, dia) = (
                drill.unwrap_or(class.via_drill),
                diameter.unwrap_or(class.via_diameter),
            );
            if d <= 0 || dia <= d {
                return Err(CommandError::Invalid(
                    "via diameter must exceed a positive drill".into(),
                ));
            }
            let id = new_id("via");
            p.pcb.vias.insert(
                id.clone(),
                Via {
                    id: id.clone(),
                    position: *position,
                    drill: d,
                    diameter: dia,
                    net: net.clone(),
                    from,
                    to,
                },
            );
            created.push(id);
        }
        AddVias {
            vias,
            net,
            drill,
            diameter,
            from,
            to,
        } => {
            count_ok("vias", vias.len(), MAX_VIAS)?;
            let mut told = Told::default();
            for (i, v) in vias.iter().enumerate() {
                let item = format!("vias[{i}]");
                let Some(net) = v.net.as_ref().or(net.as_ref()) else {
                    return Err(CommandError::Invalid(format!(
                        "{item} has no net: give `net` once for all vias, or in each"
                    )));
                };
                let one = AddVia {
                    position: v.position,
                    net: net.clone(),
                    drill: v.drill.or(*drill),
                    diameter: v.diameter.or(*diameter),
                    from: v.from.or(*from),
                    to: v.to.or(*to),
                };
                let done = apply_step(p, &one).map_err(|e| within(&item, e))?;
                created.extend(done.created);
                told.add(&item, done.warnings);
            }
            warnings.extend(told.lines());
        }
        DeleteVia { via_id } => {
            p.pcb
                .vias
                .remove(via_id)
                .ok_or_else(|| CommandError::NotFound(format!("via {via_id}")))?;
        }
        AddZone {
            layer,
            net,
            outline,
            clearance,
        } => {
            if outline.len() < 3 || polygon_self_intersects(outline) {
                return Err(CommandError::Invalid(
                    "zone outline must be a simple polygon".into(),
                ));
            }
            require_layer(p, *layer, "zone")?;
            let id = new_id("zon");
            let cl = clearance.unwrap_or(
                p.constraints
                    .class_for(net)
                    .clearance
                    .max(p.constraints.min_clearance),
            );
            if cl < 0 {
                return Err(CommandError::Invalid(
                    "zone clearance must not be negative".into(),
                ));
            }
            p.pcb.zones.insert(
                id.clone(),
                Zone {
                    id: id.clone(),
                    layer: *layer,
                    net: net.clone(),
                    outline: outline.clone(),
                    clearance: cl,
                },
            );
            created.push(id);
        }
        DeleteZone { zone_id } => {
            p.pcb
                .zones
                .remove(zone_id)
                .ok_or_else(|| CommandError::NotFound(format!("zone {zone_id}")))?;
        }
        MoveTrack { track_id, by } => {
            if *by == Point::default() {
                return Err(CommandError::NothingTo("move: the offset is zero".into()));
            }
            let t = p
                .pcb
                .tracks
                .get(track_id)
                .cloned()
                .ok_or_else(|| CommandError::NotFound(format!("track {track_id}")))?;
            let layers = [t.layer];
            // Collect both ends' neighbours before moving anything, so an end moved onto the
            // other old end is not moved twice.
            let at_a = attached_ends(p, &t.net, &layers, t.a, &t.id);
            let at_b = attached_ends(p, &t.net, &layers, t.b, &t.id);
            set_ends(p, &at_a, t.a.plus(*by))?;
            set_ends(p, &at_b, t.b.plus(*by))?;
            let m = p.pcb.tracks.get_mut(track_id).expect("exists");
            m.a = t.a.plus(*by);
            m.b = t.b.plus(*by);
            let followed = at_a.len() + at_b.len();
            if followed > 0 {
                warnings.push(format!(
                    "{followed} connected track end(s) followed the segment"
                ));
            }
            if p.pcb
                .vias
                .values()
                .any(|v| v.net == t.net && (v.position == t.a || v.position == t.b))
            {
                warnings.push(
                    "a via at an old end of the segment stays where it is; move it with MoveVia or check DRC".into(),
                );
            }
        }
        EditTrack {
            track_id,
            width,
            layer,
            a,
            b,
            arc_deg,
        } => {
            let before = p
                .pcb
                .tracks
                .get(track_id)
                .cloned()
                .ok_or_else(|| CommandError::NotFound(format!("track {track_id}")))?;
            let mut t = before.clone();
            if let Some(w) = width {
                if *w <= 0 {
                    return Err(CommandError::Invalid("track width must be positive".into()));
                }
                t.width = *w;
            }
            if let Some(l) = layer {
                require_layer(p, *l, "track")?;
                t.layer = *l;
            }
            if let Some(a) = a {
                t.a = *a;
            }
            if let Some(b) = b {
                t.b = *b;
            }
            if let Some(s) = arc_deg {
                check_arc(Some(*s).filter(|s| *s != 0.0))?;
                t.arc_deg = Some(*s).filter(|s| *s != 0.0);
            }
            if t.a == t.b {
                return Err(CommandError::Invalid("track has zero length".into()));
            }
            if t == before {
                return Err(CommandError::NothingTo(
                    "edit: the track already has these values".into(),
                ));
            }
            if t.width < p.constraints.min_track_width {
                warnings.push(
                    "track is narrower than the minimum track width (DRC will report it)".into(),
                );
            }
            if t.layer != before.layer {
                warnings.push(
                    "connected tracks and vias stay on their layers; add a via where the route changes layer".into(),
                );
            }
            p.pcb.tracks.insert(track_id.clone(), t);
        }
        MoveVia { via_id, position } => {
            let v = p
                .pcb
                .vias
                .get(via_id)
                .cloned()
                .ok_or_else(|| CommandError::NotFound(format!("via {via_id}")))?;
            if v.position == *position {
                return Err(CommandError::NothingTo(
                    "move: the via is already there".into(),
                ));
            }
            let layers = v.layers(&p.pcb.board.stackup);
            let ends = attached_ends(p, &v.net, &layers, v.position, "");
            set_ends(p, &ends, *position)?;
            p.pcb.vias.get_mut(via_id).expect("exists").position = *position;
            if !ends.is_empty() {
                warnings.push(format!("{} track end(s) followed the via", ends.len()));
            }
        }
        EditZone {
            zone_id,
            outline,
            net,
            layer,
            clearance,
        } => {
            let before = p
                .pcb
                .zones
                .get(zone_id)
                .cloned()
                .ok_or_else(|| CommandError::NotFound(format!("zone {zone_id}")))?;
            let mut z = before.clone();
            if let Some(o) = outline {
                check_polygon("zone", o)?;
                z.outline = o.clone();
            }
            if let Some(n) = net {
                z.net = n.clone();
            }
            if let Some(l) = layer {
                require_layer(p, *l, "zone")?;
                z.layer = *l;
            }
            if let Some(c) = clearance {
                if *c < 0 {
                    return Err(CommandError::Invalid(
                        "zone clearance must not be negative".into(),
                    ));
                }
                z.clearance = *c;
                if *c < p.constraints.min_clearance {
                    warnings.push(
                        "zone clearance is below the minimum clearance (DRC will report the copper it lets too close)".into(),
                    );
                }
            }
            if z == before {
                return Err(CommandError::NothingTo(
                    "edit: the zone already has these values".into(),
                ));
            }
            p.pcb.zones.insert(zone_id.clone(), z);
        }
        DeleteFootprint { footprint_id } => {
            let fp = p
                .pcb
                .footprints
                .get(footprint_id)
                .ok_or_else(|| CommandError::NotFound(format!("footprint {footprint_id}")))?;
            if fp.locked {
                return Err(CommandError::Precondition(format!(
                    "{} is locked; unlock it before deleting it",
                    fp.refdes
                )));
            }
            let (refdes, symbol) = (fp.refdes.clone(), fp.symbol_id.clone());
            p.pcb.footprints.remove(footprint_id);
            if p.schematic.symbols.contains_key(&symbol) {
                warnings.push(format!(
                    "{refdes} is still in the schematic, so the next schematic → PCB sync places it again; delete the symbol to remove the part"
                ));
            }
        }
        AddRegion {
            name,
            outline,
            layers,
            forbid,
            min_track_width,
            max_track_width,
        } => {
            for l in layers {
                require_layer(p, *l, "region")?;
            }
            let id = new_id("rgn");
            let r = Region {
                id: id.clone(),
                name: name.as_deref().unwrap_or("").trim().to_string(),
                outline: outline.clone(),
                layers: layers.clone(),
                forbid: forbid.iter().copied().collect(),
                min_track_width: *min_track_width,
                max_track_width: *max_track_width,
            };
            refuse_problems(r.validate())?;
            p.pcb.regions.insert(id.clone(), r);
            created.push(id);
        }
        DeleteRegion { region_id } => {
            p.pcb
                .regions
                .remove(region_id)
                .ok_or_else(|| CommandError::NotFound(format!("region {region_id}")))?;
        }
        UpsertFloorZone {
            name,
            outline,
            owner,
            sheets,
        } => {
            let name = name.trim().to_string();
            let mut ids: Vec<Id> = vec![];
            for given in sheets {
                let mut all = p.schematic.sheets.values();
                let id = match p.schematic.sheets.get(given) {
                    Some(s) => &s.id,
                    None => all
                        .find(|s| s.name == *given)
                        .map(|s| &s.id)
                        .ok_or_else(|| {
                            CommandError::NotFound(format!("sheet {given} (give an id or a name)"))
                        })?,
                };
                ids.push(id.clone());
            }
            let known = p.pcb.floor_zones.values().find(|z| z.name == name);
            let known = known.map(|z| z.id.clone());
            let id = known.clone().unwrap_or_else(|| new_id("flz"));
            let owner = owner.as_deref().map(str::trim).filter(|o| !o.is_empty());
            let z = FloorZone {
                id: id.clone(),
                name,
                outline: outline.clone(),
                owner: owner.map(str::to_string),
                sheets: ids,
            };
            refuse_problems(z.validate())?;
            p.pcb.floor_zones.insert(id.clone(), z);
            if known.is_none() {
                created.push(id);
            }
        }
        DeleteFloorZone { zone } => {
            let mut all = p.pcb.floor_zones.values();
            let id = all
                .find(|z| z.id == *zone || z.name == *zone)
                .map(|z| z.id.clone())
                .ok_or_else(|| CommandError::NotFound(format!("floor zone {zone}")))?;
            p.pcb.floor_zones.remove(&id);
        }
        SetCourtyardFillLimit { percent } => {
            if percent.is_some_and(|v| v == 0.0 || !(0.0..=100.0).contains(&v)) {
                return Err(CommandError::Invalid(
                    "percent must be above 0 and at most 100".into(),
                ));
            }
            p.constraints.courtyard_fill_limit_pct = *percent;
        }
        AddPcbText {
            layer,
            position,
            text,
            size,
            stroke_width,
            rotation,
        } => {
            let id = new_id("txt");
            let t = PcbText {
                id: id.clone(),
                layer: *layer,
                position: *position,
                text: text.clone(),
                size: size.unwrap_or(DEFAULT_DIMENSION_TEXT_NM),
                stroke_width: stroke_width.unwrap_or(0),
                rotation: rotation.unwrap_or_default(),
            };
            refuse_problems(t.validate())?;
            p.pcb.texts.insert(id.clone(), t);
            created.push(id);
        }
        MovePcbText {
            text_id,
            position,
            rotation,
        } => {
            let t = p
                .pcb
                .texts
                .get_mut(text_id)
                .ok_or_else(|| CommandError::NotFound(format!("PCB text {text_id}")))?;
            let r = rotation.unwrap_or(t.rotation);
            if t.position == *position && t.rotation == r {
                return Err(CommandError::NothingTo(
                    "move: the text is already there".into(),
                ));
            }
            t.position = *position;
            t.rotation = r;
        }
        EditPcbText {
            text_id,
            text,
            size,
            stroke_width,
            layer,
        } => {
            let t = p
                .pcb
                .texts
                .get_mut(text_id)
                .ok_or_else(|| CommandError::NotFound(format!("PCB text {text_id}")))?;
            let mut next = t.clone();
            if let Some(v) = text {
                next.text = v.clone();
            }
            next.size = size.unwrap_or(next.size);
            next.stroke_width = stroke_width.unwrap_or(next.stroke_width);
            next.layer = layer.unwrap_or(next.layer);
            if next == *t {
                return Err(CommandError::NothingTo(
                    "edit: the text already is like this".into(),
                ));
            }
            refuse_problems(next.validate())?;
            *t = next;
        }
        DeletePcbText { text_id } => {
            p.pcb
                .texts
                .remove(text_id)
                .ok_or_else(|| CommandError::NotFound(format!("PCB text {text_id}")))?;
        }
        AddDimension {
            layer,
            a,
            b,
            offset,
            unit,
            precision,
            text_size,
        } => {
            let id = new_id("dim");
            let d = PcbDimension {
                id: id.clone(),
                layer: layer.unwrap_or(DrawLayer::Documentation),
                a: *a,
                b: *b,
                offset: offset.unwrap_or(0),
                unit: unit.unwrap_or_default(),
                precision: precision.unwrap_or(2),
                text_size: text_size.unwrap_or(0),
            };
            refuse_problems(d.validate())?;
            p.pcb.dimensions.insert(id.clone(), d);
            created.push(id);
        }
        DeleteDimension { dimension_id } => {
            p.pcb
                .dimensions
                .remove(dimension_id)
                .ok_or_else(|| CommandError::NotFound(format!("dimension {dimension_id}")))?;
        }
        AddBoardCutout { outline } => {
            check_polygon("cut-out", outline)?;
            let board = p.pcb.board.outline_path();
            if board.len() < 3 {
                return Err(CommandError::Precondition(
                    "set a board outline before adding a cut-out".into(),
                ));
            }
            if outline.iter().any(|q| !point_in_polygon(*q, &board)) || edges_cross(outline, &board)
            {
                return Err(CommandError::Invalid(
                    "a cut-out must lie inside the board outline without touching its edge".into(),
                ));
            }
            if let Some(c) = p
                .pcb
                .cutouts
                .values()
                .find(|c| polygons_overlap(outline, &c.outline))
            {
                return Err(CommandError::Invalid(format!(
                    "the cut-out overlaps cut-out {}",
                    c.id
                )));
            }
            let id = new_id("cut");
            p.pcb.cutouts.insert(
                id.clone(),
                Cutout {
                    id: id.clone(),
                    outline: outline.clone(),
                },
            );
            created.push(id);
        }
        DeleteBoardCutout { cutout_id } => {
            p.pcb
                .cutouts
                .remove(cutout_id)
                .ok_or_else(|| CommandError::NotFound(format!("cut-out {cutout_id}")))?;
        }
        SetOutlineArc { edge, sweep_deg } => {
            let n = p.pcb.board.outline.len();
            if n < 3 {
                return Err(CommandError::Precondition(
                    "set a board outline before shaping its edges".into(),
                ));
            }
            if *edge >= n {
                return Err(CommandError::Invalid(format!(
                    "edge {edge} does not exist: the outline has {n} edges (0 to {})",
                    n - 1
                )));
            }
            let mut arcs: Vec<OutlineArc> = p
                .pcb
                .board
                .outline_arcs
                .iter()
                .copied()
                .filter(|a| a.edge != *edge)
                .collect();
            if let Some(s) = sweep_deg.filter(|s| *s != 0.0) {
                arcs.push(OutlineArc {
                    edge: *edge,
                    sweep_deg: s,
                });
            }
            arcs.sort_by_key(|a| a.edge);
            refuse_problems(validate_outline_arcs(&p.pcb.board.outline, &arcs))?;
            if arcs == p.pcb.board.outline_arcs {
                return Err(CommandError::NothingTo(format!(
                    "arc: edge {edge} already has that shape"
                )));
            }
            p.pcb.board.outline_arcs = arcs;
        }
        AutoPlace {
            grid,
            only_unplaced,
            bottom_passives,
        } => {
            if p.pcb.board.outline.len() < 3 {
                return Err(CommandError::Precondition(
                    "set a board outline before placement".into(),
                ));
            }
            if grid.is_some_and(|g| g <= 0) {
                return Err(CommandError::Invalid(
                    "the placement grid must be positive".into(),
                ));
            }
            let mut opt = placer::Options {
                only_unplaced: *only_unplaced,
                bottom_passives: *bottom_passives,
                ..Default::default()
            };
            if let Some(g) = grid {
                opt.grid = *g;
            }
            let res = placer::place(p, &opt);
            if *only_unplaced && res.moves.is_empty() && res.unplaced.is_empty() {
                return Err(CommandError::NothingTo(
                    "place: every footprint is already on the board".into(),
                ));
            }
            for m in &res.moves {
                let fp = p
                    .pcb
                    .footprints
                    .get_mut(&m.footprint_id)
                    .expect("placer returns existing ids");
                fp.position = m.position;
                fp.rotation = m.rotation;
                fp.side = m.side;
            }
            for (id, why) in res.unplaced {
                warnings.push(format!(
                    "could not place {}: {why}",
                    p.pcb.footprints[&id].refdes
                ));
            }
            // Measurable reasoning: recompute constraints on the result (not model-asserted).
            let a = eak_engineering::placement_intel::analyze(p);
            warnings.push(format!(
                "placement: {} snapped part(s), total airwire {:.1} mm, {} finding(s) (call analyze_placement; heuristic, not a certification)",
                a.snaps.len(),
                a.total_airwire_mm,
                a.findings.len()
            ));
            for f in a.findings.iter().take(10) {
                warnings.push(format!("{}: {}", f.rule, f.message));
            }
            if a.findings.len() > 10 {
                warnings.push(format!(
                    "{} more finding(s): call analyze_placement",
                    a.findings.len() - 10
                ));
            }
            let why: Vec<&str> = a
                .rationale
                .iter()
                .take(60)
                .map(|r| r.text.as_str())
                .collect();
            let more = a.rationale.len() - why.len();
            warnings.push(format!(
                "why each part stands where it does: {}{}",
                why.join("; "),
                if more > 0 {
                    format!("; and {more} more in analyze_placement")
                } else {
                    String::new()
                }
            ));
        }
        AutoRoute { nets, options } => {
            let begun = std::time::Instant::now();
            if p.pcb.board.outline.len() < 3 {
                return Err(CommandError::Precondition(
                    "set a board outline before routing".into(),
                ));
            }
            let mut settings = route_options(p, nets, options)?;
            settings.begun = Some(begun);
            // Areas for the nets that carry the load come first, so that the router works around
            // them. Only when the whole board is routed: a filtered call touches its nets, or its
            // region, alone.
            let hold = options.hold.clone().unwrap_or_default();
            if nets.is_none() && options.region.is_none() {
                for pour in eak_engineering::power_pour::plan(p) {
                    if hold.meets(&pour.net, &pour.outline) {
                        warnings.push(format!(
                            "power pour: {} on {} was not drawn: an open placement finding holds that net or area",
                            pour.net,
                            pour.layer.name()
                        ));
                        continue;
                    }
                    let id = new_id("zon");
                    warnings.push(format!(
                        "power pour: {} on {}, {:.1} A ({}) needs {:.1} mm of copper; DRC-008 checks its necks",
                        pour.net,
                        pour.layer.name(),
                        pour.current.amps,
                        pour.current.source,
                        pour.needs_mm
                    ));
                    p.pcb.zones.insert(
                        id.clone(),
                        Zone {
                            id: id.clone(),
                            layer: pour.layer,
                            net: pour.net,
                            outline: pour.outline,
                            clearance: pour.clearance,
                        },
                    );
                    created.push(id);
                }
            }
            // No track may end up in the antenna area of a part (DRC-021).
            let mut board = eak_engineering::placement_intel::with_part_keepouts(p);
            hold.block(&mut board);
            if !hold.nets.is_empty() {
                settings.nets = Some(hold.allowed(p, nets));
            }
            let res = router::route(&board, &settings);
            let mut report = res.report();
            report.dry_run = options.dry_run;
            route = Some(report);
            if !res.resumed.is_empty() {
                warnings.push(format!(
                    "router: {} net(s) taken over from a run that was stopped before it could write them: {}",
                    res.resumed.len(),
                    some_of(&res.resumed)
                ));
            }
            if !res.crossing_region.is_empty() {
                warnings.push(format!(
                    "router: {} net(s) have pads on both sides of the region; only the connections between pads inside it were attempted: {}",
                    res.crossing_region.len(),
                    some_of(&res.crossing_region)
                ));
            }
            if res.routed_connections == 0
                && res.failed_connections.is_empty()
                && created.is_empty()
            {
                // Say which nets are still open, so a filtered call is not read as "all done".
                let open: std::collections::BTreeSet<String> = eak_engineering::copper::analyse(p)
                    .ratsnest
                    .into_iter()
                    .map(|(n, _, _)| n)
                    .collect();
                return Err(CommandError::NothingTo(match (nets, open.is_empty()) {
                    (_, true) => "route: no unrouted connections".into(),
                    (Some(only), false) => format!(
                        "route: none of {} has an unrouted connection; still unrouted: {}",
                        only.join(", "),
                        open.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                    (None, false) => format!(
                        "route: nothing the router can attempt; still unrouted: {}",
                        open.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                }));
            }
            if options.dry_run {
                warnings.push(format!(
                    "dry run, nothing was written: {} connection(s) would be routed, {} would stay open",
                    res.routed_connections,
                    res.failed_connections.len()
                ));
                warnings.extend(res.notes.iter().take(10).map(|n| format!("router: {n}")));
                return Ok(Applied {
                    created: vec![],
                    warnings,
                    route,
                    replication,
                });
            }
            if options.allow_partial == Some(false) && !res.failed_connections.is_empty() {
                let open: BTreeSet<String> =
                    res.failed_connections.iter().map(|f| f.0.clone()).collect();
                let open: Vec<String> = open.into_iter().collect();
                return Err(CommandError::Precondition(format!(
                    "allow_partial is false and {} of {} connection(s) stay open, of {}: nothing was written. The first: {}. AutoRoute with dry_run true, or analyze_unrouted, gives the reason for each",
                    res.failed_connections.len(),
                    res.failed_connections.len() + res.routed_connections,
                    some_of(&open),
                    res.failed_connections[0].3
                )));
            }
            if res.tracks.is_empty() && res.vias.is_empty() && created.is_empty() {
                // Every attempt failed: the empty change would otherwise surface as a bare
                // "no change" and drop the reasons (dev-board run A/B, issue E2).
                let why: Vec<String> = res
                    .failed_connections
                    .iter()
                    .take(10)
                    .map(|(net, a, b, why)| {
                        format!(
                            "{net} ({:.2},{:.2})→({:.2},{:.2}) mm: {why}",
                            geom::to_mm(a.x),
                            geom::to_mm(a.y),
                            geom::to_mm(b.x),
                            geom::to_mm(b.y)
                        )
                    })
                    .collect();
                return Err(CommandError::Precondition(format!(
                    "router could not route any of {} connection(s): {}. Move parts apart (AutoPlace / MoveFootprint), add a layer (SetLayerCount), or route these by hand (AddTrack / AddVia); a GND pad can join a two-layer pour with StitchZones",
                    res.failed_connections.len(),
                    why.join("; ")
                )));
            }
            created.extend(lay_routes(p, &res, &mut warnings));
            warnings.push(format!(
                "router: {} connection(s) routed, {} failed",
                res.routed_connections,
                res.failed_connections.len()
            ));
            if !res.replaced_tracks.is_empty() {
                warnings.push(format!(
                    "router: {} lower-priority track(s) pushed aside (push-and-shove)",
                    res.replaced_tracks.len()
                ));
            }
            if res.passes.len() > 1 || res.ripups > 0 || res.stagnated {
                warnings.push(format!(
                    "router: {} pass(es), {} rip-up(s) of routes{}",
                    res.passes.len(),
                    res.ripups,
                    if res.stagnated {
                        ", stopped on stagnation (more passes would not change the result)"
                    } else {
                        ""
                    }
                ));
            }
            for note in res.notes.iter().take(10) {
                warnings.push(format!("router: {note}"));
            }
            created.extend(add_return_vias(p, options.region.as_ref(), &mut warnings));
            warnings.push(
                "router: connectivity and clearance are not certified by the router; run run_check (eak-validation) and verify_routing"
                    .into(),
            );
            for (net, a, b, why) in res.failed_connections.iter().take(20) {
                warnings.push(format!(
                    "unrouted {net} ({:.2},{:.2})→({:.2},{:.2}) mm: {why}",
                    geom::to_mm(a.x),
                    geom::to_mm(a.y),
                    geom::to_mm(b.x),
                    geom::to_mm(b.y)
                ));
            }
            warnings.extend(connectivity_proof(p));
            if let Some(report) = &mut route {
                let whole = begun.elapsed().as_millis() as u64;
                report.timing.closing_ms = whole.saturating_sub(report.timing.search_ms);
            }
        }
        StitchZones {
            net,
            region,
            dry_run,
        } => {
            if let Some(layers) = region.as_ref().and_then(|r| r.layers.as_ref()) {
                if layers.is_empty() {
                    return Err(CommandError::Invalid(
                        "region.layers leaves no layer for a track".into(),
                    ));
                }
                check_track_layers(&p.pcb.board.stackup, layers.iter().copied())?;
            }
            if let Some(r) = region {
                r.ring().map_err(CommandError::Invalid)?;
            }
            if !p
                .pcb
                .zones
                .values()
                .any(|z| net.as_ref().is_none_or(|n| &z.net == n))
            {
                return Err(CommandError::Precondition(match net {
                    Some(n) => format!("no zone on net {n}: add {n} zones with AddZone on every copper layer first (DESK pours ground on all layers)"),
                    None => "no zones to stitch: add zones with AddZone first".into(),
                }));
            }
            let returns = add_return_vias(p, region.as_ref(), &mut warnings);
            let plan = eak_engineering::stitch::plan_in(p, net.as_deref(), region.as_ref())
                .map_err(CommandError::Invalid)?;
            if plan.vias.is_empty() && returns.is_empty() {
                let place = region.as_ref().map_or("", |_| " in the region");
                return Err(CommandError::NothingTo(if plan.notes.is_empty() {
                    format!("stitch: every pad and pour island{place} is already joined")
                } else {
                    format!("stitch: nothing placed; {}", plan.notes.join("; "))
                }));
            }
            if *dry_run {
                warnings.push(format!(
                    "dry run, nothing was written: {} via(s) and {} track(s) would be placed",
                    plan.vias.len() + returns.len(),
                    plan.tracks.len()
                ));
                let places = plan.vias.iter().map(|v| {
                    let (x, y) = (geom::to_mm(v.position.x), geom::to_mm(v.position.y));
                    format!("{} ({x:.2},{y:.2})", v.net)
                });
                let places: Vec<String> = places.collect();
                if !places.is_empty() {
                    warnings.push(format!("stitch: vias in mm: {}", some_of(&places)));
                }
            }
            for t in plan.tracks {
                let id = new_id("trk");
                p.pcb.tracks.insert(
                    id.clone(),
                    Track {
                        id: id.clone(),
                        layer: t.layer,
                        width: t.width,
                        a: t.a,
                        b: t.b,
                        net: t.net,
                        arc_deg: None,
                    },
                );
                created.push(id);
            }
            created.extend(returns);
            let n_vias = plan.vias.len();
            for v in plan.vias {
                let id = new_id("via");
                p.pcb.vias.insert(
                    id.clone(),
                    Via {
                        id: id.clone(),
                        position: v.position,
                        drill: v.drill,
                        diameter: v.diameter,
                        net: v.net,
                        from: v.from,
                        to: v.to,
                    },
                );
                created.push(id);
            }
            warnings.push(format!(
                "stitch: {n_vias} via(s): {} pad escape(s), {} pour island(s) stitched, {} for current and heat at power pads",
                plan.pads_stitched, plan.islands_stitched, plan.power_vias
            ));
            for note in plan.notes.iter().take(20) {
                warnings.push(format!("stitch: {note}"));
            }
            warnings.push(
                "stitch: connectivity is not certified here; run run_check drc (DRC-004/013/014)"
                    .into(),
            );
            if *dry_run {
                // The engine drops the copy these were laid on.
                created.clear();
            }
        }
        RouteDiffPair {
            pair,
            layer,
            via_points,
            match_to,
            hold,
        } => {
            if p.pcb.board.outline.len() < 3 {
                return Err(CommandError::Precondition(
                    "set a board outline before routing".into(),
                ));
            }
            let options = AutoRouteOptions {
                layers: layer.map(|l| vec![l]),
                ..Default::default()
            };
            route_options(p, &None, &options)?;
            let via_points = via_points.clone().unwrap_or_default();
            if !via_points.is_empty() && layer.is_none() {
                return Err(CommandError::Invalid(
                    "via_points need `layer`, the layer to change to".into(),
                ));
            }
            let target = match match_to {
                Some(net) => Some(length_to_match(p, pair, net)?),
                None => None,
            };
            let ask = router::PairAsk {
                net: pair.clone(),
                layer: *layer,
                via_points,
                target,
                max_seconds: None,
            };
            // No track may end up in the antenna area of a part (DRC-021).
            let mut board = eak_engineering::placement_intel::with_part_keepouts(p);
            hold.iter().for_each(|h| h.block(&mut board));
            let res = router::route_pair(&board, &ask).map_err(|why| {
                CommandError::Precondition(format!(
                    "the pair of {pair} was not routed, and nothing was written: {why}"
                ))
            })?;
            route = Some(res.report());
            created.extend(lay_routes(p, &res, &mut warnings));
            warnings.extend(res.notes.iter().take(10).map(|n| format!("router: {n}")));
            created.extend(add_return_vias(p, None, &mut warnings));
            warnings.push(
                "router: connectivity and clearance are not certified by the router; run run_check (eak-validation) and verify_routing"
                    .into(),
            );
        }
        TuneLength {
            net,
            group,
            target,
            tolerance,
            hold,
        } => {
            let ask = tune_request(p, net, group, *target, *tolerance)?;
            let mut board = eak_engineering::placement_intel::with_part_keepouts(p);
            hold.iter().for_each(|h| h.block(&mut board));
            let res = router::tune(&board, &ask);
            let mm = |v: Option<f64>| v.map_or("UNKNOWN".into(), |v| format!("{v:.3} mm"));
            let told: Vec<String> = res
                .tuned
                .iter()
                .map(|t| {
                    let end = match &t.problem {
                        _ if t.within => "within the tolerance".to_string(),
                        Some(why) => format!("NOT within the tolerance: {why}"),
                        None => "NOT within the tolerance".to_string(),
                    };
                    format!(
                        "{}: {} before, {} now, {:.3} mm wanted, {end}",
                        t.net,
                        mm(t.before_mm),
                        mm(t.after_mm),
                        t.target_mm
                    )
                })
                .collect();
            if res.tracks.is_empty() {
                let told = told.join("; ");
                return Err(match res.tuned.iter().all(|t| t.within) {
                    true => CommandError::NothingTo(format!("tune: {told}")),
                    false => CommandError::Precondition(format!("nothing was lengthened: {told}")),
                });
            }
            created.extend(lay_routes(p, &res, &mut warnings));
            warnings.extend(told);
        }
        ApplyFanout {
            footprint_id,
            layers,
            via,
            priority_nets,
            hold,
        } => {
            let ask = fanout_request(p, footprint_id, layers.clone(), *via, priority_nets.clone())?;
            let blocked = hold.as_ref().map(|h| {
                let mut board = p.clone();
                h.block(&mut board);
                board
            });
            let board = blocked.as_ref().unwrap_or(p);
            let plan = eak_engineering::fanout::plan(board, &ask).map_err(CommandError::Invalid)?;
            // A held ball keeps its place in the plan, so that no other via takes it.
            let held = |net: &String| hold.as_ref().is_some_and(|h| h.nets.contains(net));
            let (left, vias): (Vec<_>, Vec<_>) = plan
                .plan
                .iter()
                .filter(|b| b.via.is_some())
                .partition(|b| held(&b.net));
            let left = match left.len() {
                0 => String::new(),
                n => format!(
                    "{n} ball(s) of {} left alone: an open placement finding holds their nets",
                    plan.refdes
                ),
            };
            if vias.is_empty() {
                let mut why = format!(
                    "fan out: no ball of {} needs and has room for a via; plan_fanout gives the reason for each ball",
                    plan.refdes
                );
                if !left.is_empty() {
                    why = format!("{why}; {left}");
                }
                return Err(CommandError::NothingTo(why));
            }
            // The same typed commands a caller would send for each ball.
            for b in &vias {
                let track = b.track.iter().map(|t| AddTrack {
                    layer: t.layer,
                    a: t.a,
                    b: t.b,
                    width: Some(t.width),
                    net: t.net.clone(),
                    arc_deg: None,
                });
                let via = b.via.iter().map(|v| AddVia {
                    position: v.position,
                    net: v.net.clone(),
                    drill: Some(v.drill),
                    diameter: Some(v.diameter),
                    from: None,
                    to: None,
                });
                for step in track.chain(via).collect::<Vec<_>>() {
                    created.extend(apply_step(p, &step)?.created);
                }
            }
            warnings.push(format!(
                "fan-out of {}: {} via(s) placed, {} of {} connected ball(s) cannot escape",
                plan.refdes,
                vias.len(),
                plan.blocked.len(),
                plan.connected
            ));
            if !left.is_empty() {
                warnings.push(left);
            }
            let stuck = plan.blocked.iter().take(20);
            warnings.extend(stuck.map(|b| format!("ball {} ({}): {}", b.ball, b.net, b.detail)));
            warnings.extend(plan.suggestion.map(|s| s.text));
        }
        ClearRouting { net } => {
            let before = p.pcb.tracks.len() + p.pcb.vias.len();
            p.pcb
                .tracks
                .retain(|_, t| net.as_ref().is_some_and(|n| &t.net != n));
            p.pcb
                .vias
                .retain(|_, v| net.as_ref().is_some_and(|n| &v.net != n));
            if before == p.pcb.tracks.len() + p.pcb.vias.len() {
                return Err(CommandError::NothingTo(
                    "clear: no routing to remove".into(),
                ));
            }
        }
        SetDesignRules {
            min_track_width,
            min_clearance,
            min_drill,
            min_annular_ring,
            board_edge_clearance,
            default_track_width,
            default_clearance,
            temp_rise_c,
            max_component_height,
            clear_max_component_height,
        } => {
            if *clear_max_component_height && max_component_height.is_some() {
                return Err(CommandError::Invalid(
                    "give a max component height or clear it, not both".into(),
                ));
            }
            let c = &mut p.constraints;
            for v in [
                min_track_width,
                min_clearance,
                min_drill,
                min_annular_ring,
                board_edge_clearance,
                default_track_width,
                default_clearance,
                max_component_height,
            ]
            .into_iter()
            .flatten()
            {
                if *v <= 0 {
                    return Err(CommandError::Invalid(
                        "design rule values must be positive".into(),
                    ));
                }
            }
            if let Some(t) = temp_rise_c {
                if !(*t > 0.0 && *t <= 100.0) {
                    return Err(CommandError::Invalid(
                        "temperature rise must be in (0, 100] °C".into(),
                    ));
                }
                c.temp_rise_c = *t;
            }
            if let Some(v) = min_track_width {
                c.min_track_width = *v;
            }
            if let Some(v) = min_clearance {
                c.min_clearance = *v;
            }
            if let Some(v) = min_drill {
                c.min_drill = *v;
            }
            if let Some(v) = min_annular_ring {
                c.min_annular_ring = *v;
            }
            if let Some(v) = board_edge_clearance {
                c.board_edge_clearance = *v;
            }
            if let Some(v) = default_track_width {
                c.default_class.track_width = *v;
            }
            if let Some(v) = default_clearance {
                c.default_class.clearance = *v;
            }
            if max_component_height.is_some() {
                c.max_component_height = *max_component_height;
            }
            if *clear_max_component_height {
                c.max_component_height = None;
            }
        }
        UpsertNetClass {
            class,
            clear_target_z0,
        } => {
            if class.track_width <= 0
                || class.clearance <= 0
                || class.via_drill <= 0
                || class.via_diameter <= class.via_drill
            {
                return Err(CommandError::Invalid(
                    "net class values must be positive and via diameter > drill".into(),
                ));
            }
            let mut class = class.clone();
            if *clear_target_z0 {
                class.target_z0_ohm = None;
            } else if class.target_z0_ohm.is_none() {
                let stored = p.constraints.net_classes.iter();
                class.target_z0_ohm = stored
                    .filter(|c| c.name == class.name)
                    .find_map(|c| c.target_z0_ohm);
            }
            p.constraints.net_classes.retain(|c| c.name != class.name);
            // The default class is not in the list: it holds for every net in no other class.
            let default = &mut p.constraints.default_class;
            if class.name.trim().eq_ignore_ascii_case(&default.name) {
                let nets = std::mem::take(&mut class.nets);
                for other in p.constraints.net_classes.iter_mut() {
                    other.nets.retain(|x| !nets.contains(x));
                }
                let name = default.name.clone();
                p.constraints.net_classes.retain(|c| c.name != name);
                let target = match (*clear_target_z0, class.target_z0_ohm) {
                    (false, None) => p.constraints.default_class.target_z0_ohm,
                    (_, z) => z,
                };
                let nets = std::mem::take(&mut p.constraints.default_class.nets);
                p.constraints.default_class = NetClass {
                    name,
                    nets,
                    target_z0_ohm: target,
                    ..class
                };
                return Ok(Applied {
                    created,
                    warnings,
                    route,
                    replication,
                });
            }
            for n in &class.nets {
                for other in p.constraints.net_classes.iter_mut() {
                    other.nets.retain(|x| x != n);
                }
            }
            p.constraints.net_classes.push(class);
        }
        SetNetCurrent { net, amps } => match amps {
            Some(a) if !(*a > 0.0 && a.is_finite()) => {
                return Err(CommandError::Invalid("current must be positive".into()))
            }
            Some(a) => {
                p.constraints.net_currents_a.insert(net.clone(), *a);
            }
            None => {
                p.constraints.net_currents_a.remove(net);
            }
        },
        SetPinCurrent {
            symbol_id,
            pins,
            amps,
            flow,
        } => {
            let part = symbol(p, symbol_id)?;
            let refdes = part.refdes.clone();
            if pins.is_empty() {
                return Err(CommandError::Invalid("pin current: name a pin".into()));
            }
            if amps.is_some_and(|a| !(a.is_finite() && a >= 0.0)) {
                return Err(CommandError::Invalid(
                    "pin current: amps must be 0 or more; flow says which way it runs".into(),
                ));
            }
            let def = &p.library[&part.component_id];
            if let Some(pin) = pins.iter().find(|pin| def.pin(pin).is_none()) {
                return Err(CommandError::NotFound(format!("pin {refdes}.{pin}")));
            }
            let old = p.constraints.pin_currents.get(symbol_id).cloned();
            let mut new = old.clone().unwrap_or_default();
            for pin in pins {
                match amps {
                    Some(amps) => {
                        let current = PinCurrent {
                            amps: *amps,
                            flow: *flow,
                        };
                        new.insert(pin.clone(), current);
                    }
                    None => {
                        new.remove(pin);
                    }
                }
            }
            if new == old.unwrap_or_default() {
                return Err(CommandError::NothingTo(format!(
                    "pin current: {refdes} is already declared that way"
                )));
            }
            if new.is_empty() {
                p.constraints.pin_currents.remove(symbol_id);
            } else {
                p.constraints.pin_currents.insert(symbol_id.clone(), new);
            }
        }
        SetNetVoltage { net, volts } => match volts {
            Some(v) if !v.is_finite() => {
                return Err(CommandError::Invalid("voltage must be finite".into()))
            }
            Some(v) => {
                p.constraints.net_voltages_v.insert(net.clone(), *v);
            }
            None => {
                p.constraints.net_voltages_v.remove(net);
            }
        },
        SetRuleConfig { rule_id, config } => {
            if !known_rule_id(rule_id) {
                return Err(CommandError::Invalid(format!(
                    "no check declares rule {rule_id:?}"
                )));
            }
            match config {
                // Enabled at the default severity is no configuration at all.
                Some(RuleConfig {
                    enabled: true,
                    severity: None,
                })
                | None => {
                    p.constraints.rules.remove(rule_id);
                }
                Some(c) => {
                    p.constraints.rules.insert(rule_id.clone(), *c);
                }
            }
        }
        SetClearanceCell { a, b, clearance } => {
            let (a, b) = if a <= b { (*a, *b) } else { (*b, *a) };
            let m = &mut p.constraints.clearance_matrix;
            m.retain(|c| !(c.a == a && c.b == b));
            if let Some(v) = clearance {
                if *v <= 0 {
                    return Err(CommandError::Invalid("a clearance must be positive".into()));
                }
                m.push(ClearanceCell {
                    a,
                    b,
                    clearance: *v,
                });
                m.sort_by_key(|c| (c.a, c.b));
            }
        }
        SetNetPairClearance {
            net_a,
            net_b,
            clearance,
        } => {
            let (x, y) = if net_a <= net_b {
                (net_a, net_b)
            } else {
                (net_b, net_a)
            };
            if x.is_empty() || x == y {
                return Err(CommandError::Invalid(
                    "a net pair rule needs two different nets".into(),
                ));
            }
            let r = &mut p.constraints.net_pair_rules;
            r.retain(|n| !(&n.net_a == x && &n.net_b == y));
            if let Some(v) = clearance {
                if *v <= 0 {
                    return Err(CommandError::Invalid("a clearance must be positive".into()));
                }
                r.push(NetPairRule {
                    net_a: x.clone(),
                    net_b: y.clone(),
                    clearance: *v,
                });
                r.sort_by(|m, n| (&m.net_a, &m.net_b).cmp(&(&n.net_a, &n.net_b)));
            }
        }
        // Isolation (ADR-0110): the integrity pass after apply checks the values.
        SetIsolationDomain { domain } => {
            let c = &mut p.constraints;
            let mut d = domain.clone();
            d.name = d.name.trim().into();
            d.nets.sort();
            d.nets.dedup();
            let known = c.isolation_domains.iter().any(|x| x.name == d.name);
            c.isolation_domains.retain(|x| x.name != d.name);
            if !d.nets.is_empty() {
                c.isolation_domains.push(d);
                c.isolation_domains.sort_by(|x, y| x.name.cmp(&y.name));
            } else if known {
                let name = &d.name;
                c.isolation_barriers
                    .retain(|b| b.a != *name && b.b != *name);
            } else {
                let why = "an isolation domain needs at least one net".into();
                return Err(CommandError::Invalid(why));
            }
        }
        SetIsolationBarrier {
            a,
            b,
            insulation,
            test_v_rms,
        } => {
            let c = &mut p.constraints;
            for name in [a, b] {
                if !c.isolation_domains.iter().any(|d| d.name == *name) {
                    return Err(CommandError::NotFound(format!(
                        "isolation domain {name} (declare it with SetIsolationDomain)"
                    )));
                }
            }
            let (x, y) = if a <= b { (a, b) } else { (b, a) };
            if x == y {
                return Err(CommandError::Invalid(
                    "a barrier needs two different isolation domains".into(),
                ));
            }
            c.isolation_barriers.retain(|n| !(&n.a == x && &n.b == y));
            if let Some(insulation) = insulation {
                c.isolation_barriers.push(IsolationBarrier {
                    a: x.clone(),
                    b: y.clone(),
                    insulation: *insulation,
                    test_v_rms: *test_v_rms,
                });
                let list = &mut c.isolation_barriers;
                list.sort_by(|m, n| (&m.a, &m.b).cmp(&(&n.a, &n.b)));
            }
        }
        // Schema-v8 data (ADR-0055): the values are checked by the integrity pass after apply.
        SetDiffPair { rule } => {
            let pairs = &mut p.constraints.diff_pairs;
            pairs.retain(|d| !d.has(&rule.positive) && !d.has(&rule.negative));
            pairs.push(rule.clone());
            pairs.sort_by(|a, b| a.positive.cmp(&b.positive));
        }
        DeleteDiffPair { net } => {
            let pairs = &mut p.constraints.diff_pairs;
            let before = pairs.len();
            pairs.retain(|d| !d.has(net));
            if pairs.len() == before {
                return Err(CommandError::NothingTo(format!(
                    "{net} is not in a differential pair"
                )));
            }
        }
        SetLengthGroup { rule } => {
            let groups = &mut p.constraints.length_groups;
            groups.retain(|g| g.name != rule.name);
            groups.push(rule.clone());
            groups.sort_by(|a, b| a.name.cmp(&b.name));
        }
        DeleteLengthGroup { name } => {
            let groups = &mut p.constraints.length_groups;
            let before = groups.len();
            groups.retain(|g| &g.name != name);
            if groups.len() == before {
                return Err(CommandError::NothingTo(format!(
                    "there is no length group {name}"
                )));
            }
        }
        SetViaSpans { spans } => p.constraints.via_spans = spans.clone(),
        SetEngineeringInputs {
            ambient_temp_c,
            via_plating_um,
            net_max_drop_v,
            part_dissipation_w,
            insulation,
            enclosure,
            return_via_max_distance,
            plane_min_neck_width,
        } => {
            let c = &mut p.constraints;
            c.ambient_temp_c = *ambient_temp_c;
            c.via_plating_um = *via_plating_um;
            c.net_max_drop_v = net_max_drop_v.clone();
            c.part_dissipation_w = part_dissipation_w.clone();
            c.insulation = insulation.clone();
            c.enclosure = enclosure.clone();
            if let Some(d) = return_via_max_distance {
                c.return_via_max_distance = *d;
            }
            if let Some(w) = plane_min_neck_width {
                c.plane_min_neck_width = *w;
            }
        }
        SetManufacturing { config } => {
            if config.mask_expansion < 0 {
                return Err(CommandError::Invalid("mask expansion must be ≥ 0".into()));
            }
            p.manufacturing = config.clone();
        }
        SetRoutingOptions { options } => {
            if let Some(m) = options.problem() {
                return Err(CommandError::Invalid(m));
            }
            p.pcb.routing = options.clone();
        }
        SetPadExpansion {
            component_id,
            pad,
            mask_expansion,
            paste_expansion,
        } => {
            let def = p.library.get_mut(component_id).ok_or_else(|| {
                CommandError::NotFound(format!("component {component_id} in the project library"))
            })?;
            let target = def
                .footprint
                .pads
                .iter_mut()
                .find(|x| x.number == *pad)
                .ok_or_else(|| CommandError::NotFound(format!("pad {pad} of {component_id}")))?;
            let mut next = target.clone();
            next.mask_expansion = *mask_expansion;
            next.paste_expansion = *paste_expansion;
            let problems = next.expansion_problems();
            if !problems.is_empty() {
                return Err(CommandError::Invalid(problems.join("; ")));
            }
            *target = next;
        }
        Batch {
            commands,
            label,
            reject_if_new,
        } => {
            guard_rules(reject_if_new)?;
            let unguarded = (!reject_if_new.is_empty()).then(|| p.clone());
            if commands.is_empty() {
                return Err(CommandError::Invalid("batch has no commands".into()));
            }
            if commands.len() > MAX_BATCH {
                return Err(CommandError::Invalid(format!(
                    "batch has {} commands; the limit is {MAX_BATCH}",
                    commands.len()
                )));
            }
            if label.as_deref().is_some_and(|l| l.chars().count() > 200) {
                return Err(CommandError::Invalid(
                    "batch label is longer than 200 characters".into(),
                ));
            }
            // Steps run in order on the same working copy; the engine applies the whole
            // batch to a clone, so a failing step leaves the project untouched.
            let by_hand = commands.iter().any(edits_wiring);
            // Symbols that consecutive steps move, and the project before them: their wires
            // follow once all of them are in place.
            let mut moving: Option<(Project, BTreeSet<Id>)> = None;
            for (i, c) in commands.iter().enumerate() {
                if matches!(c, Batch { .. }) {
                    return Err(CommandError::Invalid(format!(
                        "batch step {}: batches do not nest",
                        i + 1
                    )));
                }
                if c.is_dry_run() {
                    return Err(CommandError::Invalid(format!(
                        "batch step {}: a dry run writes nothing, so it has no place in a batch; send {} with dry_run on its own",
                        i + 1,
                        c.name()
                    )));
                }
                let moved = moved_symbol(c);
                if let Some(id) = moved.filter(|_| !by_hand) {
                    let (_, ids) = moving.get_or_insert_with(|| (p.clone(), BTreeSet::new()));
                    ids.insert(id.clone());
                } else if let Some((before, ids)) = moving.take() {
                    let (new, told) = schematic_wires::follow(p, &before, &ids)?;
                    created.extend(new);
                    warnings.extend(told);
                }
                let old_pins = moved
                    .filter(|_| by_hand)
                    .and_then(|id| p.schematic.symbols.get(id))
                    .map(|s| connection_points_of(p, s));
                let step = apply_step(p, c)
                    .map_err(|e| within(&format!("batch step {} ({})", i + 1, c.name()), e))?;
                created.extend(step.created);
                route = step.route.or(route);
                replication = step.replication.or(replication);
                warnings.extend(
                    step.warnings
                        .into_iter()
                        .map(|w| format!("step {} ({}): {w}", i + 1, c.name())),
                );
                if let Some(old) = old_pins {
                    let left = wire_ends_left(p, moved.expect("has pins"), &old);
                    if left > 0 {
                        warnings.push(format!("step {} ({}): {left} wire end(s) stay at the old pin positions and are no longer connected, because wires do not follow in a batch that also edits wires; send the move on its own", i + 1, c.name()));
                    }
                }
            }
            if let Some((before, ids)) = moving {
                let (new, told) = schematic_wires::follow(p, &before, &ids)?;
                created.extend(new);
                warnings.extend(told);
            }
            if let Some(before) = unguarded {
                reject_new(&before, p, reject_if_new)?;
            }
        }
    }
    // Deleting an object (or its sheet) drops it from its group; a group left with one object
    // is dissolved, so integrity always holds and the change is part of the same undo step.
    let dissolved = p.schematic.prune_groups();
    if !dissolved.is_empty() {
        warnings.push(format!(
            "dissolved group(s) left with fewer than {MIN_GROUP_MEMBERS} objects: {}",
            dissolved.join(", ")
        ));
    }
    Ok(Applied {
        created,
        warnings,
        route,
        replication,
    })
}

/// A field that is present (even as `null`) decodes to `Some`, so `Option<Option<T>>` tells
/// "omitted" (`None`, keep) from "null" (`Some(None)`, clear).
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
