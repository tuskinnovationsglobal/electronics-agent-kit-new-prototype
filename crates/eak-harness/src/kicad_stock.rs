//! The KiCad library installed on this machine, when there is one: found on disk, read only when a
//! search or an import asks for it, and never copied into EAK.

use eak_core::kicad_import::{symbol_index, symbol_text};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Names another library folder (one with `symbols` and `footprints` inside).
pub const ENV_SHARE: &str = "EAK_KICAD_SHARE";
/// What the KiCad project says about its libraries.
pub const LICENCE: &str = "CC-BY-SA 4.0 with the KiCad library exception for designs";
/// Matches a search returns.
const FOUND: usize = 15;
/// Libraries that hold no parts.
const NOT_PARTS: &[&str] = &["power", "Graphic", "Simulation_SPICE"];

pub struct Stock {
    share: PathBuf,
}

/// `10.0` before `9.0`.
fn version(name: &str) -> Vec<u32> {
    name.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// Folders a KiCad installer uses, newest version first.
fn candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::var_os(ENV_SHARE)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    for root in ["ProgramFiles", "LOCALAPPDATA"] {
        let Some(root) = std::env::var_os(root).map(PathBuf::from) else {
            continue;
        };
        for root in [root.join("KiCad"), root.join("Programs").join("KiCad")] {
            let entries = std::fs::read_dir(&root).into_iter().flatten().flatten();
            let mut versions: Vec<String> = entries
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            versions.sort_by_key(|v| std::cmp::Reverse(version(v)));
            out.extend(
                versions
                    .iter()
                    .map(|v| root.join(v).join("share").join("kicad")),
            );
        }
    }
    out.extend(
        [
            "/usr/share/kicad",
            "/usr/local/share/kicad",
            "/Applications/KiCad/KiCad.app/Contents/SharedSupport",
        ]
        .map(PathBuf::from),
    );
    out
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// The text of a property inside one symbol: `(property "Description" "..."`.
fn property(symbol: &str, key: &str) -> String {
    let start = format!("(property \"{key}\" \"");
    let Some(at) = symbol.find(&start) else {
        return String::new();
    };
    let rest = &symbol[at + start.len()..];
    let mut out = String::new();
    let mut escaped = false;
    for c in rest.chars() {
        match c {
            _ if escaped => {
                out.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            '"' => break,
            _ => out.push(c),
        }
    }
    out
}

/// `Library:Name` in its two halves; neither may leave the library folder.
fn halves(id: &str) -> Result<(&str, &str), String> {
    let bad = |s: &str| s.is_empty() || s.contains("..") || s.contains(['/', '\\', ':']);
    match id.split_once(':') {
        Some((library, name)) if !bad(library) && !bad(name) => Ok((library, name)),
        _ => Err(format!("{id:?} is not of the form Library:Name")),
    }
}

impl Stock {
    /// The library in `folder`, else the newest installation found on this machine.
    pub fn find(folder: Option<&str>) -> Option<Stock> {
        let list = match folder {
            Some(f) => vec![PathBuf::from(f)],
            None => candidates(),
        };
        let share = list.into_iter().find(|d| d.join("symbols").is_dir())?;
        Some(Stock { share })
    }

    pub fn folder(&self) -> &Path {
        &self.share
    }

    pub fn symbol_file(&self, id: &str) -> Result<(PathBuf, String), String> {
        let (library, name) = halves(id)?;
        let path = self
            .share
            .join("symbols")
            .join(format!("{library}.kicad_sym"));
        if !path.is_file() {
            return Err(format!(
                "no symbol library {library} in {}",
                self.share.display()
            ));
        }
        Ok((path, name.to_string()))
    }

    pub fn footprint_file(&self, id: &str) -> Result<PathBuf, String> {
        let (library, name) = halves(id)?;
        let folder = self
            .share
            .join("footprints")
            .join(format!("{library}.pretty"));
        let path = folder.join(format!("{name}.kicad_mod"));
        if !path.is_file() {
            return Err(format!("no footprint {id} in {}", self.share.display()));
        }
        Ok(path)
    }

    /// The footprint a symbol names in its Footprint property.
    pub fn footprint_of(&self, id: &str) -> Result<String, String> {
        let (path, name) = self.symbol_file(id)?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let small = symbol_text(&text, &name).ok_or_else(|| format!("no symbol {id}"))?;
        // The symbol comes first and its parents after it, so the first property is its own.
        let footprint = property(&small, "Footprint");
        if footprint.is_empty() {
            return Err(format!(
                "{id} names no footprint; pass kicad_footprint as Library:Name"
            ));
        }
        Ok(footprint)
    }

    /// Symbols whose library, name, description or keywords hold every word of `query`.
    pub fn search(&self, query: &str) -> Value {
        let query = words(query);
        let mut hits: Vec<(usize, Value)> = vec![];
        let entries = std::fs::read_dir(self.share.join("symbols"));
        let mut files: Vec<PathBuf> = entries
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for path in files {
            let library = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let symbols = path.extension().is_some_and(|e| e == "kicad_sym");
            if !symbols || NOT_PARTS.contains(&library) || query.is_empty() {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (name, range) in symbol_index(&text) {
                let symbol = &text[range];
                let description = property(symbol, "Description");
                let keywords = property(symbol, "ki_keywords");
                let all = format!("{library} {name} {description} {keywords}").to_lowercase();
                if !query.iter().all(|w| all.contains(w.as_str())) {
                    continue;
                }
                let lower = name.to_lowercase();
                let missing = query.iter().filter(|w| !lower.contains(w.as_str())).count();
                hits.push((
                    missing,
                    json!({
                        "kicad_symbol": format!("{library}:{name}"),
                        "description": description,
                        "kicad_footprint": property(symbol, "Footprint"),
                    }),
                ));
            }
        }
        hits.sort_by_key(|(missing, _)| *missing);
        let total = hits.len();
        let found: Vec<Value> = hits.into_iter().take(FOUND).map(|(_, v)| v).collect();
        json!({
            "folder": self.share,
            "total": total,
            "symbols": found,
            "import": "import_kicad_part with kicad_symbol set to one of these; the part enters the project unverified",
        })
    }
}

/// Adds to a `search_parts` result what to do when the library has no full match.
pub(crate) fn extend_search(result: &mut Value, args: &Value) {
    let query = args.get("query").and_then(Value::as_str).unwrap_or("");
    let full = result["partial_match"] == json!(false) && result["total"] != json!(0);
    if full || query.trim().is_empty() {
        return;
    }
    result["nothing_found"] = json!(format!(
        "no part of the EAK library matches all of {query:?}; the parts listed, if any, match only some of the words. Next: import_kicad_part for a symbol listed under kicad_library, or make_part (describe_tool, then call_tool) with a package name and the pin table of the datasheet"
    ));
    match Stock::find(None) {
        Some(stock) => result["kicad_library"] = stock.search(query),
        None => {
            result["kicad_library"] = json!(format!(
                "no KiCad installation found on this machine (set {ENV_SHARE} to its share/kicad folder if there is one); import_kicad_part also takes files the person supplies"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_version_first_and_ids_stay_inside_the_library() {
        assert!(version("10.0") > version("9.0"));
        assert_eq!(halves("Memory:W25Q").unwrap(), ("Memory", "W25Q"));
        for bad in ["W25Q", "../x:y", "a:b/c", "a:..", "C:\\x", ":x"] {
            assert!(halves(bad).is_err(), "{bad}");
        }
    }
}
