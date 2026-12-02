#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
UNIVERSAL_DIR="$TARGET_DIR/universal-apple-darwin/release"
OUTPUT="$UNIVERSAL_DIR/kernd"

mkdir -p "$UNIVERSAL_DIR"

cargo build --release --locked -p kernd --target aarch64-apple-darwin
cargo build --release --locked -p kernd --target x86_64-apple-darwin

lipo -create -output "$OUTPUT" \
  "$TARGET_DIR/aarch64-apple-darwin/release/kernd" \
  "$TARGET_DIR/x86_64-apple-darwin/release/kernd"

chmod +x "$OUTPUT"
lipo -verify_arch x86_64 "$OUTPUT"
lipo -verify_arch arm64 "$OUTPUT"