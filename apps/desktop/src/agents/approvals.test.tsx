// @vitest-environment jsdom
// Approval requests (ADR-0131) against a mocked Tauri IPC: the bar appears for a waiting request
// only, the dialog names the objects, their owners, who asks and why, Approve and Deny send the
// decision with the note, and a refused decision or an unreadable list is said. The backend is
// tested by src-tauri/tests/approvals.rs; the real window by e2e/scenarios/r11-approvals.json.
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { IPC_COMMANDS } from "../api";
import { useApprovals, type ApprovalRequest } from "./approvals";
import { ApprovalsBar, ApprovalsDialog } from "./ApprovalsDialog";

const request: ApprovalRequest = {
  id: "apr-1",
  project_id: "p1",
  project_name: "Fixture",
  command: "Batch",
  title: "Delete 2 footprints: C1, H1",
  objects: [
    { kind: "footprint", id: "fp1", name: "C1", detail: "C_0805 at (1.00, 2.00) mm", owner: "agent:layout@s1" },
    { kind: "footprint", id: "fp2", name: "H1", detail: "HOLE at (3.00, 2.00) mm", owner: "a person" },
  ],
  count: 2,
  requested_by: "agent:power@s2",
  reason: "not in the specification",
  revision: 7,
  created_ms: 1,
  attempts: 3,
  state: "pending",
  decided_by: null,
  decided_ms: null,
  note: null,
  used_revision: null,
};

let requests: ApprovalRequest[];
let decided: unknown[];
let listFails: boolean;
let decideFails: boolean;
beforeEach(() => {
  requests = [request];
  decided = [];
  listFails = false;
  decideFails = false;
  mockIPC((cmd, args) => {
    if (cmd.startsWith("plugin:event|")) return 1;
    if (!(IPC_COMMANDS as readonly string[]).includes(cmd)) throw new Error(`unknown ${cmd}`);
    if (cmd === "approval_requests") {
      if (listFails) throw new Error("engine state is poisoned");
      return requests;
    }
    if (cmd === "approval_decide") {
      if (decideFails) throw new Error("the objects changed since the agent asked");
      decided.push(args);
      const approve = (args as { approve: boolean }).approve;
      requests = [{ ...request, state: approve ? "approved" : "denied", decided_ms: 2 }];
      return requests[0];
    }
    throw new Error(`unmocked ${cmd}`);
  });
});
afterEach(() => {
  cleanup();
  clearMocks();
});

function Host() {
  const approvals = useApprovals("p1", 7);
  const [open, setOpen] = useState(false);
  return (
    <>
      <ApprovalsBar pending={approvals.pending} onOpen={() => setOpen(true)} />
      <button type="button" onClick={() => setOpen(true)}>
        open
      </button>
      {open && <ApprovalsDialog approvals={approvals} onClose={() => setOpen(false)} />}
    </>
  );
}

describe("approval requests", () => {
  it("names what goes, whose it is, who asks and why; Approve sends the note", async () => {
    render(<Host />);
    const bar = await screen.findByRole("alert");
    expect(bar.textContent).toContain("power (session s2)");
    expect(bar.textContent).toContain("Delete 2 footprints: C1, H1");
    fireEvent.click(within(bar).getByRole("button", { name: "Review" }));
    const card = document.querySelector('[data-approval="apr-1"]')!;
    // The dialog keeps its height in the window and scrolls its body, so a long request still shows its buttons.
    expect(screen.getByRole("dialog", { name: "Approval requests" }).classList.contains("proposal-review")).toBe(true);
    expect(card.closest(".proposal-body")).not.toBeNull();
    // The note and both decisions sit in the part of the card that stays at the lower edge while the list scrolls.
    const decide = card.querySelector(".approval-decide")!;
    expect(within(decide as HTMLElement).getByRole("button", { name: "Approve deletion" })).toBeTruthy();
    expect(within(decide as HTMLElement).getByRole("button", { name: "Deny" })).toBeTruthy();
    expect(within(decide as HTMLElement).getByLabelText("Note to the agent (optional)")).toBeTruthy();
    expect(decide.querySelector("table")).toBeNull();
    for (const text of ["not in the specification", "tried 3 times", "revision 7", "C_0805 at (1.00, 2.00) mm", "layout (session s1)", "a person"]) expect(card.textContent).toContain(text);
    fireEvent.change(screen.getByLabelText("Note to the agent (optional)"), { target: { value: "fine" } });
    fireEvent.click(screen.getByRole("button", { name: "Approve deletion" }));
    await waitFor(() => expect(decided).toEqual([{ project_id: "p1", id: "apr-1", approve: true, note: "fine" }]));
    await waitFor(() => expect(document.querySelector("[data-approvals-bar]")).toBeNull());
    expect(screen.getByRole("status").textContent).toContain("Approved once");
    expect(document.querySelector('[data-approval-past="apr-1"]')!.getAttribute("data-state")).toBe("approved");
  });

  it("Deny is sent as a denial", async () => {
    render(<Host />);
    fireEvent.click(await screen.findByRole("button", { name: "Review" }));
    fireEvent.click(screen.getByRole("button", { name: "Deny" }));
    await waitFor(() => expect(decided).toEqual([{ project_id: "p1", id: "apr-1", approve: false, note: "" }]));
  });

  it("a decision EAK refuses is said and the request stays", async () => {
    decideFails = true;
    render(<Host />);
    fireEvent.click(await screen.findByRole("button", { name: "Review" }));
    fireEvent.click(screen.getByRole("button", { name: "Approve deletion" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Not decided: the objects changed"));
    expect(document.querySelector('[data-approval="apr-1"]')).not.toBeNull();
  });

  it("shows no bar when nothing waits, and an unreadable list as an error, not as none", async () => {
    listFails = true;
    render(<Host />);
    fireEvent.click(screen.getByRole("button", { name: "open" }));
    expect((await screen.findByRole("alert")).textContent).toContain("could not be read");
    expect(screen.queryByText("No agent waits for your approval.")).toBeNull();
    expect(document.querySelector("[data-approvals-bar]")).toBeNull();
  });
});
