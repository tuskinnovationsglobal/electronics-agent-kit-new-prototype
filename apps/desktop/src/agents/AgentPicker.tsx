// The one agent chip of the composer: which agent answers, and with which model.
import { optionsOf, optionValue, parseOption, type Backend, type AgentPick, type Readiness } from "./readiness";

const GROUPS: { kind: Backend["kind"]; label: string }[] = [
  { kind: "cli", label: "Agents on this computer" },
  { kind: "api", label: "Model providers" },
  { kind: "local", label: "Local models" },
];

interface Props {
  readiness: Readiness | null;
  pick: AgentPick | null;
  /** The model that is sent ("" = the agent's default). */
  model: string;
  disabled: boolean;
  onPick: (pick: AgentPick) => void;
}

export function AgentPicker({ readiness, pick, model, disabled, onPick }: Props) {
  const backends = readiness?.backends ?? [];
  const none = !readiness ? "Checking your agents…" : backends.length === 0 ? "No agent connected" : "Choose an agent";
  return (
    <select
      className="ag-agent-chip"
      aria-label="Agent and model"
      title={disabled ? "The agent cannot be changed while it answers" : backends.length === 0 ? none : "Which agent answers, and with which model"}
      value={pick ? optionValue(pick.backend, model) : ""}
      disabled={disabled || backends.length === 0}
      onChange={(e) => {
        const next = parseOption(e.target.value);
        if (next) onPick(next);
      }}
    >
      {!pick && <option value="">{none}</option>}
      {GROUPS.map((g) => {
        const own = backends.filter((b) => b.kind === g.kind);
        if (own.length === 0) return null;
        return (
          <optgroup key={g.kind} label={g.label}>
            {own.flatMap((b) =>
              optionsOf(b, pick?.backend === b.id ? model : "").map((o) => (
                <option key={o.value} value={o.value}>
                  {o.text}
                </option>
              )),
            )}
          </optgroup>
        );
      })}
    </select>
  );
}
