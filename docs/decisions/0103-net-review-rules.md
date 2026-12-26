# ADR-0103: Supplies have a source, names reach two pins, microcontrollers can be programmed

Status: accepted (2026-12-26). Changes ERC-003, ERC-004 and ERC-014 (ADR-0046) and the power port of ADR-0030.

## Context

Boards drawn by agents passed ERC with a reset line that ended at one pin (`U7_RESET` here, `NRST` there),
a UART that reached nothing, and no way to load firmware. A power symbol silenced "nothing drives this
rail". In the other direction, two VDD1.8 pins of one PHY were "two driving outputs", and a strap pin on
3V3 gave one warning for each supply pin on the board.

## Decision

- **ERC-003:** a power port names a rail and draws it as a port; it is no source. A net with power input
  pins is fed by a power output, a connector, terminal, battery or test point, or through a diode,
  inductor, fuse, switch, transistor, shunt or a resistor of at most 10 ohm from a net that is fed. A
  passive pin of a `Power` part counts, because imported regulators often have untyped pins. Ground
  with a ground symbol needs no source.
- **ERC-004:** output pins of one part with the same name are one driver.
- **ERC-005:** two supplies, or a supply and ground, on one net are an error that names the wire or the
  pins that join them. Other double names stay a warning. The answer to the edit that joined two named
  nets says so at once, and `PlaceSymbol` says what the pins of the new part touch.
- **ERC-014:** a warning is given once per bidirectional pin, not once per pair.
- **ERC-034 (new):** a named net that reaches a single pin. A no-connect marker on the pin, a test point,
  a bus member or a ground net is not reported.
- **ERC-035 (new):** a microcontroller with debug, UART or USB pins of which none reaches a connector or a
  test point, directly or through one two-pin part or an interface or protection chip.
- ERC-034 and ERC-035 are warnings, so a half-drawn sheet is not full of errors, and hold the
  `pcb_sync` gate like errors.
- `parse_value` reads the number in `100k 1%`, `100nF/50V` and `0.5mR`. The rating behind a value is not
  used: ratings come from the part.

## Consequences

- A schematic whose supply enters only by a power symbol now fails ERC-003. Add the connector or test
  point that is on the real board.
- The rules go by library category, part name and pin name. A microcontroller whose pins are named only
  by port gets no ERC-035 finding.
