// An external address (datasheet, library source, supplier sign-up) shown as plain, selectable
// text with a Copy button (finding S23). The app opens only the few sites it names itself
// (`WebPage`, src-tauri/src/signin.rs), so a
// `target="_blank"` link in the Tauri webview would do nothing; the address is never presented as
// a link that pretends to open.
import { useState } from "react";
import { api } from "./api";

export const NO_OPENER = "EAK opens only pages it knows: copy this address instead";

export function ExternalUrl({ url, label }: { url: string; label: string }) {
  const [note, setNote] = useState<string | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setNote("copied");
    } catch (e) {
      setNote(`copy failed: ${String(e).replace(/^Error: /, "")}; select the address instead`);
    }
  };
  return (
    <span className="external-url" title={NO_OPENER}>
      <span className="muted">{label}: </span>
      <code style={{ userSelect: "all", wordBreak: "break-all" }}>{url}</code>{" "}
      <button type="button" onClick={() => void copy()} aria-label={`Copy ${label} address`} title={NO_OPENER}>
        Copy
      </button>
      {note && <span role="status" className="muted"> {note}</span>}
    </span>
  );
}

/** A page EAK knows (src/links.ts, an agent's install page), opened in the system browser. When that fails, its address to copy. */
export function WebPage({ url, label, text }: { url: string; label: string; text?: string }) {
  const [failed, setFailed] = useState(false);
  if (failed) return <ExternalUrl url={url} label={label} />;
  return (
    <button type="button" className="web-page" aria-label={label} title={`Opens ${url} in your browser`} onClick={() => void api.openWebPage(url).catch(() => setFailed(true))}>
      {text ?? label}
    </button>
  );
}
