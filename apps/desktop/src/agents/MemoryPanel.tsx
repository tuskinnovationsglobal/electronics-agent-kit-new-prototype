// Project memory in the inspector: the objectives and notes every agent of this project is given.
import { useEffect, useState } from "react";
import { api } from "../api";
import type { ProjectMemory } from "./chatTypes";

const EMPTY = { objectives: "", requirements: [], decisions: [], progress: [], key_files: [], notes: "", updated_at_ms: 0 };

export function MemoryPanel({ active, projectId, onSaved, onError }: { active: boolean; projectId: string; onSaved: () => void; onError: (e: unknown) => void }) {
  const [memory, setMemory] = useState<ProjectMemory | null>(null);
  const [objectives, setObjectives] = useState("");
  const [notes, setNotes] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!active) return;
    api.projectMemoryGet(projectId).then(
      (m) => {
        setMemory(m);
        setObjectives(m.objectives ?? "");
        setNotes(m.notes ?? "");
      },
      () => setMemory(null),
    );
  }, [active, projectId]);

  const save = async () => {
    setSaving(true);
    try {
      setMemory(await api.projectMemorySave({ ...EMPTY, project_id: projectId, ...memory, objectives, notes }));
      onSaved();
    } catch (e) {
      onError(e);
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="ag-memory-panel" aria-label="Project memory">
      <h3>Project memory</h3>
      <label className="ag-mem-field">
        <span className="muted">Objectives</span>
        <textarea rows={2} value={objectives} placeholder="Board target, MCU, rails, form factor…" onChange={(e) => setObjectives(e.target.value)} />
      </label>
      <label className="ag-mem-field">
        <span className="muted">Decisions &amp; notes</span>
        <textarea rows={2} value={notes} placeholder="Key engineering decisions, stackup, constraints…" onChange={(e) => setNotes(e.target.value)} />
      </label>
      <div className="ag-actions">
        <button type="button" disabled={saving} onClick={() => void save()}>
          {saving ? "Saving…" : "Save memory"}
        </button>
      </div>
      {memory && memory.progress.length > 0 && (
        <ul className="ag-mem-progress">
          {memory.progress.slice(-4).map((item, i) => (
            <li key={i} className="muted">
              • {item}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
