//! # eak-validation — the Verification Engine
//!
//! Independent of the agent: AI output is checked here, never self-certified.
//! Every report is bound to a project revision and input hash and lists the checks
//! that are not implemented (unknown is never reported as pass).

pub mod causes;
pub mod clock;
mod connector_text;
mod courtyard_overlap;
mod current;
mod design_review;
pub mod dfm;
pub mod digest;
pub mod drc;
pub mod erc;
pub mod fast;
pub mod footprint;
pub mod gates;
mod hardware_room;
pub mod holes;
mod insulation;
pub mod mech;
pub mod memo;
mod nets;
mod pairs;
pub mod partial;
pub mod pin_pad;
pub mod placement;
mod plane_return;
mod plane_webs;
mod power_tree;
mod protected;
pub mod readability;
mod reference;
pub mod report;
pub mod requirements;
mod silk_text;
pub mod sourcing;
mod stacked_pads;
pub mod state;
pub mod stress;
pub mod tables;
mod test_access;
pub mod thermal;
mod thermal_pads;
mod via_on_pour;
mod zone_clearance;

pub use causes::{Cause, FixKind};
pub use current::suggested_current;
pub use design_review::converter_output_problem;
pub use gates::{GateReport, GateState};
pub use report::{Bound, Finding, Limit, NotEvaluated, Outcome, Quantity, Report, Severity, Trace};
pub use state::{CheckState, Currency, RiskRecord, RuleResult};
