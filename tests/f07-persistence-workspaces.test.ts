import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const LONG_TIMEOUT = 600_000;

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

function runCargoTest(pkg: string, filter?: string): void {
  const args = ["test", "-p", pkg];
  if (filter !== undefined) {
    args.push(filter);
  }
  const result = run("cargo", args);
  const output = result.stdout + result.stderr;
  expect(result.status, output).toBe(0);
  expect(
    output,
    `expected at least one passed test for ${args.join(" ")}`,
  ).toMatch(/test result: ok\. [1-9]\d* passed; 0 failed/);
  expect(output).not.toMatch(/test result: FAILED/);
}

describe("F-07 persistence, data dir separation and workspaces", () => {
  it(
    "uses ~/Library/Application Support/app.kern.desktop for kernd and Electron userData @AC-1",
    () => {
      runCargoTest("kernd", "default_data_dir");

      const desktopTest = run("pnpm", [
        "--filter",
        "desktop",
        "exec",
        "vitest",
        "run",
        "src/main/user-data-path.test.ts",
        "--reporter=verbose",
      ]);
      expect(desktopTest.status, desktopTest.stdout + desktopTest.stderr).toBe(
        0,
      );

      const protocolDoc = readFileSync(
        join(repoRoot, "docs", "protocol.md"),
        "utf8",
      );
      expect(protocolDoc).not.toContain("Application Support/Kern");
      expect(protocolDoc).toContain("app.kern.desktop");
    },
    LONG_TIMEOUT,
  );

  it(
    "applies SQLite migrations and repository CRUD on a temporary database @AC-2",
    () => {
      runCargoTest("store", "migrations_create_schema");
      runCargoTest("store", "workspace_and_repository_crud");
    },
    LONG_TIMEOUT,
  );

  it(
    "commits and rolls back state transitions atomically across all three tables @AC-3",
    () => {
      runCargoTest("store", "atomic_transition");
      runCargoTest("store", "feature_events_are_append_only");
    },
    LONG_TIMEOUT,
  );

  it(
    "generates sequential per-workspace readable feature IDs with unique ULIDs @AC-4",
    () => {
      runCargoTest("store", "readable_id");
    },
    LONG_TIMEOUT,
  );

  it(
    "refuses future schema versions with a clear error without modifying kern.db @AC-5",
    () => {
      runCargoTest("store", "future_schema");
      runCargoTest("kernd", "future_schema");
    },
    LONG_TIMEOUT,
  );

  it(
    "detects git repos, stacks, package managers, commands, ports and ignores submodules @AC-6",
    () => {
      runCargoTest("kernd", "workspace_detect");
    },
    LONG_TIMEOUT,
  );

  it(
    "records only .env filenames and never reads .env file contents @AC-7",
    () => {
      runCargoTest("kernd", "env_files_never_read");
    },
    LONG_TIMEOUT,
  );

  it(
    "exports and imports .kern/workspace.toml round-trip without losing configuration @AC-8",
    () => {
      runCargoTest("store", "workspace_toml");
    },
    LONG_TIMEOUT,
  );

  it(
    "keeps generated TypeScript protocol types deterministic, up to date and type-checked @AC-9",
    () => {
      runCargoTest("protocol");
      runCargoTest("protocol-gen");

      const tmp = mkdtempSync(join(tmpdir(), "kern-f07-proto-"));
      try {
        mkdirSync(join(tmp, "a"));
        mkdirSync(join(tmp, "b"));
        const first = join(tmp, "a", "generated.ts");
        const second = join(tmp, "b", "generated.ts");
        for (const out of [first, second]) {
          const gen = run("cargo", [
            "run",
            "--quiet",
            "-p",
            "protocol-gen",
            "--",
            out,
          ]);
          expect(gen.status, gen.stdout + gen.stderr).toBe(0);
        }
        const a = readFileSync(first);
        const b = readFileSync(second);
        const committed = readFileSync(
          join(repoRoot, "packages", "protocol-ts", "src", "generated.ts"),
        );
        expect(a.equals(b), "protocol-gen output is not deterministic").toBe(
          true,
        );
        expect(
          a.equals(committed),
          "packages/protocol-ts/src/generated.ts is stale; run `pnpm gen:protocol`",
        ).toBe(true);
      } finally {
        rmSync(tmp, { recursive: true, force: true });
      }

      const typecheck = run("pnpm", ["--filter", "protocol-ts", "typecheck"]);
      expect(typecheck.status, typecheck.stdout + typecheck.stderr).toBe(0);
    },
    LONG_TIMEOUT,
  );

  it(
    "handles all seven workspace and repository JSON-RPC requests end to end @AC-10",
    () => {
      runCargoTest("kernd", "workspace_rpc");
    },
    LONG_TIMEOUT,
  );
});
