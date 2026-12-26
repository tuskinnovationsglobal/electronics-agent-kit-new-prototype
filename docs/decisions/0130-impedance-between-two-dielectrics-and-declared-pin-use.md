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
