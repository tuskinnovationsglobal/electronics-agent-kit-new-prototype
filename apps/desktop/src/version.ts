// The desktop app's version, the same text `eak --version` prints (crates/eak-core/src/version.rs).
// The release workflow sets EAK_RELEASE_VERSION, EAK_COMMIT and EAK_BUILD_DATE while building
// (vite.config.ts exposes exactly those); otherwise the version is the package manifest's, kept
// equal to tauri.conf.json and the workspace Cargo.toml (scripts/check-release-docs.sh).
import pkg from "../package.json";

export function describeVersion(semver: string, commit?: string, date?: string): string {
  if (!commit || !/^[0-9a-f]{7,}$/i.test(commit)) return `${semver} (development build)`;
  return `${semver} (${commit.slice(0, 7)}${date ? `, built ${date}` : ""})`;
}

export const APP_VERSION: string = describeVersion(
  import.meta.env.EAK_RELEASE_VERSION || pkg.version,
  import.meta.env.EAK_COMMIT,
  import.meta.env.EAK_BUILD_DATE,
);
