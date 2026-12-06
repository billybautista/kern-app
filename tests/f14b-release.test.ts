import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { prepareRelease, replacePackageVersion } from "../scripts/dist-mac.ts";
import {
  ensureChannelManifests,
  MAC_BETA_MANIFEST,
  MAC_STABLE_MANIFEST,
  parseMacUpdateManifest,
  verifyMacUpdateManifestFile,
} from "../scripts/mac-update-manifests.ts";
import {
  decideReleaseUpload,
  listReleaseAssetPaths,
  redactGithubOutput,
} from "../scripts/publish-github-release.ts";
import {
  parseReleaseIdentity,
  parseReleaseTag,
  parseRepository,
} from "../scripts/release-tag.ts";

const workflow = readFileSync(
  new URL("../.github/workflows/release.yml", import.meta.url),
  "utf8",
);

describe("release tags", () => {
  it("accepts a stable tag and a numbered beta", () => {
    expect(parseReleaseTag("v1.2.3")).toEqual({
      tag: "v1.2.3",
      version: "1.2.3",
      channel: "stable",
      prerelease: false,
    });
    expect(parseReleaseTag("v1.2.3-beta.0")).toMatchObject({
      version: "1.2.3-beta.0",
      channel: "beta",
      prerelease: true,
    });
    expect(parseReleaseTag("v0.1.1-beta.2").version).toBe("0.1.1-beta.2");
  });

  it("rejects tags that are not vX.Y.Z or vX.Y.Z-beta.N", () => {
    for (const tag of [
      "v1.2.3-beta",
      "v1.2.3-alpha.1",
      "v01.2.3",
      "1.2.3",
      "main",
      "v1.2",
      "v1.2.3-beta.01",
    ]) {
      expect(() => parseReleaseTag(tag)).toThrow(/Invalid release tag/);
    }
  });

  it("parses owner/name and rejects anything else", () => {
    expect(parseRepository("kern-test/kern.app")).toEqual({
      owner: "kern-test",
      repo: "kern.app",
    });
    expect(() => parseRepository("kern")).toThrow(/owner\/name/);
    expect(() => parseRepository("a/b/c")).toThrow(/owner\/name/);
    expect(parseReleaseIdentity("v0.1.0", "Kern/app")).toMatchObject({
      version: "0.1.0",
      owner: "Kern",
      repo: "app",
      prerelease: false,
    });
  });
});

describe("release preparation", () => {
  it("keeps an empty argv on the F-06 installer path", () => {
    expect(prepareRelease([], {}).kind).toBe("installer");
  });

  it("fails an invalid tag before inspecting Apple credentials", () => {
    expect(() =>
      prepareRelease(
        ["--release", "--version", "v1.2.3-beta", "--repository", "kern/app"],
        {
          CSC_LINK: "not-a-real-certificate",
        },
      ),
    ).toThrow(/Invalid release tag/);
  });

  it("names the missing signing variable and does not echo its value", () => {
    const secret = "super-secret-p12-password";
    expect(() =>
      prepareRelease(
        ["--release", "--version", "v1.2.3", "--repository", "kern/app"],
        {
          CSC_LINK: "cert-bytes",
          CSC_KEY_PASSWORD: "",
          APPLE_ID: secret,
        },
      ),
    ).toThrow(/CSC_KEY_PASSWORD/);
    try {
      prepareRelease(
        ["--release", "--version", "v1.2.3", "--repository", "kern/app"],
        {
          CSC_LINK: "cert-bytes",
          APPLE_APP_SPECIFIC_PASSWORD: secret,
        },
      );
      throw new Error("expected a partial signing set to fail");
    } catch (error) {
      const message = error instanceof Error ? error.message : "";
      expect(message).toContain("CSC_KEY_PASSWORD");
      expect(message).not.toContain(secret);
      expect(message).not.toContain("cert-bytes");
    }
  });

  it("rejects a Developer ID release without notarization variables", () => {
    const password = "p12-password-value";
    let message = "";
    try {
      prepareRelease(
        ["--release", "--version", "v1.2.3", "--repository", "kern/app"],
        { CSC_LINK: "cert-bytes", CSC_KEY_PASSWORD: password },
      );
    } catch (error) {
      message = error instanceof Error ? error.message : "";
    }
    expect(message).toContain("APPLE_ID");
    expect(message).toContain("APPLE_APP_SPECIFIC_PASSWORD");
    expect(message).toContain("APPLE_TEAM_ID");
    expect(message).not.toContain(password);
    expect(message).not.toContain("cert-bytes");
  });

  it("keeps a signed but not notarized build on the F-06 installer path", () => {
    const prepared = prepareRelease([], {
      CSC_LINK: "cert-bytes",
      CSC_KEY_PASSWORD: "p12-password-value",
    });
    expect(prepared.kind).toBe("installer");
    expect(prepared.signing).toMatchObject({
      mode: "developer-id",
      notarize: false,
    });
  });

  it("replaces only the package version", () => {
    const source =
      '{\n  "name": "desktop",\n  "version": "0.0.0",\n  "private": true\n}\n';
    expect(replacePackageVersion(source, "0.1.1-beta.1")).toContain(
      '"version": "0.1.1-beta.1"',
    );
    expect(replacePackageVersion(source, "0.1.1")).toContain(
      '"name": "desktop"',
    );
  });
});

const require = createRequire(import.meta.url);
const writeMacUpdateConfig =
  require("../scripts/write-mac-update-config.cjs") as (context: {
    electronPlatformName: string;
    appOutDir: string;
    packager: {
      config: { publish?: { provider: string; owner?: string; repo?: string } };
      appInfo: { productFilename: string; updaterCacheDirName: string };
    };
  }) => Promise<void>;

describe("mac update config hook", () => {
  it("writes the public GitHub feed and skips a build with no owner", async () => {
    const dir = mkdtempSync(join(tmpdir(), "kern-update-config-"));
    const app = join(dir, "Kern.app");
    mkdirSync(join(app, "Contents"), { recursive: true });
    const packager = {
      config: {
        publish: { provider: "github", owner: "kern-test", repo: "kern" },
      },
      appInfo: {
        productFilename: "Kern",
        updaterCacheDirName: "desktop-updater",
      },
    };
    try {
      await writeMacUpdateConfig({
        electronPlatformName: "darwin",
        appOutDir: dir,
        packager,
      });
      const raw = readFileSync(
        join(app, "Contents", "Resources", "app-update.yml"),
        "utf8",
      );
      expect(raw).toContain("provider: github");
      expect(raw).toContain("owner: kern-test");
      expect(raw).toContain("repo: kern");
      expect(raw).not.toMatch(/token/i);
      await writeMacUpdateConfig({
        electronPlatformName: "darwin",
        appOutDir: dir,
        packager: { ...packager, config: {} },
      });
      expect(
        readFileSync(
          join(app, "Contents", "Resources", "app-update.yml"),
          "utf8",
        ),
      ).toContain("owner: kern-test");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("mac update manifests", () => {
  it("publishes the filenames electron-updater 6.8 requests on macOS", () => {
    expect(MAC_STABLE_MANIFEST).toBe("latest-mac.yml");
    expect(MAC_BETA_MANIFEST).toBe("beta-mac.yml");
  });

  it("checks size and sha512 and rejects a mismatch", async () => {
    const dir = mkdtempSync(join(tmpdir(), "kern-manifest-"));
    try {
      const body = Buffer.from("kern-update-zip");
      const sha512 = createHash("sha512").update(body).digest("base64");
      writeFileSync(join(dir, "Kern-0.1.1-universal-mac.zip"), body);
      const manifest = [
        "version: 0.1.1",
        "files:",
        "  - url: Kern-0.1.1-universal-mac.zip",
        `    sha512: ${sha512}`,
        `    size: ${body.length}`,
        "",
      ].join("\n");
      expect(parseMacUpdateManifest(manifest).files[0]?.sha512).toBe(sha512);
      writeFileSync(join(dir, MAC_STABLE_MANIFEST), manifest);
      await verifyMacUpdateManifestFile(dir, MAC_STABLE_MANIFEST, "0.1.1");

      writeFileSync(
        join(dir, MAC_STABLE_MANIFEST),
        manifest.replace(`size: ${body.length}`, "size: 1"),
      );
      await expect(
        verifyMacUpdateManifestFile(dir, MAC_STABLE_MANIFEST, "0.1.1"),
      ).rejects.toThrow(/size/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("copies one builder manifest to both channel names", () => {
    const dir = mkdtempSync(join(tmpdir(), "kern-channels-"));
    try {
      writeFileSync(join(dir, MAC_BETA_MANIFEST), "version: 0.1.1-beta.1\n");
      const written = ensureChannelManifests(dir);
      expect(written.sort()).toEqual(
        [MAC_BETA_MANIFEST, MAC_STABLE_MANIFEST].sort(),
      );
      expect(readFileSync(join(dir, MAC_STABLE_MANIFEST), "utf8")).toBe(
        readFileSync(join(dir, MAC_BETA_MANIFEST), "utf8"),
      );
      writeFileSync(join(dir, MAC_STABLE_MANIFEST), "version: other\n");
      expect(() => ensureChannelManifests(dir)).toThrow(/disagree/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("GitHub release upload", () => {
  it("creates, replaces a draft, and refuses a published release", () => {
    expect(decideReleaseUpload(null)).toBe("create");
    expect(decideReleaseUpload({ isDraft: true })).toBe("replace-draft");
    expect(decideReleaseUpload({ isDraft: false })).toBe("refuse");
  });

  it("lists the dmg, zip, blockmaps, and both manifests", () => {
    const dir = mkdtempSync(join(tmpdir(), "kern-assets-"));
    try {
      mkdirSync(dir, { recursive: true });
      for (const name of [
        "Kern-0.1.1-universal.dmg",
        "Kern-0.1.1-universal.dmg.blockmap",
        "Kern-0.1.1-universal-mac.zip",
        "Kern-0.1.1-universal-mac.zip.blockmap",
        MAC_STABLE_MANIFEST,
        MAC_BETA_MANIFEST,
        "builder-debug.yml",
      ]) {
        writeFileSync(join(dir, name), name);
      }
      const paths = listReleaseAssetPaths(dir).map((path) =>
        path.split("/").pop(),
      );
      expect(paths).toContain("Kern-0.1.1-universal.dmg");
      expect(paths).toContain("Kern-0.1.1-universal-mac.zip");
      expect(paths).toContain(MAC_STABLE_MANIFEST);
      expect(paths).toContain(MAC_BETA_MANIFEST);
      expect(paths?.join("\n")).not.toContain("builder-debug.yml");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("redacts GitHub token shapes", () => {
    const redacted = redactGithubOutput(
      "failed ghp_abc123XYZ and ghs_tokenvalue",
    );
    expect(redacted).not.toContain("ghp_abc123XYZ");
    expect(redacted).not.toContain("ghs_tokenvalue");
    expect(redacted).toContain("<redacted>");
  });
});

describe("release workflow", () => {
  it("publishes only on v* tags, after validation, with secrets split by step", () => {
    expect(workflow).toContain("tags:");
    expect(workflow).toContain('"v*"');
    expect(workflow).not.toMatch(/branches:/);
    expect(workflow).toContain("runs-on: macos-latest");
    expect(workflow).toContain("contents: write");
    expect(workflow).toContain("aarch64-apple-darwin");
    expect(workflow).toContain("x86_64-apple-darwin");
    expect(workflow).toContain("pnpm/action-setup@v4");
    expect(workflow).toContain("actions/setup-node@v4");
    expect(workflow).toContain("node-version-file: .nvmrc");
    expect(workflow).toContain("pnpm install --frozen-lockfile");

    const validateAt = workflow.indexOf("scripts/release-tag.ts --check");
    const compileAt = workflow.indexOf("rustup toolchain install");
    const packageAt = workflow.indexOf("Package macOS release");
    const publishAt = workflow.indexOf("Publish GitHub release");
    expect(validateAt).toBeGreaterThan(0);
    expect(validateAt).toBeLessThan(compileAt);
    expect(packageAt).toBeLessThan(publishAt);

    const packageStep = workflow.slice(packageAt, publishAt);
    const publishStep = workflow.slice(publishAt);
    for (const name of [
      "CSC_LINK",
      "CSC_KEY_PASSWORD",
      "APPLE_ID",
      "APPLE_APP_SPECIFIC_PASSWORD",
      "APPLE_TEAM_ID",
    ]) {
      expect(packageStep).toContain(name);
      expect(publishStep).not.toContain(name);
    }
    expect(packageStep).not.toContain("GH_TOKEN");
    expect(publishStep).toContain("GH_TOKEN:");
    expect(publishStep).toContain("github.token");
    expect(packageStep).toContain("dist-mac.ts --release");
    expect(publishStep).toContain("publish-github-release.ts");
    expect(workflow).not.toMatch(/branches:/);
  });
});
