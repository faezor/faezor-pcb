// Restore an old version: the board's files become those of version n again, saved as a new version (web/src/repo.ts
// restore: nothing is lost, the versions in between stay). The agent's tool restore_version.

import type { Config } from "./config.ts";
import type { Projects } from "./projects.ts";
import { GIT_AUTHOR_FAEZOR, restore, RestoreError } from "../../web/src/repo.ts";
import { listVersions } from "../../web/src/versions.ts";
import { HttpError } from "../../web/src/util.ts";

export async function restoreVersion(
  cfg: Config,
  projects: Projects,
  id: string,
  which: number,
): Promise<{ from: number; n: number; sha: string }> {
  const all = await listVersions(cfg, id);
  const v = all[which - 1];
  if (!v) throw new HttpError(404, "No such version.");
  if (v.n === all.length) throw new HttpError(409, "This is the latest version already.");
  const when = new Date(v.at).toISOString().replace("T", " ").slice(0, 16) + " UTC";
  const message =
    `Restore v${v.n} (${v.sha.slice(0, 8)})\n\nRestored from ${v.sha} (v${v.n}: ${v.subject}, ${when}).\n` +
    `The board's files are those of v${v.n} again; the versions after it stay in the history.\n`;
  try {
    const r = await restore(cfg, id, v.sha, GIT_AUTHOR_FAEZOR, message);
    const now = await listVersions(cfg, id);
    await projects.refresh(id).catch(() => {});
    return { from: v.n, n: now.find((x) => x.sha === r.sha)?.n ?? now.length, sha: r.sha };
  } catch (e) {
    if (e instanceof RestoreError) throw new HttpError(e.code === "unknown" ? 404 : 409, e.message);
    throw e;
  }
}
