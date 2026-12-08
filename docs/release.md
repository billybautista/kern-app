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

1. Cross-compiles `kernd` and the `kern` command line client for Apple Silicon and Intel, then merges each with `lipo` into `target/universal-apple-darwin/release/`
2. Builds the Electron app with `electron-vite`
3. Packages a universal `Kern.app` and a DMG with `electron-builder`

### Artifacts

| Path | Description |
|------|-------------|
| `apps/desktop/dist/Kern-<version>-universal.dmg` | Installer |
| `apps/desktop/dist/mac-universal/Kern.app` | Universal application bundle |
| `Kern.app/Contents/Resources/kernd` | Universal `kernd` binary bundled with the app |
| `Kern.app/Contents/Resources/kern` | Universal `kern` command line client, next to `kernd`; settings offer a `/usr/local/bin/kern` symlink to it |

Verify the bundled daemon:

```bash
lipo -archs apps/desktop/dist/mac-universal/Kern.app/Contents/Resources/kernd
```

Expected output includes `x86_64` and `arm64`. The same goes for `Contents/Resources/kern`.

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
codesign --verify --deep --strict apps/desktop/dist/mac-universal/Kern.app/Contents/Resources/kern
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

## Publishing from a tag

GitHub Actions publishes a macOS release only when a tag is pushed. A branch push does not run `.github/workflows/release.yml`.

| Tag | GitHub release | Installed channel |
|-----|----------------|-------------------|
| `vX.Y.Z` | Stable release | Stable (`latest-mac.yml` only) |
| `vX.Y.Z-beta.N` | Prerelease | Beta (`beta-mac.yml`, then `latest-mac.yml` if that file is absent) |

`X`, `Y`, `Z`, and `N` are numbers without leading zeros. `v1.2.3-beta` (no number), `v1.2.3-alpha.1`, and `v01.2.3` fail the workflow before compilation. The version shown in the app, `Info.plist`, and the update manifests is the tag without the leading `v`.

The installed version picks the channel. Installing a beta DMG enters the beta channel. Installing a later stable DMG returns to the stable channel. There is no channel preference screen.

### Release artifacts

The release build produces one signed universal bundle and then archives that same bundle as a DMG and a ZIP. Both archives, their blockmaps, and both manifests are published together. The manifests are checked before the release becomes visible: every referenced file must exist and match the recorded size and SHA-512.

| Artifact | Role |
|----------|------|
| `Kern-<version>-universal.dmg` | Installer |
| `Kern-<version>-universal-mac.zip` | Update payload |
| `*.dmg.blockmap` and `*.zip.blockmap` | Differential metadata when electron-builder emits them |
| `latest-mac.yml` | Stable update manifest |
| `beta-mac.yml` | Beta update manifest (same bytes as the stable manifest for that tag) |

The workflow uploads the full set to a draft, then publishes it. A tag that already has a published release is left untouched. A leftover draft can be replaced.

### Local release build

`pnpm dist:mac` stays the F-06 installer: a DMG only, ad-hoc when Apple credentials are absent. The release mode is separate:

```bash
node scripts/dist-mac.ts --release --version v0.1.1 --repository owner/repo
```

`--version` is the tag, including `v`. `--repository` is `owner/name`. The script writes that version into `apps/desktop/package.json` before `electron-vite` and restores the file afterwards. It does not publish.

### Signing in CI

The packaging step is the only step that receives the Apple secrets, by name:

- `CSC_LINK`
- `CSC_KEY_PASSWORD`
- `APPLE_ID`
- `APPLE_APP_SPECIFIC_PASSWORD`
- `APPLE_TEAM_ID`

| Credentials | Result |
|-------------|--------|
| All five set | Developer ID signature and notarization of the app bundle before the DMG and ZIP |
| All five absent | Ad-hoc signature (`identity "-"`). Notarization is not run |
| Any partial set | The job fails before publishing. The error lists missing variable names only |

The publish step receives only `GH_TOKEN`, taken from the Actions token (`github.token`). Do not put certificate values or tokens in the repository.

Ad-hoc builds and Developer ID builds must use separate GitHub Releases feeds. macOS checks the candidate signature against the installed app, so an ad-hoc update cannot replace a Developer ID install (and the reverse also fails).

Verify a Developer ID build before asking anyone to install it:

```bash
codesign --verify --deep --strict "apps/desktop/dist/mac-universal/Kern.app"
xcrun stapler validate "apps/desktop/dist/mac-universal/Kern.app"
```

### Data directory and migrations

The desktop app and `kernd` share `~/Library/Application Support/app.kern.desktop`. An update does not move or replace that directory. The new `kernd` opens the existing SQLite database and applies pending migrations before it prints the ready line. F-14b does not add a schema change.

Kern asks before restarting. If any workspace has a feature in `running`, the dialog warns that the restart can interrupt it. Postponing leaves `kernd` running and the download pending. Quitting the app normally does not install the update. If Kern cannot confirm feature activity, it does not stop `kernd` and does not install.

### Manual update from v0.1.0 to v0.1.1

Use a test repository whose GitHub Releases are public, and sign both builds with the same Developer ID. Do not mix this feed with an ad-hoc feed.

1. Publish `v0.1.0` and install `Kern-0.1.0-universal.dmg`. Launch it once so it creates the data directory. Create or open a workspace you can recognize later.
2. Confirm the app version is `0.1.0` and the UI shows **Connected**.
3. Publish `v0.1.1` from the same repository and the same signing identity. The release must include the DMG, the universal ZIP, the blockmaps, `latest-mac.yml`, and `beta-mac.yml`.
4. Relaunch the `v0.1.0` app, or choose **Buscar actualizaciones…**. When the download finishes, choose **Reiniciar e instalar**.
5. Confirm the running version is `0.1.1`, the UI shows **Connected** to the new `kernd`, and the workspace from step 1 is still there.

A beta check uses `v0.1.1-beta.1` (a prerelease) and a beta installation of an earlier `vX.Y.Z-beta.N`. The stable app must not offer that beta.