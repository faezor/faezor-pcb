// A project's version history: a git repository whose work tree is the board folder. The web app is the only
// writer: it commits after every design run (author faezor) and after every save or reset in the browser editor
// (author: the user, only edits/), always on main. Users read it by cloning (read-only: dumb HTTP with a secret URL,
// or SSH with a forced read-only command) or as a zip.
//
// The git directory lives NEXT to the board (projects/<id>/repo.git), never inside it: the board folder belongs to the
// design agent's container, and a .git there would let it plant hooks or config that git runs on this host. For the
// same reason every git call here runs with no system / global config, no hooks, no fsmonitor, and the board walk
// below keeps nested repositories (anything with a .git) and huge files out of the index.

import { boardDir, projectDir } from "./paths.ts";
import type { CoreConfig as Config } from "./paths.ts";
import { ensureDirIn, realBoard } from "./boardfs.ts";

export const GIT_AUTHOR_FAEZOR = { name: "faezor", email: "agent@faezor.ai" };
/** what runs after each new version (in the background, never failing the commit): faezor.ai pushes a board linked to
 * GitHub (src/github.ts registers itself) */
export const afterCommitHooks: Array<(cfg: Config, id: string) => void> = [];
/** files larger than this stay out of the history (3D models, caches); they are still in the board folder */
export const MAX_TRACKED_FILE = 50 * 1024 * 1024;

/** what never goes into a board's history (besides huge files and nested repositories, found per commit) */
export const EXCLUDE = [
  "*.lck",
  "_autosave*",
  "*-backups/",
  "fp-info-cache",
  "~*",
  ".history/",
  "__pycache__/",
  "*.pyc",
  "node_modules/",
  "target/",
  // the live view's step logs of placement / routing runs (src/jobs/live.ts): a replay aid, not part of the design
  "/run/live/",
  // the CAD expert editor's live preview stamp (casekit watch), and the firmware editor's local build folder
  "/case/out/preview.json",
  "/firmware/build/",
  // the Thermal tab's copper grid and its model (tools/thermal_grid.sh): several MB, remade from the board in a second
  "/run/out/thermal_grid.bin",
  "/run/state/model_thermal.json",
];

export interface Author {
  name: string;
  email: string;
}

export interface Commit {
  sha: string;
  author: string;
  at: number;
  subject: string;
}

export function gitDir(cfg: Config, id: string) {
  return `${projectDir(cfg, id)}/repo.git`;
}

const chains = new Map<string, Promise<unknown>>();
/** one git operation per project at a time (commits, clones, restores; a run waits for it before it starts) */
export function serial<T>(id: string, fn: () => Promise<T>): Promise<T> {
  const prev = chains.get(id) ?? Promise.resolve();
  const next = prev.catch(() => {}).then(fn);
  chains.set(id, next);
  return next;
}

export interface GitOpts {
  env?: Record<string, string>;
  workTree?: boolean;
  gitDir?: boolean;
}

/** the environment and leading options of every git call: no system / global config, no hooks, no fsmonitor */
export function gitCommand(cfg: Config, id: string, args: string[], opts: GitOpts = {}) {
  const env: Record<string, string> = {
    PATH: Deno.env.get("PATH") ?? "/usr/bin:/bin",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    HOME: "/nonexistent",
    GIT_TERMINAL_PROMPT: "0",
    LC_ALL: "C",
    ...opts.env,
  };
  if (opts.gitDir !== false) env.GIT_DIR = gitDir(cfg, id);
  if (opts.workTree !== false && opts.gitDir !== false) env.GIT_WORK_TREE = boardDir(cfg, id);
  return {
    args: [
      "-c",
      "core.hooksPath=/dev/null",
      "-c",
      "core.fsmonitor=false",
      "-c",
      "core.untrackedCache=false",
      "-c",
      "core.symlinks=true",
      "-c",
      "core.quotePath=false",
      ...args,
    ],
    env,
    clearEnv: true,
  };
}

export async function git(cfg: Config, id: string, args: string[], opts: GitOpts = {}): Promise<string> {
  return new TextDecoder().decode(await gitBytes(cfg, id, args, opts));
}

export async function gitBytes(cfg: Config, id: string, args: string[], opts: GitOpts = {}): Promise<Uint8Array> {
  const out = await new Deno.Command("git", { ...gitCommand(cfg, id, args, opts), stdout: "piped", stderr: "piped" })
    .output();
  if (!out.success) {
    throw new Error(`git ${args[0]}: ${new TextDecoder().decode(out.stderr).trim().slice(0, 500)}`);
  }
  return out.stdout;
}

async function exists(p: string) {
  return await Deno.lstat(p).then(() => true, () => false);
}

async function ensure(cfg: Config, id: string) {
  const dir = gitDir(cfg, id);
  if (await exists(`${dir}/HEAD`)) return;
  await Deno.mkdir(boardDir(cfg, id), { recursive: true });
  await git(cfg, id, ["init", "-q", "-b", "main"]);
  // the work tree comes from GIT_WORK_TREE on every call; the repository itself is served as a bare one
  await git(cfg, id, ["config", "core.bare", "false"]);
  await git(cfg, id, ["config", "gc.auto", "256"]);
  await git(cfg, id, ["update-server-info"]);
}

/** paths (relative to the board, with a trailing / for folders) that must not be committed this time */
async function walkExcludes(board: string): Promise<string[]> {
  const out: string[] = [];
  const walk = async (rel: string, depth: number) => {
    if (depth > 24) return;
    let entries: Deno.DirEntry[] = [];
    try {
      entries = [...Deno.readDirSync(rel ? `${board}/${rel}` : board)];
    } catch {
      return;
    }
    if (rel && entries.some((e) => e.name === ".git")) {
      // a nested repository: git would record it as a submodule and read its refs
      out.push(`/${rel}/`);
      return;
    }
    for (const e of entries) {
      const r = rel ? `${rel}/${e.name}` : e.name;
      if (e.isSymlink) continue;
      if (e.isDirectory) await walk(r, depth + 1);
      else if (e.isFile) {
        const st = await Deno.lstat(`${board}/${r}`).catch(() => null);
        if (st && st.size > MAX_TRACKED_FILE) out.push(`/${r}`);
      }
    }
  };
  await walk("", 0);
  return out.map((p) => p.replace(/([*?[\\])/g, "\\$1"));
}

/**
 * commit the board (or only `paths` in it) as `author`; null when nothing changed. Committer is always faezor: the web
 * app wrote the commit.
 */
export function commit(
  cfg: Config,
  id: string,
  author: Author,
  message: string,
  paths: string[] = ["."],
  /** paths under `paths` that stay out of this commit (the expert editor's save: the code, not case/out) */
  exclude: string[] = [],
): Promise<string | null> {
  return serial(id, async () => {
    await ensure(cfg, id);
    const hasHead = await git(cfg, id, ["rev-parse", "-q", "--verify", "HEAD"]).then(() => true, () => false);
    // a board older than its history: its first version is the whole board, so a user's first commit (edits/ only)
    // does not start the history without the agent's files
    if (!hasHead && !(paths.length === 1 && paths[0] === ".")) {
      await commitPaths(cfg, id, GIT_AUTHOR_FAEZOR, "History starts here: the board as it was", [
        ":(literal).",
        ...paths.map((p) => `:(exclude,literal)${p}`),
      ], false);
    }
    const sha = await commitPaths(
      cfg,
      id,
      author,
      message,
      [...paths.map((p) => `:(literal)${p}`), ...exclude.map((p) => `:(exclude,literal)${p}`)],
      hasHead,
    );
    if (sha) {
      for (const hook of afterCommitHooks) {
        try {
          hook(cfg, id);
        } catch { /* a hook never fails the commit */ }
      }
    }
    return sha;
  });
}

async function commitPaths(
  cfg: Config,
  id: string,
  author: Author,
  message: string,
  pathspecs: string[],
  hadHead: boolean,
): Promise<string | null> {
  const board = boardDir(cfg, id);
  await Deno.mkdir(`${gitDir(cfg, id)}/info`, { recursive: true });
  await Deno.writeTextFile(
    `${gitDir(cfg, id)}/info/exclude`,
    [...EXCLUDE, ".git", ...(await walkExcludes(board))].join("\n") + "\n",
  );
  // paths that do not exist (yet, or any more) are fine: -A records deletions, a missing pathspec is ignored
  await git(cfg, id, ["add", "-A", "--ignore-errors", "--", ...pathspecs])
    .catch((e) => {
      if (!/did not match any files/.test(String(e))) throw e;
    });
  const staged = await git(cfg, id, ["diff", "--cached", "--name-only", "-z"]);
  const hasHead = hadHead || await git(cfg, id, ["rev-parse", "-q", "--verify", "HEAD"]).then(() => true, () => false);
  if (!staged && hasHead) return null;
  const msgFile = `${gitDir(cfg, id)}/WEB_COMMIT_MSG`;
  await Deno.writeTextFile(msgFile, (message.trim().replace(/\r/g, "") || "Update") + "\n");
  await git(cfg, id, ["commit", "-q", "--allow-empty", "--no-verify", "-F", msgFile], {
    env: {
      GIT_AUTHOR_NAME: author.name,
      GIT_AUTHOR_EMAIL: author.email,
      GIT_COMMITTER_NAME: GIT_AUTHOR_FAEZOR.name,
      GIT_COMMITTER_EMAIL: GIT_AUTHOR_FAEZOR.email,
    },
  });
  await git(cfg, id, ["gc", "--auto", "-q"]).catch(() => {});
  // the dumb HTTP protocol reads info/refs and objects/info/packs
  await git(cfg, id, ["update-server-info"]);
  return (await git(cfg, id, ["rev-parse", "HEAD"])).trim();
}

/** the newest commits, newest first ([] before the first commit) */
export async function history(cfg: Config, id: string, max = 20): Promise<{ total: number; commits: Commit[] }> {
  if (!(await exists(`${gitDir(cfg, id)}/HEAD`))) return { total: 0, commits: [] };
  const hasHead = await git(cfg, id, ["rev-parse", "-q", "--verify", "HEAD"], { workTree: false })
    .then(() => true, () => false);
  if (!hasHead) return { total: 0, commits: [] };
  const total = Number((await git(cfg, id, ["rev-list", "--count", "HEAD"], { workTree: false })).trim()) || 0;
  const log = await git(cfg, id, ["log", `-n${max}`, "--format=%H%x1f%an%x1f%at%x1f%s%x1e"], { workTree: false });
  const commits = log.split("\x1e").map((l) => l.trim()).filter(Boolean).map((l) => {
    const [sha, author, at, subject] = l.split("\x1f");
    return { sha, author, at: Number(at) * 1000, subject };
  });
  return { total, commits };
}

/** a fresh clone of the history (work tree + .git, no remote) in a new temp folder; the caller removes it */
export function cloneToTemp(
  cfg: Config,
  id: string,
  name: string,
): Promise<{ tmp: string; dir: string; head: string }> {
  return serial(id, async () => {
    const head = (await git(cfg, id, ["rev-parse", "HEAD"], { workTree: false })).trim();
    // inside the data folder: the production service may write nowhere else
    await Deno.mkdir(`${cfg.dataDir}/tmp`, { recursive: true });
    const tmp = await Deno.makeTempDir({ dir: `${cfg.dataDir}/tmp`, prefix: "clone-" });
    const dir = `${tmp}/${name}`;
    await git(cfg, id, ["clone", "-q", "--no-hardlinks", gitDir(cfg, id), dir], { gitDir: false }).catch(async (e) => {
      await Deno.remove(tmp, { recursive: true }).catch(() => {});
      throw e;
    });
    return { tmp, dir, head };
  }).then(async (r) => {
    // the clone's remote would point at a path on this server
    const cmd = new Deno.Command("git", {
      args: ["-C", r.dir, "remote", "remove", "origin"],
      env: { PATH: Deno.env.get("PATH") ?? "/usr/bin:/bin", GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null" },
      clearEnv: true,
      stdout: "null",
      stderr: "null",
    });
    await cmd.output();
    return r;
  });
}

/**
 * the file of the repository a dumb-HTTP client asks for (relative to repo.git), or null: only what a clone needs,
 * nothing else of the git directory (config, info/exclude, the index)
 */
export function dumbHttpPath(rel: string): string | null {
  if (rel === "HEAD" || rel === "info/refs" || rel === "objects/info/packs") return rel;
  if (/^objects\/[0-9a-f]{2}\/[0-9a-f]{38,62}$/.test(rel)) return rel;
  if (/^objects\/pack\/pack-[0-9a-f]{40,64}\.(pack|idx)$/.test(rel)) return rel;
  return null;
}

// ---------- EXCLUDE as a matcher (restores never write or delete what the history leaves out)

const globRe = (g: string) =>
  new RegExp("^" + g.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]") + "$");
const EXCLUDE_RULES = EXCLUDE.map((p) => {
  const anchored = p.startsWith("/");
  const dir = p.endsWith("/");
  const body = p.replace(/^\//, "").replace(/\/$/, "");
  return { anchored, dir, re: anchored ? null : globRe(body), prefix: anchored ? `${body}/` : "" };
});

/** whether a board path (relative, "/"-separated) falls under EXCLUDE, the way git reads those patterns: a pattern
 * without a slash matches any name in the path (with a trailing slash: only folders), a leading slash anchors it at
 * the board's root */
export function excluded(path: string): boolean {
  const parts = path.split("/");
  for (const r of EXCLUDE_RULES) {
    if (r.anchored) {
      if (path.startsWith(r.prefix) || (r.dir ? false : path === r.prefix.slice(0, -1))) return true;
      continue;
    }
    // folders: every part but the last; files and folders: every part
    const names = r.dir ? parts.slice(0, -1) : parts;
    if (names.some((n) => r.re!.test(n))) return true;
  }
  return false;
}

// ---------- restore: an old version's files as a new version

export class RestoreError extends Error {
  constructor(message: string, readonly code: "same" | "unknown" | "board") {
    super(message);
  }
}

export interface Restored {
  /** the new version */
  sha: string;
  /** a version saved first because the board had changes no version held yet (normally null) */
  saved: string | null;
  /** paths of the old version that were not written (symlinks, paths under EXCLUDE) */
  skipped: string[];
}

/** a regular file or symlink inside the board, removed without following any link; empty folders above it go too */
async function removeIn(root: string, rel: string) {
  const parts = rel.split("/");
  if (parts.some((p) => !p || p === "." || p === "..")) return;
  // the folders on the way must be real folders inside the board (no links)
  let dir = root;
  for (const p of parts.slice(0, -1)) {
    dir = `${dir}/${p}`;
    const st = await Deno.lstat(dir).catch(() => null);
    if (!st?.isDirectory) return;
  }
  const f = `${dir}/${parts[parts.length - 1]}`;
  const st = await Deno.lstat(f).catch(() => null);
  if (st && (st.isFile || st.isSymlink)) await Deno.remove(f);
  for (let i = parts.length - 1; i > 0; i--) {
    if (!(await Deno.remove(`${root}/${parts.slice(0, i).join("/")}`).then(() => true, () => false))) break;
  }
}

/** board/rel with `data`: a new file renamed over the old one (a rename replaces a link, never writes through it) */
async function writeIn(board: string, rel: string, data: Uint8Array, exec: boolean) {
  const i = rel.lastIndexOf("/");
  const dir = await ensureDirIn(board, i < 0 ? "" : rel.slice(0, i));
  if (!dir) {
    throw new RestoreError(`The board folder has a file or link where this version has a folder: ${rel}`, "board");
  }
  const name = rel.slice(i + 1);
  const st = await Deno.lstat(`${dir}/${name}`).catch(() => null);
  if (st?.isDirectory) {
    throw new RestoreError(`The board folder has a folder where this version has a file: ${rel}`, "board");
  }
  const tmp = `${dir}/.restore-${crypto.randomUUID()}.tmp`;
  await Deno.writeFile(tmp, data, { createNew: true, mode: exec ? 0o755 : 0o644 });
  if (exec) await Deno.chmod(tmp, 0o755);
  await Deno.rename(tmp, `${dir}/${name}`);
}

/** make the board's files those of `to`, given that they are those of `from` now: only the paths the two differ in
 * (`git diff-tree`, ":<mode> <mode> <oid> <oid> <S>\0path\0"), deletions first (a file of `from` may stand where
 * `to` has a folder). Returns the paths left out: under EXCLUDE (never touched), links and submodules (not
 * recreated) */
async function applyTree(cfg: Config, id: string, board: string, root: string, from: string, to: string) {
  const raw = await git(cfg, id, ["diff-tree", "-r", "-z", "--no-renames", from, to]);
  const f = raw.split("\0");
  const changes: Array<{ mode: string; oid: string; status: string; path: string }> = [];
  for (let i = 0; i + 1 < f.length; i += 2) {
    const m = f[i].match(/^:(\d{6}) (\d{6}) ([0-9a-f]+) ([0-9a-f]+) ([A-Z])/);
    if (m) changes.push({ mode: m[2], oid: m[4], status: m[5], path: f[i + 1] });
  }
  const skipped: string[] = [];
  for (const c of changes) {
    if (excluded(c.path)) {
      skipped.push(c.path);
      continue;
    }
    if (c.status === "D" || c.status === "T" || c.mode === "120000" || c.mode === "160000") {
      await removeIn(root, c.path);
    }
  }
  for (const c of changes) {
    if (c.status === "D" || excluded(c.path)) continue;
    if (c.mode !== "100644" && c.mode !== "100755") {
      skipped.push(c.path);
      continue;
    }
    await writeIn(board, c.path, await gitBytes(cfg, id, ["cat-file", "blob", c.oid]), c.mode === "100755");
  }
  return skipped;
}

/**
 * Restore: the board's files become those of `target` (a commit of main) and that is committed as a new version by
 * `author`. Nothing is lost: the versions in between stay in the history, and changes the board had that no version
 * held yet are saved as a version of their own first. Paths under EXCLUDE (run/live/, lock files, ...) are neither
 * written nor deleted; links in the old version are not recreated. Inside the project's git lock, `guard` runs before
 * anything changes (the caller refuses there while a run is going) and `done` after the commit (a design run starts
 * only after both). Only the files that differ from the newest version are touched.
 */
export function restore(
  cfg: Config,
  id: string,
  target: string,
  author: Author,
  message: string,
  hooks: { guard?: () => Promise<void>; done?: (r: Restored) => Promise<void> } = {},
): Promise<Restored> {
  return serial(id, async () => {
    if (!/^[0-9a-f]{40}([0-9a-f]{24})?$/.test(target)) throw new RestoreError("No such version.", "unknown");
    await ensure(cfg, id);
    await hooks.guard?.();
    const tree = (rev: string) => git(cfg, id, ["rev-parse", "-q", "--verify", `${rev}^{tree}`]).then((s) => s.trim());
    const targetTree = await tree(target).catch(() => "");
    if (!targetTree) throw new RestoreError("No such version.", "unknown");
    // whatever the board holds that no version has yet: a version first, so the restore cannot lose it
    const saved = await commitPaths(
      cfg,
      id,
      GIT_AUTHOR_FAEZOR,
      "Save the board as it was before a restore",
      [":(literal)."],
      true,
    );
    if ((await tree("HEAD")) === targetTree) throw new RestoreError("The board already has these files.", "same");
    const board = boardDir(cfg, id);
    const root = await realBoard(board);
    if (!root) throw new RestoreError("The board folder is missing.", "board");
    let skipped: string[];
    try {
      skipped = await applyTree(cfg, id, board, root, "HEAD", target);
    } catch (e) {
      // half written: back to the newest version's files (it holds everything the board had), then refuse
      await applyTree(cfg, id, board, root, target, "HEAD").catch(() => {});
      throw e;
    }
    const sha = await commitPaths(cfg, id, author, message, [":(literal)."], true);
    if (!sha) throw new RestoreError("The board already has these files.", "same");
    const r = { sha, saved, skipped };
    // still inside the lock: a run that waits for it finds what `done` records (the note for its request)
    await hooks.done?.(r);
    return r;
  });
}
