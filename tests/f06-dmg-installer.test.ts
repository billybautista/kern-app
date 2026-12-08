import { spawnSync } from "node:child_process";
import {
  accessSync,
  constants,
  existsSync,
  readdirSync,
  readFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";
import { resolveSigningMode } from "../scripts/dist-mac.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const desktopDist = join(repoRoot, "apps", "desktop", "dist");
const packagedApp = join(desktopDist, "mac-universal", "Kern.app");
const bundledKernd = join(packagedApp, "Contents", "Resources", "kernd");
const bundledKern = join(packagedApp, "Contents", "Resources", "kern");

const APPLE_ENV_VARS = [
  "CSC_LINK",
  "CSC_KEY_PASSWORD",
  "APPLE_ID",
  "APPLE_APP_SPECIFIC_PASSWORD",
  "APPLE_TEAM_ID",
  "CSC_NAME",
] as const;

function envWithoutAppleVars(): NodeJS.ProcessEnv {
  const copy = { ...process.env };
  for (const name of APPLE_ENV_VARS) {
    delete copy[name];
  }
  return copy;
}

function run(
  command: string,
  args: string[],
  options: { env?: NodeJS.ProcessEnv; cwd?: string } = {},
): { status: number | null; stdout: string; stderr: string } {
  const result = spawnSync(command, args, {
    cwd: options.cwd ?? repoRoot,
    encoding: "utf8",
    env: options.env ?? process.env,
  });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function globDmgFiles(): string[] {
  if (!existsSync(desktopDist)) {
    return [];
  }
  return readdirSync(desktopDist).filter((name: string) =>
    /^Kern-.*\.dmg$/.test(name),
  );
}

const isDarwin = process.platform === "darwin";

describe.skipIf(!isDarwin)("F-06 DMG installer", () => {
  let distMacStatus: number | null = null;

  beforeAll(
    async () => {
      const result = spawnSync("pnpm", ["dist:mac"], {
        cwd: repoRoot,
        encoding: "utf8",
        env: envWithoutAppleVars(),
        stdio: "pipe",
      });
      distMacStatus = result.status;
      if (result.status !== 0) {
        process.stderr.write(result.stdout ?? "");
        process.stderr.write(result.stderr ?? "");
      }
    },
    30 * 60 * 1000,
  );

  it("@AC-1 pnpm dist:mac produces Kern-*.dmg and Kern.app", () => {
    expect(distMacStatus).toBe(0);
    const dmgs = globDmgFiles();
    expect(dmgs.length).toBeGreaterThan(0);
    expect(existsSync(packagedApp)).toBe(true);
  });

  it("@AC-2 bundled kernd is a universal executable", () => {
    expect(existsSync(bundledKernd)).toBe(true);
    accessSync(bundledKernd, constants.X_OK);
    const lipo = run("lipo", ["-archs", bundledKernd]);
    expect(lipo.status).toBe(0);
    expect(lipo.stdout).toContain("x86_64");
    expect(lipo.stdout).toContain("arm64");
  });

  it("@AC-2 bundled kern is a universal, signed executable next to kernd", () => {
    expect(existsSync(bundledKern)).toBe(true);
    accessSync(bundledKern, constants.X_OK);
    const lipo = run("lipo", ["-archs", bundledKern]);
    expect(lipo.status).toBe(0);
    expect(lipo.stdout).toContain("x86_64");
    expect(lipo.stdout).toContain("arm64");
    expect(run("codesign", ["--verify", "--strict", bundledKern]).status).toBe(
      0,
    );
  });

  it("@AC-3 ad-hoc signing verifies without Developer ID", () => {
    expect(distMacStatus).toBe(0);
    const dv = run("codesign", ["-dv", packagedApp]);
    const combined = `${dv.stdout}\n${dv.stderr}`;
    expect(combined).toContain("Signature=adhoc");
    expect(combined).not.toContain("Authority=Developer ID");

    const verifyApp = run("codesign", [
      "--verify",
      "--deep",
      "--strict",
      packagedApp,
    ]);
    expect(verifyApp.status).toBe(0);

    const verifyKernd = run("codesign", [
      "--verify",
      "--deep",
      "--strict",
      bundledKernd,
    ]);
    expect(verifyKernd.status).toBe(0);
  });

  it("@AC-4 docs/release.md documents build and signing", () => {
    const docPath = join(repoRoot, "docs", "release.md");
    expect(existsSync(docPath)).toBe(true);
    const text = readFileSync(docPath, "utf8");
    expect(text).toContain("pnpm dist:mac");
    expect(text).toContain("lipo");
    expect(text).toContain("ad-hoc");
    expect(text).toContain("Developer ID");
    expect(text).toContain("notariz");
    for (const name of [
      "CSC_LINK",
      "CSC_KEY_PASSWORD",
      "APPLE_ID",
      "APPLE_APP_SPECIFIC_PASSWORD",
      "APPLE_TEAM_ID",
    ]) {
      expect(text).toContain(name);
    }
  });
});

describe("resolveSigningMode", () => {
  it("@AC-5 no Apple variables → ad-hoc, no notarization, hardenedRuntime false", () => {
    const mode = resolveSigningMode({});
    expect(mode).toEqual({
      mode: "adhoc",
      notarize: false,
      hardenedRuntime: false,
    });
  });

  it("@AC-5 CSC_LINK + CSC_KEY_PASSWORD → developer-id, hardenedRuntime true, no notarization", () => {
    const mode = resolveSigningMode({
      CSC_LINK: "present",
      CSC_KEY_PASSWORD: "present",
    });
    expect(mode).toEqual({
      mode: "developer-id",
      notarize: false,
      hardenedRuntime: true,
    });
  });

  it("@AC-5 all five variables → developer-id with notarization", () => {
    const mode = resolveSigningMode({
      CSC_LINK: "present",
      CSC_KEY_PASSWORD: "present",
      APPLE_ID: "present",
      APPLE_APP_SPECIFIC_PASSWORD: "present",
      APPLE_TEAM_ID: "present",
    });
    expect(mode).toEqual({
      mode: "developer-id",
      notarize: true,
      hardenedRuntime: true,
    });
  });

  it("@AC-5 partial signing variables throw naming missing vars", () => {
    expect(() => resolveSigningMode({ CSC_LINK: "only-one" })).toThrow(
      /CSC_KEY_PASSWORD/,
    );
    expect(() => resolveSigningMode({ CSC_LINK: "only-one" })).toThrow(
      /Incomplete Apple signing/,
    );
  });

  it("@AC-5 partial notarization variables throw naming missing vars", () => {
    expect(() =>
      resolveSigningMode({
        CSC_LINK: "a",
        CSC_KEY_PASSWORD: "b",
        APPLE_ID: "c",
      }),
    ).toThrow(/APPLE_APP_SPECIFIC_PASSWORD|APPLE_TEAM_ID/);
  });

  it("@AC-5 notarization without signing throws", () => {
    expect(() =>
      resolveSigningMode({
        APPLE_ID: "a",
        APPLE_APP_SPECIFIC_PASSWORD: "b",
        APPLE_TEAM_ID: "c",
      }),
    ).toThrow(/Notarization requires Developer ID signing/);
    expect(() =>
      resolveSigningMode({
        APPLE_ID: "a",
        APPLE_APP_SPECIFIC_PASSWORD: "b",
        APPLE_TEAM_ID: "c",
      }),
    ).toThrow(/CSC_LINK/);
  });
});
