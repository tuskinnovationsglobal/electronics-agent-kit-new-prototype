//! Typed physical quantities (`PhysicalQuantity` = magnitude + `Unit` + `Tolerance`).
//!
//! Provenance: reused from the earlier EAK prototype, `NijoP/electronics-agent-kit-proto`
//! `eak/crates/eak-units/src/lib.rs` at commit 79f4e9d21f4d0b0577321de165270bebe8bb7db7
//! (same author and project; no separate licence file in that repository, this crate's
//! `MIT OR Apache-2.0` applies). Changes here: the `Micrometre` unit (copper thickness),
//! `in_unit` conversion and `temperature_difference_k`. Recorded in
//! `docs/engineering/INTELLIGENCE_INTEGRATION.md`.
//!
//! Units normalise to SI base units, so equality and comparison are dimensionally
//! unambiguous; cross-dimension operations are errors, never silent.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// A physical dimension. The SI base unit chosen per dimension is noted in the comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Dimension {
    Voltage,           // volt
    Current,           // ampere
    Power,             // watt
    Length,            // metre
    Temperature,       // kelvin
    Frequency,         // hertz
    Time,              // second
    Resistance,        // ohm
    Capacitance,       // farad
    Inductance,        // henry
    ThermalResistance, // kelvin per watt (K/W)
    Area,              // square metre (m²)
    Dimensionless,
}

/// A concrete unit. Each converts to its dimension's SI base via the affine map
/// `si = value * scale + offset` (offset is non-zero only for Celsius).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Unit {
    Volt,
    Millivolt,
    Ampere,
    Milliampere,
    Watt,
    Milliwatt,
    Metre,
    Millimetre,
    Micrometre,
    Mil,
    Kelvin,
    DegreeCelsius,
    Hertz,
    Kilohertz,
    Megahertz,
    Second,
    Millisecond,
    Microsecond,
    Ohm,
    Kilohm,
    Farad,
    Microfarad,
    Nanofarad,
    Picofarad,
    Henry,
    Microhenry,
    Nanohenry,
    KelvinPerWatt,
    SquareMetre,
    SquareCentimetre,
    SquareMillimetre,
    Unitless,
}

impl Unit {
    pub fn dimension(self) -> Dimension {
        use Unit::*;
        match self {
            Volt | Millivolt => Dimension::Voltage,
            Ampere | Milliampere => Dimension::Current,
            Watt | Milliwatt => Dimension::Power,
            Metre | Millimetre | Micrometre | Mil => Dimension::Length,
            Kelvin | DegreeCelsius => Dimension::Temperature,
            Hertz | Kilohertz | Megahertz => Dimension::Frequency,
            Second | Millisecond | Microsecond => Dimension::Time,
            Ohm | Kilohm => Dimension::Resistance,
            Farad | Microfarad | Nanofarad | Picofarad => Dimension::Capacitance,
            Henry | Microhenry | Nanohenry => Dimension::Inductance,
            KelvinPerWatt => Dimension::ThermalResistance,
            SquareMetre | SquareCentimetre | SquareMillimetre => Dimension::Area,
            Unitless => Dimension::Dimensionless,
        }
    }

    fn scale(self) -> f64 {
        use Unit::*;
        match self {
            Volt | Ampere | Watt | Metre | Kelvin | DegreeCelsius | Hertz | Second | Ohm
            | Farad | Henry | KelvinPerWatt | SquareMetre | Unitless => 1.0,
            Millivolt | Milliampere | Milliwatt | Millimetre | Millisecond => 1e-3,
            SquareCentimetre => 1e-4, // 1 cm² = (1e-2 m)² = 1e-4 m²
            Micrometre | Microsecond | Microfarad | Microhenry | SquareMillimetre => 1e-6, // 1 mm² = 1e-6 m²
            Nanofarad | Nanohenry => 1e-9,
            Picofarad => 1e-12,
            Mil => 2.54e-5,
            Kilohertz | Kilohm => 1e3,
            Megahertz => 1e6,
        }
    }

    fn offset(self) -> f64 {
        match self {
            Unit::DegreeCelsius => 273.15,
            _ => 0.0,
        }
    }

    pub fn symbol(self) -> &'static str {
        use Unit::*;
        match self {
            Volt => "V",
            Millivolt => "mV",
            Ampere => "A",
            Milliampere => "mA",
            Watt => "W",
            Milliwatt => "mW",
            Metre => "m",
            Millimetre => "mm",
            Micrometre => "um",
            Mil => "mil",
            Kelvin => "K",
            DegreeCelsius => "degC",
            Hertz => "Hz",
            Kilohertz => "kHz",
            Megahertz => "MHz",
            Second => "s",
            Millisecond => "ms",
            Microsecond => "us",
            Ohm => "ohm",
            Kilohm => "kohm",
            Farad => "F",
            Microfarad => "uF",
            Nanofarad => "nF",
            Picofarad => "pF",
            Henry => "H",
            Microhenry => "uH",
            Nanohenry => "nH",
            KelvinPerWatt => "K/W",
            SquareMetre => "m^2",
            SquareCentimetre => "cm^2",
            SquareMillimetre => "mm^2",
            Unitless => "",
        }
    }
}

/// Tolerance on a [`PhysicalQuantity`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Tolerance {
    None,
    /// Relative fraction, e.g. `Relative(0.05)` == +/-5%.
    Relative(f64),
    /// Absolute bounds expressed in the quantity's own unit.
    Absolute {
        plus: f64,
        minus: f64,
    },
}

/// A typed physical value: magnitude in a [`Unit`], with optional [`Tolerance`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhysicalQuantity {
    pub magnitude: f64,
    pub unit: Unit,
    pub tolerance: Tolerance,
}

/// Error from a dimensionally- or numerically-invalid operation (P9 — no silent errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitError {
    DimensionMismatch {
        left: Dimension,
        right: Dimension,
    },
    /// A magnitude was not a finite number (e.g. NaN), so the quantities cannot be ordered
    /// or compared. Surfaced rather than silently treated as equal.
    NotComparable,
}

impl std::fmt::Display for UnitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnitError::DimensionMismatch { left, right } => {
                write!(f, "dimension mismatch: {left:?} vs {right:?}")
            }
            UnitError::NotComparable => {
                write!(f, "physical quantity has a non-finite (NaN) magnitude")
            }
        }
    }
}
impl std::error::Error for UnitError {}

impl PhysicalQuantity {
    pub fn new(magnitude: f64, unit: Unit) -> Self {
        Self {
            magnitude,
            unit,
            tolerance: Tolerance::None,
        }
    }

    pub fn with_tolerance(magnitude: f64, unit: Unit, tolerance: Tolerance) -> Self {
        Self {
            magnitude,
            unit,
            tolerance,
        }
    }

    pub fn dimension(&self) -> Dimension {
        self.unit.dimension()
    }

    /// Magnitude expressed in the dimension's SI base unit.
    pub fn si_magnitude(&self) -> f64 {
        self.magnitude * self.unit.scale() + self.unit.offset()
    }

    /// Order two quantities of the same dimension; errors across dimensions (P9).
    pub fn try_compare(&self, other: &Self) -> Result<Ordering, UnitError> {
        if self.dimension() != other.dimension() {
            return Err(UnitError::DimensionMismatch {
                left: self.dimension(),
                right: other.dimension(),
            });
        }
        // A NaN magnitude has no ordering — surface it rather than silently calling it Equal.
        self.si_magnitude()
            .partial_cmp(&other.si_magnitude())
            .ok_or(UnitError::NotComparable)
    }

    /// True when both quantities denote the same physical value (within a relative epsilon).
    pub fn same_value(&self, other: &Self) -> Result<bool, UnitError> {
        if self.dimension() != other.dimension() {
            return Err(UnitError::DimensionMismatch {
                left: self.dimension(),
                right: other.dimension(),
            });
        }
        let (x, y) = (self.si_magnitude(), other.si_magnitude());
        if x.is_nan() || y.is_nan() {
            return Err(UnitError::NotComparable);
        }
        let scale = x.abs().max(y.abs()).max(1.0);
        Ok((x - y).abs() <= 1e-9 * scale)
    }

    /// Magnitude converted to `unit` (same dimension only). Absolute temperatures convert
    /// with the Celsius offset; use [`Self::temperature_difference_k`] for a rise.
    pub fn in_unit(&self, unit: Unit) -> Result<f64, UnitError> {
        if self.dimension() != unit.dimension() {
            return Err(UnitError::DimensionMismatch {
                left: self.dimension(),
                right: unit.dimension(),
            });
        }
        let v = (self.si_magnitude() - unit.offset()) / unit.scale();
        if v.is_finite() {
            Ok(v)
        } else {
            Err(UnitError::NotComparable)
        }
    }

    /// A temperature *difference* (a rise) in kelvin. A rise of 10 °C is 10 K, so the
    /// Celsius offset must not be applied; any other dimension is an error.
    pub fn temperature_difference_k(&self) -> Result<f64, UnitError> {
        match self.unit {
            Unit::Kelvin | Unit::DegreeCelsius if self.magnitude.is_finite() => Ok(self.magnitude),
            Unit::Kelvin | Unit::DegreeCelsius => Err(UnitError::NotComparable),
            u => Err(UnitError::DimensionMismatch {
                left: u.dimension(),
                right: Dimension::Temperature,
            }),
        }
    }
}

impl std::fmt::Display for PhysicalQuantity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.magnitude, self.unit.symbol())
    }
}

/// Parse an engineering value such as `10k`, `4k7`, `2R2`, `100n`, `4.7u`, `1M`, `0R`, `R005`,
/// `0.5mR` or `10 mOhm`.
pub fn parse_value(s: &str) -> Option<f64> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let cut = ["ohms", "ohm"].iter().find(|w| lower.ends_with(*w));
    let s = &s[..s.len() - cut.map_or(0, |w| w.len())];
    let s = s.trim().trim_end_matches(['Ω', 'F', 'H', 'V', 'A']).trim();
    // The R of `0.5mR` and `10kR` is the unit; in `0R` and `2R2` it is the decimal point.
    let s = match s.strip_suffix(['R', 'r']) {
        Some(rest) if rest.ends_with(['m', 'k', 'K', 'M']) => rest,
        _ => s,
    };
    if !s.chars().any(|c| c.is_ascii_digit()) {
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
    let head = head.trim_end();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millivolts_normalize_to_volts() {
        let a = PhysicalQuantity::new(3300.0, Unit::Millivolt);
        let b = PhysicalQuantity::new(3.3, Unit::Volt);
        assert!((a.si_magnitude() - 3.3).abs() < 1e-9);
        assert!(a.same_value(&b).unwrap());
    }

    #[test]
    fn cross_dimension_compare_is_error() {
        let v = PhysicalQuantity::new(5.0, Unit::Volt);
        let i = PhysicalQuantity::new(5.0, Unit::Ampere);
        assert!(v.try_compare(&i).is_err());
        assert!(v.same_value(&i).is_err());
    }

    #[test]
    fn mil_and_celsius_convert() {
        let m = PhysicalQuantity::new(1.0, Unit::Mil);
        assert!((m.si_magnitude() - 2.54e-5).abs() < 1e-12);
        let c = PhysicalQuantity::new(25.0, Unit::DegreeCelsius);
        assert!((c.si_magnitude() - 298.15).abs() < 1e-9);
    }

    #[test]
    fn power_budget_ordering() {
        let limit = PhysicalQuantity::new(5.0, Unit::Watt);
        let measured = PhysicalQuantity::new(4200.0, Unit::Milliwatt);
        assert_eq!(measured.try_compare(&limit).unwrap(), Ordering::Less);
    }

    #[test]
    fn thermal_resistance_dimension_and_no_offset() {
        // K/W is a ratio of a temperature *difference* to power — a base unit with NO Celsius-style
        // offset, so si_magnitude is the value itself.
        let theta = PhysicalQuantity::new(50.0, Unit::KelvinPerWatt);
        assert_eq!(theta.dimension(), Dimension::ThermalResistance);
        assert!((theta.si_magnitude() - 50.0).abs() < 1e-9);
        assert_eq!(Unit::KelvinPerWatt.symbol(), "K/W");
    }

    #[test]
    fn area_units_normalize_to_square_metres() {
        // 1 mm² = 1e-6 m², 1 cm² = 1e-4 m², 1 m² is the base.
        assert!(
            (PhysicalQuantity::new(1.0, Unit::SquareMillimetre).si_magnitude() - 1e-6).abs()
                < 1e-18
        );
        assert!(
            (PhysicalQuantity::new(1.0, Unit::SquareCentimetre).si_magnitude() - 1e-4).abs()
                < 1e-16
        );
        assert!((PhysicalQuantity::new(1.0, Unit::SquareMetre).si_magnitude() - 1.0).abs() < 1e-12);
        // 100 mm² equals 1 cm² across the two area units.
        let a = PhysicalQuantity::new(100.0, Unit::SquareMillimetre);
        let b = PhysicalQuantity::new(1.0, Unit::SquareCentimetre);
        assert!(a.same_value(&b).unwrap());
        for u in [
            Unit::SquareMillimetre,
            Unit::SquareCentimetre,
            Unit::SquareMetre,
        ] {
            assert_eq!(u.dimension(), Dimension::Area);
        }
    }

    #[test]
    fn micrometre_and_conversion() {
        let t = PhysicalQuantity::new(35.0, Unit::Micrometre);
        assert!((t.in_unit(Unit::Millimetre).unwrap() - 0.035).abs() < 1e-12);
        assert!(t.in_unit(Unit::Volt).is_err());
        let c = PhysicalQuantity::new(25.0, Unit::DegreeCelsius);
        assert!((c.in_unit(Unit::Kelvin).unwrap() - 298.15).abs() < 1e-9);
    }

    #[test]
    fn temperature_rise_has_no_celsius_offset() {
        let rise = PhysicalQuantity::new(10.0, Unit::DegreeCelsius);
        assert_eq!(rise.temperature_difference_k().unwrap(), 10.0);
        assert!(PhysicalQuantity::new(10.0, Unit::Volt)
            .temperature_difference_k()
            .is_err());
    }

    #[test]
    fn thermal_resistance_never_compares_to_a_temperature() {
        // A θ in K/W and a temperature in K are different dimensions — comparison is a type error,
        // never a silent kelvin-vs-K/W confusion (P9).
        let theta = PhysicalQuantity::new(50.0, Unit::KelvinPerWatt);
        let temp = PhysicalQuantity::new(50.0, Unit::Kelvin);
        assert!(theta.try_compare(&temp).is_err());
    }
}
