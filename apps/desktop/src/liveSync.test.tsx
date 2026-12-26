// Live synchronisation: the backend's revision-changed event makes the open workspace show an
// agent's commit at once, refetching once, only for the areas that changed, and never from an
// event that is older than what is on screen.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { IPC_COMMANDS } from "./api";
import { App } from "./App";
import { ercResult, fixture } from "./fixture.test-data";
import { domainReport } from "./domain.test-data";
import { acceptsSnapshot, exactChange, isStale, needsRefetch, REVISION_EVENT, withSavedChecks, type RevisionChange } from "./revisionSync";
import { registerWorkspace } from "./shell/registry";
import { shellCmd } from "./shell.test-data";
import type { CheckResult, EngineEvent } from "./types";

const ev = (over: Partial<RevisionChange>): RevisionChange => ({
  project_id: "prj_1",
  dir: "/projects/fixture.eak",
  revision_before: 7,
  revision_after: 8,
  source: "harness",
  session_id: "sess-1",
  areas: ["pcb"],
  ...over,
});

describe("revision event decisions", () => {
  const shown = { projectId: "prj_1", revision: 7 };

  it("treats other projects and already-shown revisions as stale", () => {
    expect(isStale(ev({}), shown)).toBe(false);
    expect(isStale(ev({ revision_after: 7 }), shown)).toBe(true);
    expect(isStale(ev({ revision_after: 5, revision_before: 4 }), shown)).toBe(true);
    expect(isStale(ev({ project_id: "prj_other" }), shown)).toBe(true);
  });

  it("accepts a fetched snapshot only when it is the same project and strictly newer", () => {
    expect(acceptsSnapshot({ projectId: "prj_1", revision: 8 }, shown)).toBe(true);
    expect(acceptsSnapshot({ projectId: "prj_1", revision: 7 }, shown)).toBe(false);
    expect(acceptsSnapshot({ projectId: "prj_2", revision: 9 }, shown)).toBe(false);
  });

  it("knows which areas an exact change touched, and refetches everything otherwise", () => {
    const exact = exactChange(ev({}), shown);
    expect(exact).not.toBeNull();
    expect(needsRefetch(exact, 8, ["schematic", "pcb"])).toBe(true);
    expect(needsRefetch(exact, 8, ["library"])).toBe(false);
    // The event skipped revisions the screen never saw: its areas say nothing about them.
    expect(exactChange(ev({ revision_before: 9, revision_after: 10 }), shown)).toBeNull();
    expect(needsRefetch(null, 8, ["library"])).toBe(true);
    // An exact change for another revision, or one without area information, never skips a refetch.
    expect(needsRefetch(exact, 9, ["library"])).toBe(true);
    expect(needsRefetch(ev({ areas: [] }), 8, ["library"])).toBe(true);
  });
});

describe("saved check reports", () => {
  it("adds a report another process saved, and replaces only an older one", () => {
    const saved = ercResult(7);
    expect(withSavedChecks({}, [saved]).erc).toBe(saved);
    const shown = { erc: ercResult(7) };
    // The same run is already shown: nothing changes, so nothing re-renders.
    expect(withSavedChecks(shown, [saved])).toBe(shown);
    expect(withSavedChecks(shown, [ercResult(8)]).erc!.report.revision).toBe(8);
    expect(withSavedChecks({ erc: ercResult(9) }, [ercResult(8)]).erc!.report.revision).toBe(9);
    expect(withSavedChecks(shown, [])).toBe(shown);
  });
});

type Call = { cmd: string; args: Record<string, unknown> };
let calls: Call[];
let revision: number;
/** What an external `eak check erc` leaves: an event at the same revision, and the saved report. */
let evidence: { events: EngineEvent[]; saved: CheckResult[] };
const count = (cmd: string) => calls.filter((c) => c.cmd === cmd).length;

beforeEach(() => {
  calls = [];
  revision = 7;
  evidence = { events: [], saved: [] };
  mockIPC(
    (cmd, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      calls.push({ cmd, args });
      if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown command ${cmd}`);
      switch (cmd) {
        case "recent_projects":
          return [{ path: "/projects/fixture.eak", project_id: "prj_1", name: "Fixture board", revision: 7, last_opened_ms: 1 }];
        case "open_project":
        case "current_project":
          return fixture(revision);
        case "events_since":
          return evidence.events.filter((e) => e.seq > (args.seq as number));
        case "saved_checks":
          return evidence.saved;
        case "connectivity":
          return { revision, net_groups: {}, shorts: [], ratsnest: [] };
        case "domain_classification":
          return domainReport(revision);
        default: {
          const h = shellCmd(cmd, null);
          if (h.handled) return h.value;
          throw new Error(`unexpected ${cmd}`);
        }
      }
    },
    { shouldMockEvents: true },
  );
});

afterEach(() => {
  cleanup();
  clearMocks();
});

async function openFromRecent() {
  render(<App />);
  fireEvent.click((await screen.findAllByText("Fixture board"))[0]);
  await screen.findByText("revision 7");
  // Let the workspace's effects (including the event listener registration) settle.
  await act(async () => {
    await new Promise((r) => setTimeout(r, 50));
  });
}

const announce = (e: RevisionChange) => act(async () => emit(REVISION_EVENT, e));

describe("workspace live synchronisation", () => {
  it("shows an agent's commit from the event, refetching the snapshot once and only the changed areas", async () => {
    await openFromRecent();
    const snapshots = count("current_project");
    const airwires = count("connectivity");
    const classifications = count("domain_classification");

    revision = 8;
    await announce(ev({ areas: ["pcb"] }));
    await screen.findByText("revision 8");
    expect(count("current_project")).toBe(snapshots + 1);
    // PCB changed: the airwires are recomputed, the schematic-level classification is not.
    await waitFor(() => expect(count("connectivity")).toBe(airwires + 1));
    expect(count("domain_classification")).toBe(classifications);
  });

  // Regression: the terminal header said "rev 0" until the app closed, whatever the revision was.
  it("tells the other workspaces the revision on screen, not the one the project was opened at", async () => {
    const off = registerWorkspace({ id: "probe", label: "Probe", render: (c) => <p>probe at rev {c.revision}</p> });
    try {
      await openFromRecent();
      fireEvent.click(screen.getByRole("button", { name: "Probe" }));
      await screen.findByText("probe at rev 7");
      revision = 8;
      await announce(ev({ areas: ["pcb"] }));
      await screen.findByText("probe at rev 8");
    } finally {
      off();
    }
  });

  it("skips derived refetches when nothing they read changed", async () => {
    await openFromRecent();
    const airwires = count("connectivity");
    revision = 8;
    await announce(ev({ areas: ["manufacturing"] }));
    await screen.findByText("revision 8");
    expect(count("connectivity")).toBe(airwires);
  });

  it("shows a check another process ran at the revision on screen", async () => {
    await openFromRecent();
    const reads = count("saved_checks");
    evidence = {
      events: [{ seq: 1, op_id: "", kind: "evidence_recorded", actor: "engine", summary: "ERC evidence for revision 7", revision: 7, timestamp_ms: 1 }],
      saved: [ercResult(7)],
    };
    // The event poll (1.5 s) finds it; the project itself did not move, so it is not refetched.
    const snapshots = count("current_project");
    await waitFor(() => expect(count("saved_checks")).toBeGreaterThan(reads), { timeout: 4000 });
    expect(count("current_project")).toBe(snapshots);
  });

  it("ignores stale events and events for another project", async () => {
    await openFromRecent();
    const snapshots = count("current_project");
    await announce(ev({ revision_before: 6, revision_after: 7 }));
    await announce(ev({ project_id: "prj_other", revision_before: 7, revision_after: 9 }));
    // Give any (wrongly) triggered fetch time to happen before asserting that none did.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 50));
    });
    expect(count("current_project")).toBe(snapshots);
    expect(screen.getByText("revision 7")).toBeTruthy();
  });
});
