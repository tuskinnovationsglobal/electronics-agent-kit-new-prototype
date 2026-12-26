//! DFM-012: a place to put a probe on every supply rail and every bus or programming net.

use crate::report::{finding, rule, Finding, RuleInfo, Severity::Warning};
use eak_core::geom::{mm, to_mm};
use eak_core::{PadKind, Project};
use std::collections::BTreeSet;

pub(crate) const RULE: &str = "DFM-012";

const MIN_PAD_MM: f64 = 1.0;
/// Project property with the nets a person decided to leave without access, separated by commas.
const WAIVED: &str = "check.test_access_waived";
/// Words in the names of bus, reset and programming nets.
const BUS: [&str; 30] = [
    "SDA", "SCL", "MOSI", "MISO", "SCK", "SCLK", "COPI", "CIPO", "SWDIO", "SWCLK", "SWO", "TCK",
    "TMS", "TDI", "TDO", "TRST", "NRST", "RESET", "RST", "BOOT", "BOOT0", "UPDI", "TX", "RX",
    "TXD", "RXD", "CANH", "CANL", "RS485", "UART",
];

pub(crate) fn rule_info() -> RuleInfo {
    rule(
        RULE,
        "Test access",
        format!(
            "every supply rail and every bus, reset and programming net (by the words in its name) has a test-point pad of at least {MIN_PAD_MM} mm or a plated through-hole pin; nets in the project property {WAIVED} are left out"
        ),
        "EAK default (common test practice; unverified)",
    )
}

pub(crate) fn limitations(p: &Project) -> Vec<String> {
    let mut out = vec![format!(
        "{RULE} finds bus and programming nets by their names, and does not check that a probe can reach the pad"
    )];
    if let Some(nets) = p.properties.get(WAIVED) {
        out.push(format!(
            "{RULE} was waived by the project property {WAIVED} for: {nets}"
        ));
    }
    out
}

fn is_bus(net: &str) -> bool {
    let words = net.split(|c: char| !c.is_ascii_alphanumeric());
    words.map(str::to_ascii_uppercase).any(|w| {
        let stem = w.trim_end_matches(|c: char| c.is_ascii_digit());
        BUS.contains(&w.as_str()) || BUS.contains(&stem)
    })
}

pub(crate) fn check(p: &Project, f: &mut Vec<Finding>) {
    let mut on_board: BTreeSet<&str> = BTreeSet::new();
    let mut open: BTreeSet<&str> = BTreeSet::new();
    for fp in p.pcb.footprints.values() {
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let test_point =
            def.category.eq_ignore_ascii_case("test point") || fp.refdes.starts_with("TP");
        for pad in &def.footprint.pads {
            let Some(net) = fp.pad_nets.get(&pad.number).filter(|n| !n.is_empty()) else {
                continue;
            };
            on_board.insert(net);
            let probe = match pad.kind {
                PadKind::Tht => pad.plated,
                PadKind::Smd => test_point && pad.size_x.min(pad.size_y) >= mm(MIN_PAD_MM),
            };
            if probe {
                open.insert(net);
            }
        }
    }
    let waived = p.properties.get(WAIVED).map_or("", String::as_str);
    let waived: BTreeSet<&str> = waived.split(',').map(str::trim).collect();
    let rails = crate::gates::power_nets(p);
    let shut = |net: &&str| !open.contains(*net) && !waived.contains(*net);
    let all: Vec<&str> = on_board.into_iter().filter(shut).collect();
    let (power, rest): (Vec<&str>, Vec<&str>) =
        all.into_iter().partition(|n| rails.iter().any(|r| r == n));
    let buses: Vec<&str> = rest.into_iter().filter(|n| is_bus(n)).collect();
    for (what, nets) in [
        ("supply rail", power),
        ("bus, reset or programming net", buses),
    ] {
        if nets.is_empty() {
            continue;
        }
        f.push(
            finding(
                RULE,
                Warning,
                format!(
                    "{} {what}(s) without a test pad of {MIN_PAD_MM} mm or a through-hole pin: {}",
                    nets.len(),
                    nets.join(", ")
                ),
                vec![],
                None,
            )
            .key(what)
            .fix(format!(
                "Place a test point such as TP_SMD_D{:.1} on each net (PlaceSymbol, then SyncSchematicToPcb), or list the nets a person has decided to leave out in the project property {WAIVED} (SetProjectProperty).",
                to_mm(mm(MIN_PAD_MM))
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::is_bus;

    #[test]
    fn buses_are_found_by_whole_words() {
        for yes in [
            "I2C1_SDA",
            "SPI/SCK",
            "UART_TX",
            "nets/SWDIO",
            "RX2",
            "BOOT0",
        ] {
            assert!(is_bus(yes), "{yes}");
        }
        for no in ["TXFMR", "BOOST", "GND", "SW", "LED1"] {
            assert!(!is_bus(no), "{no}");
        }
    }
}
