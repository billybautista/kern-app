import { spawnSync } from "node:child_process";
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

describe("F-09 agent provider contract, transports and Cursor adapter", () => {
  it(
    "cancels the full process tree, enforces timeouts and isolates env via EnvPolicy @AC-1",
    () => {
      runCargoTest("agents", "supervisor");
    },
    LONG_TIMEOUT,
  );

  it(
    "replays JSONL recordings in order and exposes the full AgentProvider contract via FakeProvider @AC-2",
    () => {
      runCargoTest("agents", "fake_provider");
    },
    LONG_TIMEOUT,
  );

  it(
    "redacts secrets across every outgoing AgentEvent including split message_delta chunks @AC-3",
    () => {
      runCargoTest("agents", "redaction");
    },
    LONG_TIMEOUT,
  );

  it(
    "fails all pending transport requests cleanly on process exit or lines over max_line_bytes @AC-4",
    () => {
      runCargoTest("agents", "transport");
    },
    LONG_TIMEOUT,
  );

  it(
    "runs Cursor new turn, resume, valid/invalid structured output, auth error and rate limit fixtures @AC-5",
    () => {
      runCargoTest("agents", "cursor_fixtures");
    },
    LONG_TIMEOUT,
  );

  it(
    "enforces Cursor per-role CLI args, env policy, CURSOR_CONFIG_DIR isolation and honest capabilities @AC-6",
    () => {
      runCargoTest("agents", "cursor_isolation");
    },
    LONG_TIMEOUT,
  );

  it(
    "streams redacted normalized events from kernd debug-agent without requiring KERND_TOKEN @AC-7",
    () => {
      runCargoTest("kernd", "debug_agent");
    },
    LONG_TIMEOUT,
  );
});
