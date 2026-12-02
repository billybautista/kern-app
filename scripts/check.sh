#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

step=""
trap 'echo "FAILED: ${step}" >&2' ERR

step="cargo fmt --all --check"
echo "==> ${step}"
cargo fmt --all --check

step="cargo clippy --workspace --all-targets -- -D warnings"
echo "==> ${step}"
cargo clippy --workspace --all-targets -- -D warnings

step="cargo test --workspace"
echo "==> ${step}"
cargo test --workspace

step="pnpm lint"
echo "==> ${step}"
pnpm lint

step="pnpm typecheck"
echo "==> ${step}"
pnpm typecheck

step="pnpm test"
echo "==> ${step}"
pnpm test

step="pnpm test:acceptance"
echo "==> ${step}"
pnpm test:acceptance

step="pnpm build"
echo "==> ${step}"
pnpm build

echo "All checks passed."
