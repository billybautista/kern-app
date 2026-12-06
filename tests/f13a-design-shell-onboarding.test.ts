import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

interface CommandResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

function readRepoFile(relativePath: string): string {
  return readFileSync(join(repoRoot, relativePath), "utf8");
}

function run(command: string, args: string[]): CommandResult {
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
  });
  return {
    status: result.status,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? "",
  };
}

function parsePackageJson(relativePath: string): {
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
} {
  return JSON.parse(readRepoFile(relativePath)) as {
    dependencies?: Record<string, string>;
    devDependencies?: Record<string, string>;
    peerDependencies?: Record<string, string>;
  };
}

describe("F-13a design system, shell, and onboarding", () => {
  let desktopTestResult: CommandResult;

  beforeAll(() => {
    desktopTestResult = run("pnpm", ["--filter", "desktop", "test"]);
  }, 60_000);

  it("passes packages/ui component and token tests and documents design system @AC-1", {
    timeout: 60_000,
  }, () => {
    const uiResult = run("pnpm", ["--filter", "ui", "test"]);
    const uiOutput = uiResult.stdout + uiResult.stderr;
    expect(uiResult.status, uiOutput).toBe(0);
    expect(uiOutput).toMatch(/@AC-1/);

    const designDocPath = join(repoRoot, "docs/design.md");
    expect(existsSync(designDocPath)).toBe(true);
    const designDoc = readRepoFile("docs/design.md");

    // Both themes
    expect(designDoc).toMatch(/oscuro/i);
    expect(designDoc).toMatch(/claro/i);
    expect(designDoc).toContain("dark");
    expect(designDoc).toContain("light");

    // Token groups
    for (const tokenGroup of [
      "--kern-color-",
      "--kern-font-",
      "--kern-font-size-",
      "--kern-space-",
      "--kern-radius-",
      "--kern-shadow-",
    ]) {
      expect(
        designDoc,
        `docs/design.md should document ${tokenGroup}`,
      ).toContain(tokenGroup);
    }

    // Every base component
    for (const component of [
      "Button",
      "Input",
      "Textarea",
      "Select",
      "Menu",
      "Dialog",
      "Tooltip",
      "Tabs",
      "Toggle",
      "Badge",
      "Toast",
      "ResizablePanel",
    ]) {
      expect(
        designDoc,
        `docs/design.md should document ${component}`,
      ).toContain(component);
    }
  });

  it("opens command palette with Mod+K, resizes right panel with persistence, and switches theme without reload @AC-2", () => {
    const output = desktopTestResult.stdout + desktopTestResult.stderr;
    expect(desktopTestResult.status, output).toBe(0);
    expect(output).toMatch(/@AC-2/);
  });

  it("creates a workspace from fixtures and persists edited commands in kernd @AC-3", () => {
    const output = desktopTestResult.stdout + desktopTestResult.stderr;
    expect(desktopTestResult.status, output).toBe(0);
    expect(output).toMatch(/@AC-3/);
  });

  it("shows resolution guidance for unauthenticated providers @AC-4", () => {
    const output = desktopTestResult.stdout + desktopTestResult.stderr;
    expect(desktopTestResult.status, output).toBe(0);
    expect(output).toMatch(/@AC-4/);
  });

  it("does not modify crates/ or packages/protocol-ts and declares radix-ui only in packages/ui", () => {
    // F-13a itself must not touch crates/ or the generated protocol. The
    // worktree diff against main also contains later features that are
    // required to edit those trees (F-11d), so the guard stays on the F-13a
    // commit rather than on every uncommitted file in this checkout.
    const f13a = run("git", [
      "log",
      "--format=%H",
      "--grep=^feat: F-13a",
      "-n",
      "1",
    ]);
    expect(f13a.status, f13a.stderr).toBe(0);
    const commit = f13a.stdout.trim();
    expect(commit, "F-13a commit not found").not.toBe("");
    const diff = run("git", ["diff", "--name-only", `${commit}^`, commit]);
    expect(diff.status, diff.stderr).toBe(0);
    const changedFiles = diff.stdout
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line.length > 0);

    for (const file of changedFiles) {
      expect(file.startsWith("crates/"), `unexpected edit in ${file}`).toBe(
        false,
      );
      expect(
        file.startsWith("packages/protocol-ts/"),
        `unexpected edit in ${file}`,
      ).toBe(false);
    }

    const uiPkg = parsePackageJson("packages/ui/package.json");
    expect(uiPkg.dependencies?.["radix-ui"]).toBeTruthy();

    for (const otherPkgPath of [
      "package.json",
      "apps/desktop/package.json",
      "packages/client/package.json",
      "packages/protocol-ts/package.json",
    ]) {
      const pkg = parsePackageJson(otherPkgPath);
      expect(
        pkg.dependencies?.["radix-ui"],
        `${otherPkgPath} should not declare radix-ui in dependencies`,
      ).toBeUndefined();
      expect(
        pkg.devDependencies?.["radix-ui"],
        `${otherPkgPath} should not declare radix-ui in devDependencies`,
      ).toBeUndefined();
      expect(
        pkg.peerDependencies?.["radix-ui"],
        `${otherPkgPath} should not declare radix-ui in peerDependencies`,
      ).toBeUndefined();
    }
  });
});
