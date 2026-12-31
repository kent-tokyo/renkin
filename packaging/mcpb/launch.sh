#!/bin/sh
# Picks the renkin-mcp binary for this macOS or Linux machine. Windows runs
# its binary directly (see platform_overrides in manifest.json).
dir=$(dirname "$0")
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) sub=macos-aarch64 ;;
  Darwin-x86_64) sub=macos-x86_64 ;;
  Linux-x86_64) sub=linux-x86_64 ;;
  Linux-aarch64|Linux-arm64) sub=linux-aarch64 ;;
  *) echo "renkin-mcp: unsupported platform $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
bin="$dir/$sub/renkin-mcp"
# Some bundle installers drop the executable bit when unpacking.
[ -x "$bin" ] || chmod +x "$bin"
exec "$bin" "$@"
