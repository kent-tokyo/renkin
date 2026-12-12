#!/usr/bin/env bash
# Smoke-test a built renkin-mcp binary the way an MCP host uses it: for every
# advertised protocol revision, start the server, list tools, and call one
# tool, using the sessions documented in docs/guides/mcp.md verbatim.
#
# Usage: scripts/mcp_release_smoke.sh path/to/renkin-mcp
set -euo pipefail
BIN="$1"
GUIDE="$(dirname "$0")/../docs/guides/mcp.md"

session() { # print the jsonl block after <!-- mcp-session: $1 -->
  awk -v m="<!-- mcp-session: $1 -->" '
    $0 == m { found = 1; next }
    found && /^```jsonl/ { inblock = 1; next }
    inblock && /^```/ { exit }
    inblock { print }' "$GUIDE"
}

check() { # $1 label, stdin = server output
  local out; out="$(cat | tr -d '\r')"
  local lines; lines="$(printf '%s\n' "$out" | grep -c .)"
  [ "$lines" -eq 3 ] || { echo "FAIL $1: expected 3 responses, got $lines"; echo "$out"; exit 1; }
  if printf '%s\n' "$out" | grep -q '"error"'; then echo "FAIL $1: error response"; echo "$out"; exit 1; fi
  printf '%s\n' "$out" | grep -q '"name":"find_routes"' || { echo "FAIL $1: tools/list lacks find_routes"; exit 1; }
  printf '%s\n' "$out" | grep -q 'Routes found:' || { echo "FAIL $1: tools/call returned no routes"; exit 1; }
  echo "ok   $1"
}

"$BIN" --version
VERSIONS="$("$BIN" --version | tr -d '\r' | sed -n 's/^protocols: //p' | tr -d ',')"
for v in $VERSIONS; do
  if [ "$v" = "2026-07-28" ]; then
    session modern | "$BIN" | check "$v (server/discover)"
  else
    session handshake | sed "s/2025-11-25/$v/" | "$BIN" | check "$v (initialize)"
  fi
done
