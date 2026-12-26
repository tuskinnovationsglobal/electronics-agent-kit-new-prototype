# ADR-0125: A plan is compared with the objects that changed, not with the revision number
- **Date:** 2026-12-27
- **Status:** Accepted. Extends ADR-0018 (harness) and ADR-0101 (refusals).
- **Context:** Every edit carried `expected_revision` and was refused when any other edit had come
  first. With several agents on one board that happened all the time, also for work in different
  corners. Agents learned to put the new revision into the refused call and send it again, which the
  old advice ("send the same call with expected_revision N") invited. The check then passed although
  the plan was older: tracks were laid over vias and parts that others had placed meanwhile, and a
  part was moved away from where its owner had just put it. `Undo` took back the latest change of
  anybody. Two imports of different library parts refused each other.

## Options
1. Strict revisions with better advice. It still asks for care from the caller that made the mistake.
2. Locks on areas or objects. They need cooperation, time limits and somebody to release them.
3. Compare the plan with what changed since it was made, object by object. Chosen.

## Decision
- **`planned_at_revision`.** Every design tool except `Undo` and `Redo` takes it: the revision whose
  board or sheet the call was planned on. `Engine::execute_planned` takes a `Plan`.
  `Engine::execute` and a call with `expected_revision` alone stay strict.
- **What is compared.** The net effect of all changes after that revision (a change that was undone
  is none) against what the call names, what it changes and what it draws:
  - *Collisions*, whoever made the other change: copper of different nets closer than the rule the
    DRC uses, drill holes, keep-out regions, cut-outs, the board edge.
  - *A state that others changed*: the same object; an object, sheet or part the call names; a net
    that is gone; copper or wires that the new copper was meant to join and that moved away;
    overlapping courtyards and pours; a rule of a net, or of all nets, that hand-drawn copper was
    planned to; wires, pins and labels that would be joined on the same sheet.
  - An identical object that was already added since, so that a call sent twice is not done twice.
- **The refusal** is `conflict` (CLI exit code 4). `details.conflicts` names each object with its kind,
  net, layer or sheet, position, the revision and actor that changed it, and the reason.
- **Invariant:** a plan is never accepted on a board where its copper collides with something that
  changed since. It does not depend on the caller: when the same call was refused before (the call log
  keeps a hash of the arguments), it is compared from the revision of its first refusal, whatever
  revisions it names now. After reading the board again, `planned_at_revision` with the current
  revision settles the second kind of conflict; a collision stays refused.
- **Undo and Redo** of an agent turn back its own latest change, also when others worked since. They
  are refused with `conflict` when a later change of somebody else rests on it. In a section stored
  as a whole, such as the constraints, only the caller's own entries go back. The editor's buttons
  still take the latest change of anybody (`Engine::undo`). The journal names the actor and the
  operation that was turned back. A check report never offers `Undo` as the call to run: it names the
  actor who can take the edit back.
- **Library parts** (`import_kicad_part`, `make_part`, `ImportLibraryComponent`,
  `UpsertComponentDefinition`, and a `Batch` of only those) merge at any older `expected_revision`. A
  part name that was taken since is a `conflict`.
- **`Batch` stays at 1000 steps.** The limit is now in the schema (`maxItems`) and the description. A
  longer plan goes as several batches with one `planned_at_revision`, which are compared like any
  other call. A larger batch would hold the single writer longer for the same result.

## Consequences
- No journal or IR schema change. An older EAK build reads the journal, but assumes that an undo
  always took the latest change; its undo list is then wrong for a project edited by several agents.
- The last 2000 changes are kept for the comparison. An older plan gets `stale_revision`.
- A proposal still has one base revision, and `design_apply` and `rework_apply` stay strict.

## Limitations
- A call that was changed a little and is sent with a new `expected_revision` and no
  `planned_at_revision` cannot be recognised as an old plan.
- The same global net name added on two sheets by two agents joins those nets and is not a conflict.
- Pours are compared by their outlines, not by their fill.
- Conflicts are not a design check. `run_check` is still needed after an accepted call.
- Areas claimed in advance (`ClaimScope`) are not part of this decision.
