# Simulation scope

EAK simulation is optional. EAK exports a SPICE netlist from the canonical schematic connectivity
and runs the user's own `ngspice` in batch mode with a timeout. EAK does not contain a circuit
solver. If ngspice is missing, every simulation entry point says so and offers an install hint.
Nothing else in EAK depends on simulation.

The same scope is available as data from `eak_simulation::scope()`, and the harness
`simulation_status` tool returns it as `scope`. A unit test checks that every element kind is
listed on this page.

## What results are

Results are an **engineering aid** computed by ngspice from generic models. They are:
- **never** verification evidence;
- **never** an input to a gate;
- **never** a certification of the design.

Each run is bound to the project revision and its input hash. It is stored as `SIMULATION`
evidence labelled `engineering_aid`. The project is not changed and no command runs.

## Supported elements

A part maps by its library `refdes_prefix`, or by its reference letter when the prefix is not set.

| Kind | Prefix | Model | Not modelled |
|---|---|---|---|
| `resistor` | R | ideal, instance value (`10k`) | tolerance, temperature coefficient, parasitics |
| `capacitor` | C | ideal, instance value (`100n`) | ESR, ESL, DC-bias derating, leakage |
| `inductor` | L | ideal, instance value | DCR, saturation, core loss |
| `diode` | D | generic `EAK_D` (IS = 1e-14, N = 1) | the manufacturer's model. Pins: A/K, else pin 1 = anode |
| `led` | D (LED category) | generic `EAK_LED` (IS = 1e-18, N = 2, RS = 5) | exact forward voltage, light output |
| `voltage_source` | V | independent source, instance value or a run stimulus | pin 1 is positive |
| `current_source` | I | independent source, instance value or a run stimulus | current enters pin 1 |

Nets named like ground (GND, AGND, DGND, PGND, SGND, VSS, 0V, GND_*) become SPICE node 0. A run
can add temporary stimulus sources (DC, PULSE, SIN, PWL) on existing nets. These are not stored
in the project.

## Analyses

- `op`: DC operating point, giving node voltages and source currents.
- `tran`: transient analysis with a stop time and a step, giving values at the last time point
  and the waveforms (decimated when long).

## Outside the scope

- Any part with another prefix: transistors, op-amps, regulators, ICs and so on. These are
  reported as skipped with the reason and are never silently dropped.
- Manufacturer SPICE or IBIS models.
- AC, noise, distortion, sensitivity and Monte Carlo analyses.
- PCB parasitics (trace resistance, inductance, coupling) and thermal effects.
- Mixed-signal and digital behaviour.
