//! Harness tools for unit-aware copper/power engineering (`eak_engineering::power`) and the
//! fail-closed engineering gates (`eak_validation::gates`). Every conclusion-changing input
//! is a required argument with its unit in the name; nothing is defaulted.

use eak_core::units::{PhysicalQuantity, Unit};
use eak_core::Project;
use eak_engineering::passive;
use eak_engineering::power::{self, ConductorInput, LayerPosition, TraceWidthInput};
use eak_validation::{dfm, gates, GateReport};
use serde_json::{json, Value};

fn num(args: &Value, key: &str) -> Result<f64, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("{key} is required (a finite number); it is never defaulted"))
}

fn q(v: f64, u: Unit) -> PhysicalQuantity {
    PhysicalQuantity::new(v, u)
}

fn layer(args: &Value) -> Result<LayerPosition, String> {
    serde_json::from_value(args.get("layer").cloned().unwrap_or(Value::Null))
        .map_err(|_| "layer is required: \"external\" or \"internal\"".to_string())
}

/// `calc_copper_trace_width`.
pub fn trace_width(args: &Value) -> Result<Value, String> {
    let input = TraceWidthInput {
        current: q(num(args, "current_a")?, Unit::Ampere),
        copper_thickness: q(num(args, "copper_thickness_um")?, Unit::Micrometre),
        temperature_rise: q(num(args, "temp_rise_k")?, Unit::Kelvin),
        layer: layer(args)?,
    };
    let r = power::trace_width(&input).map_err(|e| e.to_string())?;
    serde_json::to_value(r).map_err(|e| e.to_string())
}

/// `calc_copper_voltage_drop`.
pub fn voltage_drop(args: &Value) -> Result<Value, String> {
    let supply = match args.get("supply_voltage_v") {
        None | Some(Value::Null) => None,
        Some(_) => Some(q(num(args, "supply_voltage_v")?, Unit::Volt)),
    };
    let input = ConductorInput {
        current: q(num(args, "current_a")?, Unit::Ampere),
        length: q(num(args, "length_mm")?, Unit::Millimetre),
        width: q(num(args, "width_mm")?, Unit::Millimetre),
        copper_thickness: q(num(args, "copper_thickness_um")?, Unit::Micrometre),
        conductor_temperature: q(num(args, "conductor_temperature_c")?, Unit::DegreeCelsius),
        supply_voltage: supply,
    };
    let r = power::voltage_drop(&input).map_err(|e| e.to_string())?;
    serde_json::to_value(r).map_err(|e| e.to_string())
}

/// `calc_passive_derivation`: one passive derivation record (M5.8) from stated inputs, an
/// E-series and a resistor tolerance; missing inputs come back `blocked`, never defaulted.
pub fn passive_derivation(args: &Value) -> Result<Value, String> {
    let request = args.get("request").cloned().ok_or("request is required")?;
    let request: passive::PassiveRequest =
        serde_json::from_value(request).map_err(|e| format!("request: {e}"))?;
    let series = args
        .get("series")
        .cloned()
        .ok_or("series is required: E6, E12, E24 or E96")?;
    let series: passive::ESeries =
        serde_json::from_value(series).map_err(|e| format!("series: {e}"))?;
    let tolerance_pct = args.get("tolerance_pct").and_then(Value::as_f64);
    serde_json::to_value(passive::derive(&request, series, tolerance_pct))
        .map_err(|e| e.to_string())
}

/// `power_analysis`: rail drops and return-path continuity of the current revision.
pub fn power_analysis(p: &Project) -> Result<Value, String> {
    let mut v = serde_json::to_value(power::analyse(p)).map_err(|e| e.to_string())?;
    v["note"] = json!(
        "estimates from declared constraints only; unknown entries were not evaluated and are never a pass"
    );
    Ok(v)
}

/// `run_gates`: evaluate the fail-closed gates for the current revision.
pub fn run_gates(p: &Project, args: &Value) -> Result<GateReport, String> {
    let fab = match args.get("fab_profile").and_then(Value::as_str) {
        Some("none") => None,
        Some("fabricator_standard") => Some(dfm::fabricator_standard()),
        _ => return Err("fab_profile is required: \"none\" or \"fabricator_standard\"".into()),
    };
    Ok(gates::evaluate(p, fab.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_derivation_reads_json_and_blocks_on_a_missing_input() {
        let v = passive_derivation(&json!({
            "request": {"kind": "led_resistor", "supply_v": {"value": 5, "source": "user"},
                        "forward_v": {"value": 2}, "current_a": {}},
            "series": "E12",
            "tolerance_pct": 5,
        }))
        .unwrap();
        assert_eq!(v["state"]["state"], "blocked");
        assert_eq!(v["state"]["detail"], json!(["current_a"]));
        assert!(v["chosen_ohm"].is_null());

        let v = passive_derivation(&json!({
            "request": {"kind": "voltage_divider", "vin_v": {"value": 12, "source": "REQ-VIN"},
                        "vout_v": {"value": 3}, "r_top_ohm": {"value": 30000}},
            "series": "E24",
            "tolerance_pct": 1,
        }))
        .unwrap();
        assert_eq!(v["state"]["state"], "derived");
        assert_eq!(v["chosen_ohm"], 10000.0);
        assert!(passive_derivation(&json!({"request": {}, "series": "E24"})).is_err());
        assert!(
            passive_derivation(&json!({"request": {"kind": "led_resistor"}, "series": "E7"}))
                .is_err()
        );
    }
}
