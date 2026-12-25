//! Which build this is: the string `eak --version`, `eak-mcp --version`, `eak-term --version`
//! and Help > About EAK print (the last one builds the same text in `apps/desktop/src/version.ts`).
//!
//! The release workflow sets three variables while compiling, from the same commit it records in
//! `provenance.json`: `EAK_RELEASE_VERSION` (semantic version with its pre-release tag),
//! `EAK_COMMIT` (full commit id; `scripts/install-source.*` set it too) and `EAK_BUILD_DATE`
//! (UTC, `YYYY-MM-DD`). Without a commit the build says it is a development build.
//!
//! Std only, no other module of this crate: `eak-term` compiles this file directly because the
//! terminal engine has no design access.

/// The semantic version of this build.
pub const SEMVER: &str = match option_env!("EAK_RELEASE_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

/// For example `0.2.0-rc.8 (0123abc, built 2026-12-25)`.
pub fn build_version() -> String {
    let commit = option_env!("EAK_COMMIT");
    let date = option_env!("EAK_BUILD_DATE");
    describe(SEMVER, commit, date)
}

fn is_commit(c: &str) -> bool {
    c.len() >= 7 && c.bytes().all(|b| b.is_ascii_hexdigit())
}

fn describe(semver: &str, commit: Option<&str>, date: Option<&str>) -> String {
    let commit = commit.filter(|c| is_commit(c)).map(|c| &c[..7]);
    let date = date.filter(|d| !d.is_empty());
    match (commit, date) {
        (Some(c), Some(d)) => format!("{semver} ({c}, built {d})"),
        (Some(c), None) => format!("{semver} ({c})"),
        (None, _) => format!("{semver} (development build)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_names_its_version_commit_and_date() {
        let sha = "0123abcdef0123abcdef0123abcdef0123abcdef";
        assert_eq!(
            describe("0.2.0-rc.8", Some(sha), Some("2026-12-25")),
            "0.2.0-rc.8 (0123abc, built 2026-12-25)"
        );
        assert_eq!(describe("0.2.0", Some(sha), None), "0.2.0 (0123abc)");
    }

    #[test]
    fn an_unrecorded_commit_is_a_development_build() {
        for commit in [None, Some(""), Some("unknown")] {
            assert_eq!(
                describe("0.2.0", commit, Some("2026-12-25")),
                "0.2.0 (development build)"
            );
        }
    }
}
