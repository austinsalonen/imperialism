#!/usr/bin/env sh
# Downloads the US county TopoJSON (lon/lat, 1:10m) from the us-atlas package.
set -eu
cd "$(dirname "$0")/.."
mkdir -p data
curl -sL -o data/counties-10m.json https://cdn.jsdelivr.net/npm/us-atlas@3/counties-10m.json
echo "wrote data/counties-10m.json ($(wc -c < data/counties-10m.json) bytes)"
