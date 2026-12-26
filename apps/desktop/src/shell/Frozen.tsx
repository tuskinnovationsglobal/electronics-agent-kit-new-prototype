import { useRef, type ReactElement } from "react";

/**
 * Keeps a hidden editor mounted without redrawing it: while not `live` it returns the element of the
 * last live render, so React skips the whole subtree. A project with five sheets and a board
 * otherwise redraws all six for every selection.
 */
export function Frozen({ live, children }: { live: boolean; children: ReactElement }) {
  const last = useRef(children);
  if (live) last.current = children;
  return last.current;
}
