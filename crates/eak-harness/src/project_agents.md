# This folder is an EAK electronics project

EAK (Electronics Agent Kit) keeps one schematic and PCB design in this folder. You work on it with
`eak`, a command line program. It is a normal shell command, already on the PATH of an EAK terminal.
Run it in the shell. It is not a file to read, and you do not need an MCP server for it. If this
session does have EAK's MCP tools, they are the same tools and you can use them instead.

## Run these first

1. `eak guide`: how to work on an EAK project, and the format of every call
2. `eak playbook`: how to engineer the design, and what to do about each kind of finding
3. `eak stage`: where this design stands, what holds each gate and what to do next
4. `eak tools`: every tool on one line; `eak tools <NAME>` gives the full schema of one

Several agents on one design: `eak agent launch` starts another in the app's terminal (the guide has a
section on it), and the `weft_*` tools carry messages. Wait with `eak agent wait`; do not poll files.

## Rules

- Change the design only with typed `eak` commands, such as `eak exec <REV> '<COMMAND_JSON>'` or
  `eak call <TOOL> '<ARGS_JSON>'`. Pass the revision you last read.
- Never edit `project.eak.json`, `journal.jsonl` or any other project file by hand.
- Run the checks (`eak check erc`, `eak check drc`, `eak readability`) and fix what they find. The PCB
  gate and the release gate stay closed until their checks are clear. Do not work around a gate. Only a
  person can waive one, or allow deleting what you did not draw.
- Do not certify your own work. Report what EAK's checks said, name every check that is UNKNOWN or was
  not run, and say which values you assumed. Never call a design ready for manufacturing.

## Session

An EAK terminal has already set the project, the session and the connection to the app
(`EAK_PROJECT_DIR`, `EAK_PROJECT_ID`, `EAK_SESSION_ID`), so `eak` needs no setup and your edits appear
in the open editor. In any other terminal, add `--project <this folder>`.
