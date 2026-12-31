#!/bin/bash
# KiCad 10 from Flatpak (org.kicad.KiCad) - this Linux machine's only KiCad; tools/kpy10 and tools/kcli10 call it, and
# tools/ws.sh uses them as KPY / KCLI by itself:  PCB_REMOTE= tools/ws.sh run boards/<b> '...'
# The sandbox sees the home directory and the host's /tmp (the flow keeps copies there); the repo's environment
# (PCB_*, PCBR_*, SO_*, KICAD*, PYTHONPATH) is passed in, PyYAML from ~/.local/kicad10-site (install once:
#   flatpak run --command=python3 org.kicad.KiCad -m pip install --target ~/.local/kicad10-site pyyaml).
# A board's own settings come in through PCB_ENV_PASS: names or prefixes ("NAME" or "PREFIX*", space separated) of
# more variables to pass, set or empty as the caller exported them. Without it the sandbox starts without them and
# a script that reads its setting there takes its default - another run than the one asked for, and no error.
mode="$1"; shift
case "$mode" in
  python) cmd=python3 ;;
  cli) cmd=kicad-cli ;;
  *) echo "usage: $0 python|cli args.." >&2; exit 2 ;;
esac
# already inside the KiCad sandbox (a script run by it starts another step): the tools are right here
if [ -f /.flatpak-info ] && grep -q "org.kicad.KiCad" /.flatpak-info; then exec "$cmd" "$@"; fi
envs=(--env=PYTHONPATH="${PYTHONPATH:+$PYTHONPATH:}$HOME/.local/kicad10-site")
read -ra pass <<< "${PCB_ENV_PASS:-}"
while IFS='=' read -r k _; do
  [[ "$k" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || continue   # the rest of a value with line breaks is no name
  case "$k" in
    PCB_*|PCBR_*|TOPO*|KICAD*|R|PCBPLACE) envs+=(--env="$k=${!k}") ;;
    *) for p in "${pass[@]}"; do
         # shellcheck disable=SC2254  # the entry is a pattern on purpose
         case "$k" in $p) envs+=(--env="$k=${!k}"); break ;; esac
       done ;;
  esac
done < <(env)
exec flatpak run --die-with-parent --filesystem=home --filesystem=/tmp --filesystem=/var/tmp "${envs[@]}" \
  --command="$cmd" org.kicad.KiCad "$@"
