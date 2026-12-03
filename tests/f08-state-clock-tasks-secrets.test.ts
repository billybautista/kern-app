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

describe("F-08 state machine, clock, human tasks and secrets", () => {
  it(
    "validates all valid and invalid feature state transitions purely @AC-1",
    () => {
      runCargoTest("kern-core", "state_machine");
    },
    LONG_TIMEOUT,
  );

  it(
    "enforces clock interval invariants and computes execution, elapsed and total durations @AC-2",
    () => {
      runCargoTest("kern-core", "clock");
    },
    LONG_TIMEOUT,
  );

  it(
    "recovers orphaned active intervals at the last heartbeat and opens interrupted atomically @AC-3",
    () => {
      runCargoTest("store", "orphan_recovery");
      runCargoTest("kernd", "startup_recovery");
    },
    LONG_TIMEOUT,
  );

  it(
    "writes feature status, event and interval changes in a single atomic SQLite transaction @AC-4",
    () => {
      runCargoTest("store", "domain_transition_atomic");
    },
    LONG_TIMEOUT,
  );

  it(
    "manages Human Tasks, inbox ordering, notifications, clock effects and rejects resolved tasks @AC-5",
    () => {
      runCargoTest("store", "human_tasks");
      runCargoTest("kernd", "human_tasks_rpc");
    },
    LONG_TIMEOUT,
  );

  it(
    "redacts built-in patterns, .env values, test users and secrets split across stream chunks @AC-6",
    () => {
      runCargoTest("kern-core", "redactor");
    },
    LONG_TIMEOUT,
  );

  it(
    "filters environment variables strictly through EnvPolicy without inheriting kernd env @AC-7",
    () => {
      runCargoTest("kern-core", "env_policy");
      runCargoTest("kernd", "env_policy");
    },
    LONG_TIMEOUT,
  );

  it(
    "redacts .env values printed by child processes before WebSocket notifications and SQLite persistence @AC-8",
    () => {
      runCargoTest("kernd", "child_process_redaction");
    },
    LONG_TIMEOUT,
  );

  it(
    "keeps Human Task protocol messages and generated TypeScript types deterministic and type-checked @AC-9",
    () => {
      runCargoTest("protocol");
      runCargoTest("protocol-gen");

      const tmp = mkdtempSync(join(tmpdir(), "kern-f08-proto-"));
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
});
