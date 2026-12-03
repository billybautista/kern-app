import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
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

describe("F-11 Git, delivery, Chat mode and workflow engine", () => {
  it(
    "creates isolated worktrees, detects changes via git, reinstalls on manifest changes and preserves dirty worktrees on cancel @AC-1",
    () => {
      runCargoTest("git", "worktree");
      runCargoTest("store", "worktrees_and_deliveries");
    },
    LONG_TIMEOUT,
  );

  it(
    "leaves the original user checkout untouched and blocks the feature if an agent writes outside its worktree @AC-2",
    () => {
      runCargoTest("git", "checkout_guard");
      runCargoTest("engine", "checkout_guard_blocks_feature");
    },
    LONG_TIMEOUT,
  );

  it(
    "delivers idempotent commits with trailers, ff-only push, reused PRs and cross-linked multi-repo PRs using local bare remotes and fake gh @AC-3",
    () => {
      runCargoTest(
        "git",
        "delivery_commit_idempotent_push_ff_only_pr_reused_and_cross_linked",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "fails delivery clearly when a .env secret is staged without leaving staged files and retries after a cut without duplicating commits or PRs @AC-4",
    () => {
      runCargoTest(
        "git",
        "delivery_blocks_staged_dotenv_secret_and_retries_after_crash_without_duplicates",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "runs live Chat mode over kernd RPC: create, send, stream deltas, permission respond, interrupt, paginated history, redaction and archive @AC-5",
    () => {
      runCargoTest(
        "kernd",
        "chat_full_flow_streaming_permission_interrupt_pagination_redaction_and_archive",
      );
      runCargoTest("store", "chats_pagination_and_queued_messages");
    },
    LONG_TIMEOUT,
  );

  it(
    "queues chat.steer messages when the provider lacks steer capability and starts a follow-up turn once the current turn finishes @AC-6",
    () => {
      runCargoTest(
        "kernd",
        "chat_steer_queues_when_provider_lacks_steer_and_runs_after_turn",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "parses and validates YAML workflows with exact line/column/field errors, validates all 5 built-in templates, enforces locked guarantees and serves workflow RPCs @AC-7",
    () => {
      runCargoTest("engine", "workflow");
      runCargoTest(
        "kernd",
        "workflow_rpc_templates_validate_and_save_template",
      );
    },
    LONG_TIMEOUT,
  );

  it(
    "documents the workflow format, non-configurable guarantees, error codes and a valid commented example in docs/workflows.md @AC-8",
    () => {
      const docPath = join(repoRoot, "docs", "workflows.md");
      expect(existsSync(docPath)).toBe(true);
      const doc = readFileSync(docPath, "utf8");
      expect(doc).toContain("on_failure");
      expect(doc).toContain("guarantee_locked");
      expect(doc).toContain("guarantee_violated");
      expect(doc).toContain("approval: delivery");
      expect(doc).toContain("kern: checks");
      runCargoTest("engine", "workflow_docs_example_extracts_and_validates");
    },
    LONG_TIMEOUT,
  );

  it(
    "executes a full workflow end-to-end with FakeProvider, approvals, delivery approval edits, commit and PR @AC-9",
    () => {
      runCargoTest("engine", "e2e_workflow_runs_steps_approvals");
      runCargoTest("kernd", "feature_rpc_lifecycle_brief_and_notifications");
    },
    LONG_TIMEOUT,
  );

  it(
    "resumes mid-step after restart from persisted checkpoints without repeating completed turns, tasks, commits or PRs @AC-10",
    () => {
      runCargoTest("engine", "restart_recovery_mid_step");
      runCargoTest("store", "engine_state_steps_cycles_sessions_briefs");
    },
    LONG_TIMEOUT,
  );

  it(
    "loops on on_failure passing findings, blocks after max_cycles and isolates parallel features without cross-talk @AC-11",
    () => {
      runCargoTest("engine", "step_planner");
      runCargoTest("engine", "on_failure_cycles_pass_findings");
    },
    LONG_TIMEOUT,
  );

  it(
    "runs the built-in read-only Setter: complete brief, questions, versioned adjustment, approval and schema rejection @AC-12",
    () => {
      runCargoTest("engine", "setter");
      runCargoTest("engine", "brief_schema");
    },
    LONG_TIMEOUT,
  );

  it(
    "keeps protocol roundtrip tests green and generated TypeScript protocol types in sync @AC-13",
    () => {
      runCargoTest("protocol");
      runCargoTest("protocol-gen");

      const tempDir = mkdtempSync(join(tmpdir(), "kern-f11-proto-"));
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

      const tc = run("pnpm", ["--filter", "protocol-ts", "typecheck"]);
      expect(tc.status, tc.stdout + tc.stderr).toBe(0);
    },
    LONG_TIMEOUT,
  );
});
