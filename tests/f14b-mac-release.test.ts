import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";
import {
  MAC_BETA_MANIFEST,
  MAC_STABLE_MANIFEST,
} from "../scripts/mac-update-manifests.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const distDir = join(repoRoot, "apps", "desktop", "dist");
const appPath = join(distDir, "mac-universal", "Kern.app");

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

describe.skipIf(process.platform !== "darwin")(
  "F-14b macOS release artifacts",
  () => {
    let status: number | null = null;

    beforeAll(
      () => {
        const result = spawnSync(
          "node",
          [
            "scripts/dist-mac.ts",
            "--release",
            "--version",
            "v0.1.1-beta.1",
            "--repository",
            "kern-test/kern",
          ],
          {
            cwd: repoRoot,
            encoding: "utf8",
            env: envWithoutAppleVars(),
            stdio: "pipe",
            maxBuffer: 32 * 1024 * 1024,
          },
        );
        status = result.status;
        if (result.status !== 0) {
          process.stderr.write(result.stdout ?? "");
          process.stderr.write(result.stderr ?? "");
        }
        // A full release build does everything F-06's dist:mac does plus the ZIP
        // and manifests, so it gets at least the same budget.
      },
      30 * 60 * 1000,
    );

    it("builds one ad-hoc universal bundle and matching update files", () => {
      expect(status).toBe(0);
      const names = readdirSync(distDir);
      expect(names.some((name) => name.endsWith(".dmg"))).toBe(true);
      expect(
        names.some(
          (name) => name.endsWith(".zip") && !name.endsWith(".blockmap"),
        ),
      ).toBe(true);
      expect(names).toContain(MAC_STABLE_MANIFEST);
      expect(names).toContain(MAC_BETA_MANIFEST);
      expect(readFileSync(join(distDir, MAC_STABLE_MANIFEST), "utf8")).toBe(
        readFileSync(join(distDir, MAC_BETA_MANIFEST), "utf8"),
      );

      const plist = join(appPath, "Contents", "Info.plist");
      expect(existsSync(plist)).toBe(true);
      const version = spawnSync(
        "plutil",
        ["-extract", "CFBundleShortVersionString", "raw", plist],
        {
          encoding: "utf8",
        },
      );
      expect(version.stdout.trim()).toBe("0.1.1-beta.1");

      const updateConfig = readFileSync(
        join(appPath, "Contents", "Resources", "app-update.yml"),
        "utf8",
      );
      expect(updateConfig).toContain("provider: github");
      expect(updateConfig).toContain("owner: kern-test");
      expect(updateConfig).toContain("repo: kern");
      expect(updateConfig).not.toMatch(/token:/i);

      const signature = spawnSync("codesign", ["-dv", "--verbose=4", appPath], {
        encoding: "utf8",
      });
      const details = `${signature.stdout}\n${signature.stderr}`;
      expect(details).toContain("Signature=adhoc");
      expect(details).not.toContain("Authority=Developer ID");
    });
  },
);
