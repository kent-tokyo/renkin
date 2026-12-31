#!/usr/bin/env bash
# Assemble renkin-mcp-<version>.mcpb from the release binary archives.
# Usage: scripts/build_mcpb.sh <version> <archive-dir> <out-dir>
set -euo pipefail
VERSION="$1"; ARCHIVES="$2"; OUT="$3"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STAGE="$(mktemp -d)"; WORK="$(mktemp -d)"
trap 'rm -rf "$STAGE" "$WORK"' EXIT

add() { # <rust target> <bundle subdirectory>
  local name="renkin-${VERSION}-$1" exe="renkin-mcp"
  if [[ "$1" == *windows* ]]; then
    exe="renkin-mcp.exe"
    unzip -q "${ARCHIVES}/${name}.zip" -d "${WORK}"
  else
    tar xzf "${ARCHIVES}/${name}.tar.gz" -C "${WORK}"
  fi
  mkdir -p "${STAGE}/server/$2"
  cp "${WORK}/${name}/${exe}" "${STAGE}/server/$2/${exe}"
}
add x86_64-unknown-linux-musl linux-x86_64
add aarch64-unknown-linux-musl linux-aarch64
add aarch64-apple-darwin macos-aarch64
add x86_64-apple-darwin macos-x86_64
add x86_64-pc-windows-msvc windows-x86_64

cp "${ROOT}/packaging/mcpb/launch.sh" "${STAGE}/server/launch.sh"
cp "${ROOT}/LICENSE" "${STAGE}/LICENSE"
jq --arg v "${VERSION}" '.version = $v' "${ROOT}/packaging/mcpb/manifest.json" > "${STAGE}/manifest.json"

mkdir -p "${OUT}"
npx --yes @anthropic-ai/mcpb@2.1.2 pack "${STAGE}" "${OUT}/renkin-mcp-${VERSION}.mcpb"
