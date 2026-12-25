// The roster's conversations: open, start, search, rename and delete.
import { useState } from "react";
import type { ConversationSummary } from "./chatTypes";

interface Props {
  conversations: ConversationSummary[];
  selectedId: string | null;
  /** Why a new conversation cannot start now, or null. */
  newBlocker: string | null;
  search: string;
  projectOnly: boolean;
  onSearch: (text: string) => void;
  onProjectOnly: (on: boolean) => void;
  onNew: () => void;
  onOpen: (id: string) => void;
  onRename: (id: string, title: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}

export function ConversationList({ conversations, selectedId, newBlocker, search, projectOnly, onSearch, onProjectOnly, onNew, onOpen, onRename, onDelete }: Props) {
  const [renaming, setRenaming] = useState<{ id: string; title: string } | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);

  const item = (c: ConversationSummary) => {
    if (renaming?.id === c.id) {
      return (
        <form
          className="ag-conv-rename"
          onSubmit={(e) => {
            e.preventDefault();
            const title = renaming.title.trim();
            if (title) void onRename(c.id, title).then(() => setRenaming(null));
          }}
        >
          <input type="text" aria-label="Rename conversation" value={renaming.title} onChange={(e) => setRenaming({ id: c.id, title: e.target.value })} autoFocus />
          <button type="submit">Save</button>
          <button type="button" onClick={() => setRenaming(null)}>
            Cancel
          </button>
        </form>
      );
    }
    if (deleting === c.id) {
      return (
        <div className="ag-conv-confirm">
          <span>Delete?</span>
          <button type="button" className="danger" onClick={() => void onDelete(c.id).then(() => setDeleting(null))}>
            Confirm
          </button>
          <button type="button" onClick={() => setDeleting(null)}>
            Cancel
          </button>
        </div>
      );
    }
    const on = c.id === selectedId;
    return (
      <div className="ag-conv-row">
        <button type="button" className={on ? "ag-row on" : "ag-row"} aria-current={on ? "true" : undefined} onClick={() => onOpen(c.id)}>
          <span>{c.title}</span>
          <span className="count">{c.message_count}</span>
        </button>
        <button type="button" className="ag-icon-btn" title="Rename conversation" aria-label={`Rename ${c.title}`} onClick={() => setRenaming({ id: c.id, title: c.title })}>
          ✎
        </button>
        <button type="button" className="ag-icon-btn" title="Delete conversation" aria-label={`Delete ${c.title}`} onClick={() => setDeleting(c.id)}>
          ×
        </button>
      </div>
    );
  };

  return (
    <section aria-label="Conversations">
      <div className="ag-conv-head">
        <h3>
          Conversations <span className="count">{conversations.length}</span>
        </h3>
        <button type="button" onClick={onNew} disabled={newBlocker !== null} title={newBlocker ?? "Start a new conversation"}>
          + New
        </button>
      </div>
      <input type="search" className="ag-filter" aria-label="Search conversations" placeholder="Search conversations…" value={search} onChange={(e) => onSearch(e.target.value)} />
      <label className="inline ag-toggle">
        <input type="checkbox" checked={projectOnly} onChange={(e) => onProjectOnly(e.target.checked)} /> This project only
      </label>
      {conversations.length === 0 ? (
        <p className="muted">No saved conversations yet.</p>
      ) : (
        <ul className="ag-list ag-conv-list">
          {conversations.map((c) => (
            <li key={c.id} className="ag-conv-item">
              {item(c)}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
