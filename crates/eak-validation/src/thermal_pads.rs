//! DRC-042: vias under the exposed pads of parts that dissipate more than 1 W.

use crate::plane_return::Taps;
use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::Error};
use eak_core::geom::{mm, to_mm};
use eak_core::{ComponentDef, FootprintInstance, Project};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{distance, ItemKind};
use eak_engineering::placement_intel::is_regulator;
use eak_engineering::via_in_pad::{smd_pads, PadUse, SmdPad};
use std::collections::BTreeMap;

pub(crate) const RULE: &str = "DRC-042";

const FROM_W: f64 = 1.0;
const MIN_VIAS: usize = 4;
const BESIDE_MM: f64 = 0.5;
/// Library rating (°C/W) that declares a heatsink on the part.
const HEATSINK_RATING: &str = "heatsink_thermal_resistance";

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Thermal vias of exposed pads",
        format!(
            "a part with a declared dissipation above {FROM_W} W has at least {MIN_VIAS} vias of the pad's net in or within {BESIDE_MM} mm of each exposed pad, joined to copper on another layer, or a rating {HEATSINK_RATING}. A regulator or transistor with fewer vias and no declared dissipation is UNKNOWN"
        ),
        "EAK default (common practice; unverified)",
    )
}

pub(crate) fn limitation() -> String {
    format!("{RULE} counts vias and does not compute a junction temperature (ERC-025 does). An exposed pad is a surface-mount pad at least 2 mm wide both ways, or 1 mm wide at the centre of its part. Whether a declared heatsink is large enough is not checked")
}

fn is_transistor(fp: &FootprintInstance, def: &ComponentDef) -> bool {
    let category = def.category.to_ascii_lowercase();
    let named = ["transistor", "mosfet", "igbt"]
        .iter()
        .any(|k| category.contains(k));
    let digits = fp.refdes.strip_prefix('Q');
    named || digits.is_some_and(|d| d.starts_with(|c: char| c.is_ascii_digit()))
}

/// Findings, and the parts whose thermal path could not be judged.
pub(crate) fn check(
    p: &Project,
    geo: &BoardGeometry,
    taps: &Taps,
    f: &mut Vec<Finding>,
) -> Option<String> {
    let mut exposed: BTreeMap<String, Vec<SmdPad>> = BTreeMap::new();
    for pad in smd_pads(p, &geo.copper) {
        if pad.usage == PadUse::Thermal {
            exposed
                .entry(pad.footprint().clone())
                .or_default()
                .push(pad);
        }
    }
    let (mut undeclared, mut no_pad) = (vec![], vec![]);
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let watts = p.constraints.part_dissipation_w.get(&fp.refdes).copied();
        let hot = watts.is_some_and(|w| w > FROM_W);
        let suspect = watts.is_none() && (is_regulator(def) || is_transistor(fp, def));
        if !(hot || suspect) || def.ratings.iter().any(|r| r.name == HEATSINK_RATING) {
            continue;
        }
        let Some(pads) = exposed.get(&fp.id) else {
            if hot {
                no_pad.push(fp.refdes.clone());
            }
            continue;
        };
        for pad in pads {
            let it = pad.item;
            let vias = geo.copper.iter().filter(|i| {
                i.kind == ItemKind::Via
                    && i.layer == it.layer
                    && !it.net.is_empty()
                    && i.net == it.net
                    && distance(&i.shape, &it.shape) <= mm(BESIDE_MM) as f64
                    && taps.leaves(i)
            });
            let n = vias.count();
            if n >= MIN_VIAS {
                continue;
            }
            let Some(w) = watts else {
                undeclared.push(format!("{}.{} ({n} vias)", fp.refdes, it.sub));
                continue;
            };
            let at = it.shape.bbox().center();
            let net = if it.net.is_empty() { "no net" } else { &it.net };
            f.push(
                finding(
                    RULE,
                    Error,
                    format!(
                        "{}.{} ({net}) has {n} thermal vias to another layer for the {w} W of {}; {MIN_VIAS} are needed in or within {BESIDE_MM} mm of the pad",
                        fp.refdes, it.sub, fp.refdes
                    ),
                    vec![fp.id.clone()],
                    Some(at),
                )
                .key(&format!("pad {}", it.sub))
                .measured(n as f64, "vias")
                .required(Bound::Min, MIN_VIAS as f64, "vias")
                .fix(format!(
                    "Add {} or more {net} vias in the pad at ({:.2}, {:.2}) mm (AddVia, or StitchZones) and a {net} pour under it on another layer (AddZone). For a part with a heatsink, state {HEATSINK_RATING} in °C/W as a rating of the part (UpsertComponentDefinition).",
                    MIN_VIAS - n,
                    to_mm(at.x),
                    to_mm(at.y)
                )),
            );
        }
    }
    let mut why = vec![];
    if !undeclared.is_empty() {
        why.push(format!(
            "dissipation not declared (SetEngineeringInputs part_dissipation_w) and fewer than {MIN_VIAS} thermal vias: {}",
            undeclared.join(", ")
        ));
    }
    if !no_pad.is_empty() {
        why.push(format!(
            "more than {FROM_W} W without an exposed surface-mount pad, so the way of the heat is not known: {}",
            no_pad.join(", ")
        ));
    }
    (!why.is_empty()).then(|| why.join("; "))
}
