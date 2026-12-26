// "Sign in or connect…" of the Agents workspace: the same list as when nothing is ready yet, for
// adding another agent or provider later.
import { useEffect } from "react";
import type { ConnectStart } from "../ModelSettings";
import type { CliRef } from "./readiness";
import { SignInList } from "./SignInList";
import type { ReadinessApi } from "./useReadiness";

interface Props {
  agents: ReadinessApi;
  onClose: () => void;
  onConnect: (start: ConnectStart) => void;
  showTerminal?: () => void;
  onOpenInTerminal?: (cli: CliRef) => void;
}

export function SignInDialog({ agents, onClose, onConnect, showTerminal, onOpenInTerminal }: Props) {
  useEffect(() => {
    const esc = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", esc);
    return () => window.removeEventListener("keydown", esc);
  }, [onClose]);
  return (
    <div className="modal-backdrop">
      <div className="modal" role="dialog" aria-modal="true" aria-label="Sign in or connect">
        <header className="modal-head">
          <h2>Sign in or connect</h2>
          <button type="button" onClick={onClose}>
            Close
          </button>
        </header>
        {agents.readiness ? (
          <SignInList readiness={agents.readiness} checking={agents.checking} onRecheck={() => agents.recheck()} onConnect={onConnect} showTerminal={showTerminal} onOpenInTerminal={onOpenInTerminal} />
        ) : (
          <p className="muted">{agents.error ? `EAK could not check your agents: ${agents.error}` : "Checking your agents…"}</p>
        )}
      </div>
    </div>
  );
}
