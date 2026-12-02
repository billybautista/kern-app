import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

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
    process.exit(status ?? 1);
  }
}

function signAdhocMacApp(appPath: string): void {
  const kerndPath = join(appPath, "Contents", "Resources", "kernd");
  if (existsSync(kerndPath)) {
    runCommandOrExit("codesign", ["--force", "--sign", "-", kerndPath]);
  }
  runCommandOrExit("codesign", ["--force", "--deep", "--sign", "-", appPath]);
}

function verifyAdhocAppSignature(): void {
  if (!existsSync(packagedAppPath)) {
    process.stderr.write(`Packaged app not found: ${packagedAppPath}\n`);
    process.exit(1);
  }
  const status = runCommand(
    "codesign",
    ["--verify", "--deep", "--strict", packagedAppPath],
    { inherit: true },
  );
  if (status !== 0) {
    process.exit(status ?? 1);
  }
}

function runElectronBuilder(
  extraArgs: string[],
  env: NodeJS.ProcessEnv,
): number | null {
  return runCommand(
    "pnpm",
    ["--filter", "desktop", "exec", "electron-builder", ...extraArgs],
    { env },
  );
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
    process.exit(dirStatus ?? 1);
  }

  if (!existsSync(packagedAppPath)) {
    process.stderr.write(
      `Packaged app not found after --dir: ${packagedAppPath}\n`,
    );
    process.exit(1);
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

function main(): void {
  const signing = resolveSigningMode(process.env);

  runCommandOrExit("bash", [
    join(repoRoot, "scripts", "build-kernd-universal.sh"),
  ]);
  runCommandOrExit("pnpm", ["--filter", "desktop", "build"]);

  if (signing.mode === "adhoc") {
    buildAdhoc(process.env);
    return;
  }

  buildDeveloperId(signing, process.env);
}

const invokedScript = process.argv[1];
const isMain =
  invokedScript !== undefined &&
  resolve(invokedScript) === fileURLToPath(import.meta.url);
if (isMain) {
  main();
}
