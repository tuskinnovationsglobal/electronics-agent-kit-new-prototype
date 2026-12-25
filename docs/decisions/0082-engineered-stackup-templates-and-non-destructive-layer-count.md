# ADR-0082: Engineered stackup templates, non-destructive layer count, offset stripline impedance
- **Date:** 2026-12-25
- **Status:** Accepted
- **Context:**
  1. `SetLayerCount` built evenly spaced layers with two planes whatever the count. On 8 layers and
     up most signal layers had no adjacent reference plane, and nobody orders such a board.
  2. It replaced the whole stackup, so every copper weight, gap and permittivity edit was lost.
  3. Saving a net class from the desktop dropped `target_z0_ohm`, which the form did not know.
  4. Impedance was modelled only for surface microstrip and centred stripline. Real inner layers
     sit off centre between their planes.
- **Options considered (layer arrangement):**
  1. A plane between every two signal layers. Rejected as the default: half the layers or more are
     planes, so a 16-layer board routes on fewer layers than it pays for.
  2. Signal layers in pairs between planes everywhere, outside included. Rejected: an outer layer
     whose neighbour is a signal layer has a distant reference.
  3. **Chosen:** outer signal over a plane, then single or paired signal layers between planes.
- **Decision (templates, `Stackup::template`):** S = signal, P = plane, top to bottom.

  | Layers | Arrangement |
  |---|---|
  | 2 | S S (one core, no plane layer) |
  | 4 | S P P S |
  | 6 | S P S S P S |
  | 8 | S P S P P S P S |
  | 10 | S P S S P P S S P S |
  | 12 | S P S S P S S P S S P S |
  | 14 | S P S S P S P P S P S S P S |
  | 16 | S P S S P S P S S P S P S S P S |

  - Each is symmetric about the centre in kind, copper, thickness and dielectric type, against warp.
  - From 4 layers up every signal layer has an adjacent plane, and every inner signal layer lies
    between two planes. In a pair, the gap between the two signal layers is the larger one; route
    them at right angles.
  - Foil build: prepreg under the outer copper, then core and prepreg alternating. Outer copper is
    1 oz finished, inner 0.5 oz. The default thickness is 1.6 mm, and the desktop offers 2.0 and
    2.4 mm from 12 layers. Prefer those on 14 and 16 layers: at 1.6 mm the gaps are about 75 µm, so
    50 Ω needs tracks narrower than 0.1 mm.
  - On 8 layers the inner signal layers sit off centre (150 µm core, 200 µm prepreg). Centred, 50 Ω
    would need a track wider than the centred-stripline formula covers.
  - Thicknesses and εr (FR-4, 4.5) are **nominal**. They are not a fabricator's verified stack, and
    the dialog and `stackup.json` say so.
- **Decision (layer count):**
  - Layers are added and removed just above the bottom layer. Outer layers stay outer, and In1 stays
    In1, so no copper moves to another layer.
  - A layer that stays keeps its copper weight and εr, its kind if edited or if it carries copper,
    and its dielectric thickness if edited. Edited thicknesses that cannot fit give a warning.
  - Because a used layer keeps its kind, a grown board can differ from the template. `reset: true`
    drops the edits and takes the template.
  - Copper on a removed layer refuses the command with a precondition error naming the objects.
    `force: true` deletes them, and the command is then classed Destructive.
  - Via spans and region layer lists that name a removed layer are trimmed, with a warning.
- **Decision (net class):** `UpsertNetClass` without `target_z0_ohm` keeps the stored target, and
  `clear_target_z0: true` removes it. The dialog also sends the complete stored class.
- **Decision (impedance, `eak-engineering::impedance`):**

  | Geometry | Source | Range |
  |---|---|---|
  | Surface microstrip, centred stripline, edge-coupled pairs | IPC-2141A eq. 4-1, 4-5, 4-9, 4-10 | as documented in code |
  | Offset stripline | IPC-D-317A eq. 5.38a | 0.1 < w/h1 < 2, t/h1 < 0.25, 1 < εr < 15 |
  | Embedded microstrip | IPC-D-317A, εr' = εr(1 − e^(−1.55 H/h)) | H > 1.2 h |

  - The two IPC-D-317A formulas were read from a published calculator page (daycounter.com), not
    from the standard itself.
  - The pair impedance in an offset stripline combines eq. 4-10 for the two half spaces. That is an
    EAK approximation, not a published formula, and its result text says so.
  - Outside a formula's range the result is unknown and names the reason; no number is given.
  - Width and gap for a target are solved from the same formulas, and only inside their range.
- **Consequences:**
  - `StackupLayer.dielectric_type` (`core` / `prepreg`) is a new optional field. It is descriptive,
    no check reads it, and older files load unchanged, so this decision needs no schema bump. (`main` is
    at schema v12 because of ADR-0079, not because of this field.)
  - `SetLayerCount` gains `force` and `reset`, `UpsertNetClass` gains `clear_target_z0`, and the
    desktop gains the read-only `stackup_impedance` IPC command.
  - `Stackup::multilayer` stays as a plain evenly spaced builder.
  - Not covered: solder-mask coating (its thickness is below the embedded model's range), embedded
    pair impedance, broadside coupling between paired signal layers, loss, and roughness. Accuracy
    is that of closed forms, so confirm with the fabricator's field solver.
- **Source requirement:** PCB-05 (multilayer boards); product-owner instruction of 2026-12-25.
