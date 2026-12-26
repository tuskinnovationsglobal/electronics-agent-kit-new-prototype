# ADR-0127: Copper is held to the current it carries, from supplies to sinks
- **Date:** 2026-12-27
- **Context:** `SetNetCurrent` gives a net one figure. ADR-0088 checked it as a flow between the recognised
  power parts of the net; where those were not recognised, every track and via had to carry the whole figure.
  A 1.0 V rail with many balls gave more than a hundred false errors, and so did relay branches and sense
  lines. In the other direction a declared current far too low cleared every check, and a net without one was
  judged by the output rating of any converter on it.
- **Options considered:**
  1. A list of net parts that are "only a branch". Rejected: a second description of the copper, soon wrong.
  2. A flow check with a demand for each sink. It says whether some division of the current fits, not which one
     the copper makes. It stays for nets whose current is not declared and for the necks of pours.
  3. **Chosen:** a current for each pin, and a resistor network of the copper that says what each piece carries.
- **Decision:**
  - `Constraints::pin_currents`: symbol id -> pin number -> `PinCurrent { amps, flow }`, `flow` = `sink` or
    `source`. Schema version 15; absent means not stated, so older files keep their meaning.
  - Command `SetPinCurrent { symbol_id, pins, amps, flow }`: each pin gets `amps`, 0 says it only senses, null
    clears. Several parts go in one `Batch`. Deleting the symbol removes its entries.
  - `eak_engineering::sinks` finds who feeds a net and who draws from it. Without a declaration the library
    decides: supply pins draw (at most `supply_current_max`, a new rating), supply outputs feed, a connector or
    a series part may do either. Capacitors, logic inputs, gates, clamps and pins named as sense, feedback, bias
    or enable carry nothing.
  - Tracks, vias and pours (as a mesh of at most 60 squares a side) become resistors. For each track and via the
    solver gives the least and the most it can carry over every split of the undeclared part of the current.
    Too small for the least: a finding for that piece. Large enough for the most: it passes. In between: one
    error for the net and the rule, with a count of trunk, branch and stub pieces and the pins to declare. Its
    id depends on the net only.
  - Pins of one part share an undeclared current evenly. This is an assumption and the report names it.
  - Copper that joins no supply to a load, and pads not joined yet, make DRC-008 and DRC-027 UNKNOWN.
  - ERC-036 compares a declared current with the design. Less than a requirement or than the sum of the declared
    loads is an error. Far below a rating (the thresholds are in the rule) is a warning and the rule is UNKNOWN,
    which holds the release until the figure is corrected or a person waives it.
  - ERC-033 no longer names a working value. The rating of a converter is used to lay out pours, never to judge.
  - No finding offers a higher temperature rise as a way out.
  - DRC-028 uses the same currents (added 2026-12-27). A net whose whole current to its farthest pad stays within
    the allowed drop passes as before. Otherwise the drop at each load follows from what the loads draw: too much
    in every split of the undeclared current is an error, in some split only the rule is UNKNOWN and names the
    loads to declare. A net that several parts may feed stays UNKNOWN, and so does one with a pour.
- **Consequences:**
  - A track beside a wider one may now be reported when the current that divides by resistance is too much for
    it, although both together have the section. It is a warning while the copper stays below 40 °C of rise.
  - A net with several undeclared loads on thin copper fails until they are declared.
  - Not covered: ripple current, heating of a mesh square of a pour (its necks are judged by the flow check),
    resistance of the parts themselves.
- **Source requirement:** product owner's feedback on DRC-008 and DRC-027, December 2026.
