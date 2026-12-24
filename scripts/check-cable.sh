#!/usr/bin/env bash
# Is the VB-CABLE file on the site still the one that src/cable.rs knows?
set -euo pipefail
cd "$(dirname "$0")/.."
url=$(sed -n 's/^const PACK: &str = "\(.*\)";.*/\1/p' src/cable.rs)
known=$(sed -n 's/^const SHA256: &str = "\(.*\)";.*/\1/p' src/cable.rs)
[[ -n $url && ${#known} == 64 ]] || { echo "cannot read the address or the hash in src/cable.rs"; exit 1; }
found=$(curl -fsSL --retry 3 --retry-delay 10 --max-time 120 "$url" | sha256sum | cut -d' ' -f1)
if [[ $found != "$known" ]]; then
  echo "The file has changed. Known: $known, found: $found"
  echo "Check that VB-Audio signed the new file, then update PACK, SHA256 and SIZE in src/cable.rs."
  exit 1
fi
echo "The file is the same."
