//! Typed tools generated from `eak_runtime::Command`: one tool per variant. The tool name
//! is the command's serde tag (`Command::name`), the risk class is `Command::class`, and the
//! input schema mirrors the variant's fields. Arguments are decoded with serde into the real
//! `Command` type, so the agent can only express what the command set can express
//! (Execution Instructions §7.2 "The AI must not write arbitrary design JSON").
//!
//! `describe` matches every variant without a wildcard: adding a command to the runtime
//! fails to compile here until its tool schema exists. Tests check every schema against
//! the serde shape of the real type.

use super::schema::*;
use crate::message::ToolSpec;
use eak_core::*;
use eak_engineering::circuit_blocks::{CircuitBlock, IndicatorLed};
use eak_runtime::command::{TrackPath, ViaSpot, MAX_PATH_POINTS, MAX_TRACK_PATHS, MAX_VIAS};
use eak_runtime::replicate::{ChannelParts, LayoutKind, Replicate};
use eak_runtime::{AnnotateOrder, AnnotateScope, Command, OperationClass};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Part of the design a command touches; drives which verification should run afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Project,
    Library,
    Schematic,
    Pcb,
    Constraints,
    Manufacturing,
    /// A `Batch` may touch any part of the design.
    Mixed,
}

impl Domain {
    /// Checks the user should expect to (re)run after this kind of change (Spec §6.1
    /// "what validation will run").
    pub fn checks(self) -> &'static [&'static str] {
        match self {
            Domain::Project => &[],
            Domain::Library => &["ERC", "DRC"],
            Domain::Schematic => &["ERC"],
            Domain::Pcb => &["DRC", "MECH"],
            Domain::Constraints => &["DRC"],
            Domain::Manufacturing => &["DRC"],
            Domain::Mixed => &["ERC", "DRC", "MECH"],
        }
    }
}

fn sheet() -> Value {
    nullable(string("sheet id; omit for the first sheet"))
}
fn id(desc: &str) -> Value {
    string(desc)
}
fn object_class() -> Value {
    enumeration(
        &[
            "track", "smd_pad", "th_pad", "via", "zone", "hole", "outline", "silk",
        ],
        "clearance-matrix object class",
    )
}

/// Description of a batch step; `arguments` checks the step against its own command.
pub const BATCH_STEP: &str = "a command: its tool name in `type` plus that tool's arguments";

/// One `Batch` step: `type` names any non-batch command tool and the remaining properties
/// are that tool's arguments (decoded and checked by serde, like a direct tool call).
fn batch_step() -> Value {
    let names: Vec<String> = command_samples()
        .iter()
        .filter(|c| !matches!(c, Command::Batch { .. }))
        .map(Command::name)
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    json!({
        "type": "object",
        "properties": {"type": enumeration(&names, "command tool name")},
        "required": ["type"],
        "additionalProperties": true,
        "description": BATCH_STEP,
    })
}

/// Domain, description and input schema of a command variant. The values inside `c` are
/// ignored; only the variant matters.
pub fn describe(c: &Command) -> (Domain, &'static str, Value) {
    use Command::*;
    use Domain as D;
    match c {
        SetProjectName { .. } => (
            D::Project,
            "Rename the project.",
            obj(&[("name", string("new project name"))], &["name"]),
        ),
        AddRequirement { .. } => (
            D::Project,
            "Record a design requirement (free text) on the project.",
            obj(&[("text", string("requirement text"))], &["text"]),
        ),
        SetProjectProperty { .. } => (
            D::Project,
            "Set a free project property (company, drawn by, ...) that title blocks can show; a null or blank value removes it.",
            obj(
                &[("key", string("property key")), ("value", nullable(string("value; null removes")))],
                &["key"],
            ),
        ),
        SetRequirementField { .. } => (
            D::Project,
            "Record one structured requirement field (schema v11): `path` is a catalogue key such as supply.input_voltage, a domain class such as domain.rf_wireless (a flag), or `<item id>/<field>` for a rail or interface (see get_requirements for the catalogue and paths). Quantities carry a unit, a value never stands in for a missing one, and EAK stamps the time and revision. A value that differs from the recorded one is NOT written over it: it is recorded beside it as a conflict (the response warns) until a person resolves it; supersede: true replaces the recorded value instead (a person's CONFIRMED or NOT_APPLICABLE value cannot be superseded by an agent). An agent records UNKNOWN or NEEDS_CONFIRMATION (source kind agent_proposal or calculation for its own values); only a person records CONFIRMED or NOT_APPLICABLE; DERIVED is refused for everyone (only ClassifyDomain writes it). NEEDS_CONFIRMATION needs a source, the owner who must confirm it and risk_if_wrong; a recorded UNKNOWN needs its owner.",
            obj(
                &[
                    ("path", string("requirement path")),
                    ("status", req_status()),
                    ("value", nullable(req_value())),
                    ("source", nullable(req_source())),
                    ("derived_from", array(string("requirement path"), "inputs of a DERIVED value")),
                    ("owner", nullable(string("person responsible for the value: who must confirm it, or who confirmed it"))),
                    ("risk_if_wrong", nullable(string("what goes wrong if the value is wrong (NEEDS_CONFIRMATION only, and required there)"))),
                    ("note", nullable(string("rationale, open question, or why not applicable"))),
                    ("supersede", boolean("replace a recorded value instead of recording a different value beside it as a conflict (default false)")),
                ],
                &["path", "status"],
            ),
        ),
        ClearRequirementField { .. } => (
            D::Project,
            "Remove a recorded requirement field: it is UNKNOWN again. Refused while a DERIVED value names it; an agent cannot clear a person's decision or a field in conflict.",
            obj(&[("path", string("requirement path"))], &["path"]),
        ),
        ResolveRequirementConflict { .. } => (
            D::Project,
            "Resolve the conflicting values of a requirement (get_requirements lists them under `conflicts`): keep 0 keeps the recorded value, n the n-th conflicting value; the kept value becomes CONFIRMED by owner. Only a person: an agent's call is refused.",
            obj(
                &[
                    ("path", string("requirement path")),
                    ("keep", integer("0 = the recorded value, n = the n-th conflicting value")),
                    ("owner", string("the person who resolved it")),
                    ("note", nullable(string("why this value was kept"))),
                ],
                &["path", "keep", "owner"],
            ),
        ),
        ClassifyDomain => (
            D::Project,
            "Run EAK's deterministic domain classifier on the requirement record and record its result as domain.* entries: DERIVED where strong evidence comes from firm values, NEEDS_CONFIRMATION where it is weak, and a conflict where evidence points both ways. A person's decision is never replaced. get_requirements shows the evidence for and against each class.",
            obj(&[], &[]),
        ),
        UpsertRequirementItem { .. } => (
            D::Project,
            "Add a supply rail or external interface to the requirement record (omit item_id; returns the new id), or rename / re-parent one. Only a rail has a parent: the rail it is generated from (the rail tree).",
            obj(
                &[
                    ("item_id", nullable(string("existing item id; omit to add"))),
                    ("kind", req_item_kind()),
                    ("name", string("rail or interface name, e.g. 3V3, USB-C")),
                    ("parent", nullable(string("rails only: id of the rail it is generated from"))),
                ],
                &["kind", "name"],
            ),
        ),
        DeleteRequirementItem { .. } => (
            D::Project,
            "Remove a rail or interface and its recorded fields. Refused while a rail is generated from it or a DERIVED value names one of its fields.",
            obj(&[("item_id", string("requirement item id"))], &["item_id"]),
        ),
        ImportLibraryComponent { .. } => (
            D::Library,
            "Copy a built-in library component into the project library.",
            obj(&[("component_id", id("built-in component id"))], &["component_id"]),
        ),
        UpsertComponentDefinition { .. } => (
            D::Library,
            "Add or replace a project component definition (symbol, footprint, pin map). Existing instances must keep their pins.",
            obj(&[("definition", component_def())], &["definition"]),
        ),
        SetComponentProperties { .. } => (
            D::Library,
            "Set manufacturer, MPN, Distributor number and datasheet URL of a project library component (null or blank clears a field). Provenance and ratings are unchanged.",
            obj(
                &[
                    ("component_id", id("project library component id")),
                    ("manufacturer", nullable(string("manufacturer"))),
                    ("mpn", nullable(string("manufacturer part number"))),
                    ("distributor", nullable(string("Distributor part number"))),
                    ("datasheet", nullable(string("datasheet URL"))),
                ],
                &["component_id", "manufacturer", "mpn", "distributor", "datasheet"],
            ),
        ),
        AssignComponentFootprint { .. } => (
            D::Library,
            "Assign a footprint and symbol-pin -> pad map to a project library component. Refused while PCB footprints of the component exist; the result must pass library validation.",
            obj(
                &[
                    ("component_id", id("project library component id")),
                    ("footprint", footprint_def()),
                    ("pin_map", pin_map()),
                ],
                &["component_id", "footprint", "pin_map"],
            ),
        ),
        SetPadExpansion { .. } => (
            D::Library,
            "Set one pad's solder-mask and paste (stencil) expansion in a project library footprint, per side in nm (negative shrinks the opening). Null clears it: the mask then uses the board-wide manufacturing mask expansion and the paste aperture equals the pad. Paste applies to SMD pads only; at most 1 mm either way. Allowed while the part is placed on the PCB.",
            obj(
                &[
                    ("component_id", id("project library component id")),
                    ("pad", string("pad number")),
                    ("mask_expansion", nullable(nm("solder-mask expansion per side; null = board default"))),
                    ("paste_expansion", nullable(nm("paste expansion per side; null = none (aperture = pad)"))),
                ],
                &["component_id", "pad"],
            ),
        ),
        AddSheet { .. } => (
            D::Schematic,
            "Add a schematic sheet.",
            obj(&[("name", string("sheet name"))], &["name"]),
        ),
        RenameSheet { .. } => (
            D::Schematic,
            "Rename a sheet (names are unique). Nets named only by the sheet's local labels (<sheet>/<label>) are renamed on the PCB and in the constraints too.",
            obj(
                &[("sheet_id", id("sheet id")), ("name", string("new sheet name"))],
                &["sheet_id", "name"],
            ),
        ),
        DeleteSheet { .. } => (
            D::Schematic,
            "Delete an empty sheet. Refused while anything is on it (delete its contents first, in the same Batch) and for the last sheet.",
            obj(&[("sheet_id", id("sheet id"))], &["sheet_id"]),
        ),
        ReorderSheets { .. } => (
            D::Schematic,
            "Put the sheets in a new order; lists every sheet id exactly once.",
            obj(
                &[("sheet_ids", array(id("sheet id"), "every sheet id, in the new order"))],
                &["sheet_ids"],
            ),
        ),
        TidySheet { .. } => (
            D::Schematic,
            "The same as LayoutSchematic; on a sheet with buses it only re-arranges the symbols. The netlist never changes (refused otherwise).",
            obj(&[("sheet_id", nullable(sheet()))], &[]),
        ),
        AddCircuitBlock { .. } => (
            D::Schematic,
            "Draw a USB-C sink, LDO, MCU minimum system, I2C pull-ups, LED, crystal, reset button, divider, buck converter, input protection, half bridge, current sensing, low-side switch, isolated input or RS-485 port as one step: EAK computes the values, places the parts and connects them. The result's ports name the net of each port (an MCU's reset is NRST when that name is free): label other pins with exactly those names, or bind a port to an existing net with net_bindings. Get the kind's parameters from describe_circuit_block.",
            obj(
                &[
                    ("sheet_id", sheet()),
                    ("block", circuit_block()),
                    ("net_bindings", net_bindings()),
                    ("position", nullable(point("top-left corner; omit for a free area"))),
                    (
                        "passive_size",
                        nullable(enumeration(
                            &["0402", "0603", "0805", "1206", "1210"],
                            "smallest R and C chip size, default 0603",
                        )),
                    ),
                ],
                &["block"],
            ),
        ),
        LayoutSchematic { .. } => (
            D::Schematic,
            "Place and wire a whole sheet neatly from its netlist, which never changes (refused otherwise): parts grouped by function, decoupling capacitors beside the supply pins they serve, orthogonal wires, each function in a titled frame (named after its group). Takes a larger sheet or adds sheets when the parts do not fit. Place parts roughly and connect them first, call this, then do what its warnings say. Every symbol gets a new position; to leave some as placed, name them in `keep`, or name in `only` the ones to arrange. Refused on a sheet with buses.",
            obj(
                &[
                    ("sheet_id", nullable(sheet())),
                    ("keep", array(json!({"type": "string"}), "symbols that stay as placed")),
                    ("only", array(json!({"type": "string"}), "or: the only ones to arrange")),
                ],
                &[],
            ),
        ),
        PlaceSymbol { .. } => (
            D::Schematic,
            "Place a component symbol on a sheet (imports a built-in component if needed). Refused when the position is off the sheet.",
            obj(
                &[
                    ("sheet_id", sheet()),
                    ("component_id", id("component id (project or built-in library)")),
                    ("position", point("symbol origin")),
                    ("rotation", rotation()),
                    ("refdes", nullable(string("reference designator; omit to auto-assign"))),
                    ("value", nullable(string("value; omit for the component default"))),
                    ("mirror", boolean("mirror left to right before rotating")),
                    ("no_connects", array(string("pin number"), "pins to mark as intentionally unconnected")),
                ],
                &["component_id", "position"],
            ),
        ),
        MoveSymbol { .. } => (
            D::Schematic,
            "Move a symbol. Its wires and labels follow, so no pin leaves its net; refused when that is not possible. Nothing follows in a Batch that also has AddWire, MoveWire, DeleteWire, MoveNetLabel, MoveBus or MoveBusEntry steps.",
            obj(
                &[("symbol_id", id("symbol id")), ("position", point("new origin"))],
                &["symbol_id", "position"],
            ),
        ),
        RotateSymbol { .. } => (
            D::Schematic,
            "Set a symbol's rotation. Its wires and labels follow, as for MoveSymbol.",
            obj(
                &[("symbol_id", id("symbol id")), ("rotation", rotation())],
                &["symbol_id", "rotation"],
            ),
        ),
        FlipSymbol { .. } => (
            D::Schematic,
            "Mirror a symbol about a sheet axis through its origin (horizontal swaps left and right, vertical swaps top and bottom). Attached wires are not dragged: send a Batch with MoveWire steps first and the FlipSymbol last.",
            obj(
                &[
                    ("symbol_id", id("symbol id")),
                    ("axis", enumeration(&["horizontal", "vertical"], "flip axis")),
                ],
                &["symbol_id", "axis"],
            ),
        ),
        SetSymbolValue { .. } => (
            D::Schematic,
            "Set a symbol's value (10k). A tolerance written behind it (49.9 1%) is stored as tolerance_pct and shown on the sheet and in the parts list.",
            obj(
                &[
                    ("symbol_id", id("symbol id")),
                    ("value", string("value, with its tolerance if you like: 49.9 1%")),
                    (
                        "tolerance_pct",
                        nullable(number("tolerance in percent; omit to keep it, 0 for none")),
                    ),
                ],
                &["symbol_id", "value"],
            ),
        ),
        SetPinUse { .. } => (
            D::Schematic,
            "State how this circuit uses a pin that can work more than one way, such as an MCU pin that only reads a signal (null: what the library says). ERC-004, ERC-014, ERC-015 and ERC-028 then judge the pin by that use. Refused when the library's pin type cannot work that way. list_symbols shows it as declared_use.",
            obj(
                &[
                    ("symbol_id", id("symbol id")),
                    ("pin", string("pin number")),
                    (
                        "use",
                        nullable(enumeration(
                            &["input", "output", "bidirectional", "open_drain"],
                            "what the pin does in this circuit",
                        )),
                    ),
                ],
                &["symbol_id", "pin"],
            ),
        ),
        SetConverterOutput { .. } => (
            D::Schematic,
            "Declare the output net of a converter whose circuit EAK does not recognise (ERC-031 UNKNOWN), or null to forget it. Refused for agents: a person declares it with `eak converter-output <REFDES> <NET>` in a terminal. The net is then checked like a recognised output.",
            obj(
                &[
                    ("symbol_id", id("symbol id of the converter")),
                    ("net", nullable(string("output net"))),
                ],
                &["symbol_id"],
            ),
        ),
        SetRefdes { .. } => (
            D::Schematic,
            "Set a symbol's reference designator (must be unique).",
            obj(
                &[("symbol_id", id("symbol id")), ("refdes", string("reference designator"))],
                &["symbol_id", "refdes"],
            ),
        ),
        DeleteSymbol { .. } => (
            D::Schematic,
            "Delete a symbol and the footprint realising it. DESTRUCTIVE.",
            obj(&[("symbol_id", id("symbol id"))], &["symbol_id"]),
        ),
        AddWire { .. } => (
            D::Schematic,
            "Draw a straight wire segment between two points.",
            obj(
                &[("sheet_id", sheet()), ("a", point("start")), ("b", point("end"))],
                &["a", "b"],
            ),
        ),
        DeleteWire { .. } => (
            D::Schematic,
            "Delete a wire segment.",
            obj(&[("wire_id", id("wire id"))], &["wire_id"]),
        ),
        MoveWire { .. } => (
            D::Schematic,
            "Set both end points of a wire segment (move it or stretch one end).",
            obj(
                &[("wire_id", id("wire id")), ("a", point("new start")), ("b", point("new end"))],
                &["wire_id", "a", "b"],
            ),
        ),
        ConnectPins { .. } => (
            D::Schematic,
            "Wire two pins on the same sheet. The wire finds its way around symbols and other nets, with few corners and crossings, and may end on a wire that already leads to the pin.",
            obj(
                &[
                    ("a_symbol", id("first symbol id")),
                    ("a_pin", string("first pin number")),
                    ("b_symbol", id("second symbol id")),
                    ("b_pin", string("second pin number")),
                ],
                &["a_symbol", "a_pin", "b_symbol", "b_pin"],
            ),
        ),
        AddNetLabel { .. } => (
            D::Schematic,
            "Place a net label at a point.",
            obj(
                &[
                    ("sheet_id", sheet()),
                    ("name", string("net name")),
                    ("position", point("label position")),
                    ("kind", label_kind()),
                    ("scope", net_scope()),
                    ("power_style", nullable(power_style())),
                    ("orientation", nullable(label_orientation())),
                ],
                &["name", "position"],
            ),
        ),
        LabelPin { .. } => (
            D::Schematic,
            "Connect a net label to a pin (names the pin's net): draws a short wire stub away from the body with the label on its end. The label goes on the pin itself when the pin is already wired or there is no room.",
            obj(
                &[
                    ("symbol_id", id("symbol id")),
                    ("pin", string("pin number")),
                    ("name", string("net name")),
                    ("kind", label_kind()),
                    ("scope", net_scope()),
                    ("power_style", nullable(power_style())),
                ],
                &["symbol_id", "pin", "name"],
            ),
        ),
        DeleteNetLabel { .. } => (
            D::Schematic,
            "Delete a net label.",
            obj(&[("label_id", id("label id"))], &["label_id"]),
        ),
        MoveNetLabel { .. } => (
            D::Schematic,
            "Move a net label (it names whatever wire or pin it then touches).",
            obj(
                &[("label_id", id("label id")), ("position", point("new position"))],
                &["label_id", "position"],
            ),
        ),
        RenameNetLabel { .. } => (
            D::Schematic,
            "Rename a net label in place (same id, position, kind and scope). PCB copper and constraints on a net the rename changes follow the new name; renaming to an existing net name joins the nets.",
            obj(
                &[("label_id", id("label id")), ("name", string("new net name"))],
                &["label_id", "name"],
            ),
        ),
        Group { .. } => (
            D::Schematic,
            "Group two or more symbols, wires and net labels of one sheet so they select and move together; an object is in at most one group. Grouping never changes connectivity.",
            obj(
                &[
                    ("members", array(id("symbol, wire or net label id"), "objects to group")),
                    ("name", nullable(string("group name; omit for Group N"))),
                ],
                &["members"],
            ),
        ),
        Ungroup { .. } => (
            D::Schematic,
            "Dissolve a group; its objects stay where they are.",
            obj(&[("group_id", id("group id"))], &["group_id"]),
        ),
        SetNoConnect { .. } => (
            D::Schematic,
            "Mark a pin as intentionally unconnected (refused if it is already marked).",
            obj(
                &[("symbol_id", id("symbol id")), ("pin", string("pin number"))],
                &["symbol_id", "pin"],
            ),
        ),
        DeleteNoConnect { .. } => (
            D::Schematic,
            "Remove a no-connect marker from a pin.",
            obj(&[("no_connect_id", id("no-connect id"))], &["no_connect_id"]),
        ),
        SetNetLabelScope { .. } => (
            D::Schematic,
            "Set how far a net label reaches: local (its sheet only), global or off_page (every sheet). Power ports always connect on every sheet.",
            obj(&[("label_id", id("label id")), ("scope", net_scope())], &["label_id", "scope"]),
        ),
        SetNetLabelKind { .. } => (
            D::Schematic,
            "Change a label between a net label and a power port in place (same id, name, position, scope, power style and group). Power ports connect on every sheet whatever their scope.",
            obj(&[("label_id", id("label id")), ("kind", label_kind())], &["label_id", "kind"]),
        ),
        SetPowerPortStyle { .. } => (
            D::Schematic,
            "Set (or clear with null) the drawing style of a power port label.",
            obj(
                &[("label_id", id("power port label id")), ("style", nullable(power_style()))],
                &["label_id"],
            ),
        ),
        SetFieldVisibility { .. } => (
            D::Schematic,
            "Show or hide one text field of a placed symbol (refdes and value are shown by default, the others hidden).",
            obj(
                &[("symbol_id", id("symbol id")), ("field", symbol_field()), ("visible", boolean("show the field"))],
                &["symbol_id", "field", "visible"],
            ),
        ),
        SetFieldPlacement { .. } => (
            D::Schematic,
            "Move one text field of a placed symbol (its offset from the symbol origin), or place it automatically with null.",
            obj(
                &[
                    ("symbol_id", id("symbol id")),
                    ("field", symbol_field()),
                    ("placement", nullable(field_placement())),
                ],
                &["symbol_id", "field"],
            ),
        ),
        SetServedPin { .. } => (
            D::Schematic,
            "Record which pin a decoupling capacitor serves when several parts share its supply (null forgets it). LayoutSchematic draws the capacitor at that pin. The pin must be on the capacitor's supply net; connectivity does not change. Circuit blocks and LayoutSchematic record it themselves; the project's symbol list shows it as serves.",
            obj(
                &[
                    ("capacitor_id", id("symbol id of the capacitor")),
                    (
                        "serves",
                        nullable(obj(
                            &[
                                ("symbol_id", id("symbol id of the part it decouples")),
                                ("pin", string("pin number on that part")),
                            ],
                            &["symbol_id", "pin"],
                        )),
                    ),
                ],
                &["capacitor_id"],
            ),
        ),
        SetNetLabelOrientation { .. } => (
            D::Schematic,
            "Set the direction a net label's name grows in, or null for automatic (away from the symbol or wire).",
            obj(
                &[("label_id", id("label id")), ("orientation", nullable(label_orientation()))],
                &["label_id"],
            ),
        ),
        AddBus { .. } => (
            D::Schematic,
            "Draw a named bus (D[0..7] or {SDA,SCL}) as a polyline. A bus is not a conductor: members connect through labelled wires on bus entries; a global label with the bus name on the bus exports its members to every sheet.",
            obj(
                &[
                    ("sheet_id", sheet()),
                    ("name", string("bus name")),
                    ("points", points("2 or more vertices")),
                    ("entries", array(points("bus point, then wire point"), "bus entries to add with the bus")),
                ],
                &["name", "points"],
            ),
        ),
        MoveBus { .. } => (
            D::Schematic,
            "Replace a bus polyline (move or reshape it); entries left off the new path are reported by ERC-019.",
            obj(&[("bus_id", id("bus id")), ("points", points("new vertices"))], &["bus_id", "points"]),
        ),
        DeleteBus { .. } => (
            D::Schematic,
            "Delete a bus and its bus entries.",
            obj(&[("bus_id", id("bus id"))], &["bus_id"]),
        ),
        AddBusEntry { .. } => (
            D::Schematic,
            "Add a bus entry: bus_point must lie on the bus; a member wire attaches at wire_point and must carry a member name.",
            obj(
                &[("bus_id", id("bus id")), ("bus_point", point("point on the bus")), ("wire_point", point("wire attachment point"))],
                &["bus_id", "bus_point", "wire_point"],
            ),
        ),
        MoveBusEntry { .. } => (
            D::Schematic,
            "Move a bus entry (bus_point must lie on its bus).",
            obj(
                &[("entry_id", id("bus entry id")), ("bus_point", point("point on the bus")), ("wire_point", point("wire attachment point"))],
                &["entry_id", "bus_point", "wire_point"],
            ),
        ),
        DeleteBusEntry { .. } => (
            D::Schematic,
            "Delete a bus entry.",
            obj(&[("entry_id", id("bus entry id"))], &["entry_id"]),
        ),
        AddSheetGraphic { .. } => (
            D::Schematic,
            "Draw a line, shape or text on a sheet (drawing only; never part of connectivity).",
            obj(&[("sheet_id", sheet()), ("graphic", graphic())], &["graphic"]),
        ),
        MoveSheetGraphic { .. } => (
            D::Schematic,
            "Move a sheet drawing by an offset.",
            obj(&[("graphic_id", id("sheet graphic id")), ("by", point("offset"))], &["graphic_id", "by"]),
        ),
        DeleteSheetGraphic { .. } => (
            D::Schematic,
            "Delete a sheet drawing.",
            obj(&[("graphic_id", id("sheet graphic id"))], &["graphic_id"]),
        ),
        SetSheetFormat { .. } => (
            D::Schematic,
            "Set a sheet border, reference zones and title block (fields bound to project or sheet values, project properties or text); null removes the format.",
            obj(
                &[("sheet_id", id("sheet id")), ("format", nullable(drawing_format()))],
                &["sheet_id"],
            ),
        ),
        SetSheetSize { .. } => (
            D::Schematic,
            "Set the page size of a sheet (50 to 2000 mm a side; A4 landscape is 297 x 210 mm). Nothing on the sheet moves.",
            obj(
                &[("sheet_id", id("sheet id")), ("width", nm("page width")), ("height", nm("page height"))],
                &["sheet_id", "width", "height"],
            ),
        ),
        Annotate { .. } => (
            D::Schematic,
            "Assign reference designators. scope: unannotated (default: designators ending in '?'), all, or selection (the symbols listed). Numbering follows the sheet order, then order: across (default: rows from the top, each left to right) or down (columns from the left, each top to bottom). reset returns the designators in scope to '<prefix>?' instead. Designators outside the scope never change.",
            obj(
                &[
                    ("order", enumeration(&["across", "down"], "numbering order within a sheet")),
                    (
                        "scope",
                        enumeration(&["unannotated", "all", "selection"], "which symbols to number"),
                    ),
                    ("symbols", array(id("symbol id"), "symbols of the selection scope")),
                    ("reset", boolean("reset the designators in scope to '<prefix>?'")),
                ],
                &[],
            ),
        ),
        SetBoardOutline { .. } => (
            D::Pcb,
            "Set the board outline polygon (simple polygon, ≥ 3 vertices).",
            obj(&[("points", points("outline vertices"))], &["points"]),
        ),
        SetStackup { .. } => (
            D::Pcb,
            "Set the board stackup.",
            obj(&[("stackup", stackup())], &["stackup"]),
        ),
        SetLayerCount { .. } => (
            D::Pcb,
            "Change the copper layer count (even, 2-16) on the matching stackup template: a reference plane next to every signal layer, cores and prepregs alternating, nominal FR-4 values that the fabricator must confirm. Layers are added and removed just above the bottom layer; layers that stay keep their name, copper and edits. Refused while tracks, vias, zones or regions use a layer that would disappear.",
            obj(
                &[
                    ("count", integer("number of copper layers")),
                    ("board_thickness", nullable(nm("finished thickness; omit to keep the current one"))),
                    ("force", boolean("delete the copper on the removed layers instead of refusing")),
                    ("reset", boolean("drop every stackup edit and take the template as it is")),
                ],
                &["count"],
            ),
        ),
        SyncSchematicToPcb => (
            D::Pcb,
            "Forward-annotate: create/update/remove footprints and pad nets from the schematic.",
            obj(&[], &[]),
        ),
        SyncSchematicToPcbSelected { .. } => (
            D::Pcb,
            "Apply only the chosen changes of the schematic-to-PCB update (as an ECO preview lists them), as one revision. Refused if a change is no longer part of the update; a pad net of a new footprint needs that footprint chosen too.",
            obj(
                &[("changes", array(sync_change(), "changes to apply"))],
                &["changes"],
            ),
        ),
        MoveFootprint { .. } => (
            D::Pcb,
            "Move/rotate/flip a footprint. Tracks are not dragged; locked footprints refuse.",
            obj(
                &[
                    ("footprint_id", id("footprint id")),
                    ("position", point("new origin")),
                    ("rotation", nullable(rotation())),
                    ("side", nullable(side())),
                ],
                &["footprint_id", "position"],
            ),
        ),
        MoveFootprints { .. } => (
            D::Pcb,
            "Move several footprints as one, keeping their arrangement: turned about the middle of the box around them, then shifted. All or none: a locked one refuses. Tracks are not dragged. Turns are in quarters.",
            obj(
                &[
                    ("footprint_ids", array(id("footprint id"), "the footprints to move together")),
                    ("by", point("shift in x and y (y up)")),
                    ("rotate", nullable(rotation())),
                ],
                &["footprint_ids", "by"],
            ),
        ),
        ReplicateLayout(_) => (
            D::Pcb,
            "Lay out one channel like another that is done: its parts take the same arrangement, and the copper between them is copied to the matching nets, as one edit. Parts and nets are matched by the circuit, not by designator; what does not match is named and nothing is guessed. Quarter turns only; mirror goes to the other side. Never deletes, and refuses with the list of what is in the way. dry_run writes nothing. plan_replication shows the matching first.",
            {
                let mut all = replicate_fields();
                all.push(("dry_run", boolean("answer with the result and the DRC changes, write nothing")));
                obj(&all, &["from", "to"])
            },
        ),
        SetFootprintLocked { .. } => (
            D::Pcb,
            "Lock or unlock a footprint.",
            obj(
                &[("footprint_id", id("footprint id")), ("locked", boolean("locked"))],
                &["footprint_id", "locked"],
            ),
        ),
        AddTrack { .. } => (
            D::Pcb,
            "Add a copper track segment on a net (straight, or an arc when arc_deg is given).",
            obj(
                &[
                    ("layer", copper_layer()),
                    ("a", point("start")),
                    ("b", point("end")),
                    ("width", nullable(nm("track width; omit for the net class width"))),
                    ("net", string("net name")),
                    ("arc_deg", nullable(number("make it an arc of this sweep in degrees, positive counter-clockwise; omit for straight"))),
                ],
                &["layer", "a", "b", "net"],
            ),
        ),
        AddTracks { .. } => (
            D::Pcb,
            "Lay many tracks as one edit: each entry is a path on one net and layer, a straight track from point to point. All or none; the same rules and findings as AddTrack. At most 5000 tracks in all paths together. Put it in a Batch with AddVias and reject_if_new to lay a planned route in one step.",
            obj(
                &[(
                    "tracks",
                    sized(
                        obj(
                            &[
                                ("net", string("net name")),
                                ("layer", copper_layer()),
                                ("width", nullable(nm("track width; omit for the net class width"))),
                                ("points", sized(point("vertex"), 2, MAX_PATH_POINTS, "the path, in order")),
                            ],
                            &["net", "layer", "points"],
                        ),
                        0,
                        MAX_TRACK_PATHS,
                        "paths",
                    ),
                )],
                &["tracks"],
            ),
        ),
        DeleteTrack { .. } => (
            D::Pcb,
            "Delete a track segment.",
            obj(&[("track_id", id("track id"))], &["track_id"]),
        ),
        AddVia { .. } => (
            D::Pcb,
            "Add a via on a net: a through via unless from and to are given. A blind/buried span is refused unless the board allows it (SetViaSpans); declare one only when the user has approved it, since it raises fabrication cost.",
            obj(
                &[
                    ("position", point("via centre")),
                    ("net", string("net name")),
                    ("drill", nullable(nm("drill; omit for the net class value"))),
                    ("diameter", nullable(nm("pad diameter; omit for the net class value"))),
                    ("from", nullable(copper_layer())),
                    ("to", nullable(copper_layer())),
                ],
                &["position", "net"],
            ),
        ),
        AddVias { .. } => (
            D::Pcb,
            "Place many vias as one edit. net, drill, diameter, from and to hold for every via that does not give its own. All or none; the same rules and findings as AddVia.",
            {
                let via = || {
                    vec![
                        ("net", nullable(string("net name"))),
                        ("drill", nullable(nm("drill; omit for the net class value"))),
                        ("diameter", nullable(nm("pad diameter; omit for the net class value"))),
                        ("from", nullable(copper_layer())),
                        ("to", nullable(copper_layer())),
                    ]
                };
                let mut one = via();
                one.insert(0, ("position", point("via centre")));
                let mut all = via();
                all.insert(0, ("vias", sized(obj(&one, &["position"]), 0, MAX_VIAS, "the vias")));
                obj(&all, &["vias"])
            },
        ),
        DeleteVia { .. } => (
            D::Pcb,
            "Delete a via.",
            obj(&[("via_id", id("via id"))], &["via_id"]),
        ),
        AddZone { .. } => (
            D::Pcb,
            "Add a copper pour zone on a net. Where zones of different nets overlap on a layer, the one with the smaller outline area keeps its copper and the other is cut back by the clearance (equal areas: net name, then id).",
            obj(
                &[
                    ("layer", copper_layer()),
                    ("net", string("net name")),
                    ("outline", points("zone outline")),
                    ("clearance", nullable(nm("clearance to other nets; omit for the class value"))),
                ],
                &["layer", "net", "outline"],
            ),
        ),
        DeleteZone { .. } => (
            D::Pcb,
            "Delete a copper zone.",
            obj(&[("zone_id", id("zone id"))], &["zone_id"]),
        ),
        MoveTrack { .. } => (
            D::Pcb,
            "Drag a track segment by an offset; same-net track ends on its layer that met its old ends follow it.",
            obj(
                &[("track_id", id("track id")), ("by", point("offset to move by"))],
                &["track_id", "by"],
            ),
        ),
        EditTrack { .. } => (
            D::Pcb,
            "Change a track's width, layer, end points or arc sweep (arc_deg 0 = straight); omitted fields keep their value.",
            obj(
                &[
                    ("track_id", id("track id")),
                    ("width", nullable(nm("new width"))),
                    ("layer", nullable(copper_layer())),
                    ("a", nullable(point("new start"))),
                    ("b", nullable(point("new end"))),
                    ("arc_deg", nullable(number("arc sweep in degrees, positive counter-clockwise; 0 = straight"))),
                ],
                &["track_id"],
            ),
        ),
        MoveVia { .. } => (
            D::Pcb,
            "Move a via; same-net track ends that ended on it (on the layers it spans) follow it.",
            obj(
                &[("via_id", id("via id")), ("position", point("new via centre"))],
                &["via_id", "position"],
            ),
        ),
        EditZone { .. } => (
            D::Pcb,
            "Change a copper zone's outline, net, layer or clearance; omitted fields keep their value.",
            obj(
                &[
                    ("zone_id", id("zone id")),
                    ("outline", nullable(points("new zone outline"))),
                    ("net", nullable(string("new net name"))),
                    ("layer", nullable(copper_layer())),
                    ("clearance", nullable(nm("clearance to other nets"))),
                ],
                &["zone_id"],
            ),
        ),
        DeleteFootprint { .. } => (
            D::Pcb,
            "Remove a footprint from the board (refused while locked). Its tracks stay; while its symbol exists the next schematic-to-PCB sync places it again.",
            obj(&[("footprint_id", id("footprint id"))], &["footprint_id"]),
        ),
        AddRegion { .. } => (
            D::Pcb,
            "Add a keep-out and/or constraint region: forbid tracks, vias, components or zones inside it, and/or limit the width of tracks inside it.",
            obj(
                &[
                    ("name", nullable(string("region name"))),
                    ("outline", points("region outline (simple polygon)")),
                    ("layers", array(copper_layer(), "copper layers it applies to; empty or omitted = every layer")),
                    ("forbid", array(region_object(), "objects not allowed inside (keep-out)")),
                    ("min_track_width", nullable(nm("narrowest track allowed inside"))),
                    ("max_track_width", nullable(nm("widest track allowed inside"))),
                ],
                &["outline"],
            ),
        ),
        DeleteRegion { .. } => (
            D::Pcb,
            "Delete a keep-out or constraint region.",
            obj(&[("region_id", id("region id"))], &["region_id"]),
        ),
        UpsertFloorZone { .. } => (
            D::Pcb,
            "Plan the floor: name a part of the board for the parts of some sheets, with an owner. Replaces the zone of the same name. design_stage and analyze_placement compare each zone with the area its sheets need and name parts that stand outside. It restricts neither copper nor parts (AddRegion does).",
            obj(
                &[
                    ("name", string("zone name, unique on the board")),
                    ("outline", points("zone outline (simple polygon)")),
                    ("owner", nullable(string("person or agent responsible"))),
                    ("sheets", array(string("sheet id or name"), "sheets whose parts belong here; a sheet may be in several zones")),
                ],
                &["name", "outline"],
            ),
        ),
        DeleteFloorZone { .. } => (
            D::Pcb,
            "Remove a floorplan zone. Parts and copper stay.",
            obj(&[("zone", string("zone name or id"))], &["zone"]),
        ),
        SetCourtyardFillLimit { .. } => (
            D::Constraints,
            "Set how full of courtyards the board or a floorplan zone may be before the area budget calls it full, in percent of one side; null = EAK's default of 70.",
            obj(
                &[("percent", nullable(json!({"type": "number", "description": "above 0, at most 100"})))],
                &["percent"],
            ),
        ),
        EditPcbText { .. } => (
            D::Pcb,
            "Change the wording, size, stroke width or layer of a board text; omitted fields keep their value.",
            obj(
                &[
                    ("text_id", id("PCB text id")),
                    ("text", nullable(string("one line of text"))),
                    ("size", nullable(nm("character height"))),
                    ("stroke_width", nullable(nm("stroke width; 0 = 0.16 mm"))),
                    ("layer", nullable(draw_layer())),
                ],
                &["text_id"],
            ),
        ),
        AddPcbText { .. } => (
            D::Pcb,
            "Add text on the top silk, bottom silk or documentation layer (stroke font, anchored at the baseline centre).",
            obj(
                &[
                    ("layer", draw_layer()),
                    ("position", point("baseline centre")),
                    ("text", string("one line of text")),
                    ("size", nullable(nm("character height; omit for 1 mm"))),
                    ("stroke_width", nullable(nm("stroke width; omit for 0.16 mm"))),
                    ("rotation", nullable(rotation())),
                ],
                &["layer", "position", "text"],
            ),
        ),
        MovePcbText { .. } => (
            D::Pcb,
            "Move (and optionally rotate) PCB text.",
            obj(
                &[
                    ("text_id", id("PCB text id")),
                    ("position", point("new baseline centre")),
                    ("rotation", nullable(rotation())),
                ],
                &["text_id", "position"],
            ),
        ),
        DeletePcbText { .. } => (
            D::Pcb,
            "Delete PCB text.",
            obj(&[("text_id", id("PCB text id"))], &["text_id"]),
        ),
        AddDimension { .. } => (
            D::Pcb,
            "Add an aligned linear dimension between two points (default: documentation layer, mm, 2 decimals).",
            obj(
                &[
                    ("layer", nullable(draw_layer())),
                    ("a", point("first measured point")),
                    ("b", point("second measured point")),
                    ("offset", nullable(nm("distance of the dimension line from a-b, positive to the left of a->b"))),
                    ("unit", nullable(dimension_unit())),
                    ("precision", nullable(integer("decimals shown, 0-6"))),
                    ("text_size", nullable(nm("label height; omit for 1 mm"))),
                ],
                &["a", "b"],
            ),
        ),
        DeleteDimension { .. } => (
            D::Pcb,
            "Delete a dimension.",
            obj(&[("dimension_id", id("dimension id"))], &["dimension_id"]),
        ),
        AddBoardCutout { .. } => (
            D::Pcb,
            "Add a hole milled through the board (simple polygon inside the board outline, not touching it or another cut-out).",
            obj(&[("outline", points("cut-out outline"))], &["outline"]),
        ),
        DeleteBoardCutout { .. } => (
            D::Pcb,
            "Delete a board cut-out.",
            obj(&[("cutout_id", id("cut-out id"))], &["cutout_id"]),
        ),
        SetOutlineArc { .. } => (
            D::Pcb,
            "Make board outline edge `edge` (from vertex edge to the next vertex) an arc; null or 0 makes it straight.",
            obj(
                &[
                    ("edge", integer("edge index, 0-based")),
                    ("sweep_deg", nullable(number("arc sweep in degrees, positive counter-clockwise"))),
                ],
                &["edge"],
            ),
        ),
        AutoPlace { .. } => (
            D::Pcb,
            "Place the unlocked footprints inside the board outline by layout rules: mounting holes in corners; connectors, switches and on-board-antenna modules on the board edge, mating face or antenna outward, with the antenna keep-out left empty; ICs by signal flow (regulators first); each decoupling capacitor, crystal, ESD part and pull-up at the pin it serves; then a bounded, deterministic improvement of connection length. Locked footprints never move. The result warnings list what did not fit, the rules it could not satisfy and one reason per part (typed form: analyze_placement). A starting point to review, not a finished layout.",
            obj(
                &[
                    ("grid", nullable(nm("grid for ICs and larger parts; default 0.5 mm"))),
                    ("only_unplaced", boolean("keep every footprint already on the board and place only the others; default false")),
                    ("bottom_passives", boolean("allow surface-mount passives on the bottom side; default false")),
                ],
                &[],
            ),
        ),
        AutoRoute { .. } => (
            D::Pcb,
            "Route the open connections with EAK's native multilayer router, all nets or only some. Declared differential pairs with a known gap are routed coupled where both members fit, and length matched to max_skew; other nets negotiate for space over several passes (rip-up and reroute), so call it once for all nets rather than net by net. Pads of a net with a pour or plane are joined to it with a via. The response's `route` lists every net: routed, or each open connection with a reason (no_path, blocked_by_routes with the nets in the way, pad_not_escapable, layer_not_allowed, budget_exhausted, pour_split, pour_needed with the copper area to add) and where it is blocked. What is routed is kept when the time runs out or connections stay open. Copper that is already there is not moved unless keep_existing is false. With dry_run nothing is written and no gate has to be open. Every option may be omitted.",
            obj(
                &[
                    ("nets", nullable(array(string("net name"), "nets to route; omit for all"))),
                    ("grid", nullable(nm("routing grid pitch, 25000 to 1000000; omit to let the router choose by board size"))),
                    ("max_passes", nullable(integer("most routing passes; default 30"))),
                    ("effort", nullable(integer("search effort in millions of grid steps; raise it when a failure says budget_exhausted"))),
                    ("max_seconds", nullable(integer("seconds after which the search stops and returns what is routed, with the rest listed as open; default 120, or 0.4 for each pad with a net if that is more"))),
                    ("region", nullable(route_region())),
                    ("keep_existing", nullable(boolean("default true: never move copper that is there; false lets less important tracks be pushed aside"))),
                    ("allow_partial", nullable(boolean("default true: keep what was routed; false: write nothing unless every connection is routed"))),
                    ("dry_run", boolean("only report what would be routed; writes nothing")),
                    ("layers", nullable(array(copper_layer(), "signal layers to route on; omit for all"))),
                    (
                        "directions",
                        nullable(array(
                            obj(
                                &[
                                    ("layer", copper_layer()),
                                    ("direction", enumeration(&["horizontal", "vertical", "any"], "preferred track direction, a preference and not a rule")),
                                ],
                                &["layer", "direction"],
                            ),
                            "preferred directions; other layers alternate horizontal and vertical",
                        )),
                    ),
                ],
                &[],
            ),
        ),
        StitchZones { .. } => (
            D::Pcb,
            "Stitch copper pours (DESK method): via + pad-to-via track for each SMD pad of the zone net that has no via within 1.5 mm, and a stitching via for each fill island with no via. Needs a zone of the net on another layer than the pads. Fill islands touching no copper of the net are dropped as dead copper. With dry_run it says how many vias it would place, and where, and writes nothing.",
            obj(
                &[
                    ("net", nullable(string("zone net, e.g. GND; omit for every zoned net"))),
                    ("region", nullable(stitch_region())),
                    ("dry_run", boolean("only report; writes nothing")),
                ],
                &[],
            ),
        ),
        ApplyFanout { .. } => (
            D::Pcb,
            "Lay the fan-out of a ball grid as one edit: for every ball that needs one and has room, a via beside it (or in it when vias are declared filled and capped) and the short track to it. Balls that cannot escape are listed in the warnings with what is in the way. plan_fanout shows the same plan first, without writing. Do it before AutoRoute, once the parts under the grid stand.",
            obj(&fanout_fields(), &["footprint_id"]),
        ),
        RouteDiffPair { .. } => (
            D::Pcb,
            "Route one declared differential pair (SetDiffPair) coupled at its width and gap, on the layer you name, or refuse with the reason and write nothing; it is never split into two single nets. With via_points the pair leaves its pads on their layer, changes to `layer` at the first point, back at the second, and so on. match_to names a routed net or pair whose length it should have: both members get coupled bumps. The warnings say how far skew, impedance and length are from their limits. Route such pairs before AutoRoute, which keeps them.",
            obj(
                &[
                    ("pair", string("either net of the pair")),
                    ("layer", nullable(copper_layer())),
                    ("via_points", nullable(points("where the pair changes layer, in order; the nearest point of a 0.25 mm grid is used"))),
                    ("match_to", nullable(string("routed net whose length the pair should have"))),
                ],
                &["pair"],
            ),
        ),
        TuneLength { .. } => (
            D::Pcb,
            "Make routed nets longer with bumps in their own tracks, clear of all other copper: one `net` to a `target` length, or the short nets of a length `group` to its longest one or to `target`. Lengths are measured from driver to receiver as DRC-040 does. Nets that stay outside the tolerance are listed with how far off they are and why. Nothing is shortened, and members of a differential pair are left alone (RouteDiffPair with match_to).",
            obj(
                &[
                    ("net", nullable(string("one net"))),
                    ("group", nullable(string("length group, instead of net"))),
                    ("target", nullable(nm("length to reach; omit for a group: its longest net"))),
                    ("tolerance", nullable(nm("how far off it may be; omit for a group that declares one"))),
                ],
                &[],
            ),
        ),
        ClearRouting { .. } => (
            D::Pcb,
            "Remove all tracks and vias, or those of one net. DESTRUCTIVE.",
            obj(&[("net", nullable(string("net name; omit for every net")))], &[]),
        ),
        SetDesignRules { .. } => (
            D::Constraints,
            "Change design rules; omitted fields are unchanged. The default via size is set with UpsertNetClass on the class named Default.",
            obj(
                &[
                    ("min_track_width", nullable(nm("minimum track width"))),
                    ("min_clearance", nullable(nm("minimum clearance"))),
                    ("min_drill", nullable(nm("minimum drill"))),
                    ("min_annular_ring", nullable(nm("minimum annular ring"))),
                    ("board_edge_clearance", nullable(nm("copper to board edge"))),
                    ("default_track_width", nullable(nm("default class track width"))),
                    ("default_clearance", nullable(nm("default class clearance"))),
                    ("temp_rise_c", nullable(number("allowed conductor temperature rise, °C"))),
                    ("max_component_height", nullable(nm("maximum component height"))),
                    ("clear_max_component_height", boolean("remove the height limit")),
                ],
                &[],
            ),
        ),
        UpsertNetClass { .. } => (
            D::Constraints,
            "Add or replace a net class (moves listed nets out of other classes). The class named Default holds for every net in no other class: use it to set the default track width, clearance and via size.",
            obj(
                &[
                    ("class", net_class()),
                    ("clear_target_z0", boolean("remove the stored target impedance; omitting target_z0_ohm keeps it")),
                ],
                &["class"],
            ),
        ),
        SetNetCurrent { .. } => (
            D::Constraints,
            "Declare (or clear with null) a net's continuous current; drives IPC-2221 width checks.",
            obj(
                &[("net", string("net name")), ("amps", nullable(number("current in A")))],
                &["net"],
            ),
        ),
        SetPinCurrent { .. } => (
            D::Constraints,
            "Declare (or clear with null) the continuous current of single pins: what a load draws from its net, or with flow source what a supply delivers. DRC-008 and DRC-027 then hold each track and via to the current it carries instead of the total of the net. Several pins of one part go in one call, several parts in a Batch.",
            obj(
                &[
                    ("symbol_id", id("symbol id of the part")),
                    ("pins", array(string("pin number"), "pin numbers")),
                    ("amps", nullable(number("current of each pin in A; 0 for a pin that only senses"))),
                    ("flow", enumeration(&["sink", "source"], "sink (default): the pin draws the current; source: it delivers it")),
                ],
                &["symbol_id", "pins"],
            ),
        ),
        SetNetVoltage { .. } => (
            D::Constraints,
            "Declare (or clear with null) a net's peak working voltage; drives clearance checks.",
            obj(
                &[("net", string("net name")), ("volts", nullable(number("voltage in V")))],
                &["net"],
            ),
        ),
        SetRuleConfig { .. } => (
            D::Constraints,
            "Enable or disable one verification rule (ERC-001, DRC-002, ...) or override its report severity; config null clears it back to the default. A disabled rule is reported as DISABLED, never as passing, and the gates that use it are NOT_RUN.",
            obj(
                &[
                    ("rule_id", string("rule id, e.g. ERC-001")),
                    (
                        "config",
                        nullable(obj(
                            &[
                                ("enabled", boolean("false disables the rule")),
                                (
                                    "severity",
                                    nullable(enumeration(
                                        &["error", "warning", "info"],
                                        "report severity of the rule's findings; null keeps the default",
                                    )),
                                ),
                            ],
                            &[],
                        )),
                    ),
                ],
                &["rule_id"],
            ),
        ),
        SetClearanceCell { .. } => (
            D::Constraints,
            "Set (or clear with null) the minimum clearance between two object classes in the DRC clearance matrix.",
            obj(
                &[
                    ("a", object_class()),
                    ("b", object_class()),
                    ("clearance", nullable(nm("minimum clearance"))),
                ],
                &["a", "b"],
            ),
        ),
        SetNetPairClearance { .. } => (
            D::Constraints,
            "Set (or clear with null) the minimum copper clearance between two named nets.",
            obj(
                &[
                    ("net_a", string("net name")),
                    ("net_b", string("another net name")),
                    ("clearance", nullable(nm("minimum clearance"))),
                ],
                &["net_a", "net_b"],
            ),
        ),
        SetIsolationDomain { .. } => (
            D::Constraints,
            "Declare a circuit that insulation separates from the rest (mains, an isolated output, the PoE side), or replace the one of that name; an empty net list removes it. Name one net of each part of the circuit: EAK follows ordinary parts from there and stops at relays, optocouplers, isolators, transformers and connectors. Routers, zone fills and DRC-029 then keep the barrier distance on every layer. Then call SetIsolationBarrier for each pair.",
            obj(&[("domain", isolation_domain())], &["domain"]),
        ),
        SetIsolationBarrier { .. } => (
            D::Constraints,
            "Set (or clear with null) the insulation between two isolation domains: functional (the circuit only has to work), basic, or reinforced (a person can touch the other side). The safety standard of the product decides this, not EAK.",
            obj(
                &[
                    ("a", string("isolation domain name")),
                    ("b", string("another isolation domain name")),
                    (
                        "insulation",
                        nullable(enumeration(
                            &["functional", "basic", "reinforced"],
                            "what the insulation has to do",
                        )),
                    ),
                    (
                        "test_v_rms",
                        nullable(number(
                            "test voltage it must withstand, V rms (1500 for an Ethernet port)",
                        )),
                    ),
                ],
                &["a", "b"],
            ),
        ),
        SetDiffPair { .. } => (
            D::Constraints,
            "Declare a differential pair (replaces any pair sharing either net). A target impedance is enough (USB 90 ohm, most others 100 ohm): AutoRoute works out width and gap from the stack-up and stores them, with a 10 % tolerance and a 0.25 mm skew limit when omitted. Without a target, checks of omitted figures are UNKNOWN.",
            obj(&[("rule", diff_pair_rule())], &["rule"]),
        ),
        DeleteDiffPair { .. } => (
            D::Constraints,
            "Remove the differential pair that contains a net.",
            obj(&[("net", string("either net of the pair"))], &["net"]),
        ),
        SetLengthGroup { .. } => (
            D::Constraints,
            "Declare nets whose tracks have to be equally long, such as a memory byte lane with its strobe or clock (replaces the group of the same name). Give max_skew_ps from the timing budget of the parts (clock period, setup, hold and output delays), or a tolerance the layout guide asks for: AutoRoute lengthens short nets only as far as that needs, and DRC-040 checks it. With neither nothing is lengthened and DRC-040 only says how far apart the nets are.",
            obj(&[("rule", length_group_rule())], &["rule"]),
        ),
        DeleteLengthGroup { .. } => (
            D::Constraints,
            "Remove a length group.",
            obj(&[("name", string("name of the group"))], &["name"]),
        ),
        SetViaSpans { .. } => (
            D::Constraints,
            "Replace the blind/buried via spans the board allows besides through vias (empty = through vias only). AutoRoute and AddVia use no other span, and DRC-033 reports existing vias of any other span.",
            obj(&[("spans", array(via_span(), "allowed via spans"))], &[]),
        ),
        SetEngineeringInputs { .. } => (
            D::Constraints,
            "Replace the engineering-check inputs (ambient, via plating, allowed drops, part dissipation, insulation basis, enclosure, largest return-via distance, plane neck width). Send the whole set: an omitted field is cleared and its checks become UNKNOWN, except return_via_max_distance and plane_min_neck_width, which keep their value when omitted and are cleared by null.",
            engineering_inputs(),
        ),
        SetManufacturing { .. } => (
            D::Manufacturing,
            "Set the manufacturing configuration.",
            obj(&[("config", manufacturing())], &["config"]),
        ),
        SetRoutingOptions { .. } => (
            D::Pcb,
            "Save the interactive route tool's options with the board: corners, obstacle mode, track width and via for new routes (null = net class) and loop removal. Changes no copper.",
            obj(&[("options", routing_options())], &["options"]),
        ),
        Batch { .. } => (
            D::Mixed,
            "Apply several EAK commands in order as ONE atomic edit: all succeed or nothing changes; one revision and one undo step. Each step is {\"type\": <command tool name>, ...that tool's arguments}. Batches do not nest; at most 1000 steps (send more as several batches with the same planned_at_revision; AddTracks and AddVias lay many in one); the batch needs approval for its riskiest step. With reject_if_new, the batch is refused as a whole when it would bring a new finding of one of those rules: use [\"DRC-002\",\"DRC-003\"] whenever you place tracks, vias, zones or parts.",
            obj(
                &[
                    ("commands", batch_steps()),
                    ("label", nullable(string("short history label, e.g. 'Move 3 parts'"))),
                    (
                        "reject_if_new",
                        array(
                            json!({"type": "string", "enum": eak_validation::fast::RULES}),
                            "refuse the batch if it brings a new finding of these",
                        ),
                    ),
                ],
                &["commands"],
            ),
        ),
    }
}

/// The steps of a `Batch`, with the limit the engine refuses at.
fn batch_steps() -> Value {
    let mut steps = array(batch_step(), "steps, applied in order");
    steps["maxItems"] = json!(eak_runtime::command::MAX_BATCH);
    steps
}

/// One representative value of every `Command` variant (the tool catalogue is built from
/// these; `describe` guarantees each variant has a schema).
pub fn command_samples() -> Vec<Command> {
    use Command::*;
    let p = Point::new(0, 0);
    let def = eak_core::builtin::components()
        .into_iter()
        .next()
        .expect("built-in library is not empty");
    vec![
        SetProjectName { name: "n".into() },
        AddRequirement { text: "t".into() },
        SetProjectProperty {
            key: "company".into(),
            value: Some("ACME".into()),
        },
        SetRequirementField {
            path: "supply.input_voltage".into(),
            status: ReqStatus::NeedsConfirmation,
            value: Some(ReqValue::Range {
                min: Some(4.5),
                nom: Some(5.0),
                max: Some(5.5),
                unit: ReqUnit::Volt,
            }),
            source: Some(ReqSource {
                kind: eak_core::requirements::SourceKind::Client,
                reference: "kick-off notes".into(),
            }),
            derived_from: vec![],
            owner: Some("Client PM".into()),
            risk_if_wrong: Some("the input protection and regulator are re-selected".into()),
            note: Some("USB bus power".into()),
            supersede: false,
        },
        ClearRequirementField {
            path: "supply.input_voltage".into(),
        },
        ResolveRequirementConflict {
            path: "supply.input_voltage".into(),
            keep: 1,
            owner: "A. Engineer".into(),
            note: Some("the adapter datasheet is authoritative".into()),
        },
        ClassifyDomain,
        UpsertRequirementItem {
            item_id: None,
            kind: ReqItemKind::Rail,
            name: "3V3".into(),
            parent: Some("rail_vin".into()),
        },
        DeleteRequirementItem {
            item_id: "rail_3v3".into(),
        },
        ImportLibraryComponent {
            component_id: "c".into(),
        },
        SetComponentProperties {
            component_id: "c".into(),
            manufacturer: Some("m".into()),
            mpn: None,
            distributor: Some("C1".into()),
            datasheet: None,
        },
        AssignComponentFootprint {
            component_id: "c".into(),
            footprint: def.footprint.clone(),
            pin_map: def.pin_map.clone(),
        },
        SetPadExpansion {
            component_id: "c".into(),
            pad: "1".into(),
            mask_expansion: Some(-20_000),
            paste_expansion: None,
        },
        UpsertComponentDefinition {
            definition: Box::new(def),
        },
        AddSheet { name: "s".into() },
        RenameSheet {
            sheet_id: "sht".into(),
            name: "Power".into(),
        },
        DeleteSheet {
            sheet_id: "sht".into(),
        },
        ReorderSheets {
            sheet_ids: vec!["sht".into()],
        },
        TidySheet { sheet_id: None },
        AddCircuitBlock {
            sheet_id: None,
            block: Box::new(CircuitBlock::IndicatorLed(IndicatorLed {
                supply_v: 3.3,
                forward_v: 2.0,
                current_a: 0.005,
                ..IndicatorLed::default()
            })),
            net_bindings: [("vcc".to_string(), "VDD_IO".to_string())].into(),
            position: Some(p),
            passive_size: Some("0402".into()),
        },
        LayoutSchematic {
            sheet_id: None,
            keep: vec!["s1".into()],
            only: None,
        },
        PlaceSymbol {
            sheet_id: None,
            component_id: "c".into(),
            position: p,
            rotation: Rotation::R90,
            refdes: Some("R1".into()),
            value: None,
            mirror: true,
            no_connects: vec!["2".into()],
        },
        MoveSymbol {
            symbol_id: "s".into(),
            position: p,
        },
        RotateSymbol {
            symbol_id: "s".into(),
            rotation: Rotation::R180,
        },
        FlipSymbol {
            symbol_id: "s".into(),
            axis: FlipAxis::Vertical,
        },
        SetSymbolValue {
            symbol_id: "s".into(),
            value: "10k".into(),
            tolerance_pct: Some(1.0),
        },
        SetPinUse {
            symbol_id: "s".into(),
            pin: "1".into(),
            pin_use: Some(PinUse::Input),
        },
        SetConverterOutput {
            symbol_id: "s".into(),
            net: Some("+5V".into()),
        },
        SetRefdes {
            symbol_id: "s".into(),
            refdes: "R2".into(),
        },
        DeleteSymbol {
            symbol_id: "s".into(),
        },
        AddWire {
            sheet_id: Some("sht".into()),
            a: p,
            b: Point::new(1, 0),
        },
        DeleteWire {
            wire_id: "w".into(),
        },
        MoveWire {
            wire_id: "w".into(),
            a: p,
            b: Point::new(0, 1),
        },
        ConnectPins {
            a_symbol: "a".into(),
            a_pin: "1".into(),
            b_symbol: "b".into(),
            b_pin: "2".into(),
        },
        AddNetLabel {
            sheet_id: None,
            name: "VCC".into(),
            position: p,
            kind: LabelKind::Power,
            scope: NetScope::OffPage,
            power_style: Some(PowerStyle::Rail),
            orientation: Some(LabelOrientation::Left),
        },
        LabelPin {
            symbol_id: "s".into(),
            pin: "1".into(),
            name: "GND".into(),
            kind: LabelKind::Net,
            scope: NetScope::Local,
            power_style: None,
        },
        DeleteNetLabel {
            label_id: "l".into(),
        },
        MoveNetLabel {
            label_id: "l".into(),
            position: Point::new(2, 2),
        },
        RenameNetLabel {
            label_id: "l".into(),
            name: "VBAT".into(),
        },
        Group {
            members: vec!["s".into(), "w".into()],
            name: Some("Filter".into()),
        },
        Ungroup {
            group_id: "g".into(),
        },
        SetNoConnect {
            symbol_id: "s".into(),
            pin: "3".into(),
        },
        DeleteNoConnect {
            no_connect_id: "nc".into(),
        },
        SetNetLabelScope {
            label_id: "l".into(),
            scope: NetScope::Local,
        },
        SetNetLabelKind {
            label_id: "l".into(),
            kind: LabelKind::Power,
        },
        SetPowerPortStyle {
            label_id: "l".into(),
            style: Some(PowerStyle::Ground),
        },
        SetFieldVisibility {
            symbol_id: "s".into(),
            field: SymbolField::Mpn,
            visible: true,
        },
        SetFieldPlacement {
            symbol_id: "s".into(),
            field: SymbolField::Value,
            placement: Some(FieldPlacement {
                offset: Point::new(0, -5),
                rotation: Rotation::R90,
            }),
        },
        SetServedPin {
            capacitor_id: "s".into(),
            serves: Some(ServedPin {
                symbol_id: "u".into(),
                pin: "1".into(),
            }),
        },
        SetNetLabelOrientation {
            label_id: "l".into(),
            orientation: Some(LabelOrientation::Up),
        },
        AddBus {
            sheet_id: None,
            name: "D[0..7]".into(),
            points: vec![p, Point::new(10, 0)],
            entries: vec![(p, Point::new(1, 1))],
        },
        MoveBus {
            bus_id: "b".into(),
            points: vec![p, Point::new(0, 10), Point::new(10, 10)],
        },
        DeleteBus { bus_id: "b".into() },
        AddBusEntry {
            bus_id: "b".into(),
            bus_point: p,
            wire_point: Point::new(1, 1),
        },
        MoveBusEntry {
            entry_id: "be".into(),
            bus_point: Point::new(2, 0),
            wire_point: Point::new(3, 1),
        },
        DeleteBusEntry {
            entry_id: "be".into(),
        },
        AddSheetGraphic {
            sheet_id: Some("sht".into()),
            graphic: Graphic::Arc {
                center: p,
                radius: 5,
                start_deg: 0.0,
                end_deg: 90.0,
                stroke: Stroke {
                    width: 1,
                    style: LineStyle::Dashed,
                },
            },
        },
        MoveSheetGraphic {
            graphic_id: "g".into(),
            by: Point::new(1, 2),
        },
        DeleteSheetGraphic {
            graphic_id: "g".into(),
        },
        SetSheetFormat {
            sheet_id: "sht".into(),
            format: Some(DrawingFormat {
                title_block: vec![TitleBlockField {
                    label: "Company".into(),
                    value: FieldSource::Property {
                        key: "company".into(),
                    },
                }],
                ..DrawingFormat::standard()
            }),
        },
        SetSheetSize {
            sheet_id: "sht".into(),
            width: 420_000_000,
            height: 297_000_000,
        },
        Annotate {
            order: AnnotateOrder::Down,
            scope: AnnotateScope::Selection,
            symbols: vec!["s".into()],
            reset: false,
        },
        SetBoardOutline {
            points: vec![p, Point::new(1, 0), Point::new(1, 1)],
        },
        SetStackup {
            stackup: Stackup::default(),
        },
        SetLayerCount {
            count: 4,
            board_thickness: None,
            force: false,
            reset: false,
        },
        SyncSchematicToPcb,
        SyncSchematicToPcbSelected {
            changes: vec![
                eak_runtime::command::SyncChange::AddFootprint {
                    symbol_id: "s".into(),
                },
                eak_runtime::command::SyncChange::PadNet {
                    symbol_id: "s".into(),
                    pad: "1".into(),
                },
            ],
        },
        MoveFootprint {
            footprint_id: "f".into(),
            position: p,
            rotation: Some(Rotation::R270),
            side: Some(Side::Bottom),
        },
        MoveFootprints {
            footprint_ids: vec!["f".into(), "g".into()],
            by: p,
            rotate: Some(Rotation::R90),
        },
        ReplicateLayout(Box::new(Replicate {
            from: ChannelParts {
                parts: Some(vec!["U1".into(), "R1".into()]),
                ..Default::default()
            },
            to: ChannelParts {
                sheet: Some("Channel 2".into()),
                ..Default::default()
            },
            mapping: [("U1".to_string(), "U2".to_string())].into(),
            offset: Some(p),
            anchor: None,
            rotation: Some(Rotation::R180),
            mirror: true,
            include: Some(vec![LayoutKind::Placement, LayoutKind::Tracks]),
            dry_run: true,
            hold: None,
        })),
        SetFootprintLocked {
            footprint_id: "f".into(),
            locked: true,
        },
        AddTrack {
            layer: CopperLayer::Bottom,
            a: p,
            b: Point::new(5, 5),
            width: Some(250_000),
            net: "N".into(),
            arc_deg: Some(-45.0),
        },
        AddTracks {
            tracks: vec![TrackPath {
                net: "N".into(),
                layer: CopperLayer::Inner(1),
                width: Some(200_000),
                points: vec![p, Point::new(5, 0), Point::new(5, 5)],
            }],
        },
        DeleteTrack {
            track_id: "t".into(),
        },
        AddVia {
            position: p,
            net: "N".into(),
            drill: Some(300_000),
            diameter: None,
            from: Some(CopperLayer::Top),
            to: Some(CopperLayer::Inner(1)),
        },
        AddVias {
            vias: vec![ViaSpot {
                position: p,
                net: Some("M".into()),
                drill: None,
                diameter: Some(500_000),
                from: None,
                to: Some(CopperLayer::Bottom),
            }],
            net: Some("N".into()),
            drill: Some(300_000),
            diameter: None,
            from: Some(CopperLayer::Top),
            to: None,
        },
        DeleteVia { via_id: "v".into() },
        AddZone {
            layer: CopperLayer::Top,
            net: "GND".into(),
            outline: vec![p, Point::new(1, 0), Point::new(1, 1)],
            clearance: Some(200_000),
        },
        DeleteZone {
            zone_id: "z".into(),
        },
        MoveTrack {
            track_id: "t".into(),
            by: Point::new(1_000_000, 0),
        },
        EditTrack {
            track_id: "t".into(),
            width: Some(300_000),
            layer: Some(CopperLayer::Inner(1)),
            a: Some(p),
            b: None,
            arc_deg: Some(90.0),
        },
        MoveVia {
            via_id: "v".into(),
            position: Point::new(2, 2),
        },
        EditZone {
            zone_id: "z".into(),
            outline: Some(vec![p, Point::new(2, 0), Point::new(2, 2)]),
            net: Some("GND".into()),
            layer: None,
            clearance: Some(250_000),
        },
        DeleteFootprint {
            footprint_id: "f".into(),
        },
        AddRegion {
            name: Some("antenna".into()),
            outline: vec![p, Point::new(1, 0), Point::new(1, 1)],
            layers: vec![CopperLayer::Top],
            forbid: vec![RegionObject::Tracks, RegionObject::Zones],
            min_track_width: None,
            max_track_width: Some(500_000),
        },
        DeleteRegion {
            region_id: "r".into(),
        },
        UpsertFloorZone {
            name: "Power".into(),
            outline: vec![p, Point::new(1, 0), Point::new(1, 1)],
            owner: Some("person A".into()),
            sheets: vec!["Supply".into()],
        },
        DeleteFloorZone {
            zone: "Power".into(),
        },
        SetCourtyardFillLimit {
            percent: Some(65.0),
        },
        EditPcbText {
            text_id: "x".into(),
            text: Some("REV B".into()),
            size: Some(1_500_000),
            stroke_width: Some(200_000),
            layer: Some(DrawLayer::BottomSilk),
        },
        AddPcbText {
            layer: DrawLayer::TopSilk,
            position: p,
            text: "REV A".into(),
            size: Some(1_200_000),
            stroke_width: None,
            rotation: Some(Rotation::R90),
        },
        MovePcbText {
            text_id: "x".into(),
            position: Point::new(3, 3),
            rotation: None,
        },
        DeletePcbText {
            text_id: "x".into(),
        },
        AddDimension {
            layer: Some(DrawLayer::Documentation),
            a: p,
            b: Point::new(10, 0),
            offset: Some(2_000_000),
            unit: Some(DimensionUnit::Mil),
            precision: Some(1),
            text_size: None,
        },
        DeleteDimension {
            dimension_id: "d".into(),
        },
        AddBoardCutout {
            outline: vec![p, Point::new(1, 0), Point::new(1, 1)],
        },
        DeleteBoardCutout {
            cutout_id: "c".into(),
        },
        SetOutlineArc {
            edge: 1,
            sweep_deg: Some(45.0),
        },
        AutoPlace {
            grid: Some(500_000),
            only_unplaced: true,
            bottom_passives: true,
        },
        AutoRoute {
            nets: Some(vec!["N".into()]),
            options: eak_runtime::command::AutoRouteOptions {
                grid: Some(100_000),
                max_passes: Some(10),
                effort: Some(100),
                max_seconds: Some(60),
                layers: Some(vec![CopperLayer::Top]),
                directions: Some(vec![eak_engineering::router::LayerDirection {
                    layer: CopperLayer::Top,
                    direction: eak_engineering::router::Direction::Horizontal,
                }]),
                region: Some(eak_engineering::router::RouteRegion {
                    rect: Some(eak_core::Rect {
                        min: Point::mm(0.0, 0.0),
                        max: Point::mm(10.0, 10.0),
                    }),
                    outline: None,
                    layers: Some(vec![CopperLayer::Top]),
                }),
                keep_existing: Some(false),
                allow_partial: Some(false),
                dry_run: true,
                ..Default::default()
            },
        },
        StitchZones {
            net: Some("GND".into()),
            region: Some(eak_engineering::router::RouteRegion {
                rect: Some(eak_core::Rect {
                    min: Point::mm(0.0, 0.0),
                    max: Point::mm(10.0, 10.0),
                }),
                outline: None,
                layers: Some(vec![CopperLayer::Top]),
            }),
            dry_run: true,
        },
        ApplyFanout {
            footprint_id: "f".into(),
            layers: Some(vec![CopperLayer::Top, CopperLayer::Inner(2)]),
            via: Some(eak_engineering::fanout::ViaSize {
                drill: 200_000,
                diameter: 450_000,
            }),
            priority_nets: vec!["CLK".into()],
            hold: None,
        },
        RouteDiffPair {
            pair: "D_P".into(),
            layer: Some(CopperLayer::Inner(2)),
            via_points: Some(vec![Point::mm(1.0, 1.0), Point::mm(9.0, 1.0)]),
            match_to: Some("CLK".into()),
            hold: None,
        },
        TuneLength {
            net: Some("CLK".into()),
            group: None,
            target: Some(20_000_000),
            tolerance: Some(100_000),
            hold: None,
        },
        ClearRouting { net: None },
        SetDesignRules {
            min_track_width: Some(1),
            min_clearance: None,
            min_drill: Some(1),
            min_annular_ring: None,
            board_edge_clearance: Some(1),
            default_track_width: None,
            default_clearance: Some(1),
            temp_rise_c: Some(10.0),
            max_component_height: None,
            clear_max_component_height: false,
        },
        UpsertNetClass {
            class: Constraints::default().default_class,
            clear_target_z0: false,
        },
        SetNetCurrent {
            net: "N".into(),
            amps: Some(1.5),
        },
        SetPinCurrent {
            symbol_id: "s".into(),
            pins: vec!["1".into()],
            amps: Some(0.05),
            flow: PinFlow::Sink,
        },
        SetNetVoltage {
            net: "N".into(),
            volts: None,
        },
        SetRuleConfig {
            rule_id: "ERC-001".into(),
            config: Some(RuleConfig {
                enabled: true,
                severity: Some(RuleSeverity::Warning),
            }),
        },
        SetClearanceCell {
            a: ObjectClass::Track,
            b: ObjectClass::SmdPad,
            clearance: Some(200_000),
        },
        SetNetPairClearance {
            net_a: "GND".into(),
            net_b: "VIN".into(),
            clearance: None,
        },
        SetIsolationDomain {
            domain: IsolationDomain {
                name: "MAINS".into(),
                nets: vec!["L".into(), "N".into()],
                working_v_rms: 250.0,
                ovc: 2,
                ground: Some("N".into()),
            },
        },
        SetIsolationBarrier {
            a: "LOGIC".into(),
            b: "MAINS".into(),
            insulation: Some(InsulationKind::Reinforced),
            test_v_rms: Some(3000.0),
        },
        SetDiffPair {
            rule: DiffPairRule {
                positive: "USB_DP".into(),
                negative: "USB_DN".into(),
                width: Some(200_000),
                gap: Some(150_000),
                target_zdiff_ohm: Some(90.0),
                zdiff_tolerance_pct: Some(10.0),
                max_skew: None,
            },
        },
        DeleteDiffPair {
            net: "USB_DN".into(),
        },
        SetLengthGroup {
            rule: LengthGroupRule {
                name: "BYTE0".into(),
                nets: vec!["DQ0".into(), "DQ1".into(), "DQS0_P".into()],
                tolerance: Some(500_000),
                max_skew_ps: Some(100.0),
                clock_net: Some("DQS0_P".into()),
            },
        },
        DeleteLengthGroup {
            name: "BYTE0".into(),
        },
        SetViaSpans {
            spans: vec![ViaSpanRule {
                from: CopperLayer::Top,
                to: CopperLayer::Inner(1),
                drill: 150_000,
                diameter: 350_000,
            }],
        },
        SetEngineeringInputs {
            ambient_temp_c: Some(40.0),
            via_plating_um: Some(25.0),
            net_max_drop_v: [("VIN".to_string(), 0.1)].into_iter().collect(),
            part_dissipation_w: [("U1".to_string(), 0.5)].into_iter().collect(),
            insulation: Some(Insulation {
                standard: InsulationStandard::Iec60664_1,
                pollution_degree: 2,
                material_group: "IIIa".into(),
                altitude_m: 2000.0,
                coated: false,
            }),
            enclosure: Some(Enclosure {
                max_height_bottom: Some(2_000_000),
                mounting_holes: vec![MountingHoleSpec {
                    position: Point::mm(3.0, 3.0),
                    drill: 3_200_000,
                    tolerance: 100_000,
                    keepout_radius: 3_000_000,
                }],
            }),
            return_via_max_distance: Some(Some(2_000_000)),
            plane_min_neck_width: Some(Some(500_000)),
        },
        SetManufacturing {
            config: ManufacturingConfig::default(),
        },
        SetRoutingOptions {
            options: RoutingOptions {
                bend: BendMode::Orthogonal90,
                conflict: ConflictMode::Push,
                width: Some(300_000),
                via: Some(ViaSize {
                    drill: 300_000,
                    diameter: 600_000,
                }),
                remove_loops: false,
            },
        },
        Batch {
            commands: vec![
                MoveSymbol {
                    symbol_id: "s".into(),
                    position: p,
                },
                Command::annotate(),
            ],
            label: Some("Move".into()),
            reject_if_new: vec!["DRC-003".into()],
        },
    ]
}

/// A command tool with its runtime metadata.
#[derive(Debug, Clone)]
pub struct CommandTool {
    pub spec: ToolSpec,
    pub class: OperationClass,
    pub domain: Domain,
}

fn class_note(class: OperationClass) -> &'static str {
    match class {
        OperationClass::ReadOnly => "read-only",
        OperationClass::ReversibleLocal => "reversible local edit; needs approval",
        OperationClass::EngineeringImpacting => {
            "engineering-impacting edit; needs approval and re-verification"
        }
        OperationClass::Destructive => "destructive edit; needs explicit approval",
    }
}

pub fn command_tools() -> Vec<CommandTool> {
    command_samples()
        .iter()
        .map(|c| {
            let (domain, description, input_schema) = describe(c);
            let class = c.class();
            CommandTool {
                spec: ToolSpec {
                    name: c.name(),
                    description: format!(
                        "{description} [EAK command; class: {}]",
                        class_note(class)
                    ),
                    input_schema,
                },
                class,
                domain,
            }
        })
        .collect()
}

/// The input schema of a command by its name.
pub fn command_schema(name: &str) -> Option<&'static Value> {
    static SCHEMAS: OnceLock<BTreeMap<String, Value>> = OnceLock::new();
    let build = || {
        let samples = command_samples();
        let schemas = samples.iter().map(|c| (c.name(), describe(c).2));
        schemas.collect()
    };
    SCHEMAS.get_or_init(build).get(name)
}

/// Decode tool arguments into a typed `Command` via serde (the single source of truth for
/// the command shape), after a strict check against the published schema: serde alone ignores a
/// misspelt optional field. Errors are returned as text for the model to correct.
pub fn decode(name: &str, arguments: &Value) -> Result<Command, String> {
    let mut obj = match arguments {
        Value::Object(m) => m.clone(),
        Value::Null => Default::default(),
        other => {
            return Err(format!(
                "arguments for {name} must be a JSON object, got: {other}"
            ))
        }
    };
    obj.remove("type");
    if let Some(schema) = command_schema(name) {
        let mut sent = Value::Object(obj);
        super::arguments::one_region(name, &mut sent);
        let used = super::arguments::check(schema, &sent, false).map_err(|r| r.message(name))?;
        obj = used.as_object().cloned().unwrap_or_default();
    }
    obj.insert("type".into(), json!(name));
    serde_json::from_value::<Command>(Value::Object(obj))
        .map_err(|e| format!("invalid arguments for {name}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::schema::check::{minimal, validate};
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn one_tool_per_command_variant_with_unique_names() {
        let tools = command_tools();
        let names: BTreeSet<_> = tools.iter().map(|t| t.spec.name.clone()).collect();
        assert_eq!(names.len(), tools.len(), "duplicate command sample");
        // 101 commands (incl. Batch, SetLayerCount, StitchZones, DeleteNoConnect, the 14 schema-v3
        // schematic commands of ADR-0040, the 16 PCB commands of ADR-0042 (15 schema-v4 edits plus
        // SyncSchematicToPcbSelected), the 3 sheet commands of ADR-0043, the 2 schema-v5 commands of
        // ADR-0044, the 3 group and rename commands of ADR-0045, the 3 schema-v7 rule commands
        // of ADR-0046, SetNetLabelKind of ADR-0049, the 4 schema-v8 commands of ADR-0055 and the 4
        // schema-v9 requirement commands of ADR-0057, and ResolveRequirementConflict and
        // ClassifyDomain of ADR-0060, LayoutSchematic of ADR-0076, AddCircuitBlock of
        // ADR-0077, and SetFieldPlacement, SetNetLabelOrientation and SetSheetSize of
        // ADR-0084, SetIsolationDomain and SetIsolationBarrier of ADR-0110, SetLengthGroup
        // and DeleteLengthGroup of ADR-0099, SetServedPin of ADR-0113, SetPinCurrent of ADR-0127, and SetPinUse and SetConverterOutput of ADR-0130); keep in step with REQUIREMENTS_TRACEABILITY INT-04.
        // ApplyFanout, RouteDiffPair and TuneLength of ADR-0126.
        // UpsertFloorZone, DeleteFloorZone, SetCourtyardFillLimit, MoveFootprints and EditPcbText of ADR-0132.
        // AddTracks and AddVias of ADR-0133.
        // ReplicateLayout of ADR-0135.
        assert_eq!(tools.len(), 124);
        for t in &tools {
            assert!(t
                .spec
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'));
            assert_eq!(t.spec.input_schema["type"], "object");
        }
    }

    #[test]
    fn every_schema_accepts_the_serde_form_of_its_command() {
        for c in command_samples() {
            let (_, _, schema) = describe(&c);
            let mut v = serde_json::to_value(&c).unwrap();
            v.as_object_mut().unwrap().remove("type");
            validate(&schema, &v, &c.name()).unwrap();
            // And the args decode back into the identical command.
            assert_eq!(decode(&c.name(), &v).unwrap(), c);
        }
    }

    #[test]
    fn the_block_schemas_accept_every_circuit_block() {
        for block in CircuitBlock::examples() {
            let v = serde_json::to_value(&block).unwrap();
            validate(&circuit_block(), &v, block.kind()).unwrap();
            let schema = circuit_block_kind(block.info());
            validate(&schema, &v, block.kind()).unwrap();
            // The required parameters alone decode.
            let min = minimal(&schema);
            let block: Result<CircuitBlock, _> = serde_json::from_value(min.clone());
            assert!(block.is_ok(), "{min}: {block:?}");
        }
        let typo = json!({"block": {
            "kind": "indicator_led", "supply_v": 5, "forward_v": 2, "current_ma": 5
        }});
        assert!(decode("AddCircuitBlock", &typo).is_err());
    }

    #[test]
    fn required_fields_are_sufficient_for_serde() {
        for c in command_samples() {
            let (_, _, schema) = describe(&c);
            let min = minimal(&schema);
            let decoded = decode(&c.name(), &min)
                .unwrap_or_else(|e| panic!("{}: minimal args {min} rejected: {e}", c.name()));
            assert_eq!(decoded.name(), c.name());
        }
    }

    #[test]
    fn decode_rejects_bad_arguments_with_a_message() {
        let e = decode("MoveSymbol", &json!({"symbol_id": "s"})).unwrap_err();
        assert!(e.contains("position"), "{e}");
        assert!(decode("MoveSymbol", &json!("text")).is_err());
        assert!(decode("NoSuchCommand", &json!({})).is_err());
        // A model cannot smuggle in a different variant through "type".
        let c = decode("Annotate", &json!({"type": "ClearRouting"})).unwrap();
        assert_eq!(c, Command::annotate());
    }

    #[test]
    fn batch_tool_decodes_typed_steps_and_lists_every_other_command() {
        let c = decode(
            "Batch",
            &json!({"commands": [
                {"type": "MoveSymbol", "symbol_id": "s", "position": {"x": 1, "y": 2}},
                {"type": "Annotate"}
            ]}),
        )
        .unwrap();
        assert_eq!(
            c,
            Command::Batch {
                commands: vec![
                    Command::MoveSymbol {
                        symbol_id: "s".into(),
                        position: Point::new(1, 2)
                    },
                    Command::annotate()
                ],
                label: None,
                reject_if_new: vec![],
            }
        );
        // A malformed step is reported, not dropped.
        let e = decode("Batch", &json!({"commands": [{"type": "MoveSymbol"}]})).unwrap_err();
        assert!(e.contains("Batch"), "{e}");
        // The published limit is the engine's, in the schema and in the text.
        let schema = command_schema("Batch").unwrap();
        let limit = eak_runtime::command::MAX_BATCH;
        assert_eq!(schema["properties"]["commands"]["maxItems"], json!(limit));
        let tools = command_tools();
        let batch = tools.iter().find(|t| t.spec.name == "Batch").unwrap();
        assert!(batch
            .spec
            .description
            .contains(&format!("at most {limit} steps")));
        // The step enum names every command tool except Batch itself.
        let step = batch_step();
        let names = step["properties"]["type"]["enum"].as_array().unwrap();
        assert_eq!(names.len(), command_tools().len() - 1);
        assert!(!names.contains(&json!("Batch")));
        assert_eq!(
            command_tools()
                .iter()
                .find(|t| t.spec.name == "Batch")
                .unwrap()
                .domain,
            Domain::Mixed
        );
    }
}
