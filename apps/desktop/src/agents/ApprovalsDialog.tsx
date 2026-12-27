// The person's side of an approval request (ADR-0131). A bar over every workspace says that an
// agent waits; the dialog names the objects, whose they are, who asks and why, and takes Approve or
// Deny with a note. This is the only place an approval is given: a yes in a chat is not one.
import { useState } from "react";
import { api } from "../api";
import { actorName } from "../shell/activity";
import { useEscape } from "../shell/useEscape";
import type { ApprovalRequest, Approvals } from "./approvals";

const message = (e: unknown) => String(e).replace(/^Error: /, "");
const when = (ms: number | null) => (ms ? new Date(ms).toLocaleString() : "—");
const STATE: Record<ApprovalRequest["state"], string> = {
  pending: "Waiting for you",
  approved: "Approved, not used yet",
  denied: "Denied",
  used: "Approved and done",
  void: "Void: the objects changed",
  expired: "Expired",
};
const owner = (o: string) => (o.startsWith("agent:") ? o.split(" and ").map(actorName).join(" and ") : o);

export function ApprovalsBar({ pending, onOpen }: { pending: ApprovalRequest[]; onOpen: () => void }) {
  if (pending.length === 0) return null;
  const one = pending[0];
  return (
    <div className="approvals-bar" role="alert" data-approvals-bar>
      <span>
        {pending.length === 1 ? (
          <>
            <strong>{actorName(one.requested_by)}</strong> asks for your approval: {one.title}
          </>
        ) : (
          <strong>{pending.length} requests of agents wait for your approval</strong>
        )}
      </span>
      <button type="button" className="primary" onClick={onOpen}>
        Review
      </button>
    </div>
  );
}

function RequestCard({ r, working, onDecide }: { r: ApprovalRequest; working: boolean; onDecide: (r: ApprovalRequest, approve: boolean, note: string) => void }) {
  const [note, setNote] = useState("");
  return (
    <section className="approval-card" aria-label={r.title} data-approval={r.id}>
      <h4>{r.title}</h4>
      <p>
        <strong>{actorName(r.requested_by)}</strong> asked at revision {r.revision}, {when(r.created_ms)}
        {r.attempts > 1 ? ` (tried ${r.attempts} times)` : ""}. Project {r.project_name}.
      </p>
      <p>{r.reason ? <>Reason, as the agent wrote it: {r.reason}</> : <span className="muted">The agent gave no reason.</span>}</p>
      <table className="approval-objects">
        <thead>
          <tr>
            <th>Object</th>
            <th>Details</th>
            <th>Belongs to</th>
          </tr>
        </thead>
        <tbody>
          {r.objects.map((o) => (
            <tr key={`${o.kind}-${o.id}`}>
              <td>
                {o.kind} <strong>{o.name}</strong>
              </td>
              <td>{o.detail}</td>
              <td>{owner(o.owner)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {r.count > r.objects.length && <p className="muted">and {r.count - r.objects.length} more</p>}
      <p className="muted">Your approval is for this one operation on these objects as they are now. It can be undone afterwards.</p>
      <div className="approval-decide">
        <label className="approval-note">
          Note to the agent (optional)
          <input value={note} maxLength={1000} onChange={(e) => setNote(e.target.value)} />
        </label>
        <div className="dlg-actions">
          <button type="button" disabled={working} onClick={() => onDecide(r, false, note)}>
            Deny
          </button>
          <button type="button" className="danger" disabled={working} onClick={() => onDecide(r, true, note)}>
            Approve deletion
          </button>
        </div>
      </div>
    </section>
  );
}

export function ApprovalsDialog({ approvals, onClose }: { approvals: Approvals; onClose: () => void }) {
  useEscape(onClose);
  const [working, setWorking] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const decide = async (r: ApprovalRequest, approve: boolean, note: string) => {
    setWorking(true);
    try {
      await api.approvalDecide(r.project_id, r.id, approve, note);
      const who = actorName(r.requested_by);
      setResult({ ok: true, text: approve ? `Approved once for ${who}; the agent is told.` : `Denied; ${who} is told.` });
    } catch (e) {
      setResult({ ok: false, text: `Not decided: ${message(e)}` });
    } finally {
      await approvals.reload();
      setWorking(false);
    }
  };
  const past = approvals.requests.filter((r) => r.state !== "pending").reverse();
  return (
    <div className="palette-backdrop" onClick={onClose}>
      <div className="palette eco-preview proposal-review approvals" role="dialog" aria-modal="true" aria-label="Approval requests" onClick={(e) => e.stopPropagation()}>
        <h3>Approval requests</h3>
        <div className="proposal-body">
          {approvals.error && (
            <p role="alert" className="explorer-error">
              The requests could not be read: {approvals.error}
            </p>
          )}
          {result && (
            <p role="status" className={result.ok ? "muted" : "explorer-error"}>
              {result.text}
            </p>
          )}
          {!approvals.error && approvals.pending.length === 0 && <p className="muted">No agent waits for your approval.</p>}
          {approvals.pending.map((r) => (
            <RequestCard key={r.id} r={r} working={working} onDecide={(...a) => void decide(...a)} />
          ))}
          {past.length > 0 && (
            <details>
              <summary>Earlier requests ({past.length})</summary>
              <ul className="approval-past">
                {past.slice(0, 50).map((r) => (
                  <li key={r.id} data-approval-past={r.id} data-state={r.state}>
                    <strong>{STATE[r.state]}</strong> {r.title} · {actorName(r.requested_by)} · {when(r.decided_ms ?? r.created_ms)}
                    {r.note ? ` · ${r.note}` : ""}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
        <div className="dlg-actions">
          <button type="button" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}
