// faezor-pcb's settings, from the environment (the container sets them; docs/configuration.md):
//
//   PORT              8470
//   HOST              127.0.0.1 (the address the server listens on; the container listens on 0.0.0.0 and the
//                     compose file publishes it on the host's 127.0.0.1 only)
//   PUBLIC_URL        http://127.0.0.1:8470 (the address agents use; Host and Origin must match it or
//                     ALLOWED_HOSTS)
//   ALLOWED_HOSTS     more host names this server answers to, comma-separated (behind a reverse proxy: its name)
//   DATA_DIR          /data (the projects' histories and state)
//   BOARDS_DIR        <WORKBENCH_DIR>/boards (the board folders: one per project, plain KiCad projects)
//   WORKBENCH_DIR     the workbench: tools/, bin/, specs/, knowhow/ (default: the folder above server/)
//   PYTHON            python3 (with the workbench's requirements; KiCad's python where pcbnew is not in it)

export interface Config {
  home: string;
  port: number;
  hostname: string;
  publicUrl: string;
  allowedHosts: string[];
  dataDir: string;
  boardsDir: string;
  python: string;
  /** the workbench checkout */
  agent: { workbenchDir: string };
}

export function loadConfig(env: Record<string, string | undefined> = Deno.env.toObject()): Config {
  const serverDir = new URL("..", import.meta.url).pathname.replace(/\/$/, "");
  const workbenchDir = (env.WORKBENCH_DIR ?? serverDir.replace(/\/server$/, "")).replace(/\/$/, "");
  const port = Number(env.PORT ?? 8470) || 8470;
  const publicUrl = (env.PUBLIC_URL ?? `http://127.0.0.1:${port}`).replace(/\/$/, "");
  const own = new URL(publicUrl).host;
  const allowedHosts = [own, `127.0.0.1:${port}`, `localhost:${port}`, `[::1]:${port}`]
    .concat((env.ALLOWED_HOSTS ?? "").split(",").map((h) => h.trim()).filter(Boolean));
  return {
    home: env.HOME ?? "/root",
    port,
    hostname: env.HOST ?? "127.0.0.1",
    publicUrl,
    allowedHosts: [...new Set(allowedHosts.map((h) => h.toLowerCase()))],
    dataDir: (env.DATA_DIR ?? "/data").replace(/\/$/, ""),
    boardsDir: (env.BOARDS_DIR ?? `${workbenchDir}/boards`).replace(/\/$/, ""),
    python: env.PYTHON ?? "python3",
    agent: { workbenchDir },
  };
}

let current: Config | null = null;
export function config(): Config {
  return current ??= loadConfig();
}
export function setConfig(c: Config) {
  current = c;
}
