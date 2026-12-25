//! The documented model scope of EAK simulation (M9.1, ADR-0071): which schematic parts become
//! SPICE elements and with which model, which analyses run, and what is outside the scope. The
//! table is the exporter's own mapping (`export.rs`); docs/engineering/SIMULATION_SCOPE.md
//! describes the same scope for people.

use crate::export::{ElementKind, GENERIC_DIODE, GENERIC_LED};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ElementScope {
    pub kind: ElementKind,
    /// The reference prefix (library `refdes_prefix`, else the reference letter) that maps here.
    pub prefix: char,
    /// The SPICE model used: the instance value, or the generic model card.
    pub model: &'static str,
    pub note: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelScope {
    pub simulator: &'static str,
    pub elements: Vec<ElementScope>,
    pub analyses: Vec<&'static str>,
    pub not_supported: Vec<&'static str>,
    /// How results may be used.
    pub evidence_status: &'static str,
}

fn element(kind: ElementKind) -> ElementScope {
    // Exhaustive on purpose: a new element kind does not compile until its scope is written.
    let (prefix, model, note) = match kind {
        ElementKind::Resistor => (
            'R',
            "ideal resistor, instance value",
            "no tolerance, temperature coefficient or parasitics",
        ),
        ElementKind::Capacitor => (
            'C',
            "ideal capacitor, instance value",
            "no ESR, ESL, DC-bias derating or leakage",
        ),
        ElementKind::Inductor => (
            'L',
            "ideal inductor, instance value",
            "no DCR, saturation or core loss",
        ),
        ElementKind::Diode => (
            'D',
            GENERIC_DIODE,
            "generic model, not the manufacturer's; pin A/K, else pin 1 = anode",
        ),
        ElementKind::Led => (
            'D',
            GENERIC_LED,
            "a D part in the LED category; generic model, forward voltage approximate",
        ),
        ElementKind::VoltageSource => (
            'V',
            "independent source, instance value or run stimulus",
            "pin 1 positive",
        ),
        ElementKind::CurrentSource => (
            'I',
            "independent source, instance value or run stimulus",
            "current enters pin 1",
        ),
    };
    ElementScope {
        kind,
        prefix,
        model,
        note,
    }
}

/// The supported model scope.
pub fn scope() -> ModelScope {
    use ElementKind::*;
    ModelScope {
        simulator: "ngspice (external, optional, user-installed)",
        elements: [Resistor, Capacitor, Inductor, Diode, Led, VoltageSource, CurrentSource]
            .into_iter()
            .map(element)
            .collect(),
        analyses: vec![
            "op: DC operating point (node voltages, source currents)",
            "tran: transient with stop time and step; values at the last time point plus the waveforms",
        ],
        not_supported: vec![
            "transistors, op-amps, regulators, ICs and every part with another prefix (reported as skipped, never dropped)",
            "manufacturer SPICE or IBIS models",
            "AC, noise, distortion, sensitivity and Monte Carlo analyses",
            "PCB parasitics (trace resistance, inductance, coupling) and thermal effects",
            "mixed-signal and digital behaviour",
        ],
        evidence_status: "engineering aid computed by ngspice from generic models: never verification evidence, never a gate input, never certifies a design",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_element_kind_has_a_documented_scope() {
        let s = scope();
        assert_eq!(s.elements.len(), 7);
        let doc = include_str!("../../../docs/engineering/SIMULATION_SCOPE.md");
        for e in &s.elements {
            let name = serde_json::to_value(e.kind).unwrap();
            let name = name.as_str().unwrap();
            assert!(
                doc.contains(&format!("`{name}`")),
                "{name} missing from SIMULATION_SCOPE.md"
            );
        }
        assert!(s.evidence_status.contains("never verification evidence"));
    }
}
