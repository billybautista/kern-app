import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createKerndClient } from "../packages/client/src/index.ts";
import { startWsDouble } from "./f13c-ws-double.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const kerndBinary = join(
  process.env.CARGO_TARGET_DIR ?? join(repoRoot, "target"),
  "debug",
  "kernd",
);
const REAL_WEB_PORT = 5174;
const REAL_WEB_ORIGIN = `http://127.0.0.1:${REAL_WEB_PORT}`;
const DOUBLE_WEB_PORT = 5175;
const DOUBLE_WEB_ORIGIN = `http://127.0.0.1:${DOUBLE_WEB_PORT}`;

const QUOTED_WORKFLOW = `name: Investigar
description: "Flujo de solo lectura para analizar una pregunta."
repos: setter
agents:
  - id: setter
    name: Setter
    provider: claude
    permissions: read
    responsibility: "Delimitar la pregunta."
    rules:
      - "Operar en modo solo lectura."
    deliverable: brief
  - id: researcher
    name: Investigador
    provider: claude
    permissions: read
    responsibility: "Inspeccionar el código."
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: researcher
    agent: researcher
`;

const FAKE_CLAUDE_SCRIPT = `#!/bin/sh
set -eu

if [ "\${1:-}" = "--version" ]; then
  printf '1.2.3 (Claude Code)\\n'
  exit 0
fi

if [ "\${1:-}" = "auth" ] && [ "\${2:-}" = "status" ]; then
  printf 'Logged in as fixture-user\\n'
  exit 0
fi

HAS_SCHEMA=0
MODEL="claude-sonnet-4-5"
PREV=""
for arg in "$@"; do
  if [ -n "$PREV" ]; then
    case "$PREV" in
      --json-schema) HAS_SCHEMA=1 ;;
      --model) MODEL="$arg" ;;
    esac
    PREV=""
    continue
  fi
  case "$arg" in
    --json-schema|--model|--settings|--mcp-config|--resume|--input-format|--output-format|--permission-prompt-tool|--setting-sources|--append-system-prompt|--tools|--disallowedTools|--add-dir)
      PREV="$arg"
      ;;
  esac
done

SESSION_ID="claude-f13c-001"
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*|*'"type": "user"'*)
      printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\\n' "$SESSION_ID" "$MODEL"
      if [ "$HAS_SCHEMA" = "1" ]; then
        printf '{"type":"assistant","delta":true,"text":"Analizando el repositorio..."}\\n'
        printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Brief listo","structured_output":{"affectedRepos":[{"repo":"sample-repo","reason":"Contiene el código base","changes":["README.md"]}],"summary":"Agrega búsqueda simple en el repositorio de ejemplo.","useCases":[{"title":"Buscar elemento","description":"El usuario ingresa una consulta y ve resultados.","edgeCase":false},{"title":"Sin resultados","description":"El usuario ve un estado vacío claro.","edgeCase":true}],"acceptanceCriteria":[{"id":"AC-1","statement":"La búsqueda devuelve coincidencias exactas.","verification":"unit"}],"questions":[],"suggestedTemplate":"investigar","suggestedSize":"normal","sizeReason":"Agrega una búsqueda con varios casos.","scopeRisks":[]},"usage":{"input_tokens":100,"output_tokens":40},"total_cost_usd":0.002}\\n' "$SESSION_ID"
      else
        printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Investigación completada sin cambios.","usage":{"input_tokens":80,"output_tokens":20},"total_cost_usd":0.001}\\n' "$SESSION_ID"
      fi
      ;;
  esac
done
`;

interface Harness {
  repoDir: string;
  stop: () => Promise<void>;
  client: ReturnType<typeof createKerndClient>;
  endpointUrl: string;
  token: string;
}

function redact(text: string, token: string): string {
  return token.length > 0 ? text.replaceAll(token, "<redacted>") : text;
}

function resolveSystemBinary(name: string): string {
  const out = spawnSync("which", [name], { encoding: "utf8" });
  const resolved = out.stdout?.trim() ?? "";
  if (out.status !== 0 || resolved.length === 0) {
    throw new Error(`Required system binary '${name}' not found on PATH`);
  }
  return resolved;
}

async function waitForHttp(url: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) {
        return;
      }
    } catch {
      // keep polling
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

function ensureKerndBinary(): void {
  if (existsSync(kerndBinary)) {
    return;
  }
  const build = spawnSync("cargo", ["build", "-p", "kernd"], {
    cwd: repoRoot,
    encoding: "utf8",
  });
  if (build.status !== 0) {
    throw new Error(
      `cargo build -p kernd failed:\n${build.stdout}\n${build.stderr}`,
    );
  }
}

function initRepo(repoDir: string): void {
  mkdirSync(repoDir, { recursive: true });
  const runGit = (args: string[]): void => {
    const result = spawnSync("git", args, {
      cwd: repoDir,
      encoding: "utf8",
      env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
    });
    if (result.status !== 0) {
      throw new Error(`git ${args.join(" ")} failed: ${result.stderr}`);
    }
  };
  runGit(["init", "-b", "main"]);
  runGit(["config", "user.name", "Kern Fixture"]);
  runGit(["config", "user.email", "fixture@kern.local"]);
  writeFileSync(join(repoDir, "README.md"), "# sample\n", "utf8");
  runGit(["add", "."]);
  runGit(["commit", "-m", "initial"]);
}

async function stopProcess(child: ChildProcess, group: boolean): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) {
    return;
  }
  const exited = new Promise<void>((resolve) => {
    child.once("exit", () => resolve());
  });
  const pid = child.pid;
  if (pid !== undefined) {
    try {
      process.kill(group ? -pid : pid, "SIGTERM");
    } catch {
      child.kill("SIGTERM");
    }
  }
  const graceful = await Promise.race([
    exited.then(() => true),
    new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 4000)),
  ]);
  if (!graceful && pid !== undefined) {
    try {
      process.kill(group ? -pid : pid, "SIGKILL");
    } catch {
      child.kill("SIGKILL");
    }
    await Promise.race([
      exited,
      new Promise<void>((resolve) => setTimeout(resolve, 2000)),
    ]);
  }
}

async function startHarness(): Promise<Harness> {
  ensureKerndBinary();
  const tempRoot = mkdtempSync(join(tmpdir(), "kern-f13c-"));
  const dataDir = join(tempRoot, "data");
  const worktreesDir = join(tempRoot, "worktrees");
  const binDir = join(tempRoot, "bin");
  const homeDir = join(tempRoot, "home");
  const repoDir = join(tempRoot, "sample-repo");
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(worktreesDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  mkdirSync(homeDir, { recursive: true });

  const claudeBin = join(binDir, "claude");
  writeFileSync(claudeBin, FAKE_CLAUDE_SCRIPT, "utf8");
  chmodSync(claudeBin, 0o755);
  symlinkSync(resolveSystemBinary("git"), join(binDir, "git"));

  initRepo(repoDir);
  const token = randomBytes(24).toString("hex");
  const kernd = spawn(
    kerndBinary,
    [
      "--data-dir",
      dataDir,
      "--worktrees-dir",
      worktreesDir,
      "--port",
      "0",
      "--token",
      token,
    ],
    {
      cwd: repoRoot,
      env: { ...process.env, HOME: homeDir, PATH: binDir },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  let stdout = "";
  let stderr = "";
  kernd.stdout?.setEncoding("utf8");
  kernd.stderr?.setEncoding("utf8");
  kernd.stderr?.on("data", (chunk: string) => {
    stderr += chunk;
  });
  const readyLine = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`kernd did not start: ${redact(stderr, token)}`)),
      15_000,
    );
    kernd.stdout?.on("data", (chunk: string) => {
      stdout += chunk;
      const index = stdout.indexOf("\n");
      if (index >= 0) {
        clearTimeout(timer);
        resolve(stdout.slice(0, index));
      }
    });
    kernd.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`kernd exited ${code}: ${redact(stderr, token)}`));
    });
  });
  const ready = JSON.parse(readyLine) as { port: number };
  await waitForHttp(`http://127.0.0.1:${ready.port}/health`, 10_000);
  const client = createKerndClient({
    endpoint: async () => ({
      url: `ws://127.0.0.1:${ready.port}/ws`,
      token,
    }),
    backoff: { initialMs: 30, maxMs: 120, jitter: 0 },
  });
  client.start();
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error("kernd connect timeout")),
      10_000,
    );
    if (client.getStatus() === "connected") {
      clearTimeout(timer);
      resolve();
      return;
    }
    const off = client.onStatus((status) => {
      if (status === "connected") {
        clearTimeout(timer);
        off();
        resolve();
      }
    });
  });
  return {
    repoDir,
    client,
    endpointUrl: `ws://127.0.0.1:${ready.port}/ws`,
    token,
    stop: async () => {
      await client.close();
      await stopProcess(kernd, false);
      rmSync(tempRoot, { recursive: true, force: true });
    },
  };
}

function probeChromium(): { available: boolean; diagnostic: string } {
  const script = `
const fs = require("node:fs");
let pw;
try { pw = require("@playwright/test"); }
catch (err) {
  process.stderr.write(String(err && err.message ? err.message : err));
  process.exit(2);
}
const exe = pw.chromium && pw.chromium.executablePath ? pw.chromium.executablePath() : "";
if (!exe || !fs.existsSync(exe)) {
  process.stderr.write("Chromium is not installed at " + (exe || "ms-playwright"));
  process.exit(1);
}
pw.chromium.launch({ headless: true }).then(async (browser) => {
  await browser.close();
}).catch((err) => {
  const message = err && err.message ? err.message : String(err);
  process.stderr.write(message);
  process.exit(1);
});
`;
  const result = spawnSync(process.execPath, ["-e", script], {
    cwd: repoRoot,
    encoding: "utf8",
    env: process.env,
    timeout: 15_000,
  });
  if (result.status === 0) {
    return { available: true, diagnostic: "" };
  }
  return {
    available: false,
    diagnostic: (
      result.stderr ||
      result.stdout ||
      "Chromium unavailable"
    ).trim(),
  };
}

async function runPlaywrightAgainstWeb(options: {
  port: number;
  origin: string;
  kerndUrl: string;
  kerndToken: string;
  grep: string;
  controlUrl?: string;
}): Promise<void> {
  const webEnv: NodeJS.ProcessEnv = {
    ...process.env,
    KERND_URL: options.kerndUrl,
    KERND_TOKEN: options.kerndToken,
  };
  delete webEnv.VITEST;
  delete webEnv.VITEST_WORKER_ID;
  delete webEnv.VITEST_POOL_ID;

  const web = spawn(
    "pnpm",
    [
      "--dir",
      "apps/desktop",
      "exec",
      "vite",
      "--config",
      "vite.web.config.ts",
      "--port",
      String(options.port),
      "--strictPort",
      "--host",
      "127.0.0.1",
    ],
    {
      cwd: repoRoot,
      detached: true,
      env: webEnv,
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  let webLog = "";
  web.stderr?.setEncoding("utf8");
  web.stderr?.on("data", (chunk: string) => {
    webLog += chunk;
  });

  try {
    await waitForHttp(options.origin, 25_000);
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      BASE_URL: options.origin,
      ...(options.controlUrl !== undefined
        ? { CONTROL_URL: options.controlUrl }
        : {}),
    };
    delete env.VITEST;
    delete env.VITEST_WORKER_ID;
    delete env.VITEST_POOL_ID;
    delete env.JEST_WORKER_ID;
    delete env.KERND_TOKEN;
    const result = await new Promise<{
      status: number | null;
      stdout: string;
      stderr: string;
    }>((resolve, reject) => {
      const child = spawn(
        "pnpm",
        [
          "exec",
          "playwright",
          "test",
          "-c",
          "tests/playwright/playwright.config.ts",
          "tests/playwright/f13c-builder.pw.ts",
          "-g",
          options.grep,
        ],
        { cwd: repoRoot, env, stdio: ["ignore", "pipe", "pipe"] },
      );
      let stdout = "";
      let stderr = "";
      child.stdout?.setEncoding("utf8");
      child.stderr?.setEncoding("utf8");
      child.stdout?.on("data", (chunk: string) => {
        stdout += chunk;
      });
      child.stderr?.on("data", (chunk: string) => {
        stderr += chunk;
      });
      child.once("error", reject);
      child.once("exit", (code) => {
        resolve({ status: code, stdout, stderr });
      });
    });
    const output = `${result.stdout}${result.stderr}`;
    expect(result.status, output).toBe(0);
  } finally {
    await stopProcess(web, true);
    if (web.exitCode !== null && webLog.includes("error")) {
      console.warn(webLog.slice(0, 500));
    }
  }
}

describe("F-13c Builder against kernd", () => {
  let harness: Harness | null = null;

  beforeAll(async () => {
    harness = await startHarness();
  }, 180_000);

  afterAll(async () => {
    if (harness !== null) {
      await harness.stop();
      harness = null;
    }
  }, 30_000);

  it("persists feature.create, accepts quoted workflow YAML, and writes a template without overwriting @AC-1 @AC-4 @AC-9", async () => {
    if (harness === null) {
      throw new Error("harness did not start");
    }
    const { client, repoDir } = harness;
    const detected = await client.request("workspace.detect", {
      rootPath: repoDir,
    });
    const workspace = await client.request("workspace.create", {
      name: "Proyecto Demo",
      rootPath: repoDir,
      repositories: detected.repositories.map((repo) => ({
        name: repo.name,
        path: repo.path,
        stack: repo.stack,
        packageManager: repo.packageManager ?? null,
        commands: repo.commands,
        port: repo.port ?? null,
        envFiles: repo.envFiles,
      })),
    });
    const repo = workspace.repositories[0];
    if (repo === undefined) {
      throw new Error("workspace has no repository");
    }

    const created = await client.request("feature.create", {
      workspaceId: workspace.id,
      title: "Buscador",
      description: "Detalle suficiente",
      attachments: [
        { kind: "file", name: "notas.txt", location: "texto pegado" },
        { kind: "file", name: "src/lib.ts", location: "src/lib.ts" },
      ],
    });
    const loaded = await client.request("feature.get", {
      featureId: created.id,
    });
    expect(loaded.title).toBe("Buscador");
    expect(loaded.description).toBe("Detalle suficiente");
    const byName = (left: { name: string }, right: { name: string }): number =>
      left.name.localeCompare(right.name);
    expect(loaded.attachments.slice().sort(byName)).toEqual(
      [
        { kind: "file", name: "notas.txt", location: "texto pegado" },
        { kind: "file", name: "src/lib.ts", location: "src/lib.ts" },
      ].sort(byName),
    );
    const listed = await client.request("feature.list", {
      workspaceId: workspace.id,
    });
    expect(
      listed.features.filter((feature) => feature.id === created.id),
    ).toHaveLength(1);

    const builtin = readFileSync(
      join(repoRoot, "templates", "investigar.yaml"),
      "utf8",
    );
    const builtinResult = await client.request("workflow.validate", {
      workspaceId: workspace.id,
      yaml: builtin,
    });
    expect(builtinResult.valid, JSON.stringify(builtinResult.errors)).toBe(
      true,
    );
    const quoted = await client.request("workflow.validate", {
      workspaceId: workspace.id,
      yaml: QUOTED_WORKFLOW,
    });
    expect(quoted.valid, JSON.stringify(quoted.errors)).toBe(true);

    const saved = await client.request("workflow.save_template", {
      repoId: repo.id,
      name: "mi-plantilla",
      yaml: QUOTED_WORKFLOW,
      overwrite: false,
    });
    const filePath = join(repoDir, ".kern", "workflows", "mi-plantilla.yaml");
    expect(readFileSync(filePath, "utf8")).toBe(QUOTED_WORKFLOW);
    const templates = await client.request("workflow.templates", {
      repoId: repo.id,
    });
    expect(
      templates.templates.some(
        (template) =>
          template.source === "repo" &&
          template.repoId === repo.id &&
          template.id === saved.id,
      ),
    ).toBe(true);

    await expect(
      client.request("workflow.save_template", {
        repoId: repo.id,
        name: "mi-plantilla",
        yaml: QUOTED_WORKFLOW,
        overwrite: false,
      }),
    ).rejects.toMatchObject({ code: -32004 });
    expect(readFileSync(filePath, "utf8")).toBe(QUOTED_WORKFLOW);
  }, 60_000);

  it("runs Builder creation, Setter approval, template save dialog and workflow execution in Chromium against real kernd @AC-1 @AC-3 @AC-4 @AC-9", async (ctx) => {
    const probe = probeChromium();
    if (!probe.available) {
      const hint = probe.diagnostic.includes("not installed")
        ? " Install Chromium with: pnpm exec playwright install chromium"
        : "";
      console.warn(`[F-13c real browser skipped] ${probe.diagnostic}.${hint}`);
      ctx.skip(probe.diagnostic);
    }
    if (harness === null) {
      throw new Error("harness did not start");
    }
    const listed = await harness.client.request("workspace.list", {});
    let workspaceId = listed.workspaces[0]?.id;
    if (workspaceId === undefined) {
      const detected = await harness.client.request("workspace.detect", {
        rootPath: harness.repoDir,
      });
      const createdWs = await harness.client.request("workspace.create", {
        name: "Proyecto Demo",
        rootPath: harness.repoDir,
        repositories: detected.repositories.map((repo) => ({
          name: repo.name,
          path: repo.path,
          stack: repo.stack,
          packageManager: repo.packageManager ?? null,
          commands: repo.commands,
          port: repo.port ?? null,
          envFiles: repo.envFiles,
        })),
      });
      workspaceId = createdWs.id;
    }

    await runPlaywrightAgainstWeb({
      port: REAL_WEB_PORT,
      origin: REAL_WEB_ORIGIN,
      kerndUrl: harness.endpointUrl,
      kerndToken: harness.token,
      grep: "@REAL-KERND",
    });

    // Verify the template file saved via the UI dialog exists on disk.
    const savedUiTemplatePath = join(
      harness.repoDir,
      ".kern",
      "workflows",
      "mi-plantilla-ui.yaml",
    );
    expect(existsSync(savedUiTemplatePath)).toBe(true);
    expect(readFileSync(savedUiTemplatePath, "utf8")).toContain(
      "name: Investigar",
    );

    // Verify the feature created in Chromium has an applied workflow and started.
    const features = await harness.client.request("feature.list", {
      workspaceId,
    });
    const uiFeature = features.features.find(
      (feature) => feature.title === "Buscador UI",
    );
    expect(uiFeature).toBeDefined();
    if (uiFeature === undefined) {
      throw new Error("missing UI-created feature");
    }
    const detail = await harness.client.request("feature.get", {
      featureId: uiFeature.id,
    });
    expect(detail.briefApprovedVersion).toBe(1);
    expect(detail.workflow).not.toBeNull();
    expect(
      detail.status !== "waiting_for_user" ||
        detail.steps.some((step) => step.status !== "pending"),
    ).toBe(true);
  }, 180_000);

  it("verifies Setter flow, live stream reconnect, drag-and-drop workflow editing and validation in Chromium @AC-2 @AC-3 @AC-6 @AC-7 @AC-8", async (ctx) => {
    const probe = probeChromium();
    if (!probe.available) {
      const hint = probe.diagnostic.includes("not installed")
        ? " Install Chromium with: pnpm exec playwright install chromium"
        : "";
      console.warn(
        `[F-13c ws-double browser skipped] ${probe.diagnostic}.${hint}`,
      );
      ctx.skip(probe.diagnostic);
    }

    const doubleServer = await startWsDouble(randomBytes(16).toString("hex"));
    try {
      await runPlaywrightAgainstWeb({
        port: DOUBLE_WEB_PORT,
        origin: DOUBLE_WEB_ORIGIN,
        kerndUrl: doubleServer.wsUrl,
        kerndToken: doubleServer.token,
        controlUrl: doubleServer.controlUrl,
        grep: "@WS-DOUBLE",
      });
    } finally {
      await doubleServer.stop();
    }
  }, 180_000);
});
