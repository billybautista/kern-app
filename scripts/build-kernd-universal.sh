#!/usr/bin/env bash
# Builds `kernd` and the `kern` command line client as universal binaries.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
UNIVERSAL_DIR="$TARGET_DIR/universal-apple-darwin/release"
BINARIES=(kernd kern)

mkdir -p "$UNIVERSAL_DIR"

for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked -p kernd -p cli --target "$target"
done

for binary in "${BINARIES[@]}"; do
  output="$UNIVERSAL_DIR/$binary"
  lipo -create -output "$output" \
    "$TARGET_DIR/aarch64-apple-darwin/release/$binary" \
    "$TARGET_DIR/x86_64-apple-darwin/release/$binary"

  chmod +x "$output"

  # `lipo -verify_arch` parses its arguments differently across Xcode versions,
  # so check the reported architectures instead.
  archs="$(lipo -archs "$output")"
  for arch in x86_64 arm64; do
    case " $archs " in
      *" $arch "*) ;;
      *)
        echo "$binary universal binary is missing $arch (got: $archs)" >&2
        exit 1
        ;;
    esac
  done
done
