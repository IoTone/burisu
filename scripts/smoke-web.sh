#!/usr/bin/env bash
# Browser smoke test: serve app/, load it in headless Chromium (SwiftShader
# WebGPU), and require the "burysu: first frame presented" console marker.
# Catches Dawn-only failures (WGSL strictness, web-backend gaps) that native
# tests cannot see. Uses the readback presentation path so it works even
# where WebGPU canvas compositing is broken.
set -euo pipefail
cd "$(dirname "$0")/.."

CHROME="${CHROME:-$(command -v chromium || command -v chromium-browser || command -v google-chrome || true)}"
if [ -z "$CHROME" ]; then
  echo "smoke-web: no chromium/chrome found, skipping (set CHROME= to override)"
  exit 0
fi

PORT="${PORT:-8199}"
WORK="$(mktemp -d)"
# Every command in here must succeed, because an EXIT trap's last exit status
# becomes the script's. Chromium sometimes still holds files under its profile
# when we tear down, and an `rm` that failed for that reason was turning a
# *passing* smoke test into a failed gate — with the success line printed
# immediately above the failure.
cleanup() {
  kill $SERVER_PID $BROWSER_PID 2>/dev/null || true
  wait $BROWSER_PID 2>/dev/null || true
  rm -rf "$WORK" 2>/dev/null || true
  return 0
}
trap cleanup EXIT

python3 -m http.server -d app/dist "$PORT" >/dev/null 2>&1 &
SERVER_PID=$!
sleep 1

"$CHROME" --headless=new --no-sandbox \
  --use-webgpu-adapter=swiftshader --enable-unsafe-webgpu \
  --enable-logging=stderr --user-data-dir="$WORK/profile" --no-first-run \
  "http://localhost:$PORT/?present=readback" >"$WORK/log" 2>&1 &
BROWSER_PID=$!

for i in $(seq 1 30); do
  if grep -q "first frame presented" "$WORK/log"; then
    echo "smoke-web: first frame presented (headless SwiftShader, readback)"
    exit 0
  fi
  if grep -qE "Failed to start|panicked at|Error while parsing WGSL" "$WORK/log"; then
    echo "smoke-web: FAILED —"
    grep -oE '"[^"]{0,200}' "$WORK/log" | grep -iE "failed|panic|error" | head -5
    exit 1
  fi
  sleep 1
done
echo "smoke-web: TIMEOUT — no first-frame marker within 30 s. Console said:"
grep -E "CONSOLE" "$WORK/log" | tail -5 || tail -5 "$WORK/log"
exit 1
