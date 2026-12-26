# ADR-0131: Ownership follows the author, and an approval request reaches the person

Status: accepted (2026-12-27). Changes ADR-0104 (who may delete).

## Context

Agents that had drawn four parts were refused when they deleted the footprints, because another agent
had run `SyncSchematicToPcb` and the journal names it as the creator. The person agreed in a chat, which
EAK cannot see, and nothing in the app showed that anybody was waiting. Two sessions sent the same call
every three minutes until the change was given up. In the other direction, `DeleteTrack`, `DeleteVia`,
`DeleteWire` and `DeleteNetLabel` are not destructive commands, so any agent could delete any number of
another agent's tracks and nobody was told.

## Decision

**Whose an object is** (`eak-harness/src/ownership.rs`, read from the journal):

1. An object belongs to the actor that created it. Undo, redo and a restored checkpoint give an object
   back to the owner it had.
2. What is derived from a symbol belongs to the symbol's author, whoever ran the command that made it:
   its footprint, its no-connect marks, the pin a capacitor serves.
3. When another agent changes its substance, the object is shared and no agent deletes it alone. An edit
   never transfers ownership, or a trivial edit would be a way to delete anything. Substance is every
   field except: for a symbol its position, rotation, mirroring, designator and field placement; for a
   footprint its position, rotation, side, and the designator, part and pad nets that a synchronisation
   copies. Locking a footprint is substance. Tracks, vias, wires and labels keep their author whoever
   bends them.
4. What a person created or changed by hand is the person's, and so is a footprint whose symbol a person
   drew. Copies made by a synchronisation the person ran do not count as a change by hand.
5. What the journal does not explain has no known owner and needs a person.

**Another agent's tracks, vias, wires and labels.** Routing is shared work, so a refusal every time would
stop a team. A deletion that names them runs without a person when:

- the same command replaces them: it adds copper on that net and the net has no more separate groups of
  pads than before (pours are not counted, which errs towards asking); or it adds a wire or label on that
  sheet and every pin of the net stays on one net with the names it had;
- or they are few: at most 5 without a replacement, per owner and hour, however the calls are split.

The owner is told each time: the answer to its next call has `notices`, and the activity view shows the
deletion. Anything more needs a person, and so does every object of a person. Being inside a declared
scope or claim was considered and rejected: an agent declares its own scope, so it would give itself the
permission. `ClearRouting`, `DeleteZone` and the other destructive commands stay as strict as they were.

**Approval requests** (`approval_request.rs`, `design-flow/approval-requests.jsonl`, append only). A refused
deletion records a request: the objects with their owners, who asks, the revision, and the reason the agent
gives. The refusal carries its id. The same command by the same agent joins the open request. A denied one
stays denied while the objects are unchanged.

- `approval_status {id, wait_s, reason}` reads or waits. The wait is in the caller's process and holds
  neither the project lock nor the app's engine. A decision also comes with the agent's next call.
- An approval covers the same command, word for word, by the same agent, while every object concerned is as
  it was. The project may move on otherwise. It is taken before the command runs and used once; if the
  command does not run it is free again. A request ends after 24 hours, an unused approval after 2.
- **Only the EAK app approves** (IPC `approval_requests`, `approval_decide`). `eak approvals list` shows
  requests and `eak approvals deny` needs an interactive terminal. `eak approvals approve` is refused: the
  guard of `eak allow-destructive` is an interactive terminal with a typed phrase, and EAK's own terminal
  API lets an agent type into another terminal (`session.send_input`).
- No tool, argument or message records consent. What an agent says a person said is not an approval.

## Consequences

- `eak allow-destructive` is unchanged, with the weakness named above.
- An agent with the rights of the user can still write the file itself. This is a policy with a record, not
  a sandbox (`docs/SECURITY.md`).
- "No more separate groups" counts groups. A command that joins two pads of a net and parts two others
  counts as a replacement; the owner is told.
- In propose mode a deletion of another's symbol or pour is still refused, without a request. A person
  applies the proposal as a whole.
- Destructive steps of a rework plan keep their own approval (ADR-0022).
- The caller is identified by agent name and session. One identity per agent is the agent registry's work.
