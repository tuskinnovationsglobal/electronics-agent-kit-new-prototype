//! One engine for voltage spacing (ADR-0110): what clearance (through air) and creepage (along the
//! surface) two nets need. DRC-002, DRC-029, the routers, the zone fill and the KiCad rule export
//! all read it, so they cannot give two answers for one pair of nets.
//!
//! * **Functional** insulation, between conductors of one circuit: IPC-2221B Table 6-1 for the
//!   voltage difference. Its column follows the layer, coating and altitude, and the pads of one
//!   ordinary part use the termination columns (A6, or A7 when coated). With an IEC 60664-1 basis
//!   declared, the printed-wiring creepage of Table F.4 also applies on outer layers.
//! * **Basic** and **reinforced** insulation, across an isolation barrier or between a mains-class
//!   net and the rest of the board: IEC 60664-1 clearance from the impulse voltage (Tables F.1 and
//!   F.2, altitude factor of Table A.2) and creepage from the rms working voltage (Table F.4,
//!   twice the value for reinforced). Inner layers keep the same distances: a cemented joint is
//!   not assumed.
//!
//! The working voltage is the difference between the two nets, or the declared working voltage of
//! the isolation domains when a barrier lies between them. No table is verified against the
//! standard text (`ipc::VERIFIED_AGAINST_STANDARD`).

use crate::ipc::{self, CalcError, ClearanceCondition};
use crate::power::net_voltage;
use eak_core::{
    Constraints, CopperLayer, InsulationKind, InsulationStandard, IsolationDomain, MATERIAL_GROUPS,
};

/// Above this voltage (V, peak) to the rest of the board a net is mains class: without a declared
/// barrier it gets basic insulation. 120 V DC is the extra-low-voltage limit of IEC 61140.
pub const MAINS_CLASS_V: f64 = 120.0;
/// The voltage (V) above which DRC-029 judges a pair of nets: 60 V DC.
pub const JUDGED_ABOVE_V: f64 = 60.0;
/// The rms working voltage above which a barrier nobody rated counts as basic insulation.
const TOUCH_LIMIT_V_RMS: f64 = 30.0;
/// Overvoltage category assumed where no isolation domain states one.
const DEFAULT_OVC: u8 = 2;

/// What the engine knows about one net.
#[derive(Debug, Clone, Copy)]
pub struct NetFacts<'a> {
    /// Peak voltage against the board's reference; `None` when it is not known.
    pub volts: Option<f64>,
    pub domain: Option<&'a IsolationDomain>,
}

/// The declared facts of `net`.
pub fn facts<'a>(c: &'a Constraints, net: &str) -> NetFacts<'a> {
    NetFacts {
        volts: net_voltage(c, net),
        domain: c.isolation_domain(net),
    }
}

/// How two pieces of copper belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Copper of different objects.
    Apart,
    /// Two pads of one part that is no isolation barrier.
    SamePart,
}

/// What two nets need between them.
#[derive(Debug, Clone, PartialEq)]
pub struct Spacing {
    pub kind: InsulationKind,
    /// Whether a declared barrier gave `kind`.
    pub declared: bool,
    /// Whether the nets are in two different isolation domains.
    pub across: bool,
    /// Peak voltage between the nets (V).
    pub peak_v: f64,
    /// Working voltage that sets the creepage (V rms, or DC).
    pub rms_v: f64,
    /// Smallest distance through air (mm).
    pub clearance_mm: f64,
    /// Smallest distance along the surface (mm); 0 when none is asked for.
    pub creepage_mm: f64,
    /// A table that does not cover this case: the distances are not settled.
    pub unknown: Option<CalcError>,
    /// Declared test voltage across the barrier (V rms).
    pub test_v_rms: Option<f64>,
    ovc: u8,
    pollution: u8,
    group: &'static str,
    condition: ClearanceCondition,
    /// Whether the clearance comes from the IEC tables.
    iec_clearance: bool,
}

impl Spacing {
    /// The straight distance (mm) that meets both figures without a slot.
    pub fn straight_mm(&self) -> f64 {
        self.clearance_mm.max(self.creepage_mm)
    }

    /// Whether DRC-029 judges this pair: a barrier, a mains-class net or more than 60 V.
    pub fn judged(&self) -> bool {
        self.across || self.kind != InsulationKind::Functional || self.peak_v > JUDGED_ABOVE_V
    }

    pub fn clearance_basis(&self) -> String {
        if self.iec_clearance {
            let test = self
                .test_v_rms
                .map_or(String::new(), |v| format!(", test voltage {v:.0} V rms"));
            format!(
                "IEC 60664-1 Tables F.1 and F.2, OVC {}, PD{}{test}",
                ["I", "II", "III", "IV"][usize::from(self.ovc.clamp(1, 4)) - 1],
                self.pollution
            )
        } else {
            format!("IPC-2221B {:?}", self.condition)
        }
    }

    pub fn creepage_basis(&self) -> String {
        format!(
            "IEC 60664-1 Table F.4 creepage for PD{} {}, against the straight distance",
            self.pollution, self.group
        )
    }

    /// The basis of the larger of the two distances.
    pub fn basis(&self) -> String {
        if self.creepage_mm > self.clearance_mm {
            self.creepage_basis()
        } else {
            self.clearance_basis()
        }
    }
}

/// The IPC-2221B condition on `layer`: B1 inner; outer B4 when coated, B3 above 3050 m, else B2
/// (also when no insulation environment is declared).
pub fn condition(c: &Constraints, layer: CopperLayer) -> ClearanceCondition {
    match &c.insulation {
        _ if !layer.is_outer() => ClearanceCondition::B1,
        Some(i) if i.coated => ClearanceCondition::B4,
        Some(i) if i.altitude_m > 3050.0 => ClearanceCondition::B3,
        _ => ClearanceCondition::B2,
    }
}

/// The spacing between the nets `a` and `b` on `layer` from what is declared. `None` when the
/// voltage between them is not known and no barrier lies between them.
pub fn between(c: &Constraints, a: &str, b: &str, layer: CopperLayer) -> Option<Spacing> {
    if a == b || a.is_empty() || b.is_empty() {
        return None;
    }
    spacing(c, facts(c, a), facts(c, b), layer, Place::Apart)
}

/// [`between`] for facts the caller already has.
pub fn spacing(
    c: &Constraints,
    a: NetFacts,
    b: NetFacts,
    layer: CopperLayer,
    place: Place,
) -> Option<Spacing> {
    let mains = |v: Option<f64>| v.is_some_and(|v| v.abs() > MAINS_CLASS_V);
    // A mains-class net keeps its distance from a net nobody described: that one counts as 0 V.
    let (va, vb) = match (a.volts, b.volts) {
        (Some(x), None) if mains(a.volts) => (Some(x), Some(0.0)),
        (None, Some(y)) if mains(b.volts) => (Some(0.0), Some(y)),
        other => other,
    };
    let across = match (a.domain, b.domain) {
        (Some(x), Some(y)) => x.name != y.name,
        _ => false,
    };
    let difference = va.zip(vb).map(|(x, y)| (x - y).abs());
    let working = [a.domain, b.domain]
        .into_iter()
        .flatten()
        .map(|d| d.working_v_rms)
        .fold(0.0, f64::max);
    let (peak_v, rms_v) = match (across, difference) {
        (true, dv) => {
            let peak = working * std::f64::consts::SQRT_2;
            match dv {
                // Nets declared higher than their domain says: the higher figure counts, as DC.
                Some(dv) if dv > peak * 1.05 => (dv, dv),
                _ => (peak, working),
            }
        }
        (false, Some(dv)) => {
            // The domain gives the rms value of a peak; without one the peak counts as DC.
            let known = working > 0.0 && dv <= working * std::f64::consts::SQRT_2 * 1.05;
            (dv, if known { working.min(dv) } else { dv })
        }
        (false, None) => return None,
    };
    let barrier = match (a.domain, b.domain) {
        (Some(x), Some(y)) if across => c.isolation_barrier(&x.name, &y.name),
        _ => None,
    };
    let kind = match barrier {
        Some(b) => b.insulation,
        None if across && rms_v > TOUCH_LIMIT_V_RMS => InsulationKind::Basic,
        None if across => InsulationKind::Functional,
        None => {
            // One circuit, or a part that is no barrier: its own voltage only has to work.
            let one_circuit = a.domain.is_some() && b.domain.is_some();
            let safety = mains(va) != mains(vb) && place == Place::Apart && !one_circuit;
            if safety && peak_v > MAINS_CLASS_V {
                InsulationKind::Basic
            } else {
                InsulationKind::Functional
            }
        }
    };
    let ins = c.insulation.as_ref();
    let iec = ins.is_some_and(|i| i.standard == InsulationStandard::Iec60664_1);
    let pollution = ins.map_or(2, |i| i.pollution_degree);
    let group = ins.map_or("IIIa", |i| i.material_group.as_str());
    let named = MATERIAL_GROUPS.iter().find(|g| **g == group);
    let altitude = ins.map_or(0.0, |i| i.altitude_m);
    let ovc = [a.domain, b.domain].into_iter().flatten().map(|d| d.ovc);
    let mut out = Spacing {
        kind,
        declared: barrier.is_some(),
        across,
        peak_v,
        rms_v,
        clearance_mm: 0.0,
        creepage_mm: 0.0,
        unknown: None,
        test_v_rms: None,
        ovc: ovc.max().unwrap_or(DEFAULT_OVC),
        pollution,
        group: named.copied().unwrap_or("?"),
        condition: condition(c, layer),
        iec_clearance: false,
    };
    let mut ipc_mm = ipc::clearance_mm(peak_v, out.condition);
    if place == Place::SamePart && layer.is_outer() && altitude <= 3050.0 {
        let coated = ins.is_some_and(|i| i.coated);
        let lead = if coated {
            ClearanceCondition::A7
        } else {
            ClearanceCondition::A6
        };
        let lead_mm = ipc::clearance_mm(peak_v, lead);
        if lead_mm < ipc_mm {
            ipc_mm = lead_mm;
            out.condition = lead;
        }
    }
    let mut keep = |figure: Result<f64, CalcError>| match figure {
        Ok(mm) => mm,
        Err(e) => {
            out.unknown.get_or_insert(e);
            0.0
        }
    };
    // The peak of the test voltage, taken as an impulse voltage.
    let test_v = barrier.and_then(|b| b.test_v_rms);
    let tested = test_v.map_or(0.0, |v| {
        keep(ipc::impulse_clearance_mm(
            v * std::f64::consts::SQRT_2,
            false,
            pollution,
            altitude,
        ))
    });
    out.test_v_rms = test_v;
    if kind == InsulationKind::Functional {
        let creepage = if iec && layer.is_outer() {
            keep(ipc::printed_wiring_creepage_mm(rms_v, pollution, group))
        } else {
            0.0
        };
        out.iec_clearance = tested > ipc_mm;
        out.clearance_mm = ipc_mm.max(tested);
        out.creepage_mm = creepage;
        return Some(out);
    }
    let reinforced = kind == InsulationKind::Reinforced;
    let air = keep(ipc::iec_clearance_mm(
        rms_v, out.ovc, reinforced, pollution, altitude,
    ));
    let air = air.max(tested);
    // The transcribed column mixes in printed-wiring values below 50 V, which are not for basic
    // insulation: the 50 V row stands in for the lower ones and is never too small.
    let surface = keep(ipc::creepage_mm(rms_v.max(50.0), pollution, group));
    // Someone who chose IPC-2221B gets its spacing as well where that is larger.
    out.iec_clearance = iec || air >= ipc_mm;
    out.clearance_mm = if iec { air } else { air.max(ipc_mm) };
    out.creepage_mm = if reinforced { 2.0 * surface } else { surface };
    Some(out)
}

/// An upper bound (mm) of what any two nets need, for search windows.
pub fn largest_mm(c: &Constraints) -> f64 {
    let volts = c
        .net_voltages_v
        .values()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        * 2.0;
    let working = c.isolation_domains.iter().map(|d| d.working_v_rms);
    let rms = working.fold(volts, f64::max);
    let ipc_mm = ipc::clearance_mm(rms * std::f64::consts::SQRT_2, ClearanceCondition::B3);
    if c.isolation_domains.is_empty() && volts <= MAINS_CLASS_V {
        return ipc_mm;
    }
    let (pollution, group, altitude) = match &c.insulation {
        Some(i) => (i.pollution_degree, i.material_group.as_str(), i.altitude_m),
        None => (2, "IIIa", 0.0),
    };
    let ovc = c.isolation_domains.iter().map(|d| d.ovc).max();
    let ovc = ovc.unwrap_or(DEFAULT_OVC);
    let surface = ipc::creepage_mm(rms.max(50.0), pollution, group).unwrap_or(0.0) * 2.0;
    let air = ipc::iec_clearance_mm(rms, ovc, true, pollution, altitude);
    let air = air.or_else(|_| ipc::iec_clearance_mm(rms, ovc, false, pollution, altitude));
    let tests = c.isolation_barriers.iter().filter_map(|b| b.test_v_rms);
    let test_peak = tests.fold(0.0, f64::max) * std::f64::consts::SQRT_2;
    let tested = ipc::impulse_clearance_mm(test_peak, false, pollution, altitude);
    ipc_mm
        .max(surface)
        .max(air.unwrap_or(0.0))
        .max(tested.unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{Insulation, IsolationBarrier};

    const TOP: CopperLayer = CopperLayer::Top;

    fn board(standard: InsulationStandard, coated: bool) -> Constraints {
        Constraints {
            insulation: Some(Insulation {
                standard,
                pollution_degree: 2,
                material_group: "IIIa".into(),
                altitude_m: 2000.0,
                coated,
            }),
            ..Default::default()
        }
    }

    fn mains(ovc: u8, insulation: Option<InsulationKind>) -> Constraints {
        let mut c = board(InsulationStandard::Iec60664_1, false);
        let domain = |name: &str, net: &str, working_v_rms, ovc| IsolationDomain {
            name: name.into(),
            nets: vec![net.into()],
            working_v_rms,
            ovc,
            ground: None,
        };
        c.isolation_domains = vec![
            domain("LOGIC", "GND", 5.0, 1),
            domain("MAINS", "L", 250.0, ovc),
        ];
        c.isolation_barriers
            .extend(insulation.map(|insulation| IsolationBarrier {
                a: "LOGIC".into(),
                b: "MAINS".into(),
                insulation,
                test_v_rms: None,
            }));
        c.net_voltages_v.insert("L".into(), 354.0);
        c
    }

    /// The figures of the 2026-12-26 board audit for 250 V rms, PD2, material group IIIa.
    #[test]
    fn mains_barriers_ask_for_the_audited_distances() {
        use InsulationKind::*;
        for (ovc, kind, air, surface) in [
            (2, Basic, 1.5, 2.5),
            (2, Reinforced, 3.0, 5.0),
            (3, Basic, 3.0, 2.5),
            (3, Reinforced, 5.5, 5.0),
        ] {
            let c = mains(ovc, Some(kind));
            for layer in [TOP, CopperLayer::Inner(1)] {
                let s = between(&c, "L", "GND", layer).unwrap();
                assert_eq!((s.clearance_mm, s.creepage_mm), (air, surface), "{s:?}");
                assert!(s.declared && s.across && s.judged() && s.unknown.is_none());
                assert_eq!(s.rms_v, 250.0);
            }
        }
        // Nobody rated the barrier: basic, and said so.
        let s = between(&mains(2, None), "L", "GND", TOP).unwrap();
        assert_eq!((s.kind, s.declared), (Basic, false));
    }

    /// An Ethernet port: 1500 V rms between a 57 V line and the logic, whatever the working voltage.
    #[test]
    fn a_test_voltage_sets_the_clearance() {
        let mut c = mains(1, Some(InsulationKind::Functional));
        c.isolation_domains[1].working_v_rms = 57.0;
        c.net_voltages_v.insert("L".into(), 57.0);
        let need = |c: &Constraints| between(c, "L", "GND", CopperLayer::Inner(1)).unwrap();
        assert!(need(&c).clearance_mm < 0.2);
        c.isolation_barriers[0].test_v_rms = Some(1500.0);
        let s = need(&c);
        assert_eq!(s.clearance_mm, 1.5);
        assert!(s.basis().contains("1500 V rms"), "{}", s.basis());
        assert!(largest_mm(&c) >= 1.5);
    }

    /// Regression: a 68 V bus set the distance for the whole board, whatever the insulation basis.
    #[test]
    fn the_difference_and_the_insulation_settings_choose_the_column() {
        let mut c = board(InsulationStandard::Ipc2221b, false);
        for (net, v) in [("VIN", 68.0), ("BOOT", 60.0), ("GND", 0.0)] {
            c.net_voltages_v.insert(net.into(), v);
        }
        let need = |c: &Constraints, a: &str, b: &str, place| {
            let s = spacing(c, facts(c, a), facts(c, b), TOP, place).unwrap();
            assert_eq!(s.kind, InsulationKind::Functional);
            (s.straight_mm(), s.basis())
        };
        assert_eq!(need(&c, "VIN", "BOOT", Place::Apart).0, 0.10);
        assert_eq!(
            need(&c, "VIN", "GND", Place::Apart),
            (0.60, "IPC-2221B B2".into())
        );
        assert_eq!(
            need(&c, "VIN", "GND", Place::SamePart),
            (0.50, "IPC-2221B A6".into())
        );
        c.insulation.as_mut().unwrap().coated = true;
        assert_eq!(
            need(&c, "VIN", "GND", Place::Apart),
            (0.13, "IPC-2221B B4".into())
        );
        assert_eq!(need(&c, "VIN", "GND", Place::SamePart).0, 0.13);
        // The printed-wiring creepage of an IEC basis stays below these at 68 V.
        c.insulation.as_mut().unwrap().standard = InsulationStandard::Iec60664_1;
        assert_eq!(need(&c, "VIN", "GND", Place::Apart).0, 0.13);
    }

    #[test]
    fn a_mains_net_without_a_domain_gets_basic_insulation_from_everything_else() {
        let mut c = board(InsulationStandard::Iec60664_1, false);
        c.net_voltages_v.insert("L".into(), 354.0);
        c.net_voltages_v.insert("N".into(), 340.0);
        for other in ["GND", "SIG"] {
            let s = between(&c, "L", other, TOP).unwrap();
            assert_eq!(s.kind, InsulationKind::Basic, "{other}");
            // 354 V counts as DC, because nothing gives an rms value.
            assert_eq!((s.clearance_mm, s.creepage_mm), (3.0, 4.0), "{other}");
        }
        let s = between(&c, "L", "N", TOP).unwrap();
        assert_eq!(s.kind, InsulationKind::Functional);
        assert_eq!(s.clearance_mm, 0.10);
        // Between the pads of a transistor, or inside one declared circuit, it is functional.
        let s = spacing(&c, facts(&c, "L"), facts(&c, "GND"), TOP, Place::SamePart).unwrap();
        assert_eq!(s.kind, InsulationKind::Functional);
        assert!(between(&c, "SIG", "GND", TOP).is_none());
    }

    #[test]
    fn a_case_outside_the_tables_is_unknown_not_a_number() {
        let mut c = mains(2, Some(InsulationKind::Basic));
        c.insulation.as_mut().unwrap().pollution_degree = 3;
        let s = between(&c, "L", "GND", TOP).unwrap();
        assert!(s.unknown.is_some(), "{s:?}");
    }

    #[test]
    fn the_search_window_covers_every_pair() {
        for ovc in 1..=4 {
            for kind in [InsulationKind::Basic, InsulationKind::Reinforced] {
                let c = mains(ovc, Some(kind));
                let need = between(&c, "L", "GND", TOP).unwrap().straight_mm();
                assert!(largest_mm(&c) >= need, "{ovc} {kind:?}");
            }
        }
    }
}
