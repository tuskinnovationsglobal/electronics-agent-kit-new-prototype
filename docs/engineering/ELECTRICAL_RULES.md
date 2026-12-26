# Electrical rule provenance

| Rule | Implementation | Source | Verification status |
|---|---|---|---|
| Trace ampacity I = k·ΔT^0.44·A^0.725 (k = 0.048 ext / 0.024 int, A in mil²) | `eak-engineering/src/ipc.rs` | IPC-2221 via DESK `desk/ipc.py` @5ad8492 | Reference vectors pass; **not checked against standard text**. IPC-2152 not implemented. |
| Conductor clearance by voltage, B1–B4, A5–A7 | `ipc.rs::clearance_mm` | IPC-2221B Table 6-1 via DESK | **Unverified transcription** |
| Creepage, PD1 / PD2 (I, II, III) | `ipc.rs::creepage_mm` | IEC 60664-1 Table F.4 via DESK | **Flagged:** discontinuity at 50 V suggests mixed table columns; review required. Basic and reinforced creepage of DRC-002 and DRC-029; below 50 V they read the 50 V row |
| Printed-wiring creepage, PD2 | `ipc.rs::printed_wiring_creepage_mm` | IEC 60664-1 Table F.4 | From general knowledge; **not checked against the standard text** |
| Clearance for basic and reinforced insulation | `ipc.rs::iec_clearance_mm` | IEC 60664-1 Tables F.1, F.2, A.2 | From general knowledge; **not checked against the standard text** |
| Which of these two nets need | `insulation.rs::spacing` | ADR-0106 | 120 V for mains class and 60 V for DRC-029 are EAK's limits, after the extra-low-voltage limits of IEC 61140 |
| Via current (barrel π(d+t)t, internal k) | `ipc.rs::via_current_a` | IPC-2221 via DESK | 12 mil / 1 mil ≈ 1.0 A at 10 °C; DESK header/code inconsistency noted |
| Capacitor voltage margin (< rail error, < 1.5× warning) | ERC-011 | DESK `erc.py` | Heuristic; ratings in the built-in library are unverified |
| Decoupling per IC, floating control pins, regulator capacitors, LED series resistance | ERC-026, 028, 031, 032 (`design_review.rs`) | Schematic review practice | Heuristic: names, pin types, counts and general limits (4.7 µF at most per supply pin, 1 µF at least per regulator output), not the part's datasheet |
| I2C pull-up minimum (V - 0.4 V) / 3 mA | ERC-027 | I2C-bus specification (standard/fast mode sink current) | From general knowledge; **not checked against the specification text** |
| USB-C sink Rd 5.1 kΩ ±10 % per CC pin | ERC-029 | USB Type-C specification | From general knowledge; **not checked against the specification text** |
| Crystal load C = 2 (CL - Cstray), Cstray 2 to 7 pF | ERC-030 | Common oscillator design formula | Heuristic; the stray range is an assumption |

`VERIFIED_AGAINST_STANDARD = false` is exported by `ipc.rs`, and DRC messages state it. Promotion to
verified requires a named engineer to check the tables against the purchased standards.

See `IPC_RULE_VALUES.md` for every IPC/IEC table value and EAK default, each with its verification status.
