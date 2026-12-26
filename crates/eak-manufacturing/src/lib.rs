//! # eak-manufacturing — manufacturing compiler
//!
//! Generates Gerber (RS-274X with X2 file attributes), Excellon drill, BOM and CPL from
//! EAK-IR, binds them to the exact project revision via a SHA-256 manifest, and
//! re-validates the written files. A package is only marked a release candidate when the
//! ERC, DRC and mechanical reports supplied were produced for the same revision and input
//! hash and contain no errors. Even then it is "internally verified", never
//! "manufacturing-ready": independent engineering review and fabricator DFM are required.

pub mod assembly;
pub mod board_render;
pub mod bom;
pub mod bom_config;
pub mod distributor;
pub mod distributor_api;
pub mod drill;
pub mod fabpack;
pub mod fabricator;
pub mod findings_export;
pub mod gerber;
pub mod library_link;
pub mod matching;
pub mod netlist_export;
pub mod outputs;
pub mod picture;
pub mod provider;
pub mod readback;
pub mod schematic_doc;
pub mod seal;
pub mod sourcing;
pub mod stackup;
pub mod step;
pub mod xlsx;
pub mod zip;

use eak_core::{geom::to_mm, CopperLayer, Project, Side};
use eak_validation::{report::project_hash, Outcome, Report};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PackageStatus {
    /// Generated without passing gates: NOT for fabrication.
    Draft,
    /// All supplied revision-bound checks passed. Still requires independent engineering
    /// review and fabricator DFM before ordering.
    InternallyVerifiedReleaseCandidate,
}

/// Physical validation of a board made from a package, kept apart from [`PackageStatus`]
/// (software checks EAK ran on the design) so a passing check run is never read as a tested
/// board (M9.9, ADR-0098). EAK records no fabrication or bench result, so the only state is
/// `NOT_VALIDATED`; any other value in a manifest fails to parse and the package is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HardwareValidation {
    /// No board made from these files has been fabricated, inspected or measured.
    #[default]
    NotValidated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateResult {
    pub check: String,
    pub revision: u64,
    pub outcome: Outcome,
    pub errors: usize,
    pub warnings: usize,
    pub bound_to_this_revision: bool,
}

/// A person's decision to let the router pass a placement finding (ADR-0122). It changes no gate of
/// the package: it is on record because copper was routed while the finding was open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateWaiver {
    pub gate: String,
    pub finding: String,
    pub message: String,
    pub reason: String,
    pub waived_by_person: String,
    pub ts_ms: u64,
    /// Revision the person looked at.
    pub revision: u64,
    /// False once the finding is gone or one of its parts moved or changed.
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub project_id: String,
    pub project_name: String,
    pub revision: u64,
    pub input_sha256: String,
    pub generator: String,
    pub generated_ms: u128,
    pub status: PackageStatus,
    /// Separate from `status`; a manifest written before M9.9 reads as `NOT_VALIDATED`.
    #[serde(default)]
    pub hardware_validation: HardwareValidation,
    pub gates: Vec<GateResult>,
    pub blocking_reasons: Vec<String>,
    /// What a person waived at the routing gate, also when the waiver has ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routing_waivers: Vec<GateWaiver>,
    pub files: Vec<FileEntry>,
    pub statement: String,
    pub not_verified: Vec<String>,
}

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// BOM grouped by value, footprint and MPN: one line per distinct part to buy and place.
/// Distributor and manufacturer come from the first component definition of each group.
pub fn bom_csv(p: &Project) -> String {
    type Row = (Vec<String>, String, String);
    let mut groups: BTreeMap<(String, String, String, String), Row> = BTreeMap::new();
    for s in p.schematic.symbols.values() {
        let def = p.library.get(&s.component_id);
        let footprint = def.map(|d| d.footprint.name.clone()).unwrap_or_default();
        let mpn = def.and_then(|d| d.mpn.clone()).unwrap_or_default();
        let rating = def.map(|d| d.rating_text()).unwrap_or_default();
        let row = groups
            .entry((s.value.clone(), footprint, mpn, rating))
            .or_insert_with(|| {
                (
                    vec![],
                    def.and_then(|d| d.distributor.clone()).unwrap_or_default(),
                    def.and_then(|d| d.manufacturer.clone()).unwrap_or_default(),
                )
            });
        row.0.push(s.refdes.clone());
    }
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut out = String::from(
        "Comment,Designator,Footprint,Distributor Part #,Manufacturer,MPN,Rating,Quantity\n",
    );
    for ((value, footprint, mpn, rating), (mut refs, distributor, manufacturer)) in groups {
        refs.sort_by_key(|a| natural(a));
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            q(&value),
            q(&refs.join(",")),
            q(&footprint),
            q(&distributor),
            q(&manufacturer),
            q(&mpn),
            q(&rating),
            refs.len()
        ));
    }
    out
}

fn natural(s: &str) -> (String, u64) {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    (
        s.chars().filter(|c| !c.is_ascii_digit()).collect(),
        d.parse().unwrap_or(0),
    )
}

pub fn cpl_csv(p: &Project) -> String {
    let mut rows: Vec<_> = p.pcb.footprints.values().collect();
    rows.sort_by_key(|a| natural(&a.refdes));
    let mut out = String::from("Designator,Mid X,Mid Y,Layer,Rotation\n");
    for f in rows {
        out.push_str(&format!(
            "{},{:.4}mm,{:.4}mm,{},{}\n",
            f.refdes,
            to_mm(f.position.x),
            to_mm(f.position.y),
            if f.side == Side::Top { "Top" } else { "Bottom" },
            f.rotation.degrees()
        ));
    }
    out
}

/// A sealed package is never rewritten (ADR-0097).
fn refuse_sealed(out_dir: &Path) -> Result<(), String> {
    if seal::is_sealed(out_dir) {
        return Err(format!(
            "{} holds a sealed package; it is never rewritten: export into a new folder",
            out_dir.display()
        ));
    }
    Ok(())
}

/// Generate and validate a manufacturing package in `out_dir`.
pub fn compile(p: &Project, reports: &[&Report], out_dir: &Path) -> Result<Manifest, String> {
    compile_with_waivers(p, reports, &[], out_dir)
}

/// [`compile`] with the routing waivers on record, which the manifest lists (ADR-0122).
pub fn compile_with_waivers(
    p: &Project,
    reports: &[&Report],
    waivers: &[GateWaiver],
    out_dir: &Path,
) -> Result<Manifest, String> {
    refuse_sealed(out_dir)?;
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let input = project_hash(p);
    if p.pcb.board.outline.len() < 3 {
        return Err("cannot compile manufacturing outputs without a board outline".into());
    }
    let (gates, blocking) = release_gates(p, reports);
    files_and_manifest(p, input, gates, blocking, waivers, out_dir)
}

/// [`compile`] with the land-pattern tables and fabrication limits on record (ADR-0054).
pub fn compile_with_footprints(
    p: &Project,
    reports: &[&Report],
    footprints: &FootprintInputs,
    out_dir: &Path,
) -> Result<Manifest, String> {
    refuse_sealed(out_dir)?;
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let input = project_hash(p);
    if p.pcb.board.outline.len() < 3 {
        return Err("cannot compile manufacturing outputs without a board outline".into());
    }
    let (gates, blocking, _) = release_gates_with_footprints(p, reports, footprints);
    files_and_manifest(p, input, gates, blocking, &[], out_dir)
}

/// The release gate of a package for this revision: the supplied ERC, DRC, MECH and DFM
/// reports (each must be bound to this revision and input hash and have no errors), the
/// mechanical-fit unknowns and the fail-closed engineering gates. Returns the per-report gate
/// results and every blocking reason; the package is DRAFT unless the reasons are empty.
pub fn release_gates(p: &Project, reports: &[&Report]) -> (Vec<GateResult>, Vec<String>) {
    let (gates, blocking, _) = release_gates_with_report(p, reports);
    (gates, blocking)
}

/// [`release_gates`] plus the engineering gate report it evaluated (`fab` = none), so a
/// read-only release view shows the very gates the export decided on without running them twice.
pub fn release_gates_with_report(
    p: &Project,
    reports: &[&Report],
) -> (Vec<GateResult>, Vec<String>, eak_validation::GateReport) {
    release_gates_with_footprints(p, reports, &FootprintInputs::default())
}

/// Parts nobody can order, and parts whose pinout nobody compared with a datasheet (ADR-0104).
pub fn part_blockers(p: &Project) -> Vec<String> {
    let mut unordered = vec![];
    let mut unchecked = vec![];
    for row in eak_validation::sourcing::bom_rows(p) {
        let Some(def) = p.library.get(&row.component_id) else {
            continue;
        };
        let line = format!("{} ({})", row.refs.join(","), row.component_id);
        // Copper and holes are on the board, not on the bill of materials.
        let text = format!("{} {}", def.category, def.name).to_ascii_lowercase();
        let bare = ["mounting", "test point", "fiducial", "logo"];
        if bare.iter().any(|w| text.contains(w)) {
            continue;
        }
        let mpn = def.mpn.as_deref().unwrap_or("").trim().to_ascii_uppercase();
        let placeholder = [
            "NOT-ORDERABLE",
            "NOT ORDERABLE",
            "REPRESENTATIVE",
            "PLACEHOLDER",
            "TBD",
        ];
        if mpn.is_empty() || placeholder.iter().any(|w| mpn.contains(w)) {
            unordered.push(line.clone());
        }
        let source = def.provenance.to_ascii_lowercase();
        let guessed = [
            "from memory",
            "representative",
            "not a real",
            "pinout unverified",
        ];
        if guessed.iter().any(|w| source.contains(w)) {
            unchecked.push(line);
        }
    }
    let mut out = vec![];
    if !unordered.is_empty() {
        out.push(format!(
            "{} BOM line(s) cannot be ordered, they have no manufacturer part number: {}",
            unordered.len(),
            unordered.join("; ")
        ));
    }
    if !unchecked.is_empty() {
        out.push(format!(
            "{} part(s) have a pinout nobody compared with a datasheet: {}",
            unchecked.len(),
            unchecked.join("; ")
        ));
    }
    out
}

/// Land-pattern tables (by component definition id) and fabrication limits that a caller has on
/// record, for footprint verification at the release gate (ADR-0054). Library data, not EAK-IR.
#[derive(Debug, Clone, Default)]
pub struct FootprintInputs {
    pub specs: BTreeMap<String, eak_validation::footprint::LandPatternSpec>,
    pub limits: Option<eak_validation::footprint::FabLimits>,
}

/// [`release_gates_with_report`] with the land-pattern tables and fabrication limits on record,
/// so a part whose footprint matches its reviewed datasheet table no longer blocks.
pub fn release_gates_with_footprints(
    p: &Project,
    reports: &[&Report],
    footprints: &FootprintInputs,
) -> (Vec<GateResult>, Vec<String>, eak_validation::GateReport) {
    let input = project_hash(p);
    let mut blocking = vec![];
    let mut gates = vec![];
    for need in ["ERC", "DRC", "MECH", "DFM"] {
        match reports.iter().find(|r| r.check == need) {
            None => blocking.push(format!("{need} report not supplied")),
            Some(r) => {
                let bound = r.revision == p.revision && r.input_sha256 == input;
                if !bound {
                    blocking.push(format!(
                        "{need} report is for revision {} (project is at {}); re-run it",
                        r.revision, p.revision
                    ));
                }
                if r.outcome == Outcome::Errors {
                    blocking.push(format!("{need} reports {} error(s)", r.errors));
                }
                // ADR-0046 (AD-8): a disabled rule is not a pass, and a rule whose severity
                // override hides a failure at its default severity does not release either.
                // ADR-0048: a rule the report could not evaluate (UNKNOWN, e.g. DRC-002 on a net
                // with no declared voltage) is not a pass either, whatever the error count says.
                for rr in &r.rule_results {
                    let unknown = eak_validation::CheckState::Unknown;
                    if rr.state == unknown || rr.default_state == Some(unknown) {
                        let why = match rr.reason.is_empty() {
                            true => "not evaluated",
                            false => rr.reason.as_str(),
                        };
                        blocking.push(format!("{need}: {} is UNKNOWN: {why}", rr.rule_id));
                    } else if rr.state == eak_validation::CheckState::Disabled {
                        blocking.push(format!(
                            "{need}: {} is disabled in the project's rule configuration",
                            rr.rule_id
                        ));
                    } else if rr.default_state == Some(eak_validation::CheckState::Fail) {
                        blocking.push(format!(
                            "{need}: {} fails at its default severity (overridden to {:?})",
                            rr.rule_id,
                            rr.severity_override
                                .unwrap_or(eak_validation::Severity::Error)
                        ));
                    }
                }
                gates.push(GateResult {
                    check: need.into(),
                    revision: r.revision,
                    outcome: r.outcome,
                    errors: r.errors,
                    warnings: r.warnings,
                    bound_to_this_revision: bound,
                });
            }
        }
    }
    // Unknown mechanical fit is not a pass: without a height limit MECH-001 checks nothing, and
    // parts without body data (MECH-003) cannot be checked at all.
    if p.constraints.max_component_height.is_none() {
        blocking.push(
            "no component height limit declared: MECH-001 was not evaluated (mechanical fit unknown)"
                .into(),
        );
    }
    if let Some(m) = reports.iter().find(|r| r.check == "MECH") {
        let unknown = m
            .findings
            .iter()
            .filter(|f| f.rule_id == "MECH-003")
            .count();
        if unknown > 0 {
            blocking.push(format!(
                "{unknown} part(s) have no 3D body data (MECH-003): mechanical fit unknown"
            ));
        }
    }
    // ADR-0054: a part whose footprint does not verify blocks release (recomputed here).
    blocking.extend(footprint_blockers_with(p, footprints));
    blocking.extend(part_blockers(p));
    // Fail-closed engineering gates, evaluated independently on this revision: every required
    // gate must be PASS (FAIL and UNKNOWN both block). Fabricator capability is covered by the
    // supplied, revision-bound DFM report above, so that gate is skipped here.
    let gate_report = eak_validation::gates::evaluate(p, None);
    for g in &gate_report.gates {
        if g.required
            && g.id != "fabricator_capability"
            && g.state != eak_validation::GateState::Pass
        {
            blocking.push(format!(
                "gate {} is {:?}: {}",
                g.id,
                g.state,
                g.reasons.first().cloned().unwrap_or_default()
            ));
        }
    }
    (gates, blocking, gate_report)
}

/// ADR-0054: one blocking reason per component definition used on the schematic whose footprint
/// does not verify. FP-001..FP-009 are recomputed by `eak_validation::footprint::verify` on every
/// gate evaluation (the IR stores no verification result, so nothing can go stale). With no
/// land-pattern table or fabrication limits on record the dimension rules are UNKNOWN, and
/// UNKNOWN is never a pass: such a part blocks, naming the first rule that does not certify.
pub fn footprint_blockers(p: &Project) -> Vec<String> {
    footprint_blockers_with(p, &FootprintInputs::default())
}

/// [`footprint_blockers`] with the land-pattern tables and fabrication limits on record.
pub fn footprint_blockers_with(p: &Project, inputs: &FootprintInputs) -> Vec<String> {
    let mut refs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for s in p.schematic.symbols.values() {
        refs.entry(s.component_id.as_str())
            .or_default()
            .push(s.refdes.as_str());
    }
    let mut out = vec![];
    for (id, mut used) in refs {
        used.sort_by_key(|a| natural(a));
        let used = used.join(",");
        let Some(def) = p.library.get(id) else {
            out.push(format!(
                "footprint of {used} is not verified: no library definition {id}"
            ));
            continue;
        };
        let report = eak_validation::footprint::verify(
            def,
            inputs.specs.get(id),
            inputs.limits.as_ref(),
            eak_validation::footprint::DEFAULT_TOLERANCE,
        );
        let not = report.blocking();
        if let Some(first) = not.first() {
            out.push(format!(
                "footprint {} of {used} is not verified ({} of {} rules do not certify): {first}",
                def.footprint.name,
                not.len(),
                eak_validation::footprint::RULES.len()
            ));
        }
    }
    out
}

/// Package status from the blocking reasons: DRAFT unless there are none.
pub fn status_of(blocking: &[String]) -> PackageStatus {
    if blocking.is_empty() {
        PackageStatus::InternallyVerifiedReleaseCandidate
    } else {
        PackageStatus::Draft
    }
}

/// The manifest statement for a status. Never a manufacturing-ready claim.
pub fn statement_of(status: PackageStatus) -> String {
    match status {
        PackageStatus::Draft => "DRAFT — blocking issues listed; NOT for fabrication.".into(),
        PackageStatus::InternallyVerifiedReleaseCandidate => "Internal automated checks passed for this exact revision. This is NOT a manufacturing-ready claim: independent electrical engineering review and fabricator DFM review are still required.".into(),
    }
}

/// What no generated package verifies, listed in every manifest.
pub fn not_verified() -> Vec<String> {
    vec![
        "Independent senior electronics engineering review".into(),
        "Fabricator DFM review of these exact files".into(),
        "Physical prototype / bench testing".into(),
        "Checks listed as not implemented in the ERC/DRC/MECH/DFM reports".into(),
    ]
}

/// File-name stem of a project's outputs: its name with every non-alphanumeric character
/// replaced by `_`.
pub fn file_stem(p: &Project) -> String {
    p.name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn files_and_manifest(
    p: &Project,
    input: String,
    gates: Vec<GateResult>,
    blocking: Vec<String>,
    waivers: &[GateWaiver],
    out_dir: &Path,
) -> Result<Manifest, String> {
    let stem = file_stem(p);
    // One copper Gerber per layer in the stackup (top, inner layers, bottom).
    let st = &p.pcb.board.stackup;
    let mut files: Vec<(String, String, String)> = st
        .layer_ids()
        .into_iter()
        .map(|layer| {
            let (tag, ext) = match layer {
                CopperLayer::Top => ("F_Cu".to_string(), "gtl".to_string()),
                CopperLayer::Inner(n) => (format!("In{n}_Cu"), format!("g{}", n + 1)),
                CopperLayer::Bottom => ("B_Cu".to_string(), "gbl".to_string()),
            };
            (
                format!("{stem}-{tag}.{ext}"),
                "gerber".to_string(),
                gerber::copper_layer(p, layer),
            )
        })
        .collect();
    files.extend(vec![
        (
            format!("{stem}-F_Mask.gts"),
            "gerber".into(),
            gerber::soldermask(p, CopperLayer::Top),
        ),
        (
            format!("{stem}-B_Mask.gbs"),
            "gerber".into(),
            gerber::soldermask(p, CopperLayer::Bottom),
        ),
        (
            format!("{stem}-F_Paste.gtp"),
            "gerber".into(),
            gerber::paste(p, CopperLayer::Top),
        ),
        (
            format!("{stem}-B_Paste.gbp"),
            "gerber".into(),
            gerber::paste(p, CopperLayer::Bottom),
        ),
        (
            format!("{stem}-F_Silkscreen.gto"),
            "gerber".into(),
            gerber::silkscreen(p, Side::Top),
        ),
        (
            format!("{stem}-B_Silkscreen.gbo"),
            "gerber".into(),
            gerber::silkscreen(p, Side::Bottom),
        ),
        (
            format!("{stem}-Edge_Cuts.gm1"),
            "gerber".into(),
            gerber::outline(p),
        ),
        (
            format!("{stem}-PTH.drl"),
            "drill".into(),
            drill::excellon(p),
        ),
        (format!("{stem}-BOM.csv"), "bom".into(), bom_csv(p)),
        (format!("{stem}-CPL.csv"), "cpl".into(), cpl_csv(p)),
        (
            format!("{stem}-stackup.json"),
            "stackup".into(),
            stackup::stackup_json(p),
        ),
    ]);
    // Non-plated holes are drilled after plating, so they get a file of their own.
    if !drill::npth_holes(p).is_empty() {
        files.push((
            format!("{stem}-NPTH.drl"),
            "drill".into(),
            drill::excellon_npth(p),
        ));
    }
    // ADR-0095: the package carries the netlists too, labelled with its own status: IPC-D-356
    // for the fabricator's bare-board electrical test and the JSON schematic connectivity.
    let status = status_of(&blocking);
    let status_word = match status {
        PackageStatus::Draft => "DRAFT",
        PackageStatus::InternallyVerifiedReleaseCandidate => {
            "INTERNALLY_VERIFIED_RELEASE_CANDIDATE"
        }
    };
    files.push((
        format!("{stem}-netlist.ipc"),
        "ipc-d-356".into(),
        netlist_export::ipc_d_356(p, outputs::status_label(status)),
    ));
    files.push((
        format!("{stem}-netlist.json"),
        "netlist-json".into(),
        netlist_export::json(p, status_word, &input),
    ));
    // Blind and buried vias are drilled in their own files, one per layer span.
    for span in drill::span_holes(p).into_keys() {
        files.push((
            format!(
                "{stem}-{}-{}.drl",
                span.from.name().replace('.', "_"),
                span.to.name().replace('.', "_")
            ),
            "drill".into(),
            drill::excellon_span(p, span),
        ));
    }
    let mut entries = vec![];
    for (name, kind, content) in &files {
        let problems = match kind.as_str() {
            "gerber" => gerber::validate(content).problems,
            "drill" => drill::validate(content).problems,
            "stackup" => stackup::validate(content),
            other => outputs::validate_output(other, content.as_bytes()),
        };
        if !problems.is_empty() {
            return Err(format!(
                "generated {name} failed self-validation: {}",
                problems.join("; ")
            ));
        }
        let path: PathBuf = out_dir.join(name);
        eak_runtime::store::atomic_write(&path, content.as_bytes()).map_err(|e| e.to_string())?;
        // Re-read from disk so the hash covers exactly what was written.
        let written = std::fs::read(&path).map_err(|e| e.to_string())?;
        entries.push(FileEntry {
            name: name.clone(),
            bytes: written.len() as u64,
            sha256: sha(&written),
            kind: kind.clone(),
        });
    }
    // Fabrication pack: Gerber + drill files and a README of layers in one ZIP.
    let fab: Vec<&(String, String, String)> = files
        .iter()
        .filter(|(_, kind, _)| kind == "gerber" || kind == "drill")
        .collect();
    let readme = pack_readme(p, &input, &blocking, &fab);
    let mut zip_entries: Vec<(String, Vec<u8>)> = fab
        .iter()
        .map(|(name, _, content)| (name.clone(), content.as_bytes().to_vec()))
        .collect();
    zip_entries.push(("README.txt".into(), readme.as_bytes().to_vec()));
    let pack = fabpack::zip(&zip_entries);
    fabpack::list(&pack).map_err(|e| format!("generated fab pack failed self-validation: {e}"))?;
    let readme_name = format!("{stem}-fab-README.txt");
    eak_runtime::store::atomic_write(&out_dir.join(&readme_name), readme.as_bytes())
        .map_err(|e| e.to_string())?;
    let pack_name = format!("{stem}-fab-pack.zip");
    eak_runtime::store::atomic_write(&out_dir.join(&pack_name), &pack)
        .map_err(|e| e.to_string())?;
    for (name, kind) in [(readme_name, "readme"), (pack_name, "fab-pack")] {
        let written = std::fs::read(out_dir.join(&name)).map_err(|e| e.to_string())?;
        entries.push(FileEntry {
            name,
            bytes: written.len() as u64,
            sha256: sha(&written),
            kind: kind.into(),
        });
    }
    let manifest = Manifest {
        project_id: p.id.clone(),
        project_name: p.name.clone(),
        revision: p.revision,
        input_sha256: input,
        generator: format!("eak-manufacturing {}", env!("CARGO_PKG_VERSION")),
        generated_ms: eak_runtime::store::now_ms(),
        status,
        hardware_validation: HardwareValidation::NotValidated,
        gates,
        blocking_reasons: blocking,
        routing_waivers: waivers.to_vec(),
        files: entries,
        statement: statement_of(status),
        not_verified: not_verified(),
    };
    let mjson = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    eak_runtime::store::atomic_write(&out_dir.join("manifest.json"), mjson.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(manifest)
}

/// Re-verify a package on disk against its manifest (hash + syntax).
pub fn verify_package(dir: &Path) -> Result<Vec<String>, String> {
    let m: Manifest = serde_json::from_str(
        &std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut problems = vec![];
    for f in &m.files {
        match std::fs::read(dir.join(&f.name)) {
            Err(e) => problems.push(format!("{}: {e}", f.name)),
            Ok(data) => {
                if sha(&data) != f.sha256 {
                    problems.push(format!(
                        "{}: hash mismatch (file modified after release)",
                        f.name
                    ));
                }
                let text = String::from_utf8_lossy(&data);
                let syn = match f.kind.as_str() {
                    "fab-pack" => fabpack::list(&data).err().into_iter().collect(),
                    "gerber" => gerber::validate(&text).problems,
                    "drill" => drill::validate(&text).problems,
                    "stackup" => stackup::validate(&text),
                    other => outputs::validate_output(other, &data),
                };
                problems.extend(syn.into_iter().map(|s| format!("{}: {s}", f.name)));
            }
        }
    }
    Ok(problems)
}

/// [`verify_package`] for release packaging of `p`: the manifest must also name this exact
/// project, revision and EAK-IR hash. A package built from another revision (or a design
/// changed since the export) is refused, whatever its own files say.
pub fn verify_package_for(dir: &Path, p: &Project) -> Result<Vec<String>, String> {
    let m: Manifest = serde_json::from_str(
        &std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut problems = vec![];
    if m.project_id != p.id {
        problems.push(format!(
            "manifest is for project {}, not {}",
            m.project_id, p.id
        ));
    }
    if m.revision != p.revision {
        problems.push(format!(
            "manifest is for revision {} but the project is at revision {}: export again",
            m.revision, p.revision
        ));
    }
    let input = project_hash(p);
    if m.input_sha256 != input {
        problems.push("manifest EAK-IR hash does not match this design: export again".into());
    }
    // Every Gerber and drill file names the design it was generated from (ADR-0054).
    let stamp = format!("EAK-IR sha256 {input} revision {}", p.revision);
    for f in m
        .files
        .iter()
        .filter(|f| f.kind == "gerber" || f.kind == "drill")
    {
        let text = std::fs::read_to_string(dir.join(&f.name)).unwrap_or_default();
        if !text.contains(&stamp) {
            problems.push(format!(
                "{} was not generated from this design revision: export again",
                f.name
            ));
        }
    }
    problems.extend(verify_package(dir)?);
    Ok(problems)
}

/// README shipped inside the fab pack: what each file is, the stackup and the package status.
fn pack_readme(
    p: &Project,
    input: &str,
    blocking: &[String],
    files: &[&(String, String, String)],
) -> String {
    let st = &p.pcb.board.stackup;
    let mut r = format!(
        "Fabrication files for {} (revision {})\nGenerated by eak-manufacturing {} from EAK-IR sha256 {input}\n\n",
        p.name,
        p.revision,
        env!("CARGO_PKG_VERSION")
    );
    r.push_str(if blocking.is_empty() {
        "Status: internal automated checks passed for this revision. NOT a manufacturing-ready claim: independent engineering review and the fabricator's DFM review are still required.\n\n"
    } else {
        "Status: DRAFT - NOT for fabrication. Blocking issues:\n"
    });
    for b in blocking {
        r.push_str(&format!("  - {b}\n"));
    }
    if !blocking.is_empty() {
        r.push('\n');
    }
    r.push_str("Files (Gerber RS-274X, Excellon drill; units mm):\n");
    for (name, _, _) in files {
        r.push_str(&format!("  {name:<40} {}\n", fabpack::describe(name)));
    }
    r.push_str(&format!(
        "\nStackup: {} copper layers, finished thickness {:.2} mm, {}\n",
        st.layers.len(),
        to_mm(st.board_thickness),
        st.dielectric
    ));
    for l in &st.layers {
        r.push_str(&format!("  {:<8} {} oz\n", l.layer.name(), l.copper_oz));
    }
    r.push_str("\nBOM and pick-and-place (CPL) CSVs, and the IPC-D-356 and JSON netlists, are delivered next to this archive.\n");
    r
}
