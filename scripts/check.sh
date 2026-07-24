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
# GPU tests self-skip when no adapter exists (CI installs lavapipe).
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
