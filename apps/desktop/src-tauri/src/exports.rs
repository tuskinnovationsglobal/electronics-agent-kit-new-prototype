//! What each export of the window writes (ADR-0120). A `prepare` function runs the checks and gates,
//! makes and validates every byte, and returns a [`Prepared`] package without writing anything;
//! `export_save` then asks where it goes. A refusal is an `Err` here, before any dialog.
//!
//! The project keeps its own record of an export, as before: the check reports as evidence, and a
//! copy with its manifest in `<project>/output/rev-<N>`. It is written after the person's file, so
//! a cancelled export leaves no trace. The agent harness (`eak`, `eak-mcp`) does not use this module.

use crate::export_save::{safe_name, staged, write_file, Files, Kind, Package, Saved};
use crate::{Check, CheckResult, ExportResult, ProjectKey, Session};
use eak_core::Project;
use eak_manufacturing::findings_export::{self, FindingsFormat};
use eak_manufacturing::outputs::{self, BomFormat, BomRequest, OutputRequest};
use eak_manufacturing::{fabricator, seal, PackageStatus};
use eak_validation::Report;
use std::path::{Path, PathBuf};

/// What the project keeps of an export once it is saved.
#[derive(Default)]
struct Record {
    key: Option<ProjectKey>,
    /// Evidence name and JSON, for the revision that was exported.
    evidence: Vec<(String, String)>,
    copy: Option<(PathBuf, Files)>,
}

/// An export that passed its gates: the package, what the window shows of it, and the record.
pub struct Prepared<T> {
    pub package: Package,
    pub result: T,
    record: Record,
}

const NO_FOLDER: &str = "export needs a saved project folder";

fn evidence_of(reports: &[Report]) -> Result<Vec<(String, String)>, String> {
    reports
        .iter()
        .map(|r| {
            let json = serde_json::to_string_pretty(r).map_err(|e| e.to_string())?;
            Ok((r.check.clone(), json))
        })
        .collect()
}

fn save_evidence(
    s: &Session,
    key: &ProjectKey,
    evidence: &[(String, String)],
) -> Result<Vec<PathBuf>, String> {
    s.with_engine_at(key, |e| {
        evidence
            .iter()
            .map(|(name, json)| {
                e.save_evidence(name, json)
                    .ok_or_else(|| format!("{name} evidence could not be saved"))
            })
            .collect()
    })
}

fn save_copy(dir: &Path, files: &Files) -> Result<(), String> {
    if seal::is_sealed(dir) {
        return Err(format!(
            "{} holds a sealed package and is never rewritten",
            dir.display()
        ));
    }
    for (rel, bytes) in files {
        let path = dir.join(rel);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        write_file(&path, bytes)?;
    }
    Ok(())
}

/// Keep the project's record of a saved export. The person's file is already written, so a problem
/// here is a note on the result, not a failure.
pub fn record<T>(s: &Session, ready: Prepared<T>, saved: Saved<()>) -> Saved<T> {
    let mut notes = vec![];
    let r = &ready.record;
    if let (Some(key), false) = (&r.key, r.evidence.is_empty()) {
        if let Err(e) = save_evidence(s, key, &r.evidence) {
            notes.push(format!("The check reports were not recorded: {e}"));
        }
    }
    let mut record_dir = None;
    if let Some((dir, files)) = &r.copy {
        match save_copy(dir, files) {
            Ok(()) => record_dir = Some(dir.display().to_string()),
            Err(e) => notes.push(format!("The project has no copy of this export: {e}")),
        }
    }
    Saved {
        id: saved.id,
        path: saved.path,
        is_folder: saved.is_folder,
        can_open: saved.can_open,
        files: saved.files,
        record_dir,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
        result: ready.result,
    }
}

/// Fabrication files travel without the report that says they are wrong, so a board with an error
/// gets none, not even a draft: the rule of the agent harness, now that the files leave the
/// project. The reports are saved, so the person can see and fix what they name.
fn refuse_failing_board(s: &Session, key: &ProjectKey, reports: &[Report]) -> Result<(), String> {
    let failing: Vec<String> = reports
        .iter()
        .filter(|r| r.errors > 0)
        .map(|r| format!("{} {} error(s)", r.check, r.errors))
        .collect();
    if failing.is_empty() {
        return Ok(());
    }
    if let Err(e) = evidence_of(reports).and_then(|ev| save_evidence(s, key, &ev)) {
        eprintln!("eak-desktop: check reports of a refused export not saved: {e}");
    }
    Err(format!(
        "Export refused: {}. No fabrication file is written for a failing board, not even as a draft. Fix the errors listed under Check reports, then export again.",
        failing.join(", ")
    ))
}

fn has_outline(p: &Project) -> Result<(), String> {
    match p.pcb.board.outline.len() {
        0..=2 => Err("cannot make fabrication files without a board outline".into()),
        _ => Ok(()),
    }
}

/// Folder name of a fabrication export. A draft says so in the path of every file (ADR-0104).
fn fabrication_folder(p: &Project, what: &str, status: PackageStatus) -> String {
    let draft = match status {
        PackageStatus::Draft => "-DRAFT-not-for-fabrication",
        PackageStatus::InternallyVerifiedReleaseCandidate => "",
    };
    format!("{}-{what}-rev{}{draft}", safe_name(&p.name), p.revision)
}

fn output_dir(dir: &Path, p: &Project) -> PathBuf {
    dir.join("output").join(format!("rev-{}", p.revision))
}

/// Gerber, drill, BOM, CPL, stack-up and the fab pack of the current revision, after ERC, DRC, MECH
/// and DFM. The package is DRAFT unless every release gate passes.
pub fn fabrication(s: &Session) -> Result<Prepared<ExportResult>, String> {
    let (key, p) = s.shared_project()?;
    let dir = key.dir.clone().ok_or(NO_FOLDER)?;
    has_outline(&p)?;
    let reports = crate::release_reports_of(&p);
    refuse_failing_board(s, &key, &reports)?;
    let refs: Vec<&Report> = reports.iter().collect();
    let (manifest, files) = staged(|out| eak_manufacturing::compile(&p, &refs, out))?;
    let copy = output_dir(&dir, &p);
    Ok(Prepared {
        package: Package::folder(
            Kind::Fabrication,
            "Choose a folder for the manufacturing files",
            fabrication_folder(&p, "gerbers", manifest.status),
            files.clone(),
        ),
        record: Record {
            key: Some(key),
            evidence: evidence_of(&reports)?,
            copy: Some((copy.clone(), files)),
        },
        result: ExportResult {
            out_dir: copy.display().to_string(),
            manifest,
            reports,
        },
    })
}

/// A configured BOM as one CSV or XLSX file. Its configuration and manifest stay with the project.
pub fn bom(s: &Session, bom: BomRequest) -> Result<Prepared<ExportResult>, String> {
    let ext = match bom.format {
        BomFormat::Csv => "csv",
        BomFormat::Xlsx => "xlsx",
    };
    let request = OutputRequest {
        bom: Some(bom),
        ..Default::default()
    };
    documents_of(s, "bom", &request, |p, files| {
        let bytes = bytes_of(files, ext)?;
        let name = format!("{}-BOM.{ext}", safe_name(&p.name));
        Ok(Package::file(Kind::Bom, "Save the BOM", name, bytes))
    })
}

fn bytes_of(files: &Files, ext: &str) -> Result<Vec<u8>, String> {
    files
        .iter()
        .find(|(p, _)| p.extension().is_some_and(|e| e == ext))
        .map(|(_, b)| b.clone())
        .ok_or_else(|| format!("the export made no .{ext} file"))
}

/// Schematic PDF, SVG and PNG, and the IPC-D-356 and JSON netlists. One file is saved as that file;
/// several go into a folder with their manifest. A BOM in the request is ignored.
pub fn documents(
    s: &Session,
    mut request: OutputRequest,
) -> Result<Prepared<ExportResult>, String> {
    request.bom = None;
    documents_of(s, "documents", &request, |p, files| {
        let project = safe_name(&p.name);
        let made: Vec<&(PathBuf, Vec<u8>)> = files
            .iter()
            .filter(|(f, _)| f != Path::new("manifest.json"))
            .collect();
        let [(file, bytes)] = made[..] else {
            return Ok(Package::folder(
                Kind::Documents,
                "Choose a folder for the documents",
                format!("{project}-documents-rev{}", p.revision),
                files.clone(),
            ));
        };
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let sheet = p
            .sheets_in_order()
            .first()
            .map_or("Sheet 1".into(), |s| safe_name(&s.name));
        let (title, what) = match ext.as_str() {
            "pdf" => ("Save the schematic", "schematic".to_string()),
            "svg" | "png" => ("Save the schematic", format!("{sheet}-schematic")),
            "ipc" => ("Save the netlist", "board-netlist".to_string()),
            _ => ("Save the netlist", "netlist".to_string()),
        };
        let name = format!("{project}-{what}.{ext}");
        Ok(Package::file(Kind::Documents, title, name, bytes.clone()))
    })
}

fn documents_of(
    s: &Session,
    folder: &str,
    request: &OutputRequest,
    package: impl FnOnce(&Project, &Files) -> Result<Package, String>,
) -> Result<Prepared<ExportResult>, String> {
    if request.is_empty() {
        return Err("choose at least one output to export".into());
    }
    let (key, p) = s.shared_project()?;
    let dir = key.dir.clone().ok_or(NO_FOLDER)?;
    let reports = crate::release_reports_of(&p);
    let refs: Vec<&Report> = reports.iter().collect();
    let records = crate::parts::stored_records(s);
    let (manifest, files) = staged(|out| outputs::export(&p, &refs, &records, out, request))?;
    let copy = output_dir(&dir, &p).join(folder);
    Ok(Prepared {
        package: package(&p, &files)?,
        record: Record {
            key: Some(key),
            evidence: evidence_of(&reports)?,
            copy: Some((copy.clone(), files)),
        },
        result: ExportResult {
            out_dir: copy.display().to_string(),
            manifest,
            reports,
        },
    })
}

/// One check run on the current revision, its report as CSV or JSON. The report is the engine's,
/// recomputed here, never the UI's copy.
pub fn findings(
    s: &Session,
    check: Check,
    format: FindingsFormat,
) -> Result<Prepared<CheckResult>, String> {
    let (key, p) = s.shared_project()?;
    let dir = key.dir.clone().ok_or(NO_FOLDER)?;
    let report = crate::check_report(&p, check);
    let (_, files) = staged(|out| findings_export::export_findings(&report, out, format))?;
    let ext = format.extension();
    let name = format!("{}-{}-findings.{ext}", safe_name(&p.name), report.check);
    let evidence = crate::evidence_file(&dir, &report.check, &p);
    Ok(Prepared {
        package: Package::file(
            Kind::Findings,
            "Save the check report",
            name,
            bytes_of(&files, ext)?,
        ),
        record: Record {
            key: Some(key),
            evidence: evidence_of(std::slice::from_ref(&report))?,
            copy: Some((output_dir(&dir, &p).join("findings"), files)),
        },
        result: CheckResult {
            report,
            evidence_path: Some(evidence.display().to_string()),
        },
    })
}

/// The Fabricator preparation bundle, after ERC, DRC and MECH.
pub fn fabricator_bundle(s: &Session) -> Result<Prepared<crate::parts::PrepareResult>, String> {
    let (key, p) = s.shared_project()?;
    let dir = key
        .dir
        .clone()
        .ok_or("preparing a bundle needs a saved project folder")?;
    has_outline(&p)?;
    let reports = vec![
        eak_validation::erc::run(&p),
        eak_validation::drc::run(&p),
        eak_validation::mech::run(&p),
    ];
    refuse_failing_board(s, &key, &reports)?;
    let refs: Vec<&Report> = reports.iter().collect();
    let records = crate::parts::stored_records(s);
    let classes = eak_manufacturing::assembly::read_records(&dir.join("sourcing"));
    let (mut prep, files) =
        staged(|out| fabricator::prepare_with(&p, &refs, &records, &classes, out))?;
    let copy = crate::parts::fabricator_dir(&dir, p.revision);
    prep.out_dir = copy.display().to_string();
    Ok(Prepared {
        package: Package::folder(
            Kind::FabricatorBundle,
            "Choose a folder for the Fabricator bundle",
            fabrication_folder(&p, "fabricator", prep.package.status),
            files.clone(),
        ),
        record: Record {
            key: Some(key),
            evidence: evidence_of(&reports)?,
            copy: Some((copy, files)),
        },
        result: crate::parts::PrepareResult { prep, reports },
    })
}

/// A report the project also keeps as evidence (`name`), saved as `<project>-<what>-rev<N>.json`.
fn report(
    s: &Session,
    title: &'static str,
    what: &str,
    name: &str,
    json: String,
    revision: u64,
) -> Result<Prepared<()>, String> {
    let (key, p) = s.shared_project()?;
    if key.dir.is_none() {
        return Err("this project has no folder, so its reports cannot be saved".into());
    }
    if p.revision != revision {
        return Err("the project changed while this ran; export again".into());
    }
    let file = format!("{}-{what}-rev{revision}.json", safe_name(&p.name));
    Ok(Prepared {
        package: Package::file(Kind::Report, title, file, json.clone().into_bytes()),
        record: Record {
            key: Some(key),
            evidence: vec![(name.into(), json)],
            copy: None,
        },
        result: (),
    })
}

/// The Update PCB preview at `revision`, recomputed by the engine.
pub fn update_pcb_report(
    s: &Session,
    revision: u64,
    excluded: Vec<String>,
) -> Result<Prepared<()>, String> {
    let json = crate::eco::report_json(s, revision, &excluded)?;
    let title = "Save the Update PCB report";
    report(s, title, "update-pcb", "eco", json, revision)
}

/// EAK's review of an agent proposal, recomputed by the engine.
pub fn proposal_report(
    s: &Session,
    id: &str,
    steps: Option<Vec<usize>>,
) -> Result<Prepared<()>, String> {
    let (json, revision) = crate::proposal::report_json(s, id, steps)?;
    let what = format!("proposal-{}", safe_name(id));
    let name = format!("proposal-{id}");
    report(s, "Save the proposal review", &what, &name, json, revision)
}

fn plain(package: Package) -> Prepared<()> {
    Prepared {
        package,
        result: (),
        record: Record::default(),
    }
}

/// One user library as a library file.
pub fn library(library: &str, text: String) -> Prepared<()> {
    let name = format!("{}.eak-library.json", safe_name(library));
    let bytes = text.into_bytes();
    plain(Package::file(
        Kind::Library,
        "Save the library",
        name,
        bytes,
    ))
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

/// The 3D view as the window drew it. The only export whose bytes come from the webview, so they
/// must be a PNG.
pub fn view_image(s: &Session, png: Vec<u8>) -> Result<Prepared<()>, String> {
    if !png.starts_with(PNG) {
        return Err("the image is not a PNG".into());
    }
    if png.len() > MAX_IMAGE_BYTES {
        return Err("the image is larger than 64 MiB".into());
    }
    let (_, p) = s.shared_project()?;
    let name = format!("{}-board-3d.png", safe_name(&p.name));
    Ok(plain(Package::file(
        Kind::ViewImage,
        "Save the 3D view",
        name,
        png,
    )))
}

pub mod cmd {
    use super::*;
    use crate::export_save::cmd::run;
    use crate::resources::Priority;
    use tauri::WebviewWindow;

    #[tauri::command(rename_all = "snake_case")]
    pub async fn export_manufacturing(
        window: WebviewWindow,
    ) -> Result<Option<Saved<ExportResult>>, String> {
        run(window, Priority::P3, super::fabrication).await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn export_bom(
        window: WebviewWindow,
        bom: BomRequest,
    ) -> Result<Option<Saved<ExportResult>>, String> {
        run(window, Priority::P3, move |s| super::bom(s, bom)).await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn export_documents(
        window: WebviewWindow,
        request: OutputRequest,
    ) -> Result<Option<Saved<ExportResult>>, String> {
        run(window, Priority::P3, move |s| super::documents(s, request)).await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn export_findings(
        window: WebviewWindow,
        check: Check,
        format: FindingsFormat,
    ) -> Result<Option<Saved<CheckResult>>, String> {
        run(window, Priority::P2, move |s| {
            super::findings(s, check, format)
        })
        .await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn fabricator_prepare(
        window: WebviewWindow,
    ) -> Result<Option<Saved<crate::parts::PrepareResult>>, String> {
        run(window, Priority::P3, super::fabricator_bundle).await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn sync_preview_export(
        window: WebviewWindow,
        expected_revision: u64,
        excluded: Vec<String>,
    ) -> Result<Option<Saved<()>>, String> {
        run(window, Priority::P1, move |s| {
            super::update_pcb_report(s, expected_revision, excluded)
        })
        .await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn proposal_export(
        window: WebviewWindow,
        id: String,
        steps: Option<Vec<usize>>,
    ) -> Result<Option<Saved<()>>, String> {
        run(window, Priority::P1, move |s| {
            super::proposal_report(s, &id, steps)
        })
        .await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn user_library_export(
        window: WebviewWindow,
        library: String,
    ) -> Result<Option<Saved<()>>, String> {
        run(window, Priority::P1, move |_| {
            let text = crate::library_import::library_text(&library)?;
            Ok(super::library(&library, text))
        })
        .await
    }

    #[tauri::command(rename_all = "snake_case")]
    pub async fn export_view_image(
        window: WebviewWindow,
        png: Vec<u8>,
    ) -> Result<Option<Saved<()>>, String> {
        run(window, Priority::P1, move |s| super::view_image(s, png)).await
    }
}
