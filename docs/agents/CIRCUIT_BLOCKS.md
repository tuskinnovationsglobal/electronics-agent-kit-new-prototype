# Circuit blocks

A circuit block is a common application circuit that EAK computes, places and connects from typed
parameters in one step (ADR-0077). Use one instead of drawing these circuits by hand.

| Tool | Effect |
|---|---|
| `list_circuit_blocks` | kinds, required parameters, ports, library parts needed |
| `describe_circuit_block {"kind": ...}` | every parameter (type, unit, default), ports and default nets, an example and what it computes in this project |
| `add_circuit_block` (the `AddCircuitBlock` command) | draws the block: one revision, one undo step, one named group |

| Kind | Circuit | Required parameters |
|---|---|---|
| `usb_c_sink` | receptacle, 5.1 kΩ Rd on CC1 and on CC2 (none with `pd_controller: true`, up to 5 A), VBUS capacitor, shield tie, D+/D- with ESD array | none |
| `ldo_regulator` | fixed regulator, input and output capacitors, optional output ESR, enable pull-up | `regulator`, `vin_v`, `vout_v`, `iout_a` |
| `mcu_minimum` | MCU, 100 nF per supply pin, bulk capacitor, reset RC, straps, header | `mcu`, `supply_v` |
| `i2c_pullups` | one pull-up pair for a bus | `supply_v`, `speed`, `bus_capacitance_f` |
| `indicator_led` | LED and series resistor | `supply_v`, `forward_v`, `current_a` |
| `crystal` | crystal and two load capacitors | `frequency_hz` |
| `reset_button` | button, pull-up, debounce capacitor | `supply_v` |
| `resistor_divider` | two resistors, optional filter capacitor | `vin_v`, `vout_v` |
| `buck_converter` | synchronous buck with inductor, capacitors, feedback divider, enable pull-up, loss estimate | `converter`, `vin_v`, `vout_v`, `iout_a` |
| `input_protection` | fuse, TVS, reverse-polarity P-channel MOSFET with gate clamp | `vin_v`, `current_a` |
| `half_bridge` | gate driver with bootstrap, two N-channel MOSFETs, gate network, bus capacitors | `bus_v`, `current_a` |
| `current_sense` | four-terminal shunt and current-sense amplifier | `current_a`, `supply_v` |
| `low_side_switch` | N-channel MOSFET for a relay, solenoid, fan or LED strip, gate network, flyback diode | `load_v`, `current_a`, `drive_v` |
| `opto_input` | optocoupler, series resistor, reverse diode, pull-up | `input_v`, `supply_v` |
| `rs485_port` | half-duplex transceiver, termination, idle state, optional bias | `supply_v` |

An MCP client sees `list_circuit_blocks` and `add_circuit_block` in its tool list. The parameters
of a kind come from `describe_circuit_block`, run through `call_tool` when it is not listed.

## Call

```sh
eak call add_circuit_block '{
  "expected_revision": 12,
  "block": {"kind": "ldo_regulator", "regulator": "LDO_SOT-23-5",
            "vin_v": 5, "vout_v": 3.3, "iout_a": 0.15},
  "net_bindings": {"vin": "VBUS"}
}'
```

* Values are SI base units: `0.005` A, `100e-12` F.
* `net_bindings` maps a port to a net. Without it a supply is named from its voltage (`5V`, `3V3`),
  ground is `GND`, and a signal is `<main part>_<PORT>`. Bind to the net name another block or
  part already uses to connect them. A bound net must carry a global label or power port.
* The reset of `mcu_minimum` is `NRST`. When the design already has a net of that name the new
  reset is `<MCU>_NRST` and is not joined to it, so two MCUs never share a reset by accident; a
  warning names the other net. Bind it to join them: `"net_bindings": {"reset": "NRST"}`. The
  same goes for the `out` port of `reset_button`, which is `<button>_OUT` until you bind it.
* `position` (top-left corner) and `sheet_id` are optional: EAK takes the first free area of the
  first sheet. When there is none the sheet grows (A4, A3, A2, A1) and a warning says so. Without a
  `position`, on a sheet where nobody placed parts by hand, the whole sheet is laid out again
  (ADR-0112), so the block comes out as a finished drawing.
* `passive_size` (default 0603) is a minimum: a part grows where its power or voltage rating
  needs it.
* After placing other parts yourself run `LayoutSchematic` (ADR-0076) once at the end. It re-places
  every part on the sheet.

The response has `circuit_block`: `parts` (refdes, symbol id, value), `ports` (each port with its net
name and the pins on it; label a pin elsewhere with exactly that name to join it), `nets` (name, port, pins),
`values` (each with formula and inputs), `assumptions`, `notes`, `warnings` and `basis`. In
propose mode it comes with the proposal step.

## Rules

* Read `assumptions` and `warnings` and pass them on. An unstated library rating is reported as
  not checked, never as passed. Ratings and thermal data come from the library, which marks most
  of them unverified.
* `part X not in library`: add the part or name another. `usb_c_sink` takes the library's USB-C
  receptacle and two-line ESD array unless you name others.
* A warning that a footprint is incomplete means the board cannot be ordered with it as drawn;
  `describe_part` says why.
* `mcu_minimum` leaves unused pins open, and ERC-001 reports them, unless `unused_pins` is
  `no_connect`. Boot straps are not guessed: take them from the MCU's documentation.
* A block's power port names its rail but does not feed it (ADR-0105). The block warns when nothing in
  the design feeds the rail yet, and ERC-003 reports it until a connector or regulator does.
* The power blocks declare the current of the nets they make (`SetNetCurrent`), so that ERC-033 and the
  copper checks have a figure. On a net the design already had they warn instead: declare its total.
* A block is not a verified design. Run ERC, and check the values against the datasheets.
