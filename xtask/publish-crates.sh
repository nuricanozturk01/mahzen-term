#!/usr/bin/env bash
# Publish every workspace crate to crates.io, dependencies first. Safe to run again: published versions are skipped.
# crates.io lets a new account create 5 crates at once, then one every 10 minutes, so a first release takes hours.
#   xtask/publish-crates.sh --list   show the order, upload nothing
#   xtask/publish-crates.sh          publish (needs `cargo login` first)
set -euo pipefail
cd "$(dirname "$0")/.."

order=$(cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
pkgs = {p["name"]: p for p in json.load(sys.stdin)["packages"] if p["publish"] != []}
done = []
def visit(n):
    if n in done:
        return
    for d in pkgs[n]["dependencies"]:
        if d["name"] in pkgs and d["kind"] != "dev":
            visit(d["name"])
    done.append(n)
for n in sorted(pkgs):
    visit(n)
print("\n".join(done))')

if [[ "${1:-}" == "--list" ]]; then
  echo "$order"
  exit 0
fi

for crate in $order; do
  while true; do
    if out=$(cargo publish -p "$crate" --registry crates-io 2>&1); then
      echo "published $crate"
      break
    elif grep -qiE "already (exists|uploaded)" <<<"$out"; then
      echo "already there: $crate"
      break
    elif grep -qiE "429|too many" <<<"$out"; then
      echo "rate limit at $crate, waiting 10 minutes"
      sleep 600
    else
      echo "$out" >&2
      exit 1
    fi
  done
done
