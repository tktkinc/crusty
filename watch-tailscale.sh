#!/bin/bash
# Run from any directory. An explicit project path must already exist.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
if (( $# > 2 )) || [[ ${1:-} == --help ]]; then
  echo "usage: $0 [project-directory [port]]  (defaults to target/tally and 5173)"
  exit 0
fi
cli=$(command -v tailscale || true)
cli=${cli:-/Applications/Tailscale.app/Contents/MacOS/Tailscale}
if [[ ! -x "$cli" ]]; then
  echo "Install Tailscale and connect to your tailnet first." >&2
  exit 1
fi
addr=$("$cli" ip -4)
if [[ -z "$addr" ]]; then
  echo "No Tailscale IPv4 address. Connect to your tailnet first." >&2
  exit 1
fi
project=${1:-"$root/target/tally"}
if (( $# == 0 )) && [[ ! -e "$project" ]]; then
  "$root/bin/crusty" new "$project"
fi
exec "$root/bin/crusty" watch "$project" --addr "$addr" --port "${2:-5173}"
