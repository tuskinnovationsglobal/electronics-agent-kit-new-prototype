// Settings › AI tools (remap W2-E, Traycer review §11.3 item 8). First the ways to sign in, the same
// list as in the Agents workspace (ADR-0087). Then one row per coding-agent CLI with the facts its
// own commands report (found / version / signed in / connected to this project / reason) and real
// actions: Connect and Disconnect register or remove EAK's MCP server through the tool's own CLI. A state EAK cannot read is shown as "unknown", never as "yes"; a tool
// that is not installed is "Not found". Working with an agent happens in the Agents panel (ADR-0075).
import { useCallback, useEffect, useState } from "react";
import { SignInList } from "../agents/SignInList";
import { onEnd } from "../agents/signIn";
import { useReadiness } from "../agents/useReadiness";
import { api } from "../api";
import type { ConnectStart } from "../ModelSettings";
import {
  connectBlocker,
  connectedText,
  foundText,
  reasonText,
  signedInText,
  type ToolStatus,
} from "./aiTools";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function AiToolsSettings({ onModel, onTerminal }: { onModel: (start?: ConnectStart) => void; onTerminal?: () => void }) {
  const agents = useReadiness(true);
  const [rows, setRows] = useState<ToolStatus[] | null>(null);
  const [probing, setProbing] = useState(false);
  const [projectOpen, setProjectOpen] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const probe = useCallback(async () => {
    setProbing(true);
    setError(null);
    try {
      setProjectOpen(await api.currentProject().then(() => true, () => false));
      setRows(await api.agentTools());
    } catch (e) {
      setError(`Could not check the AI tools: ${message(e)}`);
    } finally {
      setProbing(false);
    }
  }, []);

  useEffect(() => {
    void probe();
    return onEnd(() => void probe());
  }, [probe]);

  /** Run one action; a returned row replaces the tool's row. */
  const act = async (key: string, run: () => Promise<string | ToolStatus>) => {
    setBusy(key);
    setError(null);
    setNotice(null);
    try {
      const out = await run();
      if (typeof out === "string") setNotice(out);
      else {
        setRows((rs) => rs?.map((r) => (r.id === out.id ? out : r)) ?? null);
        setNotice(`${out.label}: connected to this project: ${connectedText(out)}`);
      }
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="ai-tools">
      <h3>Sign in</h3>
      {agents.readiness ? (
        <SignInList
          readiness={agents.readiness}
          checking={agents.checking || probing}
          onRecheck={async () => {
            await Promise.all([agents.recheck(), probe()]);
          }}
          onConnect={onModel}
          showTerminal={onTerminal}
        />
      ) : (
        <p className={agents.error ? "error" : "muted"}>{agents.error ? `EAK could not check your agents: ${agents.error}` : "Checking your agents…"}</p>
      )}
      <h3>Agents and the open project</h3>
      <p className="muted">
        Connect gives the tool access to the open project through EAK's own commands and checks (MCP server eak-mcp).
        The Agents panel does this for you when you send the first message.
      </p>
      <div className="row">
        <button type="button" onClick={() => void probe()} disabled={probing} title={probing ? "Checking…" : undefined}>
          {probing ? "Checking…" : "Check again"}
        </button>
        {!projectOpen && rows && <span className="muted">No project is open: Connect needs one.</span>}
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {notice && <p role="status">{notice}</p>}
      {!rows && !error && <p className="muted">Checking the AI tools on this computer…</p>}
      {rows && (
        <table className="settings-table" aria-label="AI tools">
          <thead>
            <tr>
              <th>Tool</th>
              <th>Installed</th>
              <th>Signed in</th>
              <th>Connected to this project</th>
              <th>Details</th>
              <th>Actions</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((t) => {
              const connect = connectBlocker(t, projectOpen);
              const disconnect = t.connected === true ? null : "Not connected to this project";
              return (
                <tr key={t.id} data-tool={t.id}>
                  <th scope="row">{t.label}</th>
                  <td>{foundText(t)}</td>
                  <td title={t.auth_detail ?? undefined}>{signedInText(t)}</td>
                  <td title={t.connection_scope ?? undefined}>{connectedText(t)}</td>
                  <td className="muted">{reasonText(t) ?? t.auth_detail ?? ""}</td>
                  <td className="actions">
                    <button
                      type="button"
                      disabled={!!connect || busy !== null}
                      title={connect ?? t.connection_scope ?? undefined}
                      onClick={() => void act(`connect:${t.id}`, () => api.agentToolConnect(t.id))}
                    >
                      Connect
                    </button>
                    <button type="button" disabled={!!disconnect || busy !== null} title={disconnect ?? undefined} onClick={() => void act(`disconnect:${t.id}`, () => api.agentToolDisconnect(t.id))}>
                      Disconnect
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <h3>Saved models and keys</h3>
      <p className="muted">Change, test or remove a saved model provider.</p>
      <div className="row">
        <button type="button" onClick={() => onModel()}>
          Model settings…
        </button>
      </div>
    </div>
  );
}
