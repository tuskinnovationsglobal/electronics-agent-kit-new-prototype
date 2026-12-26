//! DRC-046: silkscreen text a person needs at a connector: what its terminals are, and a warning
//! where they carry a hazardous voltage.

use crate::report::{finding, rule, Finding, RuleInfo, Severity::Warning};
use eak_core::geom::{mm, to_mm};
use eak_core::{FootprintInstance, PadKind, Point, Project, Rect, Side};
use eak_engineering::placement_intel::{classify, Role};
use eak_engineering::power::net_voltage;
use eak_engineering::silk;

pub(crate) const RULE: &str = "DRC-046";

/// Limit of a hazardous DC voltage in common safety practice.
const HAZARD_V: f64 = 60.0;
const LABEL_MM: f64 = 5.0;
const HAZARD_MM: f64 = 10.0;
const WORDS: [&str; 6] = [
    "DANGER",
    "WARNING",
    "CAUTION",
    "HAZARD",
    "HIGH VOLTAGE",
    "MAINS",
];
/// Connectors whose plug and contacts are fixed by a standard: nobody wires them by the legend.
const KEYED: [&str; 14] = [
    "USB", "HDMI", "RJ45", "RJ11", "MICROSD", "MICRO_SD", "SD_CARD", "SIM", "FPC", "FFC", "U.FL",
    "SMA", "M.2", "SWD",
];

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Connector and hazard marking",
        format!(
            "silkscreen text within {LABEL_MM} mm of every connector that is wired by hand, and a voltage of {HAZARD_V} V or more or one of {} within {HAZARD_MM} mm of a connector with a net declared above {HAZARD_V} V",
            WORDS.join(", ")
        ),
        "EAK default (unverified; safety standards ask for more than this)",
    )
}

pub(crate) fn limitation() -> String {
    format!("{RULE} looks for any text near a connector, not whether it names the right terminals. Designators and pin-1 dots do not count (DRC-038 checks those). Connectors with a standard plug (USB, HDMI, RJ45, card sockets, FPC, coaxial, SWD) need no terminal text")
}

/// Whether `text` warns of a voltage: a hazard word, or a figure such as `230V` or `400 VAC`.
fn warns(text: &str) -> bool {
    let t = text.to_ascii_uppercase();
    if WORDS.iter().any(|w| t.contains(w)) {
        return true;
    }
    let chars: Vec<char> = t.chars().collect();
    (0..chars.len()).any(|i| {
        let before = &chars[..i];
        let digits = before.iter().rev().skip_while(|c| **c == ' ');
        let digits = digits.take_while(|c| c.is_ascii_digit() || **c == '.');
        let number: Vec<char> = digits.copied().collect();
        let number: String = number.into_iter().rev().collect();
        chars[i] == 'V' && number.parse::<f64>().is_ok_and(|v| v >= HAZARD_V)
    })
}

fn apart(a: &Rect, b: &Rect) -> f64 {
    let dx = (a.min.x - b.max.x).max(b.min.x - a.max.x).max(0) as f64;
    let dy = (a.min.y - b.max.y).max(b.min.y - a.max.y).max(0) as f64;
    dx.hypot(dy)
}

/// Findings, and the connectors with a net of unknown voltage.
pub(crate) fn check(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let texts: Vec<(Side, Rect, &str)> = p
        .pcb
        .texts
        .values()
        .filter_map(|t| {
            let side = t.layer.silk_side()?;
            let ink = silk::text_ink(t, side);
            let ends: Vec<Point> = ink.iter().flat_map(|s| [s.a, s.b]).collect();
            Some((side, Rect::from_points(&ends)?, t.text.as_str()))
        })
        .collect();
    let mut bare: Vec<&FootprintInstance> = vec![];
    let mut unknown = vec![];
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        if classify(&fp.refdes, Some(def)) != Role::Connector {
            continue;
        }
        let half = (
            def.footprint.courtyard_half_w,
            def.footprint.courtyard_half_h,
        );
        let (w, h) = fp.rotation.apply_size(half.0 * 2, half.1 * 2);
        let body = Rect::centered(fp.position, w, h);
        // A through-hole connector can be wired from either side.
        let tht = def
            .footprint
            .pads
            .iter()
            .any(|x| x.kind == PadKind::Tht && x.plated);
        let near = |reach: f64| {
            let side = move |s: Side| tht || s == fp.side;
            texts
                .iter()
                .filter(move |(s, r, _)| side(*s) && apart(&body, r) <= mm(reach) as f64)
        };
        let name = format!("{} {}", def.id, def.footprint.name).to_ascii_uppercase();
        if near(LABEL_MM).next().is_none() && !KEYED.iter().any(|k| name.contains(k)) {
            bare.push(fp);
        }
        let mut worst: Option<(&str, f64)> = None;
        for net in fp.pad_nets.values().filter(|n| !n.is_empty()) {
            match net_voltage(&p.constraints, net) {
                Some(v) if v.abs() > worst.map_or(HAZARD_V, |x| x.1) => {
                    worst = Some((net.as_str(), v.abs()));
                }
                Some(_) => {}
                None => unknown.push(format!("{} {net}", fp.refdes)),
            }
        }
        let Some((net, volts)) = worst.filter(|_| !near(HAZARD_MM).any(|t| warns(t.2))) else {
            continue;
        };
        f.push(
            finding(
                RULE,
                Warning,
                format!(
                    "{} carries {net} at {volts} V and no silkscreen text within {HAZARD_MM} mm warns of it",
                    fp.refdes
                ),
                vec![fp.id.clone()],
                Some(fp.position),
            )
            .key("hazard")
            .fix(format!(
                "Print a warning such as \"DANGER {volts} V\" beside {} with AddPcbText on the silkscreen, near ({:.1}, {:.1}) mm.",
                fp.refdes,
                to_mm(body.center().x),
                to_mm(body.max.y)
            )),
        );
    }
    if !bare.is_empty() {
        let names: Vec<&str> = bare.iter().map(|x| x.refdes.as_str()).collect();
        f.push(
            finding(
                RULE,
                Warning,
                format!(
                    "{} connector(s) have no silkscreen text that says what the terminals are: {}",
                    bare.len(),
                    names.join(", ")
                ),
                bare.iter().map(|x| x.id.clone()).collect(),
                Some(bare[0].position),
            )
            .key("terminals")
            .fix(format!(
                "Print the net or function of each terminal within {LABEL_MM} mm of the connector with AddPcbText on the silkscreen, for example \"+24V GND\"."
            )),
        );
    }
    unknown.sort();
    unknown.dedup();
    (!unknown.is_empty()).then(|| {
        format!(
            "no declared voltage (SetNetVoltage) at connectors, so hazard marking is not judged for: {}",
            unknown.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::warns;

    #[test]
    fn a_hazard_is_a_word_or_a_high_voltage() {
        for yes in ["DANGER", "High voltage", "230V AC", "MAX 250 VAC", "400V"] {
            assert!(warns(yes), "{yes}");
        }
        for no in ["24V", "VIN", "5V 250MA", "J1", "V"] {
            assert!(!warns(no), "{no}");
        }
    }
}
