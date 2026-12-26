//! Stage gates for agents (ADR-0083): requirements → schematic → schematic verified → pcb →
//! pcb verified → outputs.
//!
//! A gate is recomputed from the project every time. It never trusts a stored report or an
//! agent's word, and it runs the checks at their default severities, so a rule an agent disabled
//! or re-graded with `SetRuleConfig` still holds the gate. Only a person can let work pass a
//! failing gate: through the harness waiver, or by approving the command in the app.

use crate::tools::commands::{describe, Domain};
use eak_core::Project;
use eak_runtime::Command;
use eak_validation::{erc, readability, Finding, Report, Severity};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Gate in front of `SyncSchematicToPcb`.
pub const PCB_SYNC: &str = "pcb_sync";
/// Warnings that hold the PCB gate like errors: a net that goes nowhere, and a board nobody can
/// program (ADR-0105). They stay warnings while the schematic is being drawn.
pub const HOLDING: [&str; 2] = eak_validation::gates::HOLDING;
/// Findings quoted in a refusal message.
const QUOTED: usize = 3;

/// One check behind a gate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GateCheck {
    pub check: &'static str,
    /// Findings that hold the gate.
    pub errors: usize,
    /// The harness tool call that shows this check's findings.
    pub run: &'static str,
}

/// A gate evaluated on one revision.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gate {
    pub gate: &'static str,
    pub revision: u64,
    /// No check behind the gate has an error. Not a claim that the design is correct.
    pub clear: bool,
    pub checks: Vec<GateCheck>,
    /// The findings that hold the gate.
    pub findings: Vec<Finding>,
    /// Identifies this project and exactly these findings; a waiver names it.
    pub fingerprint: String,
}

impl Gate {
    fn new(gate: &'static str, p: &Project, checks: Vec<(Report, &'static str)>) -> Gate {
        let mut rows = vec![];
        let mut findings = vec![];
        for (report, run) in checks {
            let check = match report.check.as_str() {
                "ERC" => "erc",
                _ => "readability",
            };
            let mut held = report.findings;
            held.retain(|f| f.severity == Severity::Error || HOLDING.contains(&f.rule_id.as_str()));
            rows.push(GateCheck {
                check,
                errors: held.len(),
                run,
            });
            findings.extend(held);
        }
        Gate {
            gate,
            revision: p.revision,
            clear: findings.is_empty(),
            checks: rows,
            fingerprint: fingerprint(gate, p, &findings),
            findings,
        }
    }

    /// What holds the gate and which tools to run, for a refusal.
    pub fn message(&self) -> String {
        let failing: Vec<String> = self
            .checks
            .iter()
            .filter(|c| c.errors > 0)
            .map(|c| {
                format!(
                    "{} has {} finding(s) to fix, see {}",
                    c.check, c.errors, c.run
                )
            })
            .collect();
        let quoted: Vec<String> = self
            .findings
            .iter()
            .take(QUOTED)
            .map(|f| format!("{}: {}", f.rule_id, f.message))
            .collect();
        format!(
            "the {} gate fails at revision {}: {}. First findings: {}",
            self.gate,
            self.revision,
            failing.join("; "),
            quoted.join("; ")
        )
    }
}

fn fingerprint(gate: &str, p: &Project, findings: &[Finding]) -> String {
    let mut lines: Vec<String> = findings
        .iter()
        .map(|f| format!("{}\u{1f}{}", f.id, f.message))
        .collect();
    lines.sort_unstable();
    let mut h = Sha256::new();
    h.update(gate.as_bytes());
    h.update([0x1e]);
    h.update(p.id.as_bytes());
    for l in &lines {
        h.update([0x1e]);
        h.update(l.as_bytes());
    }
    let hex = format!("{:x}", h.finalize());
    hex[..16].to_string()
}

/// The project with its rule configuration cleared: every rule on, at its default severity.
fn at_default_rules(p: &Project) -> Project {
    let mut q = p.clone();
    q.constraints.rules.clear();
    q
}

/// The verified-schematic gate: no ERC error and no error-level readability finding.
pub fn pcb_sync(p: &Project) -> Gate {
    let q = at_default_rules(p);
    let checks = vec![
        (erc::run(&q), "run_check {\"check\":\"erc\"}"),
        (readability::run(&q, None).report, "schematic_readability"),
    ];
    Gate::new(PCB_SYNC, p, checks)
}

/// Whether a command is, or (in a batch) contains, the schematic-to-PCB synchronisation.
pub fn carries_pcb_sync(c: &Command) -> bool {
    match c {
        Command::SyncSchematicToPcb | Command::SyncSchematicToPcbSelected { .. } => true,
        Command::Batch { commands, .. } => commands.iter().any(carries_pcb_sync),
        _ => false,
    }
}

/// The schematic or library edit that runs before the synchronisation in the same batch, if any:
/// its result would reach the board without having been checked.
pub fn unchecked_edit_before_sync(c: &Command) -> Option<String> {
    let Command::Batch { commands, .. } = c else {
        return None;
    };
    let sync = commands.iter().position(carries_pcb_sync)?;
    commands[..sync]
        .iter()
        .find(|c| matches!(describe(c).0, Domain::Schematic | Domain::Library))
        .map(Command::name)
}

/// Why `c` needs a person's decision on `p`, or `None` when no gate stands in its way.
pub fn refusal(c: &Command, p: &Project) -> Option<String> {
    if !carries_pcb_sync(c) {
        return None;
    }
    if let Some(edit) = unchecked_edit_before_sync(c) {
        return Some(format!(
            "the {PCB_SYNC} gate cannot check {edit} in the same batch as the synchronisation; apply the schematic edits first, check them, then synchronise"
        ));
    }
    let g = pcb_sync(p);
    (!g.clear).then(|| g.message())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{Point, RuleConfig};
    use eak_runtime::{Actor, CommandRequest, Engine};

    fn run(e: &mut Engine, command: Command) -> Vec<String> {
        let r = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command,
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
        r.created
    }

    fn place(component: &str, x: f64) -> Command {
        Command::PlaceSymbol {
            sheet_id: None,
            component_id: component.into(),
            position: Point::mm(x, 101.6),
            rotation: Default::default(),
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        }
    }

    fn no_connect(symbol: &str, pin: &str) -> Command {
        Command::SetNoConnect {
            symbol_id: symbol.into(),
            pin: pin.into(),
        }
    }

    #[test]
    fn erc_errors_hold_the_gate_and_the_fingerprint_follows_the_findings() {
        let mut e = Engine::in_memory(Project::new("gate"));
        let r1 = run(&mut e, place("R_0603", 101.6)).remove(0);
        let open = pcb_sync(e.project());
        assert!(!open.clear);
        assert_eq!(open.checks[0].check, "erc");
        assert_eq!(open.checks[0].errors, 2, "{open:?}");
        assert!(open.message().contains("ERC-001"), "{}", open.message());
        assert!(refusal(&Command::SyncSchematicToPcb, e.project()).is_some());
        // A revision that changes no finding keeps the fingerprint; a fixed finding does not.
        run(&mut e, Command::AddRequirement { text: "x".into() });
        assert_eq!(pcb_sync(e.project()).fingerprint, open.fingerprint);
        run(&mut e, no_connect(&r1, "1"));
        assert_ne!(pcb_sync(e.project()).fingerprint, open.fingerprint);
        run(&mut e, no_connect(&r1, "2"));
        let clear = pcb_sync(e.project());
        assert!(clear.clear, "{clear:?}");
        assert!(refusal(&Command::SyncSchematicToPcb, e.project()).is_none());
    }

    #[test]
    fn a_name_that_goes_nowhere_holds_the_gate() {
        let mut e = Engine::in_memory(Project::new("gate"));
        let r1 = run(&mut e, place("R_0603", 101.6)).remove(0);
        run(&mut e, no_connect(&r1, "1"));
        let label = Command::LabelPin {
            symbol_id: r1,
            pin: "2".into(),
            name: "NRST".into(),
            kind: Default::default(),
            scope: Default::default(),
            power_style: None,
        };
        run(&mut e, label);
        let g = pcb_sync(e.project());
        assert!(!g.clear);
        assert_eq!(g.checks[0].errors, 1, "{g:?}");
        assert_eq!(g.findings[0].rule_id, "ERC-034");
    }

    #[test]
    fn a_part_off_the_page_holds_the_gate() {
        let mut e = Engine::in_memory(Project::new("gate"));
        let r1 = run(&mut e, place("R_0603", 101.6)).remove(0);
        run(&mut e, no_connect(&r1, "1"));
        run(&mut e, no_connect(&r1, "2"));
        // Placing off the page is refused (ADR-0084); a move there only warns.
        run(
            &mut e,
            Command::MoveSymbol {
                symbol_id: r1,
                position: Point::mm(508.0, 101.6),
            },
        );
        let g = pcb_sync(e.project());
        assert_eq!(g.checks[0].errors, 0, "{g:?}");
        assert_eq!(g.checks[1].check, "readability");
        assert!(!g.clear);
        assert!(g.findings.iter().all(|f| f.rule_id == "SCH-001"));
    }

    #[test]
    fn disabling_a_rule_does_not_open_the_gate() {
        let mut e = Engine::in_memory(Project::new("gate"));
        run(&mut e, place("R_0603", 101.6));
        let mut p = e.project().clone();
        let off = RuleConfig {
            enabled: false,
            severity: None,
        };
        p.constraints.rules.insert("ERC-001".into(), off);
        assert_eq!(erc::run(&p).errors, 0);
        assert!(!pcb_sync(&p).clear);
    }

    #[test]
    fn a_batch_cannot_edit_the_schematic_on_its_way_to_the_board() {
        let batch = |commands| Command::Batch {
            commands,
            label: None,
            reject_if_new: vec![],
        };
        let edit = place("R_0603", 101.6);
        let mixed = batch(vec![edit.clone(), Command::SyncSchematicToPcb]);
        assert_eq!(
            unchecked_edit_before_sync(&mixed).as_deref(),
            Some("PlaceSymbol")
        );
        assert!(refusal(&mixed, &Project::new("gate")).is_some());
        let sync = batch(vec![Command::SyncSchematicToPcb]);
        assert!(carries_pcb_sync(&sync));
        assert_eq!(unchecked_edit_before_sync(&sync), None);
        assert!(!carries_pcb_sync(&batch(vec![edit])));
    }
}
