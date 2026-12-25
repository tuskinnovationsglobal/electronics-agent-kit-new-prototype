//! The short form of the engineering playbook (`docs/agents/PLAYBOOK.md`, ADR-0083) that EAK adds
//! to a launched tool's own system prompt, for tools with a documented way to do so. The full
//! text reaches every tool as the instructions of EAK's MCP server.

/// One line of plain ASCII without quotes, percent signs or backslashes: it is passed as a command
/// argument and, for Codex, inside a TOML string, on every platform.
pub const BRIEF: &str = "You are working on an EAK electronics project through the eak MCP server. \
Before the first change call its guide tool with topic playbook and follow it, then call project_info and design_stage. \
Work in stages: requirements, schematic, schematic verified, PCB, PCB verified, outputs. \
Use real library parts and never invent a pin map. Draw one function per sheet, wire inside a block and label between blocks. \
After every sheet run render_schematic and look at the picture, then schematic_readability, then run_check with erc, and fix what they report. \
SyncSchematicToPcb is refused while ERC or readability has errors, and only a person can waive a gate. \
Place connectors, then ICs, then their satellites; route critical nets before AutoRoute; look at render_board after placement and after routing; then run_check with drc. \
Most tools are not listed: find_tools searches them all. \
Never call a design verified or manufacturing-ready. When you are blocked, stop and report what fails.";

#[cfg(test)]
mod tests {
    use super::BRIEF;

    #[test]
    fn the_brief_is_safe_as_an_argument_and_in_a_toml_string() {
        let bytes = BRIEF.len();
        assert!(bytes < 2_000, "{bytes} bytes");
        assert!(BRIEF.is_ascii());
        assert!(!BRIEF.contains(['"', '\\', '%', '\n', '\'']));
        assert!(BRIEF.contains("topic playbook"));
    }
}
