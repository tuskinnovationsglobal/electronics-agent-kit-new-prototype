// The one way an export leaves the window (ADR-0120). The Rust command makes the files, checks the
// gates, opens the operating system's Save As dialog or folder picker and writes there; no path is
// ever sent from here. `api.ts` runs every export through `saveExport`, so each one has the same
// three outcomes: saved (confirmation with the path), cancelled (nothing at all), or an error.
import { useSyncExternalStore } from "react";

/** Mirrors `Saved<T>` in src-tauri/src/export_save.rs. */
export interface Saved<T> {
  /** Names this export for `export_open`. */
  id: number;
  /** The file written, or the new folder. */
  path: string;
  is_folder: boolean;
  /** A PDF, picture or table that the person's own program can show. */
  can_open: boolean;
  files: number;
  /** Folder of the copy kept with the project, when there is one. */
  record_dir: string | null;
  /** Why the project's own record of this export is incomplete; the export itself is saved. */
  note: string | null;
  result: T;
}

let last: Saved<unknown> | null = null;
const listeners = new Set<() => void>();
const publish = (next: Saved<unknown> | null) => {
  last = next;
  listeners.forEach((l) => l());
};

/** Run one export command. Null when the person closed the dialog: the caller does nothing. */
export async function saveExport<T>(run: () => Promise<Saved<T> | null>): Promise<Saved<T> | null> {
  let saved: Saved<T> | null;
  try {
    saved = await run();
  } catch (e) {
    // An older "saved" must not stand beside this failure.
    publish(null);
    throw e;
  }
  if (saved) publish(saved);
  return saved;
}

export const dismissSaved = () => publish(null);

/** The last saved export, until it is dismissed. */
export const useSaved = () =>
  useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => void listeners.delete(l);
    },
    () => last,
  );
