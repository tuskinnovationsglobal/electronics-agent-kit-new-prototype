//! Passive derivation records (M5.8): a resistor value derived from stated inputs, chosen from
//! an IEC 60063 E-series, with the worst case over the stated resistor tolerance.
//!
//! Every record keeps its inputs with their sources, the formula, the ideal value, the series
//! value chosen and how it was rounded, and the resulting quantities at nominal and at the
//! tolerance extremes. Nothing is assumed:
//! * a missing input (or a missing resistor tolerance) makes the record `Blocked` naming it;
//! * a non-physical input (negative, non-finite, a forward voltage at or above the supply, a
//!   target the circuit cannot reach) makes it `Invalid` with the reason;
//! * tolerances that were not given (supply, forward voltage, reference) are not invented: the
//!   record says the range covers only the tolerances it was given.
//!
//! E-series values: IEC 60063 E6, E12, E24 and E96 as commonly published; the transcription
//! has not been checked against the standard text. Derating and power-rating choice stay the
//! engineer's: the record states the worst-case dissipation, never a rating to buy.

use crate::calc;
use serde::{Deserialize, Serialize};

/// A preferred-number series (IEC 60063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ESeries {
    E6,
    E12,
    E24,
    E96,
}

const E6: [u16; 6] = [10, 15, 22, 33, 47, 68];
const E12: [u16; 12] = [10, 12, 15, 18, 22, 27, 33, 39, 47, 56, 68, 82];
const E24: [u16; 24] = [
    10, 11, 12, 13, 15, 16, 18, 20, 22, 24, 27, 30, 33, 36, 39, 43, 47, 51, 56, 62, 68, 75, 82, 91,
];
const E96: [u16; 96] = [
    100, 102, 105, 107, 110, 113, 115, 118, 121, 124, 127, 130, 133, 137, 140, 143, 147, 150, 154,
    158, 162, 165, 169, 174, 178, 182, 187, 191, 196, 200, 205, 210, 215, 221, 226, 232, 237, 243,
    249, 255, 261, 267, 274, 280, 287, 294, 301, 309, 316, 324, 332, 340, 348, 357, 365, 374, 383,
    392, 402, 412, 422, 432, 442, 453, 464, 475, 487, 499, 511, 523, 536, 549, 562, 576, 590, 604,
    619, 634, 649, 665, 681, 698, 715, 732, 750, 768, 787, 806, 825, 845, 866, 887, 909, 931, 953,
    976,
];

/// How the ideal value is turned into a series value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    /// Closest on a log scale.
    Nearest,
    /// The smallest series value not below the ideal.
    Up,
    /// The largest series value not above the ideal.
    Down,
}

/// `code · 10^(exp − (digits − 1))`, computed so exact decimals stay exact where possible.
fn scaled(code: u16, digits: i32, exp: i32) -> f64 {
    let e = exp - (digits - 1);
    if e >= 0 {
        f64::from(code) * 10f64.powi(e)
    } else {
        f64::from(code) / 10f64.powi(-e)
    }
}

impl ESeries {
    fn codes(self) -> (&'static [u16], i32) {
        match self {
            ESeries::E6 => (&E6, 2),
            ESeries::E12 => (&E12, 2),
            ESeries::E24 => (&E24, 2),
            ESeries::E96 => (&E96, 3),
        }
    }

    /// Every series value in the decade `[10^exp, 10^(exp+1))`, ascending.
    pub fn decade(self, exp: i32) -> Vec<f64> {
        let (codes, digits) = self.codes();
        codes.iter().map(|c| scaled(*c, digits, exp)).collect()
    }

    /// The series value for `ideal` (positive and finite), or `None`.
    pub fn select(self, ideal: f64, rounding: Rounding) -> Option<f64> {
        if !(ideal.is_finite() && ideal > 0.0) {
            return None;
        }
        let exp = ideal.log10().floor() as i32;
        let candidates: Vec<f64> = (exp - 1..=exp + 1).flat_map(|e| self.decade(e)).collect();
        let tol = 1e-9 * ideal;
        match rounding {
            Rounding::Nearest => candidates
                .into_iter()
                .min_by(|a, b| (a / ideal).ln().abs().total_cmp(&(b / ideal).ln().abs())),
            Rounding::Up => candidates.into_iter().find(|c| *c >= ideal - tol),
            Rounding::Down => candidates.into_iter().rev().find(|c| *c <= ideal + tol),
        }
    }

    /// Whether `v` is a value of this series.
    pub fn contains(self, v: f64) -> bool {
        self.select(v, Rounding::Nearest)
            .is_some_and(|c| (c - v).abs() <= 1e-9 * v.abs())
    }
}

/// A stated input: its value (absent = missing) and where it comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub value: Option<f64>,
    /// A requirement id, datasheet reference, calculation id or `user`.
    #[serde(default)]
    pub source: Option<String>,
}

impl Input {
    pub fn stated(value: f64, source: &str) -> Input {
        Input {
            value: Some(value),
            source: Some(source.to_string()),
        }
    }
    pub fn missing() -> Input {
        Input {
            value: None,
            source: None,
        }
    }
}

/// What to derive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PassiveRequest {
    /// LED series resistor: R = (Vs − Vf) / If, rounded up so the nominal current does not
    /// exceed the target.
    LedResistor {
        supply_v: Input,
        forward_v: Input,
        current_a: Input,
    },
    /// Regulator feedback divider Vout = Vref · (1 + Rtop / Rbottom): Rtop from a chosen
    /// Rbottom, rounded to the nearest series value.
    FeedbackDivider {
        vref_v: Input,
        vout_v: Input,
        r_bottom_ohm: Input,
        /// Reference tolerance, ± %, when the datasheet states one.
        #[serde(default)]
        vref_tolerance_pct: Option<Input>,
    },
    /// Unloaded divider Vout = Vin · Rbottom / (Rtop + Rbottom): Rbottom from a chosen Rtop.
    VoltageDivider {
        vin_v: Input,
        vout_v: Input,
        r_top_ohm: Input,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedInput {
    pub name: String,
    pub unit: String,
    pub value: Option<f64>,
    pub source: Option<String>,
}

/// A resulting quantity at nominal and at the tolerance extremes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub name: String,
    pub unit: String,
    pub nominal: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum DerivationState {
    Derived,
    /// Named inputs are missing.
    Blocked(Vec<String>),
    /// An input is not physical, or the target cannot be reached.
    Invalid(String),
}

/// The calculation record of one derived resistor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PassiveDerivation {
    pub kind: String,
    pub formula: String,
    pub inputs: Vec<NamedInput>,
    pub series: ESeries,
    pub rounding: Rounding,
    /// Resistor tolerance used for the worst case, ± %.
    pub tolerance_pct: Option<f64>,
    /// Name of the derived resistor (for example `r_top_ohm`).
    pub derived: String,
    pub ideal_ohm: Option<f64>,
    pub chosen_ohm: Option<f64>,
    pub results: Vec<Quantity>,
    pub state: DerivationState,
    pub notes: Vec<String>,
}

fn named(name: &str, unit: &str, i: &Input) -> NamedInput {
    NamedInput {
        name: name.to_string(),
        unit: unit.to_string(),
        value: i.value,
        source: i.source.clone(),
    }
}

fn quantity(name: &str, unit: &str, nominal: f64, a: f64, b: f64) -> Quantity {
    Quantity {
        name: name.to_string(),
        unit: unit.to_string(),
        nominal,
        min: a.min(b),
        max: a.max(b),
    }
}

fn positive(name: &str, v: f64) -> Result<f64, String> {
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(format!("{name} must be a positive finite number, got {v}"))
    }
}

/// The resistor tolerance as a fraction, when it is in (0, 50] %.
fn tolerance(tolerance_pct: Option<f64>) -> Result<f64, String> {
    match tolerance_pct {
        Some(t) if t.is_finite() && t > 0.0 && t <= 50.0 => Ok(t / 100.0),
        Some(t) => Err(format!("tolerance_pct must be in (0, 50], got {t}")),
        None => Err("tolerance_pct is required".to_string()),
    }
}

type Head = (
    &'static str,
    &'static str,
    &'static str,
    Rounding,
    Vec<NamedInput>,
);

fn head(req: &PassiveRequest) -> Head {
    match req {
        PassiveRequest::LedResistor {
            supply_v,
            forward_v,
            current_a,
        } => (
            "led_resistor",
            "R = (Vs - Vf) / If",
            "r_series_ohm",
            Rounding::Up,
            vec![
                named("supply_v", "V", supply_v),
                named("forward_v", "V", forward_v),
                named("current_a", "A", current_a),
            ],
        ),
        PassiveRequest::FeedbackDivider {
            vref_v,
            vout_v,
            r_bottom_ohm,
            vref_tolerance_pct,
        } => {
            let mut v = vec![
                named("vref_v", "V", vref_v),
                named("vout_v", "V", vout_v),
                named("r_bottom_ohm", "Ω", r_bottom_ohm),
            ];
            if let Some(t) = vref_tolerance_pct {
                v.push(named("vref_tolerance_pct", "%", t));
            }
            (
                "feedback_divider",
                "Vout = Vref * (1 + Rtop / Rbottom); Rtop = Rbottom * (Vout / Vref - 1)",
                "r_top_ohm",
                Rounding::Nearest,
                v,
            )
        }
        PassiveRequest::VoltageDivider {
            vin_v,
            vout_v,
            r_top_ohm,
        } => (
            "voltage_divider",
            "Vout = Vin * Rbottom / (Rtop + Rbottom); Rbottom = Rtop * Vout / (Vin - Vout)",
            "r_bottom_ohm",
            Rounding::Nearest,
            vec![
                named("vin_v", "V", vin_v),
                named("vout_v", "V", vout_v),
                named("r_top_ohm", "Ω", r_top_ohm),
            ],
        ),
    }
}

/// Derive one passive. `tolerance_pct` is the resistor tolerance (± %); without it the record
/// is `Blocked`.
pub fn derive(
    req: &PassiveRequest,
    series: ESeries,
    tolerance_pct: Option<f64>,
) -> PassiveDerivation {
    let (kind, formula, derived, rounding, inputs) = head(req);
    let mut rec = PassiveDerivation {
        kind: kind.to_string(),
        formula: formula.to_string(),
        inputs,
        series,
        rounding,
        tolerance_pct,
        derived: derived.to_string(),
        ideal_ohm: None,
        chosen_ohm: None,
        results: Vec::new(),
        state: DerivationState::Derived,
        notes: Vec::new(),
    };
    let mut missing: Vec<String> = rec
        .inputs
        .iter()
        .filter(|i| i.value.is_none())
        .map(|i| i.name.clone())
        .collect();
    if tolerance_pct.is_none() {
        missing.push("tolerance_pct (resistor tolerance)".to_string());
    }
    if !missing.is_empty() {
        rec.state = DerivationState::Blocked(missing);
        return rec;
    }
    let get = |name: &str| -> f64 {
        rec.inputs
            .iter()
            .find(|i| i.name == name)
            .and_then(|i| i.value)
            .unwrap_or(f64::NAN)
    };
    let outcome = tolerance(tolerance_pct).and_then(|t| match req {
        PassiveRequest::LedResistor { .. } => led(
            get("supply_v"),
            get("forward_v"),
            get("current_a"),
            series,
            t,
        ),
        PassiveRequest::FeedbackDivider {
            vref_tolerance_pct, ..
        } => feedback(
            get("vref_v"),
            get("vout_v"),
            get("r_bottom_ohm"),
            vref_tolerance_pct.as_ref().and_then(|v| v.value),
            series,
            t,
        ),
        PassiveRequest::VoltageDivider { .. } => {
            divider(get("vin_v"), get("vout_v"), get("r_top_ohm"), series, t)
        }
    });
    match outcome {
        Ok(o) => {
            rec.ideal_ohm = Some(o.ideal);
            rec.chosen_ohm = Some(o.chosen);
            rec.results = o.results;
            rec.notes = o.notes;
        }
        Err(why) => rec.state = DerivationState::Invalid(why),
    }
    rec
}

struct Outcome {
    ideal: f64,
    chosen: f64,
    results: Vec<Quantity>,
    notes: Vec<String>,
}

fn choose(series: ESeries, ideal: f64, rounding: Rounding) -> Result<f64, String> {
    series
        .select(ideal, rounding)
        .ok_or_else(|| format!("no {series:?} value for an ideal of {ideal} Ω"))
}

fn error_note(nominal: f64, target: f64) -> String {
    format!(
        "nominal error {:+.3} % against the {target} V target",
        (nominal / target - 1.0) * 100.0
    )
}

fn led(vs: f64, vf: f64, i: f64, series: ESeries, t: f64) -> Result<Outcome, String> {
    let ideal = calc::led_resistor_ohm(vs, vf, i).map_err(|e| e.to_string())?;
    let r = choose(series, ideal, Rounding::Up)?;
    let drop = vs - vf;
    let (r_lo, r_hi) = (r * (1.0 - t), r * (1.0 + t));
    Ok(Outcome {
        ideal,
        chosen: r,
        results: vec![
            quantity("led_current_a", "A", drop / r, drop / r_hi, drop / r_lo),
            quantity(
                "resistor_dissipation_w",
                "W",
                drop * drop / r,
                drop * drop / r_hi,
                drop * drop / r_lo,
            ),
        ],
        notes: vec![
            "the range covers the resistor tolerance only; supply and forward-voltage tolerances were not given".to_string(),
            "choose the resistor power rating from the maximum dissipation with your derating policy".to_string(),
        ],
    })
}

fn feedback(
    vref: f64,
    vout: f64,
    r_bottom: f64,
    vref_tol_pct: Option<f64>,
    series: ESeries,
    t: f64,
) -> Result<Outcome, String> {
    positive("vref_v", vref)?;
    positive("vout_v", vout)?;
    positive("r_bottom_ohm", r_bottom)?;
    if vout <= vref {
        return Err(format!(
            "vout_v {vout} must exceed vref_v {vref} for a feedback divider"
        ));
    }
    let tv = match vref_tol_pct {
        None => None,
        Some(p) if p.is_finite() && (0.0..50.0).contains(&p) => Some(p / 100.0),
        Some(p) => return Err(format!("vref_tolerance_pct must be in [0, 50), got {p}")),
    };
    let ideal = r_bottom * (vout / vref - 1.0);
    let r_top = choose(series, ideal, Rounding::Nearest)?;
    let out = |vr: f64, top: f64, bottom: f64| vr * (1.0 + top / bottom);
    let k = tv.unwrap_or(0.0);
    let nominal = out(vref, r_top, r_bottom);
    let lo = out(vref * (1.0 - k), r_top * (1.0 - t), r_bottom * (1.0 + t));
    let hi = out(vref * (1.0 + k), r_top * (1.0 + t), r_bottom * (1.0 - t));
    let mut notes = vec![error_note(nominal, vout)];
    if tv.is_none() {
        notes.push(
            "the range covers the resistor tolerance only; the reference tolerance was not given"
                .to_string(),
        );
    }
    if !series.contains(r_bottom) {
        notes.push(format!(
            "r_bottom_ohm {r_bottom} is not an {series:?} value"
        ));
    }
    notes.push("feedback-pin bias current is not modelled".to_string());
    let total = r_top + r_bottom;
    Ok(Outcome {
        ideal,
        chosen: r_top,
        results: vec![
            quantity("vout_v", "V", nominal, lo, hi),
            quantity(
                "divider_current_a",
                "A",
                nominal / total,
                lo / (total * (1.0 + t)),
                hi / (total * (1.0 - t)),
            ),
        ],
        notes,
    })
}

fn divider(vin: f64, vout: f64, r_top: f64, series: ESeries, t: f64) -> Result<Outcome, String> {
    positive("vin_v", vin)?;
    positive("vout_v", vout)?;
    positive("r_top_ohm", r_top)?;
    if vout >= vin {
        return Err(format!(
            "vout_v {vout} must be below vin_v {vin} for an unloaded divider"
        ));
    }
    let ideal = r_top * vout / (vin - vout);
    let r_bottom = choose(series, ideal, Rounding::Nearest)?;
    let nominal = calc::divider_vout(vin, r_top, r_bottom).map_err(|e| e.to_string())?;
    let lo = vin * r_bottom * (1.0 - t) / (r_top * (1.0 + t) + r_bottom * (1.0 - t));
    let hi = vin * r_bottom * (1.0 + t) / (r_top * (1.0 - t) + r_bottom * (1.0 + t));
    let mut notes = vec![
        error_note(nominal, vout),
        "unloaded: any load current on the output is not modelled; the input tolerance was not given".to_string(),
    ];
    if !series.contains(r_top) {
        notes.push(format!("r_top_ohm {r_top} is not an {series:?} value"));
    }
    let total = r_top + r_bottom;
    Ok(Outcome {
        ideal,
        chosen: r_bottom,
        results: vec![
            quantity("vout_v", "V", nominal, lo, hi),
            quantity(
                "divider_current_a",
                "A",
                vin / total,
                vin / (total * (1.0 + t)),
                vin / (total * (1.0 - t)),
            ),
        ],
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1e-12)
    }

    #[test]
    fn series_have_their_sizes_and_ascend() {
        for (s, n) in [
            (ESeries::E6, 6),
            (ESeries::E12, 12),
            (ESeries::E24, 24),
            (ESeries::E96, 96),
        ] {
            let d = s.decade(0);
            assert_eq!(d.len(), n, "{s:?}");
            assert!(d.windows(2).all(|w| w[0] < w[1]), "{s:?}");
            assert!(close(d[0], 1.0), "{s:?}");
            assert!(d[n - 1] < 10.0, "{s:?}");
        }
        assert_eq!(ESeries::E24.decade(3)[16], 4700.0);
        assert_eq!(ESeries::E24.decade(-1)[16], 0.47);
    }

    #[test]
    fn selection_rounds_as_asked_across_decades() {
        let e24 = ESeries::E24;
        assert_eq!(e24.select(4600.0, Rounding::Nearest), Some(4700.0));
        assert_eq!(e24.select(4600.0, Rounding::Up), Some(4700.0));
        assert_eq!(e24.select(4600.0, Rounding::Down), Some(4300.0));
        assert_eq!(e24.select(9.5, Rounding::Up), Some(10.0));
        assert_eq!(e24.select(0.95, Rounding::Down), Some(0.91));
        assert_eq!(e24.select(4700.0, Rounding::Up), Some(4700.0));
        assert_eq!(e24.select(0.0, Rounding::Nearest), None);
        assert_eq!(e24.select(f64::NAN, Rounding::Nearest), None);
        assert!(e24.contains(10_000.0));
        assert!(!e24.contains(10_500.0));
        assert!(ESeries::E96.contains(10_500.0));
    }

    #[test]
    fn led_resistor_rounds_up_and_states_the_worst_case() {
        let req = PassiveRequest::LedResistor {
            supply_v: Input::stated(3.3, "REQ-PWR-3V3"),
            forward_v: Input::stated(2.0, "datasheet LED1 p.3"),
            current_a: Input::stated(0.005, "user"),
        };
        let d = derive(&req, ESeries::E24, Some(5.0));
        assert_eq!(d.state, DerivationState::Derived);
        assert!(close(d.ideal_ohm.unwrap(), 260.0));
        assert_eq!(d.chosen_ohm, Some(270.0));
        let i = &d.results[0];
        assert!(close(i.nominal, 1.3 / 270.0));
        assert!(close(i.max, 1.3 / (270.0 * 0.95)));
        assert!(i.nominal <= 0.005, "rounded up, so never above the target");
        assert_eq!(d.inputs[0].source.as_deref(), Some("REQ-PWR-3V3"));
    }

    #[test]
    fn feedback_divider_takes_the_nearest_value_and_the_reference_tolerance() {
        let req = PassiveRequest::FeedbackDivider {
            vref_v: Input::stated(0.8, "datasheet U2 7.3"),
            vout_v: Input::stated(3.3, "REQ-PWR-3V3"),
            r_bottom_ohm: Input::stated(10_000.0, "user"),
            vref_tolerance_pct: Some(Input::stated(1.0, "datasheet U2 6.5")),
        };
        let d = derive(&req, ESeries::E96, Some(1.0));
        assert_eq!(d.state, DerivationState::Derived);
        assert!(close(d.ideal_ohm.unwrap(), 31_250.0));
        assert_eq!(d.chosen_ohm, Some(31_600.0));
        let v = &d.results[0];
        assert!(close(v.nominal, 0.8 * (1.0 + 3.16)));
        assert!(v.min < v.nominal && v.nominal < v.max);
        assert!(close(
            v.min,
            0.792 * (1.0 + 31_600.0 * 0.99 / (10_000.0 * 1.01))
        ));
        assert!(!d
            .notes
            .iter()
            .any(|n| n.contains("reference tolerance was not given")));
    }

    #[test]
    fn voltage_divider_derives_the_bottom_resistor() {
        let req = PassiveRequest::VoltageDivider {
            vin_v: Input::stated(12.0, "REQ-VIN"),
            vout_v: Input::stated(3.0, "ADC full scale"),
            r_top_ohm: Input::stated(30_000.0, "user"),
        };
        let d = derive(&req, ESeries::E24, Some(1.0));
        assert_eq!(d.state, DerivationState::Derived);
        assert!(close(d.ideal_ohm.unwrap(), 10_000.0));
        assert_eq!(d.chosen_ohm, Some(10_000.0));
        assert!(close(d.results[0].nominal, 3.0));
    }

    #[test]
    fn missing_inputs_block_and_bad_inputs_are_invalid() {
        let req = PassiveRequest::LedResistor {
            supply_v: Input::stated(5.0, "user"),
            forward_v: Input::stated(2.0, "user"),
            current_a: Input::missing(),
        };
        let d = derive(&req, ESeries::E24, None);
        match &d.state {
            DerivationState::Blocked(m) => {
                assert!(m.contains(&"current_a".to_string()), "{m:?}");
                assert!(m.iter().any(|n| n.starts_with("tolerance_pct")), "{m:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(d.chosen_ohm, None, "nothing is chosen without its inputs");

        let bad = PassiveRequest::LedResistor {
            supply_v: Input::stated(2.0, "user"),
            forward_v: Input::stated(3.0, "user"),
            current_a: Input::stated(0.01, "user"),
        };
        assert!(matches!(
            derive(&bad, ESeries::E24, Some(5.0)).state,
            DerivationState::Invalid(_)
        ));
        let unreachable = PassiveRequest::FeedbackDivider {
            vref_v: Input::stated(1.2, "user"),
            vout_v: Input::stated(1.0, "user"),
            r_bottom_ohm: Input::stated(10_000.0, "user"),
            vref_tolerance_pct: None,
        };
        assert!(matches!(
            derive(&unreachable, ESeries::E96, Some(1.0)).state,
            DerivationState::Invalid(_)
        ));
        let good = PassiveRequest::VoltageDivider {
            vin_v: Input::stated(12.0, "user"),
            vout_v: Input::stated(3.0, "user"),
            r_top_ohm: Input::stated(30_000.0, "user"),
        };
        assert!(matches!(
            derive(&good, ESeries::E24, Some(80.0)).state,
            DerivationState::Invalid(_)
        ));
    }
}
