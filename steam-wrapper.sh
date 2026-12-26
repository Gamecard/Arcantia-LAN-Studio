#!/usr/bin/env bash
set -euo pipefail

# Steam-Startoption fuer Hogwarts Legacy:
#   /pfad/zu/Arcantia/steam-wrapper.sh %command%
#
# Startet arcantia-inject.exe direkt als lautlosen Wrapper fuer HogwartsLegacy.exe
# im selben Steam-Proton-Container (ohne cmd.exe / ohne Konsolenfenster).

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INJECT_EXE="$ROOT_DIR/client/arcantia-inject.exe"

ARGS=()
REPLACED=0
for arg in "$@"; do
  if [[ "$REPLACED" -eq 0 && "$arg" == *"HogwartsLegacy.exe" ]]; then
    ARGS+=("$INJECT_EXE" "$arg")
    REPLACED=1
  else
    ARGS+=("$arg")
  fi
done

if [ "$REPLACED" -eq 0 ]; then
  exec "$@"
fi

exec "${ARGS[@]}"
