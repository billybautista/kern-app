import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { assertPublicUpdateConfig } from "./mac-update-manifests.ts";

export type ReleaseSignature = "adhoc" | "developer-id";

function run(
  command: string,
  args: string[],
): { status: number | null; stdout: string; stderr: string } {
  const result = spawnSync(command, args, { encoding: "utf8" });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function fail(message: string): never {
  throw new Error(message);
}

function bundleVersion(appPath: string): string {
  const plist = join(appPath, "Contents", "Info.plist");
  const result = run("plutil", [
    "-extract",
    "CFBundleShortVersionString",
    "raw",
    "-o",
    "-",
    plist,
  ]);
  if (result.status !== 0) {
    fail("Could not read CFBundleShortVersionString from the app bundle");
  }
  return result.stdout.trim();
}

/** Executables the app ships in Contents/Resources, each universal and signed. */
const BUNDLED_BINARIES = ["kernd", "kern"] as const;

function assertUniversal(binaryPath: string, name: string): void {
  const result = run("lipo", ["-archs", binaryPath]);
  if (result.status !== 0) {
    fail(`lipo could not read the bundled ${name} architectures`);
  }
  if (!result.stdout.includes("x86_64") || !result.stdout.includes("arm64")) {
    fail(
      `Bundled ${name} is not universal (got: ${result.stdout.trim() || "no output"})`,
    );
  }
}

function assertBundledBinaries(appPath: string): void {
  for (const name of BUNDLED_BINARIES) {
    const binaryPath = join(appPath, "Contents", "Resources", name);
    if (!existsSync(binaryPath)) {
      fail(`Packaged app is missing Contents/Resources/${name}`);
    }
    assertUniversal(binaryPath, name);
    const verify = run("codesign", ["--verify", "--strict", binaryPath]);
    if (verify.status !== 0) {
      fail(`Bundled ${name} is not signed`);
    }
  }
}

function assertSignature(appPath: string, mode: ReleaseSignature): void {
  const verify = run("codesign", ["--verify", "--deep", "--strict", appPath]);
  if (verify.status !== 0) {
    fail(`codesign --verify failed for ${appPath}`);
  }
  const described = run("codesign", ["-dv", appPath]);
  const text = `${described.stdout}\n${described.stderr}`;
  if (mode === "adhoc") {
    if (!text.includes("Signature=adhoc")) {
      fail("Release app is not ad-hoc signed");
    }
    if (text.includes("Authority=Developer ID")) {
      fail("Ad-hoc release was signed with a Developer ID");
    }
    return;
  }
  if (!text.includes("Authority=Developer ID")) {
    fail("Developer ID release is missing Authority=Developer ID");
  }
}

function hashBundle(appPath: string): string {
  const hash = createHash("sha256");
  const visit = (directory: string): void => {
    const entries = readdirSync(directory, { withFileTypes: true });
    entries.sort((left, right) => left.name.localeCompare(right.name));
    for (const entry of entries) {
      const path = join(directory, entry.name);
      const name = relative(appPath, path);
      if (entry.isSymbolicLink()) {
        hash.update(`link\0${name}\0${readlinkSync(path)}\0`);
        continue;
      }
      if (entry.isDirectory()) {
        visit(path);
        continue;
      }
      if (entry.isFile()) {
        hash.update(`file\0${name}\0`);
        hash.update(readFileSync(path));
      }
    }
  };
  visit(appPath);
  return hash.digest("hex");
}

function assertSameBundle(
  actual: string,
  expected: string,
  label: string,
): void {
  if (hashBundle(actual) !== expected) {
    fail(`${label} is not the signed app that was packaged`);
  }
}

function findArtifact(distDir: string, suffix: string): string {
  const matches = readdirSync(distDir).filter(
    (name) => name.startsWith("Kern-") && name.endsWith(suffix),
  );
  const found = matches[0];
  if (found === undefined || matches.length !== 1) {
    fail(`Expected one Kern-*${suffix} in the release directory`);
  }
  return join(distDir, found);
}

function withTempDir(prefix: string, body: (directory: string) => void): void {
  const directory = mkdtempSync(join(tmpdir(), prefix));
  try {
    body(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function assertExtractedApp(
  appPath: string,
  expectedHash: string,
  expectedVersion: string,
  mode: ReleaseSignature,
  label: string,
): void {
  assertSameBundle(appPath, expectedHash, label);
  if (bundleVersion(appPath) !== expectedVersion) {
    fail(`${label} version does not match the release`);
  }
  assertBundledBinaries(appPath);
  assertSignature(appPath, mode);
  if (!existsSync(join(appPath, "Contents", "Resources", "app-update.yml"))) {
    fail(`${label} is missing app-update.yml`);
  }
}

export function verifyMacReleaseBundles(input: {
  distDir: string;
  appPath: string;
  version: string;
  signing: ReleaseSignature;
  owner: string;
  repo: string;
}): void {
  if (bundleVersion(input.appPath) !== input.version) {
    fail(
      `Packaged app version does not match ${input.version}. The desktop version must be applied before electron-vite builds.`,
    );
  }
  assertBundledBinaries(input.appPath);
  assertSignature(input.appPath, input.signing);

  const updateConfigPath = join(
    input.appPath,
    "Contents",
    "Resources",
    "app-update.yml",
  );
  if (!existsSync(updateConfigPath)) {
    fail("Packaged app is missing app-update.yml");
  }
  assertPublicUpdateConfig(readFileSync(updateConfigPath, "utf8"), {
    owner: input.owner,
    repo: input.repo,
  });

  const expectedHash = hashBundle(input.appPath);
  const zipPath = findArtifact(input.distDir, ".zip");
  withTempDir("kern-release-zip-", (directory) => {
    const extracted = run("ditto", ["-x", "-k", zipPath, directory]);
    if (extracted.status !== 0) {
      fail("Could not extract the update ZIP");
    }
    assertExtractedApp(
      join(directory, "Kern.app"),
      expectedHash,
      input.version,
      input.signing,
      "Update ZIP",
    );
  });

  const dmgPath = findArtifact(input.distDir, ".dmg");
  const mount = mkdtempSync(join(tmpdir(), "kern-release-dmg-"));
  const attached = run("hdiutil", [
    "attach",
    "-nobrowse",
    "-readonly",
    "-mountpoint",
    mount,
    dmgPath,
  ]);
  if (attached.status !== 0) {
    rmSync(mount, { recursive: true, force: true });
    fail("Could not mount the DMG to verify the bundle");
  }
  try {
    assertExtractedApp(
      join(mount, "Kern.app"),
      expectedHash,
      input.version,
      input.signing,
      "DMG",
    );
  } finally {
    run("hdiutil", ["detach", mount]);
    rmSync(mount, { recursive: true, force: true });
  }
}
