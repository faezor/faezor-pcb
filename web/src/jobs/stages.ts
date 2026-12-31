// Where a design stands, read from the files the workbench writes (boards/<b>/...), and its downloadable outputs.
// The board folder is agent-controlled: everything goes through boardfs (no symlinks, nothing outside the board).

import { listIn, readTextIn, statIn } from "../boardfs.ts";

export const STAGES = [
  { key: "requirements", label: "Requirements" },
  { key: "schematic", label: "Schematic" },
  { key: "placement", label: "Placement" },
  { key: "routing", label: "Routing" },
  { key: "verification", label: "Verification" },
  { key: "release", label: "Order files" },
] as const;

/** index of the furthest stage the design has reached - the one being worked on while a run goes, done once a
 * later one starts - from evidence on disk (-1 = nothing yet). Routing counts from the router's first file (the flow's
 * spec / log, router.py's raster), not from its result: a routing run takes minutes. Order files (5) are done when they
 * exist. A multi-board system (system.yaml, its boards in units/<name>/) is as far as its least advanced board. */
export async function detectStage(board: string, links: Link[] = []): Promise<number> {
  const own = await stageAt(board, "");
  const units = await unitsOf(board, links);
  if (!units.length) return own;
  const each = await Promise.all(units.map((u) => stageAt(u.root, u.pre)));
  return Math.max(own, Math.min(...each));
}

/** the stage of the board at `pre` inside the board folder ("" or "units/<name>/") */
export async function stageAt(board: string, pre: string): Promise<number> {
  const has = async (rel: string) => !!(await statIn(board, pre + rel));
  const any = async (dir: string, re: RegExp) => (await listIn(board, pre + dir)).some((e) => re.test(e.name));
  if (await has("run/out/gerbers_jlcpcb.zip") && await has("run/out/board.glb")) return 5;
  if (await has("run/out/check_summary.jsonl")) return 4;
  if (
    await any("run/state", /^(routed_.*\.kicad_pcb|pcbr_.*\.log|spec_.*\.json)$/) ||
    await has("run/state/rs/problem.json")
  ) return 3;
  if (await has("run/state/board_prerouting.kicad_pcb") || await has("run/build_pcb.py")) return 2;
  if (await has("gen/build.py") || await has("run/state/circuit_graph.json")) return 1;
  if (await has("project.json") || await any("research", /\.(md|yaml|json|txt)$/)) return 0;
  return -1;
}

// ---------- multi-board systems (tools/system_check.py, docs/systems.md)

export const SYSTEM_FILE = "system.yaml";
export const UNITS_DIR = "units";
const UNIT_NAME = /^[A-Za-z0-9_.-]{1,40}$/;

/** the boards of a multi-board system that live in its own folder: the folders in units/ when the board folder has a
 * system.yaml, else []. An assembly's linked boards (src/assembly.ts) have empty mount points there: `skip` them */
export async function systemUnits(board: string, skip: Iterable<string> = []): Promise<string[]> {
  if (!(await statIn(board, SYSTEM_FILE))?.isFile) return [];
  const not = new Set(skip);
  return (await listIn(board, UNITS_DIR))
    .filter((e) => e.info.isDirectory && UNIT_NAME.test(e.name) && !not.has(e.name))
    .map((e) => e.name)
    .sort();
}

/** a board an assembly links (src/assembly.ts): its name in the assembly and its own project's board folder */
export interface Link {
  name: string;
  dir: string;
}

/** a board of a system, wherever it lives: `root` is the folder the paths are read in, `pre` the prefix there */
export interface Unit {
  name: string;
  root: string;
  pre: string;
  linked: boolean;
}

/** the boards of a system: its own (units/<name>/) and the ones it links, by name */
export async function unitsOf(board: string, links: Link[] = []): Promise<Unit[]> {
  const own = (await systemUnits(board, links.map((l) => l.name))).map((u) => ({
    name: u,
    root: board,
    pre: `${UNITS_DIR}/${u}/`,
    linked: false,
  }));
  return [...own, ...links.map((l) => ({ name: l.name, root: l.dir, pre: "", linked: true }))]
    .sort((a, b) => a.name.localeCompare(b.name));
}

export interface SystemState {
  name: string;
  /** the system check's verdict (run/out/system.json), null before tools/system_check.py ran */
  ok: boolean | null;
  boards: Array<{ name: string; title: string; stage: number }>;
  connections: Array<{
    id: string;
    kind: string;
    from: string;
    to: string;
    wires: number;
    length_mm: number | null;
    awg: number | null;
  }>;
  power: Array<{ from: string; to: string; load_mA: number; drop_v: number; arrives: [number, number] }>;
  findings: Array<{ sev: string; code: string; where: string; msg: string }>;
  checkedAt: number;
}

const str = (v: unknown, max = 200) => typeof v === "string" ? v.slice(0, max) : "";
const num = (v: unknown) => typeof v === "number" && isFinite(v) ? v : null;

/** a system board's boards and its check (run/out/system.json, written by the agent's tools: read strictly) */
export async function readSystem(board: string, links: Link[] = []): Promise<SystemState | null> {
  const units = await unitsOf(board, links);
  if (!units.length && !(await statIn(board, SYSTEM_FILE))?.isFile) return null;
  const st = await statIn(board, "run/out/system.json");
  let o: Record<string, unknown> = {};
  try {
    o = JSON.parse((await readTextIn(board, "run/out/system.json", 2 * 1024 * 1024)) ?? "{}") ?? {};
  } catch { /* not checked yet */ }
  const titles: Record<string, string> = {};
  for (const b of Array.isArray(o.boards) ? o.boards : []) titles[str(b?.name, 40)] = str(b?.title, 120);
  const boards = await Promise.all(units.map(async (u) => {
    const meta = await readProjectMeta(`${u.root}/${u.pre}`).catch(() => ({ title: undefined }));
    return { name: u.name, title: meta.title ?? titles[u.name] ?? "", stage: await stageAt(u.root, u.pre) };
  }));
  const end = (e: unknown) => {
    const x = (e ?? {}) as Record<string, unknown>;
    return `${str(x.board, 40)}.${str(x.ref, 20)}`;
  };
  return {
    name: str(o.name, 120) || "System",
    ok: typeof o.ok === "boolean" ? o.ok : null,
    boards,
    connections: (Array.isArray(o.connections) ? o.connections : []).slice(0, 50).map((c) => ({
      id: str(c?.id, 40),
      kind: str(c?.kind, 20),
      from: end(c?.from),
      to: end(c?.to),
      wires: Array.isArray(c?.pairs) ? c.pairs.length : 0,
      length_mm: num(c?.length_mm),
      awg: num(c?.awg),
    })),
    power: (Array.isArray(o.power) ? o.power : []).slice(0, 50).map((r) => ({
      from: str(r?.from, 80),
      to: str(r?.to, 80),
      load_mA: num(r?.load_mA) ?? 0,
      drop_v: num(r?.drop_v) ?? 0,
      arrives: [num(r?.arrives?.[0]) ?? 0, num(r?.arrives?.[1]) ?? 0] as [number, number],
    })),
    findings: (Array.isArray(o.findings) ? o.findings : []).slice(0, 100).map((f) => ({
      sev: str(f?.sev, 8),
      code: str(f?.code, 40),
      where: str(f?.where, 80),
      msg: str(f?.msg, 600),
    })),
    checkedAt: st?.mtime?.getTime() ?? 0,
  };
}

// ---------- cost estimate (tools/cost_estimate.py: run/out/cost_estimate.json)

/** off since 2026-10-26 (the owner: the estimates are garbage): runs neither work it out (runner.ts) nor show it (no
 * Cost tab, not in Files), releases skip it (tools/release.sh), the agent's rules no longer ask for it */
export const COST_ESTIMATE = false;

export interface CostQty {
  qty: number;
  parts: number;
  extended_fees: number;
  pcb: number | null;
  assembly: number;
  total: number;
  per_board: number;
  complete: boolean;
}
export interface CostState {
  currency: string;
  basis: "requirements" | "schematic" | "placement" | "release";
  basisLabel: string;
  checkedAt: string;
  defaultQty: number;
  rough: { low: number; high: number; note: string } | null;
  quantities: CostQty[];
  /** the most expensive lines at the default quantity (unit price, parts per board) */
  top: Array<{ code: string; mpn: string; refs: string; perBoard: number; unit: number | null; type: string }>;
  missing: Array<{ refs: string; mpn: string; why: string }>;
  excluded: string[];
  board: { size_mm: [number, number]; layers: number; from: string } | null;
  feesUpdated: string;
  /** a multi-board system: the boards summed (each one's estimate); the boards without one yet */
  boards?: Array<{ name: string; per_board: number | null; basis: string }>;
}

const BASES = ["requirements", "schematic", "placement", "release"] as const;

/** run/out/cost_estimate.json of the board at `pre`, read strictly (the agent's container writes it); null without */
async function readCostAt(board: string, pre: string): Promise<CostState | null> {
  let o: Record<string, unknown>;
  try {
    const t = await readTextIn(board, `${pre}run/out/cost_estimate.json`, 1024 * 1024);
    if (!t) return null;
    o = JSON.parse(t);
  } catch {
    return null;
  }
  if (!o || typeof o !== "object") return null;
  const basis = (BASES as readonly string[]).includes(String(o.basis)) ? o.basis as CostState["basis"] : null;
  if (!basis) return null;
  const qs: CostQty[] = (Array.isArray(o.quantities) ? o.quantities : []).slice(0, 12).flatMap((q) => {
    const n = num(q?.qty), total = num(q?.total);
    if (!n || n < 1 || total === null) return [];
    return [{
      qty: Math.round(n),
      parts: num(q.parts) ?? 0,
      extended_fees: num(q.extended_fees) ?? 0,
      pcb: num(q.pcb),
      assembly: num(q.assembly) ?? 0,
      total,
      per_board: num(q.per_board) ?? total / n,
      complete: q.complete === true,
    }];
  });
  const def = num(o.default_qty) ?? qs[0]?.qty ?? 5;
  const r = o.rough as Record<string, unknown> | null;
  const lo = num(r?.per_board_low), hi = num(r?.per_board_high);
  const b = o.board as Record<string, unknown> | null;
  const size = Array.isArray(b?.size_mm) ? b.size_mm : null;
  const fees = (o.fees ?? {}) as Record<string, unknown>;
  return {
    currency: /^[A-Z]{3}$/.test(String(o.currency)) ? String(o.currency) : "USD",
    basis,
    basisLabel: str(o.basis_label, 80),
    checkedAt: str(o.checked_at, 40),
    defaultQty: def,
    rough: lo !== null && hi !== null ? { low: lo, high: hi, note: str(r?.note, 300) } : null,
    quantities: qs,
    top: (Array.isArray(o.lines) ? o.lines : []).slice(0, 8).map((l) => ({
      code: str(l?.code, 20),
      mpn: str(l?.mpn, 80),
      refs: Array.isArray(l?.refs) ? l.refs.slice(0, 12).map((x: unknown) => str(x, 12)).join(", ") : "",
      perBoard: num(l?.per_board) ?? 0,
      unit: num(l?.unit?.[String(def)]),
      type: str(l?.type, 20),
    })),
    missing: (Array.isArray(o.missing) ? o.missing : []).slice(0, 30).map((m) => ({
      refs: Array.isArray(m?.refs) ? m.refs.slice(0, 12).map((x: unknown) => str(x, 12)).join(", ") : "",
      mpn: str(m?.mpn, 80),
      why: str(m?.why, 160),
    })),
    excluded: (Array.isArray(o.excluded) ? o.excluded : []).slice(0, 6).map((x) => str(x, 60)),
    board: size && size.length === 2 && num(size[0]) !== null && num(size[1]) !== null
      ? { size_mm: [size[0], size[1]], layers: num(b?.layers) ?? 0, from: str(b?.from, 60) }
      : null,
    feesUpdated: str(fees.updated, 20),
  };
}

/** the board's cost estimate; a system's sums its boards' estimates at the quantities they all have */
export async function readCost(board: string, links: Link[] = []): Promise<CostState | null> {
  const units = await unitsOf(board, links);
  if (!units.length) return await readCostAt(board, "");
  const each = await Promise.all(units.map(async (x) => ({ u: x.name, c: await readCostAt(x.root, x.pre) })));
  const have = each.filter((x): x is { u: string; c: CostState } => !!x.c);
  if (!have.length) return await readCostAt(board, "");
  const first = have[0].c;
  const qtys = first.quantities.map((q) => q.qty).filter((n) =>
    have.every((x) => x.c.quantities.some((q) => q.qty === n))
  );
  const quantities = qtys.map((n) => {
    const qs = have.map((x) => x.c.quantities.find((q) => q.qty === n)!);
    const sum = (k: keyof CostQty) => qs.reduce((a, q) => a + ((q[k] as number | null) ?? 0), 0);
    return {
      qty: n,
      parts: sum("parts"),
      extended_fees: sum("extended_fees"),
      pcb: qs.every((q) => q.pcb !== null) ? sum("pcb") : null,
      assembly: sum("assembly"),
      total: sum("total"),
      per_board: sum("per_board"),
      complete: qs.every((q) => q.complete) && have.length === units.length,
    };
  });
  const order = BASES as readonly string[];
  const basis = have.map((x) => x.c.basis).sort((a, b) => order.indexOf(a) - order.indexOf(b))[0];
  const rough = have.every((x) => x.c.rough)
    ? {
      low: have.reduce((a, x) => a + x.c.rough!.low, 0),
      high: have.reduce((a, x) => a + x.c.rough!.high, 0),
      note: "",
    }
    : null;
  return {
    ...first,
    basis,
    basisLabel: have.find((x) => x.c.basis === basis)!.c.basisLabel,
    rough,
    quantities,
    top: have.flatMap((x) => x.c.top.map((t) => ({ ...t, refs: `${x.u}: ${t.refs}` })))
      .sort((a, b) => (b.unit ?? 0) * b.perBoard - (a.unit ?? 0) * a.perBoard).slice(0, 8),
    missing: have.flatMap((x) => x.c.missing.map((m) => ({ ...m, refs: `${x.u}: ${m.refs}` }))).slice(0, 30),
    board: null,
    boards: each.map((x) => ({
      name: x.u,
      per_board: x.c?.quantities.find((q) => q.qty === (quantities[0]?.qty ?? 0))?.per_board ?? null,
      basis: x.c?.basis ?? "none",
    })),
  };
}

/** what the cost estimate is worked out from: when this changes, the runner works it out again */
export async function costInputs(board: string): Promise<string> {
  const pres = ["", ...(await systemUnits(board)).map((u) => `${UNITS_DIR}/${u}/`)];
  const files = ["project.json", "run/state/circuit_graph.json", "run/out/bom_jlc.csv", "project/board.kicad_pcb"];
  const parts: string[] = [];
  for (const pre of pres) {
    for (const f of files) parts.push(String((await statIn(board, pre + f))?.mtime?.getTime() ?? 0));
  }
  return parts.join(":");
}

export interface Artifact {
  path: string; // relative to the board dir
  label: string;
  kind: "model" | "render" | "schematic" | "fab" | "bom" | "check" | "image" | "doc" | "parts";
  size: number;
  mtime: number;
}

const KNOWN: Array<[RegExp, string, Artifact["kind"]]> = [
  [/^board\.glb$/, "3D model (glTF)", "model"],
  // the 3D view's part markers, part details and connections (tools/parts3d.py); not listed as a download
  [/^parts3d\.json$/, "Parts of the 3D view", "parts"],
  [/^render_top\.png$/, "Render, top", "render"],
  [/^render_bottom\.png$/, "Render, bottom", "render"],
  [/^render_iso\.png$/, "Render, isometric", "render"],
  [/^schematic\.pdf$/, "Schematic (PDF)", "schematic"],
  [/^gerbers_jlcpcb\.zip$/, "Gerbers + drill for JLCPCB", "fab"],
  [/^bom_jlc\.csv$/, "BOM for JLCPCB assembly", "bom"],
  [/^bom_full\.csv$/, "Full BOM", "bom"],
  [/^cpl_jlc\.csv$/, "Pick & place (CPL)", "bom"],
  [/^check_summary\.jsonl$/, "Verification summary", "check"],
  [/^verc_report\.md$/, "Electrical review (voltage domains, power, thermal)", "check"],
  [/^stock_check\.txt$/, "JLC stock check", "check"],
  [/^value_check\.txt$/, "Part values against the ordered parts", "check"],
  [/^cost_estimate\.json$/, "Cost estimate (JSON)", "bom"],
  [/^system_report\.md$/, "System check (all boards)", "check"],
  [/^harness\.csv$/, "Cable harness (wire list)", "bom"],
  [/^place_rules\.md$/, "Placement review", "check"],
  [/^view\.png$/, "Board view", "image"],
  [/^loops\.png$/, "Power loops & decoupling", "image"],
  [/^cpl_check\.png$/, "Assembly emulation", "image"],
  [/^cpl_check_top\.png$/, "Assembly emulation, top", "image"],
  [/^cpl_check_bottom\.png$/, "Assembly emulation, bottom", "image"],
  [/^copper_both\.png$/, "Copper layers", "image"],
  [/^preview\.png$/, "Live preview (copper)", "image"],
];

/** label and kind of a file directly in run/out, or null when it is not one of the known outputs */
export function classifyOutput(name: string): { label: string; kind: Artifact["kind"] } | null {
  const k = KNOWN.find(([re]) => re.test(name));
  return k ? { label: k[1], kind: k[2] } : null;
}

/** in the order of KNOWN */
export function sortArtifacts<T extends Artifact>(list: T[]): T[] {
  const order = KNOWN.map(([re]) => re);
  const rank = (a: Artifact) => order.findIndex((re) => re.test(a.path.split("/").pop()!));
  return list.sort((a, b) => rank(a) - rank(b));
}

export async function listArtifacts(board: string): Promise<Artifact[]> {
  const out = await artifactsAt(board, "", "");
  // a multi-board system: each board's outputs too, named after the board
  for (const u of await systemUnits(board)) out.push(...await artifactsAt(board, `${UNITS_DIR}/${u}/`, `${u}: `));
  return sortArtifacts(out);
}

async function artifactsAt(board: string, pre: string, label: string): Promise<Artifact[]> {
  const out: Artifact[] = [];
  for (const e of await listIn(board, `${pre}run/out`)) {
    if (!e.info.isFile) continue;
    const k = classifyOutput(e.name);
    if (!k || (!COST_ESTIMATE && e.name === "cost_estimate.json")) continue;
    out.push({
      path: `${pre}run/out/${e.name}`,
      label: label + k.label,
      kind: k.kind,
      size: e.info.size,
      mtime: e.info.mtime?.getTime() ?? 0,
    });
  }
  return out;
}

export interface CheckRow {
  step: string;
  ok: boolean;
  status: string;
  /** passed, with a warning (bin/check: a *_WARN status, e.g. parts without a 3D model) */
  warn: boolean;
}

export async function readChecks(board: string): Promise<CheckRow[]> {
  try {
    return parseChecks((await readTextIn(board, "run/out/check_summary.jsonl", 256 * 1024)) ?? "");
  } catch {
    return [];
  }
}

/** the rows of a check_summary.jsonl (bin/check); [] when it is not one */
export function parseChecks(text: string): CheckRow[] {
  try {
    return text.split("\n").filter((l) => l.trim()).map((l) => {
      const o = JSON.parse(l);
      return { step: String(o.step ?? ""), ok: !!o.ok, status: String(o.status ?? ""), warn: !!o.ok && !!o.warn };
    });
  } catch {
    return [];
  }
}

/** the newest picture of the board for cards and previews */
export async function pickThumb(board: string): Promise<string | null> {
  for (const n of ["render_top.png", "render_iso.png", "view.png", "copper_both.png", "preview.png"]) {
    if (await statIn(board, `run/out/${n}`)) return `run/out/${n}`;
  }
  return null;
}

/** the newest board file of a run in progress (routed > pre-routing > project), for the live preview */
export async function newestBoardFile(board: string): Promise<{ rel: string; mtime: number } | null> {
  const cands: Array<{ rel: string; mtime: number }> = [];
  // a multi-board system: the board files of its boards, whichever changed last
  for (const pre of ["", ...(await systemUnits(board)).map((u) => `${UNITS_DIR}/${u}/`)]) {
    const f = await newestBoardAt(board, pre);
    if (f) cands.push(f);
  }
  cands.sort((a, b) => b.mtime - a.mtime);
  return cands[0] ?? null;
}

/** the newest board file of the board at `pre` (its routed or pre-routing file, or project/board.kicad_pcb), `rel` from
 * the board folder; null when it has none */
export async function newestBoardAt(board: string, pre: string): Promise<{ rel: string; mtime: number } | null> {
  const cands: Array<{ rel: string; mtime: number }> = [];
  for (const e of await listIn(board, `${pre}run/state`)) {
    if (e.info.isFile && e.info.size > 1000 && /^(routed_.*|board_prerouting)\.kicad_pcb$/.test(e.name)) {
      cands.push({ rel: `${pre}run/state/${e.name}`, mtime: e.info.mtime?.getTime() ?? 0 });
    }
  }
  const pf = await statIn(board, `${pre}project/board.kicad_pcb`);
  if (pf?.isFile && pf.size > 1000) {
    cands.push({ rel: `${pre}project/board.kicad_pcb`, mtime: pf.mtime?.getTime() ?? 0 });
  }
  cands.sort((a, b) => b.mtime - a.mtime);
  return cands[0] ?? null;
}

/** a board file changed this recently may still be being written (a build saves it, then refill_zones rewrites it) */
export const PREVIEW_SETTLE_MS = 5000;

/** the board file the live preview should show now: the newest one, when it changed since the picture of the file
 * with mtime `shown` and nothing has written it for `settleMs` (0 once the run is over) - else null */
export async function previewDue(
  board: string,
  shown: number,
  now: number,
  settleMs = PREVIEW_SETTLE_MS,
): Promise<{ rel: string; mtime: number } | null> {
  const f = await newestBoardFile(board);
  if (!f || f.mtime <= shown || now - f.mtime < settleMs) return null;
  return f;
}

/** title and summary the agent writes into boards/<b>/project.json */
export async function readProjectMeta(board: string): Promise<{ title?: string; summary?: string }> {
  try {
    const o = JSON.parse((await readTextIn(board, "project.json", 64 * 1024)) ?? "{}");
    return {
      title: typeof o.title === "string" ? o.title.slice(0, 120) : undefined,
      summary: typeof o.summary === "string" ? o.summary.slice(0, 400) : undefined,
    };
  } catch {
    return {};
  }
}

/** files of the KiCad project, for the "KiCad project" download */
export async function kicadFiles(board: string): Promise<string[]> {
  return (await listIn(board, "project"))
    .filter((e) => e.info.isFile && /\.(kicad_pcb|kicad_sch|kicad_pro|kicad_prl|kicad_sym|kicad_mod)$/.test(e.name))
    .map((e) => `project/${e.name}`)
    .sort();
}
