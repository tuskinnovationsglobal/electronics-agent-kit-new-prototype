# ADR-0075: Hardware validation is recorded apart from software check status
- **Date:** 2026-11-28
- **Status:** Accepted (roadmap M9.9; task eak-eng-rules). Changes the manufacturing manifest
  (a report type), so it needs this ADR. No EAK-IR change.
- **Context:** A package's `status` says what EAK's software checks found on one revision
  (`DRAFT` or `INTERNALLY_VERIFIED_RELEASE_CANDIDATE`). Nothing kept that apart from whether a
  board made from the files was ever fabricated, inspected or measured. STATUS.md mixed CI
  evidence labels with no place to say what happened to a physical board. M9.6 and M9.7 are
  BLOCKED, so no board exists.

## Decision
- **Manifest:** `eak_manufacturing::Manifest` gains `hardware_validation: HardwareValidation`
  next to `status`.
  - The only state is `NOT_VALIDATED`: EAK records no fabrication or bench result.
  - A manifest written before this field reads as `NOT_VALIDATED` (`serde(default)`).
  - Any other value in `manifest.json` fails to parse, so `verify_package` refuses a package
    whose hardware claim was edited in by hand.
- **Status model:** STATUS.md has a `## Hardware and manufacturing validation` table, separate
  from `## Capability labels`. Its labels are:
  - *not fabricated*;
  - *fabricated, not tested*;
  - *bench-tested*: inspected and measured, results recorded.

  `scripts/check-status-evidence.sh` (run by CI) refuses:
  - a missing hardware table;
  - an unknown hardware label;
  - any hardware label but *not fabricated* that does not cite an existing
    `docs/hardware-evidence/` file;
  - a hardware label in the capability table.

## Consequences and limitations
- Recording real fabrication and bench results is M9.8. It needs:
  - the M9.6/M9.7 authorization;
  - an IR decision on where the measured values live.

  Only then does `HardwareValidation` gain states beyond `NOT_VALIDATED`.
- The desktop shows the manifest unchanged; the new field is in the JSON it already reads.
