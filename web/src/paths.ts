// Where a project lives, and where a board sits inside the job container. Its own module so the version history
// (repo.ts, versions.ts) and the redaction do not import a server's configuration: faezor.ai's site and faezor-pcb's
// server share these modules and pass their own configuration, which has at least CoreConfig.

/** the part of the configuration these paths need */
export interface DataPaths {
  dataDir: string;
  /** where the board folders are, one per project (faezor-pcb: plain KiCad projects the user sees); without it a
   * project's board is the board/ folder inside the project's data folder (faezor.ai) */
  boardsDir?: string;
}

/** what the shared modules need of a server's configuration */
export interface CoreConfig extends DataPaths {
  /** the service user's home: src/redact.ts keeps paths under it out of the chat */
  home: string;
  /** the workbench checkout */
  agent: { workbenchDir: string };
}

/** the workbench inside the job container (the board is mounted at boards/<slug> under it) */
export const BOARD_ROOT = "/opt/pcbw";

export function projectDir(cfg: DataPaths, id: string) {
  return `${cfg.dataDir}/projects/${id}`;
}
export function boardDir(cfg: DataPaths, id: string) {
  return cfg.boardsDir ? `${cfg.boardsDir}/${id}` : `${projectDir(cfg, id)}/board`;
}
