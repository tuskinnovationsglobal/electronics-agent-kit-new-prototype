//! Cross-file consistency of a written package (M9.3, ADR-0073): the files are read back from
//! disk and compared with each other, not with the project, so a package that was assembled,
//! copied or edited inconsistently is caught even when every file parses on its own.
//!
//! Checked: the BOM's quantities match its designators and no designator repeats; the CPL has
//! no repeated designator and every placed part has a BOM line; the JSON netlist lists exactly
//! the BOM's designators. Parts in the BOM but not in the CPL are reported as unplaced (a
//! virtual or hand-fitted part can be intended), not as problems.

use crate::Manifest;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Consistency {
    pub problems: Vec<String>,
    /// BOM designators with no CPL row.
    pub unplaced: Vec<String>,
    /// What was compared.
    pub checked: Vec<String>,
}

/// One CSV line split into fields; `"` quotes a field and `""` is a literal quote.
fn fields(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (vec![], String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn column(header: &[String], name: &str) -> Option<usize> {
    header.iter().position(|h| h == name)
}

fn file_of<'a>(m: &'a Manifest, kind: &str) -> Option<&'a str> {
    m.files
        .iter()
        .find(|f| f.kind == kind)
        .map(|f| f.name.as_str())
}

/// BOM designators, with problems for quantity mismatches and repeats.
fn bom(text: &str, problems: &mut Vec<String>) -> BTreeSet<String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = fields(lines.next().unwrap_or(""));
    let (Some(d), Some(q)) = (column(&header, "Designator"), column(&header, "Quantity")) else {
        problems.push("BOM: no Designator or Quantity column".into());
        return BTreeSet::new();
    };
    let mut all = BTreeSet::new();
    for (i, l) in lines.enumerate() {
        let row = fields(l);
        let refs: Vec<String> = row
            .get(d)
            .map(|s| {
                s.split(',')
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let qty = row.get(q).and_then(|s| s.trim().parse::<usize>().ok());
        if qty != Some(refs.len()) {
            problems.push(format!(
                "BOM line {}: quantity {:?} but {} designator(s)",
                i + 2,
                row.get(q),
                refs.len()
            ));
        }
        for r in refs {
            if !all.insert(r.clone()) {
                problems.push(format!("BOM: designator {r} appears on more than one line"));
            }
        }
    }
    all
}

fn cpl(text: &str, problems: &mut Vec<String>) -> BTreeSet<String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = fields(lines.next().unwrap_or(""));
    let Some(d) = column(&header, "Designator") else {
        problems.push("CPL: no Designator column".into());
        return BTreeSet::new();
    };
    let mut all = BTreeSet::new();
    for l in lines {
        let r = fields(l).get(d).cloned().unwrap_or_default();
        if !all.insert(r.clone()) {
            problems.push(format!("CPL: designator {r} appears more than once"));
        }
    }
    all
}

/// Read the package in `dir` back and compare its files with each other.
pub fn consistency(dir: &Path) -> Result<Consistency, String> {
    let m: Manifest = serde_json::from_str(
        &std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut c = Consistency::default();
    let read =
        |name: &str| std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"));
    let bom_refs = match file_of(&m, "bom") {
        Some(n) => {
            c.checked.push(format!("{n}: quantities and designators"));
            Some(bom(&read(n)?, &mut c.problems))
        }
        None => None,
    };
    if let (Some(n), Some(bom_refs)) = (file_of(&m, "cpl"), &bom_refs) {
        c.checked.push(format!("{n}: designators against the BOM"));
        let placed = cpl(&read(n)?, &mut c.problems);
        for r in placed.difference(bom_refs) {
            c.problems
                .push(format!("CPL places {r}, which has no BOM line"));
        }
        c.unplaced = bom_refs.difference(&placed).cloned().collect();
    }
    if let (Some(n), Some(bom_refs)) = (file_of(&m, "netlist-json"), &bom_refs) {
        c.checked.push(format!("{n}: components against the BOM"));
        let v: serde_json::Value =
            serde_json::from_str(&read(n)?).map_err(|e| format!("{n}: {e}"))?;
        let comps: BTreeSet<String> = v["components"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x["refdes"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        for r in comps.symmetric_difference(bom_refs) {
            c.problems.push(format!(
                "{r} is in only one of the JSON netlist and the BOM"
            ));
        }
    }
    if c.checked.is_empty() {
        c.problems
            .push("nothing to compare: the package has no BOM".into());
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_fields_honour_quotes() {
        assert_eq!(
            fields(r#""10k","R1,R2",x,"a ""b""""#),
            ["10k", "R1,R2", "x", r#"a "b""#]
        );
    }

    #[test]
    fn bom_and_cpl_disagreements_are_problems() {
        let mut p = vec![];
        let b = bom(
            "Comment,Designator,Footprint,Distributor Part #,Manufacturer,MPN,Quantity\n\"10k\",\"R1,R2\",\"\",\"\",\"\",\"\",3\n\"1u\",\"C1,R1\",\"\",\"\",\"\",\"\",2\n",
            &mut p,
        );
        assert_eq!(b.len(), 3);
        let all = p.join("\n");
        assert!(all.contains("quantity"), "{all}");
        assert!(all.contains("R1 appears on more than one line"), "{all}");
        let mut q = vec![];
        let placed = cpl(
            "Designator,Mid X,Mid Y,Layer,Rotation\nR1,0,0,Top,0\nR1,1,1,Top,0\n",
            &mut q,
        );
        assert_eq!(placed.len(), 1);
        assert!(q[0].contains("R1 appears more than once"));
    }
}
