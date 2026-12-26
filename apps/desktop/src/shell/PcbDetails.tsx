// The inspector's PCB lists: the ratings and pads of a selected footprint, and the details of the net
// of a selected track, via or pad. Pads and nets are links: they select and zoom on the PCB canvas
// through the cross-probe request (`pcbProbe.ts`); nothing here edits the design.
import { lengthText, routedText, type NetInfo } from "../pcbNet";
import { requestPcbReveal } from "../pcbProbe";
import type { PadRow, PropField } from "./inspectorModel";

function Rows({ rows, label }: { rows: [id: string, label: string, value: string][]; label: string }) {
  return (
    <dl className="props inspector-fields" aria-label={label}>
      {rows.map(([id, name, value]) => (
        <div key={id} data-field={id}>
          <dt>{name}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

const NetLink = ({ name }: { name: string }) => (
  <button type="button" className="link" title={`Highlight net ${name} and zoom to it`} onClick={() => requestPcbReveal({ kind: "net", name })}>
    {name}
  </button>
);

export function PartDetails({ pads, specs }: { pads: PadRow[]; specs: PropField[] }) {
  return (
    <>
      <h3 className="side-h">Specifications</h3>
      {specs.length ? <Rows label="Specifications" rows={specs.map((f) => [f.id, f.label, f.value])} /> : <p className="muted hint">The part's library definition holds no ratings.</p>}
      <h3 className="side-h">{`Pads (${pads.length})`}</h3>
      <table className="pad-table" aria-label="Pads">
        <thead>
          <tr>
            <th scope="col">Pad</th>
            <th scope="col">Name</th>
            <th scope="col">Net</th>
          </tr>
        </thead>
        <tbody>
          {pads.map((p) => (
            <tr key={p.number} data-pad-row={p.number}>
              <td>
                <button type="button" className="link" title={`Select pad ${p.number} and zoom to it`} onClick={() => requestPcbReveal({ kind: "pad", footprintId: p.footprintId, pad: p.number })}>
                  {p.number}
                </button>
              </td>
              <td>{p.name}</td>
              <td>{p.net ? <NetLink name={p.net} /> : <span className="muted">not connected</span>}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

export function NetDetails({ net }: { net: NetInfo }) {
  const rows: [string, string, string][] = [
    ["net-name", "Net", net.name],
    ["net-length", "Routed length", `${lengthText(net.lengthNm)} (tracks only, via height not counted)`],
    ["net-copper", "Copper", `${net.tracks} track segment(s) · ${net.vias} via(s) · ${net.zones} zone(s)`],
    ["net-layers", "Layers", net.layers.join(" · ") || "no track or zone"],
    ["net-status", "Status", routedText(net)],
    ["net-class", "Net class", net.netClass ?? "none declared"],
    ["net-current", "Current", net.currentA === null ? "not declared" : `${net.currentA} A`],
    ["net-voltage", "Voltage", net.voltageV === null ? "not declared" : `${net.voltageV} V`],
  ];
  return (
    <section aria-label="Net details" data-net={net.name}>
      <h3 className="side-h">Net details</h3>
      <Rows label="Net" rows={rows} />
      <h3 className="side-h">{`Connected pads (${net.pads.length})`}</h3>
      <ul className="pad-links" aria-label="Connected pads">
        {net.pads.map((p) => (
          <li key={`${p.footprintId}:${p.pad}`}>
            <button type="button" className="link" title={`Select pad ${p.refdes}.${p.pad} and zoom to it`} onClick={() => requestPcbReveal({ kind: "pad", footprintId: p.footprintId, pad: p.pad })}>
              {`${p.refdes}.${p.pad}`}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
