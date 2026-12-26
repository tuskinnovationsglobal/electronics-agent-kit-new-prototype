//! Bill of materials derived from the EAK-IR, joined with locally stored Distributor sourcing
//! records.
//!
//! The BOM is computed, never stored: it is a view of the schematic symbols, the library
//! definitions they reference and the sourcing records the user has on disk. Stock and price
//! come only from a stored record and are shown with the record's retrieval time; they are
//! a snapshot for review, not a quote.

use crate::sourcing::SourcingRecord;
use eak_core::Project;
use eak_validation::sourcing::is_distributor_part_number;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BomLine {
    pub component_id: String,
    /// Value as placed on the symbol, with its tolerance (Fabricator "Comment"): `49.9 1%`.
    pub value: String,
    pub designators: Vec<String>,
    pub quantity: usize,
    pub footprint: String,
    pub distributor: Option<String>,
    pub manufacturer: Option<String>,
    pub mpn: Option<String>,
    /// Ratings the part was chosen by (`voltage 50 V, X7R`); empty when the library has none.
    #[serde(default)]
    pub rating: String,
    /// Every pad of the footprint is surface mount.
    pub smd: bool,
    /// Designators that have a footprint placed on the PCB.
    pub placed: usize,
    /// Stock at the time the stored Distributor record was retrieved.
    pub stock: Option<u64>,
    /// Unit price (USD, decimal text from Distributor) at this line's quantity.
    pub unit_price_usd: Option<String>,
    /// Unix seconds the stored record was retrieved.
    pub price_as_of_unix_s: Option<u64>,
    pub issues: Vec<String>,
}

impl BomLine {
    /// The line belongs in the Fabricator assembly BOM: surface mount and placed on the board.
    pub fn assembled(&self) -> bool {
        self.smd && self.placed > 0
    }
}

fn natural(s: &str) -> (String, u64) {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    (
        s.chars().filter(|c| !c.is_ascii_digit()).collect(),
        d.parse().unwrap_or(0),
    )
}

/// Group the schematic's symbols into BOM lines and attach sourcing facts.
pub fn build(p: &Project, records: &[SourcingRecord]) -> Vec<BomLine> {
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for s in p.schematic.symbols.values() {
        groups
            .entry((s.component_id.clone(), s.value_text()))
            .or_default()
            .push(s.refdes.clone());
    }
    let placed: std::collections::BTreeSet<&str> = p
        .pcb
        .footprints
        .values()
        .map(|f| f.refdes.as_str())
        .collect();
    let mut out = vec![];
    for ((comp, value), mut refs) in groups {
        refs.sort_by_key(|a| natural(a));
        let n_placed = refs.iter().filter(|r| placed.contains(r.as_str())).count();
        let Some(def) = p.library.get(&comp) else {
            out.push(BomLine {
                issues: vec![format!("component {comp} is not in the project library")],
                component_id: comp,
                value,
                quantity: refs.len(),
                placed: n_placed,
                designators: refs,
                footprint: String::new(),
                distributor: None,
                manufacturer: None,
                mpn: None,
                rating: String::new(),
                smd: false,
                stock: None,
                unit_price_usd: None,
                price_as_of_unix_s: None,
            });
            continue;
        };
        let distributor = def
            .distributor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let mut issues = vec![];
        match &distributor {
            None => issues.push("no Distributor part number".to_string()),
            Some(c) if !is_distributor_part_number(c) => {
                issues.push(format!("{c:?} is not an Distributor part number"))
            }
            _ => {}
        }
        if def.category == "Connector" && def.mpn.is_none() {
            issues.push(
                "not purchasable: a connector or terminal without a manufacturer part number is only holes and pads"
                    .to_string(),
            );
        }
        if value.trim().eq_ignore_ascii_case("DNP") {
            issues.push("DNP is written as the value: the part's real value is lost".to_string());
        }
        // Resistors, capacitors and inductors can be bought by value and rating.
        let generic = matches!(def.category.as_str(), "Resistor" | "Capacitor" | "Inductor");
        let no_dielectric = def.category == "Capacitor" && def.dielectric().is_none();
        if def.mpn.is_none() && generic && (def.ratings.is_empty() || no_dielectric) {
            issues.push(format!(
                "not orderable by value: no part number, and {} is not stated",
                if def.ratings.is_empty() {
                    "a rating"
                } else {
                    "the dielectric or type"
                }
            ));
        } else if def.mpn.is_none()
            && !generic
            && !matches!(
                def.category.as_str(),
                "Connector" | "Mechanical" | "Test point"
            )
        {
            issues.push("not orderable: no manufacturer part number".to_string());
        }
        // The rating belongs to the library part, the value to the placed symbol: 47 µF does not
        // become a 50 V part by sitting on a 50 V land.
        let volts = def.ratings.iter().find(|r| r.name == "voltage");
        if let (Some(case), Some(v), Some(farad), "Capacitor") = (
            eak_core::land_check::chip_case(&def.footprint.name),
            volts,
            eak_core::units::parse_value(&value),
            def.category.as_str(),
        ) {
            let kind = def.dielectric();
            issues.extend(eak_core::land_check::ceramic_problem(
                case, farad, v.value, kind,
            ));
        }
        let mut rated = def.ratings.iter();
        let rated = rated.find(|r| r.name == "tolerance" && r.unit == "%");
        let wanted = eak_core::units::split_tolerance(&value).1;
        if let (Some(has), Some(want)) = (rated.map(|r| r.value), wanted) {
            if has > want {
                issues.push(format!(
                    "the circuit asks for {want}% but the library part is {has}%"
                ));
            }
        }
        let record = distributor.as_ref().and_then(|c| {
            records.iter().find(|r| {
                r.distributor_part
                    .as_deref()
                    .is_some_and(|x| x.eq_ignore_ascii_case(c))
            })
        });
        let qty = refs.len() as u64;
        let (stock, unit_price_usd, as_of) = match record {
            Some(r) => {
                if let Some(s) = r.stock.filter(|s| *s < qty) {
                    issues.push(format!(
                        "stored Distributor stock {s} is below the quantity {qty}"
                    ));
                }
                let price = r
                    .price_breaks
                    .iter()
                    .filter(|b| b.min_quantity <= qty)
                    .max_by_key(|b| b.min_quantity)
                    .or_else(|| r.price_breaks.iter().min_by_key(|b| b.min_quantity))
                    .map(|b| b.unit_price.clone());
                (r.stock, price, Some(r.retrieved_at_unix_s))
            }
            None => (None, None, None),
        };
        let smd = def.footprint.is_surface_mount();
        if n_placed < refs.len() {
            issues.push(format!(
                "{} of {} designator(s) have no footprint on the PCB",
                refs.len() - n_placed,
                refs.len()
            ));
        }
        out.push(BomLine {
            component_id: comp,
            value,
            quantity: refs.len(),
            placed: n_placed,
            designators: refs,
            footprint: def.footprint.name.clone(),
            distributor,
            manufacturer: def.manufacturer.clone(),
            mpn: def.mpn.clone(),
            rating: def.rating_text(),
            smd,
            stock,
            unit_price_usd,
            price_as_of_unix_s: as_of,
            issues,
        });
    }
    out
}

pub(crate) fn q(s: &str) -> String {
    // Neutralise spreadsheet formula injection as well as CSV quoting.
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Fabricator assembly BOM: the four columns of Fabricator's own template, surface-mount lines that
/// are placed on the board.
pub fn fabricator_csv(lines: &[BomLine]) -> String {
    let mut out = String::from("Comment,Designator,Footprint,Distributor Part #\n");
    for l in lines.iter().filter(|l| l.assembled()) {
        out.push_str(&format!(
            "{},{},{},{}\n",
            q(&l.value),
            q(&l.designators.join(",")),
            q(&l.footprint),
            q(l.distributor.as_deref().unwrap_or(""))
        ));
    }
    out
}

/// Review BOM: every line, with manufacturer, MPN, quantity, the stored stock/price
/// snapshot and issues. Not for upload.
pub fn detail_csv(lines: &[BomLine]) -> String {
    let mut out = String::from(
        "Comment,Designator,Footprint,Distributor Part #,Manufacturer,MPN,Rating,Quantity,Assembled by Fabricator,Stock (stored record),Unit price USD (stored record),Issues\n",
    );
    for l in lines {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{}\n",
            q(&l.value),
            q(&l.designators.join(",")),
            q(&l.footprint),
            q(l.distributor.as_deref().unwrap_or("")),
            q(l.manufacturer.as_deref().unwrap_or("")),
            q(l.mpn.as_deref().unwrap_or("")),
            q(&l.rating),
            l.quantity,
            if l.assembled() {
                "yes"
            } else if l.smd {
                "no (not placed)"
            } else {
                "no (through-hole or unplaced)"
            },
            l.stock.map(|s| s.to_string()).unwrap_or_default(),
            q(l.unit_price_usd.as_deref().unwrap_or("")),
            q(&l.issues.join("; "))
        ));
    }
    out
}
