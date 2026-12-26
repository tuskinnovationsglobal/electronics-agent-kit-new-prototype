//! Standard tables as datasets with per-cell provenance (M8.2, ADR-0090).
//!
//! The spacing rules (DRC-002 voltage clearance, `eak_engineering::clearance`, `verify`) read
//! IPC-2221B Table 6-1 and IEC 60664-1 Table F.4 as transcribed in `eak_engineering::ipc`. This
//! module exposes those same constants (it copies no value) as datasets: standard, edition, clause
//! and table, one cell per value with its key, unit and status, and a content hash.
//!
//! Every cell is `PROVISIONAL`: the values come from secondary sources and nobody has compared
//! them with the purchased standard text (`ipc::VERIFIED_AGAINST_STANDARD` is false). [`validate`]
//! is the loader check: it refuses a VERIFIED cell without the person who verified it and when,
//! a column that is not monotone in voltage, a dataset without its standard reference, and a
//! VERIFIED cell while the source flag is false. A result computed from a provisional cell is
//! never a compliance claim.

use eak_engineering::ipc::{self, ClearanceCondition};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CellStatus {
    Provisional,
    Verified,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StandardRef {
    pub id: &'static str,
    pub edition: &'static str,
    pub clause: &'static str,
    pub table: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cell {
    /// `<column>@<=<upper voltage>V`, or `<column>/V` for a per-volt slope.
    pub key: String,
    pub column: String,
    /// Upper voltage of the row (V); `None` for a slope.
    pub up_to_v: Option<f64>,
    pub value: f64,
    pub unit: &'static str,
    pub status: CellStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TableDataset {
    pub id: &'static str,
    pub standard: StandardRef,
    /// Where the values come from and how far they can be relied on.
    pub provenance: &'static str,
    pub cells: Vec<Cell>,
    pub content_sha256: String,
}

fn cell(column: &str, up_to_v: Option<f64>, value: f64, unit: &'static str) -> Cell {
    let key = match up_to_v {
        Some(v) => format!("{column}@<={v}V"),
        None => format!("{column}/V"),
    };
    Cell {
        key,
        column: column.into(),
        up_to_v,
        value,
        unit,
        status: CellStatus::Provisional,
        verified_by: None,
        verified_at: None,
    }
}

fn hash(cells: &[Cell]) -> String {
    let mut h = Sha256::new();
    for c in cells {
        h.update(format!("{}={}{};", c.key, c.value, c.unit).as_bytes());
    }
    format!("{:x}", h.finalize())
}

const CONDITIONS: [(ClearanceCondition, &str); 7] = [
    (ClearanceCondition::B1, "B1"),
    (ClearanceCondition::B2, "B2"),
    (ClearanceCondition::B3, "B3"),
    (ClearanceCondition::B4, "B4"),
    (ClearanceCondition::A5, "A5"),
    (ClearanceCondition::A6, "A6"),
    (ClearanceCondition::A7, "A7"),
];

/// IPC-2221B Table 6-1 as EAK's clearance rules read it.
pub fn ipc_2221b_table_6_1() -> TableDataset {
    let mut cells = vec![];
    for (cond, name) in CONDITIONS {
        let (column, slope) = ipc::clearance_table(cond);
        for (v, mm) in ipc::CLEARANCE_BANDS_V.iter().zip(column) {
            cells.push(cell(name, Some(*v), mm, "mm"));
        }
        cells.push(cell(name, None, slope, "mm/V"));
    }
    TableDataset {
        id: "ipc-2221b-table-6-1",
        standard: StandardRef {
            id: "IPC-2221B",
            edition: "B",
            clause: "6.3 Electrical clearance",
            table: "Table 6-1",
        },
        provenance: "transcribed from secondary sources via DESK desk/ipc.py (MIT); not compared with the purchased standard text",
        content_sha256: hash(&cells),
        cells,
    }
}

/// IEC 60664-1 Table F.4 (pollution degrees 1 and 2) as EAK's creepage rules read it.
pub fn iec_60664_1_table_f4() -> TableDataset {
    let columns: [(&str, &[f64; 21]); 5] = [
        ("PD1", &ipc::CREEPAGE_PD1),
        ("PD2-I", &ipc::CREEPAGE_PD2_I),
        ("PD2-II", &ipc::CREEPAGE_PD2_II),
        ("PD2-III", &ipc::CREEPAGE_PD2_III),
        ("PD2-printed-wiring", &ipc::CREEPAGE_PD2_PRINTED),
    ];
    let mut cells = vec![];
    for (name, column) in columns {
        for (v, mm) in ipc::CREEPAGE_V.iter().zip(column.iter()) {
            cells.push(cell(name, Some(*v), *mm, "mm"));
        }
    }
    TableDataset {
        id: "iec-60664-1-table-f4",
        standard: StandardRef {
            id: "IEC 60664-1",
            edition: "unconfirmed",
            clause: "Annex F, creepage distances",
            table: "Table F.4",
        },
        provenance: "transcribed by DESK desk/ipc.py (MIT), the PD2 printed-wiring column from general knowledge; the 50 V step of the PD2-I to III columns mixes printed-wiring and other-material columns (docs/engineering/ELECTRICAL_RULES.md); not compared with the standard text",
        content_sha256: hash(&cells),
        cells,
    }
}

/// IEC 60664-1 clearance for basic and reinforced insulation: impulse voltage per mains voltage and
/// overvoltage category (F.1), clearance per impulse voltage and its pollution-degree minimum
/// (F.2), altitude factor (A.2, whose key column is metres, not volts).
pub fn iec_60664_1_clearance() -> TableDataset {
    let mut cells = vec![];
    for (k, name) in ["F.1-I", "F.1-II", "F.1-III", "F.1-IV"].iter().enumerate() {
        for (v, row) in ipc::IMPULSE_ROWS_V.iter().zip(ipc::IMPULSE_V) {
            cells.push(cell(name, Some(*v), row[k], "V"));
        }
    }
    for (kv, mm) in ipc::IMPULSE_CLEARANCE {
        cells.push(cell("F.2", Some(kv), mm, "mm"));
    }
    for (metres, factor) in ipc::ALTITUDE_FACTOR {
        cells.push(cell("A.2-metres", Some(metres), factor, "factor"));
    }
    for (name, mm) in ["F.2-min-PD1", "F.2-min-PD2", "F.2-min-PD3", "F.2-min-PD4"]
        .iter()
        .zip(ipc::CLEARANCE_FLOOR_MM)
    {
        cells.push(cell(name, None, mm, "mm"));
    }
    TableDataset {
        id: "iec-60664-1-clearance",
        standard: StandardRef {
            id: "IEC 60664-1",
            edition: "unconfirmed",
            clause: "Annexes A and F, clearances",
            table: "Tables F.1, F.2 (inhomogeneous field) and A.2",
        },
        provenance: "from general knowledge of the standard; not compared with the standard text",
        content_sha256: hash(&cells),
        cells,
    }
}

/// Every dataset the spacing rules read.
pub fn datasets() -> Vec<TableDataset> {
    vec![
        ipc_2221b_table_6_1(),
        iec_60664_1_table_f4(),
        iec_60664_1_clearance(),
    ]
}

/// The cell a clearance lookup reads (`ipc::clearance_mm`): the first band at or above |V|, or
/// the slope above the last band.
pub fn clearance_cell(voltage_v: f64, cond: ClearanceCondition) -> Cell {
    let name = CONDITIONS
        .iter()
        .find(|(c, _)| *c == cond)
        .map_or("?", |(_, n)| *n);
    let v = voltage_v.abs();
    let (column, slope) = ipc::clearance_table(cond);
    for (band, mm) in ipc::CLEARANCE_BANDS_V.iter().zip(column) {
        if v <= *band {
            return cell(name, Some(*band), mm, "mm");
        }
    }
    cell(name, None, slope, "mm/V")
}

/// Loader check (see the module documentation). Empty when the dataset is sound.
pub fn validate(d: &TableDataset) -> Vec<String> {
    let mut found = vec![];
    if d.standard.id.is_empty() || d.standard.table.is_empty() || d.provenance.is_empty() {
        found.push(format!(
            "{}: standard reference or provenance missing",
            d.id
        ));
    }
    if d.content_sha256 != hash(&d.cells) {
        found.push(format!("{}: content hash does not match the cells", d.id));
    }
    let mut columns: Vec<&str> = d.cells.iter().map(|c| c.column.as_str()).collect();
    columns.dedup();
    for col in columns {
        let rows: Vec<&Cell> = d
            .cells
            .iter()
            .filter(|c| c.column == col && c.up_to_v.is_some())
            .collect();
        for w in rows.windows(2) {
            if w[1].up_to_v <= w[0].up_to_v || w[1].value < w[0].value {
                found.push(format!(
                    "{}: column {col} is not monotone at {}",
                    d.id, w[1].key
                ));
            }
        }
    }
    for c in &d.cells {
        if !c.value.is_finite() || c.value < 0.0 {
            found.push(format!("{}: cell {} has no valid value", d.id, c.key));
        }
        if c.status == CellStatus::Verified {
            if c.verified_by.is_none() || c.verified_at.is_none() {
                found.push(format!(
                    "{}: cell {} is VERIFIED without who verified it and when",
                    d.id, c.key
                ));
            }
            if !ipc::VERIFIED_AGAINST_STANDARD {
                found.push(format!(
                    "{}: cell {} is VERIFIED while the table is flagged unverified",
                    d.id, c.key
                ));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datasets_mirror_the_tables_the_rules_read_and_are_sound() {
        for d in datasets() {
            assert_eq!(validate(&d), Vec::<String>::new(), "{}", d.id);
            assert!(d.cells.iter().all(|c| c.status == CellStatus::Provisional));
        }
        let t = ipc_2221b_table_6_1();
        assert_eq!(t.cells.len(), 7 * 10);
        // The dataset cell is exactly what the clearance rule uses.
        for v in [5.0, 30.0, 49.0, 120.0, 300.0, 499.0] {
            for (cond, _) in CONDITIONS {
                let c = clearance_cell(v, cond);
                assert_eq!(c.value, ipc::clearance_mm(v, cond), "{v} V {cond:?}");
                assert!(t.cells.iter().any(|x| x.key == c.key), "{}", c.key);
            }
        }
        assert_eq!(iec_60664_1_table_f4().cells.len(), 5 * 21);
        assert_eq!(iec_60664_1_clearance().cells.len(), 4 * 6 + 9 + 9 + 4);
    }

    #[test]
    fn the_loader_refuses_untraceable_or_unverified_verified_cells() {
        let mut t = ipc_2221b_table_6_1();
        t.cells[0].status = CellStatus::Verified;
        t.cells[2].value = 0.0; // B1 at 50 V below B1 at 30 V: not monotone
        let found = validate(&t).join("\n");
        assert!(found.contains("without who verified it"), "{found}");
        assert!(found.contains("flagged unverified"), "{found}");
        assert!(found.contains("not monotone"), "{found}");
        assert!(found.contains("content hash"), "{found}");
    }
}
