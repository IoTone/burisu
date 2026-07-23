#!/usr/bin/env bash
# Build the WASM bundle into app/pkg and report the compressed payload size
# against the FSD NFR-2 budget (6 MB gzipped for the whole app).
set -euo pipefail
cd "$(dirname "$0")/.."

wasm-pack build crates/burysu-wasm \
  --release --target web --no-typescript \
  --out-dir ../../app/pkg --out-name burysu

total=0
for f in app/pkg/burysu_bg.wasm app/pkg/burysu.js app/index.html; do
  gz=$(gzip -c "$f" | wc -c)
  total=$((total + gz))
  printf "%9d gz  %s\n" "$gz" "$f"
done
printf "%9d gz  TOTAL (budget: 6291456 = 6 MB, FSD NFR-2)\n" "$total"

if [ "$total" -gt 6291456 ]; then
  echo "ERROR: compressed payload exceeds the 6 MB budget" >&2
  exit 1
fi

echo
echo "Serve with:  python3 -m http.server -d app 8080   → http://localhost:8080"
