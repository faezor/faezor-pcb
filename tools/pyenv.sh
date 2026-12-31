# Sourced by the workbench's shell entry points (bin/check, tools/release.sh), WB = the checkout's root: the
# checkout's python first on PATH for every python3 they start.
#   $PCBW_PYTHON (a python binary), else <checkout>/.venv/bin (docs/setup.md), else PATH as it is.
# Under a job runner or a login shell PATH's python3 can be another installation without the workbench's packages:
# a gate run lost four steps to a python without numpy and shapely, each with its own traceback and no verdict.
if [ -n "${PCBW_PYTHON:-}" ] && [ -x "$PCBW_PYTHON" ]; then
  PATH="$(cd "$(dirname "$PCBW_PYTHON")" && pwd):$PATH"
elif [ -x "$WB/.venv/bin/python3" ]; then
  PATH="$WB/.venv/bin:$PATH"
fi
export PATH
