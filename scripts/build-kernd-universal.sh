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

# `lipo -verify_arch` parses its arguments differently across Xcode versions,
# so check the reported architectures instead.
archs="$(lipo -archs "$OUTPUT")"
for arch in x86_64 arm64; do
  case " $archs " in
    *" $arch "*) ;;
    *)
      echo "kernd universal binary is missing $arch (got: $archs)" >&2
      exit 1
      ;;
  esac
done