//! Parametric application circuits (ADR-0077): a typed block with its parameters becomes a
//! [`BlockPlan`], the exact parts, nets, wires and drawing positions, plus every computed value
//! with its formula and inputs. Planning changes nothing; `eak-runtime` turns a plan into
//! ordinary commands (`PlaceSymbol`, `ConnectPins`, `LabelPin`, ...).
//!
//! * `params` – the block parameters and the catalogue that describes them.
//! * `values` – preferred values (IEC 60063) and value text.
//! * `blocks` – the circuits themselves.
//! * `layout` – drawing positions and the free area on the sheet.

mod blocks;
mod io;
mod layout;
mod params;
mod power;
pub mod values;

pub use params::*;

use crate::ipc::CalcError;
use crate::netlist::{self, Netlist};
use crate::rating::derating;
use eak_core::{builtin, ComponentDef, Id, PinType, Point, Project, Rotation};
use layout::Item;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BlockError {
    #[error("part {0} not in library")]
    PartNotInLibrary(String),
    #[error("{0}")]
    Invalid(String),
    /// The part exists but its pins or ratings do not suit the block.
    #[error("part {part} does not suit this block: {why}")]
    UnsupportedPart { part: String, why: String },
    /// The design already holds something that contradicts the request.
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Calc(#[from] CalcError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetKind {
    /// Drawn as a ground power port.
    Ground,
    /// Drawn as a rail power port.
    Supply,
    /// Drawn as a global net label.
    Signal,
}

/// What to plan and where.
#[derive(Debug, Clone, Copy)]
pub struct BlockRequest<'a> {
    pub sheet_id: &'a Id,
    pub block: &'a CircuitBlock,
    /// Port name -> net name.
    pub net_bindings: &'a BTreeMap<String, String>,
    /// Chip size of the resistors and capacitors; `None` = 0603, larger where a rating needs it.
    pub passive_size: Option<&'a str>,
    /// Top-left corner of the block; `None` = the first free area of the sheet.
    pub position: Option<Point>,
}

/// A named quantity that went into a computed value.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quantity {
    pub name: String,
    pub value: f64,
    pub unit: String,
}

/// A number EAK computed (or a fixed standard value), with how.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComputedValue {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub formula: String,
    pub inputs: Vec<Quantity>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanPart {
    pub refdes: String,
    /// What the part does in the block.
    pub role: String,
    pub component_id: String,
    pub value: String,
    pub position: Point,
    pub rotation: Rotation,
}

/// One pin of a planned part.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct PlanPin {
    /// Index into [`BlockPlan::parts`].
    pub part: usize,
    pub pin: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanNet {
    pub name: String,
    pub kind: NetKind,
    /// The block port this net is, when it is one.
    pub port: Option<String>,
    /// Voltage to declare on the net.
    pub voltage_v: Option<f64>,
    /// Current to declare on the net, for the nets that carry the block's load.
    pub current_a: Option<f64>,
    /// The net was in the design before the block.
    pub existing: bool,
    pub pins: Vec<PlanPin>,
    /// Pins that carry the net's label; the others are wired.
    pub labels: Vec<PlanPin>,
    pub wires: Vec<(PlanPin, PlanPin)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BlockPlan {
    pub kind: &'static str,
    pub title: &'static str,
    pub parts: Vec<PlanPart>,
    pub nets: Vec<PlanNet>,
    pub no_connects: Vec<PlanPin>,
    pub values: Vec<ComputedValue>,
    pub assumptions: Vec<String>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    /// Generic source of each rule used.
    pub basis: Vec<String>,
}

/// Plan `req` against project `p`. Nothing is changed.
pub fn plan(p: &Project, req: &BlockRequest) -> Result<BlockPlan, BlockError> {
    let info = req.block.info();
    for port in req.net_bindings.keys() {
        if !info.ports.iter().any(|x| x.name == port) {
            let known: Vec<&str> = info.ports.iter().map(|x| x.name).collect();
            return Err(BlockError::Invalid(format!(
                "{} has no port {port:?}; its ports are {}",
                info.kind,
                known.join(", ")
            )));
        }
    }
    let mut b = Builder::new(p, req, info);
    blocks::build(&mut b, req.block)?;
    b.finish(req)
}

/// The component `id` from the project library, else the built-in one.
fn find_part(p: &Project, id: &str) -> Result<ComponentDef, BlockError> {
    p.library
        .get(id)
        .cloned()
        .or_else(|| builtin::get(id))
        .ok_or_else(|| BlockError::PartNotInLibrary(id.to_string()))
}

/// The first part by id, project library before built-in, that `suits`.
fn search_parts(p: &Project, suits: impl Fn(&ComponentDef) -> bool) -> Option<ComponentDef> {
    let mut built_in = builtin::components();
    built_in.sort_by(|a, b| a.id.cmp(&b.id));
    p.library.values().cloned().chain(built_in).find(suits)
}

/// The value of a rating in the expected unit.
fn rating(def: &ComponentDef, name: &str, unit: &str) -> Option<f64> {
    def.ratings
        .iter()
        .find(|r| r.name == name && r.unit == unit && r.value.is_finite())
        .map(|r| r.value)
}

fn unsupported(part: &str, why: impl Into<String>) -> BlockError {
    BlockError::UnsupportedPart {
        part: part.into(),
        why: why.into(),
    }
}

fn positive(name: &str, v: f64) -> Result<f64, BlockError> {
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(BlockError::Invalid(format!(
            "{name} must be a positive number, got {v}"
        )))
    }
}

/// An optional positive parameter, or its default.
fn positive_or(name: &str, v: Option<f64>, default: f64) -> Result<f64, BlockError> {
    v.map_or(Ok(default), |v| positive(name, v))
}

/// A power output drives `net`.
fn has_source(net: &netlist::Net) -> bool {
    net.pins
        .iter()
        .any(|x| x.electrical_type == PinType::PowerOut)
}

/// Name of an MCU's reset net while the design has no net of that name.
const RESET_NET: &str = "NRST";

/// Rail name of a voltage: `3V3`, `5V`, `1V25`.
fn rail_name(v: f64) -> String {
    let text = format!("{v:.2}");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    format!("{whole}V{}", part.trim_end_matches('0'))
}

/// A two-terminal part of a series chain, top pin first.
struct Link {
    part: usize,
    top: String,
    bottom: String,
}

struct Builder<'a> {
    p: &'a Project,
    netlist: Netlist,
    info: &'static BlockInfo,
    bindings: &'a BTreeMap<String, String>,
    passive_size: Option<&'a str>,
    refs: BTreeSet<String>,
    parts: Vec<PlanPart>,
    defs: Vec<ComponentDef>,
    nets: Vec<PlanNet>,
    no_connects: Vec<PlanPin>,
    items: Vec<Item>,
    values: Vec<ComputedValue>,
    assumptions: Vec<String>,
    notes: Vec<String>,
    warnings: Vec<String>,
    basis: Vec<String>,
}

impl<'a> Builder<'a> {
    fn new(p: &'a Project, req: &BlockRequest<'a>, info: &'static BlockInfo) -> Builder<'a> {
        Builder {
            p,
            netlist: netlist::build(p),
            info,
            bindings: req.net_bindings,
            passive_size: req.passive_size,
            refs: p
                .schematic
                .symbols
                .values()
                .map(|s| s.refdes.clone())
                .collect(),
            parts: vec![],
            defs: vec![],
            nets: vec![],
            no_connects: vec![],
            items: vec![],
            values: vec![],
            assumptions: vec![],
            notes: vec![],
            warnings: vec![],
            basis: vec![],
        }
    }

    fn value(&mut self, name: &str, value: f64, unit: &str, formula: &str, inputs: &[In]) {
        self.values.push(ComputedValue {
            name: name.into(),
            value,
            unit: unit.into(),
            formula: formula.into(),
            inputs: inputs
                .iter()
                .map(|(name, value, unit)| Quantity {
                    name: (*name).into(),
                    value: *value,
                    unit: (*unit).into(),
                })
                .collect(),
        });
    }

    fn assume(&mut self, text: impl Into<String>) {
        self.assumptions.push(text.into());
    }
    fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.warnings.push(text.into());
    }
    fn cite(&mut self, text: impl Into<String>) {
        self.basis.push(text.into());
    }

    // ---- parts

    fn add(&mut self, def: ComponentDef, role: &str, value: Option<String>) -> usize {
        let refdes = (1..)
            .map(|n| format!("{}{n}", def.refdes_prefix))
            .find(|r| !self.refs.contains(r))
            .expect("an unused number exists");
        self.refs.insert(refdes.clone());
        self.parts.push(PlanPart {
            refdes,
            role: role.into(),
            component_id: def.id.clone(),
            value: value.unwrap_or_else(|| def.default_value.clone()),
            position: Point::default(),
            rotation: Rotation::R0,
        });
        self.defs.push(def);
        self.parts.len() - 1
    }

    /// Add a multi-pin part, drawn upright with labels on its pins.
    fn add_main(&mut self, def: ComponentDef, role: &str, value: Option<String>) -> usize {
        let i = self.add(def, role, value);
        self.items.push(Item::Upright(i));
        if self.defs[i].provenance.contains("NEEDS-") {
            let id = self.defs[i].id.clone();
            self.warn(format!(
                "the footprint of {id} is incomplete in the library and does not suit production as drawn; describe_part says what is missing"
            ));
        }
        i
    }

    /// The first chip size, from the requested one (default 0603) and at least `smallest`, whose
    /// `rated` rating reaches `need`. When no size does, the largest, with a warning.
    fn chip(
        &mut self,
        letter: &str,
        smallest: &str,
        rated: (&str, &str),
        need: f64,
    ) -> Result<ComponentDef, BlockError> {
        const SIZES: [&str; 5] = ["0402", "0603", "0805", "1206", "1210"];
        let index = |size: &str| SIZES.iter().position(|s| *s == size);
        let wanted = self.passive_size.unwrap_or("0603");
        let wanted = index(wanted).ok_or_else(|| {
            BlockError::Invalid(format!(
                "passive_size {wanted:?} is not one of {}",
                SIZES.join(", ")
            ))
        })?;
        let from = wanted.max(index(smallest).unwrap_or(0));
        for size in &SIZES[from..] {
            let def = find_part(self.p, &format!("{letter}_{size}"))?;
            if rating(&def, rated.0, rated.1).is_some_and(|r| r >= need) {
                return Ok(def);
            }
        }
        self.warn(format!(
            "no {letter} chip part in the library from size {} up is rated for {need:.3} {}; choose the part by hand",
            SIZES[from], rated.1
        ));
        find_part(self.p, &format!("{letter}_{}", SIZES[SIZES.len() - 1]))
    }

    /// A resistor of `ohm` that dissipates `watts`, in a size rated for twice that.
    fn resistor(&mut self, role: &str, ohm: f64, watts: f64) -> Result<Link, BlockError> {
        let def = self.chip("R", "0402", ("power", "W"), 2.0 * watts)?;
        let part = self.add(def, role, Some(values::ohm_text(ohm)));
        self.link(part, None)
    }

    /// A ceramic capacitor on `volts`, in a size whose voltage rating leaves the derating margin.
    fn capacitor(&mut self, role: &str, farad: f64, volts: f64) -> Result<Link, BlockError> {
        // Capacitance a chip size is commonly made in; above it the next size is used.
        let smallest = if farad <= 1.05e-6 {
            "0402"
        } else if farad <= 22.5e-6 {
            "0805"
        } else {
            "1206"
        };
        let keep = derating("C1", "voltage").map_or(0.5, |d| d.max_fraction);
        let def = self.chip("C", smallest, ("voltage", "V"), volts / keep)?;
        let part = self.add(def, role, Some(values::farad_text(farad)));
        self.link(part, None)
    }

    /// `part` as a chain link; `top` names the pin (by name) that faces up.
    fn link(&self, part: usize, top: Option<&str>) -> Result<Link, BlockError> {
        let def = &self.defs[part];
        let [a, b] = &def.symbol.pins[..] else {
            return Err(unsupported(&def.id, "a two-pin part is needed"));
        };
        let (top, bottom) = match top {
            Some(name) if b.name == name => (b, a),
            Some(name) if a.name != name => {
                return Err(unsupported(&def.id, format!("it has no pin {name}")));
            }
            _ => (a, b),
        };
        Ok(Link {
            part,
            top: top.number.clone(),
            bottom: bottom.number.clone(),
        })
    }

    // ---- nets

    /// The net of port `name`, at `volts` when it is a supply or a signal of known level.
    fn port(&mut self, name: &str, volts: Option<f64>) -> Result<usize, BlockError> {
        let port = self
            .info
            .ports
            .iter()
            .find(|x| x.name == name)
            .expect("blocks use the ports of their catalogue entry");
        if let Some(i) = self
            .nets
            .iter()
            .position(|n| n.port.as_deref() == Some(name))
        {
            return Ok(i);
        }
        let bound = self.bindings.get(name).map(|n| n.trim().to_string());
        let net = match &bound {
            Some(n) if n.is_empty() => {
                return Err(BlockError::Invalid(format!(
                    "the net bound to port {name} is empty"
                )));
            }
            Some(n) => n.clone(),
            None if !port.default_net.is_empty() => port.default_net.to_string(),
            None => match (port.kind, volts) {
                (NetKind::Supply, Some(v)) => rail_name(v),
                _ if name == "reset" && !self.taken(RESET_NET) => RESET_NET.to_string(),
                _ if name == "reset" => self.unique_name(RESET_NET),
                _ => self.unique_name(&name.to_uppercase()),
            },
        };
        if let Some(other) = self.nets.iter().find(|n| n.name == net) {
            return Err(BlockError::Invalid(format!(
                "port {name} and {} are both net {net}; they must differ",
                other.port.as_deref().unwrap_or("another connection")
            )));
        }
        let volts = match port.kind {
            NetKind::Ground => Some(0.0),
            _ => volts,
        };
        let i = self.named(&net, port.kind, volts)?;
        self.nets[i].port = Some(name.into());
        if self.nets[i].existing && bound.is_none() && port.kind == NetKind::Signal {
            self.warn(format!(
                "port {name} joined the existing net {net}, its default name; bind it with net_bindings if that is not meant"
            ));
        }
        Ok(i)
    }

    /// The net called `name`, planned once.
    fn named(
        &mut self,
        name: &str,
        kind: NetKind,
        volts: Option<f64>,
    ) -> Result<usize, BlockError> {
        if let Some(i) = self.nets.iter().position(|n| n.name == name) {
            return Ok(i);
        }
        let mut labels = self
            .p
            .schematic
            .labels
            .values()
            .filter(|l| l.name == name)
            .peekable();
        let labelled = labels.peek().is_some();
        if labels.any(|l| !l.connects_globally()) {
            return Err(BlockError::Conflict(format!(
                "{name} is a local label on a sheet; make it global (SetNetLabelScope) or bind another net name"
            )));
        }
        if !labelled && self.netlist.nets.contains_key(name) {
            return Err(BlockError::Conflict(format!(
                "net {name} has no global label, so a label of that name would not join it; put one on the net first (LabelPin)"
            )));
        }
        if labelled && !self.netlist.nets.contains_key(name) {
            return Err(BlockError::Conflict(format!(
                "label {name} is on a net that also carries another name and goes by that; bind the other name"
            )));
        }
        let declared = self.p.constraints.net_voltages_v.get(name).copied();
        if let (Some(have), Some(want)) = (declared, volts) {
            if (have - want).abs() > 0.02 * have.abs().max(want.abs()) {
                return Err(BlockError::Conflict(format!(
                    "net {name} is declared at {have} V but the block needs {want} V; bind another net or correct the voltage"
                )));
            }
        }
        self.nets.push(PlanNet {
            name: name.into(),
            kind,
            port: None,
            voltage_v: if declared.is_none() { volts } else { None },
            current_a: None,
            existing: labelled,
            pins: vec![],
            labels: vec![],
            wires: vec![],
        });
        Ok(self.nets.len() - 1)
    }

    /// `net` carries `amps` of this block's load. A net the design already had may carry more
    /// than that, so its figure is left to the designer.
    fn carry(&mut self, net: usize, amps: f64) {
        let name = self.nets[net].name.clone();
        let declared = self.p.constraints.net_currents_a.get(&name).copied();
        match declared {
            None if !self.nets[net].existing => self.nets[net].current_a = Some(amps),
            None => self.warn(format!(
                "net {name} carries {amps} A of this block and has no declared current; declare its total with SetNetCurrent"
            )),
            Some(have) => self.warn(format!(
                "net {name} is declared at {have} A and this block adds up to {amps} A; raise it with SetNetCurrent unless that is included"
            )),
        }
    }

    /// `<first part>_<suffix>`, or with a number appended when the design already uses it.
    fn unique_name(&self, suffix: &str) -> String {
        let base = match self.parts.first() {
            Some(part) => format!("{}_{suffix}", part.refdes),
            None => suffix.to_string(),
        };
        if !self.taken(&base) {
            return base;
        }
        (2..)
            .map(|k| format!("{base}_{k}"))
            .find(|n| !self.taken(n))
            .expect("an unused number exists")
    }

    /// Whether the design or this block already has a net called `name`.
    fn taken(&self, name: &str) -> bool {
        self.netlist.nets.contains_key(name)
            || self.nets.iter().any(|x| x.name == name)
            || self.p.schematic.labels.values().any(|l| l.name == name)
    }

    /// Resets are never joined on a guess: when `port` was not bound and the design already has a
    /// net that reads like a reset, say how to join it.
    fn warn_of_other_resets(&mut self, port: &str, net: usize) {
        const NAMES: [&str; 7] = ["NRST", "RST", "RSTN", "RESET", "NRESET", "RESETN", "MCLR"];
        if self.bindings.contains_key(port) {
            return;
        }
        let own = self.nets[net].name.clone();
        let reads_like_reset = |name: &str| {
            let letters = name.chars().filter(char::is_ascii_alphanumeric);
            let letters = letters.collect::<String>().to_uppercase();
            NAMES.contains(&letters.as_str())
        };
        let labels = self.p.schematic.labels.values();
        let others: BTreeSet<String> = labels
            .map(|l| l.name.trim().to_string())
            .filter(|n| *n != own && reads_like_reset(n))
            .collect();
        for other in others {
            self.warn(format!(
                "the design already has a net {other}; port {port} is on {own} and NOT connected to it. If they are the same reset, bind {port} to {other} with net_bindings, or label the other pins {own}"
            ));
        }
    }

    /// A signal net of the block's own, `<first part>_<suffix>`.
    fn internal(&mut self, suffix: &str) -> Result<usize, BlockError> {
        let name = self.unique_name(suffix);
        self.named(&name, NetKind::Signal, None)
    }

    /// Put pin `number` of `part` on `net` with a label.
    fn join(&mut self, net: usize, part: usize, number: &str) {
        let pin = PlanPin {
            part,
            pin: number.into(),
        };
        self.nets[net].pins.push(pin.clone());
        self.nets[net].labels.push(pin);
    }

    fn no_connect(&mut self, part: usize, number: &str) {
        self.no_connects.push(PlanPin {
            part,
            pin: number.into(),
        });
    }

    /// Draw `links` in series from `top` to `bottom`. `between[i]` is the net between link `i`
    /// and the next; `None` is a node of the chain only, named by the netlist rules.
    fn chain(&mut self, top: usize, links: Vec<Link>, between: &[Option<usize>], bottom: usize) {
        debug_assert_eq!(links.len(), between.len() + 1);
        self.join(top, links[0].part, &links[0].top);
        for (pair, net) in links.windows(2).zip(between) {
            let upper = PlanPin {
                part: pair[0].part,
                pin: pair[0].bottom.clone(),
            };
            let lower = PlanPin {
                part: pair[1].part,
                pin: pair[1].top.clone(),
            };
            let i = match net {
                Some(i) => {
                    self.nets[*i].labels.push(upper.clone());
                    *i
                }
                None => {
                    // `netlist::build` names an unlabelled net after its lowest pin.
                    let key = |q: &PlanPin| (self.parts[q.part].refdes.clone(), q.pin.clone());
                    let (refdes, pin) = key(&upper).min(key(&lower));
                    self.nets.push(PlanNet {
                        name: format!("N_{refdes}_{pin}"),
                        kind: NetKind::Signal,
                        port: None,
                        voltage_v: None,
                        current_a: None,
                        existing: false,
                        pins: vec![],
                        labels: vec![],
                        wires: vec![],
                    });
                    self.nets.len() - 1
                }
            };
            self.nets[i].pins.extend([upper.clone(), lower.clone()]);
            self.nets[i].wires.push((upper, lower));
        }
        if let Some(last) = links.last() {
            self.join(bottom, last.part, &last.bottom);
        }
        self.items.push(Item::Chain(links));
    }

    fn finish(mut self, req: &BlockRequest) -> Result<BlockPlan, BlockError> {
        // A power port only names a rail (ADR-0105). Say where nothing in sight supplies it.
        for i in 0..self.nets.len() {
            let net = &self.nets[i];
            let driven = self.netlist.nets.get(&net.name).is_some_and(has_source)
                || net.pins.iter().any(|x| {
                    self.defs[x.part]
                        .pin(&x.pin)
                        .is_some_and(|d| d.electrical_type == PinType::PowerOut)
                });
            // A buck feeds its output through the inductor, and a connector feeds the others.
            let port = net.port.as_deref();
            let fed = match self.info.kind {
                "usb_c_sink" | "input_protection" => true,
                "buck_converter" => port == Some("vout"),
                _ => false,
            };
            if net.kind == NetKind::Supply && !driven && !fed {
                let text = format!(
                    "net {} has no source in the design yet: connect the regulator or connector that feeds it; ERC-003 reports the rail until then",
                    net.name
                );
                self.warn(text);
            }
        }
        layout::place(self.p, req, &self.items, &self.defs, &mut self.parts)?;
        Ok(BlockPlan {
            kind: self.info.kind,
            title: self.info.title,
            parts: self.parts,
            nets: self.nets,
            no_connects: self.no_connects,
            values: self.values,
            assumptions: self.assumptions,
            notes: self.notes,
            warnings: self.warnings,
            basis: self.basis,
        })
    }
}

/// Name, value and unit of a computed value's input.
type In<'s> = (&'s str, f64, &'s str);

#[cfg(test)]
mod tests;
