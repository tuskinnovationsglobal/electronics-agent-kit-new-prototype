import { describe, expect, it } from "vitest";
import pkg from "../package.json";
import tauri from "../src-tauri/tauri.conf.json";
import { APP_VERSION, describeVersion } from "./version";

describe("app version", () => {
  it("starts with the version the Tauri bundle is built with", () => {
    expect(pkg.version).toBe(tauri.version);
    expect(APP_VERSION.startsWith(tauri.version)).toBe(true);
  });

  it("names the release, commit and build date like `eak --version`", () => {
    const sha = "0123abcdef0123abcdef0123abcdef0123abcdef";
    expect(describeVersion("0.2.0-rc.8", sha, "2026-12-25")).toBe("0.2.0-rc.8 (0123abc, built 2026-12-25)");
    expect(describeVersion("0.2.0", sha)).toBe("0.2.0 (0123abc)");
    expect(describeVersion("0.2.0")).toBe("0.2.0 (development build)");
    expect(describeVersion("0.2.0", "unknown", "2026-12-25")).toBe("0.2.0 (development build)");
  });
});
