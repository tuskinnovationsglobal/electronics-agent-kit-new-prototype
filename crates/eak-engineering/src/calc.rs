//! Deterministic circuit calculations. AI-proposed numbers are recomputed here
//! (Execution Instructions §9.1); every function rejects non-physical inputs.

use crate::ipc::CalcError;

fn pos(name: &str, v: f64) -> Result<f64, CalcError> {
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(CalcError::InvalidInput(format!(
            "{name} must be a positive finite number"
        )))
    }
}

/// Parse an engineering value such as `10k`, `4k7`, `2R2`, `0.5mR`, `100n`, `4.7u`, `1M`. What
/// follows it (`100k 1%`, `100nF/50V`, `1u X7R`) is not part of the number.
pub fn parse_value(s: &str) -> Option<f64> {
    let s = s.trim();
    let s = match s.split_once('/') {
        Some((value, rating)) if rating.trim_end().ends_with('V') => value.trim(),
        _ => s,
    };
    let (first, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    let unit = rest.split_whitespace().next().unwrap_or("");
    // `10 k` and `10 kΩ`: the multiplier belongs to the number.
    if !unit.is_empty() && unit.chars().count() <= 2 && unit.chars().all(char::is_alphabetic) {
        return parse_token(&format!("{first}{unit}"));
    }
    parse_token(first)
}

fn parse_token(s: &str) -> Option<f64> {
    let s = s.trim_end_matches(['Ω', 'F', 'H', 'V', 'A']);
    // `0.5mR`: an R after a multiplier is the unit.
    let s = match s.strip_suffix(['R', 'r']) {
        Some(v) if v.ends_with(['m', 'k', 'K', 'M', 'u', 'µ']) => v,
        _ => s,
    };
    if s.is_empty() {
        return None;
    }
    let mult = |c: char| -> Option<f64> {
        Some(match c {
            'p' => 1e-12,
            'n' => 1e-9,
            'u' | 'µ' => 1e-6,
            'm' => 1e-3,
            'R' | 'r' => 1.0,
            'k' | 'K' => 1e3,
            'M' => 1e6,
            'G' => 1e9,
            _ => return None,
        })
    };
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    // Letter used as decimal point (4k7) or as suffix (10k).
    let idx = s
        .char_indices()
        .find(|(_, c)| c.is_alphabetic() || *c == 'µ')?;
    let m = mult(idx.1)?;
    let (head, tail) = (&s[..idx.0], &s[idx.0 + idx.1.len_utf8()..]);
    let num = if tail.is_empty() {
        head.to_string()
    } else {
        format!("{head}.{tail}")
    };
    let v: f64 = if num.is_empty() || num.starts_with('.') {
        format!("0{num}").parse().ok()?
    } else {
        num.parse().ok()?
    };
    Some(v * m)
}

/// Series resistor for an LED: R = (Vs − Vf) / If.
pub fn led_resistor_ohm(supply_v: f64, forward_v: f64, current_a: f64) -> Result<f64, CalcError> {
    pos("supply voltage", supply_v)?;
    pos("forward voltage", forward_v)?;
    pos("LED current", current_a)?;
    if forward_v >= supply_v {
        return Err(CalcError::InvalidInput(
            "supply must exceed LED forward voltage".into(),
        ));
    }
    Ok((supply_v - forward_v) / current_a)
}

/// Resistor dissipation P = I²R.
pub fn resistor_power_w(current_a: f64, resistance_ohm: f64) -> Result<f64, CalcError> {
    pos("resistance", resistance_ohm)?;
    Ok(current_a * current_a * resistance_ohm)
}

/// Unloaded divider output Vout = Vin · R2 / (R1 + R2).
pub fn divider_vout(vin: f64, r1: f64, r2: f64) -> Result<f64, CalcError> {
    pos("R1", r1)?;
    pos("R2", r2)?;
    Ok(vin * r2 / (r1 + r2))
}

/// Linear regulator dissipation P = (Vin − Vout) · Iout (+ Vin · Iq).
pub fn linear_reg_dissipation_w(vin: f64, vout: f64, iout: f64, iq: f64) -> Result<f64, CalcError> {
    if vin <= vout {
        return Err(CalcError::InvalidInput(
            "input voltage must exceed output voltage".into(),
        ));
    }
    Ok((vin - vout) * iout + vin * iq)
}

/// Junction temperature estimate Tj = Ta + P · θja.
pub fn junction_temp_c(
    ambient_c: f64,
    power_w: f64,
    theta_ja_c_per_w: f64,
) -> Result<f64, CalcError> {
    pos("thetaJA", theta_ja_c_per_w)?;
    Ok(ambient_c + power_w * theta_ja_c_per_w)
}

/// RC time constant τ = R·C (seconds).
pub fn rc_time_constant_s(r: f64, c: f64) -> Result<f64, CalcError> {
    Ok(pos("R", r)? * pos("C", c)?)
}

/// Ideal continuous-conduction buck duty cycle D = Vout / Vin (losses ignored).
pub fn buck_duty_cycle(vin: f64, vout: f64) -> Result<f64, CalcError> {
    pos("input voltage", vin)?;
    pos("output voltage", vout)?;
    if vout >= vin {
        return Err(CalcError::InvalidInput(
            "a buck needs input voltage above output voltage".into(),
        ));
    }
    Ok(vout / vin)
}

/// Ideal buck inductor peak-to-peak ripple current ΔI = (Vin − Vout) · D / (L · fsw).
pub fn buck_inductor_ripple_a(
    vin: f64,
    vout: f64,
    inductance_h: f64,
    switching_hz: f64,
) -> Result<f64, CalcError> {
    let d = buck_duty_cycle(vin, vout)?;
    let l = pos("inductance", inductance_h)?;
    let f = pos("switching frequency", switching_hz)?;
    Ok((vin - vout) * d / (l * f))
}

/// Top resistor of an unloaded divider: R1 = R2 · (Vin / Vout − 1).
pub fn divider_top_ohm(vin: f64, vout: f64, r2: f64) -> Result<f64, CalcError> {
    pos("input voltage", vin)?;
    pos("output voltage", vout)?;
    pos("R2", r2)?;
    if vout >= vin {
        return Err(CalcError::InvalidInput(
            "a divider needs input voltage above output voltage".into(),
        ));
    }
    Ok(r2 * (vin / vout - 1.0))
}

/// Smallest open-drain bus pull-up: Rmin = (Vdd − VOL) / IOL (the driver must reach VOL).
pub fn i2c_pullup_min_ohm(vdd: f64, vol: f64, iol: f64) -> Result<f64, CalcError> {
    pos("bus voltage", vdd)?;
    pos("low-level output voltage", vol)?;
    pos("low-level output current", iol)?;
    if vol >= vdd {
        return Err(CalcError::InvalidInput(
            "bus voltage must exceed the low-level output voltage".into(),
        ));
    }
    Ok((vdd - vol) / iol)
}

/// Largest I²C pull-up: Rmax = tr / (0.8473 · Cb), the RC rise from 0.3 to 0.7 Vdd
/// (ln(0.7 / 0.3) = 0.8473).
pub fn i2c_pullup_max_ohm(rise_time_s: f64, bus_capacitance_f: f64) -> Result<f64, CalcError> {
    let tr = pos("rise time", rise_time_s)?;
    let cb = pos("bus capacitance", bus_capacitance_f)?;
    Ok(tr / ((0.7f64 / 0.3).ln() * cb))
}

/// Each of two equal crystal load capacitors: C = 2 · (CL − Cstray).
pub fn crystal_load_capacitor_f(load_f: f64, stray_f: f64) -> Result<f64, CalcError> {
    pos("crystal load capacitance", load_f)?;
    if !stray_f.is_finite() || stray_f < 0.0 || stray_f >= load_f {
        return Err(CalcError::InvalidInput(
            "stray capacitance must be at least 0 and below the crystal load capacitance".into(),
        ));
    }
    Ok(2.0 * (load_f - stray_f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circuit_block_formulas() {
        let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-3;
        assert!(near(divider_top_ohm(12.0, 3.0, 10e3).unwrap(), 30e3));
        assert!(divider_top_ohm(3.0, 3.0, 10e3).is_err());
        assert!(near(i2c_pullup_min_ohm(3.3, 0.4, 3e-3).unwrap(), 966.67));
        assert!(i2c_pullup_min_ohm(0.4, 0.4, 3e-3).is_err());
        assert!(near(i2c_pullup_max_ohm(300e-9, 100e-12).unwrap(), 3540.7));
        assert!(i2c_pullup_max_ohm(300e-9, 0.0).is_err());
        assert!(near(
            crystal_load_capacitor_f(12e-12, 3e-12).unwrap(),
            18e-12
        ));
        assert!(crystal_load_capacitor_f(12e-12, 12e-12).is_err());
        assert!(crystal_load_capacitor_f(12e-12, -1e-12).is_err());
    }

    #[test]
    fn parses_engineering_notation() {
        assert_eq!(parse_value("10k"), Some(10_000.0));
        assert_eq!(parse_value("4k7"), Some(4_700.0));
        assert_eq!(parse_value("2R2"), Some(2.2));
        assert!((parse_value("100n").unwrap() - 1e-7).abs() < 1e-18);
        assert!((parse_value("4.7u").unwrap() - 4.7e-6).abs() < 1e-18);
        assert_eq!(parse_value("1M"), Some(1e6));
        assert_eq!(parse_value("330"), Some(330.0));
        // Regression: values with a tolerance or a rating behind them were "not numeric".
        assert_eq!(parse_value("100k 1%"), Some(100_000.0));
        assert_eq!(parse_value("100R 0.1%"), Some(100.0));
        assert_eq!(parse_value("0.5mR"), Some(0.0005));
        assert_eq!(parse_value("100nF/50V"), parse_value("100n"));
        assert_eq!(parse_value("470n 50V X7R"), parse_value("470n"));
        assert_eq!(parse_value("10 k"), Some(10_000.0));
        assert_eq!(parse_value("1/4"), None);
        assert_eq!(parse_value("abc"), None);
        assert_eq!(parse_value(""), None);
    }

    #[test]
    fn buck_duty_and_ripple() {
        // 24 V -> 5 V, 10 uH, 400 kHz: D = 0.2083, dI = 19 * 0.2083 / 4 = 0.990 A.
        assert!((buck_duty_cycle(24.0, 5.0).unwrap() - 5.0 / 24.0).abs() < 1e-12);
        let r = buck_inductor_ripple_a(24.0, 5.0, 10e-6, 400e3).unwrap();
        assert!((r - 19.0 * (5.0 / 24.0) / 4.0).abs() < 1e-9);
        assert!(buck_duty_cycle(5.0, 5.0).is_err());
        assert!(buck_inductor_ripple_a(24.0, 5.0, 0.0, 400e3).is_err());
    }

    #[test]
    fn led_and_power() {
        let r = led_resistor_ohm(5.0, 2.0, 0.01).unwrap();
        assert!((r - 300.0).abs() < 1e-9);
        assert!((resistor_power_w(0.01, 300.0).unwrap() - 0.03).abs() < 1e-12);
        assert!(led_resistor_ohm(3.0, 3.3, 0.01).is_err());
    }

    #[test]
    fn regulator_thermal() {
        let p = linear_reg_dissipation_w(5.0, 3.3, 0.5, 0.0).unwrap();
        assert!((p - 0.85).abs() < 1e-12);
        assert!((junction_temp_c(25.0, p, 90.0).unwrap() - 101.5).abs() < 1e-9);
        assert!(linear_reg_dissipation_w(3.3, 5.0, 0.1, 0.0).is_err());
    }

    #[test]
    fn divider() {
        assert!((divider_vout(5.0, 10e3, 10e3).unwrap() - 2.5).abs() < 1e-12);
        assert!((rc_time_constant_s(10e3, 100e-9).unwrap() - 1e-3).abs() < 1e-15);
    }
}
