//! Harness tools for unit-aware copper/power engineering (`eak_engineering::power`) and the
//! fail-closed engineering gates (`eak_validation::gates`). Every conclusion-changing input
//! is a required argument with its unit in the name; nothing is defaulted. `run_gates` takes the
//! fabrication profile from the argument, else from the project's own declaration.

use eak_core::units::{PhysicalQuantity, Unit};
use eak_core::Project;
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

/// `power_analysis`: rail drops and return-path continuity of the current revision.
pub fn power_analysis(p: &Project) -> Result<Value, String> {
    let mut v = serde_json::to_value(power::analyse(p)).map_err(|e| e.to_string())?;
    v["note"] = json!(
        "estimates from declared constraints only; unknown entries were not evaluated and are never a pass"
    );
    Ok(v)
}

/// `run_gates`: evaluate the fail-closed gates for the current revision. Without `fab_profile`
/// the profile the project declares (`SetManufacturing`, `fabricator_profile`) is used when EAK
/// has it; otherwise none is, and the capability gate is UNKNOWN naming the declared one.
pub fn run_gates(p: &Project, args: &Value) -> Result<GateReport, String> {
    let known = |id: &str| {
        [
            ("fabricator_standard", dfm::fabricator_standard()),
            ("eak_multilayer", dfm::eak_multilayer()),
        ]
        .into_iter()
        .find_map(|(name, fab)| (id == name || id == fab.id).then_some(fab))
    };
    let declared = p.manufacturing.fabricator_profile.as_str();
    let mut missing = None;
    let fab = match args.get("fab_profile") {
        None | Some(Value::Null) => {
            let fab = known(declared);
            if fab.is_none() {
                missing = Some(format!(
                    "the project declares fabricator profile \"{declared}\", which EAK has no capability data for; pass fab_profile \"fabricator_standard\" (1-2 layers) or \"eak_multilayer\" (3-6 layers), or declare one with SetManufacturing"
                ));
            }
            fab
        }
        Some(Value::String(s)) if s == "none" => None,
        Some(v) => Some(v.as_str().and_then(known).ok_or_else(|| {
            format!(
                "unknown fab_profile {v}: use \"fabricator_standard\", \"eak_multilayer\" or \"none\", or omit it to use the profile the project declares"
            )
        })?),
    };
    let mut r = gates::evaluate(p, fab.as_ref());
    if let Some(why) = missing {
        let gate = r.gates.iter_mut().find(|g| g.id == "fabricator_capability");
        if let Some(g) = gate {
            g.reasons.push(why);
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_validation::GateState;

    /// Regression: the guide shows `run_gates` without arguments, and the tool refused that.
    #[test]
    fn run_gates_without_a_profile_uses_the_one_the_project_declares() {
        let mut p = Project::new("gates");
        // The default declaration is no profile EAK has: UNKNOWN naming it, never a pass.
        let r = run_gates(&p, &json!({})).unwrap();
        assert_eq!(r.fab_profile, None);
        let gate = |r: &GateReport| {
            let g = r.gates.iter().find(|g| g.id == "fabricator_capability");
            g.unwrap().clone()
        };
        assert_eq!(gate(&r).state, GateState::Unknown);
        let why = gate(&r).reasons.join("; ");
        assert!(why.contains(&p.manufacturing.fabricator_profile), "{why}");

        let id = dfm::fabricator_standard().id;
        for declared in ["fabricator_standard", id.as_str()] {
            p.manufacturing.fabricator_profile = declared.into();
            let r = run_gates(&p, &json!({})).unwrap();
            assert_eq!(r.fab_profile.as_deref(), Some(id.as_str()));
        }
        let four = json!({"fab_profile": "eak_multilayer"});
        let four = run_gates(&p, &four).unwrap();
        assert_eq!(four.fab_profile, Some(dfm::eak_multilayer().id));
        // An explicit argument wins, and an unknown one is refused.
        let none = run_gates(&p, &json!({"fab_profile": "none"})).unwrap();
        assert_eq!(none.fab_profile, None);
        assert!(run_gates(&p, &json!({"fab_profile": "acme"})).is_err());
    }
}
