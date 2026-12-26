//! `import_kicad_part` (ADR-0078): turn a KiCad symbol and footprint the user supplies into one
//! project-library part, through the same `UpsertComponentDefinition` command as every other
//! library edit. The part is always recorded as unverified, with its licence and source, and
//! everything the importer dropped is reported.

use crate::tools::{fail, props, str_schema, ErrorCode, Fail};
use eak_core::kicad_import::{import_footprint, import_symbol_lib, sanitize_item_id};
use eak_core::kicad_import::{ImportReport, ImportStatus, SymbolImport};
use eak_core::sexpr::Limits;
use eak_core::{pinmap, ComponentDef, Model3d, Project};
use eak_runtime::Command;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub const IMPORT: &str = "import_kicad_part";

/// The marker other tools read as a person's sign-off; an import must never carry it.
const SIGN_OFF: &str = "engineer-verified";

pub fn description() -> &'static str {
    "Import one part from a KiCad symbol library (.kicad_sym) and footprint (.kicad_mod) file the user supplies into the project library, through Engine::execute at expected_revision. Pins map to the pads with the same number unless pin_map says otherwise; a pin without a pad stops the import. The part is recorded as unverified with its licence and source. The result lists everything the importer changed or dropped: read it before placing the part."
}

pub fn schema() -> Value {
    props(
        json!({
            "expected_revision": {"type": "integer", "minimum": 0},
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
            "replace": {"type": "boolean", "description": "allow overwriting a part with this id; default false"},
        }),
        &[
            "expected_revision",
            "symbol_path",
            "footprint_path",
            "licence",
            "source",
        ],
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
    if size > Limits::default().max_bytes as u64 {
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
    match prefix.unwrap_or("").trim_end_matches(|c: char| c.is_ascii_digit()) {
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
    let hit = from_file.iter().find(|(start, _)| library.starts_with(start));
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
        return Err(invalid(format!("{} cannot be imported: {}", i.name, i.notes.join(", "))));
    }
    let names: Vec<String> = symbols.iter().map(|s| s.name.clone()).collect();
    let found = match name {
        Some(n) => symbols.into_iter().find(|s| s.name == n),
        None if symbols.len() == 1 => symbols.into_iter().next(),
        None => None,
    };
    found.ok_or_else(|| invalid(format!("set symbol_name to one of: {}", names.join(", "))))
}

fn pin_map_argument(args: &Value) -> Result<BTreeMap<String, Vec<String>>, Fail> {
    match args.get("pin_map") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(v) => serde_json::from_value(v.clone())
            .map_err(|e| invalid(format!("pin_map must map a pin to a list of pads: {e}"))),
    }
}

/// The command that adds the part, and what the caller must be told about the import.
pub(crate) fn build(
    args: &Value,
    project: &Project,
    project_dir: Option<&Path>,
) -> Result<(Command, Value), Fail> {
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
    let library = import_symbol_lib(&symbol_text, Limits::default())
        .map_err(|e| invalid(format!("{symbol_path}: {e}")))?;
    if library.symbols.is_empty() {
        let why = rejections(&library.report);
        return Err(invalid(format!("{symbol_path}: no usable symbol: {why}")));
    }
    let symbol = choose(
        library.symbols,
        &library.report,
        text(args, "symbol_name")?.as_deref(),
    )?;

    let footprint_text = read(&footprint_path, "kicad_mod", project_dir)?;
    let file = import_footprint(&footprint_text, Limits::default())
        .map_err(|e| invalid(format!("{footprint_path}: {e}")))?;
    let Some(footprint) = file.footprint else {
        let why = rejections(&file.report);
        return Err(invalid(format!("{footprint_path}: not usable: {why}")));
    };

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
        return Err(invalid(format!(
            "part {id} exists; choose another component_id or pass replace=true"
        )));
    }

    let mut pin_map = pinmap::suggest_by_number(&symbol.def, &footprint.def);
    pin_map.extend(pin_map_argument(args)?);
    let given = text(args, "category")?;
    let file = Path::new(&symbol_path).file_stem();
    let file = file.and_then(|s| s.to_str()).unwrap_or("");
    let inferred = infer_category(symbol.refdes_prefix.as_deref(), file, &symbol.name);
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
    let notes = json!({
        "component_id": def.id,
        "category": category_note,
        "verification": "unverified: compare pinout and land pattern with the datasheet",
        "footprint_y_axis": "converted from KiCad (down) to EAK (up)",
        "pin_map_messages": map.messages(),
        "pin_pad_check": eak_validation::pin_pad::verify(&def),
        "symbol_report": report(&library.report, &def.name),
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
