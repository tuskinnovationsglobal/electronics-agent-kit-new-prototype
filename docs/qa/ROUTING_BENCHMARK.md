# Routing and placement benchmark

`crates/eak-bench` holds twelve authored boards and a runner that places, routes and scores them.
Every change to the placer, the router or the checks they rely on is compared against the
committed baseline, `crates/eak-bench/baseline.json`.

The score comes from EAK's own DRC and copper connectivity, run on the committed board. The
router's report is recorded only to be compared with them. A good score is not a statement that a
board is correct or fit to make.

## Running it

CI runs it (`.github/workflows/benchmark.yml`) on pull requests that touch the router, placer,
copper, DRC or benchmark sources, and on demand from the Actions tab. The table is in the job
summary; `results.json`, `results.md` and per-case logs are in the `benchmark-results` artifact,
and the routed boards in `benchmark-boards`.

```bash
cargo run -p eak-bench --release -- list
cargo run -p eak-bench --release -- run --baseline crates/eak-bench/baseline.json
cargo run -p eak-bench --release -- run --board usbc_sensor_2l --mode given --export
```

`run` uses the tuning set unless `--set held-out` or `--set all` is given. Results go to
`target/eak-bench` (`--out` changes that).

Each board runs twice: with the placement in its script (`given`), and after `AutoPlace` from that
placement (`autoplace`). Each case is its own process with its own time budget, so a hang or a
panic costs one case. Object ids are fixed, so the same code gives the same copper on every run;
only the times vary.

## What fails the job

| Fails | Does not fail |
|---|---|
| A crash or panic | Low completion, long tracks, DRC errors the placement caused |
| A board script the engine refuses | `TIMEOUT` (the case used up its budget) |
| A new kind of inconsistency (below) | An inconsistency of a kind the baseline records for that case |

An inconsistency is a disagreement between parts of EAK that should agree:

- `CLAIM`: the router reports fewer open connections than the copper has.
- `DRC-002`, `-003`, `-005`, `-018`, `-019`, `-021`, `-022`, `-033`: routing added errors of a rule the
  router checks exactly before it accepts a segment.
- `DRC-004`: the DRC and the connectivity analysis count different open nets.
- `REPEAT`: the DRC gives other findings after the board is saved and reloaded.

## Metrics

| Column or field | Meaning |
|---|---|
| Connections | Pad-to-pad connections open before routing, after planes are filled |
| Routed % | Share of those the copper connects afterwards |
| DRC errors | Errors after routing without DRC-004 (open nets), which Routed % already shows. `drc_errors` in the JSON includes it, `drc_errors_before_routing` lists what the placed board already had |
| Vias | All vias; the JSON splits them into through, blind and buried |
| Length ratio | Track length over reference length, for completely routed nets without a pour (a pour joins pads without track) |
| Worst detour | Highest ratio among those nets, for references of 2 mm or more |
| Pairs coupled | Share of declared pairs' track length with the other member beside it, within 1.5 times the declared gap. The JSON also has the skew |
| Route s | Time inside `AutoRoute`. Runner speed varies, so read it as an order of magnitude |
| `groups` | Longest minus shortest net of a matched group |
| `layer_mm` | Track length per copper layer |
| `grid` | Search grid: columns x rows x routing layers at the pitch the router chose |
| `fingerprint` | Hash of the routed layout; equal means identical copper |

The reference length of a net is the straight-line spanning tree between its pads. No route of a
two-pad net can be shorter. A net with more pads can be up to 13 % shorter if it branches between
pads, so a ratio slightly below 1 is possible there. `half_perimeter_mm` is a second, common
estimate.

Compare length and vias only at similar completion: a router that gives up on the hard
connections looks shorter than one that finishes them.

## Boards

| Board | Set | Layers | What it tests |
|---|---|---|---|
| `mixed_tht_2l` | tuning | 2 | Through-hole and SMD together, 0.5 to 1 A nets |
| `usbc_sensor_2l` | tuning | 2 | Escape from 0.5 mm USB-C, QFN and LGA pads |
| `keepout_cutout_2l` | tuning | 2 | Antenna keep-out, milled slot, mounting holes, no-via area |
| `bus_2l` | tuning | 2 | 32 permuted signals between two headers |
| `qfp_planes_4l` | tuning | 4 | 0.5 mm LQFP-64 and QFN-32 over GND and 3V3 planes |
| `usb_mem_pairs_4l` | tuning | 4 | Four declared pairs and a nine-net matched group |
| `bga256_6l` | tuning | 6 | 0.8 mm BGA fan-out |
| `dual_bga_16l` | tuning | 16 | 1.0 mm and 0.8 mm BGAs, six planes, blind and buried spans, pairs |
| `usbc_charger_2l` | held-out | 2 | |
| `bus_slots_4l` | held-out | 4 | |
| `qfn_pairs_4l` | held-out | 4 | |
| `bga196_8l` | held-out | 8 | |

Small boards are command scripts in `crates/eak-bench/fixtures/<set>/*.json`, in the format of
`crates/eak-validation/tests/fixtures`. Large and regular boards are generated from fixed seeds in
`crates/eak-bench/src/boards/`. All land patterns, netlists and placements were written for this
benchmark; nothing is copied from a third-party design.

## Held-out policy

A third of the boards shows whether an improvement generalises, which works only while nobody
tunes against them.

- Develop against the tuning set. The runner uses it by default.
- For held-out boards, read the score table and nothing else. Do not open their fixtures, their
  generator (`held_out.rs`), their exported boards or their logs while changing the placer or
  router. The runner leaves the router's failure reasons and net names out of their results.
- A change that raises tuning scores and lowers held-out scores is overfitted. Say so in the pull
  request.
- If a held-out board had to be opened to fix a crash, move it to the tuning set and write a new
  held-out board in the same pull request.

## Independent referee

The `kicad-cross-check` job runs KiCad's own DRC on every exported board and adds a table to the
job summary. Violations never fail it, because KiCad checks more than EAK routes by.
Each board has its rules beside it: `board.kicad_pro` holds the board minimums and net classes,
`board.kicad_dru` the clearances those cannot say (differential pair gaps, net pairs, voltages, the
clearance matrix). Known differences:

| KiCad reports | Cause |
|---|---|
| `starved_thermal` | KiCad wants two spokes per pad; EAK does not set that number in the files |
| More unconnected items than EAK counts | Zones are written unfilled |
| `via_dangling` (a warning, not in the table) on vias to a plane | Zones are written unfilled |

KiCad ignores a `.kicad_dru` it cannot parse without saying so. A control in the same job therefore
runs `usb_mem_pairs_4l` once more with its pair gaps raised to 5 mm and **fails the job** unless every
pair is then reported under its own rule, and none on the board as exported.

Treat anything else, `shorting_items` first of all, as a lead: look at the measured distance in the
`benchmark-kicad-drc` artifact before blaming the router or the exporter.

Each board in `benchmark-boards` also has Gerber, Excellon, IPC-D-356 and Specctra files. The
Gerber, drill and IPC-D-356 files describe the routed board in full; the Specctra file has the
placement and netlist only. `losses.txt` holds what the exporters themselves report.

The `kicad-schematic` job does the same for schematics: `eak-bench schematics DIR` writes two
designs as `.kicad_sch` files with EAK's own netlist, and `scripts/kicad-netlist-check.mjs` compares
that with the netlist KiCad reads. Both must have the same nets with the same pins. It never fails
the pull request; the same comparison without KiCad is a test of `eak-bench` and does.

## Updating the baseline

Change the baseline only in a pull request that changes scores on purpose, and only from CI:

```bash
gh run download <run-id> --name benchmark-results --dir bench-results
cp bench-results/results.json crates/eak-bench/baseline.json
```

Update the table below from `results.md` in the same commit.

## Baseline

Measured in CI on 26 December 2026, with the rule-based `AutoPlace` (ADR-0081) and the negotiated
router (ADR-0080).

### Tuning boards

| Board | Level | Layers | Placement | Connections | Routed % | DRC errors | Vias | Length ratio | Worst detour | Pairs coupled | Route s | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `usbc_sensor_2l` | 2 | 2 | given | 92 | 100.0 | 0 | 46 | 1.07 | 1.2 SWDIO | – | 6.0 | ok |
| `usbc_sensor_2l` | 2 | 2 | autoplace | 92 | 98.9 | 0 | 38 | 1.12 | 1.4 LED | – | 8.9 | ok |
| `mixed_tht_2l` | 1 | 2 | given | 79 | 100.0 | 0 | 42 | 1.01 | 1.1 DRV4 | – | 2.4 | ok |
| `mixed_tht_2l` | 1 | 2 | autoplace | 79 | 100.0 | 0 | 27 | 1.01 | 1.2 MOSI | – | 1.1 | ok |
| `keepout_cutout_2l` | 2 | 2 | given | 67 | 97.0 | 0 | 39 | 1.13 | 1.4 IO3 | – | 8.6 | ok |
| `keepout_cutout_2l` | 2 | 2 | autoplace | 67 | 97.0 | 0 | 32 | 1.08 | 1.5 LED | – | 1.9 | ok |
| `bus_2l` | 2 | 2 | given | 66 | 100.0 | 0 | 44 | 1.02 | 1.1 BUS13 | – | 4.6 | ok |
| `bus_2l` | 2 | 2 | autoplace | 66 | 100.0 | 0 | 32 | 1.02 | 1.2 BUS0 | – | 2.1 | ok |
| `qfp_planes_4l` | 3 | 4 | given | 88 | 98.9 | 0 | 81 | 1.11 | 1.5 OSC_IN | – | 4.2 | ok |
| `qfp_planes_4l` | 3 | 4 | autoplace | 88 | 98.9 | 0 | 73 | 1.25 | 3.3 SDA | – | 3.6 | ok |
| `usb_mem_pairs_4l` | 4 | 4 | given | 80 | 100.0 | 0 | 48 | 1.06 | 1.2 USB_P | 95 % | 1.2 | ok |
| `usb_mem_pairs_4l` | 4 | 4 | autoplace | 80 | 100.0 | 0 | 43 | 1.08 | 1.2 USB_P | 95 % | 0.7 | ok |
| `bga256_6l` | 4 | 6 | given | 196 | 100.0 | 0 | 135 | 1.02 | 1.1 W10 | – | 3.6 | ok |
| `bga256_6l` | 4 | 6 | autoplace | 196 | 100.0 | 0 | 237 | 1.13 | 2.1 M7 | – | 8.1 | ok |
| `dual_bga_16l` | 5 | 16 | given | 320 | 100.0 | 1 | 327 | 1.01 | 1.3 SER3_P | 81 % | 50.8 | ok |
| `dual_bga_16l` | 5 | 16 | autoplace | 320 | 100.0 | 0 | 337 | 1.05 | 1.3 SER1_P | 83 % | 25.1 | ok |

### Held-out boards

| Board | Level | Layers | Placement | Connections | Routed % | DRC errors | Vias | Length ratio | Worst detour | Pairs coupled | Route s | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `usbc_charger_2l` | 2 | 2 | given | 62 | 100.0 | 0 | 34 | 1.06 | 1.4 withheld | – | 0.6 | ok |
| `usbc_charger_2l` | 2 | 2 | autoplace | 62 | 98.4 | 0 | 21 | 1.07 | 1.7 withheld | – | 6.0 | ok |
| `bus_slots_4l` | 3 | 4 | given | 80 | 100.0 | 0 | 182 | 1.07 | 1.7 withheld | – | 86.6 | ok |
| `bus_slots_4l` | 3 | 4 | autoplace | 80 | 100.0 | 0 | 126 | 1.28 | 6.3 withheld | – | 37.1 | ok |
| `qfn_pairs_4l` | 4 | 4 | given | 72 | 98.6 | 0 | 40 | 1.04 | 1.1 withheld | 93 % | 6.5 | ok |
| `qfn_pairs_4l` | 4 | 4 | autoplace | 72 | 98.6 | 0 | 43 | 1.22 | 1.7 withheld | 87 % | 5.2 | ok |
| `bga196_8l` | 5 | 8 | given | 168 | 100.0 | 0 | 131 | 1.04 | 1.2 withheld | – | 7.0 | ok |
| `bga196_8l` | 5 | 8 | autoplace | 168 | 99.4 | 0 | 169 | 1.08 | 1.5 withheld | – | 23.9 | ok |

The DRC error in the table is DRC-024: one declared pair whose members differ in length by more than
its limit.
