// The part of the Properties tab below the editable fields when something is picked in the
// schematic: a part's specifications and pin table, and the details of the highlighted net. Pins and
// nets are links: they go to that pin (on its sheet) or highlight that net.
import type { Airwires } from "../pcbNet";
import type { NetHighlight, NetRow } from "../tools/schematic/nets";
import type { Id, Snapshot } from "../types";
import type { PropField } from "./inspectorModel";
import { netDetails, pinRows, specFields } from "./schematicInspect";

/** Where a click in the details leads (the workspace opens sheets and moves the selection). */
export interface DetailLinks {
  onPin?: (symbolId: Id, pin: string) => void;
  onNet?: (name: string) => void;
}

function Rows({ fields }: { fields: PropField[] }) {
  return (
    <dl className="props inspector-fields">
      {fields.map((f) => (
        <div key={f.id} data-field={f.id}>
          <dt>{f.label}</dt>
          <dd>{f.value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** `rows` undefined = the engine netlist is still being read; null = it is not available. */
export function SymbolDetails({ snapshot, symbolId, rows, onPin, onNet }: { snapshot: Snapshot; symbolId: Id; rows: NetRow[] | null | undefined } & DetailLinks) {
  const specs = specFields(snapshot, symbolId);
  const pins = pinRows(snapshot, symbolId, rows);
  return (
    <>
      {specs.length > 0 && (
        <section aria-label="Specifications">
          <h3 className="side-h">Specifications</h3>
          <Rows fields={specs} />
        </section>
      )}
      <section aria-label="Pins">
        <h3 className="side-h">{`Pins (${pins.length})`}</h3>
        <table className="pin-table">
          <thead>
            <tr>
              <th scope="col">Pin</th>
              <th scope="col">Name</th>
              <th scope="col">Type</th>
              <th scope="col">Net</th>
            </tr>
          </thead>
          <tbody>
            {pins.map((p) => (
              <tr key={p.number} data-pin-row={p.number}>
                <td>
                  <button type="button" className="link" title="Select this pin" onClick={() => onPin?.(symbolId, p.number)}>
                    {p.number}
                  </button>
                </td>
                <td>{p.name}</td>
                <td>{p.type}</td>
                <td>
                  {p.net ? (
                    <button type="button" className="link" title="Highlight this net" onClick={() => onNet?.(p.net!)}>
                      {p.net}
                    </button>
                  ) : (
                    <span className="muted">{p.note}</span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
    </>
  );
}

export function NetPanel({ snapshot, net, airwires, onPin }: { snapshot: Snapshot; net: NetHighlight; airwires: Airwires | null } & DetailLinks) {
  const d = netDetails(snapshot, net, airwires);
  return (
    <section aria-label="Net">
      <h3 className="side-h">{`Net ${d.name}`}</h3>
      <Rows fields={d.fields} />
      <h3 className="side-h">{`Connected pins (${d.pins.length})`}</h3>
      <ul className="net-pins" aria-label="Connected pins">
        {d.pins.map((p) => (
          <li key={`${p.symbolId}/${p.pin}`}>
            <button type="button" className="link" title={`Go to pin ${p.pin} of ${p.refdes} on ${snapshot.project.schematic.sheets[p.sheetId]?.name ?? "its sheet"}`} onClick={() => onPin?.(p.symbolId, p.pin)}>
              {`${p.refdes}.${p.pin}`}
              {p.name && <span className="muted"> {p.name}</span>}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
