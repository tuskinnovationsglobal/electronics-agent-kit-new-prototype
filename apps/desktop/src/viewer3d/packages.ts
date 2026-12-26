// Parametric package models generated from footprint data (ADR-0086): pad geometry, courtyard,
// package name and library height in, solids per material out. They are drawings of the package
// class, status GENERATED: never a vendor model and never used by export or clearance checks.
// One file per family in `parts/`; this table says which generator draws which kind.
import { chipSize, classify, drawnHeight, ledColour, type PackageInput, type PackageKind } from "./classify";
import * as connectors from "./parts/connectors";
import * as discretes from "./parts/discretes";
import * as electromech from "./parts/electromech";
import * as ics from "./parts/ics";
import type { Ctx } from "./parts/kit";
import * as passives from "./parts/passives";
import { Solid, type PackageModel } from "./solid";

type Generator = (c: Ctx) => void;
const BUILD: Record<Exclude<PackageKind, "none">, Generator> = {
  resistor: passives.chip,
  capacitor: passives.chip,
  inductor: passives.chip,
  ferrite: passives.chip,
  "fuse-chip": passives.chip,
  led: passives.chip,
  shunt: passives.shunt,
  melf: passives.melf,
  tantalum: (c) => discretes.moulded(c, "tantalum"),
  diode: (c) => discretes.moulded(c, "epoxy"),
  electrolytic: passives.electrolytic,
  "electrolytic-tht": passives.radialCan,
  "power-inductor": passives.powerInductor,
  axial: passives.axial,
  disc: passives.disc,
  film: passives.film,
  crystal: passives.crystalSmd,
  "crystal-can": passives.crystalCan,
  "led-multi": discretes.ledMulti,
  "led-tht": discretes.ledTht,
  tabbed: discretes.tabbed,
  "tab-tht": discretes.tabTht,
  "to-92": discretes.to92,
  gullwing: ics.gullwing,
  "quad-gullwing": ics.gullwing,
  "no-lead": ics.noLead,
  bga: ics.bga,
  lga: ics.lga,
  dip: ics.dip,
  module: ics.rfModule,
  header: connectors.header,
  socket: connectors.header,
  "header-smd": connectors.headerSmd,
  "header-angled": connectors.headerAngled,
  "box-header": connectors.boxHeader,
  jst: connectors.shrouded,
  "jst-side": connectors.sideEntry,
  ffc: connectors.ffc,
  terminal: connectors.screwTerminal,
  "usb-c": connectors.shell,
  "usb-micro": connectors.shell,
  "usb-mini": connectors.shell,
  "usb-a": connectors.shell,
  hdmi: connectors.shell,
  "usb-b": connectors.block,
  rj45: connectors.block,
  barrel: connectors.block,
  audio: connectors.block,
  sd: connectors.sdCard,
  m2: connectors.m2,
  sma: connectors.sma,
  bnc: connectors.bnc,
  "coax-mini": connectors.coaxMini,
  testpoint: connectors.testpoint,
  lug: connectors.lug,
  standoff: connectors.standoff,
  switch: electromech.tactile,
  "slide-switch": electromech.slideSwitch,
  "dip-switch": electromech.dipSwitch,
  relay: electromech.relay,
  buzzer: electromech.buzzer,
  battery: electromech.battery,
  "fuse-tht": electromech.fuseTht,
  heatsink: electromech.heatsink,
  transformer: electromech.transformer,
  choke: electromech.choke,
  trimmer: electromech.trimmer,
  encoder: electromech.encoder,
  shield: electromech.shield,
  generic: discretes.generic,
};

/** The generator a part uses. */
export const packageKind = classify;

/** Whether nothing recognised the footprint, so the drawing only follows its pads and courtyard. */
export const isGenericModel = (p: PackageInput): boolean => classify(p) === "generic";

/** Parts with equal keys share one model (and are instanced). */
export function packageKey(p: PackageInput, board: number): string {
  const kind = packageKind(p);
  const lens = kind.startsWith("led") ? ledColour(p) : 0;
  // Kinds that look different by reference prefix, or read a size or a type out of the part's name.
  const prefix = kind === "axial" || kind === "melf" ? p.refdes[0] : "";
  const text = kind === "power-inductor" || kind === "relay" || kind === "sd" || kind === "battery" ? p.component : kind === "testpoint" ? p.value : "";
  return JSON.stringify([kind, p.footprint, prefix, text, chipSize(p), p.height, p.halfW, p.halfH, board, lens, p.openTop ?? false, p.cavity ?? null, p.pads]);
}

/** The model of a part, or null for footprints without a body (mounting holes, fiducials, test pads). */
export function buildPackage(p: PackageInput, board: number): PackageModel | null {
  const kind = packageKind(p);
  if (kind === "none") return null;
  const s = new Solid();
  BUILD[kind]({ s, p, kind, h: drawnHeight(p, kind), board });
  return s.build();
}
