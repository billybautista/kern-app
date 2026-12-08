import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  ensureChannelManifests,
  requiredMacManifests,
  verifyMacUpdateManifestFile,
} from "./mac-update-manifests.ts";
import { parseReleaseIdentity, type ReleaseIdentity } from "./release-tag.ts";
import { verifyMacReleaseBundles } from "./verify-mac-release.ts";

const SIGNING_ENV_VARS = ["CSC_LINK", "CSC_KEY_PASSWORD"] as const;
const NOTARIZE_ENV_VARS = [
  "APPLE_ID",
  "APPLE_APP_SPECIFIC_PASSWORD",
  "APPLE_TEAM_ID",
] as const;

export type SigningModeResult = {
  mode: "adhoc" | "developer-id";
  notarize: boolean;
  hardenedRuntime: boolean;
};

class CommandFailed extends Error {
  readonly status: number;

  constructor(status: number) {
    super(`Command failed with status ${status}`);
    this.status = status;
  }
}

function envVarPresent(env: NodeJS.ProcessEnv, name: string): boolean {
  const value = env[name];
  return typeof value === "string" && value.length > 0;
}

function missingNames(
  env: NodeJS.ProcessEnv,
  names: readonly string[],
): string[] {
  return names.filter((name) => !envVarPresent(env, name));
}

function formatMissingVarsMessage(prefix: string, names: string[]): string {
  return `${prefix}: ${names.join(", ")}`;
}

export function resolveSigningMode(env: NodeJS.ProcessEnv): SigningModeResult {
  const signingPresent = SIGNING_ENV_VARS.filter((name) =>
    envVarPresent(env, name),
  );
  const notarizePresent = NOTARIZE_ENV_VARS.filter((name) =>
    envVarPresent(env, name),
  );

  const signingComplete =
    signingPresent.length === SIGNING_ENV_VARS.length &&
    signingPresent.length > 0;
  const notarizeComplete =
    notarizePresent.length === NOTARIZE_ENV_VARS.length &&
    notarizePresent.length > 0;

  if (signingPresent.length > 0 && !signingComplete) {
    throw new Error(
      formatMissingVarsMessage(
        "Incomplete Apple signing environment",
        missingNames(env, SIGNING_ENV_VARS),
      ),
    );
  }

  if (notarizePresent.length > 0 && !notarizeComplete) {
    throw new Error(
      formatMissingVarsMessage(
        "Incomplete Apple notarization environment",
        missingNames(env, NOTARIZE_ENV_VARS),
      ),
    );
  }

  if (notarizeComplete && !signingComplete) {
    throw new Error(
      formatMissingVarsMessage(
        "Notarization requires Developer ID signing variables",
        missingNames(env, SIGNING_ENV_VARS),
      ),
    );
  }

  if (signingComplete) {
    return {
      mode: "developer-id",
      notarize: notarizeComplete,
      hardenedRuntime: true,
    };
  }

  return {
    mode: "adhoc",
    notarize: false,
    hardenedRuntime: false,
  };
}

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const desktopRoot = join(repoRoot, "apps", "desktop");
const packagedAppPath = join(desktopRoot, "dist", "mac-universal", "Kern.app");
const desktopPackagePath = join(desktopRoot, "package.json");
const releaseConfigPath = join(desktopRoot, "electron-builder.release.yml");

export function replacePackageVersion(source: string, version: string): string {
  const pattern = /("version"\s*:\s*")[^"]*(")/;
  if (!pattern.test(source)) {
    throw new Error("apps/desktop/package.json has no version");
  }
  return source.replace(pattern, `$1${version}$2`);
}

export type PreparedDist =
  | { kind: "installer"; signing: SigningModeResult }
  | {
      kind: "release";
      signing: SigningModeResult;
      release: ReleaseIdentity;
    };

export function parseDistArgs(
  argv: readonly string[],
):
  | { kind: "installer" }
  | { kind: "release"; tag: string; repository: string } {
  if (argv.length === 0) {
    return { kind: "installer" };
  }
  let release = false;
  let tag: string | undefined;
  let repository: string | undefined;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--release") {
      release = true;
      continue;
    }
    if (arg === "--version") {
      tag = argv[index + 1];
      index += 1;
      continue;
    }
    if (arg === "--repository") {
      repository = argv[index + 1];
      index += 1;
      continue;
    }
    throw new Error(`Unknown argument ${String(arg)}`);
  }
  if (!release) {
    throw new Error("Pass --release to set --version and --repository");
  }
  if (tag === undefined || repository === undefined) {
    throw new Error("--release requires --version and --repository");
  }
  return { kind: "release", tag, repository };
}

/** Validates the tag, repository, and Apple credential set before any build. */
export function prepareRelease(
  argv: readonly string[],
  env: NodeJS.ProcessEnv,
): PreparedDist {
  const args = parseDistArgs(argv);
  if (args.kind === "installer") {
    return { kind: "installer", signing: resolveSigningMode(env) };
  }
  const release = parseReleaseIdentity(args.tag, args.repository);
  const signing = resolveSigningMode(env);
  // A Developer ID build that is not notarized is still blocked by Gatekeeper,
  // so a release accepts all five Apple variables or none of them.
  if (signing.mode === "developer-id" && !signing.notarize) {
    throw new Error(
      formatMissingVarsMessage(
        "Release builds signed with Developer ID must also be notarized",
        missingNames(env, NOTARIZE_ENV_VARS),
      ),
    );
  }
  return { kind: "release", signing, release };
}

function applyDesktopVersion(version: string): () => void {
  const original = readFileSync(desktopPackagePath, "utf8");
  writeFileSync(desktopPackagePath, replacePackageVersion(original, version));
  return () => {
    writeFileSync(desktopPackagePath, original);
  };
}

function runCommand(
  command: string,
  args: string[],
  options: { cwd?: string; env?: NodeJS.ProcessEnv; inherit?: boolean } = {},
): number | null {
  const result = spawnSync(command, args, {
    cwd: options.cwd ?? repoRoot,
    env: options.env ?? process.env,
    encoding: "utf8",
    stdio: options.inherit ? "inherit" : "pipe",
  });
  return result.status;
}

function runCommandOrExit(
  command: string,
  args: string[],
  options: { cwd?: string; env?: NodeJS.ProcessEnv } = {},
): void {
  const status = runCommand(command, args, { ...options, inherit: true });
  if (status !== 0) {
    throw new CommandFailed(status ?? 1);
  }
}

/** Executables next to the app code that need their own signature. */
const BUNDLED_BINARIES = ["kernd", "kern"] as const;

function signAdhocMacApp(appPath: string): void {
  for (const name of BUNDLED_BINARIES) {
    const binaryPath = join(appPath, "Contents", "Resources", name);
    if (existsSync(binaryPath)) {
      runCommandOrExit("codesign", ["--force", "--sign", "-", binaryPath]);
    }
  }
  runCommandOrExit("codesign", ["--force", "--deep", "--sign", "-", appPath]);
}

function verifyAdhocAppSignature(): void {
  if (!existsSync(packagedAppPath)) {
    process.stderr.write(`Packaged app not found: ${packagedAppPath}\n`);
    throw new CommandFailed(1);
  }
  const status = runCommand(
    "codesign",
    ["--verify", "--deep", "--strict", packagedAppPath],
    { inherit: true },
  );
  if (status !== 0) {
    throw new CommandFailed(status ?? 1);
  }
}

function publishArgs(release: ReleaseIdentity): string[] {
  return [
    "-c.publish.provider=github",
    `-c.publish.owner=${release.owner}`,
    `-c.publish.repo=${release.repo}`,
  ];
}

function runElectronBuilder(
  extraArgs: string[],
  env: NodeJS.ProcessEnv,
  inherit = false,
): number | null {
  return runCommand(
    "pnpm",
    ["--filter", "desktop", "exec", "electron-builder", ...extraArgs],
    { env, inherit },
  );
}

function runElectronBuilderOrExit(
  extraArgs: string[],
  env: NodeJS.ProcessEnv,
): void {
  const status = runElectronBuilder(extraArgs, env, true);
  if (status !== 0) {
    throw new CommandFailed(status ?? 1);
  }
}

function buildAdhoc(env: NodeJS.ProcessEnv): void {
  const adhocEnv: NodeJS.ProcessEnv = {
    ...env,
    CSC_IDENTITY_AUTO_DISCOVERY: "false",
  };

  const directArgs = [
    "--mac",
    "--universal",
    "--publish",
    "never",
    "-c.mac.identity=-",
    "-c.mac.hardenedRuntime=false",
  ];
  const directStatus = runElectronBuilder(directArgs, adhocEnv);
  if (directStatus === 0) {
    signAdhocMacApp(packagedAppPath);
    verifyAdhocAppSignature();
    return;
  }

  const dirStatus = runElectronBuilder(
    [
      "--mac",
      "--dir",
      "--universal",
      "--publish",
      "never",
      "-c.mac.identity=null",
    ],
    adhocEnv,
  );
  if (dirStatus !== 0) {
    throw new CommandFailed(dirStatus ?? 1);
  }

  if (!existsSync(packagedAppPath)) {
    process.stderr.write(
      `Packaged app not found after --dir: ${packagedAppPath}\n`,
    );
    throw new CommandFailed(1);
  }

  signAdhocMacApp(packagedAppPath);
  verifyAdhocAppSignature();

  runCommandOrExit(
    "pnpm",
    [
      "--filter",
      "desktop",
      "exec",
      "electron-builder",
      "--mac",
      "dmg",
      "--universal",
      "--prepackaged",
      packagedAppPath,
      "--publish",
      "never",
    ],
    { env: adhocEnv },
  );
}

function buildDeveloperId(
  signing: SigningModeResult,
  env: NodeJS.ProcessEnv,
): void {
  const args = ["--mac", "--universal", "--publish", "never"];
  if (signing.notarize) {
    args.push("-c.mac.notarize=true");
  }
  runCommandOrExit(
    "pnpm",
    ["--filter", "desktop", "exec", "electron-builder", ...args],
    { env },
  );
}

/**
 * Signs (and notarizes, when configured) one universal app, then builds the
 * DMG and ZIP from that bundle so the updater manifest cannot describe a
 * different binary. Ad-hoc signing happens after electron-builder, which is
 * why the archives are created only after that signature.
 */
async function buildRelease(
  release: ReleaseIdentity,
  signing: SigningModeResult,
  env: NodeJS.ProcessEnv,
): Promise<void> {
  rmSync(join(desktopRoot, "dist"), { recursive: true, force: true });
  // afterPack writes app-update.yml into the .app before codesign. electron-builder
  // itself only does that for dmg/zip targets, which this step does not build.
  const buildEnv: NodeJS.ProcessEnv =
    signing.mode === "adhoc"
      ? { ...env, CSC_IDENTITY_AUTO_DISCOVERY: "false" }
      : env;
  const published = publishArgs(release);
  const dirArgs = [
    "--mac",
    "--dir",
    "--universal",
    "--publish",
    "never",
    ...published,
  ];
  if (signing.mode === "adhoc") {
    dirArgs.push("-c.mac.identity=null", "-c.mac.hardenedRuntime=false");
  } else if (signing.notarize) {
    // Notarize the .app before the DMG and ZIP are created from it.
    dirArgs.push("-c.mac.notarize=true");
  }
  runElectronBuilderOrExit(dirArgs, buildEnv);

  if (!existsSync(packagedAppPath)) {
    process.stderr.write(`Packaged app not found: ${packagedAppPath}\n`);
    throw new CommandFailed(1);
  }
  if (signing.mode === "adhoc") {
    signAdhocMacApp(packagedAppPath);
    verifyAdhocAppSignature();
  } else {
    const status = runCommand("codesign", [
      "--verify",
      "--deep",
      "--strict",
      packagedAppPath,
    ]);
    if (status !== 0) {
      throw new CommandFailed(status ?? 1);
    }
  }

  // Do not sign again. identity=null keeps the bytes that were just verified.
  const packEnv: NodeJS.ProcessEnv = {
    ...buildEnv,
    CSC_IDENTITY_AUTO_DISCOVERY: "false",
  };
  runElectronBuilderOrExit(
    [
      "--config",
      releaseConfigPath,
      "--mac",
      "dmg",
      "zip",
      "--universal",
      "--prepackaged",
      packagedAppPath,
      "--publish",
      "never",
      "-c.mac.identity=null",
      ...published,
    ],
    packEnv,
  );

  const distDir = join(desktopRoot, "dist");
  ensureChannelManifests(distDir);
  for (const manifest of requiredMacManifests()) {
    await verifyMacUpdateManifestFile(distDir, manifest, release.version);
  }
  verifyMacReleaseBundles({
    distDir,
    appPath: packagedAppPath,
    version: release.version,
    signing: signing.mode,
    owner: release.owner,
    repo: release.repo,
  });
}

async function main(): Promise<void> {
  const prepared = prepareRelease(process.argv.slice(2), process.env);
  let restore: (() => void) | null = null;
  try {
    if (prepared.kind === "release") {
      restore = applyDesktopVersion(prepared.release.version);
    }
    runCommandOrExit("bash", [
      join(repoRoot, "scripts", "build-kernd-universal.sh"),
    ]);
    runCommandOrExit("pnpm", ["--filter", "desktop", "build"]);
    if (prepared.kind === "release") {
      await buildRelease(prepared.release, prepared.signing, process.env);
      return;
    }
    if (prepared.signing.mode === "adhoc") {
      buildAdhoc(process.env);
      return;
    }
    buildDeveloperId(prepared.signing, process.env);
  } catch (error) {
    restore?.();
    restore = null;
    if (error instanceof CommandFailed) {
      process.exit(error.status);
    }
    const message = error instanceof Error ? error.message : "dist-mac failed";
    process.stderr.write(`${message}\n`);
    process.exit(1);
  } finally {
    restore?.();
  }
}

const invokedScript = process.argv[1];
const isMain =
  invokedScript !== undefined &&
  resolve(invokedScript) === fileURLToPath(import.meta.url);
if (isMain) {
  void main();
}
