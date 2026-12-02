import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

function readRepoFile(relativePath: string): string {
  return readFileSync(join(repoRoot, relativePath), "utf8");
}

function run(
  command: string,
  args: string[],
): { status: number | null; stdout: string; stderr: string } {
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

describe("F-02b main process hardening", () => {
  it("restricts openExternal to http, https, and mailto via url-policy @AC-1", () => {
    const policy = readRepoFile("apps/desktop/src/main/url-policy.ts");
    const main = readRepoFile("apps/desktop/src/main/index.ts");
    const unitTests = readRepoFile("apps/desktop/src/main/url-policy.test.ts");

    expect(policy).toContain("isAllowedExternalUrl");
    expect(policy).toMatch(/http:/);
    expect(policy).toMatch(/https:/);
    expect(policy).toMatch(/mailto:/);
    expect(policy).not.toMatch(/from ["']electron["']/);

    expect(main).toContain("isAllowedExternalUrl");
    expect(main).toContain("openExternalIfAllowed");
    expect(main).toMatch(
      /setWindowOpenHandler\([\s\S]*openExternalIfAllowed\(url\)/,
    );
    expect(main).toMatch(/will-navigate[\s\S]*guardNavigation\(event,\s*url\)/);
    expect(main).toMatch(/will-redirect[\s\S]*guardNavigation\(event,\s*url\)/);
    expect(main).toMatch(
      /will-frame-navigate[\s\S]*guardNavigation\(event,\s*event\.url\)/,
    );
    expect(main).toContain('contents.on("will-navigate"');
    expect(main).toContain('contents.on("will-redirect"');
    expect(main).toContain('contents.on("will-frame-navigate"');
    expect(main).not.toMatch(
      /setWindowOpenHandler\([\s\S]*void shell\.openExternal\(url\)/,
    );

    expect(unitTests).toMatch(/@AC-1/);
    expect(unitTests).toMatch(/javascript:/);
    expect(unitTests).toMatch(/smb:/);
    expect(unitTests).toMatch(/myapp:\/\//);

    const result = run("pnpm", [
      "--filter",
      "desktop",
      "exec",
      "vitest",
      "run",
      "src/main/url-policy.test.ts",
      "--reporter=verbose",
    ]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(result.stdout + result.stderr).toMatch(
      /allows http, https, and mailto for openExternal @AC-1/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /rejects javascript, file, smb, custom, and malformed URLs for openExternal @AC-1/,
    );
  });

  it("allows file: navigation only inside the app/build root @AC-2", () => {
    const policy = readRepoFile("apps/desktop/src/main/url-policy.ts");
    const main = readRepoFile("apps/desktop/src/main/index.ts");
    const unitTests = readRepoFile("apps/desktop/src/main/url-policy.test.ts");

    expect(policy).toContain("isPathInsideRoot");
    expect(policy).toContain("isAllowedRendererNavigation");
    expect(policy).toContain("fileURLToPath");
    expect(policy).toMatch(/from "node:path"/);
    expect(policy).toMatch(/\brelative\b/);
    expect(policy).toMatch(/\bresolve\b/);
    expect(policy).not.toMatch(/from ["']electron["']/);

    expect(main).toContain('resolve(join(__dirname, "../renderer"))');
    expect(main).toContain("isAllowedRendererNavigation");
    expect(main).toContain("allowedFileRoot");

    expect(unitTests).toMatch(/@AC-2/);
    expect(unitTests).toMatch(/\.\./);
    expect(unitTests).toContain("isPathInsideRoot");
    expect(unitTests).toMatch(
      /blocks paths outside the root including \.\. escapes @AC-2/,
    );
    expect(unitTests).toMatch(
      /allows file: URLs inside the allowed root and blocks outside and \.\. escapes @AC-2/,
    );

    const result = run("pnpm", [
      "--filter",
      "desktop",
      "exec",
      "vitest",
      "run",
      "src/main/url-policy.test.ts",
      "--reporter=verbose",
    ]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(result.stdout + result.stderr).toMatch(
      /blocks paths outside the root including \.\. escapes @AC-2/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /allows file: URLs inside the allowed root and blocks outside and \.\. escapes @AC-2/,
    );
  });

  it("registers whenReady only after a successful single-instance lock @AC-3", () => {
    const main = readRepoFile("apps/desktop/src/main/index.ts");
    const lockIdx = main.indexOf("requestSingleInstanceLock");
    expect(lockIdx).toBeGreaterThanOrEqual(0);

    const failBranch = main.match(
      /if\s*\(\s*!gotSingleInstanceLock\s*\)\s*\{\s*app\.quit\(\);\s*\}\s*else\s*\{/,
    );
    expect(failBranch).not.toBeNull();

    const elseIdx = main.indexOf("} else {", lockIdx);
    expect(elseIdx).toBeGreaterThan(lockIdx);

    const whenReadyIdx = main.indexOf("app.whenReady()");
    const windowAllClosedIdx = main.indexOf('app.on("window-all-closed"');
    const activateIdx = main.indexOf('app.on("activate"');
    const secondInstanceIdx = main.indexOf('app.on("second-instance"');

    expect(whenReadyIdx).toBeGreaterThan(elseIdx);
    expect(windowAllClosedIdx).toBeGreaterThan(elseIdx);
    expect(activateIdx).toBeGreaterThan(elseIdx);
    expect(secondInstanceIdx).toBeGreaterThan(elseIdx);

    // Fail path must not register lifecycle handlers before the else branch.
    expect(main.lastIndexOf("app.whenReady()", elseIdx)).toBe(-1);
    expect(main.lastIndexOf('app.on("window-all-closed"', elseIdx)).toBe(-1);
    expect(main.lastIndexOf('app.on("second-instance"', elseIdx)).toBe(-1);
    expect(main.lastIndexOf('app.on("activate"', elseIdx)).toBe(-1);

    // Window creation only happens inside the lock-success branch via whenReady/activate.
    const successBranch = main.slice(elseIdx);
    expect(successBranch).toMatch(
      /whenReady\(\)\.then\(\(\)\s*=>\s*\{[\s\S]*mainWindow\s*=\s*createMainWindow\(\)/,
    );
    expect(successBranch).toMatch(
      /app\.on\(\s*["']activate["'][\s\S]*createMainWindow\(\)/,
    );
    expect(main.slice(0, elseIdx)).not.toMatch(
      /mainWindow\s*=\s*createMainWindow\(\)/,
    );
  });

  it("window-bounds falls back to defaults for invalid or off-screen state @AC-4", () => {
    const boundsSource = readRepoFile("apps/desktop/src/main/window-bounds.ts");
    const boundsTests = readRepoFile(
      "apps/desktop/src/main/window-bounds.test.ts",
    );

    expect(boundsSource).toContain("DEFAULT_BOUNDS");
    expect(boundsSource).toContain("getDisplays");
    expect(boundsSource).toContain("isBoundsOnScreen");
    expect(boundsSource).toContain("normalizeBounds");

    expect(boundsTests).toMatch(/@AC-4/);
    expect(boundsTests).toMatch(/corrupt JSON/i);
    expect(boundsTests).toMatch(/missing/i);
    expect(boundsTests).toMatch(/NaN|non-finite|Infinity/);
    expect(boundsTests).toMatch(
      /below-minimum size normalizes off every screen @AC-4/,
    );
    expect(boundsTests).toMatch(/outside all screens @AC-4/);

    const result = run("pnpm", [
      "--filter",
      "desktop",
      "exec",
      "vitest",
      "run",
      "src/main/window-bounds.test.ts",
      "--reporter=verbose",
    ]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(result.stdout + result.stderr).toMatch(
      /returns DEFAULT_BOUNDS when the state file is missing @AC-4/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /returns DEFAULT_BOUNDS for corrupt JSON without throwing @AC-4/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /returns DEFAULT_BOUNDS for non-numeric, non-finite, null, and array values @AC-4/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /returns DEFAULT_BOUNDS when below-minimum size normalizes off every screen @AC-4/,
    );
    expect(result.stdout + result.stderr).toMatch(
      /returns DEFAULT_BOUNDS when bounds are outside all screens @AC-4/,
    );
  });

  it("acceptance tests do not spawn scripts/check.sh @AC-5", () => {
    const f02 = readRepoFile("tests/f02-desktop-skeleton.test.ts");
    const f02b = readRepoFile("tests/f02b-main-hardening.test.ts");

    expect(f02).toContain("check.sh exists and is executable @AC-8");
    expect(f02).toContain("accessSync");
    expect(f02).toContain("constants.X_OK");
    expect(f02).toContain("test -x scripts/check.sh");
    expect(f02).not.toMatch(/run\(\s*["']bash["']\s*,\s*\[[^\]]*check\.sh/);
    expect(f02).not.toMatch(
      /["']bash["']\s*,\s*\[[^\]]*["']scripts\/check\.sh["']/,
    );
    expect(f02).not.toMatch(
      /spawnSync\(\s*["']bash["']\s*,\s*\[[^\]]*["']scripts\/check\.sh["']/,
    );

    // f02b may mention check.sh when asserting AC-5, but must not execute it.
    expect(f02b).not.toMatch(/run\(\s*["']bash["']\s*,\s*\[[^\]]*check\.sh/);
    expect(f02b).not.toMatch(
      /["']bash["']\s*,\s*\[[^\]]*["']scripts\/check\.sh["']/,
    );
    expect(f02b).not.toMatch(
      /spawnSync\(\s*["']bash["']\s*,\s*\[[^\]]*["']scripts\/check\.sh["']/,
    );
    expect(f02b).not.toMatch(
      /execFileSync\(\s*["']bash["']\s*,\s*\[[^\]]*["']scripts\/check\.sh["']/,
    );
  });

  it("desktop package tests pass @AC-6", () => {
    const vitestConfig = readRepoFile("apps/desktop/vitest.config.ts");
    expect(vitestConfig).toContain("src/main/**/*.test.ts");
    expect(vitestConfig).toContain("environmentMatchGlobs");

    const result = run("pnpm", ["--filter", "desktop", "test"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(result.stdout + result.stderr).toMatch(/@AC-1/);
    expect(result.stdout + result.stderr).toMatch(/@AC-2/);
    expect(result.stdout + result.stderr).toMatch(/@AC-4/);
  });

  it("monorepo typecheck passes @AC-7", { timeout: 60_000 }, () => {
    const result = run("pnpm", ["typecheck"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
  });
});
