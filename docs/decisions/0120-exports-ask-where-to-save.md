# ADR-0120: Exports ask where to save
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** The product owner reported that Export never asks where to save. Every export of the
  desktop app went to a fixed folder of the project (`output/rev-N`, `evidence/`, `renders/`), except
  the Fabricator bundle, which took a typed path, and a user library, whose folder the webview picked
  and then sent to Rust.
- **Decision:**
  - **The operating system's dialog, every time.** One file opens Save As with a suggested name and a
    file-type filter. Several files open a folder picker and go into a new folder inside the chosen one
    (`<project>-gerbers-rev<N>`, then `-2`, `-3`), so nothing already there is changed.
  - **Rust opens the dialog, inside the export command.** No command takes a destination from the webview.
    There is no command that writes given bytes to a given path. The one export whose bytes come from the
    webview, the 3D view, must be a PNG and still goes where the person says.
  - **Gates first.** `exports.rs` runs the checks and makes and validates every byte in memory;
    `export_save.rs` can only open a dialog for a finished package. A refused export never shows one.
  - **A failing board gets no fabrication files from the desktop either.** Until now the desktop wrote a
    DRAFT package for a board with errors, while the agent harness refused. Now that the files leave the
    project, the desktop follows the harness, for the manufacturing files and the Fabricator bundle. The
    check reports of a refused export are saved, so the person can read them. A draft folder is named
    `-DRAFT-not-for-fabrication`. The BOM, schematic and netlist are still written as DRAFT.
  - **The project keeps its record.** After the person's file is written, the same files with their
    manifest go to `output/rev-N`, and the reports to `evidence/`, as before. If that fails, or the
    project moved on while the dialog was open, the export stands and the confirmation says so.
  - **Never over the engine's files.** Save As can point anywhere, so a destination that the engine owns in
    any project folder (the project file, journal, lock, checkpoints, evidence, sourcing) is refused.
    `scripts/check-engine-boundary.sh` lists `export_save.rs`, the only module that writes exports.
  - **Cancel does nothing:** no file, no evidence, no message.
  - **Whole files.** A file is written beside its destination and renamed. Errors name the path.
  - **The last folder** is kept per kind of export in `export-folders.json` in the app's config folder,
    then the last of any kind, then Documents. A folder that is gone is passed over.
  - **Confirmation** with the full path, *Open folder*, and *Open file* for PDF, PNG, SVG, CSV and XLSX.
    `export_open` takes the number of an export of this session, never a path, and uses no shell.
  - **Schematic PNG** is a new output (one per sheet).
- **Contract:** `export_manufacturing`, `export_bom`, `export_documents`, `export_findings`,
  `fabricator_prepare`, `sync_preview_export`, `proposal_export` and `user_library_export` return
  `Saved<T>` or null (cancelled); `fabricator_prepare` and `user_library_export` lose their path argument.
  New: `export_view_image`, `export_open`. The `eak` CLI and `eak-mcp` are unchanged.
- **Options considered:**
  1. The webview opens the dialog and sends the path. Rejected: any script in the webview could then
     write to any path.
  2. A one-time token for a chosen path. Rejected: two commands and a token store for what one command does.
  3. Overwrite files of the same name in the chosen folder. Rejected: the folder picker does not ask.
- **Consequences:** A debug build takes the dialog's answer from the file named by
  `EAK_TEST_EXPORT_DIALOG`, because the native dialog cannot be answered reliably under Xvfb. The code is
  compiled out of release builds. Showing a file in its folder on Linux opens the folder without selecting it.
- **Source requirement:** product owner, 2026-12-26: choose the folder and file name for every export,
  remember the last folder, confirm with an option to open it, and accept cancel silently.
