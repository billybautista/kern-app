import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { requiredMacManifests } from "./mac-update-manifests.ts";
import { parseReleaseTag } from "./release-tag.ts";

export type ExistingRelease = { isDraft: boolean };

/** A published release is left untouched. A draft from a failed run can be replaced. */
export function decideReleaseUpload(
  existing: ExistingRelease | null,
): "create" | "replace-draft" | "refuse" {
  if (existing === null) {
    return "create";
  }
  if (existing.isDraft) {
    return "replace-draft";
  }
  return "refuse";
}

export function listReleaseAssetPaths(distDir: string): string[] {
  const names = readdirSync(distDir).filter((name) => {
    if (name.startsWith("builder-")) {
      return false;
    }
    return (
      name.endsWith(".dmg") ||
      name.endsWith(".zip") ||
      name.endsWith(".blockmap") ||
      requiredMacManifests().includes(name)
    );
  });
  const hasDmg = names.some(
    (name) => name.endsWith(".dmg") && !name.endsWith(".blockmap"),
  );
  const hasZip = names.some(
    (name) => name.endsWith(".zip") && !name.endsWith(".blockmap"),
  );
  if (!hasDmg || !hasZip) {
    throw new Error("Release assets are missing the DMG or the update ZIP");
  }
  for (const manifest of requiredMacManifests()) {
    if (!names.includes(manifest)) {
      throw new Error(`Release assets are missing ${manifest}`);
    }
  }
  return names.map((name) => join(distDir, name));
}

export function redactGithubOutput(text: string): string {
  return text
    .replace(/ghs_[A-Za-z0-9_]+/g, "ghs_<redacted>")
    .replace(/github_pat_[A-Za-z0-9_]+/g, "github_pat_<redacted>")
    .replace(/ghp_[A-Za-z0-9_]+/g, "ghp_<redacted>");
}

function runGh(args: string[]): {
  status: number | null;
  stdout: string;
  stderr: string;
} {
  const result = spawnSync("gh", args, { encoding: "utf8" });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function viewRelease(tag: string): ExistingRelease | null {
  const result = runGh(["release", "view", tag, "--json", "isDraft"]);
  if (result.status !== 0) {
    if (/not found|404/i.test(result.stderr)) {
      return null;
    }
    process.stderr.write(
      `${redactGithubOutput(result.stderr || "Could not query the GitHub release.")}\n`,
    );
    process.exit(result.status ?? 1);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(result.stdout);
  } catch {
    process.stderr.write("Unexpected response from gh release view.\n");
    process.exit(1);
  }
  if (
    typeof parsed !== "object" ||
    parsed === null ||
    !("isDraft" in parsed) ||
    typeof parsed.isDraft !== "boolean"
  ) {
    process.stderr.write("Unexpected response from gh release view.\n");
    process.exit(1);
  }
  return { isDraft: parsed.isDraft };
}

function publishDraft(tag: string, prerelease: boolean): void {
  const args = ["release", "edit", tag, "--draft=false"];
  if (prerelease) {
    args.push("--prerelease", "--latest=false");
  } else {
    args.push("--prerelease=false", "--latest");
  }
  const result = runGh(args);
  if (result.status !== 0) {
    process.stderr.write(
      `${redactGithubOutput(result.stderr || "Could not publish the GitHub release.")}\n`,
    );
    process.exit(result.status ?? 1);
  }
}

function main(): void {
  const argv = process.argv.slice(2);
  let tag: string | undefined;
  let distDir: string | undefined;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--tag") {
      tag = argv[index + 1];
      index += 1;
      continue;
    }
    if (arg === "--dir") {
      distDir = argv[index + 1];
      index += 1;
      continue;
    }
    process.stderr.write(`Unknown argument ${String(arg)}\n`);
    process.exit(1);
  }
  if (tag === undefined || distDir === undefined) {
    process.stderr.write(
      "Usage: node scripts/publish-github-release.ts --tag <vX.Y.Z> --dir <dist>\n",
    );
    process.exit(1);
  }

  let version: string;
  let prerelease: boolean;
  try {
    const identity = parseReleaseTag(tag);
    version = identity.version;
    prerelease = identity.prerelease;
  } catch (error) {
    const message =
      error instanceof Error ? error.message : "Invalid release tag";
    process.stderr.write(`${message}\n`);
    process.exit(1);
  }

  let assets: string[];
  try {
    assets = listReleaseAssetPaths(distDir);
  } catch (error) {
    const message =
      error instanceof Error ? error.message : "Missing release assets";
    process.stderr.write(`${message}\n`);
    process.exit(1);
  }

  const decision = decideReleaseUpload(viewRelease(tag));
  if (decision === "refuse") {
    process.stderr.write(
      `Refusing to replace the published GitHub release ${tag}.\n`,
    );
    process.exit(1);
  }

  const notesDir = mkdtempSync(join(tmpdir(), "kern-release-notes-"));
  const notesPath = join(notesDir, "notes.txt");
  writeFileSync(notesPath, `Kern ${version} for macOS (universal).\n`, "utf8");
  try {
    if (decision === "create") {
      const args = [
        "release",
        "create",
        tag,
        "--draft",
        "--title",
        version,
        "--notes-file",
        notesPath,
      ];
      if (prerelease) {
        args.push("--prerelease");
      }
      args.push(...assets);
      const created = runGh(args);
      if (created.status !== 0) {
        process.stderr.write(
          `${redactGithubOutput(created.stderr || "Could not create the draft release.")}\n`,
        );
        process.exit(created.status ?? 1);
      }
    } else {
      const uploaded = runGh([
        "release",
        "upload",
        tag,
        "--clobber",
        ...assets,
      ]);
      if (uploaded.status !== 0) {
        process.stderr.write(
          `${redactGithubOutput(uploaded.stderr || "Could not upload release assets.")}\n`,
        );
        process.exit(uploaded.status ?? 1);
      }
    }
    publishDraft(tag, prerelease);
  } finally {
    rmSync(notesDir, { recursive: true, force: true });
  }
}

const invokedScript = process.argv[1];
const isMain =
  invokedScript !== undefined &&
  resolve(invokedScript) === fileURLToPath(import.meta.url);
if (isMain) {
  main();
}
