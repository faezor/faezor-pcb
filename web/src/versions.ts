// A board's versions for the browser: the commits of its history's main branch (src/repo.ts), numbered v1..vN oldest
// first, each with what it changed against the version before and the numbers the board's own files give for it:
// parts and vias (the board file), KiCad's DRC errors and unconnected pads (run/drc.rpt, written by bin/check) and the
// verification gate (run/out/check_summary.jsonl). Old versions' files are read from git (`git cat-file`), never
// checked out, so an old version's 3D model, renders and check pictures are served as they were committed.
//
// Cost: a commit never changes, so everything about one is computed once (three git processes) and kept on disk
// (projects/<id>/cache/versions/<sha>.json) and in memory. The list itself is re-read only when main moves: its tip is
// read from the ref files, without starting git.

import type { CoreConfig as Config } from "./paths.ts";
import { projectDir } from "./paths.ts";
import { type Artifact, type CheckRow, classifyOutput, parseChecks, sortArtifacts } from "./jobs/stages.ts";
import { git, gitBytes, gitCommand, gitDir } from "./repo.ts";

/** a full commit id (SHA-1, or SHA-256 repositories) */
export const SHA = /^[0-9a-f]{40}([0-9a-f]{24})?$/;
/** the agent's commits (runner.ts runCommitMessage) end with "Run <job id>: <status>" */
const RUN_LINE = /^Run ([a-z0-9]{6,40}): ([a-z]+)\s*$/m;
/** a restore's commit names the version it restored (src/repo.ts restore, main.ts) */
const RESTORED_LINE = /^Restored from ([0-9a-f]{40}(?:[0-9a-f]{24})?)/m;
/** what the per-commit cache file holds; a new number recomputes old files */
const FORMAT = 1;
/** board files larger than this are not read for their numbers */
const MAX_BOARD_READ = 128 * 1024 * 1024;
/** changed paths kept per version (the count is always whole) */
const MAX_CHANGES = 2000;
/** versions kept in memory (each also on disk) */
const MAX_DETAILS = 600;

export type VersionKind = "run" | "edit" | "restore" | "start" | "save" | "other";

export interface VersionNumbers {
  /** footprints on the board file (project/*.kicad_pcb) */
  parts: number | null;
  /** vias on the board file */
  vias: number | null;
  /** KiCad DRC as bin/check last ran it (run/drc.rpt, errors only): violations, unconnected pads, nets with them */
  drc: { errors: number; unconnected: number; openNets: number } | null;
  /** the verification gate (run/out/check_summary.jsonl) */
  checks: { total: number; passed: number; failed: number; warnings: number } | null;
}

export interface Version extends VersionNumbers {
  n: number;
  sha: string;
  /** author time, ms */
  at: number;
  author: string;
  by: "agent" | "user";
  kind: VersionKind;
  subject: string;
  /** the design run it came from (from the commit message) */
  job: string | null;
  status: string | null;
  /** a restore: the version whose files it brought back */
  restoreOf: { n: number | null; sha: string } | null;
  /** files changed against the version before (all files of the first version) */
  files: number;
  /** DRC and gate numbers belong to this board: the check ran after the board file last changed */
  fresh: boolean;
  /** against the version before, where both are known and differ */
  delta: { parts?: number; vias?: number; errors?: number; unconnected?: number; failed?: number };
  has: { model: boolean; top: boolean; bottom: boolean; schematic: boolean; parts3d: boolean };
}

interface Entry {
  name: string;
  mode: string;
  oid: string;
  size: number;
}

/** what one commit holds, computed once */
interface Detail {
  v: number;
  sha: string;
  changes: Array<[string, string]>;
  changed: number;
  /** files directly in run/out, in project/, and the README */
  out: Entry[];
  project: Entry[];
  readme: Entry | null;
  boardChanged: boolean;
  checkRan: boolean;
  numbers: VersionNumbers;
  checks: CheckRow[];
}

interface Raw {
  sha: string;
  parent: string | null;
  author: string;
  email: string;
  at: number;
  message: string;
}

const lists = new Map<string, { tip: string; raws: Raw[] }>();
const details = new Map<string, Detail>();
const pending = new Map<string, Promise<Detail>>();

/** the tip of main from the ref files (no git process); null before the first commit */
export async function readTip(cfg: Config, id: string): Promise<string | null> {
  const dir = gitDir(cfg, id);
  const loose = await Deno.readTextFile(`${dir}/refs/heads/main`).catch(() => null);
  if (loose !== null) return SHA.test(loose.trim()) ? loose.trim() : null;
  const packed = await Deno.readTextFile(`${dir}/packed-refs`).catch(() => "");
  const m = packed.match(/^([0-9a-f]{40}(?:[0-9a-f]{24})?) refs\/heads\/main$/m);
  return m ? m[1] : null;
}

async function rawList(cfg: Config, id: string): Promise<Raw[]> {
  const tip = await readTip(cfg, id);
  if (!tip) return [];
  const have = lists.get(id);
  if (have?.tip === tip) return have.raws;
  // commits are NUL-separated (-z); a message cannot hold a NUL
  const out = await git(cfg, id, [
    "log",
    "-z",
    "--first-parent",
    "--reverse",
    "--format=%H%n%P%n%an%n%ae%n%at%n%B",
    tip,
  ], { workTree: false });
  const raws: Raw[] = [];
  for (const rec of out.split("\0")) {
    if (!rec.trim()) continue;
    const lines = rec.split("\n");
    const [sha, parents, author, email, at] = lines;
    if (!SHA.test(sha)) continue;
    raws.push({
      sha,
      parent: parents.split(" ")[0] || null,
      author,
      email,
      at: Number(at) * 1000,
      message: lines.slice(5).join("\n").trim(),
    });
  }
  lists.set(id, { tip, raws });
  return raws;
}

/** the entries of a tree listing (`git ls-tree -z -l`): "<mode> <type> <oid> <size>\t<path>" */
function parseTree(out: string): Array<Entry & { path: string }> {
  const r: Array<Entry & { path: string }> = [];
  for (const rec of out.split("\0")) {
    const m = rec.match(/^(\d{6}) (\w+) ([0-9a-f]+) +(-|\d+)\t(.+)$/s);
    if (!m || m[2] !== "blob") continue;
    r.push({ mode: m[1], oid: m[3], size: m[4] === "-" ? 0 : Number(m[4]), path: m[5], name: m[5].split("/").pop()! });
  }
  return r;
}

/** blobs by id, through one `git cat-file --batch` */
async function readBlobs(cfg: Config, id: string, oids: string[]): Promise<Map<string, Uint8Array>> {
  const res = new Map<string, Uint8Array>();
  if (!oids.length) return res;
  const p = new Deno.Command("git", {
    ...gitCommand(cfg, id, ["cat-file", "--batch"], { workTree: false }),
    stdin: "piped",
    stdout: "piped",
    stderr: "null",
  }).spawn();
  const w = p.stdin.getWriter();
  await w.write(new TextEncoder().encode(oids.join("\n") + "\n"));
  await w.close();
  const out = new Uint8Array(await new Response(p.stdout).arrayBuffer());
  await p.status;
  let off = 0;
  const dec = new TextDecoder();
  for (const want of oids) {
    const nl = out.indexOf(10, off);
    if (nl < 0) break;
    const head = dec.decode(out.subarray(off, nl)).split(" ");
    off = nl + 1;
    if (head[1] === "missing" || head.length < 3) continue;
    const size = Number(head[2]);
    res.set(want, out.subarray(off, off + size));
    off += size + 1;
  }
  return res;
}

/** footprints and vias of a KiCad board file (top-level items; KiCad writes one per line start) */
export function boardNumbers(text: string): { parts: number; vias: number } {
  return {
    parts: (text.match(/\(footprint\s+"/g) ?? []).length,
    vias: (text.match(/\(via[\s)]/g) ?? []).length,
  };
}

/** run/drc.rpt (kicad-cli pcb drc --severity-error, bin/check): its "Found N ..." counts and the nets of the
 * unconnected items ("Pad 3 [GND] of U1 on F.Cu") */
export function drcNumbers(text: string): VersionNumbers["drc"] {
  const n = (what: RegExp) => {
    const m = text.match(what);
    return m ? Number(m[1]) : null;
  };
  const errors = n(/\*\* Found (\d+) DRC violations \*\*/);
  const unconnected = n(/\*\* Found (\d+) unconnected (?:pads|items) \*\*/);
  if (errors === null && unconnected === null) return null;
  const nets = new Set<string>();
  const sec = text.split(/\*\* Found \d+ unconnected (?:pads|items) \*\*/)[1]?.split(/\n\*\* /)[0] ?? "";
  for (const m of sec.matchAll(/\[([^\]\n]+)\] of /g)) nets.add(m[1]);
  return { errors: errors ?? 0, unconnected: unconnected ?? 0, openNets: nets.size };
}

function kindOf(subject: string): VersionKind {
  if (subject.startsWith("Design run:")) return "run";
  if (/^(Reset browser edit|Browser edit|Apply browser edit):/.test(subject)) return "edit";
  if (/^Restore v\d+/.test(subject)) return "restore";
  if (subject.startsWith("History starts here")) return "start";
  if (subject.startsWith("Save the board as it was")) return "save";
  return "other";
}

const BOARD_FILE = /^project\/[^/]+\.kicad_pcb$/;
const KICAD_FILE = /\.(kicad_pcb|kicad_sch|kicad_pro|kicad_prl|kicad_sym|kicad_mod)$/;

async function computeDetail(cfg: Config, id: string, raw: Raw): Promise<Detail> {
  const diffArgs = raw.parent
    ? ["diff-tree", "-r", "-z", "--no-renames", "--name-status", raw.parent, raw.sha]
    : ["diff-tree", "-r", "-z", "--no-renames", "--name-status", "--no-commit-id", "--root", raw.sha];
  const d = (await git(cfg, id, diffArgs, { workTree: false })).split("\0");
  const changes: Array<[string, string]> = [];
  for (let i = 0; i + 1 < d.length; i += 2) if (/^[A-Z]$/.test(d[i])) changes.push([d[i], d[i + 1]]);
  const tree = parseTree(
    await git(cfg, id, ["ls-tree", "-r", "-z", "-l", raw.sha, "--", "run/out", "project", "run/drc.rpt", "README.md"], {
      workTree: false,
    }),
  );
  const file = (mode: string) => mode === "100644" || mode === "100755";
  const out = tree.filter((e) => /^run\/out\/[^/]+$/.test(e.path) && file(e.mode)).map(strip);
  const project = tree.filter((e) => /^project\/[^/]+$/.test(e.path) && file(e.mode)).map(strip);
  const readme = tree.find((e) => e.path === "README.md" && file(e.mode)) ?? null;
  const drc = tree.find((e) => e.path === "run/drc.rpt" && file(e.mode));
  const summary = out.find((e) => e.name === "check_summary.jsonl");
  const pcb = project.find((e) => e.name === "board.kicad_pcb") ??
    project.find((e) => e.name.endsWith(".kicad_pcb"));
  const want = [drc, summary, pcb && pcb.size <= MAX_BOARD_READ ? pcb : undefined].filter((e): e is Entry => !!e);
  const blobs = await readBlobs(cfg, id, want.map((e) => e.oid));
  const text = (e: Entry | undefined) => {
    const b = e && blobs.get(e.oid);
    return b ? new TextDecoder().decode(b) : null;
  };
  const pcbText = text(pcb);
  const bn = pcbText !== null ? boardNumbers(pcbText) : null;
  const drcText = text(drc);
  const checks = parseChecks(text(summary) ?? "");
  return {
    v: FORMAT,
    sha: raw.sha,
    changes: changes.slice(0, MAX_CHANGES),
    changed: changes.length,
    out,
    project,
    readme: readme ? strip(readme) : null,
    boardChanged: changes.some(([, p]) => BOARD_FILE.test(p)),
    checkRan: changes.some(([, p]) => p === "run/drc.rpt" || p === "run/out/check_summary.jsonl"),
    numbers: {
      parts: bn?.parts ?? null,
      vias: bn?.vias ?? null,
      drc: drcText !== null ? drcNumbers(drcText) : null,
      checks: checks.length
        ? {
          total: checks.length,
          passed: checks.filter((c) => c.ok).length,
          failed: checks.filter((c) => !c.ok).length,
          warnings: checks.filter((c) => c.warn).length,
        }
        : null,
    },
    checks,
  };
}

function strip(e: Entry & { path?: string }): Entry {
  return { name: e.name, mode: e.mode, oid: e.oid, size: e.size };
}

function cacheFile(cfg: Config, id: string, sha: string) {
  return `${projectDir(cfg, id)}/cache/versions/${sha}.json`;
}

async function detail(cfg: Config, id: string, raw: Raw): Promise<Detail> {
  const key = `${id}/${raw.sha}`;
  const have = details.get(key);
  if (have) return have;
  const inflight = pending.get(key);
  if (inflight) return inflight;
  const p = (async () => {
    try {
      const d = JSON.parse(await Deno.readTextFile(cacheFile(cfg, id, raw.sha))) as Detail;
      if (d.v === FORMAT && d.sha === raw.sha) return d;
    } catch { /* not cached yet */ }
    const d = await computeDetail(cfg, id, raw);
    await Deno.mkdir(`${projectDir(cfg, id)}/cache/versions`, { recursive: true });
    const tmp = `${cacheFile(cfg, id, raw.sha)}.${crypto.randomUUID()}.tmp`;
    await Deno.writeTextFile(tmp, JSON.stringify(d));
    await Deno.rename(tmp, cacheFile(cfg, id, raw.sha));
    return d;
  })();
  pending.set(key, p);
  try {
    const d = await p;
    if (details.size >= MAX_DETAILS) details.delete(details.keys().next().value!);
    details.set(key, d);
    return d;
  } finally {
    pending.delete(key);
  }
}

/** the board's versions, oldest first ([] before the first commit) */
export async function listVersions(cfg: Config, id: string): Promise<Version[]> {
  const raws = await rawList(cfg, id);
  const ds: Detail[] = [];
  for (const r of raws) ds.push(await detail(cfg, id, r));
  const n = new Map(raws.map((r, i) => [r.sha, i + 1]));
  const out: Version[] = [];
  // the DRC report and the gate describe the board as bin/check last saw it: fresh while the board file has not
  // changed in a later version than the check ran in
  let lastBoard = -1;
  let lastCheck = -1;
  raws.forEach((r, i) => {
    const d = ds[i];
    if (d.boardChanged) lastBoard = i;
    if (d.checkRan) lastCheck = i;
    const subject = r.message.split("\n")[0];
    const run = r.message.match(RUN_LINE);
    const rest = r.message.match(RESTORED_LINE);
    const prev = i > 0 ? out[i - 1] : null;
    const x = d.numbers;
    const delta: Version["delta"] = {};
    const diff = (a: number | null | undefined, b: number | null | undefined) =>
      a !== null && a !== undefined && b !== null && b !== undefined && a !== b ? a - b : undefined;
    if (prev) {
      delta.parts = diff(x.parts, prev.parts);
      delta.vias = diff(x.vias, prev.vias);
      if (d.checkRan) {
        delta.errors = diff(x.drc?.errors, prev.drc?.errors);
        delta.unconnected = diff(x.drc?.unconnected, prev.drc?.unconnected);
        delta.failed = diff(x.checks?.failed, prev.checks?.failed);
      }
      for (const k of Object.keys(delta) as Array<keyof Version["delta"]>) if (delta[k] === undefined) delete delta[k];
    }
    const has = (name: string) => d.out.some((e) => e.name === name);
    out.push({
      n: i + 1,
      sha: r.sha,
      at: r.at,
      author: r.author,
      by: r.email === "agent@faezor.ai" ? "agent" : "user",
      kind: kindOf(subject),
      subject,
      job: run ? run[1] : null,
      status: run ? run[2] : null,
      restoreOf: rest ? { n: n.get(rest[1]) ?? null, sha: rest[1] } : null,
      files: d.changed,
      ...x,
      fresh: (x.drc !== null || x.checks !== null) && lastCheck >= lastBoard,
      delta,
      has: {
        model: has("board.glb"),
        top: has("render_top.png"),
        bottom: has("render_bottom.png"),
        schematic: has("schematic.pdf"),
        parts3d: has("parts3d.json"),
      },
    });
  });
  return out;
}

/** one version as the board pane shows it: its outputs (paths, labels, sizes), checks and KiCad files */
export async function versionView(cfg: Config, id: string, sha: string): Promise<
  {
    version: Version;
    artifacts: Array<Artifact & { oid: string }>;
    checks: CheckRow[];
    kicad: string[];
    changes: Array<[string, string]>;
  } | null
> {
  const all = await listVersions(cfg, id);
  const version = all.find((v) => v.sha === sha);
  if (!version) return null;
  const d = await detail(cfg, id, (await rawList(cfg, id))[version.n - 1]);
  const artifacts: Array<Artifact & { oid: string }> = [];
  for (const e of d.out) {
    const k = classifyOutput(e.name);
    if (k) {
      artifacts.push({ path: `run/out/${e.name}`, label: k.label, kind: k.kind, size: e.size, mtime: 0, oid: e.oid });
    }
  }
  return {
    version,
    artifacts: sortArtifacts(artifacts),
    checks: d.checks,
    kicad: d.project.filter((e) => KICAD_FILE.test(e.name)).map((e) => `project/${e.name}`).sort(),
    changes: d.changes,
  };
}

/** a path a version's file may be read under: run/out/<file>, project/<file>, README.md - clean, relative, one level */
export function versionPath(rel: string): { dir: "run/out" | "project" | "" | "tree"; name: string } | null {
  if (rel.includes("\0") || rel.includes("\\")) return null;
  const m = rel.match(/^(run\/out|project)\/([^/]+)$/);
  if (m && m[2] !== "." && m[2] !== "..") return { dir: m[1] as "run/out" | "project", name: m[2] };
  if (rel === "README.md") return { dir: "", name: rel };
  // the CAD and Firmware products' files (src/products/): the case's outputs and code, the firmware's folder
  if (PRODUCT_PATH.test(rel) && !rel.split("/").some((x) => x === "." || x === "..")) return { dir: "tree", name: rel };
  return null;
}
const PRODUCT_PATH = new RegExp(
  "^case/out/([a-z][a-z0-9_-]{0,31}\\.(step|stl|3mf|glb)|manifest\\.json|checks\\.json)$" +
    "|^case/[\\w.-]{1,80}\\.(py|ya?ml|json|md)$|^firmware/([\\w.+-]{1,100}/){0,5}[\\w.+-]{1,100}$",
);

/** the files of a version below `prefix` (case/, firmware/): path (from the board's root), size, blob id */
export async function versionTree(
  cfg: Config,
  id: string,
  sha: string,
  prefix: string,
): Promise<Array<{ path: string; size: number; oid: string }>> {
  if (!SHA.test(sha) || !(await isVersion(cfg, id, sha))) return [];
  const out = await git(cfg, id, ["ls-tree", "-r", "-z", "-l", sha, "--", prefix], { workTree: false }).catch(() => "");
  return parseTree(out).filter((e) => e.path.startsWith(prefix)).slice(0, 2000).map((e) => ({
    path: e.path,
    size: e.size,
    oid: e.oid,
  }));
}

/** the blob of a version's file (only versions of main, only paths versionPath allows), or null */
export async function versionFile(
  cfg: Config,
  id: string,
  sha: string,
  rel: string,
): Promise<Entry | null> {
  const p = versionPath(rel);
  if (!SHA.test(sha) || !p) return null;
  const raws = await rawList(cfg, id);
  const raw = raws.find((r) => r.sha === sha);
  if (!raw) return null;
  if (p.dir === "tree") {
    const out = await git(cfg, id, ["ls-tree", "-z", "-l", sha, "--", rel], { workTree: false }).catch(() => "");
    const e = parseTree(out).find((x) => x.path === rel);
    return e ? strip(e) : null;
  }
  const d = await detail(cfg, id, raw);
  const list = p.dir === "run/out" ? d.out : p.dir === "project" ? d.project : d.readme ? [d.readme] : [];
  return list.find((e) => e.name === p.name) ?? null;
}

/** a blob's bytes as a stream (git cat-file in the background; the process ends with the stream) */
export function blobStream(cfg: Config, id: string, oid: string): ReadableStream<Uint8Array> {
  const p = new Deno.Command("git", {
    ...gitCommand(cfg, id, ["cat-file", "blob", oid], { workTree: false }),
    stdout: "piped",
    stderr: "null",
  }).spawn();
  p.status.catch(() => {});
  return p.stdout;
}

/** a blob's bytes */
export function blobBytes(cfg: Config, id: string, oid: string): Promise<Uint8Array> {
  return gitBytes(cfg, id, ["cat-file", "blob", oid], { workTree: false });
}

/** whether `sha` is a version of the board (a commit of main) */
export async function isVersion(cfg: Config, id: string, sha: string): Promise<boolean> {
  return SHA.test(sha) && (await rawList(cfg, id)).some((r) => r.sha === sha);
}

/** files that differ between two versions: [status, path] from the first to the second */
export async function versionDiff(
  cfg: Config,
  id: string,
  a: string,
  b: string,
): Promise<{ changes: Array<[string, string]>; total: number }> {
  const d = (await git(cfg, id, ["diff-tree", "-r", "-z", "--no-renames", "--name-status", a, b], {
    workTree: false,
  })).split("\0");
  const changes: Array<[string, string]> = [];
  for (let i = 0; i + 1 < d.length; i += 2) if (/^[A-Z]$/.test(d[i])) changes.push([d[i], d[i + 1]]);
  return { changes: changes.slice(0, 3000), total: changes.length };
}

/** the files of a version's zip download (like the board's own: outputs + KiCad files + README, or the KiCad files) */
export async function versionZipFiles(
  cfg: Config,
  id: string,
  sha: string,
  kind: "outputs" | "kicad",
): Promise<Array<{ name: string; entry: Entry }>> {
  const raw = (await rawList(cfg, id)).find((r) => r.sha === sha);
  if (!raw) return [];
  const d = await detail(cfg, id, raw);
  const kicad = d.project.filter((e) => KICAD_FILE.test(e.name)).sort((a, b) => a.name.localeCompare(b.name));
  if (kind === "kicad") return kicad.map((e) => ({ name: e.name, entry: e }));
  // as the board's own outputs zip (main.ts zipOf): every known output
  const outs = d.out.filter((e) => classifyOutput(e.name));
  return [
    ...outs.map((e) => ({ name: e.name, entry: e })),
    ...kicad.map((e) => ({ name: `kicad/${e.name}`, entry: e })),
    ...(d.readme ? [{ name: "README.md", entry: d.readme }] : []),
  ];
}
