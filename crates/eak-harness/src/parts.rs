//! `import_kicad_part` (ADR-0078): turn a KiCad symbol and footprint the user supplies into one
//! project-library part, through the same `UpsertComponentDefinition` command as every other
//! library edit. The part is always recorded as unverified, with its licence and source, and
//! everything the importer dropped is reported.

use crate::kicad_stock::{Stock, LICENCE};
use crate::tools::{fail, props, str_schema, ErrorCode, Fail};
use eak_core::geom::mm;
use eak_core::kicad_import::{
    import_footprint, import_symbol_lib, sanitize_item_id, symbol_index, symbol_text,
};
use eak_core::kicad_import::{ImportReport, ImportStatus, SymbolImport};
use eak_core::sexpr::Limits;
use eak_core::{pinmap, BodyCavity, ComponentDef, CourtyardLoop, CourtyardRegion, FootprintDef};
use eak_core::{Model3d, Nm, Point, Project, Rect};
use eak_runtime::Command;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const IMPORT: &str = "import_kicad_part";

/// Largest file read. The biggest stock KiCad library is 16 MB; symbols are taken from it one by one.
const MAX_FILE: u64 = 256 * 1024 * 1024;

/// The marker other tools read as a person's sign-off; an import must never carry it.
const SIGN_OFF: &str = "engineer-verified";

pub fn description() -> &'static str {
    "Import one part into the project library, either from the KiCad library installed on this machine (kicad_symbol, as search_parts lists it) or from a symbol library (.kicad_sym) and footprint (.kicad_mod) file the user supplies (symbol_path, footprint_path, licence, source), through Engine::execute at expected_revision. Pins map to the pads with the same number unless pin_map says otherwise; a pin without a pad stops the import. The part is recorded as unverified with its licence and source. The result is imported or imported_with_losses, with the losses listed: read them before placing the part."
}

pub fn schema() -> Value {
    props(
        json!({
            "expected_revision": {"type": "integer", "minimum": 0},
            "kicad_symbol": str_schema("a symbol of the installed KiCad library as Library:Name, e.g. Memory_Flash:W25Q128JVS; replaces symbol_path, symbol_name, licence and source"),
            "kicad_footprint": str_schema("with kicad_symbol: another footprint as Library:Name; default: the one the symbol names"),
            "kicad_library_dir": str_schema("folder that holds symbols and footprints; default: the newest KiCad installation found"),
            "symbol_path": str_schema("path of the .kicad_sym file (absolute, or relative to the project folder)"),
            "footprint_path": str_schema("path of the .kicad_mod file (absolute, or relative to the project folder)"),
            "licence": str_schema("licence of the files as the user states it, e.g. CC-BY-SA 4.0 or own work"),
            "source": str_schema("where the files came from"),
            "symbol_name": str_schema("which symbol to take; needed when the library holds more than one"),
            "component_id": str_schema("id of the new part; default: the symbol name"),
            "category": str_schema("library category, e.g. Connector; default: inferred from the reference letters and the library file, which the result reports"),
            "manufacturer": str_schema("manufacturer, when known"),
            "mpn": str_schema("exact manufacturer part number, when known; never guess one"),
            "pin_map": {
                "type": "object",
                "additionalProperties": {"type": "array", "items": {"type": "string"}},
                "description": "symbol pin number -> pad numbers, for pins whose pad has another number"
            },
            "body_height_mm": {"type": "number", "description": "body height from the datasheet; replaces one read from a name"},
            "clear_height_mm": {"type": "number", "description": "shield can: free height under its lid; its courtyard must be a ring, or give wall_mm"},
            "wall_mm": {"type": "number", "description": "shield can whose courtyard is drawn filled: width of its wall land, to make the courtyard a ring"},
            "replace": {"type": "boolean", "description": "allow overwriting a part with this id; default false"},
        }),
        &["expected_revision"],
    )
}

fn invalid(msg: impl Into<String>) -> Fail {
    fail(ErrorCode::InvalidArguments, msg)
}

fn text(args: &Value, key: &str) -> Result<Option<String>, Fail> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        Some(_) => Err(invalid(format!("{key} must be text"))),
    }
}

fn required(args: &Value, key: &str) -> Result<String, Fail> {
    text(args, key)?.ok_or_else(|| invalid(format!("{key} is required")))
}

/// Reads a library file; anything without the expected extension is refused unread.
fn read(path: &str, extension: &str, project_dir: Option<&Path>) -> Result<String, Fail> {
    let given = Path::new(path);
    if given.extension().and_then(|e| e.to_str()) != Some(extension) {
        return Err(invalid(format!("{path} is not a .{extension} file")));
    }
    let full = match project_dir {
        Some(dir) => dir.join(given), // an absolute `given` replaces `dir`
        None => given.to_path_buf(),
    };
    let size = std::fs::metadata(&full)
        .map_err(|e| invalid(format!("open {}: {e}", full.display())))?
        .len();
    if size > MAX_FILE {
        return Err(invalid(format!("{path} is too large ({size} bytes)")));
    }
    std::fs::read_to_string(&full).map_err(|e| invalid(format!("read {}: {e}", full.display())))
}

fn rejections(report: &ImportReport) -> String {
    let rejected = report
        .items
        .iter()
        .filter(|i| i.status == ImportStatus::Rejected);
    let lines: Vec<String> = rejected
        .map(|i| format!("{}: {}", i.name, i.notes.join(", ")))
        .collect();
    lines.join("; ")
}

/// The library category a KiCad part belongs to, from its reference letters and, for ICs, the
/// name of the library file (`Regulator_Switching.kicad_sym`). The ERC and stress rules pick the
/// parts they judge by category, so `None` is reported and never papered over.
fn infer_category(prefix: Option<&str>, library: &str, name: &str) -> Option<&'static str> {
    let library = library.to_lowercase();
    let name = name.to_uppercase();
    let from_file = [
        ("mcu_", "MCU"),
        ("rf_module", "MCU"),
        ("regulator_", "Power"),
        ("converter_dcdc", "Power"),
        ("converter_acdc", "Power"),
        ("battery_management", "Power"),
        ("power_management", "Power"),
        ("driver_fet", "Driver"),
        ("driver_", "Driver"),
        ("transistor_", "Transistor"),
        ("diode", "Diode"),
        ("led", "LED"),
        ("connector", "Connector"),
        ("interface_", "Interface"),
        ("memory_", "Memory"),
        ("amplifier_", "Amplifier"),
        ("comparator", "Amplifier"),
        ("sensor", "Sensor"),
        ("isolator", "Isolator"),
        ("relay", "Relay"),
        ("switch", "Switch"),
        ("power_protection", "Protection"),
        ("timer", "Timing"),
        ("oscillator", "Timing"),
        ("mechanical", "Mechanical"),
    ];
    match prefix
        .unwrap_or("")
        .trim_end_matches(|c: char| c.is_ascii_digit())
    {
        "R" | "RN" => return Some("Resistor"),
        "C" => return Some("Capacitor"),
        "L" => return Some("Inductor"),
        "FB" => return Some("Ferrite bead"),
        "F" => return Some("Fuse"),
        "D" if library.starts_with("led") || name.contains("LED") => return Some("LED"),
        "D" => return Some("Diode"),
        "Q" => return Some("Transistor"),
        "J" | "P" | "CN" => return Some("Connector"),
        "Y" | "X" => return Some("Crystal"),
        "SW" => return Some("Switch"),
        "K" => return Some("Relay"),
        "TP" => return Some("Test point"),
        "H" | "MH" => return Some("Mechanical"),
        _ => {}
    }
    let hit = from_file
        .iter()
        .find(|(start, _)| library.starts_with(start));
    hit.map(|(_, category)| *category)
}

fn choose(
    symbols: Vec<SymbolImport>,
    report: &ImportReport,
    name: Option<&str>,
) -> Result<SymbolImport, Fail> {
    // A symbol that is there but could not be read gets its reason, not a list of the others.
    let refused = report
        .items
        .iter()
        .find(|i| i.status == ImportStatus::Rejected && Some(i.name.as_str()) == name);
    if let Some(i) = refused {
        return Err(invalid(format!(
            "{} cannot be imported: {}",
            i.name,
            i.notes.join(", ")
        )));
    }
    let names: Vec<String> = symbols.iter().map(|s| s.name.clone()).collect();
    let found = match name {
        Some(n) => symbols.into_iter().find(|s| s.name == n),
        None if symbols.len() == 1 => symbols.into_iter().next(),
        None => None,
    };
    found.ok_or_else(|| invalid(format!("set symbol_name to one of: {}", names.join(", "))))
}

/// The library text cut down to the one symbol asked for (and its parents), with its name.
fn one_symbol(text: &str, name: Option<String>) -> Result<(String, Option<String>), Fail> {
    const SHOWN: usize = 40;
    let mut names: Vec<String> = symbol_index(text).into_iter().map(|(n, _)| n).collect();
    let name = match name {
        None if names.len() == 1 => names.pop(),
        // Not a symbol library: the importer says what is wrong with it.
        _ if names.is_empty() => return Ok((text.to_string(), name)),
        given => given,
    };
    if let Some(small) = name.as_deref().and_then(|n| symbol_text(text, n)) {
        return Ok((small, name));
    }
    let total = names.len();
    if let Some(n) = &name {
        // The start of the name, then shorter starts, until something is like it.
        let like = |k: usize| {
            let start: String = n.to_lowercase().chars().take(k).collect();
            let found = names
                .iter()
                .filter(|x| x.to_lowercase().starts_with(&start));
            found.cloned().collect::<Vec<_>>()
        };
        let near = (3..=n.chars().count())
            .rev()
            .map(like)
            .find(|v| !v.is_empty());
        names = near.unwrap_or(names);
    }
    names.truncate(SHOWN);
    let missing = name.map_or(String::new(), |n| {
        format!("no symbol {n} in this library; ")
    });
    Err(invalid(format!(
        "{missing}set symbol_name to one of: {} ({total} symbols in the file)",
        names.join(", ")
    )))
}

/// `args` with the file arguments that `kicad_symbol` stands for.
fn from_stock(args: &Value) -> Result<Value, Fail> {
    let Some(id) = text(args, "kicad_symbol")? else {
        return Ok(args.clone());
    };
    if text(args, "symbol_path")?.is_some() || text(args, "footprint_path")?.is_some() {
        return Err(invalid("pass kicad_symbol or files of your own, not both"));
    }
    let folder = text(args, "kicad_library_dir")?;
    let stock = Stock::find(folder.as_deref()).ok_or_else(|| {
        invalid("no KiCad library found on this machine; pass kicad_library_dir, or symbol_path and footprint_path")
    })?;
    let (path, name) = stock.symbol_file(&id).map_err(invalid)?;
    let footprint = match text(args, "kicad_footprint")? {
        Some(f) => f,
        None => stock.footprint_of(&id).map_err(invalid)?,
    };
    let module = stock.footprint_file(&footprint).map_err(invalid)?;
    let mut full = args.clone();
    full["symbol_path"] = json!(path);
    full["footprint_path"] = json!(module);
    full["symbol_name"] = json!(name);
    let shown = stock.folder().display();
    for (key, value) in [
        ("licence", LICENCE.to_string()),
        (
            "source",
            format!("KiCad library {shown}: {id}, {footprint}"),
        ),
    ] {
        if text(args, key)?.is_none() {
            full[key] = json!(value);
        }
    }
    Ok(full)
}

fn pin_map_argument(args: &Value) -> Result<BTreeMap<String, Vec<String>>, Fail> {
    match args.get("pin_map") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| invalid(format!("pin_map must map a pin to a list of pads: {e}"))),
    }
}

fn length(args: &Value, key: &str) -> Result<Option<Nm>, Fail> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(x) if (0.01..=200.0).contains(&x) => Ok(Some(mm(x))),
            _ => Err(invalid(format!(
                "{key} must be a number of millimetres from 0.01 to 200"
            ))),
        },
    }
}

/// The heights and the ring the caller states on top of what the file holds.
fn state_body(f: &mut FootprintDef, args: &Value) -> Result<(), Fail> {
    if let Some(h) = length(args, "body_height_mm")? {
        (f.body_height, f.body_height_assumed) = (Some(h), false);
    }
    if let Some(wall) = length(args, "wall_mm")? {
        let outer = f.courtyard_box();
        // The land starts inside the courtyard excess; the wall is measured from it.
        let edge = |of: fn(&eak_core::PadDef) -> Nm| f.pads.iter().map(of).max().unwrap_or(0);
        let reach = Point::new(
            edge(|p| p.position.x.abs() + p.size_x / 2),
            edge(|p| p.position.y.abs() + p.size_y / 2),
        );
        let room = Point::new(reach.x - wall, reach.y - wall);
        if room.x <= 0 || room.y <= 0 {
            return Err(invalid("wall_mm leaves no room inside the frame"));
        }
        let room = Rect::centered(Point::new(0, 0), 2 * room.x, 2 * room.y);
        let inside = f.pads.iter().find(|p| {
            let land = Rect::centered(p.position, p.size_x, p.size_y);
            land.intersects(&room)
        });
        if let Some(p) = inside {
            return Err(invalid(format!(
                "pad {} reaches further in than wall_mm; the wall is as wide as its widest land",
                p.number
            )));
        }
        f.courtyard = vec![CourtyardRegion {
            outline: CourtyardLoop::rect(outer),
            holes: vec![CourtyardLoop::rect(room)],
        }];
    }
    if let Some(h) = length(args, "clear_height_mm")? {
        f.body_cavity = Some(BodyCavity {
            clear_height: Some(h),
            ..Default::default()
        });
        if f.cavity().is_none() {
            return Err(invalid("clear_height_mm: the courtyard in the file has no opening that shows where the room is; give wall_mm too"));
        }
    }
    let problems = f.shape_problems();
    match problems.is_empty() {
        true => Ok(()),
        false => Err(invalid(problems.join("; "))),
    }
}

/// The command that adds the part, and what the caller must be told about the import.
/// The refusal of a part name that is in use.
pub(crate) fn taken_name(id: &str) -> Fail {
    Fail(
        ErrorCode::InvalidArguments,
        format!("part {id} exists; choose another component_id or pass replace=true"),
        json!({"component_id": id}),
    )
}

pub(crate) fn build(
    args: &Value,
    project: &Project,
    project_dir: Option<&Path>,
) -> Result<(Command, Value), Fail> {
    let args = &from_stock(args)?;
    let symbol_path = required(args, "symbol_path")?;
    let footprint_path = required(args, "footprint_path")?;
    let licence = required(args, "licence")?;
    let source = required(args, "source")?;
    if licence.contains(SIGN_OFF) || source.contains(SIGN_OFF) {
        return Err(invalid(format!(
            "an import cannot be marked {SIGN_OFF}; a person reviews the part afterwards"
        )));
    }

    let symbol_text = read(&symbol_path, "kicad_sym", project_dir)?;
    let (symbol_text, symbol_name) = one_symbol(&symbol_text, text(args, "symbol_name")?)?;
    let library = import_symbol_lib(&symbol_text, Limits::default())
        .map_err(|e| invalid(format!("{symbol_path}: {e}")))?;
    if library.symbols.is_empty() {
        let why = rejections(&library.report);
        return Err(invalid(format!("{symbol_path}: no usable symbol: {why}")));
    }
    let symbol = choose(library.symbols, &library.report, symbol_name.as_deref())?;

    let footprint_text = read(&footprint_path, "kicad_mod", project_dir)?;
    let file = import_footprint(&footprint_text, Limits::default())
        .map_err(|e| invalid(format!("{footprint_path}: {e}")))?;
    let Some(mut footprint) = file.footprint else {
        let why = rejections(&file.report);
        return Err(invalid(format!("{footprint_path}: not usable: {why}")));
    };
    state_body(&mut footprint.def, args)?;

    let id = match text(args, "component_id")? {
        Some(id) if sanitize_item_id(&id) != id => {
            let msg = "component_id may hold letters, digits and . _ + / - only";
            return Err(invalid(msg));
        }
        Some(id) => id,
        None => symbol.item_id.clone(),
    };
    let replace = args.get("replace").and_then(Value::as_bool) == Some(true);
    let taken = project.library.contains_key(&id) || eak_core::builtin::get(&id).is_some();
    if taken && !replace {
        return Err(taken_name(&id));
    }

    let mut pin_map = pinmap::suggest_by_number(&symbol.def, &footprint.def);
    pin_map.extend(pin_map_argument(args)?);
    let given = text(args, "category")?;
    let library_file = Path::new(&symbol_path).file_stem();
    let library_file = library_file.and_then(|s| s.to_str()).unwrap_or("");
    let inferred = infer_category(symbol.refdes_prefix.as_deref(), library_file, &symbol.name);
    let category_note = match (&given, inferred) {
        (Some(_), _) => "as given".to_string(),
        (None, Some(c)) => format!("{c}, inferred from the reference letters and the library file; pass category if that is wrong"),
        (None, None) => "UNKNOWN: recorded as Imported. The checks that judge parts by category skip this part; import it again with category (e.g. Power, Interface, Sensor) and replace=true".to_string(),
    };
    let def = ComponentDef {
        name: symbol.name.clone(),
        category: given
            .or(inferred.map(String::from))
            .unwrap_or_else(|| "Imported".into()),
        refdes_prefix: symbol.refdes_prefix.unwrap_or_else(|| "U".into()),
        default_value: symbol.value.unwrap_or_else(|| symbol.name.clone()),
        manufacturer: text(args, "manufacturer")?,
        mpn: text(args, "mpn")?,
        distributor: None,
        supplier_offers: vec![],
        datasheet: symbol.datasheet,
        symbol: symbol.def,
        footprint: footprint.def,
        pin_map,
        ratings: vec![],
        model3d: Model3d {
            kind: "box".into(),
            color: "#1a1a1a".into(),
            external_ref: None,
            model_ref: None,
        },
        provenance: format!(
            "unverified; imported from KiCad files; licence: {licence}; source: {source}"
        ),
        id,
    };
    let map = pinmap::check_component(&def);
    if map.blocking() {
        return Err(Fail(
            ErrorCode::InvalidArguments,
            "symbol and footprint do not fit together; correct them with pin_map".into(),
            json!({"pin_map_messages": map.messages()}),
        ));
    }
    let symbol_report = report(&library.report, &def.name);
    let mut losses = symbol_report.losses();
    losses.extend(file.report.losses());
    let status = if losses.is_empty() {
        "imported"
    } else {
        "imported_with_losses"
    };
    let notes = json!({
        "status": status,
        "losses": losses,
        "component_id": def.id,
        "category": category_note,
        "verification": "unverified: compare pinout and land pattern with the datasheet",
        "footprint_y_axis": "converted from KiCad (down) to EAK (up)",
        "pin_map_messages": map.messages(),
        "pin_pad_check": eak_validation::pin_pad::verify(&def),
        "symbol_report": symbol_report,
        "footprint_report": file.report,
        "model_reference_not_imported": footprint.model_path,
    });
    let command = Command::UpsertComponentDefinition {
        definition: Box::new(def),
    };
    Ok((command, notes))
}

/// The report about one symbol; the rest of a large library is not of interest here.
fn report(all: &ImportReport, name: &str) -> ImportReport {
    let mut one = all.clone();
    one.items.retain(|i| i.name == name);
    one
}
