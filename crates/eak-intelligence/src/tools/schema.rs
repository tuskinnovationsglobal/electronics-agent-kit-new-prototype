//! Small JSON Schema builders for tool input schemas, mirroring the serde shape of the
//! EAK-IR types used by commands.

use eak_engineering::circuit_blocks::{BlockInfo, ParamInfo, ParamType, CATALOGUE};
use serde_json::{json, Map, Value};

pub fn obj(props: &[(&str, Value)], required: &[&str]) -> Value {
    let mut p = Map::new();
    for (k, v) in props {
        p.insert((*k).to_string(), v.clone());
    }
    json!({
        "type": "object",
        "properties": p,
        "required": required,
        "additionalProperties": false,
    })
}

pub fn string(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}
pub fn boolean(desc: &str) -> Value {
    json!({"type": "boolean", "description": desc})
}
pub fn number(desc: &str) -> Value {
    json!({"type": "number", "description": desc})
}
/// A number, or text in engineering notation.
pub fn num_or_value(desc: &str) -> Value {
    json!({"type": ["number", "string"], "description": format!("{desc}; a number or engineering notation such as 4k7, 100n")})
}
pub fn integer(desc: &str) -> Value {
    json!({"type": "integer", "description": desc})
}
/// Marks a length in a description; `arguments` reads it.
pub const NANOMETRES: &str = "integer nanometres";
/// Descriptions by which `arguments` knows the shapes a plain schema does not express.
pub const COPPER_LAYER: &str = "copper layer: \"top\", \"bottom\", or {\"inner\": n} for the n-th inner layer from the top (1-based)";
pub const CIRCUIT_BLOCK: &str =
    "kind plus its parameters in SI base units, from describe_circuit_block";

/// A length in integer nanometres (EAK-IR's canonical unit).
pub fn nm(desc: &str) -> Value {
    json!({"type": "integer", "description": format!("{desc} ({NANOMETRES}; 1 mm = 1000000)")})
}
pub fn enumeration(values: &[&str], desc: &str) -> Value {
    json!({"type": "string", "enum": values, "description": desc})
}
pub fn array(items: Value, desc: &str) -> Value {
    json!({"type": "array", "items": items, "description": desc})
}
/// A list with its length limits; `arguments` refuses a longer or shorter one.
pub fn sized(items: Value, least: usize, most: usize, desc: &str) -> Value {
    let mut v = array(items, desc);
    if least > 0 {
        v["minItems"] = json!(least);
    }
    v["maxItems"] = json!(most);
    v
}
/// `Option<T>`: the field may be omitted or null.
pub fn nullable(v: Value) -> Value {
    json!({"anyOf": [v, {"type": "null"}]})
}

/// A position or an offset. Every one of them has Y pointing up: sheet, symbol, board and footprint.
pub fn point(desc: &str) -> Value {
    let mut p = obj(&[("x", nm("X")), ("y", nm("Y, up"))], &["x", "y"]);
    p["description"] = Value::String(desc.into());
    p
}
pub fn points(desc: &str) -> Value {
    array(point("vertex"), desc)
}
/// `RouteRegion`: where a routing run may work.
pub fn route_region() -> Value {
    let corners = obj(
        &[("min", point("corner")), ("max", point("corner"))],
        &["min", "max"],
    );
    let mut v = obj(
        &[
            ("rect", nullable(corners)),
            ("outline", nullable(points("polygon, instead of rect"))),
            (
                "layers",
                nullable(array(copper_layer(), "layers for new tracks")),
            ),
        ],
        &[],
    );
    v["description"] = json!(
        "route only between pads whose centres are inside this rectangle or polygon and keep new copper in it; of a net that crosses the boundary, the part inside. A rectangle may also be [x0, y0, x1, y1]"
    );
    v
}

/// The same shape for `StitchZones`.
pub fn stitch_region() -> Value {
    let mut v = route_region();
    v["description"] = json!(
        "stitch only the pads whose centres are inside this rectangle or polygon and the pour islands that reach into it, and keep new copper in it"
    );
    v
}

/// Arguments of `ApplyFanout` and `plan_fanout`.
pub fn fanout_fields() -> Vec<(&'static str, Value)> {
    let via = obj(
        &[("drill", nm("drill")), ("diameter", nm("diameter"))],
        &["drill", "diameter"],
    );
    vec![
        ("footprint_id", string("the ball grid's footprint")),
        (
            "layers",
            nullable(array(
                copper_layer(),
                "signal layers the balls may leave on; omit for all",
            )),
        ),
        ("via", nullable(via)),
        (
            "priority_nets",
            array(string("net name"), "nets that choose first"),
        ),
    ]
}
/// Arguments of `ReplicateLayout` and, without `dry_run`, of `plan_replication`.
pub fn replicate_fields() -> Vec<(&'static str, Value)> {
    let parts = |desc: &str| {
        let part = string("designator or footprint id");
        let mut v = obj(
            &[
                ("parts", array(part, "the parts")),
                ("sheet", string("every part of this sheet, by name or id")),
                (
                    "zone",
                    string("every part of this floorplan zone, by name or id"),
                ),
            ],
            &[],
        );
        v["description"] = json!(format!("{desc}: exactly one of parts, sheet, zone"));
        v
    };
    let anchor = obj(
        &[
            ("part", string("a target part, designator or footprint id")),
            (
                "position",
                nullable(point("its new origin; omit to leave it where it is")),
            ),
        ],
        &["part"],
    );
    let kinds = ["placement", "tracks", "vias", "zones", "silk"];
    let kind = enumeration(&kinds, "what to copy");
    vec![
        ("from", parts("the channel that is laid out")),
        ("to", parts("the channel to lay out like it")),
        (
            "mapping",
            text_map(
                "target part",
                "source part -> target part; omit to find it from the circuit",
            ),
        ),
        (
            "offset",
            nullable(point("shift of the channel, or give anchor")),
        ),
        ("anchor", nullable(anchor)),
        ("rotation", nullable(rotation())),
        (
            "mirror",
            boolean("turn the channel over to the other side of the board"),
        ),
        (
            "include",
            nullable(array(kind, "default: placement, tracks, vias")),
        ),
    ]
}
pub fn rotation() -> Value {
    enumeration(&["R0", "R90", "R180", "R270"], "quarter-turn rotation")
}
pub fn label_kind() -> Value {
    enumeration(
        &["net", "power"],
        "net = ordinary label; power = power port that drives the net",
    )
}
pub fn net_scope() -> Value {
    enumeration(
        &["local", "global", "off_page"],
        "local = joins same-name labels on its sheet only; global (default) and off_page = join on every sheet",
    )
}
pub fn power_style() -> Value {
    enumeration(&["ground", "rail", "chassis"], "power-port drawing style")
}
pub fn label_orientation() -> Value {
    enumeration(
        &["right", "left", "up", "down"],
        "direction the label's name grows in, away from its connection point",
    )
}
pub fn field_placement() -> Value {
    obj(
        &[
            (
                "offset",
                point("middle of the text's baseline from the symbol origin"),
            ),
            (
                "rotation",
                enumeration(&["R0", "R90"], "R0 left to right, R90 bottom to top"),
            ),
        ],
        &["offset"],
    )
}
pub fn symbol_field() -> Value {
    enumeration(
        &[
            "refdes",
            "value",
            "name",
            "footprint",
            "manufacturer",
            "mpn",
        ],
        "symbol text field",
    )
}

fn stroke() -> Value {
    obj(
        &[
            ("width", nm("line width; 0 = default")),
            (
                "style",
                enumeration(&["solid", "dashed", "dotted", "dash_dot"], "line style"),
            ),
        ],
        &[],
    )
}

/// Schema of a `Graphic` (drawing primitive, tagged by `kind`).
pub fn graphic() -> Value {
    let kind = |k: &str| enumeration(&[k], "primitive kind");
    let fill = || boolean("filled");
    json!({
        "description": "drawing primitive: line, polyline, arc, circle, rectangle, polygon or text (Y up, nanometres)",
        "anyOf": [
            obj(&[("kind", kind("line")), ("a", point("start")), ("b", point("end")), ("stroke", stroke())], &["kind", "a", "b"]),
            obj(&[("kind", kind("polyline")), ("points", points("2 or more vertices")), ("stroke", stroke())], &["kind", "points"]),
            obj(
                &[
                    ("kind", kind("arc")),
                    ("center", point("centre")),
                    ("radius", nm("radius")),
                    ("start_deg", number("start angle, degrees counter-clockwise from +X")),
                    ("end_deg", number("end angle, degrees")),
                    ("stroke", stroke()),
                ],
                &["kind", "center", "radius", "start_deg", "end_deg"],
            ),
            obj(&[("kind", kind("circle")), ("center", point("centre")), ("radius", nm("radius")), ("fill", fill()), ("stroke", stroke())], &["kind", "center", "radius"]),
            obj(&[("kind", kind("rectangle")), ("min", point("lower-left corner")), ("max", point("upper-right corner")), ("fill", fill()), ("stroke", stroke())], &["kind", "min", "max"]),
            obj(&[("kind", kind("polygon")), ("points", points("3 or more vertices")), ("fill", fill()), ("stroke", stroke())], &["kind", "points"]),
            obj(
                &[
                    ("kind", kind("text")),
                    ("position", point("anchor")),
                    ("text", string("text")),
                    ("size", nm("character height")),
                    ("rotation", rotation()),
                ],
                &["kind", "position", "text", "size"],
            ),
        ],
    })
}

/// Schema of a `DrawingFormat` (sheet border, zones, title block).
pub fn drawing_format() -> Value {
    let source = json!({
        "description": "where the field text comes from",
        "anyOf": [
            obj(
                &[(
                    "source",
                    enumeration(
                        &["project_name", "project_revision", "sheet_name", "sheet_number", "sheet_count"],
                        "project or sheet value",
                    ),
                )],
                &["source"],
            ),
            obj(&[("source", enumeration(&["property"], "project property")), ("key", string("property key"))], &["source", "key"]),
            obj(&[("source", enumeration(&["text"], "fixed text")), ("text", string("text"))], &["source", "text"]),
        ],
    });
    let field = obj(
        &[("label", string("field label")), ("value", source)],
        &["label", "value"],
    );
    obj(
        &[
            ("border", boolean("draw a border")),
            (
                "zone_columns",
                integer("numbered reference zones across (0 = none, max 26)"),
            ),
            (
                "zone_rows",
                integer("lettered reference zones down (0 = none, max 26)"),
            ),
            ("title_block", array(field, "title-block fields")),
        ],
        &["border", "zone_columns", "zone_rows", "title_block"],
    )
}

pub fn copper_layer() -> Value {
    json!({
        "description": COPPER_LAYER,
        "anyOf": [
            {"type": "string", "enum": ["top", "bottom"]},
            obj(&[("inner", integer("inner layer number, 1 = just below the top layer"))], &["inner"]),
        ],
    })
}
pub fn side() -> Value {
    enumeration(&["top", "bottom"], "board side")
}
pub fn draw_layer() -> Value {
    enumeration(
        &["top_silk", "bottom_silk", "documentation"],
        "drawing layer: top or bottom silkscreen (fabricated), or documentation (not fabricated)",
    )
}
pub fn region_object() -> Value {
    enumeration(
        &["tracks", "vias", "components", "zones"],
        "object kind a keep-out forbids",
    )
}
/// Schema of one `SyncChange` (a change of the schematic-to-PCB update, named by its symbol).
pub fn sync_change() -> Value {
    let kind = |k: &str| enumeration(&[k], "change kind");
    let sym = || string("schematic symbol id the change is about");
    json!({
        "description": "one change of the schematic-to-PCB update, as an ECO preview lists it",
        "anyOf": [
            obj(&[("kind", kind("add_footprint")), ("symbol_id", sym())], &["kind", "symbol_id"]),
            obj(&[("kind", kind("remove_footprint")), ("symbol_id", sym())], &["kind", "symbol_id"]),
            obj(&[("kind", kind("refdes")), ("symbol_id", sym())], &["kind", "symbol_id"]),
            obj(&[("kind", kind("part")), ("symbol_id", sym())], &["kind", "symbol_id"]),
            obj(&[("kind", kind("pad_net")), ("symbol_id", sym()), ("pad", string("pad number"))], &["kind", "symbol_id", "pad"]),
        ],
    })
}
pub fn dimension_unit() -> Value {
    enumeration(&["mm", "mil", "inch"], "dimension label unit")
}

pub fn stackup() -> Value {
    let layer = obj(
        &[
            ("layer", copper_layer()),
            (
                "kind",
                enumeration(
                    &["signal", "plane"],
                    "signal routing layer or power/ground plane",
                ),
            ),
            ("copper_oz", number("copper weight, oz/ft²")),
            (
                "dielectric_after_um",
                integer("dielectric thickness below this layer, µm (0 for the bottom layer)"),
            ),
            ("er", number("relative permittivity of that dielectric")),
            (
                "dielectric_type",
                enumeration(
                    &["core", "prepreg"],
                    "how that dielectric is made; omit when not known",
                ),
            ),
        ],
        &["layer", "copper_oz", "dielectric_after_um", "er"],
    );
    obj(
        &[
            (
                "layers",
                array(
                    layer,
                    "copper layers top to bottom: top, inner 1..n, bottom; an even count from 2 to 16",
                ),
            ),
            ("board_thickness", nm("finished board thickness")),
            ("dielectric", string("dielectric material, e.g. FR-4")),
        ],
        &["layers", "board_thickness", "dielectric"],
    )
}

pub fn net_class() -> Value {
    obj(
        &[
            ("name", string("class name")),
            ("track_width", nm("track width")),
            ("clearance", nm("clearance")),
            ("via_drill", nm("via drill")),
            ("via_diameter", nm("via pad diameter (> drill)")),
            ("nets", array(string("net name"), "member nets")),
            (
                "target_z0_ohm",
                nullable(number(
                    "single-ended target impedance in ohm (omit = keep the stored one, if any)",
                )),
            ),
        ],
        &[
            "name",
            "track_width",
            "clearance",
            "via_drill",
            "via_diameter",
        ],
    )
}

/// Requirement status (schema v9, ADR-0057).
pub fn req_status() -> Value {
    let names: Vec<&str> = eak_core::ReqStatus::ALL
        .iter()
        .map(|s| s.as_str())
        .collect();
    enumeration(
        &names,
        "UNKNOWN (no value; a recorded one names the owner who must answer it), NEEDS_CONFIRMATION (working value with a source, the owner who must confirm it and risk_if_wrong), CONFIRMED (a person confirmed it: owner and source required; never an agent), DERIVED (written only by a deterministic evaluator with a calculation source; none exists yet, so commands refuse it), NOT_APPLICABLE (no value, reason in the note; never an agent)",
    )
}

/// A requirement value (`ReqValue`, tagged by `kind`).
pub fn req_value() -> Value {
    let kind = |k: &str| enumeration(&[k], "value kind");
    let units: Vec<&str> = eak_core::ReqUnit::ALL.iter().map(|u| u.symbol()).collect();
    let unit = || {
        enumeration(
            &units,
            "unit symbol; it must measure what the field asks for",
        )
    };
    json!({
        "description": "requirement value: a number, a range (at least one of min, nom, max, in order), text or a flag; quantities always carry a unit",
        "anyOf": [
            obj(
                &[
                    ("kind", kind("number")),
                    ("value", number("the figure")),
                    ("unit", unit()),
                    ("tolerance_pct", nullable(number("symmetric tolerance, percent"))),
                ],
                &["kind", "value", "unit"],
            ),
            obj(
                &[
                    ("kind", kind("range")),
                    ("min", nullable(number("lower limit"))),
                    ("nom", nullable(number("nominal"))),
                    ("max", nullable(number("upper limit"))),
                    ("unit", unit()),
                ],
                &["kind", "unit"],
            ),
            obj(&[("kind", kind("text")), ("text", string("the text"))], &["kind", "text"]),
            obj(&[("kind", kind("flag")), ("value", boolean("yes or no"))], &["kind", "value"]),
        ],
    })
}

/// Where a requirement value comes from (`ReqSource`).
pub fn req_source() -> Value {
    obj(
        &[
            (
                "kind",
                enumeration(
                    &[
                        "client",
                        "engineer",
                        "document",
                        "standard",
                        "datasheet",
                        "measurement",
                        "assumption",
                        "calculation",
                        "agent_proposal",
                    ],
                    "source kind",
                ),
            ),
            (
                "reference",
                string(
                    "exactly where: person, document and section, standard clause, datasheet table",
                ),
            ),
        ],
        &["kind", "reference"],
    )
}

pub fn req_item_kind() -> Value {
    enumeration(&["rail", "interface"], "requirement item kind")
}

/// `BTreeMap<String, f64>`.
fn number_map(desc: &str) -> Value {
    json!({"type": "object", "additionalProperties": number(desc), "description": desc})
}

pub fn diff_pair_rule() -> Value {
    obj(
        &[
            ("positive", string("positive net")),
            ("negative", string("negative net")),
            ("width", nullable(nm("member track width"))),
            ("gap", nullable(nm("edge-to-edge gap where coupled"))),
            (
                "target_zdiff_ohm",
                nullable(number("target differential impedance in ohm")),
            ),
            (
                "zdiff_tolerance_pct",
                nullable(number("allowed impedance deviation in percent")),
            ),
            (
                "max_skew",
                nullable(nm("largest allowed length difference")),
            ),
        ],
        &["positive", "negative"],
    )
}

pub fn length_group_rule() -> Value {
    obj(
        &[
            ("name", string("name of the group")),
            ("nets", array(string("net name"), "at least two nets")),
            (
                "tolerance",
                nullable(nm("largest allowed difference between the longest and the shortest net")),
            ),
            (
                "max_skew_ps",
                nullable(number("largest allowed difference in delay in picoseconds, to clock_net where given, from the timing budget")),
            ),
            (
                "clock_net",
                nullable(string("clock or strobe the nets are sampled with")),
            ),
        ],
        &["name", "nets"],
    )
}

pub fn isolation_domain() -> Value {
    obj(
        &[
            ("name", string("short name, such as MAINS or LOGIC")),
            (
                "nets",
                array(
                    string("net name"),
                    "nets of this circuit; [] removes the domain",
                ),
            ),
            (
                "working_v_rms",
                number("highest working voltage between this circuit and the others, V rms or DC"),
            ),
            (
                "ovc",
                json!({"type": "integer", "minimum": 1, "maximum": 4, "description": "overvoltage category of its supply: 1 protected electronics, 2 mains appliance, 3 fixed installation, 4 origin of the installation"}),
            ),
            (
                "ground",
                nullable(string(
                    "the net its voltages are measured from, one of nets",
                )),
            ),
        ],
        &["name", "nets", "working_v_rms", "ovc"],
    )
}

pub fn via_span() -> Value {
    obj(
        &[
            ("from", copper_layer()),
            ("to", copper_layer()),
            ("drill", nm("drill")),
            ("diameter", nm("pad diameter (> drill)")),
        ],
        &["from", "to", "drill", "diameter"],
    )
}

pub fn engineering_inputs() -> Value {
    let insulation = obj(
        &[
            (
                "standard",
                enumeration(&["ipc2221b", "iec60664_1"], "creepage / clearance standard"),
            ),
            ("pollution_degree", integer("pollution degree 1-4")),
            (
                "material_group",
                enumeration(&["I", "II", "IIIa", "IIIb"], "material group (CTI)"),
            ),
            ("altitude_m", number("altitude in m")),
            ("coated", boolean("conformal coating over the conductors")),
        ],
        &[
            "standard",
            "pollution_degree",
            "material_group",
            "altitude_m",
            "coated",
        ],
    );
    let hole = obj(
        &[
            ("position", point("hole centre")),
            ("drill", nm("drill")),
            ("tolerance", nm("allowed position error")),
            ("keepout_radius", nm("keep-out radius around the centre")),
        ],
        &["position", "drill", "tolerance", "keepout_radius"],
    );
    let enclosure = obj(
        &[
            (
                "max_height_bottom",
                nullable(nm("tallest part allowed on the bottom side")),
            ),
            ("mounting_holes", array(hole, "required mounting holes")),
        ],
        &[],
    );
    obj(
        &[
            (
                "ambient_temp_c",
                nullable(number("ambient temperature in °C")),
            ),
            (
                "via_plating_um",
                nullable(number("via barrel plating thickness in µm")),
            ),
            (
                "net_max_drop_v",
                number_map("largest allowed voltage drop per net, in V"),
            ),
            (
                "part_dissipation_w",
                number_map("power dissipation per reference designator, in W"),
            ),
            ("insulation", nullable(insulation)),
            ("enclosure", nullable(enclosure)),
            (
                "return_via_max_distance",
                nullable(nm(
                    "largest distance from a high-speed layer change to its return via",
                )),
            ),
            (
                "plane_min_neck_width",
                nullable(nm("narrowest allowed neck of a plane zone fill")),
            ),
        ],
        &[],
    )
}

pub fn manufacturing() -> Value {
    obj(
        &[
            ("fabricator_profile", string("fabricator profile id")),
            ("surface_finish", string("e.g. HASL, ENIG")),
            ("solder_mask_color", string("solder mask colour")),
            (
                "mask_expansion",
                nm("solder mask expansion around pads (≥ 0)"),
            ),
            ("vias_filled_capped", boolean("the fabricator fills and caps the vias (IPC-4761 type VII, extra cost): only then may vias stand in SMD pads (AutoRoute, DRC-036). Default false")),
        ],
        &[
            "fabricator_profile",
            "surface_finish",
            "solder_mask_color",
            "mask_expansion",
        ],
    )
}

/// Schema of the saved route tool options (`RoutingOptions`, schema v5).
pub fn routing_options() -> Value {
    let via = obj(
        &[
            ("drill", nm("via drill")),
            ("diameter", nm("via diameter (> drill)")),
        ],
        &["drill", "diameter"],
    );
    obj(
        &[
            (
                "bend",
                enumeration(
                    &["diagonal45", "orthogonal90"],
                    "45-degree or 90-degree corners",
                ),
            ),
            (
                "conflict",
                enumeration(
                    &["walkaround", "block", "push"],
                    "walk around other-net copper, stop before it, or push other-net tracks aside",
                ),
            ),
            (
                "width",
                nullable(nm("track width for new routes; null = net class")),
            ),
            ("via", nullable(via)),
            (
                "remove_loops",
                boolean("delete the redundant chain a finished route makes into a loop"),
            ),
        ],
        &[],
    )
}

/// Schema of a `FootprintDef`.
pub fn footprint_def() -> Value {
    let slot = obj(
        &[
            ("length", nm("overall slot length, longer than drill")),
            (
                "axis",
                enumeration(&["x", "y"], "long side in footprint coordinates"),
            ),
        ],
        &["length", "axis"],
    );
    let pad = obj(
        &[
            ("number", string("pad number")),
            ("kind", enumeration(&["smd", "tht"], "pad kind")),
            (
                "shape",
                enumeration(&["rect", "circle", "oval"], "pad shape"),
            ),
            ("position", point("pad centre relative to footprint origin")),
            ("size_x", nm("pad width")),
            ("size_y", nm("pad height")),
            (
                "drill",
                nullable(nm("finished hole diameter for THT pads; slot width with slot")),
            ),
            ("slot", nullable(slot)),
            (
                "plated",
                boolean("false for a bare hole (NPTH): no copper, no pin, pad size = hole size; omit for a plated hole"),
            ),
            (
                "mask_expansion",
                nullable(nm(
                    "solder-mask expansion per side; omit for the board default",
                )),
            ),
            (
                "paste_expansion",
                nullable(nm("SMD paste expansion per side; omit for none")),
            ),
            (
                "side",
                enumeration(
                    &["front", "back"],
                    "copper side of an SMD pad seen from the part: back = the far side of the board, as on an edge connector; default front",
                ),
            ),
        ],
        &["number", "kind", "shape", "position", "size_x", "size_y"],
    );
    let courtyard = obj(
        &[
            ("outline", courtyard_loop("outer edge")),
            ("holes", array(courtyard_loop("free inside"), "openings")),
        ],
        &["outline"],
    );
    let cavity = obj(
        &[
            (
                "outlines",
                array(
                    courtyard_loop("room"),
                    "where the room is; omit for the holes of the courtyard",
                ),
            ),
            (
                "clear_height",
                nullable(nm(
                    "free height from the board to the lid, from the datasheet; null = unknown, then nothing inside passes",
                )),
            ),
            ("open_top", boolean("a frame without a lid")),
        ],
        &[],
    );
    let keepout = obj(
        &[
            ("outline", points("polygon")),
            (
                "layers",
                array(
                    enumeration(&["front", "back", "inner"], "seen from the part"),
                    "copper layers; empty = all",
                ),
            ),
            (
                "forbid",
                array(
                    enumeration(&["tracks", "vias", "components", "zones"], "object"),
                    "what it keeps out",
                ),
            ),
        ],
        &["outline", "forbid"],
    );
    obj(
        &[
            ("name", string("footprint name")),
            ("pads", array(pad, "pads")),
            ("courtyard_half_w", nm("courtyard half width")),
            ("courtyard_half_h", nm("courtyard half height")),
            (
                "body_height",
                nullable(nm("body height above board; null = unknown")),
            ),
            (
                "body_height_assumed",
                boolean("the height comes from a name, not from a drawing"),
            ),
            (
                "courtyard",
                array(
                    courtyard,
                    "real courtyard when it is not the rectangle of the half extents, which must enclose it: a shield frame is one region with a hole",
                ),
            ),
            ("body_cavity", nullable(cavity)),
            (
                "keepouts",
                array(keepout, "areas the part keeps free, in footprint coordinates"),
            ),
        ],
        &["name", "pads", "courtyard_half_w", "courtyard_half_h"],
    )
}

/// A closed loop of a courtyard: corners with optional arc edges, or a circle.
fn courtyard_loop(desc: &str) -> Value {
    let arc = obj(
        &[
            (
                "edge",
                json!({"type": "integer", "minimum": 0, "description": "index of the corner the arc starts at"}),
            ),
            (
                "sweep_deg",
                json!({"type": "number", "description": "turn, counter-clockwise positive"}),
            ),
        ],
        &["edge", "sweep_deg"],
    );
    let circle = obj(
        &[("center", point("centre")), ("radius", nm("radius"))],
        &["center", "radius"],
    );
    let mut shape = obj(
        &[
            ("points", points("corners in order, not closed")),
            ("arcs", array(arc, "edges that are arcs")),
            ("circle", circle),
        ],
        &[],
    );
    shape["description"] = json!(format!("{desc}: points (with arcs), or circle"));
    shape
}

/// Schema of a symbol-pin -> footprint-pad map.
pub fn pin_map() -> Value {
    json!({
        "type": "object",
        "additionalProperties": array(string("pad number"), "pads"),
        "description": "symbol pin number -> footprint pad numbers",
    })
}

/// The `block` argument of `AddCircuitBlock`: its kind and any parameters. The parameters of each
/// kind stay out of the tool listing, which every agent pays for: `describe_circuit_block` gives
/// them, and serde refuses a wrong one by name.
pub fn circuit_block() -> Value {
    let kinds: Vec<&str> = CATALOGUE.iter().map(|b| b.kind).collect();
    json!({
        "type": "object",
        "properties": {"kind": enumeration(&kinds, "block kind")},
        "required": ["kind"],
        "additionalProperties": true,
        "description": CIRCUIT_BLOCK,
    })
}

/// Full schema of one `CircuitBlock` kind, generated from its catalogue entry (ADR-0077).
pub fn circuit_block_kind(b: &BlockInfo) -> Value {
    let param = |p: &ParamInfo| {
        let text = match p.unit {
            "" => p.description.to_string(),
            unit => format!("{} [{unit}]", p.description),
        };
        let v = match p.ty {
            ParamType::Number => number(&text),
            ParamType::Boolean => boolean(&text),
            ParamType::Text => string(&text),
            ParamType::Choice(names) => enumeration(names, &text),
            // Lists and maps have an empty default, not null.
            ParamType::TextList => return array(string("entry"), &text),
            ParamType::Straps => {
                let strap = obj(
                    &[
                        ("pin", string("pin number or name")),
                        ("level", enumeration(&["high", "low"], "level at reset")),
                        ("ohm", nullable(number("resistance, default 10 kΩ [Ω]"))),
                    ],
                    &["pin", "level"],
                );
                return array(strap, &text);
            }
            ParamType::PinNets => return text_map("net name", &text),
        };
        if p.required {
            v
        } else {
            nullable(v)
        }
    };
    let mut props = vec![("kind", enumeration(&[b.kind], "block kind"))];
    props.extend(b.params.iter().map(|p| (p.name, param(p))));
    let mut required = vec!["kind"];
    required.extend(b.params.iter().filter(|p| p.required).map(|p| p.name));
    obj(&props, &required)
}

/// Block port -> net name.
pub fn net_bindings() -> Value {
    text_map(
        "net name",
        "block port -> net name; an omitted port uses its default net",
    )
}

fn text_map(value: &str, desc: &str) -> Value {
    json!({"type": "object", "additionalProperties": string(value), "description": desc})
}

pub fn component_def() -> Value {
    let pin = obj(
        &[
            ("number", string("pin number")),
            ("name", string("pin name")),
            (
                "electrical_type",
                enumeration(
                    &[
                        "input",
                        "output",
                        "bidirectional",
                        "passive",
                        "power_in",
                        "power_out",
                        "open_collector",
                        "no_connect",
                    ],
                    "ERC pin type",
                ),
            ),
            (
                "position",
                point("connection point relative to symbol origin"),
            ),
            ("length", nm("pin line length from the connection point")),
            (
                "orientation",
                enumeration(
                    &["right", "left", "up", "down"],
                    "direction from the connection point towards the body",
                ),
            ),
            ("name_visible", boolean("show the pin name")),
            ("number_visible", boolean("show the pin number")),
        ],
        &["number", "name", "electrical_type", "position"],
    );
    let symbol = obj(
        &[
            ("pins", array(pin, "symbol pins")),
            ("body_half_w", nm("body bounding half width")),
            ("body_half_h", nm("body bounding half height")),
            (
                "graphics",
                array(
                    graphic(),
                    "body drawing in symbol coordinates; omit for a box of the half extents",
                ),
            ),
        ],
        &["pins", "body_half_w", "body_half_h"],
    );
    let footprint = footprint_def();
    let rating = obj(
        &[
            ("name", string("rating name")),
            ("value", number("value")),
            ("unit", string("unit")),
            ("source", string("datasheet URL, standard, or 'unverified'")),
            (
                "verified",
                boolean("true only when checked against the source"),
            ),
        ],
        &["name", "value", "unit", "source", "verified"],
    );
    let xyz = |desc: &str| array(number(desc), "three numbers: x, y, z");
    let model_ref = obj(
        &[
            (
                "source",
                obj(
                    &[
                        ("kind", enumeration(&["file"], "model source kind")),
                        ("path", string("absolute path of the model file")),
                    ],
                    &["kind", "path"],
                ),
            ),
            (
                "format",
                enumeration(&["step", "wrl", "glb"], "model file format"),
            ),
            (
                "quality",
                nullable(enumeration(
                    &["VENDOR_EXACT", "LIBRARY_VERIFIED", "DERIVED_VALIDATED"],
                    "declared model trust level; omit when unclassified",
                )),
            ),
            (
                "transform",
                obj(
                    &[
                        (
                            "offset_mm",
                            xyz("offset in footprint coordinates, millimetres"),
                        ),
                        ("rotation_deg", xyz("rotation about model x, y, z, degrees")),
                        ("scale", xyz("positive per-axis scale")),
                    ],
                    &["offset_mm", "rotation_deg", "scale"],
                ),
            ),
            ("licence", nullable(string("model licence, SPDX or text"))),
            ("provenance", string("where the model came from")),
        ],
        &["source", "format", "provenance"],
    );
    let model3d = obj(
        &[
            ("kind", string("parametric body kind")),
            ("color", string("body colour")),
            ("external_ref", nullable(string("external model reference"))),
            ("model_ref", nullable(model_ref)),
        ],
        &["kind", "color"],
    );
    obj(
        &[
            ("id", string("component id")),
            ("name", string("display name")),
            ("category", string("category")),
            (
                "refdes_prefix",
                string("reference designator prefix, e.g. R"),
            ),
            ("default_value", string("default value")),
            ("manufacturer", nullable(string("manufacturer"))),
            ("mpn", nullable(string("manufacturer part number"))),
            ("distributor", nullable(string("Distributor part number"))),
            ("datasheet", nullable(string("datasheet URL"))),
            ("symbol", symbol),
            ("footprint", footprint),
            (
                "pin_map",
                json!({
                    "type": "object",
                    "additionalProperties": array(string("pad number"), "pads"),
                    "description": "symbol pin number -> footprint pad numbers",
                }),
            ),
            (
                "ratings",
                array(rating, "electrical ratings with provenance"),
            ),
            ("model3d", model3d),
            ("provenance", string("where this definition came from")),
        ],
        &[
            "id",
            "name",
            "category",
            "refdes_prefix",
            "symbol",
            "footprint",
            "pin_map",
            "model3d",
            "provenance",
        ],
    )
}

#[cfg(test)]
pub(crate) mod check {
    //! Minimal validator for the schema subset produced above (tests only): proves the
    //! hand-written schemas match the serde shape of the real types.
    use serde_json::{json, Value};

    pub fn validate(schema: &Value, v: &Value, path: &str) -> Result<(), String> {
        if let Some(any) = schema.get("anyOf").and_then(Value::as_array) {
            return if any.iter().any(|s| validate(s, v, path).is_ok()) {
                Ok(())
            } else {
                Err(format!("{path}: matches no anyOf branch: {v}"))
            };
        }
        if let Some(e) = schema.get("enum").and_then(Value::as_array) {
            if !e.contains(v) {
                return Err(format!("{path}: {v} not in enum {e:?}"));
            }
        }
        let ty = schema.get("type").and_then(Value::as_str).unwrap_or("any");
        let ok = match ty {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            _ => true,
        };
        if !ok {
            return Err(format!("{path}: expected {ty}, got {v}"));
        }
        if let (Some(o), "object") = (v.as_object(), ty) {
            let props = schema.get("properties").and_then(Value::as_object);
            for r in schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let r = r.as_str().unwrap();
                if !o.contains_key(r) {
                    return Err(format!("{path}: missing required {r}"));
                }
            }
            for (k, x) in o {
                match props.and_then(|p| p.get(k)) {
                    Some(s) => validate(s, x, &format!("{path}.{k}"))?,
                    None => match schema.get("additionalProperties") {
                        Some(Value::Bool(false)) => {
                            return Err(format!("{path}: unexpected property {k}"))
                        }
                        Some(s @ Value::Object(_)) => validate(s, x, &format!("{path}.{k}"))?,
                        _ => {}
                    },
                }
            }
        }
        if let (Some(a), Some(items)) = (v.as_array(), schema.get("items")) {
            for (i, x) in a.iter().enumerate() {
                validate(items, x, &format!("{path}[{i}]"))?;
            }
        }
        Ok(())
    }

    /// Smallest instance satisfying the schema: required properties only.
    pub fn minimal(schema: &Value) -> Value {
        if let Some(any) = schema.get("anyOf").and_then(Value::as_array) {
            return minimal(&any[0]);
        }
        if let Some(e) = schema.get("enum").and_then(Value::as_array) {
            return e[0].clone();
        }
        match schema.get("type").and_then(Value::as_str) {
            Some("object") => {
                let mut m = serde_json::Map::new();
                let props = schema.get("properties").and_then(Value::as_object);
                for r in schema
                    .get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let r = r.as_str().unwrap();
                    m.insert(r.into(), minimal(&props.unwrap()[r]));
                }
                Value::Object(m)
            }
            Some("array") => json!([]),
            Some("string") => json!("x"),
            Some("integer") => json!(1),
            Some("number") => json!(1.0),
            Some("boolean") => json!(false),
            _ => Value::Null,
        }
    }
}
