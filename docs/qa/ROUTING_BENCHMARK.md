# Routing and placement benchmark

`crates/eak-bench` holds twelve authored boards and a runner that places, routes and scores them.
Every change to the placer, the router or the checks they rely on is compared against the
committed baseline, `crates/eak-bench/baseline.json`.

The score comes from EAK's own DRC and copper connectivity, run on the committed board. The
router's report is recorded only to be compared with them. A good score is not a statement that a
board is correct or fit to make.

## Running it

CI runs it (`.github/workflows/benchmark.yml`) on pull requests that touch the router, placer,
copper, DRC or benchmark sources, and on demand from the Actions tab. Pull requests leave out
`dual_bga_16l`, which needs a quarter of an hour on its own; start the workflow by hand on the
branch (`gh workflow run benchmark --ref <branch>`) to include it. The table is in the job summary; `results.json`, `results.md` and per-case logs are in the `benchmark-results` artifact,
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
| Length ratio | Track length over reference length, for completely routed nets only |
| Worst detour | Highest ratio of a single completely routed net with a reference of 2 mm or more |
| Pairs coupled | Share of declared pairs' track length with the other member beside it, within 1.5 times the declared gap. The JSON also has the skew |
| Route s | Time inside `AutoRoute`. Runner speed varies, so read it as an order of magnitude |
| `groups` | Longest minus shortest net of a matched group |
| `layer_mm` | Track length per copper layer |
| `grid` | Search grid: columns x rows x layers at the default pitch |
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
job summary. It never fails the pull request, because `export_kicad_pcb` still loses data that
KiCad then reports as violations:

| KiCad reports | Cause in the export |
|---|---|
| `via_diameter`, `drill_out_of_range` | Board rules are not written, so KiCad applies its defaults (0.5 mm via, 0.3 mm drill) |
| `copper_edge_clearance` at 0.3 mm or more | The same (default 0.5 mm) |
| `clearance` at 0.15 mm or more on a 0.15 mm board | The default net class is not written (KiCad default 0.2 mm) |
| `clearance` or `shorting_items` at the corner of a round or oval pad | Every pad is written as an SMD rectangle, without its drill |
| More unconnected items than EAK counts | Zones are written unfilled and through-hole pads reach one layer only |

Blind and buried spans, cut-outs and keep-outs are not written either, so KiCad does not check
them. The exporter also writes part rotation with the opposite sense to KiCad's and does not
mirror bottom parts; the benchmark avoids that by exporting parts with their pads already in
place.

Each board in `benchmark-boards` also has Gerber, Excellon, IPC-D-356 and Specctra files. The
Gerber, drill and IPC-D-356 files describe the routed board in full; the Specctra file has the
placement and netlist only. `losses.txt` holds what the exporters themselves report.

## Updating the baseline

Change the baseline only in a pull request that changes scores on purpose, and only from a run
started by hand, which has every board:

```bash
gh workflow run benchmark --ref <branch>
gh run download <run-id> --name benchmark-results --dir bench-results
cp bench-results/results.json crates/eak-bench/baseline.json
```

Update the table below from `results.md` in the same commit.

## Baseline

Measured in CI on 25 December 2026, with the rule-based `AutoPlace` (ADR-0081). `dual_bga_16l`
has only its `given` case, from a run earlier that day: `autoplace` has not been measured with
this placer yet.

### Tuning boards

| Board | Level | Layers | Placement | Connections | Routed % | DRC errors | Vias | Length ratio | Worst detour | Pairs coupled | Route s | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `usbc_sensor_2l` | 2 | 2 | given | 92 | 50.0 | 0 | 22 | 1.35 | 1.3 LED_A | – | 1.2 | ok |
| `usbc_sensor_2l` | 2 | 2 | autoplace | 92 | 51.1 | 0 | 18 | 1.17 | – | – | 1.2 | ok |
| `mixed_tht_2l` | 1 | 2 | given | 79 | 97.5 | 0 | 55 | 1.28 | 3.8 SCL | – | 0.5 | ok |
| `mixed_tht_2l` | 1 | 2 | autoplace | 79 | 96.2 | 0 | 50 | 1.23 | 2.1 DRV3 | – | 0.7 | ok |
| `keepout_cutout_2l` | 2 | 2 | given | 67 | 61.2 | 0 | 20 | 1.11 | 1.3 LED_A | – | 1.6 | ok |
| `keepout_cutout_2l` | 2 | 2 | autoplace | 67 | 58.2 | 0 | 16 | 1.51 | 1.6 ANT | – | 1.7 | ok |
| `bus_2l` | 2 | 2 | given | 66 | 81.8 | 0 | 46 | 1.30 | 1.8 BUS12 | – | 1.0 | ok |
| `bus_2l` | 2 | 2 | autoplace | 66 | 60.6 | 0 | 24 | 1.90 | 16.6 BUS1 | – | 1.2 | ok |
| `qfp_planes_4l` | 3 | 4 | given | 88 | 35.2 | 0 | 15 | 1.09 | 1.3 LED_A | – | 2.8 | ok |
| `qfp_planes_4l` | 3 | 4 | autoplace | 88 | 38.6 | 0 | 14 | 1.29 | 1.3 +5V | – | 2.6 | ok |
| `usb_mem_pairs_4l` | 4 | 4 | given | 80 | 86.2 | 3 | 30 | 1.15 | 1.7 LV1_N | 0 % | 1.3 | ok |
| `usb_mem_pairs_4l` | 4 | 4 | autoplace | 80 | 77.5 | 0 | 33 | 1.89 | 4.1 D4 | 70 % | 1.3 | ok |
| `bga256_6l` | 4 | 6 | given | 196 | 51.5 | 0 | 63 | 1.09 | 1.4 M0 | – | 20.8 | ok |
| `bga256_6l` | 4 | 6 | autoplace | 196 | 39.3 | 0 | 47 | 1.43 | 4.7 W3 | – | 21.2 | INCONSISTENT |
| `dual_bga_16l` | 5 | 16 | given | 320 | 30.3 | 0 | 66 | 1.05 | 1.3 E28 | 0 % | 882.4 | ok |

### Held-out boards

| Board | Level | Layers | Placement | Connections | Routed % | DRC errors | Vias | Length ratio | Worst detour | Pairs coupled | Route s | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `usbc_charger_2l` | 2 | 2 | given | 62 | 45.2 | 0 | 6 | 1.04 | 1.0 withheld | – | 1.1 | ok |
| `usbc_charger_2l` | 2 | 2 | autoplace | 62 | 46.8 | 0 | 14 | 1.36 | 1.4 withheld | – | 1.0 | ok |
| `bus_slots_4l` | 3 | 4 | given | 80 | 75.0 | 0 | 74 | 1.17 | 1.7 withheld | – | 2.3 | ok |
| `bus_slots_4l` | 3 | 4 | autoplace | 80 | 55.0 | 0 | 32 | 1.31 | 2.5 withheld | – | 5.2 | ok |
| `qfn_pairs_4l` | 4 | 4 | given | 72 | 91.7 | 0 | 25 | 1.15 | 1.3 withheld | 99 % | 0.5 | ok |
| `qfn_pairs_4l` | 4 | 4 | autoplace | 72 | 80.6 | 0 | 25 | 1.54 | 2.2 withheld | 60 % | 1.0 | ok |
| `bga196_8l` | 5 | 8 | given | 168 | 41.1 | 0 | 32 | 1.07 | 1.2 withheld | – | 42.3 | INCONSISTENT |
| `bga196_8l` | 5 | 8 | autoplace | 168 | 33.3 | 0 | 32 | 1.25 | 3.8 withheld | – | 21.5 | ok |

Known problems recorded in this baseline:

- Missing via: where two SMD pads on opposite sides of the board overlap, the router can draw a
  track on each side, place no via between them and count the connection as routed. This is the
  `CLAIM` inconsistency of `bga196_8l` (given; 98 open reported, 99 in the copper) and at least
  part of that of `bga256_6l` (autoplace; 115 reported, 119 in the copper). In the second,
  `VCORE` at U5 pad 5 and `+3V3` at U4 pad 2 show it. The job accepts both cases until the
  baseline changes.
- `usb_mem_pairs_4l` (given): its three DRC errors are DRC-024. The router gave up on routing the
  pairs together and routed their members apart.
- The router made no rip-ups on any board.
