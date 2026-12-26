// Approval requests (ADR-0131): deletions agents ask a person for, in any open project. Read when
// the app starts, when the backend says the journal changed, when a design moved, and every few
// seconds while one waits (it can become void or expire).
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";

/** Must match `APPROVALS_EVENT` in src-tauri/src/sync.rs. */
export const APPROVALS_EVENT = "eak://approvals-changed";
const POLL_MS = 5000;

/** Must match `approval_request::view` in crates/eak-harness/src/approval_request.rs. */
export interface ApprovalRequest {
  id: string;
  project_id: string;
  project_name: string;
  command: string;
  title: string;
  objects: { kind: string; id: string; name: string; detail: string; owner: string }[];
  /** All objects; `objects` lists the first 200. */
  count: number;
  requested_by: string;
  reason: string | null;
  revision: number;
  created_ms: number;
  attempts: number;
  state: "pending" | "approved" | "denied" | "used" | "void" | "expired";
  decided_by: string | null;
  decided_ms: number | null;
  note: string | null;
  used_revision: number | null;
}

export interface Approvals {
  requests: ApprovalRequest[];
  pending: ApprovalRequest[];
  /** The list could not be read: never shown as "nothing waits". */
  error: string | null;
  reload: () => Promise<void>;
}

export function useApprovals(projectId: string | null, revision: number | null): Approvals {
  const [requests, setRequests] = useState<ApprovalRequest[]>([]);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);
  const reload = useCallback(async () => {
    const mine = ++latest.current;
    if (!projectId) {
      setRequests([]);
      setError(null);
      return;
    }
    try {
      const all = await api.approvalRequests();
      if (mine !== latest.current) return;
      setRequests(Array.isArray(all) ? all : []);
      setError(null);
    } catch (e) {
      if (mine === latest.current) setError(String(e).replace(/^Error: /, ""));
    }
  }, [projectId]);
  useEffect(() => {
    void reload();
  }, [reload, revision]);
  useEffect(() => {
    let off: (() => void) | undefined;
    let live = true;
    listen(APPROVALS_EVENT, () => void reload())
      .then((f) => (live ? (off = f) : f()))
      .catch(() => {});
    return () => {
      live = false;
      off?.();
    };
  }, [reload]);
  const pending = requests.filter((r) => r.state === "pending");
  const waiting = pending.length > 0;
  useEffect(() => {
    if (!waiting) return undefined;
    const t = window.setInterval(() => void reload(), POLL_MS);
    return () => window.clearInterval(t);
  }, [waiting, reload]);
  return { requests, pending, error, reload };
}
