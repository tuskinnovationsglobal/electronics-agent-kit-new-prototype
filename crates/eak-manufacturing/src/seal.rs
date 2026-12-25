//! Immutable release evidence (M9.4, ADR-0074): a written package is sealed together with the
//! check reports its gates decided on, under one root digest, and never rewritten.
//!
//! [`seal`] refuses unless the package verifies for this exact project revision
//! ([`crate::verify_package_for`]), its files agree with each other ([`crate::readback`]) and
//! every report is bound to the same revision and EAK-IR hash. It writes each report to
//! `evidence/<CHECK>.json` and the seal to [`SEAL_FILE`]. Sealing again with the same content is
//! a no-op. Sealing different content, or compiling into a sealed folder, is refused.
//! [`verify_sealed`] recomputes every digest from the bytes on disk.
//!
//! A seal records what EAK checked. It is not an approval: no person has signed it, and nothing
//! here calls a design manufacturing-ready.

use crate::{readback, sha, verify_package_for, Manifest, PackageStatus};
use eak_core::Project;
use eak_validation::{report::project_hash, Report};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const SEAL_FILE: &str = "evidence-seal.json";
const EVIDENCE_DIR: &str = "evidence";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedFile {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seal {
    pub project_id: String,
    pub revision: u64,
    pub input_sha256: String,
    pub package_status: PackageStatus,
    pub manifest_sha256: String,
    /// Every manifest file, then every report under `evidence/`, by name.
    pub files: Vec<SealedFile>,
    /// SHA-256 over the manifest digest and every `name=sha256` line, in order.
    pub root_sha256: String,
    pub generator: String,
    pub statement: String,
}

fn root(manifest_sha256: &str, files: &[SealedFile]) -> String {
    let mut s = format!("manifest={manifest_sha256}\n");
    for f in files {
        s.push_str(&format!("{}={}\n", f.name, f.sha256));
    }
    sha(s.as_bytes())
}

/// Whether `dir` holds a sealed package.
pub fn is_sealed(dir: &Path) -> bool {
    dir.join(SEAL_FILE).exists()
}

/// Seal the package in `dir` with `reports` (see the module documentation).
pub fn seal(dir: &Path, p: &Project, reports: &[&Report]) -> Result<Seal, String> {
    let problems = verify_package_for(dir, p)?;
    if !problems.is_empty() {
        return Err(format!("refusing to seal: {}", problems.join("; ")));
    }
    let c = readback::consistency(dir)?;
    if !c.problems.is_empty() {
        return Err(format!("refusing to seal: {}", c.problems.join("; ")));
    }
    let input = project_hash(p);
    if reports.is_empty() {
        return Err("refusing to seal: no check reports supplied".into());
    }
    for r in reports {
        if r.revision != p.revision || r.input_sha256 != input {
            return Err(format!(
                "refusing to seal: the {} report is for revision {}, not this design at revision {}",
                r.check, r.revision, p.revision
            ));
        }
    }
    let manifest_bytes = std::fs::read(dir.join("manifest.json")).map_err(|e| e.to_string())?;
    let m: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|e| e.to_string())?;
    let mut files: Vec<SealedFile> = m
        .files
        .iter()
        .map(|f| SealedFile {
            name: f.name.clone(),
            sha256: f.sha256.clone(),
        })
        .collect();
    let mut evidence = vec![];
    for r in reports {
        let name = format!("{EVIDENCE_DIR}/{}.json", r.check);
        let json = serde_json::to_string_pretty(r).map_err(|e| e.to_string())?;
        files.push(SealedFile {
            name: name.clone(),
            sha256: sha(json.as_bytes()),
        });
        evidence.push((name, json));
    }
    let manifest_sha256 = sha(&manifest_bytes);
    let s = Seal {
        project_id: p.id.clone(),
        revision: p.revision,
        input_sha256: input,
        package_status: m.status,
        root_sha256: root(&manifest_sha256, &files),
        manifest_sha256,
        files,
        generator: format!("eak-manufacturing {}", env!("CARGO_PKG_VERSION")),
        statement: "EAK sealed this package and the check reports its gates used; the seal proves the files are unchanged, not that the design is correct, and no person has approved it".into(),
    };
    if is_sealed(dir) {
        let old: Seal =
            serde_json::from_slice(&std::fs::read(dir.join(SEAL_FILE)).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if old.root_sha256 == s.root_sha256 {
            return Ok(old);
        }
        return Err("refusing to seal: this folder is already sealed with other content; a sealed package is never rewritten, export a new revision instead".into());
    }
    std::fs::create_dir_all(dir.join(EVIDENCE_DIR)).map_err(|e| e.to_string())?;
    for (name, json) in &evidence {
        eak_runtime::store::atomic_write(&dir.join(name), json.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    eak_runtime::store::atomic_write(&dir.join(SEAL_FILE), json.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(s)
}

/// Problems of the sealed package in `dir`, recomputed from the bytes on disk (empty when every
/// file, the manifest and the root digest still match the seal).
pub fn verify_sealed(dir: &Path) -> Result<Vec<String>, String> {
    let s: Seal = serde_json::from_slice(
        &std::fs::read(dir.join(SEAL_FILE)).map_err(|e| format!("{SEAL_FILE}: {e}"))?,
    )
    .map_err(|e| e.to_string())?;
    let mut problems = vec![];
    match std::fs::read(dir.join("manifest.json")) {
        Ok(b) if sha(&b) == s.manifest_sha256 => {}
        Ok(_) => problems.push("manifest.json changed after sealing".into()),
        Err(e) => problems.push(format!("manifest.json: {e}")),
    }
    for f in &s.files {
        match std::fs::read(dir.join(&f.name)) {
            Ok(b) if sha(&b) == f.sha256 => {}
            Ok(_) => problems.push(format!("{} changed after sealing", f.name)),
            Err(e) => problems.push(format!("{}: {e}", f.name)),
        }
    }
    if root(&s.manifest_sha256, &s.files) != s.root_sha256 {
        problems.push("the seal's root digest does not match its own entries".into());
    }
    Ok(problems)
}
