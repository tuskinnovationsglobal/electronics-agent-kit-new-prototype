//! `--version` on the shipped command-line binaries (it used to be "unknown command").
use std::process::Command;

#[test]
fn both_binaries_report_the_build_version() {
    for (bin, name) in [
        (env!("CARGO_BIN_EXE_eak"), "eak"),
        (env!("CARGO_BIN_EXE_eak-mcp"), "eak-mcp"),
    ] {
        let want = format!("{name} {}", eak_core::version::build_version());
        for arg in ["--version", "-V", "version"] {
            let out = Command::new(bin).arg(arg).output().unwrap();
            assert!(out.status.success(), "{name} {arg}");
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), want);
        }
    }
}
