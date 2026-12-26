// Which parametric package model a footprint gets (ADR-0086). Pure text and pad-geometry rules, no
// three.js. The IR has no package-family field, so the footprint name states the family, and a name
// counts only when the pads can belong to it (a "QFP" needs surface pads on its sides, a "DIP" holes).
// After it come the part's category and reference prefix with the pads, then the pads alone. A
// footprint nothing recognises is "generic": drawn from its own pads and listed in the side panel.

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

export interface Cavity {
  /** Closed outlines of the room in the footprint's own frame, mm. */
  rooms: [number, number][][];
  /** Free height under the lid, mm; null when the library does not state one. */
  clear: number | null;
  /** The library states a hollow body; false when only the courtyard has a hole. */
  stated: boolean;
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
  /** A frame without a lid (a shield can of two pieces), when the library says so. */
  openTop?: boolean;
  /** Room for other parts under or inside the body (ADR-0121). */
  cavity?: Cavity;
  pads: LocalPad[];
}

/** Height drawn (mm) for each kind when the library states none. */
const NOMINAL = {
  // passives
  resistor: 0.5, capacitor: 0.8, inductor: 0.9, ferrite: 0.8, "fuse-chip": 0.8, shunt: 1, melf: 1.5, tantalum: 1.8, electrolytic: 5.4,
  "electrolytic-tht": 11, "power-inductor": 3, axial: 2.7, disc: 5.6, film: 9, crystal: 0.8, "crystal-can": 3.6,
  // discretes
  led: 0.7, "led-multi": 1.6, "led-tht": 8.6, diode: 1.1, tabbed: 2.3, "tab-tht": 20, "to-92": 6.8,
  // ICs
  gullwing: 1.5, "quad-gullwing": 1.4, "no-lead": 0.85, bga: 1.2, lga: 1, dip: 4.5, module: 3.1,
  // connectors
  header: 8.5, "header-smd": 5, "header-angled": 2.54, "box-header": 9, socket: 8.5, jst: 6, "jst-side": 4.8, ffc: 2, terminal: 10,
  "usb-c": 3.2, "usb-micro": 2.6, "usb-mini": 3.9, "usb-a": 5.8, "usb-b": 11, hdmi: 5.6, rj45: 13.4, sd: 1.9, m2: 4.2, sma: 9.5, bnc: 14.5,
  "coax-mini": 1.25, barrel: 11, audio: 5, testpoint: 3.5, lug: 6, standoff: 5,
  // electromechanical
  switch: 5, "slide-switch": 4.7, "dip-switch": 3.8, relay: 15, buzzer: 9.5, battery: 5.4, "fuse-tht": 7, heatsink: 12, transformer: 14,
  choke: 5, trimmer: 7, encoder: 20, shield: 3,
  // bare copper, and what nothing recognised
  none: 0, generic: 1,
};
export type PackageKind = keyof typeof NOMINAL;
export const PACKAGE_KINDS = Object.keys(NOMINAL) as PackageKind[];
/** Sheet metal of a shield can, mm. */
export const SHEET = 0.2;
function nominal(p: PackageInput, kind: PackageKind): number {
  if (kind === "shield" && p.cavity?.clear) return p.cavity.clear + SHEET;
  if (kind === "tab-tht" && /HORIZONTAL|TAB ?DOWN|TAB ?UP/i.test(p.footprint)) return 4.6;
  // A leaded choke stands about as tall as it is wide.
  if (kind === "power-inductor" && tht(p)) return Math.max(6, 2 * Math.min(p.halfW, p.halfH));
  return NOMINAL[kind];
}
/** Height drawn for a part: the library's, else the nominal one for its package. */
export const drawnHeight = (p: PackageInput, kind: PackageKind): number => (p.height !== null && p.height > 0 ? p.height : nominal(p, kind));

const CHIP = /\b(01005|0201|0402|0603|0805|1206|1210|1812|2010|2512)\b/;
/** Upper case with every separator as one space, so `\b` works on KiCad-style names. */
const words = (s: string) => s.toUpperCase().replace(/[^A-Z0-9]+/g, " ").trim();

/** Imperial chip size code in the name ("R_0603_1608Metric" -> "0603"), or null. */
export const chipSize = (p: PackageInput): string | null => CHIP.exec(words(p.footprint))?.[1] ?? CHIP.exec(words(p.component))?.[1] ?? null;

/** Body size stated in a name ("SOIC-8_3.9x4.9mm_P1.27mm", "(11 x 10 mm, shielded)" -> [3.9, 4.9], [11, 10]), or null. */
export function namedBody(name: string): [number, number] | null {
  const m = /(\d+(?:\.\d+)?) ?x ?(\d+(?:\.\d+)?)(?: ?x ?\d+(?:\.\d+)?)? ?mm/i.exec(name);
  if (!m) return null;
  const [a, b] = [Number(m[1]), Number(m[2])];
  return a >= 0.4 && b >= 0.4 && a <= 80 && b <= 80 ? [a, b] : null;
}

/** Can diameter in an electrolytic's name ("CP_Radial_D8.0mm", "CP_Elec_6.3x5.4", "CP_SMD_D8x10mm"), or null. */
export function namedDiameter(name: string): number | null {
  const m = /(?:[_-]D|\bD|ELEC[_-]|SMD[_-])(\d+(?:\.\d+)?)(?:mm|x)/i.exec(name);
  const d = m ? Number(m[1]) : NaN;
  return d >= 3 && d <= 50 ? d : null;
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
const columns = (p: PackageInput) => lines(p.pads.map((x) => x.x));
const rows = (p: PackageInput) => lines(p.pads.map((x) => x.y));
/** Pads that fill an area instead of standing along its edges. */
const isGrid = (p: PackageInput) => p.pads.length >= 9 && columns(p) >= 3 && rows(p) >= 3 && p.pads.filter((q) => p.pads.some((r) => r.x < q.x - 0.1 && Math.abs(r.y - q.y) < 0.1) && p.pads.some((r) => r.x > q.x + 0.1 && Math.abs(r.y - q.y) < 0.1) && p.pads.some((r) => r.y < q.y - 0.1 && Math.abs(r.x - q.x) < 0.1) && p.pads.some((r) => r.y > q.y + 0.1 && Math.abs(r.x - q.x) < 0.1)).length >= 4;

const tht = (p: PackageInput) => p.pads.length > 0 && p.pads.every((x) => x.drill !== null);
const smd = (p: PackageInput) => p.pads.length > 0 && p.pads.every((x) => x.drill === null);
const smds = (p: PackageInput) => p.pads.filter((x) => x.drill === null).length;

/** What the pads must be for a kind to be drawn at all; a name that contradicts them is not believed. */
const two = (p: PackageInput) => p.pads.length === 2;
const NEEDS: Partial<Record<PackageKind, (p: PackageInput) => boolean>> = {
  resistor: two, capacitor: two, inductor: two, ferrite: two, "fuse-chip": two, melf: two, tantalum: two, electrolytic: two, "electrolytic-tht": two, "power-inductor": two, axial: two, disc: two, film: two, led: two, diode: two,
  shunt: (p) => p.pads.length === 4 && smd(p),
  "led-multi": (p) => p.pads.length >= 3,
  "led-tht": (p) => p.pads.length >= 2 && tht(p),
  tabbed: (p) => p.pads.length >= 3 && smds(p) >= 3,
  "tab-tht": (p) => p.pads.length >= 2 && p.pads.length <= 7 && tht(p),
  "to-92": (p) => p.pads.length === 3 && tht(p),
  gullwing: (p) => smds(p) >= 3,
  "quad-gullwing": (p) => smds(p) >= 8,
  "no-lead": (p) => smds(p) >= 2,
  bga: (p) => p.pads.length >= 4 && smd(p),
  lga: (p) => smd(p) && isGrid(p),
  dip: (p) => p.pads.length >= 4 && tht(p) && p.pads.length % 2 === 0,
  module: (p) => p.pads.length >= 8,
  "header-smd": (p) => p.pads.length >= 2 && smds(p) >= 2,
  header: tht,
  "header-angled": tht,
  "box-header": (p) => p.pads.length >= 4 && tht(p),
  "usb-c": (p) => p.pads.length >= 6,
  "usb-micro": (p) => p.pads.length >= 5,
  "usb-mini": (p) => p.pads.length >= 5,
  "usb-a": (p) => p.pads.length >= 4,
  "usb-b": (p) => p.pads.length >= 4,
  hdmi: (p) => p.pads.length >= 19,
  rj45: (p) => p.pads.length >= 8,
  sd: (p) => p.pads.length >= 8,
  m2: (p) => p.pads.length >= 20,
  sma: (p) => p.pads.length >= 2,
  bnc: (p) => p.pads.length >= 2,
  "dip-switch": (p) => p.pads.length >= 2,
  crystal: smd,
  shield: smd,
};

type Pick = PackageKind | ((p: PackageInput, text: string) => PackageKind);
/** Family by name, first match wins. Text is upper case, words separated by one space. */
const NAMES: [RegExp, Pick][] = [
  [/\b(FIDUCIAL|NET ?TIE|SOLDER ?JUMPER|LOGO|TEST ?PADS?|POGO ?PADS?|TOOLING ?HOLE)/, "none"],
  [/STAND ?OFF|SMTSO|\bSPACER/, "standoff"],
  [/MOUNTING ?HOLE/, "none"],
  [/TEST ?POINT/, (_, t) => (/LOOP|KEYSTONE|BEAD|\b50\d\d\b/.test(t) ? "testpoint" : "none")],
  [/\bLUG\b/, "lug"],
  [/\bSW DIP|DIP ?SWITCH/, "dip-switch"],
  [/ROTARY ?ENCODER|\bENCODER\b|\bEC1[12]E/, "encoder"],
  [/POTENTIOMETER|TRIMMER|TRIM ?POT/, "trimmer"],
  [/TACTILE|\bTACT\b|PUSH ?BUTTON|\bSW (SPST|PUSH)/, "switch"],
  [/SLIDE ?SWITCH|\bSW (SLIDE|SPDT|DPDT|SP3T)|TOGGLE/, "slide-switch"],
  [/\bRELAY/, "relay"],
  [/BUZZER|BEEPER|PIEZO/, "buzzer"],
  [/BATTERY ?HOLDER|COIN ?CELL|\bCR ?(1220|2016|2025|2032|2450)\b/, "battery"],
  [/HEAT ?SINK/, "heatsink"],
  [/\bSHIELD(ING)? ?(CAN|FRAME|COVER|\d)/, "shield"],
  [/COMMON ?MODE|\bCMC\b/, "choke"],
  [/TRANSFORMER|FLYBACK/, "transformer"],
  [/FUSE ?HOLDER|\bFUSE\b.*\b(5X20|BLADE|LITTELFUSE|SCHURTER)/, (p) => (two(p) && smd(p) && p.halfW < 6 ? "fuse-chip" : "fuse-tht")],
  [/\bRJ ?45|\b8P8C|MAG ?JACK/, "rj45"],
  [/\bHDMI/, "hdmi"],
  [/MICRO ?SD|\bTF ?CARD|\bSD ?(CARD|SOCKET)/, "sd"],
  [/\bM 2 (KEY|CONN|SOCKET|[A-Z] KEY)|\bNGFF/, "m2"],
  [/BARREL|\bDC ?JACK/, "barrel"],
  [/AUDIO ?JACK|\bJACK 3 5/, "audio"],
  [/\bBNC/, "bnc"],
  [/\bU ?FL\b|\bIPEX|\bI PEX|\bMHF/, "coax-mini"],
  [/\bUSB\d* ?(TYPE ?)?MICRO|MICRO ?USB/, "usb-micro"],
  [/\bUSB\d* ?(TYPE ?)?MINI|MINI ?USB/, "usb-mini"],
  [/\bUSB\d* ?(TYPE ?)?C(?![A-Z])/, "usb-c"],
  [/\bUSB\d* ?(TYPE ?)?A\b/, "usb-a"],
  [/\bUSB\d* ?(TYPE ?)?B\b/, "usb-b"],
  [/\bFFC|\bFPC|\bZIF\b/, "ffc"],
  [/\bIDC|BOX ?HEADER|SHROUDED/, "box-header"],
  [/PIN ?SOCKET|FEMALE ?HEADER|HEADER ?FEMALE/, "socket"],
  [/PIN ?HEADER|\bCONN \d+X\d+/, (p, t) => (smds(p) ? "header-smd" : /HORIZONTAL|RIGHT ?ANGLE|ANGLED/.test(t) ? "header-angled" : "header")],
  [/TERMINAL ?BLOCK|SCREW ?TERMINAL|\bMKDS|\bTERM \d/, "terminal"],
  [/\bJST|\bMOLEX|PICOBLADE|\bGROVE/, (p, t) => (smd(p) || /HORIZONTAL|SIDE ?ENTRY/.test(t) ? "jst-side" : "jst")],
  // "SMA" and "SMB" are diode cases as well: with two surface pads and no connector prefix they are diodes.
  [/\b(RP )?(SMA|SMB|MCX|MMCX|COAXIAL)\b/, (p) => (isDiodeCase(p) ? "diode" : "sma")],
  [/\bLED/, (p) => (tht(p) ? "led-tht" : two(p) ? "led" : "led-multi")],
];
const isDiodeCase = (p: PackageInput) => two(p) && smd(p) && !/^(J|P|X|CN|AE|ANT)\d*$/.test(p.refdes.toUpperCase()) && !words(p.category).includes("CONNECTOR");

const TIMING: [RegExp, Pick][] = [
  [/\bHC ?49/, "crystal-can"],
  [/CRYSTAL|\bXTAL|RESONATOR|OSCILLATOR|\b(VC)?TCXO\b/, (p) => (tht(p) ? "crystal-can" : "crystal")],
];

/** Semiconductor package names. */
const PACKAGES: [RegExp, Pick][] = [
  [/BGA|\bW?L?CSP/, "bga"],
  [/QFP|PLCC/, "quad-gullwing"],
  [/LFPAK|D2? ?PAK|\bTO ?(252|263|268)\b|\bSOT ?(89|669)\b/, "tabbed"],
  [/\bTO ?(220|247|218|126|264|3P)\b/, (p) => (tht(p) ? "tab-tht" : "tabbed")],
  [/\bTO ?92/, "to-92"],
  [/\bLGA/, (p) => (isGrid(p) ? "lga" : "no-lead")],
  [/QFN|DFN|QFPN|LFCSP|\b[VWUXTS]*D?SON\b|\bMLF|\bLCC|POWER ?PAK|POWER ?DI|SUPER ?SO/, "no-lead"],
  [/SOIC|SOP\b|\bH?SOP|\bSO \d|\bSOJ|\bT?SOT|\bSC ?(59|70|88)/, "gullwing"],
  [/\b[PC]?DIP\b|\bCERDIP/, "dip"],
];
const MODULES: [RegExp, Pick][] = [[/ESP32|ESP8266|\bESP ?\d|WROOM|WROVER|\bRF ?M|MODULE/, "module"]];

const TWO_PIN: [RegExp, Pick][] = [
  [/SHUNT.* 4T|\bSHUNT4/, "shunt"],
  [/\bMELF|MINI ?MELF|MICRO ?MELF/, "melf"],
  [/TANTAL|\bCP EIA/, "tantalum"],
  [/\bCP (SMD|ELEC|RADIAL)|ELECTROLYTIC|\bE ?CAP\b|ALUMINI?UM|POLYMER/, (p) => (tht(p) ? "electrolytic-tht" : "electrolytic")],
  [/^(L|IND) [\d.]/, (p) => (smd(p) && chipSize(p) ? "inductor" : "power-inductor")],
  [/\bC RECT|\bFILM\b|\bMK[PT]\b/, (p) => (tht(p) ? "film" : "capacitor")],
  [/\bSOD ?\d|\bSM[ABC]\b|\bDO ?\d/, (p) => (tht(p) ? "axial" : "diode")],
];

const allowed = (kind: PackageKind, p: PackageInput) => NEEDS[kind]?.(p) ?? true;

function byName(rules: [RegExp, Pick][], text: string, p: PackageInput): PackageKind | null {
  for (const [re, pick] of rules) {
    if (!re.test(text)) continue;
    const kind = typeof pick === "function" ? pick(p, text) : pick;
    if (allowed(kind, p)) return kind;
  }
  return null;
}

/** By category or reference prefix, with the pads. */
function byRole(p: PackageInput, prefix: string): PackageKind | null {
  const cat = words(p.category);
  const is = (prefixes: string[], word: string) => prefixes.includes(prefix) || cat.includes(word);
  const through = tht(p);
  if (cat.includes("LED")) return through ? "led-tht" : two(p) ? "led" : "led-multi";
  if (two(p)) {
    if (is(["F"], "FUSE")) return through ? "fuse-tht" : "fuse-chip";
    if (is(["Y", "X"], "CRYSTAL")) return through ? "crystal-can" : "crystal";
    if (is(["R"], "RESIST")) return through ? "axial" : "resistor";
    if (is(["C"], "CAPACIT")) return through ? "disc" : "capacitor";
    if (is(["FB"], "FERRITE")) return through ? "axial" : "ferrite";
    if (is(["L"], "INDUCT")) return !through && chipSize(p) ? "inductor" : "power-inductor";
    if (is(["D"], "DIODE")) return through ? "axial" : "diode";
  }
  if (is(["K", "RL"], "RELAY")) return "relay";
  if (is(["BZ", "LS"], "BUZZER")) return "buzzer";
  if (is(["BT"], "BATTERY")) return "battery";
  if (is(["SW", "S"], "SWITCH") && p.pads.length >= 2) return "switch";
  if (is(["RV"], "POTENTIOMETER")) return "trimmer";
  if (is(["T", "TR"], "TRANSFORMER") && through && p.pads.length >= 4) return "transformer";
  if (is(["J", "P", "CN"], "CONNECTOR")) {
    if (through && (columns(p) <= 2 || rows(p) <= 2)) return "header";
    if (smd(p) && p.pads.length >= 4) return "jst-side";
  }
  return null;
}

/** By the pads alone. */
function byPads(p: PackageInput, prefix: string): PackageKind | null {
  if (p.pads.length >= 9 && p.pads.every((x) => x.round && x.drill === null) && isGrid(p)) return "bga";
  if (!["U", "Q", "IC", "VR"].includes(prefix) || p.pads.length < 3) return null;
  if (tht(p)) return allowed("dip", p) && (columns(p) === 2 || rows(p) === 2) ? "dip" : p.pads.length <= 5 && (columns(p) === 1 || rows(p) === 1) ? "tab-tht" : null;
  if (!smd(p)) return null;
  if (isGrid(p)) return "lga";
  const { leads, axis } = leadLayout(p.pads);
  const reach = leads.map((l) => (l.dir % 2 === 0 ? l.pad.sx : l.pad.sy));
  const long = reach.reduce((a, b) => a + b, 0) / Math.max(reach.length, 1) >= 1.1;
  if (axis === "quad") return long && allowed("quad-gullwing", p) ? "quad-gullwing" : "no-lead";
  return long ? "gullwing" : "no-lead";
}

export function classify(p: PackageInput): PackageKind {
  // The library says the body is hollow: whatever its name, a solid one would bury the parts inside.
  if (p.cavity?.stated) return "shield";
  if (p.pads.length === 0) return "none";
  const f = words(p.footprint);
  const c = words(p.component);
  const prefix = /^[A-Z]+/.exec(p.refdes.toUpperCase())?.[0] ?? "";
  // An active part is not what its name mentions ("LED driver", "USB-C controller").
  const active = ["U", "Q", "IC", "VR"].includes(prefix);
  return (
    byName([...NAMES, ...TIMING, ...PACKAGES, ...TWO_PIN, ...MODULES], f, p) ??
    byName(active ? [...PACKAGES, ...MODULES, ...TIMING] : two(p) ? [...TWO_PIN, ...TIMING, ...NAMES] : [...NAMES, ...TIMING, ...PACKAGES, ...MODULES], c, p) ??
    byRole(p, prefix) ??
    byPads(p, prefix) ??
    // A bare chip size without a word on what the part is: the plain ceramic chip.
    (two(p) && smd(p) && chipSize(p) ? "capacitor" : null) ??
    (p.cavity ? "shield" : "generic")
  );
}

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
