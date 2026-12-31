# Connect your agent

faezor is an MCP server (Streamable HTTP, no sign-in) at **http://127.0.0.1:8470/mcp**. Add it to your agent once.

| Agent | How |
|---|---|
| Claude Code | `claude mcp add --transport http faezor http://127.0.0.1:8470/mcp` |
| Codex CLI | in `~/.codex/config.toml`: `[mcp_servers.faezor]` with `url = "http://127.0.0.1:8470/mcp"` |
| Cursor | `~/.cursor/mcp.json` or `.cursor/mcp.json`: `{"mcpServers": {"faezor": {"url": "http://127.0.0.1:8470/mcp"}}}` |
| VS Code (agent mode) | `.vscode/mcp.json`: `{"servers": {"faezor": {"type": "http", "url": "http://127.0.0.1:8470/mcp"}}}` |
| Other clients | Streamable HTTP at the URL above; a client that only starts commands: `docker exec -i faezor faezor-mcp` (stdio) |

## Then

Ask for a board, e.g. *"Use faezor to design a USB-C to 3.3 V UART adapter with a CH340C, 2 layers."* The agent:

1. creates the project (`create_project`);
2. reads faezor's design guide (`read_doc('rules')`, the `new-board` playbook);
3. asks you in your conversation what only you can decide, and for datasheets it cannot download itself (give it the
   file, or put it into `boards/<project>/research/`);
4. writes the requirements, the part specs from their datasheets, the netlist as code, the placement; places
   (`place_board`) and routes (`route_board`) as background jobs;
5. runs the verification gate (`check_board`) and builds the order files (`release_board`), and tells you plainly
   what passed and what to check before ordering.

Everything it makes is in `boards/<project>/`: the KiCad project in `project/`; renders, the schematic PDF, the 3D
model (`board.glb`), the check reports and the order files in `run/out/`.

To continue a board later, tell your agent which one (`list_projects` shows them).

## Long calls

Placement, routing and the gate run as background jobs; the agent polls them with `job_status` (up to 300 s per
call). If your client stops tool calls sooner, raise its MCP timeout (Claude Code: `MCP_TOOL_TIMEOUT=600000`).

## Models

faezor works with any model your agent uses; the design work is long and exacting, so a strong model with a large
context gives the best boards.
