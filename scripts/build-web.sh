#!/usr/bin/env bash
# Build the WASM engine + Svelte shell into app/dist and report the
# compressed payload size against the FSD NFR-2 budget (6 MB gzipped).
set -euo pipefail
cd "$(dirname "$0")/.."

# Prefer an nvm-installed Node (Vite needs ≥18; system node may be older).
if ! node -e 'process.exit(+process.versions.node.split(".")[0] >= 18 ? 0 : 1)' 2>/dev/null; then
  latest=$(ls -d "$HOME"/.nvm/versions/node/v* 2>/dev/null | sort -V | tail -1)
  if [ -n "$latest" ]; then
    export PATH="$latest/bin:$PATH"
  fi
  node -e 'process.exit(+process.versions.node.split(".")[0] >= 18 ? 0 : 1)' \
    || { echo "ERROR: Node >=18 required (nvm install --lts)"; exit 1; }
fi

# diag.html bisects a suspect device by compiling "the app's verbatim
# terrain.wgsl". That was only true while someone remembered to copy it: the
# checked-in copy had drifted back to the M1 shader, so the diagnostic could
# pass on a device the real shader fails on — the one thing it exists to catch.
# Copy it every build instead, and keep the copy out of git.
# The pipeline prepends the shared lattice hash, so the copy has to as well or
# diag.html compiles a shader that references an undefined function.
cat crates/burysu-gpu/src/lattice.wgsl crates/burysu-gpu/src/terrain.wgsl \
  > app/public/terrain.wgsl

wasm-pack build crates/burysu-wasm \
  --release --target web --no-typescript \
  --out-dir ../../app/pkg --out-name burysu

(cd app && [ -d node_modules ] || npm install --no-fund --no-audit)
(cd app && npm run build >/dev/null)

total=0
while IFS= read -r -d '' f; do
  gz=$(gzip -c "$f" | wc -c)
  total=$((total + gz))
  printf "%9d gz  %s\n" "$gz" "$f"
done < <(find app/dist -type f \( -name '*.js' -o -name '*.css' -o -name '*.html' -o -name '*.wasm' \) -print0 | sort -z)
printf "%9d gz  TOTAL (budget: 6291456 = 6 MB, FSD NFR-2)\n" "$total"

if [ "$total" -gt 6291456 ]; then
  echo "ERROR: compressed payload exceeds the 6 MB budget" >&2
  exit 1
fi

echo
echo "Serve with:  python3 -m http.server -d app/dist 8080   -> http://localhost:8080"
