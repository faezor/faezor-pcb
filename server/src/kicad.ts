// KiCad 10 on this machine: faezor-pcb needs it (the workbench's checks, placement and routing flows and
// outputs run on its pcbnew Python module and kicad-cli) and does not bring it - install it from kicad.org. Found here:
//
//   KICAD_CLI / KICAD_PYTHON (or KCLI / KPY)   set by hand
//   macOS                                       /Applications/KiCad/KiCad.app (or ~/Applications)
//   Linux                                       kicad-cli on PATH and a python3 that imports pcbnew (the distribution's
//                                               packages, the image), else the Flatpak org.kicad.KiCad
//
// The two found are checked (kicad-cli version, pcbnew.Version(): 10.x) and handed to everything the server starts as
// KCLI / KPY, which tools/ws.sh and bin/kicad use. Not found: the tools that need KiCad say why, and the
// next call looks again (no restart after installing it).

export interface KicadStatus {
  ok: boolean;
  version: string | null;
  cli: string | null;
  python: string | null;
  /** where it was found ("the KiCad app", "Flatpak", ...) */
  via: string | null;
  /** what went wrong, in plain words (empty when ok) */
  problems: string[];
  /** the places looked at, for the error message */
  searched: string[];
  at: number;
}

const REQUIRED_MAJOR = 10;
const RECHECK_MS = 10_000;

async function run(cmd: string, args: string[], timeoutMs = 30_000): Promise<{ ok: boolean; out: string }> {
  try {
    const p = new Deno.Command(cmd, { args, stdout: "piped", stderr: "piped", stdin: "null" }).spawn();
    const t = setTimeout(() => {
      try {
        p.kill("SIGKILL");
      } catch { /* gone */ }
    }, timeoutMs);
    const r = await p.output();
    clearTimeout(t);
    return { ok: r.success, out: (new TextDecoder().decode(r.stdout) + new TextDecoder().decode(r.stderr)).trim() };
  } catch {
    return { ok: false, out: "" };
  }
}

const exists = (p: string) => Deno.stat(p).then((s) => s.isFile, () => false);

async function onPath(name: string): Promise<string | null> {
  for (const dir of (Deno.env.get("PATH") ?? "").split(":")) {
    if (!dir) continue;
    const p = `${dir}/${name}`;
    if (await exists(p)) return p;
  }
  return null;
}

/** the candidates in order: [where, kicad-cli, python] */
async function candidates(workbench: string): Promise<Array<[string, string, string]>> {
  const out: Array<[string, string, string]> = [];
  const env = (a: string, b: string) => Deno.env.get(a) || Deno.env.get(b) || "";
  const cli = env("KICAD_CLI", "KCLI"), py = env("KICAD_PYTHON", "KPY");
  // set by hand: exactly that one (a wrong setting is an error, not a reason to take another KiCad)
  if (cli || py) return [["KICAD_CLI / KICAD_PYTHON", cli || "kicad-cli", py || "python3"]];
  const os = Deno.build.os;
  if (os === "darwin") {
    for (const root of ["/Applications", `${Deno.env.get("HOME")}/Applications`]) {
      const app = `${root}/KiCad/KiCad.app/Contents`;
      let python = `${app}/Frameworks/Python.framework/Versions/Current/bin/python3`;
      try {
        for await (const v of Deno.readDir(`${app}/Frameworks/Python.framework/Versions`)) {
          if (/^\d/.test(v.name)) python = `${app}/Frameworks/Python.framework/Versions/${v.name}/bin/python3`;
        }
      } catch { /* no app there */ }
      out.push([`the KiCad app (${root}/KiCad)`, `${app}/MacOS/kicad-cli`, python]);
    }
  } else {
    const c = await onPath("kicad-cli");
    out.push(["kicad-cli on PATH, python3 with pcbnew", c ?? "kicad-cli", Deno.env.get("PYTHON") || "python3"]);
    if (c) out.push(["kicad-cli on PATH, the system python3", c, "/usr/bin/python3"]);
    out.push(["the Flatpak org.kicad.KiCad", `${workbench}/tools/kcli10`, `${workbench}/tools/kpy10`]);
  }
  return out;
}

async function detect(workbench: string): Promise<KicadStatus> {
  const searched: string[] = [];
  const problems: string[] = [];
  for (const [via, cli, python] of await candidates(workbench)) {
    searched.push(via);
    if (via.includes("Flatpak") && !(await run("flatpak", ["info", "org.kicad.KiCad"])).ok) continue;
    if (cli.includes("/") && !(await exists(cli))) {
      if (via.startsWith("KICAD_CLI")) problems.push(`KICAD_CLI is ${cli}, which does not exist.`);
      continue;
    }
    const v = await run(cli, ["version"]);
    const version = v.out.match(/\b(\d+)\.(\d+)\.(\d+)\b/)?.[0] ?? null;
    if (!v.ok || !version) continue;
    if (Number(version.split(".")[0]) !== REQUIRED_MAJOR) {
      problems.push(`${via}: KiCad ${version} - faezor needs KiCad ${REQUIRED_MAJOR}.`);
      continue;
    }
    const p = await run(python, ["-c", "import pcbnew; print(pcbnew.Version())"], 60_000);
    if (!p.ok) {
      problems.push(
        `${via}: kicad-cli ${version} works, but ${python} cannot import KiCad's Python module (pcbnew)` +
          (Deno.build.os === "linux"
            ? " - install the distribution's KiCad Python package (python3-kicad / kicad)."
            : "."),
      );
      continue;
    }
    return { ok: true, version, cli, python, via, problems: [], searched, at: Date.now() };
  }
  if (Deno.build.os === "windows") {
    problems.push(
      "faezor runs on macOS and Linux; on Windows run it in WSL 2 (with KiCad 10 installed there) or Docker.",
    );
  } else if (!problems.length) problems.push(`KiCad ${REQUIRED_MAJOR} was not found on this machine.`);
  return { ok: false, version: null, cli: null, python: null, via: null, problems, searched, at: Date.now() };
}

let current: KicadStatus | null = null;
let checking: Promise<KicadStatus> | null = null;

/** KiCad's status; found once, it stays found; missing, it is looked for again at most every 10 s */
export function kicad(workbench: string): Promise<KicadStatus> {
  if (current?.ok || (current && Date.now() - current.at < RECHECK_MS)) return Promise.resolve(current);
  checking ??= detect(workbench).then((s) => {
    current = s;
    checking = null;
    if (s.ok) {
      // what the workbench's scripts use (tools/ws.sh, bin/kicad), for everything the server starts from now on
      Deno.env.set("KCLI", s.cli!);
      Deno.env.set("KPY", s.python!);
      console.log(`[kicad] KiCad ${s.version} (${s.via}): ${s.cli}, ${s.python}`);
    } else console.warn(`[kicad] not ready: ${s.problems.join(" ")} (looked at: ${s.searched.join("; ")})`);
    return s;
  });
  return checking;
}

/** the last status without waiting (null before the first check ended) */
export function kicadNow(): KicadStatus | null {
  return current;
}

/** the tools of the workbench that run KiCad (the rest read the board files themselves) */
export const NEEDS_KICAD = new Set([
  "drc",
  "render_3d",
  "length_check",
  "place_board",
  "route_board",
  "check_board",
  "release_board",
  "run_in_workspace",
  "promote_run",
  "jlc_3d_models",
]);

export function kicadMissingText(s: KicadStatus): string {
  return `KiCad ${REQUIRED_MAJOR} is not ready on this machine, so this step cannot run: ${s.problems.join(" ")} ` +
    "Tell the user: install KiCad 10 from https://www.kicad.org/download/ (or set KICAD_CLI and KICAD_PYTHON), then " +
    "try again - faezor finds it without a restart. Looked at: " + s.searched.join("; ") + ".";
}
