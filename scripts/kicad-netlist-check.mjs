// Compare the netlist KiCad reads from EAK's exported schematics with EAK's own.
// Usage: node scripts/kicad-netlist-check.mjs DIR OUT_DIR   (needs kicad-cli)
// DIR holds <case>/<case>.kicad_sch and <case>/netlist.json, written by `eak-bench schematics DIR`.
// Informational: it always exits with 0 and writes OUT_DIR/summary.md.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [dir, out] = process.argv.slice(2);
mkdirSync(out, { recursive: true });

/** S-expression text as nested arrays of strings. */
function parse(text) {
  const stack = [[]];
  for (const [token] of text.matchAll(/"(?:[^"\\]|\\.)*"|[()]|[^\s()"]+/g)) {
    if (token === "(") stack.push([]);
    else if (token === ")") {
      const list = stack.pop();
      stack.at(-1).push(list);
    } else stack.at(-1).push(token.startsWith('"') ? token.slice(1, -1) : token);
  }
  return stack[0][0];
}
const children = (list, head) => list.filter((x) => Array.isArray(x) && x[0] === head);
const child = (list, head) => children(list, head)[0];

/** A net as its sorted pins, each once. */
const key = (pins) => [...new Set(pins)].sort().join(" ");

const lines = [
  "## KiCad reads EAK's schematics (informational)",
  "",
  "| Schematic | Nets in EAK | Nets in KiCad | Same pins | Only in EAK | Only in KiCad |",
  "|---|---|---|---|---|---|",
];
for (const name of readdirSync(dir).sort()) {
  const eak = Object.values(JSON.parse(readFileSync(join(dir, name, "netlist.json"), "utf8")));
  const file = join(out, `${name}.net`);
  const sheet = join(dir, name, `${name}.kicad_sch`);
  const args = ["sch", "export", "netlist", "--format", "kicadsexpr", "--output", file, sheet];
  const run = spawnSync("kicad-cli", args, { encoding: "utf8", timeout: 180_000 });
  if (run.status !== 0 || !existsSync(file)) {
    const why = `${run.error ?? ""} ${run.stdout ?? ""} ${run.stderr ?? ""}`;
    lines.push(`| ${name} | ${eak.length} | KiCad could not read it: ${why.replace(/[|\s]+/g, " ")} | – | – | – |`);
    continue;
  }
  const nets = children(child(parse(readFileSync(file, "utf8")), "nets"), "net").map((net) =>
    children(net, "node").map((n) => `${child(n, "ref")[1]}.${child(n, "pin")[1]}`),
  );
  const ours = new Set(eak.map(key));
  const theirs = new Set(nets.map(key));
  const only = (a, b) => [...a].filter((x) => !b.has(x));
  const [missing, extra] = [only(ours, theirs), only(theirs, ours)];
  const same = ours.size - missing.length;
  lines.push(`| ${name} | ${eak.length} | ${nets.length} | ${same} | ${missing.length} | ${extra.length} |`);
  writeFileSync(join(out, `${name}.json`), JSON.stringify({ missing, extra }, null, 2));
  for (const net of missing) console.log(`${name}: only in EAK: ${net}`);
  for (const net of extra) console.log(`${name}: only in KiCad: ${net}`);
}
writeFileSync(join(out, "summary.md"), `${lines.join("\n")}\n`);
console.log(lines.join("\n"));
