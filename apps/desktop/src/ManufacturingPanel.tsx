// Fabricator manufacturing preparation: BOM view, DFM rule check against Fabricator's published
// 2-layer limits, and a bundle saved in a folder the user picks. Everything shown is
// "prepared for review"; nothing is uploaded or ordered, and rules this software cannot
// evaluate are listed as not checked, never as passing.
import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import type { AssemblyClass, DfmStatus, ManufacturingPreview, PrepareResult } from "./types";

const LABEL: Record<DfmStatus, string> = {
  pass: "pass",
  warn: "warning",
  fail: "FAIL",
  not_checked: "not checked",
};

export function ManufacturingPanel({ revision, onPrepared }: { revision: number; onPrepared: (m: string) => void }) {
  const [preview, setPreview] = useState<ManufacturingPreview | null>(null);
  const [result, setResult] = useState<PrepareResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [partsFile, setPartsFile] = useState("");
  const [asmNote, setAsmNote] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setError(null);
      setPreview(await api.manufacturingPreview());
    } catch (e) {
      setError(String(e));
    }
  }, []);

  // The BOM and the checks are views of the current revision: refresh when it moves.
  useEffect(() => {
    void load();
  }, [load, revision]);

  const prepare = async () => {
    setBusy(true);
    try {
      setError(null);
      const r = await api.fabricatorPrepare();
      if (!r) return;
      setResult(r.result);
      onPrepared(`Fabricator bundle prepared for review in ${r.path}`);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="mfg" aria-label="Manufacturing prep">
      <h2>Manufacturing prep · Fabricator</h2>
      <p className="muted">
        Prepared for review only. Not manufacturing-ready, nothing is uploaded, quoted or ordered.
      </p>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {preview && (
        <>
          <h3>BOM · revision {preview.revision}</h3>
          <table aria-label="Bill of materials">
            <thead>
              <tr>
                <th>Qty</th>
                <th>Designators</th>
                <th>Value</th>
                <th>Footprint</th>
                <th>Distributor #</th>
                <th>Stock</th>
                <th>Unit $</th>
              </tr>
            </thead>
            <tbody>
              {preview.bom.map((l) => (
                <tr key={`${l.component_id}|${l.value}`} className={l.issues.length ? "has-issues" : undefined}>
                  <td>{l.quantity}</td>
                  <td>{l.designators.join(", ")}</td>
                  <td>{l.value}</td>
                  <td>{l.footprint}</td>
                  <td>{l.distributor ?? <span className="error">missing</span>}</td>
                  <td>{l.stock === null ? "—" : l.stock.toLocaleString("en-US")}</td>
                  <td>{l.unit_price_usd ?? "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <h3>Fabricator assembly classification and BOM warnings</h3>
          <p className="muted">
            A part listed at Distributor is not thereby assemblable by Fabricator. Basic/extended class is never inferred; it comes only from
            your attestation or a Fabricator parts file you provide, and stays unknown otherwise.
          </p>
          {preview.assembly.warnings.length === 0 ? (
            <p role="status">No BOM/assembly warnings.</p>
          ) : (
            <ul aria-label="BOM warnings">
              {preview.assembly.warnings.map((w, i) => (
                <li key={i}>
                  <strong>{w.kind.replace(/_/g, " ")}</strong> {w.designators.join(", ")}: {w.message}
                </li>
              ))}
            </ul>
          )}
          {preview.assembly.rows.length > 0 && (
            <table aria-label="Assembly classes">
              <tbody>
                {preview.assembly.rows.map((r) => (
                  <tr key={r.distributor}>
                    <td>{r.distributor}</td>
                    <td>{r.class ?? "unknown (no record)"}</td>
                    <td>{r.source ?? "—"}</td>
                    <td>
                      <select
                        aria-label={`Attest assembly class of ${r.distributor}`}
                        value=""
                        onChange={(e) => {
                          const v = e.target.value as AssemblyClass;
                          if (v) void api.assemblyAttest(r.distributor, v).then(load).catch((x) => setError(String(x)));
                        }}
                      >
                        <option value="">attest…</option>
                        <option value="basic">basic</option>
                        <option value="extended">extended</option>
                        <option value="preferred_extended">preferred extended</option>
                        <option value="not_assemblable">not assemblable</option>
                      </select>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          <label>
            Fabricator parts file (CSV, absolute path)
            <input value={partsFile} onChange={(e) => setPartsFile(e.target.value)} />
          </label>
          <button
            type="button"
            disabled={partsFile.trim() === ""}
            onClick={() =>
              void api
                .assemblyImportPartsFile(partsFile)
                .then((r) => {
                  setAsmNote(`Recorded ${r.recorded} part(s) from ${r.file}; ${r.unknown_class} with unrecognised class.`);
                  return load();
                })
                .catch((x) => setError(String(x)))
            }
          >
            Import assembly classes
          </button>
          {asmNote && <p role="status">{asmNote}</p>}
          <h3>
            Fabricator capability check{" "}
            <span className="muted">
              {preview.dfm.profile.id} · limits read {preview.dfm.profile.verified_on}
            </span>
          </h3>
          <p role="status">{preview.dfm.statement}</p>
          <table aria-label="DFM checks">
            <tbody>
              {preview.dfm.checks.map((c) => (
                <tr key={c.id} className={`dfm-${c.status}`}>
                  <td>{c.id}</td>
                  <td>{c.title}</td>
                  <td>{LABEL[c.status]}</td>
                  <td className="muted">
                    {c.measured}
                    {c.detail.length > 0 && ` — ${c.detail[0]}`}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      <p className="muted">
        Asks for a folder and saves the bundle in a new folder inside it. A board with ERC, DRC or MECH errors gets no bundle.
      </p>
      <button type="button" onClick={prepare} disabled={busy || !preview}>
        Generate Fabricator bundle
      </button>
      {result && (
        <div aria-label="Prepared bundle">
          <p role="status">{result.prep.manifest.statement}</p>
          <p className="muted">Project copy: {result.prep.out_dir}</p>
          <ul className="files">
            {result.prep.manifest.files.map((f) => (
              <li key={f.name}>
                {f.name}{" "}
                <span className="muted">
                  ({f.kind}, {f.bytes} B)
                </span>
              </li>
            ))}
          </ul>
          <p className="muted">Not verified: {result.prep.manifest.not_verified.join("; ")}.</p>
        </div>
      )}
    </section>
  );
}
