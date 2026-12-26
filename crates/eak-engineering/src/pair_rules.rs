//! The figures a declared differential pair leaves out (`Constraints::diff_pairs`, ADR-0087).
//!
//! A pair declared only as "90 ohm" is sized here: width and gap from the stack-up with
//! [`impedance::pair_for`], the impedance tolerance and the skew limit from EAK's defaults. The
//! router routes with the completed rule, `AutoRoute` stores it in the project, and DRC judges
//! against it. A figure the project declares is never changed.

use crate::clearance;
use crate::impedance::{self, PairLimits, PairSize};
use crate::routing_intel::{fast_pairs, net_spec};
use eak_core::{Constraints, CopperLayer, DiffPairRule, LayerKind, Nm, Project};

/// Tolerance of a declared target impedance without one, in percent (EAK default; the usual
/// controlled-impedance tolerance of fabricators).
pub const DEFAULT_ZDIFF_TOLERANCE_PCT: f64 = 10.0;
/// Skew limit of a pair with a target impedance and no declared limit (EAK default, about 1.7 ps
/// on an FR-4 outer layer; not a value of an interface standard).
pub const DEFAULT_MAX_SKEW: Nm = 250_000;
/// Smallest gap a pair is sized with, whatever smaller spacing the rules allow (EAK default).
pub const MIN_SIZED_GAP: Nm = 100_000;

/// A declared pair with every figure the router needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Completed {
    /// The declaration, with width and gap always given.
    pub rule: DiffPairRule,
    /// How the figures that were left out were chosen.
    pub notes: Vec<String>,
    /// Width and gap were worked out for the target impedance, so the rule may be stored.
    pub derived: bool,
    /// Why no layer can meet the target with the declared figures.
    pub unreachable: Option<String>,
}

/// The tolerance DRC-026 and the router judge the pair's impedance with.
pub fn tolerance_pct(d: &DiffPairRule) -> Option<f64> {
    let default = d.target_zdiff_ohm.map(|_| DEFAULT_ZDIFF_TOLERANCE_PCT);
    d.zdiff_tolerance_pct.or(default)
}

/// The skew limit DRC-024 and the router judge the pair with.
pub fn max_skew(d: &DiffPairRule) -> Option<Nm> {
    let default = d.target_zdiff_ohm.map(|_| DEFAULT_MAX_SKEW);
    d.max_skew.or(default)
}

/// Longest stretch a fast pair may run uncoupled beyond the fan-out at its pads (EAK default).
pub const MAX_UNCOUPLED: Nm = 2_500_000;
/// The same for the data lines of USB 2.0, whose edges take 500 ps or more (EAK default).
pub const MAX_UNCOUPLED_USB2: Nm = 10_000_000;
/// Less of its length coupled than this, in percent, is an error for a pair with a target impedance.
pub const LEAST_COUPLED_PCT: f64 = 85.0;

/// How a pair misses the coupling it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apart {
    Somewhat,
    /// As good as two single tracks where it matters.
    Badly,
}

/// Judge the coupled share of a pair and its longest uncoupled stretch (`FanOut::coupled_beyond`).
/// USB 2.0 is judged by the stretch alone: its rise time makes a longer breakout harmless.
pub fn apart(d: &DiffPairRule, (share, stretch): (f64, f64)) -> Option<Apart> {
    let up = d.positive.to_ascii_uppercase();
    let fast = ["SS", "TX", "RX"].iter().any(|w| up.contains(w));
    let usb = up.contains("USB") || matches!(up.as_str(), "D+" | "DP");
    if usb && !fast {
        return (stretch > MAX_UNCOUPLED_USB2 as f64).then_some(Apart::Badly);
    }
    if share * 100.0 < LEAST_COUPLED_PCT || stretch > MAX_UNCOUPLED as f64 {
        return Some(Apart::Badly);
    }
    (share * 100.0 < crate::router::MIN_COUPLED_PCT).then_some(Apart::Somewhat)
}

/// Signal layers, top to bottom.
fn signal_layers(p: &Project) -> impl Iterator<Item = CopperLayer> + '_ {
    let layers = p.pcb.board.stackup.layers.iter();
    layers
        .filter(|l| l.kind == LayerKind::Signal)
        .map(|l| l.layer)
}

/// The spacing the rules require between the members of `d` whatever gap it declares.
fn least_gap(c: &Constraints, d: &DiffPairRule, layer: CopperLayer) -> Nm {
    let mut open = c.clone();
    for x in open.diff_pairs.iter_mut().filter(|x| x.has(&d.positive)) {
        x.gap = Some(1);
    }
    clearance::required(&open, &d.positive, &d.negative, layer).ceil() as Nm
}

/// Width and gap for `target` on the first signal layer that can have it, with `width` and `gap`
/// kept where given. The error says whether some layer has a model at all.
fn size(
    p: &Project,
    d: &DiffPairRule,
    target: f64,
    (width, gap): (Option<Nm>, Option<Nm>),
) -> Result<(CopperLayer, PairSize), (bool, String)> {
    let c = &p.constraints;
    let prefer = net_spec(p, &d.positive).track_width;
    let stack = &p.pcb.board.stackup;
    let (mut modelled, mut why) = (false, String::from("a signal layer in the stack-up"));
    for layer in signal_layers(p) {
        let limits = PairLimits {
            width,
            gap,
            min_width: c.min_track_width,
            min_gap: least_gap(c, d, layer).max(MIN_SIZED_GAP),
            prefer_width: prefer,
        };
        match impedance::pair_for(stack, layer, target, &limits) {
            Ok(found) => return Ok((layer, found)),
            Err(missing) => {
                if impedance::geometry(stack, layer).is_ok() || !modelled {
                    why = missing;
                }
                modelled |= impedance::geometry(stack, layer).is_ok();
            }
        }
    }
    Err((modelled, why))
}

fn mm(v: Nm) -> f64 {
    v as f64 / 1e6
}

/// The usual impedance of a pair with these names (`routing_intel::fast_pairs`).
fn named_target(positive: &str, negative: &str) -> Option<f64> {
    let nets = [positive, negative].map(String::from).into();
    let (_, _, ohm) = fast_pairs(&nets).pop()?;
    ohm.trim_end_matches(" ohm").parse().ok()
}

/// The width that meets the target of `d` on `layer` at its declared gap: the declared one where it
/// is in the band. `None` without a target, a width, a gap or a model for the layer.
pub fn width_on(p: &Project, d: &DiffPairRule, layer: CopperLayer) -> Option<Nm> {
    let (width, gap, target) = (d.width?, d.gap?, d.target_zdiff_ohm?);
    let band = target * tolerance_pct(d)? / 100.0;
    let stack = &p.pcb.board.stackup;
    let g = impedance::geometry(stack, layer).ok()?;
    let now = impedance::zdiff(g, width, gap).ohm();
    if now.is_some_and(|z| (z - target).abs() <= band) {
        return Some(width);
    }
    let limits = PairLimits {
        width: None,
        gap: Some(gap),
        min_width: p.constraints.min_track_width,
        min_gap: gap,
        prefer_width: width,
    };
    let found = impedance::pair_for(stack, layer, target, &limits).ok()?;
    Some(found.width)
}

/// Width and gap that meet the target of `d` on this stack-up, whatever it declares.
pub fn suggestion(p: &Project, d: &DiffPairRule) -> Option<String> {
    let (layer, s) = size(p, d, d.target_zdiff_ohm?, (None, None)).ok()?;
    Some(format!(
        "width {:.3} mm and gap {:.3} mm (about {:.1} ohm on {})",
        mm(s.width),
        mm(s.gap),
        s.achieved_ohm,
        layer.name()
    ))
}

/// Why the declared width and gap of `d` meet its target on no signal layer. `None` when a layer
/// is in the band, or none has an impedance model.
pub fn out_of_band(p: &Project, d: &DiffPairRule) -> Option<String> {
    let (width, gap, target) = (d.width?, d.gap?, d.target_zdiff_ohm?);
    let tol = tolerance_pct(d)?;
    let stack = &p.pcb.board.stackup;
    let known: Vec<(CopperLayer, f64)> = signal_layers(p)
        .filter_map(|l| {
            let g = impedance::geometry(stack, l).ok()?;
            Some((l, impedance::zdiff(g, width, gap).ohm()?))
        })
        .collect();
    let met = known
        .iter()
        .any(|(_, z)| (z - target).abs() <= target * tol / 100.0);
    if met || known.is_empty() {
        return None;
    }
    let each: Vec<String> = known
        .iter()
        .map(|(l, z)| format!("{z:.1} ohm on {}", l.name()))
        .collect();
    Some(format!(
        "width {:.3} mm and gap {:.3} mm give {}",
        mm(width),
        mm(gap),
        each.join(", ")
    ))
}

/// `d` with the figures it leaves out.
pub fn complete(p: &Project, d: &DiffPairRule) -> Completed {
    let mut named = d.clone();
    let bare = d.target_zdiff_ohm.is_none() && d.width.is_none() && d.gap.is_none();
    if bare {
        named.target_zdiff_ohm = named_target(&d.positive, &d.negative);
    }
    let d = &named;
    let mut rule = d.clone();
    rule.zdiff_tolerance_pct = tolerance_pct(d);
    rule.max_skew = max_skew(d);
    let mut out = Completed {
        rule,
        notes: vec![],
        derived: false,
        unreachable: None,
    };
    if let Some(ohm) = d.target_zdiff_ohm.filter(|_| bare) {
        out.notes.push(format!(
            "no figure declared: {ohm} ohm is used, usual for a pair with this name; check it against the interface standard"
        ));
    }
    if d.max_skew.is_none() && d.target_zdiff_ohm.is_some() {
        out.notes.push(format!(
            "skew limit undeclared: EAK's default {:.3} mm is used",
            mm(DEFAULT_MAX_SKEW)
        ));
    }
    if d.width.is_some() && d.gap.is_some() {
        out.unreachable = out_of_band(p, d);
        return out;
    }
    let mut missing = None;
    if let Some(target) = d.target_zdiff_ohm {
        match size(p, d, target, (d.width, d.gap)) {
            Ok((layer, s)) => {
                let what = match (d.width, d.gap) {
                    (Some(_), _) => format!("gap {:.3} mm", mm(s.gap)),
                    (None, Some(_)) => format!("width {:.3} mm", mm(s.width)),
                    (None, None) => {
                        format!("width {:.3} mm and gap {:.3} mm", mm(s.width), mm(s.gap))
                    }
                };
                out.notes.push(format!(
                    "{what} derived for {target} ohm (gives {:.1} ohm on {}; {})",
                    s.achieved_ohm,
                    layer.name(),
                    s.formula
                ));
                out.rule.width = Some(s.width);
                out.rule.gap = Some(s.gap);
                out.derived = true;
                return out;
            }
            Err((modelled, why)) => {
                if modelled {
                    out.unreachable = Some(why.clone());
                }
                missing = Some(format!(
                    "not derivable from the {target} ohm target: missing {why}"
                ));
            }
        }
    }
    let why = missing.unwrap_or_else(|| "no target impedance declared".into());
    let c = &p.constraints;
    let width = d
        .width
        .unwrap_or_else(|| net_spec(p, &d.positive).track_width)
        .max(c.min_track_width);
    let gap = d.gap.unwrap_or_else(|| {
        let need = clearance::required(c, &d.positive, &d.negative, CopperLayer::Top);
        (need.ceil() as Nm).max(MIN_SIZED_GAP)
    });
    out.notes.push(format!(
        "width {:.3} mm and gap {:.3} mm come from the net class and its clearance, not from an impedance ({why})",
        mm(width),
        mm(gap)
    ));
    out.rule.width = Some(width);
    out.rule.gap = Some(gap);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{Stackup, FR4_ER};

    fn pair(target: Option<f64>) -> DiffPairRule {
        DiffPairRule {
            positive: "P".into(),
            negative: "N".into(),
            width: None,
            gap: None,
            target_zdiff_ohm: target,
            zdiff_tolerance_pct: None,
            max_skew: None,
        }
    }

    fn board(stackup: Stackup) -> Project {
        let mut p = Project::new("pairs");
        p.pcb.board.stackup = stackup;
        p
    }

    /// A target alone is enough on every stack-up with planes: also on the evenly spaced one,
    /// where no gap gives 90 ohm with the default class width.
    #[test]
    fn a_target_alone_sizes_the_pair_on_every_stack_up_with_planes() {
        let mut stacks = vec![Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER)];
        stacks.extend([4, 6, 8, 10].map(|n| Stackup::template(n, 1_600_000, "FR-4", FR4_ER)));
        for st in stacks {
            let p = board(st);
            for target in [85.0, 90.0, 100.0] {
                let done = complete(&p, &pair(Some(target)));
                assert!(done.derived && done.unreachable.is_none(), "{done:?}");
                assert_eq!(out_of_band(&p, &done.rule), None, "{done:?}");
                let (w, g) = (done.rule.width.unwrap(), done.rule.gap.unwrap());
                assert!(w >= p.constraints.min_track_width && g >= MIN_SIZED_GAP);
                assert!(g <= 2 * w, "a pair {g} nm apart with {w} nm tracks");
                assert_eq!(done.rule.max_skew, Some(DEFAULT_MAX_SKEW));
                assert_eq!(done.rule.zdiff_tolerance_pct, Some(10.0));
                // Nothing is left to choose a second time.
                assert_eq!(complete(&p, &done.rule).rule, done.rule);
            }
        }
    }

    /// The distance to the plane differs from layer to layer: so does the width at one gap.
    #[test]
    fn every_layer_with_a_model_has_a_width_that_meets_the_target() {
        let p = board(Stackup::template(8, 1_600_000, "FR-4", FR4_ER));
        let stack = &p.pcb.board.stackup;
        for target in [90.0, 100.0] {
            let d = complete(&p, &pair(Some(target))).rule;
            let sized: Vec<f64> = signal_layers(&p)
                .filter_map(|l| {
                    let g = impedance::geometry(stack, l).unwrap();
                    impedance::zdiff(g, width_on(&p, &d, l)?, d.gap?).ohm()
                })
                .collect();
            assert!(sized.len() >= 2, "{target}: {sized:?}");
            let met = |z: &f64| (z - target).abs() <= target * 0.1;
            assert!(sized.iter().all(met), "{target}: {sized:?}");
        }
    }

    #[test]
    fn a_pair_with_a_known_name_and_no_figure_gets_the_usual_impedance() {
        let p = board(Stackup::template(4, 1_600_000, "FR-4", FR4_ER));
        let mut d = pair(None);
        (d.positive, d.negative) = ("USB_DP".into(), "USB_DM".into());
        let done = complete(&p, &d);
        assert_eq!(done.rule.target_zdiff_ohm, Some(90.0));
        assert!(done.derived, "{done:?}");
        d.gap = Some(200_000);
        assert_eq!(complete(&p, &d).rule.target_zdiff_ohm, None);
    }

    #[test]
    fn declared_figures_are_kept_and_a_miss_is_named() {
        let p = board(Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER));
        let mut d = pair(Some(90.0));
        d.width = Some(150_000);
        let done = complete(&p, &d);
        assert_eq!(done.rule.width, Some(150_000));
        assert!(!done.derived && done.unreachable.is_some(), "{done:?}");
        d.gap = Some(150_000);
        let done = complete(&p, &d);
        assert_eq!(done.rule.gap, Some(150_000));
        assert!(done.unreachable.unwrap().contains("F.Cu"));
        assert!(suggestion(&p, &d).unwrap().contains("gap"));
        // The other way round: the width follows a declared gap.
        let mut d = pair(Some(90.0));
        d.gap = Some(150_000);
        let done = complete(&p, &d);
        assert!(done.derived && done.rule.gap == Some(150_000), "{done:?}");
    }

    #[test]
    fn without_a_plane_the_class_is_used_and_said_so() {
        let p = board(Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER));
        let done = complete(&p, &pair(Some(90.0)));
        assert!(!done.derived && done.unreachable.is_none(), "{done:?}");
        assert!(done.rule.width.is_some() && done.rule.gap.is_some());
        assert!(done.notes.iter().any(|n| n.contains("reference plane")));
        // Without a target there is no default for the skew.
        assert_eq!(complete(&p, &pair(None)).rule.max_skew, None);
    }
}
