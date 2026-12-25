// Which parametric package model a footprint gets (ADR-0086). Pure text and pad-geometry rules, no
// three.js: the footprint name decides first, then the part's name and category, then the pads
// themselves. Anything unrecognised is "generic" (a dark body with leads at the pads), never a label.

/** One pad in the footprint's own frame (unrotated, seen from its own side), mm, y up. */
export interface LocalPad {
  number: string;
  x: number;
  y: number;
  sx: number;
  sy: number;
  round: boolean;
  /** Drill diameter for a through-hole pad, else null. */
  drill: number | null;
}

/** What the package generator knows about a part. Everything comes from the project. */
export interface PackageInput {
  footprint: string;
  /** Library id and name of the part. */
  component: string;
  category: string;
  refdes: string;
  value: string;
  mpn: string | null;
  /** Library body height in mm, or null when the library does not state one. */
  height: number | null;
  /** Courtyard half sizes in the footprint's own frame, mm. */
  halfW: number;
  halfH: number;
  pads: LocalPad[];
}

export type PackageKind =
  | "resistor" | "capacitor" | "inductor" | "led" | "led-tht" | "tantalum" | "electrolytic" | "electrolytic-tht"
  | "power-inductor" | "diode" | "axial" | "disc" | "gullwing" | "quad-gullwing" | "no-lead" | "bga" | "module"
  | "usb-c" | "header" | "socket" | "jst" | "terminal" | "crystal" | "crystal-can" | "switch" | "none" | "generic";

const CHIP = /\b(01005|0201|0402|0603|0805|1206|1210|1812|2010|2512)\b/;
/** Upper case with every separator as one space, so `\b` works on KiCad-style names. */
const words = (s: string) => s.toUpperCase().replace(/[^A-Z0-9]+/g, " ").trim();

/** Imperial chip size code in the name ("R_0603_1608Metric" -> "0603"), or null. */
export const chipSize = (p: PackageInput): string | null => CHIP.exec(words(p.footprint))?.[1] ?? CHIP.exec(words(p.component))?.[1] ?? null;

/** Body size stated in a footprint name ("SOIC-8_3.9x4.9mm_P1.27mm" -> [3.9, 4.9]), or null. */
export function namedBody(name: string): [number, number] | null {
  const m = /(\d+(?:\.\d+)?)x(\d+(?:\.\d+)?)(?:x\d+(?:\.\d+)?)?mm/i.exec(name);
  if (!m) return null;
  const [a, b] = [Number(m[1]), Number(m[2])];
  return a >= 0.4 && b >= 0.4 && a <= 80 && b <= 80 ? [a, b] : null;
}

export type LeadDir = 0 | 1 | 2 | 3;
export interface Lead {
  pad: LocalPad;
  /** Outward direction: 0 +x, 1 +y, 2 -x, 3 -y. */
  dir: LeadDir;
}
export interface LeadLayout {
  leads: Lead[];
  /** Exposed (thermal) pads under the body. */
  thermal: LocalPad[];
  axis: "x" | "y" | "quad";
}

/** Which side of the body every pad belongs to. */
export function leadLayout(pads: LocalPad[]): LeadLayout {
  const maxX = Math.max(0.01, ...pads.map((p) => Math.abs(p.x)));
  const maxY = Math.max(0.01, ...pads.map((p) => Math.abs(p.y)));
  const areas = pads.map((p) => p.sx * p.sy).sort((a, b) => a - b);
  const median = areas[Math.floor(areas.length / 2)] ?? 0;
  const central = (p: LocalPad) => pads.length >= 4 && Math.abs(p.x) < 0.3 * maxX && Math.abs(p.y) < 0.3 * maxY && p.sx * p.sy > 1.5 * median;
  const thermal = pads.filter(central);
  const outer = pads.filter((p) => !central(p));
  const onX = outer.every((p) => Math.abs(p.x) >= 0.55 * maxX);
  const onY = outer.every((p) => Math.abs(p.y) >= 0.55 * maxY);
  const wide = outer.filter((p) => p.sx >= p.sy).length * 2 >= outer.length;
  const axis = onX && (!onY || wide) ? "x" : onY ? "y" : "quad";
  const dirOf = (p: LocalPad): LeadDir => {
    const alongX = axis === "x" || (axis === "quad" && (p.sx === p.sy ? Math.abs(p.x) / maxX >= Math.abs(p.y) / maxY : p.sx > p.sy));
    return alongX ? (p.x >= 0 ? 0 : 2) : p.y >= 0 ? 1 : 3;
  };
  return { leads: outer.map((pad) => ({ pad, dir: dirOf(pad) })), thermal, axis };
}

/** Distinct pad columns or rows (0.2 mm bins). */
const lines = (v: number[]) => new Set(v.map((x) => Math.round(x * 5))).size;

export function classify(p: PackageInput): PackageKind {
  const f = words(p.footprint);
  const t = `${f} ${words(p.component)}`;
  const cat = words(p.category);
  const prefix = /^[A-Z]+/.exec(p.refdes.toUpperCase())?.[0] ?? "";
  const tht = p.pads.length > 0 && p.pads.every((x) => x.drill !== null);
  const two = p.pads.length === 2;
  const has = (re: RegExp) => re.test(t);

  if (p.pads.length === 0 || has(/\b(MOUNTING ?HOLE|FIDUCIAL|TEST ?POINT|NET ?TIE|SOLDER ?JUMPER|LOGO)/)) return "none";
  if (has(/\bUSB ?(TYPE ?)?C(?![A-Z])/)) return "usb-c";
  if (has(/PIN ?SOCKET|FEMALE HEADER/)) return "socket";
  if (tht && has(/PIN ?HEADER|\bCONN \d+X\d+/)) return "header";
  if (has(/TERMINAL ?BLOCK|SCREW TERMINAL|\bMKDS|\bTERM \d/)) return "terminal";
  if (has(/\bJST|\bMOLEX|PICOBLADE|\bGROVE/)) return "jst";
  if (has(/TACTILE|\bTACT\b|PUSH ?BUTTON|\bSW (SPST|PUSH)/)) return "switch";
  if (has(/CRYSTAL|\bXTAL|\bHC ?49|RESONATOR|OSCILLATOR/)) return tht ? "crystal-can" : "crystal";

  // Named IC packages, before the function words ("LED driver SOIC-8" is a SOIC).
  if (/BGA|\bW?L?CSP/.test(f)) return "bga";
  if (/QFP/.test(f)) return "quad-gullwing";
  if (/QFN|DFN|\b[VWUX]*SON\b|\bLGA|\bMLF|\bLCC/.test(f)) return "no-lead";
  if (/SOIC|SOP\b|\bH?SOP|\bSO \d|\bSOJ|\bT?SOT|\bSC ?70|DPAK|\bTO ?(252|263)/.test(f)) return "gullwing";
  if (!tht && p.pads.length >= 8 && has(/ESP32|ESP8266|\bESP ?\d|WROOM|WROVER|\bRF ?M|MODULE/)) return "module";

  if (has(/\bLED/) || cat.includes("LED")) return tht ? "led-tht" : "led";
  if (two && has(/TANTAL|\bCP EIA/)) return "tantalum";
  if (two && has(/\bCP (ELEC|RADIAL)|ELECTROLYTIC|\bE ?CAP|ALUMINI?UM|POLYMER/)) return tht ? "electrolytic-tht" : "electrolytic";

  if (two) {
    const resistor = prefix === "R" || cat.includes("RESIST");
    const capacitor = prefix === "C" || cat.includes("CAPACIT");
    const inductor = prefix === "L" || prefix === "FB" || cat.includes("INDUCT");
    const diode = prefix === "D" || cat.includes("DIODE") || has(/\bSOD|\bSM[ABC]\b|\bDO ?\d|DIODE|SCHOTTKY|ZENER|\bTVS/);
    if (tht) return resistor || diode ? "axial" : capacitor ? "disc" : prefix === "J" || prefix === "P" ? "header" : "generic";
    if (resistor) return "resistor";
    if (capacitor) return "capacitor";
    if (inductor) return chipSize(p) ? "inductor" : "power-inductor";
    if (diode) return "diode";
  }
  if (tht) return (prefix === "J" || prefix === "P") && (lines(p.pads.map((x) => x.x)) <= 2 || lines(p.pads.map((x) => x.y)) <= 2) ? "header" : "generic";

  // No name to go by: read the pads.
  if (p.pads.length >= 9 && p.pads.every((x) => x.round) && lines(p.pads.map((x) => x.x)) >= 3 && lines(p.pads.map((x) => x.y)) >= 3) return "bga";
  if (p.pads.length >= 3 && p.pads.every((x) => x.drill === null) && (prefix === "U" || prefix === "Q" || prefix === "IC")) {
    const { leads, axis } = leadLayout(p.pads);
    const reach = leads.map((l) => (l.dir % 2 === 0 ? l.pad.sx : l.pad.sy));
    const long = reach.reduce((a, b) => a + b, 0) / Math.max(reach.length, 1) >= 1.1;
    if (axis === "quad") return long ? "quad-gullwing" : "no-lead";
    return long ? "gullwing" : "no-lead";
  }
  return "generic";
}

/** Nominal body heights (mm) used for drawing only when the library states none. */
const NOMINAL: Record<PackageKind, number> = {
  resistor: 0.5, capacitor: 0.8, inductor: 0.9, led: 0.7, "led-tht": 8.6, tantalum: 1.8, electrolytic: 5.4, "electrolytic-tht": 11,
  "power-inductor": 3, diode: 1.1, axial: 2.5, disc: 5, gullwing: 1.5, "quad-gullwing": 1.4, "no-lead": 0.85, bga: 1.2, module: 3.1,
  "usb-c": 3.2, header: 8.5, socket: 8.5, jst: 6, terminal: 10, crystal: 0.8, "crystal-can": 3.6, switch: 5, none: 0, generic: 1,
};
/** Height drawn for a part: the library's, else the nominal one for its package. */
export const drawnHeight = (p: PackageInput, kind: PackageKind): number => (p.height !== null && p.height > 0 ? p.height : NOMINAL[kind]);

/** Resistor marking: three-digit code of the value ("10k" -> "103", "4R7" -> "4R7"); "" when unreadable. */
export function resistorCode(value: string): string {
  const m = /^\s*(\d+(?:\.\d+)?)\s*([RKMΩ]|OHMS?)?\s*(\d*)/i.exec(value);
  if (!m) return "";
  const unit = (m[2] ?? "").toUpperCase();
  const mult = unit === "K" ? 1e3 : unit === "M" ? 1e6 : 1;
  const ohms = Number(m[3] && unit && !m[1].includes(".") ? `${m[1]}.${m[3]}` : m[1]) * mult;
  if (!Number.isFinite(ohms)) return "";
  if (ohms === 0) return "0";
  if (ohms < 10) {
    const [w, d = "0"] = ohms.toFixed(1).split(".");
    return `${w}R${d}`;
  }
  let exp = 0;
  let v = ohms;
  while (v >= 99.5) {
    v /= 10;
    exp += 1;
  }
  return `${Math.round(v)}${exp}`;
}

const LED_COLOURS: [RegExp, number][] = [
  [/\bRED\b/, 0xe5342b],
  [/\bGREEN\b/, 0x35c759],
  [/\bBLUE\b/, 0x2f7bff],
  [/\bYELLOW\b/, 0xf2c200],
  [/\b(ORANGE|AMBER)\b/, 0xff8a1f],
  [/\bWHITE\b/, 0xfff3d0],
];
/** LED lens colour stated by the value or name; water-clear when none is. */
export function ledColour(p: PackageInput): number {
  const t = `${words(p.value)} ${words(p.component)}`;
  return LED_COLOURS.find(([re]) => re.test(t))?.[1] ?? 0xf1efe4;
}
