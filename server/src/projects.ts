// The projects of this installation: one board folder each (BOARDS_DIR/<id>, a plain KiCad project the user's agent
// works in), with its state next to it (DATA_DIR/projects/<id>/: project.json and the version history repo.git). One local user, no accounts: whoever can reach the server owns every project.
//
// A board folder that appears without state (copied in by hand, an example) is adopted on the next listing: it gets its
// state and a first version.

import { boardDir, projectDir } from "../../web/src/paths.ts";
import type { Config } from "./config.ts";
import { commit, GIT_AUTHOR_FAEZOR } from "../../web/src/repo.ts";
import { detectStage, readProjectMeta } from "../../web/src/jobs/stages.ts";
import { HttpError, slugify } from "../../web/src/util.ts";

export interface Project {
  id: string;
  /** the board folder's name: the id (the board is `boards/<slug>` for the workbench's tools) */
  slug: string;
  title: string;
  summary: string;
  createdAt: number;
  updatedAt: number;
  /** the furthest design stage the board's files show (src/jobs/stages.ts) */
  stage: number;
}

/** a board folder's name: letters, digits and dashes, starting with a letter or digit */
export const ID = /^[a-z0-9][a-z0-9-]{0,62}$/;

export class Projects {
  private chains = new Map<string, Promise<unknown>>();

  constructor(private cfg: Config) {}

  private file(id: string) {
    return `${projectDir(this.cfg, id)}/project.json`;
  }

  /** one change per project at a time */
  private serial<T>(id: string, fn: () => Promise<T>): Promise<T> {
    const prev = this.chains.get(id) ?? Promise.resolve();
    const next = prev.catch(() => {}).then(fn);
    this.chains.set(id, next);
    return next;
  }

  async get(id: string): Promise<Project | null> {
    if (!ID.test(id) || !(await isDir(boardDir(this.cfg, id)))) return null;
    try {
      return JSON.parse(await Deno.readTextFile(this.file(id))) as Project;
    } catch {
      return await this.adopt(id);
    }
  }

  async need(id: string): Promise<Project> {
    const p = await this.get(id);
    if (!p) throw new HttpError(404, `No project "${id}". list_projects shows them.`);
    return p;
  }

  private async write(p: Project) {
    await Deno.mkdir(projectDir(this.cfg, p.id), { recursive: true });
    const tmp = `${this.file(p.id)}.${crypto.randomUUID()}.tmp`;
    await Deno.writeTextFile(tmp, JSON.stringify(p, null, 2) + "\n");
    await Deno.rename(tmp, this.file(p.id));
  }

  update(id: string, fn: (p: Project) => void | Promise<void>): Promise<Project> {
    return this.serial(id, async () => {
      const p = await this.need(id);
      await fn(p);
      p.updatedAt = Date.now();
      await this.write(p);
      return p;
    });
  }

  /** a board folder without state: its state now, and its files as the first version */
  private async adopt(id: string): Promise<Project | null> {
    const board = boardDir(this.cfg, id);
    const st = await Deno.stat(board).catch(() => null);
    if (!st?.isDirectory) return null;
    return await this.serial(id, async () => {
      const again = await Deno.readTextFile(this.file(id)).then((t) => JSON.parse(t) as Project, () => null);
      if (again) return again;
      const meta = await readProjectMeta(board);
      const now = Date.now();
      const p: Project = {
        id,
        slug: id,
        title: meta.title || id,
        summary: meta.summary ?? "",
        createdAt: st.birthtime?.getTime() ?? now,
        updatedAt: now,
        stage: await detectStage(board),
      };
      await this.write(p);
      await commit(this.cfg, id, GIT_AUTHOR_FAEZOR, "History starts here: the board as it was found").catch((e) =>
        console.error(`[projects] ${id}: first version: ${e}`)
      );
      return p;
    });
  }

  /** the workbench's example boards (examples/) as projects of a fresh installation: each one copied into the boards
   * folder once - an example the user deleted stays deleted, an example a newer version brings arrives (the names
   * already handed out are kept in DATA_DIR/examples-seeded.json) */
  async seedExamples(examplesDir: string): Promise<string[]> {
    const marker = `${this.cfg.dataDir}/examples-seeded.json`;
    const done = new Set<string>(await Deno.readTextFile(marker).then((t) => JSON.parse(t), () => []));
    const added: string[] = [];
    let names: string[] = [];
    try {
      for await (const e of Deno.readDir(examplesDir)) if (e.isDirectory && ID.test(e.name)) names.push(e.name);
    } catch {
      return added;
    }
    names = names.sort();
    await Deno.mkdir(this.cfg.boardsDir, { recursive: true });
    for (const name of names) {
      if (done.has(name)) continue;
      const to = boardDir(this.cfg, name);
      if (!(await Deno.stat(to).then(() => true, () => false))) {
        await copyTree(`${examplesDir}/${name}`, to);
        added.push(name);
      }
      done.add(name);
    }
    await Deno.mkdir(this.cfg.dataDir, { recursive: true });
    await Deno.writeTextFile(marker, JSON.stringify([...done].sort()) + "\n");
    // their state and first version now (the list adopts them anyway; this makes the first listing quick)
    for (const name of added) await this.get(name).catch(() => null);
    return added;
  }

  /** every project: the board folders, newest activity first */
  async list(): Promise<Project[]> {
    const out: Project[] = [];
    await Deno.mkdir(this.cfg.boardsDir, { recursive: true });
    for await (const e of Deno.readDir(this.cfg.boardsDir)) {
      // a board folder, not the workbench's own (an older version kept its download cache in boards/cache)
      if (!e.isDirectory || !ID.test(e.name) || e.name === "cache") continue;
      const p = await this.get(e.name).catch(() => null);
      if (p) out.push(p);
    }
    return out.sort((a, b) => b.updatedAt - a.updatedAt);
  }

  /** a new project: its board folder (README.md with the request, project.json with the title) and its first version */
  async create(title: string, request = ""): Promise<Project> {
    title = title.trim().replace(/\s+/g, " ").slice(0, 120);
    if (!title) throw new HttpError(400, "A project needs a name.");
    const slug = slugify(title, 40) || "board";
    const base = slug === "cache" ? "cache-board" : slug;
    let id = base;
    // (a deleted board's history stays in DATA_DIR: its name is not given out again)
    const taken = async (x: string) => await isDir(boardDir(this.cfg, x)) || await isDir(projectDir(this.cfg, x));
    for (let i = 2; await taken(id); i++) id = `${base}-${i}`;
    const board = boardDir(this.cfg, id);
    await Deno.mkdir(board, { recursive: true });
    const summary = request.trim().split("\n")[0].slice(0, 300);
    await Deno.writeTextFile(`${board}/project.json`, JSON.stringify({ title, summary }, null, 2) + "\n");
    await Deno.writeTextFile(
      `${board}/README.md`,
      `# ${title}\n\n${request.trim() ? `## Request\n\n${request.trim()}\n` : ""}`,
    );
    const now = Date.now();
    const p: Project = {
      id,
      slug: id,
      title,
      summary,
      createdAt: now,
      updatedAt: now,
      stage: 0,
    };
    await this.serial(id, () => this.write(p));
    await commit(this.cfg, id, GIT_AUTHOR_FAEZOR, `History starts here: ${title}`);
    return p;
  }

  /** the board's files changed (a job ended, a version was saved or restored): its stage and title again */
  async refresh(id: string): Promise<Project> {
    const board = boardDir(this.cfg, id);
    const meta = await readProjectMeta(board);
    const stage = await detectStage(board);
    return await this.update(id, (x) => {
      x.stage = Math.max(0, stage);
      if (meta.title && meta.title !== x.title) x.title = meta.title;
      if (meta.summary) x.summary = meta.summary;
    });
  }
}

const isDir = (p: string) => Deno.stat(p).then((s) => s.isDirectory, () => false);

async function copyTree(from: string, to: string) {
  await Deno.mkdir(to, { recursive: true });
  for await (const e of Deno.readDir(from)) {
    const a = `${from}/${e.name}`, b = `${to}/${e.name}`;
    if (e.isDirectory) await copyTree(a, b);
    else if (e.isFile) await Deno.copyFile(a, b);
  }
}
