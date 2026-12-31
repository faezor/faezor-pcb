// Host-side access to a board folder. The folder is a bind mount the design agent controls from inside its container,
// so anything in it may be a symlink to a host path (the agent's own files, another board, credentials). Every read
// and write by the web app goes through here:
// - paths are resolved (realpath) and must stay inside the board;
// - files are opened, then re-checked by inode, so a symlink swapped in between check and open is caught;
// - listings skip symlinks; directories are created component by component without following links.

export async function realBoard(board: string): Promise<string | null> {
  try {
    return await Deno.realPath(board);
  } catch {
    return null;
  }
}

function clean(rel: string): string[] | null {
  if (rel.includes("\0")) return null;
  const parts = rel.split("/").filter((p) => p && p !== ".");
  if (parts.some((p) => p === "..")) return null;
  return parts;
}

/** the resolved path of board/rel when it exists and stays inside the board, else null */
export async function resolveIn(board: string, rel: string): Promise<string | null> {
  const parts = clean(rel);
  const root = await realBoard(board);
  if (!parts || !root) return null;
  try {
    const full = await Deno.realPath(`${root}/${parts.join("/")}`);
    return full === root || full.startsWith(root + "/") ? full : null;
  } catch {
    return null;
  }
}

/** a regular file inside the board, opened and verified (same inode as the in-board path after opening) */
export async function openIn(board: string, rel: string): Promise<{ file: Deno.FsFile; info: Deno.FileInfo } | null> {
  const p = await resolveIn(board, rel);
  if (!p) return null;
  let file: Deno.FsFile;
  try {
    file = await Deno.open(p, { read: true });
  } catch {
    return null;
  }
  try {
    const info = await file.stat();
    const again = await resolveIn(board, rel);
    const st = again ? await Deno.stat(again) : null;
    if (!info.isFile || !st || st.ino !== info.ino || st.dev !== info.dev) throw new Error("moved");
    return { file, info };
  } catch {
    file.close();
    return null;
  }
}

export async function readBytesIn(board: string, rel: string, max = 256 * 1024 * 1024): Promise<Uint8Array | null> {
  const o = await openIn(board, rel);
  if (!o) return null;
  try {
    if (o.info.size > max) return null;
    const buf = new Uint8Array(o.info.size);
    let off = 0;
    while (off < buf.length) {
      const n = await o.file.read(buf.subarray(off));
      if (n === null) break;
      off += n;
    }
    return buf.subarray(0, off);
  } finally {
    o.file.close();
  }
}

export async function readTextIn(board: string, rel: string, max = 4 * 1024 * 1024): Promise<string | null> {
  const b = await readBytesIn(board, rel, max);
  return b ? new TextDecoder().decode(b) : null;
}

/** lstat of board/rel: null for symlinks, missing files and anything outside the board */
export async function statIn(board: string, rel: string): Promise<Deno.FileInfo | null> {
  const parts = clean(rel);
  const root = await realBoard(board);
  if (!parts || !root) return null;
  try {
    const st = await Deno.lstat(`${root}/${parts.join("/")}`);
    if (st.isSymlink) return null;
    return (await resolveIn(board, rel)) ? st : null;
  } catch {
    return null;
  }
}

/** regular files and directories (not symlinks) of a folder inside the board */
export async function listIn(board: string, relDir: string): Promise<Array<{ name: string; info: Deno.FileInfo }>> {
  const dir = await resolveIn(board, relDir);
  if (!dir) return [];
  const out: Array<{ name: string; info: Deno.FileInfo }> = [];
  try {
    for await (const e of Deno.readDir(dir)) {
      if (e.isSymlink) continue;
      try {
        const info = await Deno.lstat(`${dir}/${e.name}`);
        if (!info.isSymlink) out.push({ name: e.name, info });
      } catch { /* gone */ }
    }
  } catch { /* gone */ }
  return out;
}

/** mkdir -p inside the board without following links; returns the directory's real path */
export async function ensureDirIn(board: string, relDir: string): Promise<string | null> {
  const parts = clean(relDir);
  await Deno.mkdir(board, { recursive: true });
  const root = await realBoard(board);
  if (!parts || !root) return null;
  let cur = root;
  for (const p of parts) {
    cur = `${cur}/${p}`;
    try {
      const st = await Deno.lstat(cur);
      if (st.isSymlink || !st.isDirectory) return null;
    } catch {
      await Deno.mkdir(cur);
    }
  }
  return (await resolveIn(board, relDir)) === cur ? cur : null;
}

/** remove symlinks that point out of the board (run after the agent's container is gone) */
export async function sweepEscapingLinks(board: string): Promise<number> {
  const root = await realBoard(board);
  if (!root) return 0;
  let removed = 0;
  const walk = async (dir: string, depth: number) => {
    if (depth > 12) return;
    let entries: Deno.DirEntry[] = [];
    try {
      entries = await Array.fromAsync(Deno.readDir(dir));
    } catch {
      return;
    }
    for (const e of entries) {
      const p = `${dir}/${e.name}`;
      if (e.isSymlink) {
        let target: string | null = null;
        try {
          target = await Deno.realPath(p);
        } catch { /* dangling */ }
        if (!target || !(target === root || target.startsWith(root + "/"))) {
          await Deno.remove(p).catch(() => {});
          removed++;
        }
      } else if (e.isDirectory) await walk(p, depth + 1);
    }
  };
  await walk(root, 0);
  return removed;
}
