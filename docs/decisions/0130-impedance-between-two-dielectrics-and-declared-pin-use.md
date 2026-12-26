# ADR-0130: Impedance between two dielectrics, and electrical facts the designer declares
- **Date:** 2026-12-27
- **Status:** Accepted
- **Source requirement:** product specification, verification: an ordinary board must be checkable, and
  an unknown is never a pass.

## 1. Impedance of a layer between a core and a prepreg
- **Context:** An inner layer nearly always has a core on one side and a prepreg on the other, with
  permittivities such as 4.5 and 4.3. EAK had no model for that, so DRC-026 and DRC-031 were UNKNOWN on
  ordinary boards, and said so only once tracks existed.
- **Decision:**
  - The closed-form equations stay. Their permittivity becomes an effective one: the permittivities
    towards the two planes, weighted with the capacitance to each plane. For a thin centred strip this
    is exact, `(er1 + er2) / 2`, because the boundary is a line of symmetry of the field. Dielectrics one
    behind the other count as capacitors in series.
  - The result states a range. Capacitance never falls when a permittivity rises, so the impedance
    lies between those of the cross-section filled with the lowest and with the highest permittivity.
    For 4.3 and 4.5 that is about ±1.2 %. The tolerance of the equation itself (typically within
    10 % of a field solver) comes on top.
  - With one plane only, how much field the cover takes is not known: the middle of that range is used.
  - Above a ratio of 1.44 between the permittivities the answer stays `Unknown`: the range would be
    wider than the tolerance of the equations.
  - `calc_impedance` answers for the layers of the project's stack-up. `design_stage` lists in
    `controlled_impedance` the layers without a model as soon as an impedance is declared, and DRC-026
    and DRC-031 name them before a track is laid.
- **Options considered:** (a) a permittivity weighted with thickness alone: wrong direction for an offset
  line, where the nearer plane counts more; (b) a built-in field solver: exact, but a second source of
  truth to validate, and the fabricator's stack-up is authoritative anyway; (c) the worst case only:
  sizes a pair for a value no board will have.
- **Consequences:** Solder mask, plating and etch taper are still not modelled, and an edge-coupled pair
  over one plane on an inner layer stays UNKNOWN. The tests compare with Cohn's exact solution (IRE
  Trans. MTT-2, 1954) and with a finite-difference field solution written for the test.

## 2. How a circuit uses a pin
- **Context:** A library calls an MCU pin bidirectional, because it can be. In one circuit it only reads
  a signal, and ERC-014 warned about every output that drives such a pin.
- **Decision:**
  - `SymbolInstance.pin_uses` (schema v17) holds, per pin number, `input`, `output`, `bidirectional` or
    `open_drain`. `SetPinUse {symbol_id, pin, use}` sets it, null removes it.
  - The library stays the limit: only a bidirectional pin has a choice. An input declared an output is
    refused; a wrong library type is corrected in the library part.
  - `SymbolInstance::pin_type` is the one place that applies a use. The netlist carries its result, so
    ERC-004, ERC-014, ERC-015 and the review rules follow it. An agent may declare a use: it moves the
    checks to that use and switches none off (an output against an output is ERC-004, an error).
  - Without a declaration, the output of a part in the category Amplifier into a bidirectional pin is
    not reported: it is an analogue signal, and the pin can only be measuring it. The report says so.
- **Consequences:** The firmware is not checked against the declaration.

## 3. Outputs of converters, and what feeds a rail
- **Context:** ERC-031 followed the switch pin through one inductor or diode, so a SEPIC, Ćuk or Zeta
  converter had no recognised output. ERC-003 called a rail behind a filter resistor, or behind the
  inductor of a converter whose switch pin is typed as an output, "fed by nothing".
- **Decision:**
  - When nothing is found directly, the search crosses a capacitor from the switch node. Behind it, an
    inductor to ground with a diode is a SEPIC; a diode to ground with an inductor is a Ćuk or Zeta. The
    bootstrap capacitor is never taken for one. A coupled inductor counts when one net is left for the
    output.
  - A person can declare the output net: `eak converter-output <REF> <NET>` in an interactive terminal
    (`SetConverterOutput`, stored as `converter_output`). It is refused for agents. The net must exist, not
    be ground, input or switch node, and be reachable from the converter through power parts. The
    declaration waives nothing: ERC-031 checks the capacitors of that net.
  - ERC-003 passes resistors up to 100 Ω (10 Ω before), takes the switch node or output of a converter as
    a source, except for that converter's own input, and names the resistor when a source reaches the
    rail only through a larger one. That stays an error.

## 4. Tolerance of a value
- **Decision:** `SymbolInstance.tolerance_pct` (schema v17). `49.9 1%`, `10k ±0.1%` or `100n +/-10%` typed
  as a value is split into value and tolerance; `SetSymbolValue` also takes `tolerance_pct`. Drawings, the
  KiCad export and the parts lists show both together, and parts of different tolerance are different lines.
  The parts list names a library part whose `tolerance` rating is worse than asked for.
- **Migration:** only the version number changes. A tolerance inside an older value text stays there and
  is read from it.

## 5. Axes, lookups and inferred voltages
- **Axes:** y points up on sheets, symbols, footprints and the board. Every position argument, `get_board`,
  the guide and the playbook say so. Gerber, drill, placement, DSN and STEP files keep it. Pictures and KiCad
  files count y downwards, and so does the `offset_mm` of a 3D model.
- **Lookups:** a part or net id nobody has is refused with up to five of the most alike (`details.nearest`),
  measured by shared letter pairs. Nothing is chosen for the caller.
- **Inferred voltages:** DRC-002 already bounds the voltage of an undeclared net from the supplies of the
  parts on it. `get_netlist` now shows that bound as `inferred_voltage` with the net it comes from, next to
  the declared `voltage_v`. It is not stored as a voltage and no rule reads it as declared: a shortfall that
  rests on it stays UNKNOWN. Writing the bound into the project would turn a guess into a declaration and
  could pass a creepage check nobody answered for.
