#!/bin/bash
# Starts the workbench's MCP server (tools/pcbw_mcp.py, stdio) with the checkout's python: $PCBW_PYTHON, else .venv,
# else python3. Claude Code runs it from .mcp.json; any other MCP client: command "bash", args ["<checkout>/tools/pcbw_mcp.sh"]
# (docs/agents.md). Fails loudly (stderr, exit 1) when the python lacks the mcp package.
cd "$(dirname "$0")/.." || exit 1
for py in "${PCBW_PYTHON:-}" .venv/bin/python python3; do
  [ -n "$py" ] && command -v "$py" > /dev/null 2>&1 || continue
  if "$py" -c 'import mcp.server.mcpserver' 2> /dev/null; then
    exec "$py" tools/pcbw_mcp.py "$@"
  fi
done
echo "pcbw_mcp: no python with the mcp package (>= 2) - python3 -m venv .venv && .venv/bin/pip install -r requirements.txt" >&2
exit 1
