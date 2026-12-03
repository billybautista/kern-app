import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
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

describe("F-10 Claude Code, Codex and provider status", () => {
  it(
    "runs Claude live session fixtures: multi-turn, steer, permission approve/deny, interrupt, resume, structured output and rate limit @AC-1",
    () => {
      runCargoTest("agents", "claude_fixtures");
    },
    LONG_TIMEOUT,
  );

  it(
    "isolates Claude read-only and write roles and emits token usage and USD cost as Usage events @AC-2",
    () => {
      runCargoTest("agents", "claude_isolation");
      runCargoTest(
        "agents",
        "claude_fixtures_status_and_multi_turn_reuses_live_process_with_usage",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "runs Codex app-server fixtures: multi-turn, steer, command/file approvals, interrupt, resume and structured output @AC-3",
    () => {
      runCargoTest("agents", "codex_fixtures");
    },
    LONG_TIMEOUT,
  );

  it(
    "enforces Codex role-based sandbox, shell_environment_policy and honest capabilities @AC-4",
    () => {
      runCargoTest("agents", "codex_isolation");
    },
    LONG_TIMEOUT,
  );

  it(
    "serves providers.list with installed, missing and unauthenticated states and TTL caching @AC-5",
    () => {
      runCargoTest("agents", "registry");
      runCargoTest(
        "kernd",
        "providers_rpc_list_reports_states_and_respects_ttl_cache",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "verifies via spy supervisor that providers.list and providers.refresh only run passive --version and login checks @AC-6",
    () => {
      runCargoTest(
        "kernd",
        "providers_rpc_spy_supervisor_verifies_passive_checks_only",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "emits providers.changed only on state changes and keeps generated TypeScript protocol types in sync @AC-7",
    () => {
      runCargoTest(
        "kernd",
        "providers_rpc_refresh_emits_providers_changed_only_on_state_change",
      );
      runCargoTest("protocol", "provider_messages_and_notifications");
      runCargoTest("protocol-gen");

      const tempDir = mkdtempSync(join(tmpdir(), "kern-f10-proto-"));
      try {
        const tempOut = join(tempDir, "generated.ts");
        const gen = run("cargo", [
          "run",
          "--quiet",
          "--locked",
          "-p",
          "protocol-gen",
          "--",
          tempOut,
        ]);
        expect(gen.status, gen.stdout + gen.stderr).toBe(0);
        const committed = readFileSync(
          join(repoRoot, "packages/protocol-ts/src/generated.ts"),
          "utf8",
        );
        const fresh = readFileSync(tempOut, "utf8");
        expect(fresh).toBe(committed);
      } finally {
        rmSync(tempDir, { recursive: true, force: true });
      }
    },
    LONG_TIMEOUT,
  );

  it(
    "supports claude and codex in kernd debug-agent without requiring KERND_TOKEN or SQLite @AC-8",
    () => {
      runCargoTest("kernd", "debug_agent");
    },
    LONG_TIMEOUT,
  );

  it(
    "enforces full redaction across split deltas, tools and approvals and kills full process groups on close for Claude and Codex @AC-9",
    () => {
      runCargoTest("agents", "claude_redaction");
      runCargoTest("agents", "claude_close");
      runCargoTest("agents", "codex_redaction");
      runCargoTest("agents", "codex_close");
    },
    LONG_TIMEOUT,
  );

  it(
    "never exposes account data in ProviderStatus, providers.list, providers.refresh, providers.changed or tracing logs @AC-10",
    () => {
      runCargoTest("agents", "provider_status_privacy");
      runCargoTest("kernd", "providers_rpc_privacy");
    },
    LONG_TIMEOUT,
  );
});
