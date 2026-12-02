# Release (macOS DMG)

This document describes how to build the universal `Kern.dmg` installer, optional code signing with Apple Developer ID, and optional notarization.

## Requirements

- macOS with [Xcode Command Line Tools](https://developer.apple.com/xcode/resources/) (`lipo`, `codesign`, `hdiutil`)
- Node 24 and pnpm 10 (see root `README.md`)
- Rust toolchain from `rust-toolchain.toml`, including targets `aarch64-apple-darwin` and `x86_64-apple-darwin` (`rustup show` should list both)

## Build

From the repository root:

```bash
pnpm dist:mac
```

The script:

1. Cross-compiles `kernd` for Apple Silicon and Intel, then merges them with `lipo` into `target/universal-apple-darwin/release/kernd`
2. Builds the Electron app with `electron-vite`
3. Packages a universal `Kern.app` and a DMG with `electron-builder`

### Artifacts

| Path | Description |
|------|-------------|
| `apps/desktop/dist/Kern-<version>-universal.dmg` | Installer |
| `apps/desktop/dist/mac-universal/Kern.app` | Universal application bundle |
| `Kern.app/Contents/Resources/kernd` | Universal `kernd` binary bundled with the app |

Verify the bundled daemon:

```bash
lipo -archs apps/desktop/dist/mac-universal/Kern.app/Contents/Resources/kernd
```

Expected output includes `x86_64` and `arm64`.

## Code signing modes

`pnpm dist:mac` chooses the mode from environment variables (presence only; values are never logged).

### Ad-hoc signing (no Apple credentials)

When **none** of `CSC_LINK`, `CSC_KEY_PASSWORD`, `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, or `APPLE_TEAM_ID` are set:

- The build **does not fail**; it completes with an unsigned-looking Developer ID flow disabled
- `Kern.app` is signed **ad-hoc** (`identity "-"`): `CSC_IDENTITY_AUTO_DISCOVERY=false`, `hardenedRuntime` **false**
- Notarization is **not** run

**Why ad-hoc with hardened runtime off:** A universal app left completely unsigned often appears **damaged** on Apple Silicon when downloaded. Ad-hoc signing gives the bundle a valid integrity signature without a Developer ID. Hardened runtime combined with ad-hoc signing can block Electron’s frameworks, so ad-hoc builds disable it.

Verify ad-hoc output:

```bash
codesign -dv apps/desktop/dist/mac-universal/Kern.app 2>&1 | grep Signature=adhoc
codesign --verify --deep --strict apps/desktop/dist/mac-universal/Kern.app
codesign --verify --deep --strict apps/desktop/dist/mac-universal/Kern.app/Contents/Resources/kernd
```

Gatekeeper still treats ad-hoc builds as unidentified: use **right-click → Open** the first time you launch from `/Applications`.

### Developer ID signing (with credentials)

When **`CSC_LINK`** and **`CSC_KEY_PASSWORD`** are set:

- The app is signed with your **Developer ID** certificate
- **Hardened runtime** is enabled
- Entitlements come from `apps/desktop/build/entitlements.mac.plist`

Set these in your environment (or CI secrets); do not commit certificate files (`.p12` is gitignored).

### Notarization (optional)

When **all five** variables are set:

- `CSC_LINK`
- `CSC_KEY_PASSWORD`
- `APPLE_ID`
- `APPLE_APP_SPECIFIC_PASSWORD`
- `APPLE_TEAM_ID`

the build signs with Developer ID **and** submits the app for Apple notarization after packaging.

Partial sets (for example notarization variables without signing variables) cause the build script to exit with an error that names the **missing variable names** only.

## Manual smoke test

1. Open `Kern-*-universal.dmg` and drag **Kern** to **Applications**
2. If the app is not notarized, **right-click → Open** on first launch
3. Confirm macOS does not report the app as damaged
4. Confirm the Kern UI shows **Connected** and the `kernd` version (requires packaged `kernd` launch support in the desktop shell)