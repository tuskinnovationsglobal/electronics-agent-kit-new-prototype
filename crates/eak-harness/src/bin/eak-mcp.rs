//! `eak-mcp`: the MCP stdio server alone (same as `eak mcp`), for agent configs that want a
//! dedicated command.
fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str);
    if let Some("-V" | "--version" | "version") = first {
        println!("eak-mcp {}", eak_core::version::build_version());
        return;
    }
    eak_engineering::router::on_progress(|line| eprintln!("{line}"));
    args.push("mcp".into());
    std::process::exit(eak_harness::cli::main_with(args));
}
