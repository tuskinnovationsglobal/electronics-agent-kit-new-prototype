//! The engineering playbook every agent receives at launch (ADR-0083). One Markdown file: the
//! MCP server sends it as its `instructions`, the in-app agent carries it in its system prompt,
//! and `eak-agents` appends it to a launched CLI's system prompt where that CLI supports it.

/// The whole playbook. Its "Short version" comes first because some clients cut server
/// instructions after about 2,000 characters.
pub const PLAYBOOK: &str = include_str!("../../../docs/agents/PLAYBOOK.md");

/// How the playbook's tool names map to what the in-app agent is offered.
pub const IN_APP_NOTE: &str = "In this session you call every tool you are offered directly. Run ERC with run_erc and DRC with run_drc instead of run_check, and read the project with get_design_summary instead of project_info. There is no design_stage, find_tools, render_schematic, render_board, design_plan, import_kicad_part, job, approval, agent or export tool here, and run_drc always runs the whole DRC: when the playbook asks for one, say what the person should look at or run in the app. SyncSchematicToPcb with a failing gate goes to the person, who sees the failing findings and decides.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_version_survives_a_client_that_cuts_instructions() {
        let end = PLAYBOOK.find("\n## 1. ").unwrap();
        assert!(end < 2_048, "the short version ends at byte {end}");
        for must in ["design_stage", "schematic_readability", "find_tools"] {
            assert!(PLAYBOOK[..end].contains(must), "{must}");
        }
    }

    #[test]
    fn the_playbook_stays_concise_and_has_a_decision_tree() {
        let (guide, tree) = PLAYBOOK.split_once("## Decision tree").unwrap();
        let words = guide.split_whitespace().count();
        assert!(words <= 1_200, "{words} words before the decision tree");
        for class in ["ERC", "Readability", "Unrouted net", "DRC"] {
            assert!(tree.contains(&format!("**{class}**")), "{class}");
        }
    }
}
