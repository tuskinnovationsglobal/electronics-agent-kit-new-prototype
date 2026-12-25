// Project › Project status… (report §10 S2): the stages from requirements to release, each with its
// state and the fact it was read from for the revision on screen (journey.ts), and the first stage
// that is not done. A click on a stage closes the dialog and goes to the view that acts on it.
import { nextStage, STATE_TEXT, type Stage, type StageId } from "./journey";
import { useEscape } from "./useEscape";

interface Props {
  revision: number;
  stages: Stage[];
  onStage: (id: StageId) => void;
  /** Why a stage cannot be opened in this window (e.g. no 3D view registered); null when it can. */
  blocked?: (id: StageId) => string | null;
  onClose: () => void;
}

export function ProjectStatusDialog({ revision, stages, onStage, blocked, onClose }: Props) {
  useEscape(onClose);
  const next = nextStage(stages);
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal" role="dialog" aria-modal="true" aria-label="Project status" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>Project status · revision {revision}</h2>
          <button type="button" className="icon" aria-label="Close" onClick={onClose}>
            ×
          </button>
        </div>
        <p className="muted">{next ? `Next: ${next.label}. ${next.reason}` : "Every stage is done for this revision"}</p>
        <ol className="journey">
          {stages.map((s) => {
            const why = blocked?.(s.id) ?? null;
            return (
              <li key={s.id}>
                <button
                  type="button"
                  className="journey-stage"
                  data-stage={s.id}
                  data-state={s.state}
                  aria-label={`${s.label}: ${STATE_TEXT[s.state]}`}
                  aria-current={next?.id === s.id ? "step" : undefined}
                  disabled={why !== null}
                  title={why ?? s.reason}
                  onClick={() => {
                    onClose();
                    onStage(s.id);
                  }}
                >
                  <span className="journey-mark" aria-hidden="true" />
                  <strong>{s.label}</strong>
                  <span className="muted">{s.reason}</span>
                </button>
              </li>
            );
          })}
        </ol>
      </div>
    </div>
  );
}
