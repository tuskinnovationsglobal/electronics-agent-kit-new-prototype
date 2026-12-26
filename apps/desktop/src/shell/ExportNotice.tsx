// Confirmation of a saved export: the full path, and buttons to show it in the file manager or open
// it. The buttons send the export's number; Rust knows the path.
import { useEffect, useState } from "react";
import { api } from "../api";
import { dismissSaved, useSaved } from "./exportSave";

const SHOWN_MS = 20_000;

export function ExportNotice() {
  const saved = useSaved();
  const [error, setError] = useState<string | null>(null);
  const [held, setHeld] = useState(false);
  useEffect(() => setError(null), [saved]);
  // Stays while the pointer or the keyboard focus is on it.
  useEffect(() => {
    if (!saved || held) return;
    const t = setTimeout(dismissSaved, SHOWN_MS);
    return () => clearTimeout(t);
  }, [saved, held]);
  if (!saved) return null;
  const open = (what: "folder" | "file") => {
    setError(null);
    api.exportOpen(saved.id, what).catch((e) => setError(String(e).replace(/^Error: /, "")));
  };
  return (
    <section className="export-notice" aria-label="Export saved" onMouseEnter={() => setHeld(true)} onMouseLeave={() => setHeld(false)} onFocus={() => setHeld(true)} onBlur={() => setHeld(false)}>
      <div role="status">
        <strong>{saved.is_folder ? `Saved ${saved.files} files` : "File saved"}</strong>
        <p className="export-notice-path">{saved.path}</p>
        {saved.note && <p className="muted">{saved.note}</p>}
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div className="row">
        <button type="button" onClick={() => open("folder")}>
          Open folder
        </button>
        {saved.can_open && (
          <button type="button" onClick={() => open("file")}>
            Open file
          </button>
        )}
        <button type="button" onClick={dismissSaved}>
          Dismiss
        </button>
      </div>
    </section>
  );
}
