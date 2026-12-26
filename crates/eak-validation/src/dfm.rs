//! Design-for-manufacture check of the board against a fabrication profile (a fabricator's
//! published capabilities, kept as a data file with its source URL, or EAK's own multilayer
//! defaults, labelled as such). DFM complements DRC:
//! DRC enforces the project's own rules, DFM asks whether the board and those rules fit what
//! the chosen fabricator can build. Profile values are unverified transcriptions.

use crate::holes;
use crate::report::{finding, rule, Finding, Report, Severity::*};
use crate::state::CheckState;
use eak_core::geom::to_mm;
use eak_core::{Nm, PadKind, Project, Rect, Side};
use eak_engineering::silk;
use serde::{Deserialize, Serialize};

/// A fabricator's capabilities; lengths in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FabProfile {
    pub id: String,
    pub name: String,
    pub source_url: String,
    pub retrieved: String,
    pub verified: bool,
    pub note: String,
    pub min_layers: usize,
    pub max_layers: usize,
    pub min_track_width_mm: f64,
    pub min_clearance_mm: f64,
    pub min_drill_mm: f64,
    pub max_drill_mm: f64,
    /// Narrowest plated and non-plated slots the fabricator routes; absent = not stated, so slot
    /// widths are only held to the drill range.
    #[serde(default)]
    pub min_plated_slot_width_mm: Option<f64>,
    #[serde(default)]
    pub min_npth_slot_width_mm: Option<f64>,
    pub min_via_annular_ring_mm: f64,
    pub min_pth_annular_ring_mm: f64,
    pub min_hole_to_hole_mm: f64,
    pub min_copper_to_edge_mm: f64,
    pub min_board_mm: f64,
    /// Largest board, as (short side, long side).
    pub max_board_mm: (f64, f64),
    pub min_thickness_mm: f64,
    pub max_thickness_mm: f64,
    pub min_silk_line_mm: f64,
    pub min_silk_text_height_mm: f64,
}

impl FabProfile {
    /// Loader check (ADR-0093): empty when the profile can be checked against. Refuses a
    /// profile without identity or source, a non-positive or non-finite limit, and a minimum
    /// above its maximum.
    pub fn problems(&self) -> Vec<String> {
        let mut found = vec![];
        for (name, v) in [
            ("id", &self.id),
            ("name", &self.name),
            ("source_url", &self.source_url),
            ("retrieved", &self.retrieved),
        ] {
            if v.trim().is_empty() {
                found.push(format!("{name} is empty"));
            }
        }
        let limits = [
            ("min_track_width_mm", self.min_track_width_mm),
            ("min_clearance_mm", self.min_clearance_mm),
            ("min_drill_mm", self.min_drill_mm),
            ("max_drill_mm", self.max_drill_mm),
            ("min_via_annular_ring_mm", self.min_via_annular_ring_mm),
            ("min_pth_annular_ring_mm", self.min_pth_annular_ring_mm),
            ("min_hole_to_hole_mm", self.min_hole_to_hole_mm),
            ("min_copper_to_edge_mm", self.min_copper_to_edge_mm),
            ("min_board_mm", self.min_board_mm),
            ("max_board_mm short side", self.max_board_mm.0),
            ("max_board_mm long side", self.max_board_mm.1),
            ("min_thickness_mm", self.min_thickness_mm),
            ("max_thickness_mm", self.max_thickness_mm),
            ("min_silk_line_mm", self.min_silk_line_mm),
            ("min_silk_text_height_mm", self.min_silk_text_height_mm),
        ];
        // Optional limits count only when the profile states them.
        let slots = [
            ("min_plated_slot_width_mm", self.min_plated_slot_width_mm),
            ("min_npth_slot_width_mm", self.min_npth_slot_width_mm),
        ];
        let stated = slots.into_iter().filter_map(|(n, v)| Some((n, v?)));
        for (name, v) in limits.into_iter().chain(stated) {
            if !(v.is_finite() && v > 0.0) {
                found.push(format!("{name} must be a positive number"));
            }
        }
        let order = [
            ("layers", self.min_layers as f64, self.max_layers as f64),
            ("drill", self.min_drill_mm, self.max_drill_mm),
            ("thickness", self.min_thickness_mm, self.max_thickness_mm),
            ("board size", self.min_board_mm, self.max_board_mm.0),
            ("board sides", self.max_board_mm.0, self.max_board_mm.1),
        ];
        for (name, lo, hi) in order {
            if lo > hi {
                found.push(format!("{name}: minimum {lo} is above maximum {hi}"));
            }
        }
        if self.min_layers == 0 {
            found.push("min_layers must be at least 1".into());
        }
        found
    }

    /// SHA-256 of the profile as serialized: names the exact limits a DFM report used.
    pub fn sha256(&self) -> String {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        format!("{:x}", Sha256::digest(&bytes))
    }
}

/// Fabricator standard 1-2 layer capabilities (`data/fab-fabricator-standard.json`).
pub fn fabricator_standard() -> FabProfile {
    serde_json::from_str(include_str!("../data/fab-fabricator-standard.json"))
        .expect("built-in fabrication profile is valid JSON")
}

/// EAK's default limits for 3-6 layer boards (`data/fab-eak-multilayer.json`): common practice,
/// not the figures of any fabricator.
pub fn eak_multilayer() -> FabProfile {
    serde_json::from_str(include_str!("../data/fab-eak-multilayer.json"))
        .expect("built-in fabrication profile is valid JSON")
}

/// EAK's default limits for 7-16 layer boards (`data/fab-eak-high-layer.json`): common practice,
/// not the figures of any fabricator.
pub fn eak_high_layer() -> FabProfile {
    serde_json::from_str(include_str!("../data/fab-eak-high-layer.json"))
        .expect("built-in fabrication profile is valid JSON")
}

/// Narrowest track and gap (mm) etched in copper of this weight, whatever the profile says for
/// 1 oz: thick copper is undercut. EAK defaults from common practice.
fn etch_limit_mm(oz: f64) -> f64 {
    match oz {
        oz if oz > 2.5 => 0.3,
        oz if oz > 1.5 => 0.2,
        _ => 0.0,
    }
}

/// The built-in profile for the board's layer count, used when nobody named one. A board with
/// more layers than any profile covers fails DFM-008.
pub fn default_profile(p: &Project) -> FabProfile {
    match p.pcb.board.stackup.layers.len() {
        0..=2 => fabricator_standard(),
        3..=6 => eak_multilayer(),
        _ => eak_high_layer(),
    }
}

/// The profile's slot widths in words.
fn slot_limits(fab: &FabProfile) -> String {
    let one = |what: &str, v: Option<f64>| match v {
        Some(v) => format!("{what} ≥ {v:.3} mm"),
        None => format!("{what} not stated by the profile (held to the smallest drill)"),
    };
    format!(
        "{}, {}",
        one("plated", fab.min_plated_slot_width_mm),
        one("non-plated", fab.min_npth_slot_width_mm)
    )
}

fn nm(mm: f64) -> Nm {
    (mm * 1e6).round() as Nm
}

/// Rule-value check: a project design rule looser than the fabricator allows.
fn rule_below(f: &mut Vec<Finding>, id: &str, what: &str, project: Nm, fab_mm: f64, fix: &str) {
    if to_mm(project) + 1e-9 < fab_mm {
        f.push(
            finding(
                id,
                Error,
                format!(
                    "project {what} {:.3} mm is below the fabricator minimum {fab_mm:.3} mm",
                    to_mm(project)
                ),
                vec![],
                None,
            )
            .key(what)
            .mm_min(to_mm(project), fab_mm)
            .fix(fix.to_string()),
        );
    }
}

/// Pitch (mm) from which solder paste volume, finish flatness and camera alignment matter.
const FINE_PITCH_MM: f64 = 0.5;
const MIN_FIDUCIALS: usize = 3;
const MIN_MASK_DAM_MM: f64 = 0.1;

/// DFM-011: what an assembler needs before it can place fine-pitch parts.
fn fine_pitch(p: &Project, f: &mut Vec<Finding>) {
    for side in [Side::Top, Side::Bottom] {
        let mut parts: Vec<(String, String)> = vec![];
        let mut fiducials = 0;
        // Narrowest solder mask between two pads: width, part.
        let mut dam: Option<(f64, String, String)> = None;
        for fp in p.pcb.footprints.values().filter(|fp| fp.side == side) {
            let Some(def) = p.library.get(&fp.component_id) else {
                continue;
            };
            if def.id.to_ascii_lowercase().contains("fiducial") || fp.refdes.starts_with("FID") {
                fiducials += 1;
                continue;
            }
            let pads = &def.footprint.pads;
            let pads: Vec<_> = pads.iter().filter(|x| x.kind == PadKind::Smd).collect();
            let mut fine = false;
            for (i, a) in pads.iter().enumerate() {
                for b in &pads[i + 1..] {
                    let (dx, dy) = (a.position.x - b.position.x, a.position.y - b.position.y);
                    if a.side != b.side {
                        continue;
                    }
                    // Neighbours in one row or column.
                    if (dx != 0 && dy != 0) || to_mm(dx.abs() + dy.abs()) > FINE_PITCH_MM + 1e-6 {
                        continue;
                    }
                    fine = true;
                    let size = if dx != 0 {
                        a.size_x + b.size_x
                    } else {
                        a.size_y + b.size_y
                    };
                    let gap = to_mm(dx.abs() + dy.abs() - size / 2);
                    let open = |x: &eak_core::PadDef| {
                        x.mask_expansion.unwrap_or(p.manufacturing.mask_expansion)
                    };
                    let web = gap - to_mm(open(a) + open(b));
                    if gap > 0.0 && dam.as_ref().is_none_or(|d| web < d.0) {
                        dam = Some((web, fp.id.clone(), fp.refdes.clone()));
                    }
                }
            }
            if fine {
                parts.push((fp.id.clone(), fp.refdes.clone()));
            }
        }
        if parts.is_empty() {
            continue;
        }
        let where_ = if side == Side::Top { "top" } else { "bottom" };
        let names: Vec<&str> = parts.iter().map(|x| x.1.as_str()).collect();
        let names = names.join(", ");
        let ids: Vec<String> = parts.iter().map(|x| x.0.clone()).collect();
        let finish = p.manufacturing.surface_finish.trim();
        if finish.to_ascii_uppercase().contains("HASL") {
            let message =
                format!("{finish} finish is uneven on the fine-pitch pads of {names} ({where_})");
            f.push(
                finding("DFM-011", Warning, message, ids.clone(), None)
                    .key(&format!("finish:{where_}"))
                    .fix("Order a flat finish such as ENIG: SetManufacturing surface_finish."),
            );
        }
        if fiducials < MIN_FIDUCIALS {
            let message = format!(
                "{fiducials} fiducial(s) on the {where_} side, which carries the fine-pitch part(s) {names}: placement needs {MIN_FIDUCIALS}"
            );
            f.push(
                finding("DFM-011", Warning, message, ids, None)
                    .key(&format!("fiducials:{where_}"))
                    .fix("Add three Fiducial_1.0mm parts near three corners of that side, not in one line."),
            );
        }
        if let Some((web, id, refdes)) = dam.filter(|d| d.0 + 1e-6 < MIN_MASK_DAM_MM) {
            let message = format!(
                "{:.3} mm of solder mask between the pads of {refdes} is too narrow to be made: solder can bridge them",
                web.max(0.0)
            );
            f.push(
                finding("DFM-011", Warning, message, vec![id], None)
                    .key(&format!("dam:{where_}"))
                    .mm_min(web.max(0.0), MIN_MASK_DAM_MM)
                    .fix("Reduce the mask expansion (SetManufacturing mask_expansion), or narrow the pads of the footprint."),
            );
        }
    }
}

pub fn run(p: &Project, fab: &FabProfile) -> Report {
    crate::memo::report("dfm", &fab.sha256(), p, || evaluate(p, fab))
}

fn evaluate(p: &Project, fab: &FabProfile) -> Report {
    let c = &p.constraints;
    let mut f: Vec<Finding> = Vec::new();

    // DFM-001: track widths as drawn.
    for t in p.pcb.tracks.values() {
        let oz = p.pcb.board.stackup.copper_oz(t.layer).unwrap_or(1.0);
        let least = fab.min_track_width_mm.max(etch_limit_mm(oz));
        if to_mm(t.width) + 1e-9 < least {
            f.push(
                finding(
                    "DFM-001",
                    Error,
                    format!(
                        "track {} is {:.3} mm wide; {} minimum is {least:.3} mm in {oz} oz copper",
                        t.id,
                        to_mm(t.width),
                        fab.name,
                    ),
                    vec![t.id.clone()],
                    Some(t.a),
                )
                .mm_min(to_mm(t.width), least)
                .fix(format!("Widen track {} to at least {least:.3} mm.", t.id)),
            );
        }
    }
    // DFM-002: clearance rules (DRC enforces geometry against these rules).
    let copper = p.pcb.board.stackup.layers.iter().map(|l| l.copper_oz);
    let least_gap = fab
        .min_clearance_mm
        .max(etch_limit_mm(copper.fold(0.0, f64::max)));
    rule_below(
        &mut f,
        "DFM-002",
        "minimum clearance",
        c.min_clearance,
        least_gap,
        "Raise the project minimum clearance to the fabricator minimum and re-run DRC.",
    );
    for nc in std::iter::once(&c.default_class).chain(&c.net_classes) {
        rule_below(
            &mut f,
            "DFM-002",
            &format!("net class {} clearance", nc.name),
            nc.clearance,
            least_gap,
            "Raise the net class clearance to the fabricator minimum and re-run DRC.",
        );
    }
    // DFM-003: drill sizes.
    for h in holes::holes(p) {
        let d = to_mm(h.drill);
        if h.is_slot() {
            let slot_min = if h.plated {
                fab.min_plated_slot_width_mm
            } else {
                fab.min_npth_slot_width_mm
            };
            let min = slot_min.unwrap_or(fab.min_drill_mm);
            if d + 1e-9 < min {
                f.push(
                    finding(
                        "DFM-003",
                        Error,
                        format!(
                            "slot of {} is {d:.3} mm wide; {} routes slots from {min:.3} mm",
                            h.label, fab.name
                        ),
                        vec![h.object_id.clone()],
                        Some(h.center),
                    )
                    .key(&h.label)
                    .mm_min(d, min)
                    .fix(format!(
                        "Use a footprint whose slot {} is at least {min:.3} mm wide.",
                        h.label
                    )),
                );
            }
            continue;
        }
        let (bad, bound, limit) = if d + 1e-9 < fab.min_drill_mm {
            (true, crate::Bound::Min, fab.min_drill_mm)
        } else if d > fab.max_drill_mm + 1e-9 {
            (true, crate::Bound::Max, fab.max_drill_mm)
        } else {
            (false, crate::Bound::Min, 0.0)
        };
        if bad {
            f.push(
                finding(
                    "DFM-003",
                    Error,
                    format!(
                        "hole of {} is {d:.3} mm; {} drills {:.3}-{:.3} mm",
                        h.label, fab.name, fab.min_drill_mm, fab.max_drill_mm
                    ),
                    vec![h.object_id.clone()],
                    Some(h.center),
                )
                .key(&h.label)
                .measured(d, "mm")
                .required(bound, limit, "mm")
                .fix(format!(
                    "Change the drill of {} to between {:.3} and {:.3} mm (or route a slot/cut-out for larger holes).",
                    h.label, fab.min_drill_mm, fab.max_drill_mm
                )),
            );
        }
    }
    // DFM-004: annular rings of vias and plated pads.
    let mut rings: Vec<(String, String, eak_core::Point, Nm, f64)> = p
        .pcb
        .vias
        .values()
        .map(|v| {
            (
                v.id.clone(),
                format!("via {}", v.id),
                v.position,
                (v.diameter - v.drill) / 2,
                fab.min_via_annular_ring_mm,
            )
        })
        .collect();
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        for pad in def.footprint.pads.iter().filter(|p| p.kind == PadKind::Tht) {
            let Some(ring) = pad.annular_ring() else {
                continue;
            };
            rings.push((
                fp.id.clone(),
                format!("{}.{}", fp.refdes, pad.number),
                p.pad_position(fp, pad),
                ring,
                fab.min_pth_annular_ring_mm,
            ));
        }
    }
    for (id, label, at, ring, min) in rings {
        if to_mm(ring) + 1e-9 < min {
            f.push(
                finding(
                    "DFM-004",
                    Error,
                    format!(
                        "annular ring of {label} is {:.3} mm; {} minimum is {min:.3} mm",
                        to_mm(ring),
                        fab.name
                    ),
                    vec![id],
                    Some(at),
                )
                .key(&label)
                .mm_min(to_mm(ring), min)
                .fix(format!(
                    "Grow the copper diameter of {label} or reduce its drill to leave a {min:.3} mm ring."
                )),
            );
        }
    }
    // DFM-005: hole-to-hole spacing.
    f.extend(holes::hole_to_hole(
        &holes::holes(p),
        nm(fab.min_hole_to_hole_mm),
        "DFM-005",
        &fab.name,
    ));
    // DFM-006: copper-to-edge rule (DRC-005 enforces geometry against it).
    rule_below(
        &mut f,
        "DFM-006",
        "board edge clearance",
        c.board_edge_clearance,
        fab.min_copper_to_edge_mm,
        "Raise the project board-edge clearance to the fabricator minimum and re-run DRC.",
    );
    // DFM-007: board size.
    match Rect::from_points(&p.pcb.board.outline).filter(|_| p.pcb.board.outline.len() >= 3) {
        None => f.push(
            finding(
                "DFM-007",
                Error,
                "board size cannot be checked: no board outline",
                vec![],
                None,
            )
            .fix("Draw the board outline."),
        ),
        Some(r) => {
            let (w, h) = (to_mm(r.max.x - r.min.x), to_mm(r.max.y - r.min.y));
            let (short, long) = (w.min(h), w.max(h));
            if short + 1e-9 < fab.min_board_mm
                || short > fab.max_board_mm.0 + 1e-9
                || long > fab.max_board_mm.1 + 1e-9
            {
                f.push(
                    finding(
                        "DFM-007",
                        Error,
                        format!(
                            "board is {w:.2} x {h:.2} mm; {} builds {:.1} mm to {:.0} x {:.0} mm",
                            fab.name, fab.min_board_mm, fab.max_board_mm.0, fab.max_board_mm.1
                        ),
                        vec![],
                        None,
                    )
                    .fix("Resize the board outline, or panelise small boards."),
                );
            }
        }
    }
    // DFM-008: layer count.
    let layers = p.pcb.board.stackup.layers.len();
    if layers < fab.min_layers || layers > fab.max_layers {
        f.push(
            finding(
                "DFM-008",
                Error,
                format!(
                    "board has {layers} copper layers; {} profile covers {}-{}",
                    fab.name, fab.min_layers, fab.max_layers
                ),
                vec![],
                None,
            )
            .measured(layers as f64, "layers")
            .required(crate::Bound::Max, fab.max_layers as f64, "layers")
            .fix("Choose a fabrication profile for this layer count, or change the stackup."),
        );
    }
    // DFM-009: finished thickness.
    let t = to_mm(p.pcb.board.stackup.board_thickness);
    if t + 1e-9 < fab.min_thickness_mm || t > fab.max_thickness_mm + 1e-9 {
        f.push(
            finding(
                "DFM-009",
                Error,
                format!(
                    "board thickness {t:.2} mm is outside {} range {:.1}-{:.1} mm",
                    fab.name, fab.min_thickness_mm, fab.max_thickness_mm
                ),
                vec![],
                None,
            )
            .measured(t, "mm")
            .fix("Set a board thickness the fabricator offers in the stackup."),
        );
    }
    fine_pitch(p, &mut f);
    crate::test_access::check(p, &mut f);
    // DFM-010: generated legend line width and text height.
    rule_below(
        &mut f,
        "DFM-010",
        "silkscreen line width",
        silk::LINE_WIDTH,
        fab.min_silk_line_mm,
        "Legend strokes are generated at a fixed width; this profile needs wider strokes.",
    );
    rule_below(
        &mut f,
        "DFM-010",
        "silkscreen text height",
        silk::TEXT_HEIGHT,
        fab.min_silk_text_height_mm,
        "Legend text is generated at a fixed height; this profile needs taller text.",
    );
    // Designators in tight places are smaller; a small one is a legibility risk, not a stop.
    let small: Vec<_> = [Side::Top, Side::Bottom]
        .iter()
        .flat_map(|side| silk::labels(p, *side).placed)
        .filter(|l| l.height < silk::TEXT_HEIGHT)
        .collect();
    if let Some(l) = small.first() {
        if to_mm(l.height) + 1e-9 < fab.min_silk_text_height_mm {
            f.push(
                finding(
                    "DFM-010",
                    Warning,
                    format!(
                        "{} reference designator(s) had to shrink to {:.3} mm, below the fabricator minimum {:.3} mm; they may print illegibly",
                        small.len(),
                        to_mm(l.height),
                        fab.min_silk_text_height_mm
                    ),
                    small.iter().map(|l| l.footprint_id.clone()).collect(),
                    Some(l.at),
                )
                .key("designator height")
                .mm_min(to_mm(l.height), fab.min_silk_text_height_mm)
                .fix("Give these parts more room so their designators fit at full height."),
            );
        }
    }

    let src = format!(
        "{} ({}; retrieved {}; verified = {})",
        fab.name, fab.source_url, fab.retrieved, fab.verified
    );
    let rules = vec![
        rule(
            "DFM-001",
            "Track width vs fabricator",
            format!("≥ {:.3} mm", fab.min_track_width_mm),
            &src,
        ),
        rule(
            "DFM-002",
            "Clearance rules vs fabricator",
            format!(
                "project and net-class clearance ≥ {:.3} mm",
                fab.min_clearance_mm
            ),
            &src,
        ),
        rule(
            "DFM-003",
            "Drill range and slot width",
            format!(
                "{:.3}-{:.3} mm; slot width: {}",
                fab.min_drill_mm,
                fab.max_drill_mm,
                slot_limits(fab)
            ),
            &src,
        ),
        rule(
            "DFM-004",
            "Annular ring",
            format!(
                "via ≥ {:.3} mm, plated pad ≥ {:.3} mm",
                fab.min_via_annular_ring_mm, fab.min_pth_annular_ring_mm
            ),
            &src,
        ),
        rule(
            "DFM-005",
            "Hole-to-hole spacing",
            format!("≥ {:.3} mm", fab.min_hole_to_hole_mm),
            &src,
        ),
        rule(
            "DFM-006",
            "Copper-to-edge rule vs fabricator",
            format!("≥ {:.3} mm", fab.min_copper_to_edge_mm),
            &src,
        ),
        rule(
            "DFM-007",
            "Board size",
            format!(
                "{:.1} mm to {:.0} x {:.0} mm",
                fab.min_board_mm, fab.max_board_mm.0, fab.max_board_mm.1
            ),
            &src,
        ),
        rule(
            "DFM-008",
            "Layer count",
            format!("{}-{}", fab.min_layers, fab.max_layers),
            &src,
        ),
        rule(
            "DFM-009",
            "Board thickness",
            format!("{:.1}-{:.1} mm", fab.min_thickness_mm, fab.max_thickness_mm),
            &src,
        ),
        rule(
            "DFM-010",
            "Silkscreen line width and text height",
            format!(
                "line ≥ {:.3} mm, text ≥ {:.1} mm",
                fab.min_silk_line_mm, fab.min_silk_text_height_mm
            ),
            &src,
        ),
        rule(
            "DFM-011",
            "Assembly of fine-pitch parts",
            format!(
                "with surface-mount pads at {FINE_PITCH_MM} mm pitch or less: a flat finish (not HASL), at least {MIN_FIDUCIALS} fiducials on that side, and at least {MIN_MASK_DAM_MM} mm of solder mask between the pads"
            ),
            "EAK default (common assembly practice; unverified)",
        ),
        crate::test_access::rule_info(),
    ];
    let not_implemented = vec![
        "Copper-to-copper gaps measured against the fabricator minimum (only the project rule is compared; DRC-002 measures geometry against the project rule)".into(),
        "Acid traps, copper slivers and starved thermals".into(),
        "Mask-to-pad registration, and solder-mask dams between pads of more than 0.5 mm pitch".into(),
        "Paste aperture ratios and stencil checks".into(),
        "Panelisation, V-score and castellated-hole rules".into(),
        "Controlled-impedance stackup matching".into(),
        "Assembly DFM (component spacing for pick-and-place, tooling holes)".into(),
    ];
    let mut limitations = vec![
        format!("Fabrication profile: {}. {}", src, fab.note),
        "A clean DFM report does not replace the fabricator's own DFM review of the generated files".into(),
        format!("Fabrication profile {} sha256 {}", fab.id, fab.sha256()),
    ];
    limitations.extend(crate::test_access::limitations(p));
    let mut report = Report::new("DFM", p, rules, f, not_implemented, limitations);
    // A malformed profile checks nothing: every rule is UNKNOWN, never a pass (ADR-0093).
    let problems = fab.problems();
    if !problems.is_empty() {
        let why = format!(
            "fabrication profile {} is not usable: {}",
            fab.id,
            problems.join("; ")
        );
        let ids: Vec<String> = report.rules.iter().map(|r| r.id.clone()).collect();
        for id in ids {
            report = report.degrade(&id, CheckState::Unknown, &why);
        }
    }
    report
}
