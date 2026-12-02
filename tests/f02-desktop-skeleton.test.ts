import { spawnSync } from "node:child_process";
import { accessSync, constants, existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);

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

describe("F-02 desktop skeleton", () => {
  it("builds the desktop package with electron-vite @AC-1", () => {
    const build = run("pnpm", ["--filter", "desktop", "build"]);
    expect(build.status, build.stdout + build.stderr).toBe(0);

    const electronPackageJson = require.resolve("electron/package.json", {
      paths: [join(repoRoot, "apps/desktop"), repoRoot],
    });
    const electronDist = join(dirname(electronPackageJson), "dist");
    expect(
      existsSync(electronDist),
      `missing Electron dist at ${electronDist}`,
    ).toBe(true);

    expect(existsSync(join(repoRoot, "apps/desktop/out/main/index.js"))).toBe(
      true,
    );
    expect(
      existsSync(join(repoRoot, "apps/desktop/out/preload/index.js")),
    ).toBe(true);
    expect(
      existsSync(join(repoRoot, "apps/desktop/out/renderer/index.html")),
    ).toBe(true);
  });

  it("passes desktop package renderer tests @AC-2", () => {
    const result = run("pnpm", ["--filter", "desktop", "test"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
    expect(result.stdout + result.stderr).toMatch(/@AC-4/);
  });

  it("typechecks the monorepo including desktop @AC-3", {
    timeout: 60_000,
  }, () => {
    const result = run("pnpm", ["typecheck"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);
  });

  it("renderer renders three columns and Kern title without window.kern @AC-4", () => {
    const result = run("pnpm", ["--filter", "desktop", "test"]);
    expect(result.status, result.stdout + result.stderr).toBe(0);

    const output = result.stdout + result.stderr;
    expect(output).toMatch(
      /renders three columns and the Kern title without window\.kern @AC-4/,
    );
    expect(output).toMatch(
      /renders three columns and the Kern title when window\.kern exists @AC-4/,
    );

    const appSource = readRepoFile("apps/desktop/src/renderer/src/App.tsx");
    expect(appSource).toContain('data-testid="sidebar"');
    expect(appSource).toContain('data-testid="center-panel"');
    expect(appSource).toContain('data-testid="right-panel"');
    expect(appSource).toContain("Kern");
    expect(appSource).toContain("window.kern?");
  });

  it("enforces BrowserWindow security flags and renderer CSP @AC-5", () => {
    const mainSource = readRepoFile("apps/desktop/src/main/index.ts");
    const html = readRepoFile("apps/desktop/src/renderer/index.html");

    expect(mainSource).toContain("contextIsolation: true");
    expect(mainSource).toContain("sandbox: true");
    expect(mainSource).toContain("nodeIntegration: false");
    expect(mainSource).toContain("webSecurity: true");
    expect(html).toMatch(/Content-Security-Policy/i);
    expect(html).toMatch(/http-equiv=["']Content-Security-Policy["']/i);
  });

  it("exposes typed window.kern from preload for the renderer @AC-6", () => {
    const preload = readRepoFile("apps/desktop/src/preload/index.ts");
    const sharedApi = readRepoFile("apps/desktop/src/shared/kern-api.ts");
    const rendererEnv = readRepoFile("apps/desktop/src/renderer/src/env.d.ts");
    const appSource = readRepoFile("apps/desktop/src/renderer/src/App.tsx");

    expect(preload).toContain("contextBridge.exposeInMainWorld");
    expect(preload).toContain('"kern"');
    expect(preload).toContain("platform");
    expect(preload).toContain("versions");
    expect(sharedApi).toContain("export interface KernApi");
    expect(sharedApi).toContain("electron: string");
    expect(sharedApi).toContain("chrome: string");
    expect(sharedApi).toContain("node: string");
    expect(sharedApi).toContain("app: string");
    expect(rendererEnv).toContain("kern?: KernApi");
    expect(appSource).toContain("window.kern?");
  });

  it("declares package scripts and serves dev:web on port 5173 @AC-7", () => {
    const packageJson = JSON.parse(
      readRepoFile("apps/desktop/package.json"),
    ) as { scripts?: Record<string, string> };
    const scripts = packageJson.scripts ?? {};

    for (const name of [
      "dev",
      "dev:web",
      "build",
      "typecheck",
      "test",
      "lint",
    ] as const) {
      expect(scripts[name], `missing script ${name}`).toBeTruthy();
    }

    expect(scripts.dev).toContain("electron-vite dev");
    expect(scripts.build).toContain("electron-vite build");
    expect(scripts.test).toContain("vitest run --reporter=verbose");
    expect(scripts["dev:web"]).toContain("5173");

    const webConfig = readRepoFile("apps/desktop/vite.web.config.ts");
    expect(webConfig).toContain("port: 5173");
  });

  it("check.sh exists and is executable @AC-8", () => {
    const scriptPath = join(repoRoot, "scripts/check.sh");
    expect(existsSync(scriptPath)).toBe(true);
    accessSync(scriptPath, constants.X_OK);
    const probe = spawnSync("bash", ["-lc", "test -x scripts/check.sh"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: process.env,
    });
    expect(probe.status).toBe(0);
  });
});
