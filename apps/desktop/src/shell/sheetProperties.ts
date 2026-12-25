// Sheet properties (ADR-0084): page size, orientation and title-block fields of one sheet, turned
// into SetSheetSize / SetSheetFormat commands. Pure; the dialog and its tests use it.
import type { Command, DrawingFormat, FieldSource, Sheet } from "../types";

const MM = 1_000_000;
/** Paper sizes in nm, landscape (width, height). */
export const PAPER: readonly { id: string; label: string; w: number; h: number }[] = [
  { id: "A4", label: "A4 (297 × 210 mm)", w: 297 * MM, h: 210 * MM },
  { id: "A3", label: "A3 (420 × 297 mm)", w: 420 * MM, h: 297 * MM },
  { id: "A2", label: "A2 (594 × 420 mm)", w: 594 * MM, h: 420 * MM },
  { id: "Letter", label: "Letter (11 × 8.5 in)", w: 279_400_000, h: 215_900_000 },
  { id: "Tabloid", label: "Tabloid (17 × 11 in)", w: 431_800_000, h: 279_400_000 },
];
export const CUSTOM = "custom";

/** The drawing format a new sheet gets (`DrawingFormat::standard` in eak-core). */
export const STANDARD_FORMAT: DrawingFormat = {
  border: true,
  zone_columns: 6,
  zone_rows: 4,
  title_block: [
    { label: "Title", value: { source: "project_name" } },
    { label: "Sheet", value: { source: "sheet_name" } },
    { label: "Sheet no.", value: { source: "sheet_number" } },
    { label: "Sheets", value: { source: "sheet_count" } },
    { label: "Revision", value: { source: "project_revision" } },
  ],
};

export type TitleKey = "title" | "number" | "revision" | "author" | "date";
/** The title-block fields the dialog edits; `auto` is what an empty one shows (none = left out). */
export const TITLE_FIELDS: readonly { key: TitleKey; label: string; name: string; auto?: FieldSource; hint: string }[] = [
  { key: "title", label: "Title", name: "Title", auto: { source: "project_name" }, hint: "Empty: the project name" },
  { key: "number", label: "Sheet no.", name: "Number", auto: { source: "sheet_number" }, hint: "Empty: the place in the sheet order" },
  { key: "revision", label: "Revision", name: "Revision", auto: { source: "project_revision" }, hint: "Empty: the project revision" },
  { key: "author", label: "Author", name: "Author", hint: "Empty: not shown" },
  { key: "date", label: "Date", name: "Date", hint: "Empty: the export date" },
];

export interface SheetForm extends Record<TitleKey, string> {
  /** A `PAPER` id, or `CUSTOM` for the sheet's present size. */
  paper: string;
  landscape: boolean;
}

/** The dialog's starting values for a sheet. */
export function sheetForm(sheet: Sheet): SheetForm {
  const [long, short] = [Math.max(sheet.width, sheet.height), Math.min(sheet.width, sheet.height)];
  const text = (label: string): string => {
    const v = sheet.format?.title_block.find((f) => f.label === label)?.value;
    return v?.source === "text" ? v.text : "";
  };
  return {
    paper: PAPER.find((p) => p.w === long && p.h === short)?.id ?? CUSTOM,
    landscape: sheet.width >= sheet.height,
    title: text("Title"),
    number: text("Sheet no."),
    revision: text("Revision"),
    author: text("Author"),
    date: text("Date"),
  };
}

function formatOf(sheet: Sheet, form: SheetForm): DrawingFormat {
  const base = sheet.format ?? STANDARD_FORMAT;
  let rows = base.title_block;
  for (const { key, label, auto } of TITLE_FIELDS) {
    const typed = form[key].trim();
    const old = rows.find((f) => f.label === label);
    // An empty field keeps a binding the project set itself (a property, for example).
    if (!typed && old && old.value.source !== "text") continue;
    const value: FieldSource | undefined = typed ? { source: "text", text: typed } : auto;
    if (!value) rows = rows.filter((f) => f !== old);
    else if (old) rows = rows.map((f) => (f === old ? { ...f, value } : f));
    else if (typed) rows = [...rows, { label, value }];
  }
  return { ...base, title_block: rows };
}

/** The commands that give the sheet the form's size and title block; none when nothing changes. */
export function sheetCommands(sheet: Sheet, form: SheetForm): Command[] {
  const out: Command[] = [];
  const paper = PAPER.find((p) => p.id === form.paper) ?? { w: Math.max(sheet.width, sheet.height), h: Math.min(sheet.width, sheet.height) };
  const [width, height] = form.landscape ? [paper.w, paper.h] : [paper.h, paper.w];
  if (width !== sheet.width || height !== sheet.height) out.push({ type: "SetSheetSize", sheet_id: sheet.id, width, height });
  const format = formatOf(sheet, form);
  if (JSON.stringify(format) !== JSON.stringify(sheet.format)) out.push({ type: "SetSheetFormat", sheet_id: sheet.id, format });
  return out;
}
