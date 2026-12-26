// Starting a coding agent from the Terminal workspace. A press opens a shell in the project folder
// and types the agent's plain command there, where the person sees it. EAK adds no flags and
// installs nothing: for a missing agent it shows the vendor's own install command to copy.
import { useState } from "react";
import type { Launcher } from "./api";

/** "Claude Code is not installed": the vendor's install command, to run by hand. */
export function InstallHint({ agent, onRecheck }: { agent: Launcher; onRecheck: () => void }) {
  const [note, setNote] = useState("");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(agent.install ?? "");
      setNote("Copied");
    } catch {
      setNote("Copy failed: select the command instead");
    }
  };
  return (
    <div className="term-install" data-agent={agent.name}>
      <span>{agent.label} is not installed. Its own install command:</span>
      <code>{agent.install}</code>
      <button type="button" aria-label={`Copy the ${agent.label} install command`} onClick={() => void copy()}>
        Copy
      </button>
      <button type="button" aria-label={`Look for ${agent.label} again`} onClick={onRecheck}>
        Check again
      </button>
      <span role="status">{note}</span>
    </div>
  );
}

/** The choices of an empty terminal: a plain shell, or an agent started in one. */
export function StartChoices({ agents, onStart, onRecheck, onShell }: { agents: Launcher[]; onStart: (a: Launcher) => void; onRecheck: () => void; onShell: () => void }) {
  return (
    <div className="term-start" role="group" aria-label="Start in this folder">
      <p>No terminal in this space yet.</p>
      <div className="term-start-row">
        {agents
          .filter((a) => a.path)
          .map((a) => (
            <button key={a.name} type="button" className="primary" title={`Opens a shell in the project folder and types: ${a.command}`} onClick={() => onStart(a)}>
              Start {a.label} here
            </button>
          ))}
        <button type="button" title="A normal shell (Ctrl+Shift+T)" onClick={onShell}>
          Open a shell
        </button>
      </div>
      {agents
        .filter((a) => !a.path)
        .map((a) => (
          <InstallHint key={a.name} agent={a} onRecheck={onRecheck} />
        ))}
    </div>
  );
}
