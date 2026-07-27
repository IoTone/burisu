#!/usr/bin/env bash
# Local pre-commit gate — mirrors .github/workflows/ci.yml exactly, plus an
# optional browser smoke test. Run from anywhere: ./scripts/check.sh
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n\033[1;36m== %s ==\033[0m\n' "$*"; }

step "cargo fmt --check"
cargo fmt --all --check

step "cargo clippy (-D warnings)"
cargo clippy --workspace --all-targets --quiet -- -D warnings

step "cargo test --workspace"
# The GPU suites skip themselves when no adapter exists, which is right on a
# machine without one and wrong here: a run where every GPU test skipped is
# indistinguishable from a run where they all passed. If an adapter is present
# now, require one for the whole suite — that way a lost adapter mid-run, or a
# device request that starts failing, is a red test rather than a quiet skip.
if cargo run --quiet -p burysu-gpu --example adapter_present 2>/dev/null; then
  export BURYSU_REQUIRE_GPU=1
else
  echo "  (no GPU adapter — GPU suites will skip; CI installs lavapipe)"
fi
cargo test --workspace --quiet

step "wasm build + payload budget (NFR-2)"
./scripts/build-web.sh

step "browser smoke test"
# Dawn parses WGSL stricter than native naga (pi5-findings.md B5) — native
# tests can pass while every browser fails to compile a shader. This loads
# the real bundle in headless Chromium on SwiftShader and requires the
# first-frame marker. Skips politely if no chromium is available.
./scripts/smoke-web.sh || { echo "browser smoke FAILED"; exit 1; }

printf '\n\033[1;32mAll checks passed.\033[0m\n'
