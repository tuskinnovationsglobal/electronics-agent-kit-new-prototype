//! Characteristic impedance of a track from the board stack-up (closed-form estimates).
//!
//! Models (public closed-form approximations, written from the published equations):
//!
//! * surface microstrip (outer layer over the adjacent plane), IPC-2141A eq. 4-1:
//!   `Z0 = 87 / sqrt(er + 1.41) * ln(5.98 h / (0.8 w + t))`, valid for `0.1 <= w/h <= 2.0`, `1 <= er <= 15`;
//! * symmetric stripline (inner layer centred between two planes), IPC-2141A eq. 4-5:
//!   `Z0 = 60 / sqrt(er) * ln(4 b / (0.67 pi (0.8 w + t)))`, valid for `w/b < 0.35`, `t/b < 0.25`;
//! * asymmetric (offset) stripline, IPC-D-317A eq. 5.38a:
//!   `Z0 = 80 / sqrt(er) * ln(1.9 (2 h1 + t) / (0.8 w + t)) * (1 - h1 / (4 h2))` with `h1 <= h2` the
//!   distances to the two planes, valid for `0.1 < w/h1 < 2`, `t/h1 < 0.25`, `1 < er < 15`;
//! * embedded microstrip (one plane, dielectric above the track), IPC-D-317A:
//!   `Z0 = 56 / sqrt(er') * ln(5.98 h / (0.8 w + t))`, `er' = er (1 - exp(-1.55 H / h))` with `H` the
//!   height of the dielectric surface over the plane, valid for `H > 1.2 h`, `1 < er < 15`. The
//!   source gives no width range; the surface microstrip's `0.1 <= w/h <= 2` is applied;
//! * edge-coupled differential, IPC-2141A eq. 4-9 / 4-10:
//!   microstrip `Zdiff = 2 Z0 (1 - 0.48 exp(-0.96 s/h))`, stripline `Zdiff = 2 Z0 (1 - 0.347 exp(-2.9 s/b))`;
//! * edge-coupled offset stripline: eq. 4-10 applied to the symmetric line each plane would make
//!   on its own (`b = 2 h1 + t` and `b = 2 h2 + t`), the two halves in parallel. This superposition
//!   is EAK's own step, not a published equation; it equals eq. 4-10 when the planes are equidistant;
//! * an inner layer between two dielectrics (a core on one side, a prepreg on the other, ADR-0130):
//!   the equations above with an effective permittivity. A quasi-TEM line has
//!   `Z0 = Z0(air) / sqrt(er_eff)`, `er_eff = C / C(air)`. With the strip in the boundary plane of the
//!   two dielectrics the capacitances to the two planes add, so `er_eff` is the mean of the two
//!   permittivities weighted with the capacitance of each side (each side half of the symmetric line
//!   its plane would make, eq. 4-5). For equal distances and a thin strip this is exact:
//!   `(er1 + er2) / 2`, because the boundary is a line of symmetry of the field. Dielectrics one
//!   behind the other on the way to one plane are capacitors in series: `sum(d) / sum(d / er)`.
//!   Capacitance never falls when a permittivity rises (Thomson's theorem), so the impedance lies
//!   between those of the whole cross-section filled with the highest and with the lowest one: that
//!   range is given with the value. Above [`MAX_ER_RATIO`] between them the answer is `Unknown`.
//!
//! `h` is the dielectric to the reference plane, `t` the copper thickness (oz x 34.8 µm), `b` the
//! plane-to-plane spacing, `s` the edge-to-edge gap. All come from the EAK-IR stack-up; a missing
//! or unusable input (no adjacent plane, zero thickness, no permittivity, geometry outside the
//! formula's validity) makes the result `Unknown` with that input named. A width is never
//! guessed. These are estimates (typically within ±10 % of a field solver inside their validity
//! range); the fabricator's controlled-impedance stack-up is authoritative.
//!
//! Where two signal layers share a pair of planes (dual stripline), each is an offset stripline
//! and the other signal layer is ignored: route the two at right angles. Solder mask over an outer
//! track is ignored too: it is thinner than the embedded model's range, and typically lowers Z0
//! by a few ohms.

use eak_core::geom::segment_segment_distance;
use eak_core::{CopperLayer, LayerKind, Nm, Stackup, StackupLayer, Track, COPPER_UM_PER_OZ};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const MICROSTRIP: &str =
    "IPC-2141A eq. 4-1 surface microstrip: Z0 = 87/sqrt(er+1.41) ln(5.98h/(0.8w+t))";
pub const STRIPLINE: &str =
    "IPC-2141A eq. 4-5 symmetric stripline: Z0 = 60/sqrt(er) ln(4b/(0.67 pi (0.8w+t)))";
pub const OFFSET_STRIPLINE: &str =
    "IPC-D-317A eq. 5.38a asymmetric stripline: Z0 = 80/sqrt(er) ln(1.9(2h1+t)/(0.8w+t)) (1 - h1/(4h2))";
pub const EMBEDDED_MICROSTRIP: &str =
    "IPC-D-317A embedded microstrip: Z0 = 56/sqrt(er') ln(5.98h/(0.8w+t)), er' = er(1 - exp(-1.55H/h))";
pub const DIFF_MICROSTRIP: &str =
    "IPC-2141A eq. 4-9 edge-coupled microstrip: Zdiff = 2 Z0 (1 - 0.48 exp(-0.96 s/h))";
pub const DIFF_STRIPLINE: &str =
    "IPC-2141A eq. 4-10 edge-coupled stripline: Zdiff = 2 Z0 (1 - 0.347 exp(-2.9 s/b))";
pub const MIXED_DIELECTRIC: &str =
    "effective permittivity of the dielectrics above and below, weighted with the capacitance to each plane (ADR-0130)";
pub const MIXED_COVER: &str =
    "middle of the values for the lowest and the highest permittivity around the track (ADR-0130)";
/// Largest ratio between the permittivities around a track that is modelled. The value is then
/// known to within about 10 %, no worse than the closed-form equations themselves; a core and a
/// prepreg of the FR-4 family are near 1.05, a hydrocarbon laminate on FR-4 near 1.3.
pub const MAX_ER_RATIO: f64 = 1.44;
pub const DIFF_OFFSET_STRIPLINE: &str =
    "edge-coupled offset stripline: IPC-2141A eq. 4-10 for each plane, halves in parallel (EAK superposition)";

/// Cross-section of a track on one layer, in mm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Geometry {
    /// Outer layer over one plane at `h`.
    Microstrip { h_mm: f64, t_mm: f64, er: f64 },
    /// Inner layer centred between two planes `b` apart.
    Stripline { b_mm: f64, t_mm: f64, er: f64 },
    /// Inner layer between two planes, `h1` from the nearer and `h2` from the farther one.
    OffsetStripline {
        h1_mm: f64,
        h2_mm: f64,
        t_mm: f64,
        er: f64,
    },
    /// Inner layer `h` from its only plane, under dielectric that ends `surface` above the plane.
    EmbeddedMicrostrip {
        h_mm: f64,
        surface_mm: f64,
        t_mm: f64,
        er: f64,
    },
    /// Inner layer between two planes with different dielectrics towards them: `h1` and `er1` to
    /// the nearer plane, `h2` and `er2` to the farther one.
    MixedStripline {
        h1_mm: f64,
        h2_mm: f64,
        t_mm: f64,
        er1: f64,
        er2: f64,
        /// Lowest and highest permittivity of any dielectric between the planes.
        er_min: f64,
        er_max: f64,
    },
    /// Embedded microstrip whose cover is not the dielectric it stands on.
    MixedEmbeddedMicrostrip {
        h_mm: f64,
        surface_mm: f64,
        t_mm: f64,
        er_min: f64,
        er_max: f64,
    },
}

/// An impedance figure or the reason it cannot be given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Estimate {
    Known {
        ohm: f64,
        formula: String,
        geometry: Geometry,
        /// Between two dielectrics: the lowest and highest value their permittivities allow. The
        /// tolerance of the equation itself comes on top.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_ohm: Option<[f64; 2]>,
    },
    /// Not computed: `missing` names the input that is absent or outside the model.
    Unknown { missing: String },
}

impl Estimate {
    pub fn ohm(&self) -> Option<f64> {
        match self {
            Estimate::Known { ohm, .. } => Some(*ohm),
            Estimate::Unknown { .. } => None,
        }
    }
}

/// A width (or gap) sized for a target impedance, or why it cannot be sized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Sizing {
    Known {
        value: Nm,
        /// Impedance the rounded value gives.
        achieved_ohm: f64,
        formula: String,
        geometry: Geometry,
        /// As in [`Estimate::Known`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_ohm: Option<[f64; 2]>,
    },
    Unknown {
        missing: String,
    },
}

fn unknown(why: impl Into<String>) -> Estimate {
    Estimate::Unknown {
        missing: why.into(),
    }
}

fn copper_mm(l: &StackupLayer) -> f64 {
    l.copper_oz * COPPER_UM_PER_OZ / 1000.0
}

/// Thickness (mm) and permittivity of the dielectric below `l`.
fn dielectric_below(l: &StackupLayer) -> Result<(f64, f64), String> {
    if l.dielectric_after_um == 0 {
        return Err(format!("dielectric thickness below {}", l.layer.name()));
    }
    if !(l.er.is_finite() && l.er > 1.0) {
        return Err(format!(
            "dielectric permittivity (er) below {}",
            l.layer.name()
        ));
    }
    Ok((f64::from(l.dielectric_after_um) / 1000.0, l.er))
}

/// What lies from an inner layer outwards, up or down.
struct Reach {
    /// Distance to the nearest plane, or to the dielectric surface if there is none.
    mm: f64,
    /// Of the dielectrics on the way, one behind the other.
    er: f64,
    er_min: f64,
    er_max: f64,
    plane: bool,
    /// The plane is the very next copper layer.
    adjacent: bool,
}

/// Walk from inner layer `i` to the nearest plane, across signal layers, or to the surface.
fn reach(st: &Stackup, i: usize, up: bool) -> Result<Reach, String> {
    let end = if up { 0 } else { st.layers.len() - 1 };
    let (mut j, mut mm) = (i, 0.0);
    // Dielectric thickness, the same over permittivity, and the extremes.
    let (mut depth, mut series) = (0.0, 0.0);
    let (mut er_min, mut er_max) = (f64::INFINITY, 0.0f64);
    let mut plane = false;
    while j != end && !plane {
        let owner = if up { j - 1 } else { j };
        j = if up { j - 1 } else { j + 1 };
        let (gap, e) = dielectric_below(&st.layers[owner])?;
        mm += gap;
        depth += gap;
        series += gap / e;
        er_min = er_min.min(e);
        er_max = er_max.max(e);
        plane = st.layers[j].kind == LayerKind::Plane;
        if !plane && j != end {
            mm += copper_mm(&st.layers[j]);
        }
    }
    if series <= 0.0 {
        return Err("a dielectric next to the layer".into());
    }
    let one = er_max - er_min <= ONE_ER;
    Ok(Reach {
        mm,
        er: if one { er_max } else { depth / series },
        er_min,
        er_max,
        plane,
        adjacent: plane && j.abs_diff(i) == 1,
    })
}

/// Permittivities this close are the same.
const ONE_ER: f64 = 1e-9;

impl Geometry {
    /// Distance to the nearest reference plane (mm).
    pub fn plane_mm(&self) -> f64 {
        match *self {
            Geometry::Microstrip { h_mm, .. } | Geometry::EmbeddedMicrostrip { h_mm, .. } => h_mm,
            Geometry::Stripline { b_mm, t_mm, .. } => (b_mm - t_mm) / 2.0,
            Geometry::OffsetStripline { h1_mm, .. } | Geometry::MixedStripline { h1_mm, .. } => {
                h1_mm
            }
            Geometry::MixedEmbeddedMicrostrip { h_mm, .. } => h_mm,
        }
    }

    /// The lowest and highest permittivity around the track, where there is more than one.
    pub fn mixed(&self) -> Option<(f64, f64)> {
        match *self {
            Geometry::MixedStripline { er_min, er_max, .. }
            | Geometry::MixedEmbeddedMicrostrip { er_min, er_max, .. } => Some((er_min, er_max)),
            _ => None,
        }
    }

    /// The same cross-section with `er` everywhere, where there is more than one permittivity.
    fn filled_with(&self, er: f64) -> Geometry {
        match *self {
            Geometry::MixedStripline {
                h1_mm, h2_mm, t_mm, ..
            } => between_planes(h1_mm, h2_mm, t_mm, er),
            Geometry::MixedEmbeddedMicrostrip {
                h_mm,
                surface_mm,
                t_mm,
                ..
            } => Geometry::EmbeddedMicrostrip {
                h_mm,
                surface_mm,
                t_mm,
                er,
            },
            g => g,
        }
    }
}

/// Stripline: symmetric when the two planes are within 10 % of equal distance, else offset.
fn between_planes(h1_mm: f64, h2_mm: f64, t_mm: f64, er: f64) -> Geometry {
    if h2_mm - h1_mm <= 0.1 * h2_mm {
        return Geometry::Stripline {
            b_mm: h1_mm + h2_mm + t_mm,
            t_mm,
            er,
        };
    }
    Geometry::OffsetStripline {
        h1_mm,
        h2_mm,
        t_mm,
        er,
    }
}

/// An estimate between two dielectrics: `f` for the effective permittivity, with the values for the
/// lowest and the highest one as its range.
fn between_dielectrics(
    g: Geometry,
    width_nm: Nm,
    (er_min, er_max): (f64, f64),
    f: impl Fn(Geometry) -> Estimate,
) -> Estimate {
    let ends = (f(g.filled_with(er_max)), f(g.filled_with(er_min)));
    let (lowest, highest) = match ends {
        (Estimate::Known { ohm: a, .. }, Estimate::Known { ohm: b, .. }) => (a, b),
        (Estimate::Unknown { missing }, _) | (_, Estimate::Unknown { missing }) => {
            return Estimate::Unknown { missing }
        }
    };
    let (er, how) = match g {
        Geometry::MixedStripline {
            h1_mm,
            h2_mm,
            t_mm,
            er1,
            er2,
            ..
        } => {
            let w = width_nm as f64 / 1e6;
            let side = |h: f64| 1.0 / stripline_ln(2.0 * h + t_mm, w, t_mm);
            let (c1, c2) = (side(h1_mm), side(h2_mm));
            ((er1 * c1 + er2 * c2) / (c1 + c2), MIXED_DIELECTRIC)
        }
        // How much of the field the cover takes depends on the width: the middle of the range.
        _ => {
            let root = 2.0 / (1.0 / er_min.sqrt() + 1.0 / er_max.sqrt());
            (root * root, MIXED_COVER)
        }
    };
    match f(g.filled_with(er)) {
        Estimate::Known { ohm, formula, .. } => Estimate::Known {
            ohm,
            formula: format!("{formula}; er {er:.3}: {how}"),
            geometry: g,
            range_ohm: Some([lowest, highest]),
        },
        unknown => unknown,
    }
}

/// The cross-section of `layer`: microstrip on an outer layer whose neighbour is a plane; on an
/// inner layer next to a plane, stripline (symmetric when the two planes are within 10 % of equal
/// distance, else offset) or, with a plane on one side only, embedded microstrip.
pub fn geometry(st: &Stackup, layer: CopperLayer) -> Result<Geometry, String> {
    let Some(i) = st.index_of(layer) else {
        return Err(format!("layer {} in the stack-up", layer.name()));
    };
    let n = st.layers.len();
    if n < 2 {
        return Err("a stack-up with at least two copper layers".into());
    }
    let l = &st.layers[i];
    if !(l.copper_oz.is_finite() && l.copper_oz > 0.0) {
        return Err(format!("copper weight of {}", layer.name()));
    }
    let t_mm = copper_mm(l);
    if i == 0 || i + 1 == n {
        // The neighbour, and the upper of the two layers, which records the dielectric between.
        let (next, owner) = if i == 0 { (1, 0) } else { (n - 2, n - 2) };
        if st.layers[next].kind != LayerKind::Plane {
            return Err(format!(
                "reference plane next to {}: {} is a signal layer (declare it a plane if it is solid copper)",
                layer.name(),
                st.layers[next].layer.name()
            ));
        }
        let (h_mm, er) = dielectric_below(&st.layers[owner])?;
        return Ok(Geometry::Microstrip { h_mm, t_mm, er });
    }
    let (up, down) = (reach(st, i, true)?, reach(st, i, false)?);
    if !(up.adjacent || down.adjacent) {
        return Err(format!(
            "reference plane next to {}: {} and {} are signal layers (declare one a plane if it is solid copper)",
            layer.name(),
            st.layers[i - 1].layer.name(),
            st.layers[i + 1].layer.name()
        ));
    }
    let (er_min, er_max) = (up.er_min.min(down.er_min), up.er_max.max(down.er_max));
    if er_max / er_min > MAX_ER_RATIO {
        return Err(format!(
            "permittivities around {} within a factor of {MAX_ER_RATIO} of each other: {er_min} and {er_max} (mixed dielectric is modelled up to that)",
            layer.name()
        ));
    }
    let one = er_max - er_min <= ONE_ER;
    if !(up.plane && down.plane) {
        let (plane, cover) = if up.plane { (up, down) } else { (down, up) };
        let (h_mm, surface_mm) = (plane.mm, plane.mm + t_mm + cover.mm);
        return Ok(match one {
            true => Geometry::EmbeddedMicrostrip {
                h_mm,
                surface_mm,
                t_mm,
                er: er_max,
            },
            false => Geometry::MixedEmbeddedMicrostrip {
                h_mm,
                surface_mm,
                t_mm,
                er_min,
                er_max,
            },
        });
    }
    let (near, far) = if up.mm <= down.mm {
        (up, down)
    } else {
        (down, up)
    };
    if one {
        return Ok(between_planes(near.mm, far.mm, t_mm, er_max));
    }
    Ok(Geometry::MixedStripline {
        h1_mm: near.mm,
        h2_mm: far.mm,
        t_mm,
        er1: near.er,
        er2: far.er,
        er_min,
        er_max,
    })
}

/// `ln(4 b / (0.67 pi (0.8 w + t)))` of the symmetric stripline (IPC-2141A eq. 4-5).
fn stripline_ln(b: f64, w: f64, t: f64) -> f64 {
    (4.0 * b / (0.67 * PI * (0.8 * w + t))).ln()
}

/// Single-ended impedance of a `width_nm` track in `g`, inside the formula's validity range.
pub fn z0(g: Geometry, width_nm: Nm) -> Estimate {
    if width_nm <= 0 {
        return unknown("a positive track width");
    }
    if let Some(ends) = g.mixed() {
        return between_dielectrics(g, width_nm, ends, |g| z0(g, width_nm));
    }
    let w = width_nm as f64 / 1e6;
    match g {
        Geometry::Microstrip {
            h_mm: h,
            t_mm: t,
            er,
        } => {
            if !(0.1..=2.0).contains(&(w / h)) || !(1.0..=15.0).contains(&er) {
                return unknown(format!(
                    "geometry inside the microstrip model's validity (0.1 <= w/h <= 2, 1 <= er <= 15): w/h = {:.3}, er = {er}",
                    w / h
                ));
            }
            Estimate::Known {
                ohm: 87.0 / (er + 1.41).sqrt() * (5.98 * h / (0.8 * w + t)).ln(),
                formula: MICROSTRIP.into(),
                geometry: g,
                range_ohm: None,
            }
        }
        Geometry::Stripline {
            b_mm: b,
            t_mm: t,
            er,
        } => {
            if w / b >= 0.35 || t / b >= 0.25 {
                return unknown(format!(
                    "geometry inside the stripline model's validity (w/b < 0.35, t/b < 0.25): w/b = {:.3}, t/b = {:.3}",
                    w / b,
                    t / b
                ));
            }
            Estimate::Known {
                ohm: 60.0 / er.sqrt() * stripline_ln(b, w, t),
                formula: STRIPLINE.into(),
                geometry: g,
                range_ohm: None,
            }
        }
        Geometry::OffsetStripline {
            h1_mm: h1,
            h2_mm: h2,
            t_mm: t,
            er,
        } => {
            let near = 0.1..=2.0;
            if !near.contains(&(w / h1)) || t / h1 >= 0.25 || !(1.0..=15.0).contains(&er) {
                return unknown(format!(
                    "geometry inside the offset stripline model's validity (0.1 <= w/h1 <= 2, t/h1 < 0.25, 1 <= er <= 15): w/h1 = {:.3}, t/h1 = {:.3}, er = {er}",
                    w / h1,
                    t / h1
                ));
            }
            let ln = (1.9 * (2.0 * h1 + t) / (0.8 * w + t)).ln();
            Estimate::Known {
                ohm: 80.0 / er.sqrt() * ln * (1.0 - h1 / (4.0 * h2)),
                formula: OFFSET_STRIPLINE.into(),
                geometry: g,
                range_ohm: None,
            }
        }
        Geometry::EmbeddedMicrostrip {
            h_mm: h,
            surface_mm: surface,
            t_mm: t,
            er,
        } => {
            let ratio = surface / h;
            let near = 0.1..=2.0;
            if !near.contains(&(w / h)) || ratio <= 1.2 || !(1.0..=15.0).contains(&er) {
                return unknown(format!(
                    "geometry inside the embedded microstrip model's validity (0.1 <= w/h <= 2, H/h > 1.2, 1 <= er <= 15): w/h = {:.3}, H/h = {ratio:.3}, er = {er}",
                    w / h
                ));
            }
            let covered = er * (1.0 - (-1.55 * ratio).exp());
            Estimate::Known {
                ohm: 56.0 / covered.sqrt() * (5.98 * h / (0.8 * w + t)).ln(),
                formula: EMBEDDED_MICROSTRIP.into(),
                geometry: g,
                range_ohm: None,
            }
        }
        // Handled above.
        Geometry::MixedStripline { .. } | Geometry::MixedEmbeddedMicrostrip { .. } => {
            unknown("one permittivity")
        }
    }
}

/// Edge-to-edge distance between two tracks (nm); ≤ 0 when they touch.
pub fn track_gap(a: &Track, b: &Track) -> f64 {
    let (pa, pb) = (a.path(), b.path());
    let mut best = f64::INFINITY;
    for s in pa.windows(2) {
        for t in pb.windows(2) {
            best = best.min(segment_segment_distance(s[0], s[1], t[0], t[1]));
        }
    }
    best - (a.width + b.width) as f64 / 2.0
}

/// The coupled tracks of a pair as DRC-026 and the router judge them: each positive track with a
/// negative one on its layer within twice the pair `gap`, the nearest such track, and the
/// estimate in ohm or the input it lacks.
pub fn coupled_tracks<'a>(
    st: &Stackup,
    gap: Option<Nm>,
    pos: &[&'a Track],
    neg: &[&'a Track],
) -> Vec<(&'a Track, &'a Track, Result<f64, String>)> {
    let mut out = vec![];
    for &a in pos {
        let reach = 2.0 * gap.unwrap_or(a.width) as f64;
        let on_layer = neg.iter().filter(|b| b.layer == a.layer);
        let near = on_layer.map(|&b| (track_gap(a, b), b));
        let coupled_to = near.filter(|(g, _)| *g <= reach);
        let Some((g, b)) = coupled_to.min_by(|x, y| x.0.total_cmp(&y.0)) else {
            continue;
        };
        let est = geometry(st, a.layer).map(|geo| zdiff(geo, a.width, g as Nm));
        let ohm = match est {
            Err(missing) | Ok(Estimate::Unknown { missing }) => Err(missing),
            Ok(Estimate::Known { ohm, .. }) => Ok(ohm),
        };
        out.push((a, b, ohm));
    }
    out
}

/// Differential impedance of two `width_nm` tracks `gap_nm` apart (edge to edge) in `g`.
pub fn zdiff(g: Geometry, width_nm: Nm, gap_nm: Nm) -> Estimate {
    if gap_nm <= 0 {
        return unknown("a positive pair gap");
    }
    if let Some(ends) = g.mixed() {
        return between_dielectrics(g, width_nm, ends, |g| zdiff(g, width_nm, gap_nm));
    }
    let s = gap_nm as f64 / 1e6;
    let (ohm, formula, single) = match (z0(g, width_nm), g) {
        (Estimate::Known { ohm, .. }, Geometry::Microstrip { h_mm, .. }) => (
            2.0 * ohm * (1.0 - 0.48 * (-0.96 * s / h_mm).exp()),
            DIFF_MICROSTRIP,
            MICROSTRIP,
        ),
        (Estimate::Known { ohm, .. }, Geometry::Stripline { b_mm, .. }) => (
            2.0 * ohm * (1.0 - 0.347 * (-2.9 * s / b_mm).exp()),
            DIFF_STRIPLINE,
            STRIPLINE,
        ),
        (
            Estimate::Known { ohm, .. },
            Geometry::OffsetStripline {
                h1_mm: h1,
                h2_mm: h2,
                t_mm: t,
                ..
            },
        ) => {
            let w = width_nm as f64 / 1e6;
            // Each plane's half: its symmetric line's relative impedance, alone and coupled.
            let half = |h: f64| {
                let b = 2.0 * h + t;
                let alone = stripline_ln(b, w, t);
                (alone, alone * (1.0 - 0.347 * (-2.9 * s / b).exp()))
            };
            let parallel = |x: f64, y: f64| x * y / (x + y);
            let ((a1, c1), (a2, c2)) = (half(h1), half(h2));
            (
                2.0 * ohm * parallel(c1, c2) / parallel(a1, a2),
                DIFF_OFFSET_STRIPLINE,
                OFFSET_STRIPLINE,
            )
        }
        (Estimate::Known { .. }, Geometry::EmbeddedMicrostrip { .. }) => {
            return unknown("a second plane: edge-coupled embedded microstrip is not modelled")
        }
        (_, Geometry::MixedStripline { .. } | Geometry::MixedEmbeddedMicrostrip { .. }) => {
            return unknown("one permittivity")
        }
        (u, _) => return u,
    };
    Estimate::Known {
        ohm,
        formula: format!("{formula}; single-ended {single}"),
        geometry: g,
        range_ohm: None,
    }
}

/// Bisect `f(x)` (decreasing in `x`) for `target` over `lo..hi` nm to 1 µm.
fn solve(
    lo: Nm,
    hi: Nm,
    target: f64,
    f: impl Fn(Nm) -> Estimate,
) -> Result<(Nm, Estimate), String> {
    let z = |x: Nm| f(x).ohm();
    let (Some(zlo), Some(zhi)) = (z(lo), z(hi)) else {
        return Err("geometry inside the model's validity range at the search bounds".into());
    };
    if !(zhi..=zlo).contains(&target) {
        return Err(format!(
            "a target inside what this layer can reach ({zhi:.1}..{zlo:.1} ohm); {target} ohm is outside it"
        ));
    }
    let (mut a, mut b) = (lo, hi);
    while b - a > 1_000 {
        let m = a + (b - a) / 2;
        match z(m) {
            Some(v) if v > target => a = m,
            Some(_) => b = m,
            None => return Err("geometry inside the model's validity range".into()),
        }
    }
    // Of the two bracketing values, the one closer to the target.
    let off = |x: Nm| z(x).map_or(f64::MAX, |v| (v - target).abs());
    let pick = if off(a) <= off(b) { a } else { b };
    Ok((pick, f(pick)))
}

fn sized(r: Result<(Nm, Estimate), String>) -> Sizing {
    match r {
        Ok((
            value,
            Estimate::Known {
                ohm,
                formula,
                geometry,
                range_ohm,
            },
        )) => Sizing::Known {
            value,
            achieved_ohm: ohm,
            formula,
            geometry,
            range_ohm,
        },
        Ok((_, Estimate::Unknown { missing })) | Err(missing) => Sizing::Unknown { missing },
    }
}

/// Track widths the model of `g` covers.
fn width_range(g: Geometry) -> (Nm, Nm) {
    let mm = |x: f64| (x * 1e6) as Nm;
    match g {
        Geometry::Microstrip { h_mm: h, .. }
        | Geometry::EmbeddedMicrostrip { h_mm: h, .. }
        | Geometry::OffsetStripline { h1_mm: h, .. } => (mm(0.1 * h) + 1_000, mm(2.0 * h)),
        Geometry::Stripline { b_mm, .. } => (10_000, mm(0.35 * b_mm) - 1_000),
        // The range of the cross-section does not depend on the permittivity.
        Geometry::MixedStripline { er_max, .. }
        | Geometry::MixedEmbeddedMicrostrip { er_max, .. } => width_range(g.filled_with(er_max)),
    }
}

/// Track width on `layer` for a single-ended `target_ohm`.
pub fn width_for(st: &Stackup, layer: CopperLayer, target_ohm: f64) -> Sizing {
    let g = match geometry(st, layer) {
        Ok(g) => g,
        Err(missing) => return Sizing::Unknown { missing },
    };
    // Search bounds that keep the model valid.
    let (lo, hi) = width_range(g);
    // A cross-section outside the model fails for every width: say why, not "search bounds".
    if let Estimate::Unknown { missing } = z0(g, lo) {
        return Sizing::Unknown { missing };
    }
    sized(solve(lo, hi, target_ohm, |w| z0(g, w)))
}

/// Edge-to-edge gap on `layer` that gives `target_ohm` differential with `width_nm` tracks.
pub fn gap_for(st: &Stackup, layer: CopperLayer, width_nm: Nm, target_ohm: f64) -> Sizing {
    let g = match geometry(st, layer) {
        Ok(g) => g,
        Err(missing) => return Sizing::Unknown { missing },
    };
    // A width or cross-section outside the model fails for every gap: say so.
    if let Estimate::Unknown { missing } = zdiff(g, width_nm, 10_000) {
        return Sizing::Unknown { missing };
    }
    // Zdiff rises with the gap: solve on the negated gap so the function decreases.
    let r = solve(-5_000_000, -10_000, target_ohm, |neg| {
        zdiff(g, width_nm, -neg)
    });
    sized(r.map(|(neg, e)| (-neg, e)))
}

/// What the size of a pair has to keep to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairLimits {
    /// Track width that must be used, if one is given.
    pub width: Option<Nm>,
    /// Gap that must be used, if one is given.
    pub gap: Option<Nm>,
    pub min_width: Nm,
    pub min_gap: Nm,
    /// Width the other tracks of the net class have: of all sizes the one nearest to it is taken.
    pub prefer_width: Nm,
}

/// Width and gap of a pair on one layer.
#[derive(Debug, Clone, PartialEq)]
pub struct PairSize {
    pub width: Nm,
    pub gap: Nm,
    pub achieved_ohm: f64,
    pub formula: String,
}

/// Widest gap a pair is sized with: farther apart the members hardly couple.
const MAX_SIZED_GAP: Nm = 500_000;
/// Sizes are rounded to this.
const SIZE_STEP: Nm = 5_000;

/// Width and gap on `layer` that give `target_ohm` differential. Of the many combinations the one
/// taken is close together (a gap at most twice the width) and near the class width. The error names
/// what is missing.
pub fn pair_for(
    st: &Stackup,
    layer: CopperLayer,
    target_ohm: f64,
    limits: &PairLimits,
) -> Result<PairSize, String> {
    let g = geometry(st, layer)?;
    if let Some(width) = limits.width {
        return match gap_for(st, layer, width, target_ohm) {
            Sizing::Known {
                value,
                achieved_ohm,
                formula,
                ..
            } if value >= limits.min_gap => Ok(PairSize {
                width,
                gap: value,
                achieved_ohm,
                formula,
            }),
            Sizing::Known { value, .. } => Err(format!(
                "a gap of at least {:.3} mm: {target_ohm} ohm needs {:.3} mm with {:.3} mm tracks",
                limits.min_gap as f64 / 1e6,
                value as f64 / 1e6,
                width as f64 / 1e6
            )),
            Sizing::Unknown { missing } => Err(missing),
        };
    }
    let (lo, hi) = width_range(g);
    // A cross-section outside the model fails for every width: say why.
    if let Estimate::Unknown { missing } = zdiff(g, lo, limits.min_gap.max(1)) {
        return Err(missing);
    }
    let (first, last) = match limits.gap {
        Some(gap) => (gap, gap),
        None => (limits.min_gap, MAX_SIZED_GAP.max(limits.min_gap)),
    };
    let mut best: Option<(Nm, PairSize)> = None;
    let mut why = None;
    let mut gap = first;
    while gap <= last {
        match solve(lo, hi, target_ohm, |w| zdiff(g, w, gap)) {
            Err(missing) => why = Some(missing),
            Ok((exact, _)) => {
                let width = (exact + SIZE_STEP / 2) / SIZE_STEP * SIZE_STEP;
                let close = limits.gap.is_some() || gap <= 2 * width;
                if let Estimate::Known { ohm, formula, .. } = zdiff(g, width, gap) {
                    let price = (width - limits.prefer_width).abs() + (gap - first) / 2;
                    let better = best.as_ref().is_none_or(|(p, _)| price < *p);
                    if width >= limits.min_width && close && better {
                        let size = PairSize {
                            width,
                            gap,
                            achieved_ohm: ohm,
                            formula,
                        };
                        best = Some((price, size));
                    }
                }
            }
        }
        gap += 2 * SIZE_STEP;
    }
    best.map(|(_, size)| size).ok_or_else(|| {
        why.unwrap_or_else(|| {
            format!(
                "a track of at least {:.3} mm that gives {target_ohm} ohm on {}",
                limits.min_width as f64 / 1e6,
                layer.name()
            )
        })
    })
}

/// The signal layers of `st` on which no width gives a known impedance (differential for `pair`),
/// each with what is missing. The stack-up alone decides it, before any track is laid.
pub fn unmodelled(st: &Stackup, pair: bool) -> Vec<(CopperLayer, String)> {
    let signal = st.layers.iter().filter(|l| l.kind == LayerKind::Signal);
    signal
        .filter_map(|l| {
            let est = match geometry(st, l.layer) {
                Err(missing) => return Some((l.layer, missing)),
                Ok(g) if pair => zdiff(g, width_range(g).0, MAX_SIZED_GAP),
                Ok(g) => z0(g, width_range(g).0),
            };
            match est {
                Estimate::Known { .. } => None,
                Estimate::Unknown { missing } => Some((l.layer, missing)),
            }
        })
        .collect()
}

/// `unmodelled` in one sentence, or `None` when every signal layer has a model.
pub fn unmodelled_text(st: &Stackup, pair: bool) -> Option<String> {
    let layers = unmodelled(st, pair);
    let each: Vec<String> = layers
        .iter()
        .map(|(l, missing)| format!("{} (needs {missing})", l.name()))
        .collect();
    let text = each.join(" or on ");
    (!text.is_empty()).then(|| format!("the stack-up gives no impedance on {text}"))
}

/// What to work out for every signal layer of a stack-up.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImpedanceQuery {
    /// Track width the impedances are for.
    pub width: Nm,
    /// Edge-to-edge gap of a pair of such tracks.
    #[serde(default)]
    pub gap: Option<Nm>,
    #[serde(default)]
    pub target_z0_ohm: Option<f64>,
    #[serde(default)]
    pub target_zdiff_ohm: Option<f64>,
}

/// Impedances on one signal layer. A field is `None` when the query did not ask for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerEstimate {
    pub layer: CopperLayer,
    /// Single-ended impedance at the query's width.
    pub z0: Estimate,
    /// Width for the single-ended target.
    pub width_for_target: Option<Sizing>,
    /// Differential impedance at the query's width and gap.
    pub zdiff: Option<Estimate>,
    /// Gap for the differential target at the query's width.
    pub gap_for_target: Option<Sizing>,
}

/// `q` worked out on every signal layer, top to bottom.
pub fn by_layer(st: &Stackup, q: &ImpedanceQuery) -> Vec<LayerEstimate> {
    let width = q.width;
    let signal = st.layers.iter().filter(|l| l.kind == LayerKind::Signal);
    signal
        .map(|l| {
            let geo = geometry(st, l.layer);
            let estimate = |f: &dyn Fn(Geometry) -> Estimate| match &geo {
                Ok(g) => f(*g),
                Err(missing) => unknown(missing.clone()),
            };
            LayerEstimate {
                layer: l.layer,
                z0: estimate(&|g| z0(g, width)),
                width_for_target: q.target_z0_ohm.map(|z| width_for(st, l.layer, z)),
                zdiff: q.gap.map(|s| estimate(&|g| zdiff(g, width, s))),
                gap_for_target: q.target_zdiff_ohm.map(|z| gap_for(st, l.layer, width, z)),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::FR4_ER;

    fn four_layer() -> Stackup {
        Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER)
    }

    #[test]
    fn microstrip_matches_a_hand_calculation() {
        // h = 0.2 mm, t = 0.035 mm, er = 4.5, w = 0.35 mm:
        // 87/sqrt(5.91) * ln(1.196/0.315) = 35.787 * 1.3342 = 47.75 ohm.
        let g = Geometry::Microstrip {
            h_mm: 0.2,
            t_mm: 0.035,
            er: 4.5,
        };
        let z = z0(g, 350_000).ohm().unwrap();
        assert!((z - 47.75).abs() < 0.05, "{z}");
        // 2 * 47.75 * (1 - 0.48 e^-0.96) = 95.5 * 0.8162 = 77.95 ohm.
        let d = zdiff(g, 350_000, 200_000).ohm().unwrap();
        assert!((d - 77.95).abs() < 0.1, "{d}");
    }

    #[test]
    fn outer_layer_over_a_plane_is_microstrip_and_two_layer_is_unknown() {
        let st = four_layer();
        assert!(matches!(
            geometry(&st, CopperLayer::Top),
            Ok(Geometry::Microstrip { .. })
        ));
        // The default two-layer board declares no plane: no reference, no impedance.
        let two = Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER);
        let e = geometry(&two, CopperLayer::Top).unwrap_err();
        assert!(e.contains("reference plane"), "{e}");
        assert!(matches!(
            width_for(&two, CopperLayer::Top, 50.0),
            Sizing::Unknown { .. }
        ));
    }

    #[test]
    fn missing_permittivity_or_thickness_is_named() {
        let mut st = four_layer();
        st.layers[0].er = 0.0;
        assert!(geometry(&st, CopperLayer::Top)
            .unwrap_err()
            .contains("permittivity"));
        let mut st = four_layer();
        st.layers[0].dielectric_after_um = 0;
        assert!(geometry(&st, CopperLayer::Top)
            .unwrap_err()
            .contains("thickness"));
    }

    #[test]
    fn solved_width_and_gap_hit_the_target() {
        let st = four_layer();
        let Sizing::Known {
            value: w,
            achieved_ohm,
            ..
        } = width_for(&st, CopperLayer::Top, 50.0)
        else {
            panic!("50 ohm on a 4-layer top layer is reachable");
        };
        assert!((achieved_ohm - 50.0).abs() < 0.1, "{achieved_ohm}");
        let g = geometry(&st, CopperLayer::Top).unwrap();
        assert_eq!(z0(g, w).ohm(), Some(achieved_ohm));
        let target = zdiff(g, w, 300_000).ohm().unwrap();
        let Sizing::Known { value: s, .. } = gap_for(&st, CopperLayer::Top, w, target) else {
            panic!("the gap that gave the target is reachable");
        };
        assert!((s - 300_000).abs() <= 1_000, "{s}");
        assert!(matches!(
            width_for(&st, CopperLayer::Top, 500.0),
            Sizing::Unknown { .. }
        ));
        let Sizing::Unknown { missing } = gap_for(&st, CopperLayer::Top, 5_000_000, 90.0) else {
            panic!("a 5 mm track is outside the microstrip model");
        };
        assert!(missing.contains("w/h"), "{missing}");
    }

    /// Exact impedance of a zero-thickness centred stripline (Cohn's conformal mapping):
    /// `Z0 = 376.73 / (4 sqrt(er)) K(k') / K(k)`, `k = tanh(pi w / 2b)`.
    fn exact_stripline(w: f64, b: f64, er: f64) -> f64 {
        let agm = |mut a: f64, mut g: f64| {
            for _ in 0..20 {
                (a, g) = ((a + g) / 2.0, (a * g).sqrt());
            }
            a
        };
        let x = PI * w / (2.0 * b);
        // K(k')/K(k) = agm(1, k') / agm(1, k).
        376.73 / (4.0 * er.sqrt()) * agm(1.0, 1.0 / x.cosh()) / agm(1.0, x.tanh())
    }

    #[test]
    fn symmetric_stripline_agrees_with_the_exact_solution() {
        for w in [0.05, 0.1, 0.2, 0.3] {
            let g = Geometry::Stripline {
                b_mm: 1.0,
                t_mm: 1e-6,
                er: 4.5,
            };
            let z = z0(g, (w * 1e6) as Nm).ohm().unwrap();
            let exact = exact_stripline(w, 1.0, 4.5);
            assert!((z / exact - 1.0).abs() < 0.05, "w/b {w}: {z} vs {exact}");
        }
    }

    fn offset(h1_mm: f64, h2_mm: f64) -> Geometry {
        Geometry::OffsetStripline {
            h1_mm,
            h2_mm,
            t_mm: 0.0175,
            er: 4.5,
        }
    }

    #[test]
    fn offset_stripline_matches_a_hand_calculation_and_two_symmetric_halves() {
        // 80/sqrt(4.5) * ln(1.9 * 0.2175 / 0.0975) * (1 - 0.1/0.8)
        // = 37.712 * 1.4443 * 0.875 = 47.66 ohm.
        let z = z0(offset(0.1, 0.2), 100_000).ohm().unwrap();
        assert!((z - 47.66).abs() < 0.05, "{z}");
        // Independent reference: each plane alone makes half of a symmetric line; the halves are
        // in parallel (exact for the fields when neither disturbs the other).
        for h2 in [0.1, 0.15, 0.2, 0.3] {
            let z = z0(offset(0.1, h2), 100_000).ohm().unwrap();
            let k = 60.0 / 4.5_f64.sqrt();
            let line = |h: f64| k * stripline_ln(2.0 * h + 0.0175, 0.1, 0.0175);
            let (a, b) = (line(0.1), line(h2));
            let halves = 2.0 * a * b / (a + b);
            assert!((z / halves - 1.0).abs() < 0.05, "h2 {h2}: {z} vs {halves}");
        }
        // Outside the published range the answer is Unknown, not a number.
        for (w, h1) in [(5_000, 0.1), (250_000, 0.1), (60_000, 0.06)] {
            let Estimate::Unknown { missing } = z0(offset(h1, 0.2), w) else {
                panic!("w {w} nm at h1 {h1} mm is outside the model");
            };
            assert!(missing.contains("offset stripline"), "{missing}");
        }
    }

    #[test]
    fn embedded_microstrip_matches_a_hand_calculation() {
        let g = |surface_mm| Geometry::EmbeddedMicrostrip {
            h_mm: 0.2,
            surface_mm,
            t_mm: 0.035,
            er: 4.5,
        };
        // er' = 4.5 (1 - e^-3.875) = 4.4066; 56/sqrt(er') * ln(1.196/0.275) = 26.677 * 1.4700.
        let z = z0(g(0.5), 300_000).ohm().unwrap();
        assert!((z - 39.21).abs() < 0.05, "{z}");
        // Buried deeper, the field is all in the dielectric: lower, towards 56/sqrt(er).
        assert!(z0(g(2.0), 300_000).ohm().unwrap() < z);
        // A thin coat such as solder mask is outside the model.
        assert_eq!(z0(g(0.23), 300_000).ohm(), None);
        assert_eq!(zdiff(g(0.5), 300_000, 200_000).ohm(), None);
    }

    #[test]
    fn offset_pairs_reduce_to_the_published_stripline_equation() {
        let (w, s) = (100_000, 150_000);
        let pair = |g| zdiff(g, w, s).ohm().unwrap();
        let single = z0(offset(0.2, 0.2), w).ohm().unwrap();
        let b = 0.4175_f64;
        let want = 2.0 * single * (1.0 - 0.347 * (-2.9 * 0.15 / b).exp());
        assert!((pair(offset(0.2, 0.2)) - want).abs() < 1e-6);
        // Coupling only lowers it, and it fades with distance.
        let g = offset(0.1, 0.3);
        let alone = 2.0 * z0(g, w).ohm().unwrap();
        assert!(pair(g) < alone);
        let far = zdiff(g, w, 5_000_000).ohm().unwrap();
        assert!((far / alone - 1.0).abs() < 1e-3, "{far} vs {alone}");
    }

    /// ADR-0082: on every template from 4 layers up, every signal layer has a known impedance and
    /// a width for 50 ohm.
    #[test]
    fn every_template_signal_layer_can_be_sized_for_50_ohm() {
        for n in [4, 6, 8, 10, 12, 14, 16] {
            let st = Stackup::template(n, 1_600_000, "FR-4", FR4_ER);
            let q = ImpedanceQuery {
                width: 60_000,
                gap: Some(150_000),
                target_z0_ohm: Some(50.0),
                target_zdiff_ohm: None,
            };
            let rows = by_layer(&st, &q);
            let signals = st.layers.iter().filter(|l| l.kind == LayerKind::Signal);
            assert_eq!(rows.len(), signals.count());
            for r in rows {
                let Some(Sizing::Known {
                    value,
                    achieved_ohm,
                    ..
                }) = r.width_for_target
                else {
                    panic!("{n} layers, {:?}: {:?}", r.layer, r.width_for_target);
                };
                assert!((achieved_ohm - 50.0).abs() < 0.6, "{n} {:?}", r.layer);
                assert!(value > 40_000, "{n} {:?}: {value} nm", r.layer);
                assert!(r.zdiff.is_some() && r.gap_for_target.is_none());
            }
        }
    }

    #[test]
    fn a_layer_with_one_plane_is_embedded_and_one_without_is_unknown() {
        // F.Cu and In1 signal over the In2 plane: In1 is covered by the dielectric below F.Cu.
        let mut st = four_layer();
        st.layers[1].kind = LayerKind::Signal;
        let g = geometry(&st, CopperLayer::Inner(1)).unwrap();
        assert!(matches!(g, Geometry::EmbeddedMicrostrip { .. }), "{g:?}");
        st.layers[2].kind = LayerKind::Signal;
        let e = geometry(&st, CopperLayer::Inner(1)).unwrap_err();
        assert!(e.contains("reference plane"), "{e}");
    }

    #[test]
    fn stripline_is_symmetric_or_offset_by_its_planes() {
        let mut st = Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
        for l in &mut st.layers {
            l.kind = LayerKind::Plane;
        }
        st.layers[2].kind = LayerKind::Signal;
        let g = geometry(&st, CopperLayer::Inner(2)).unwrap();
        assert!(matches!(g, Geometry::Stripline { .. }));
        assert!(z0(g, 150_000).ohm().is_some());
        st.layers[2].dielectric_after_um *= 3;
        let g = geometry(&st, CopperLayer::Inner(2)).unwrap();
        assert!(matches!(g, Geometry::OffsetStripline { .. }), "{g:?}");
        // A fluoropolymer under FR-4: the two are too far apart to say.
        st.layers[2].er = 2.2;
        assert!(geometry(&st, CopperLayer::Inner(2))
            .unwrap_err()
            .contains("mixed"));
        assert_eq!(unmodelled(&st, true).len(), 1);
        assert!(unmodelled_text(&st, true).unwrap().contains("In2.Cu"));
    }

    fn mixed(h1_mm: f64, h2_mm: f64, t_mm: f64, er1: f64, er2: f64) -> Geometry {
        Geometry::MixedStripline {
            h1_mm,
            h2_mm,
            t_mm,
            er1,
            er2,
            er_min: er1.min(er2),
            er_max: er1.max(er2),
        }
    }

    /// The ordinary six-layer build: In2 has a 4.5 core on one side and a 4.3 prepreg on the other.
    fn core_and_prepreg() -> Stackup {
        let mut st = Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
        for (i, l) in st.layers.iter_mut().enumerate() {
            l.kind = match i {
                1 | 3 | 4 => LayerKind::Plane,
                _ => LayerKind::Signal,
            };
            l.er = if i % 2 == 0 { 4.3 } else { 4.5 };
        }
        st
    }

    /// Regression: this gave no impedance at all, "mixed dielectric is not modelled".
    #[test]
    fn a_layer_between_core_and_prepreg_has_an_impedance_and_its_range() {
        let st = core_and_prepreg();
        let layer = CopperLayer::Inner(2);
        let g = geometry(&st, layer).unwrap();
        assert!(matches!(g, Geometry::MixedStripline { .. }), "{g:?}");
        let Estimate::Known {
            ohm,
            range_ohm: Some([low, high]),
            formula,
            ..
        } = z0(g, 120_000)
        else {
            panic!("{:?}", z0(g, 120_000));
        };
        assert!(low < ohm && ohm < high, "{low} {ohm} {high}");
        // sqrt(4.5 / 4.3) = 1.023.
        assert!((high / low - 1.023).abs() < 0.001, "{low} {high}");
        assert!(formula.contains("ADR-0130"), "{formula}");
        let limits = PairLimits {
            width: None,
            gap: None,
            min_width: 90_000,
            min_gap: 100_000,
            prefer_width: 120_000,
        };
        let pair = pair_for(&st, layer, 100.0, &limits).unwrap();
        assert!((pair.achieved_ohm - 100.0).abs() < 2.0, "{pair:?}");
        assert!(unmodelled(&st, true).is_empty());
    }

    /// Reference: S. B. Cohn, "Characteristic Impedance of the Shielded-Strip Transmission Line",
    /// IRE Trans. MTT-2, 1954 (exact for a thin centred strip). With a different dielectric in each
    /// half the field of the empty line still meets the boundary conditions, so its permittivity is
    /// the mean of the two.
    #[test]
    fn a_centred_line_between_two_dielectrics_agrees_with_the_exact_solution() {
        for (er1, er2) in [(4.5, 4.3), (4.4, 3.66), (3.2, 4.5)] {
            for w in [0.1, 0.2, 0.3] {
                let z = z0(mixed(0.5, 0.5, 1e-6, er1, er2), (w * 1e6) as Nm);
                let exact = exact_stripline(w, 1.0, (er1 + er2) / 2.0);
                let z = z.ohm().unwrap();
                assert!(
                    (z / exact - 1.0).abs() < 0.05,
                    "{er1}/{er2} {w}: {z} {exact}"
                );
            }
        }
    }

    /// Capacitance (relative) of a thin strip `w` wide, `h1` under the upper and `h2` over the
    /// lower plane, all in cells: Laplace's equation by finite differences, the charge by energy.
    /// It shares nothing with the closed form.
    fn field_solution(w: usize, h1: usize, h2: usize, er1: f64, er2: f64) -> f64 {
        // Half of the cross-section: the middle of the strip is a line of symmetry.
        let (rows, cols) = (h1 + h2 + 1, w / 2 + 4 * (h1 + h2));
        let on_strip = |r: usize, c: usize| r == h1 && c <= w / 2;
        let mut v = vec![vec![0.0f64; cols]; rows];
        for x in v[h1].iter_mut().take(w / 2 + 1) {
            *x = 1.0;
        }
        // Permittivity of the cells above and below row r.
        let above = |r: usize| if r <= h1 { er1 } else { er2 };
        for _ in 0..4_000 {
            let mut change = 0.0f64;
            for r in 1..rows - 1 {
                let (up, down) = (above(r), above(r + 1));
                for c in 0..cols - 1 {
                    if on_strip(r, c) {
                        continue;
                    }
                    let left = v[r][if c == 0 { 1 } else { c - 1 }];
                    let across = (up + down) / 2.0 * (left + v[r][c + 1]);
                    let sum = up * v[r - 1][c] + down * v[r + 1][c] + across;
                    let step = 1.8 * (sum / (2.0 * (up + down)) - v[r][c]);
                    v[r][c] += step;
                    change = change.max(step.abs());
                }
            }
            if change < 1e-9 {
                break;
            }
        }
        let mut energy = 0.0;
        for r in 0..rows - 1 {
            for c in 0..cols - 1 {
                let (a, b) = (v[r][c], v[r][c + 1]);
                let (d, e) = (v[r + 1][c], v[r + 1][c + 1]);
                let sq = (a - b).powi(2) + (d - e).powi(2) + (a - d).powi(2) + (b - e).powi(2);
                energy += above(r + 1) * sq / 2.0;
            }
        }
        energy
    }

    /// The effective permittivity against the field solution of offset lines, where no exact
    /// formula exists, and the range against its promise.
    #[test]
    fn an_offset_line_between_two_dielectrics_agrees_with_a_field_solution() {
        for (w, h1, h2) in [(10, 10, 20), (16, 10, 30), (8, 12, 12)] {
            for (er1, er2) in [(4.3, 4.5), (4.5, 3.3), (3.3, 4.5)] {
                let field = field_solution(w, h1, h2, er1, er2);
                let er_field = field / field_solution(w, h1, h2, 1.0, 1.0);
                let scale = |cells: usize| cells as f64 / 100.0;
                let g = mixed(scale(h1), scale(h2), 1e-6, er1, er2);
                let Estimate::Known {
                    ohm,
                    range_ohm: Some([low, high]),
                    ..
                } = z0(g, (scale(w) * 1e6) as Nm)
                else {
                    panic!("{g:?} is inside the model");
                };
                // Z0 goes with 1/sqrt(er): the permittivity the model used.
                let used = er1.max(er2) * (low / ohm).powi(2);
                let off = (used / er_field).sqrt() - 1.0;
                let at = format!("w {w} h {h1}/{h2} er {er1}/{er2}: {used} vs {er_field}");
                assert!(off.abs() < 0.03, "{at}");
                let by_field = low * (er1.max(er2) / er_field).sqrt();
                assert!(low <= by_field && by_field <= high, "{at}");
            }
        }
    }

    #[test]
    fn a_cover_of_another_dielectric_gives_the_middle_of_the_range() {
        let g = |er_min, er_max| Geometry::MixedEmbeddedMicrostrip {
            h_mm: 0.2,
            surface_mm: 0.5,
            t_mm: 0.035,
            er_min,
            er_max,
        };
        let Estimate::Known {
            ohm,
            range_ohm: Some([low, high]),
            ..
        } = z0(g(4.3, 4.5), 300_000)
        else {
            panic!("inside the model");
        };
        // The hand calculation of the uniform line above is the lower end.
        assert!((low - 39.21).abs() < 0.05, "{low}");
        assert!(
            (ohm - (low + high) / 2.0).abs() < 0.01,
            "{low} {ohm} {high}"
        );
    }

    /// Dielectrics one behind the other on the way to a plane are capacitors in series.
    #[test]
    fn a_signal_layer_in_between_joins_two_dielectrics_in_series() {
        let mut st = core_and_prepreg();
        st.layers[3].kind = LayerKind::Signal;
        let Ok(Geometry::MixedStripline { er1, er2, .. }) = geometry(&st, CopperLayer::Inner(2))
        else {
            panic!("In2 is between the planes In1 and In4");
        };
        assert_eq!(er1, 4.5);
        assert!(4.3 < er2 && er2 < 4.5, "{er2}");
    }
}
