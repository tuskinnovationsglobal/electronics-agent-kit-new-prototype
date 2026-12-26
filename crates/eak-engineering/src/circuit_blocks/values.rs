//! Preferred values (IEC 60063) and value text for the parts a circuit block places.

use super::BlockError;

const E24: [f64; 24] = [
    1.0, 1.1, 1.2, 1.3, 1.5, 1.6, 1.8, 2.0, 2.2, 2.4, 2.7, 3.0, 3.3, 3.6, 3.9, 4.3, 4.7, 5.1, 5.6,
    6.2, 6.8, 7.5, 8.2, 9.1,
];
const E6: [f64; 6] = [1.0, 1.5, 2.2, 3.3, 4.7, 6.8];

/// A preferred-number series of IEC 60063.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Series {
    /// 20 % spacing: ceramic capacitors in stock values.
    E6,
    /// 5 % values.
    E24,
    /// 1 % values: 10^(n/96) rounded to three significant figures.
    E96,
}

impl Series {
    fn mantissas(self) -> Vec<f64> {
        match self {
            Series::E6 => E6.to_vec(),
            Series::E24 => E24.to_vec(),
            Series::E96 => (0..96)
                .map(|n| (10f64.powf(f64::from(n) / 96.0) * 100.0).round() / 100.0)
                .collect(),
        }
    }

    /// Every series value within a decade either side of `v`, ascending.
    fn around(self, v: f64) -> Result<Vec<f64>, BlockError> {
        if !(v.is_finite() && v > 0.0) {
            return Err(BlockError::Invalid(format!(
                "{v} is not a positive value to round to a preferred number"
            )));
        }
        let decade = v.log10().floor() as i32;
        let mantissas = self.mantissas();
        Ok((decade - 1..=decade + 1)
            .flat_map(|d| mantissas.iter().map(move |m| m * 10f64.powi(d)))
            .collect())
    }

    /// The series value with the smallest ratio to `v`.
    pub fn nearest(self, v: f64) -> Result<f64, BlockError> {
        let off = |x: &f64| (x / v).ln().abs();
        let all = self.around(v)?;
        Ok(all
            .into_iter()
            .min_by(|a, b| off(a).total_cmp(&off(b)))
            .unwrap_or(v))
    }

    /// The largest series value that is not above `v`.
    pub fn at_most(self, v: f64) -> Result<f64, BlockError> {
        let all = self.around(v)?;
        Ok(all
            .into_iter()
            .rev()
            .find(|x| *x <= v * (1.0 + 1e-9))
            .unwrap_or(v))
    }

    /// The smallest series value that is not below `v`.
    pub fn at_least(self, v: f64) -> Result<f64, BlockError> {
        let all = self.around(v)?;
        Ok(all
            .into_iter()
            .find(|x| *x >= v * (1.0 - 1e-9))
            .unwrap_or(v))
    }
}

/// `v` with up to three decimals and an SI prefix from `prefixes` (largest first).
fn with_prefix(v: f64, prefixes: &[(f64, &str)]) -> String {
    let (scale, prefix) = prefixes
        .iter()
        .find(|(s, _)| v / s >= 1.0 - 1e-6)
        .or(prefixes.last())
        .copied()
        .unwrap_or((1.0, ""));
    let text = format!("{:.3}", v / scale);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}{prefix}")
}

/// Resistor value text, e.g. `5.1k`.
pub fn ohm_text(v: f64) -> String {
    if v < 0.1 {
        return with_prefix(v, &[(1e-3, "m")]);
    }
    with_prefix(v, &[(1e6, "M"), (1e3, "k"), (1.0, "")])
}

/// Capacitor value text, e.g. `100n`.
pub fn farad_text(v: f64) -> String {
    with_prefix(v, &[(1e-6, "u"), (1e-9, "n"), (1e-12, "p")])
}

/// Inductor value text, e.g. `4.7u`.
pub fn henry_text(v: f64) -> String {
    with_prefix(v, &[(1e-3, "m"), (1e-6, "u"), (1e-9, "n")])
}

/// Frequency text, e.g. `16MHz`.
pub fn hertz_text(v: f64) -> String {
    let text = with_prefix(v, &[(1e6, "M"), (1e3, "k"), (1.0, "")]);
    format!("{text}Hz")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::parse_value;

    fn close(a: f64, b: f64) -> bool {
        (a / b - 1.0).abs() < 1e-9
    }

    #[test]
    fn preferred_values() {
        assert!(close(Series::E24.nearest(1850.0).unwrap(), 1800.0));
        assert!(close(Series::E24.at_least(130.0).unwrap(), 130.0));
        assert!(close(Series::E24.at_least(131.0).unwrap(), 150.0));
        assert!(close(Series::E24.at_most(465.0).unwrap(), 430.0));
        assert!(close(Series::E24.at_most(100.0).unwrap(), 100.0));
        assert!(close(Series::E24.at_least(9500.0).unwrap(), 10_000.0));
        assert!(close(Series::E96.nearest(31_000.0).unwrap(), 30_900.0));
        assert!(close(Series::E6.nearest(100e-9).unwrap(), 100e-9));
        assert!(Series::E24.nearest(0.0).is_err());
        assert!(Series::E24.nearest(f64::NAN).is_err());
    }

    #[test]
    fn value_text_reads_back() {
        for (v, text) in [
            (5100.0, "5.1k"),
            (330.0, "330"),
            (1e6, "1M"),
            (49_900.0, "49.9k"),
            (0.22, "0.22"),
            (0.01, "10m"),
        ] {
            assert_eq!(ohm_text(v), text);
            assert!(close(parse_value(text).unwrap(), v));
        }
        for (v, text) in [
            (100e-9, "100n"),
            (4.7e-6, "4.7u"),
            (1e-6, "1u"),
            (18e-12, "18p"),
        ] {
            assert_eq!(farad_text(v), text);
            assert!(close(parse_value(text).unwrap(), v));
        }
        assert_eq!(hertz_text(16e6), "16MHz");
        assert_eq!(hertz_text(32_768.0), "32.768kHz");
    }
}
