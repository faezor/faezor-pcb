# Install

faezor-pcb runs as one container: KiCad 10, the workbench, the router, the placer and the server. Your
agent runs wherever it runs (your terminal, your editor) and connects to the container's MCP endpoint.

## With Docker (or Podman)

```sh
git clone https://github.com/faezor/faezor-pcb && cd faezor-pcb
docker compose up -d --build
```

The first build downloads KiCad 10 and compiles the router and the placer (a while; later builds reuse it all).

- **http://127.0.0.1:8470/mcp** is the MCP endpoint your agent connects to ([connect-agent.md](connect-agent.md)).
- `./boards` holds your boards, one folder per project: plain KiCad 10 projects with their generators, specs, routing
  spec and outputs. Edit them with anything; the agent sees the changes.
- The volume `faezor-data` holds each project's version history and the caches (parts, footprints).

The port is published on 127.0.0.1 only: there is no sign-in, so anything that can reach the port can use every
project. To run it on a server, see [hosting.md](hosting.md).

**Linux and file ownership:** the container runs as the user with uid 1000. If your own uid differs, either
`sudo chown -R 1000:1000 boards`, or run it as yourself: add `user: "${UID}:${GID}"` to the service in
`compose.yaml` (and `export UID GID` before `docker compose up`).

## Update

```sh
git pull && docker compose up -d --build
```

Boards and histories stay where they are.

## Back up

Copy `./boards` and the volume `faezor-data` (`docker run --rm -v faezor_faezor-data:/d -v "$PWD":/b debian tar czf
/b/faezor-data.tgz -C /d .`). A board folder alone is enough to carry on with a board; the volume adds its versions.

To delete a project, delete its folder in `./boards`; its history stays in the volume.

## Uninstall

```sh
docker compose down -v      # -v also removes the histories; ./boards stays
```

## Without Docker

On macOS and Linux everything runs natively too, with KiCad 10 installed: [self-build.md](self-build.md).
