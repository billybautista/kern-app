import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const LONG_TIMEOUT = 600_000;

function run(command: string, args: string[]) {
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
  });
  return {
    status: result.status,
    output: `${result.stdout ?? ""}${result.stderr ?? ""}`,
  };
}

describe("F-14a terminal and system", () => {
  it(
    "runs the daemon terminal, activity and energy tests @AC-1 @AC-2 @AC-3 @AC-4 @AC-6 @AC-7 @AC-8",
    () => {
      const result = run("cargo", ["test", "-p", "kernd", "f14a_ac"]);
      expect(result.status, result.output).toBe(0);
      expect(result.output).toMatch(/test result: ok/);
      for (const id of ["ac1", "ac2", "ac3", "ac4", "ac6", "ac7", "ac8"]) {
        expect(result.output).toContain(`f14a_${id}`);
      }
    },
    LONG_TIMEOUT,
  );

  it(
    "runs the renderer and Electron presence tests @AC-1 @AC-2 @AC-3 @AC-5 @AC-7 @AC-8",
    () => {
      const result = run("pnpm", [
        "--filter",
        "desktop",
        "exec",
        "vitest",
        "run",
        "--reporter=verbose",
        "src/main/system-presence.test.ts",
        "src/renderer/src/terminal/terminal-model.test.ts",
        "src/renderer/src/terminal/TerminalPane.test.tsx",
        "src/renderer/src/workspaces/WorkspacePreferences.test.tsx",
        "src/renderer/src/terminal/TerminalSurface.test.tsx",
        "src/main/system-dialog.test.ts",
      ]);
      expect(result.status, result.output).toBe(0);
      expect(result.output).toMatch(/@AC-2/);
      expect(result.output).toMatch(/@AC-3/);
      expect(result.output).toMatch(/@AC-5/);
      expect(result.output).toMatch(/@AC-7/);
    },
    LONG_TIMEOUT,
  );
});
