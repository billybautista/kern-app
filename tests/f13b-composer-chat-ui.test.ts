import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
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

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const kerndBinary = join(
  process.env.CARGO_TARGET_DIR ?? join(repoRoot, "target"),
  "debug",
  "kernd",
);
const fakeCodexSource = join(
  repoRoot,
  "crates/agents/tests/fixtures/fake-codex.sh",
);

interface ChromiumProbeResult {
  available: boolean;
  diagnostic: string;
}

interface BrowserHarness {
  tempRoot: string;
  dataDir: string;
  perfChatId: string;
  webOrigin: string;
  stop: () => Promise<void>;
}

function redactToken(text: string, token: string): string {
  return token.length > 0 ? text.replaceAll(token, "<redacted>") : text;
}

function withTimeout<T>(
  promise: Promise<T>,
  ms: number,
  label: string,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    promise,
    new Promise<never>((_, reject) => {
      timer = setTimeout(
        () => reject(new Error(`Timed out after ${ms}ms: ${label}`)),
        ms,
      );
    }),
  ]).finally(() => {
    if (timer !== undefined) {
      clearTimeout(timer);
    }
  });
}

async function waitForHttpReady(url: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) {
        return;
      }
    } catch {
      // keep polling until deadline
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(
    `Service at ${url} did not become ready within ${timeoutMs}ms`,
  );
}

function probePlaywrightChromium(): ChromiumProbeResult {
  const env: NodeJS.ProcessEnv = { ...process.env };
  delete env.VITEST;
  delete env.VITEST_WORKER_ID;
  delete env.VITEST_POOL_ID;
  delete env.JEST_WORKER_ID;

  const script = `
const fs = require("node:fs");
let pw;
try {
  pw = require("@playwright/test");
} catch (err) {
  const msg = err && err.message ? err.message : String(err);
  process.stderr.write("@playwright/test is not installed: " + msg + "\\n");
  process.exit(2);
}
const exe = pw.chromium && typeof pw.chromium.executablePath === "function"
  ? pw.chromium.executablePath()
  : "";
if (!exe || !fs.existsSync(exe)) {
  process.stderr.write(
    "Chromium is not installed (expected executable at " +
      (exe || "ms-playwright") +
      "). Run: pnpm exec playwright install chromium\\n"
  );
  process.exit(1);
}
`;

  const res = spawnSync(process.execPath, ["-e", script], {
    cwd: repoRoot,
    encoding: "utf8",
    env,
  });

  if (res.status === 0) {
    return { available: true, diagnostic: "" };
  }
  const detail = (res.stderr || res.stdout || "Chromium unavailable").trim();
  return { available: false, diagnostic: detail };
}

function resolveSystemBinary(name: string): string {
  const out = spawnSync("which", [name], { encoding: "utf8" });
  const resolved = out.stdout?.trim() ?? "";
  if (out.status !== 0 || resolved.length === 0) {
    throw new Error(`Required system binary '${name}' not found on PATH`);
  }
  return resolved;
}

function initDisposableGitRepo(repoDir: string): void {
  mkdirSync(repoDir, { recursive: true });
  const runGit = (args: string[]): void => {
    const res = spawnSync("git", args, {
      cwd: repoDir,
      encoding: "utf8",
      env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
    });
    if (res.status !== 0) {
      throw new Error(`git ${args.join(" ")} failed: ${res.stderr}`);
    }
  };
  runGit(["init", "-b", "main"]);
  runGit(["config", "user.name", "Kern Fixture"]);
  runGit(["config", "user.email", "fixture@kern.local"]);
  writeFileSync(join(repoDir, "README.md"), "# sample-repo\n", "utf8");
  runGit(["add", "."]);
  runGit(["commit", "-m", "initial fixture commit"]);
}

function buildVariedMessageBody(seq: number): string {
  const tag = `[MSG-${String(seq).padStart(4, "0")}]`;
  const variant = seq % 4;
  if (variant === 0) {
    return `${tag} Resumen breve de estado para la iteración ${seq}.`;
  }
  if (variant === 1) {
    return `${tag} Revisión detallada:\n\n- Verificar invariantes de secuencia\n- Preservar posición de lectura\n- Mantener el árbol DOM acotado durante el desplazamiento`;
  }
  if (variant === 2) {
    return `${tag} Fragmento de referencia:\n\n\`\`\`ts\nexport function computeWindow(seq: number): number {\n  return seq * 2;\n}\n\`\`\``;
  }
  return `${tag} Nota extensa en varios párrafos para variar la altura renderizada de la fila ${seq}.\n\nSegundo párrafo con formato **negrita** y \`código en línea\` para ejercitar el renderizador Markdown sin bloquear el hilo principal.`;
}

function seedTwoThousandMessages(dbPath: string, chatId: string): void {
  const statements: string[] = ["BEGIN IMMEDIATE;"];
  for (let seq = 1; seq <= 2000; seq += 1) {
    const id = `seed-msg-${String(seq).padStart(4, "0")}`;
    const role = seq % 2 === 1 ? "user" : "assistant";
    const text = buildVariedMessageBody(seq).replaceAll("'", "''");
    const second = String(seq % 60).padStart(2, "0");
    const minute = String(Math.floor(seq / 60) % 60).padStart(2, "0");
    const hour = String(Math.floor(seq / 3600) % 24).padStart(2, "0");
    const createdAt = `2026-01-01T${hour}:${minute}:${second}Z`;
    statements.push(
      `INSERT INTO chat_messages (id, chat_id, seq, role, text, state, turn_id, created_at) VALUES ('${id}', '${chatId}', ${seq}, '${role}', '${text}', 'final', NULL, '${createdAt}');`,
    );
  }
  statements.push(
    `UPDATE chats SET updated_at = '2026-01-02T00:00:00Z' WHERE id = '${chatId}';`,
  );
  statements.push("COMMIT;");

  const sql = statements.join("\n");
  let lastError = "sqlite3 seed failed";
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const sqlite = spawnSync("sqlite3", [dbPath], {
      input: sql,
      encoding: "utf8",
    });
    if (sqlite.status === 0) {
      return;
    }
    lastError = sqlite.stderr || lastError;
    spawnSync("sleep", ["0.2"]);
  }
  throw new Error(`sqlite3 seed failed: ${lastError}`);
}

async function stopSpawnedProcess(
  child: ChildProcess,
  isProcessGroup: boolean,
): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) {
    return;
  }
  const exited = new Promise<void>((resolve) => {
    child.once("exit", () => resolve());
  });

  const pid = child.pid;
  if (pid !== undefined) {
    try {
      if (isProcessGroup) {
        process.kill(-pid, "SIGTERM");
      } else {
        process.kill(pid, "SIGTERM");
      }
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
      if (isProcessGroup) {
        process.kill(-pid, "SIGKILL");
      } else {
        process.kill(pid, "SIGKILL");
      }
    } catch {
      child.kill("SIGKILL");
    }
    await Promise.race([
      exited,
      new Promise<void>((resolve) => setTimeout(resolve, 2000)),
    ]);
  }
}

async function startBrowserHarness(): Promise<BrowserHarness> {
  if (!existsSync(kerndBinary)) {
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

  const tempRoot = mkdtempSync(join(tmpdir(), "kern-f13b-"));
  const dataDir = join(tempRoot, "data");
  const worktreesDir = join(tempRoot, "worktrees");
  const binDir = join(tempRoot, "bin");
  const homeDir = join(tempRoot, "home");
  const repoDir = join(tempRoot, "sample-repo");
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(worktreesDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  mkdirSync(homeDir, { recursive: true });

  // Exclusive PATH with fake-codex.sh as `codex` and system `git`.
  const codexDest = join(binDir, "codex");
  copyFileSync(fakeCodexSource, codexDest);
  chmodSync(codexDest, 0o755);
  const gitBin = resolveSystemBinary("git");
  symlinkSync(gitBin, join(binDir, "git"));

  initDisposableGitRepo(repoDir);

  const token = randomBytes(24).toString("hex");
  const kerndChild = spawn(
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
      env: {
        HOME: homeDir,
        TMPDIR: tmpdir(),
        PATH: `${binDir}:/usr/bin:/bin`,
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );

  let kerndStdout = "";
  let kerndStderr = "";
  kerndChild.stdout?.setEncoding("utf8");
  kerndChild.stderr?.setEncoding("utf8");

  let devWebChild: ChildProcess | null = null;

  const cleanupAll = async (): Promise<void> => {
    if (devWebChild !== null) {
      await stopSpawnedProcess(devWebChild, true);
    }
    await stopSpawnedProcess(kerndChild, false);
    rmSync(tempRoot, { recursive: true, force: true });
  };

  try {
    const readyLine = await withTimeout(
      new Promise<string>((resolve, reject) => {
        kerndChild.stdout?.on("data", (chunk: string) => {
          kerndStdout += chunk;
          const idx = kerndStdout.indexOf("\n");
          if (idx >= 0) {
            resolve(kerndStdout.slice(0, idx));
          }
        });
        kerndChild.stderr?.on("data", (chunk: string) => {
          kerndStderr += chunk;
        });
        kerndChild.once("error", reject);
        kerndChild.once("exit", (code) => {
          reject(
            new Error(
              `kernd exited early (${code}): ${redactToken(kerndStderr, token)}`,
            ),
          );
        });
      }),
      15_000,
      "kernd ready line",
    );

    const ready = JSON.parse(readyLine) as { port: number };
    await waitForHttpReady(`http://127.0.0.1:${ready.port}/health`, 10_000);

    // Seed workspace + 2,000-message chat and confirm pagination over kernd RPC.
    const client = createKerndClient({
      endpoint: async () => ({
        url: `ws://127.0.0.1:${ready.port}/ws`,
        token,
      }),
      backoff: { initialMs: 30, maxMs: 120, jitter: 0 },
    });
    client.start();

    await withTimeout(
      new Promise<void>((resolve) => {
        if (client.getStatus() === "connected") {
          resolve();
          return;
        }
        const off = client.onStatus((next) => {
          if (next === "connected") {
            off();
            resolve();
          }
        });
      }),
      10_000,
      "kernd client connect",
    );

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

    const perfChat = await client.request("chat.create", {
      workspaceId: workspace.id,
      repoId: null,
      provider: "codex",
      model: null,
      permission: "read_only",
      title: "Historial largo 2000",
    });

    seedTwoThousandMessages(join(dataDir, "kern.db"), perfChat.id);

    // Confirm all 2,000 messages paginate cleanly through kernd before browser run.
    let beforeSeq: number | null = null;
    let totalConfirmed = 0;
    let lowestSeq: number | null = null;
    let highestSeq: number | null = null;
    while (true) {
      const page = await client.request("chat.get", {
        chatId: perfChat.id,
        beforeSeq,
        limit: 200,
      });
      expect(page.messages.length).toBeGreaterThan(0);
      totalConfirmed += page.messages.length;
      const first = page.messages[0]?.seq ?? null;
      const last = page.messages[page.messages.length - 1]?.seq ?? null;
      if (first !== null && (lowestSeq === null || first < lowestSeq)) {
        lowestSeq = first;
      }
      if (last !== null && (highestSeq === null || last > highestSeq)) {
        highestSeq = last;
      }
      if (page.nextBeforeSeq === undefined || page.nextBeforeSeq === null) {
        break;
      }
      beforeSeq = page.nextBeforeSeq;
    }
    expect(totalConfirmed).toBe(2000);
    expect(lowestSeq).toBe(1);
    expect(highestSeq).toBe(2000);

    await client.close();

    // Run Vite with the normal renderer config on an OS-assigned loopback port.
    const webEnv: NodeJS.ProcessEnv = {
      ...process.env,
      KERND_URL: `ws://127.0.0.1:${ready.port}/ws`,
      KERND_TOKEN: token,
    };
    delete webEnv.VITEST;
    delete webEnv.VITEST_WORKER_ID;
    delete webEnv.VITEST_POOL_ID;

    let devWebStderr = "";
    const viteScript = `
      import { createServer } from "vite";
      const server = await createServer({
        configFile: "vite.web.config.ts",
        server: { host: "127.0.0.1", port: 0, strictPort: true },
      });
      await server.listen();
      process.stdout.write("KERN_WEB_PORT=" + server.httpServer.address().port + "\\n");
    `;
    const webChild = spawn(
      process.execPath,
      ["--input-type=module", "-e", viteScript],
      {
        cwd: join(repoRoot, "apps/desktop"),
        detached: true,
        env: webEnv,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    devWebChild = webChild;
    webChild.stderr?.setEncoding("utf8");
    webChild.stderr?.on("data", (chunk: string) => {
      devWebStderr += chunk;
    });

    const webPort = await withTimeout(
      new Promise<string>((resolve, reject) => {
        let stdout = "";
        webChild.stdout?.setEncoding("utf8");
        webChild.stdout?.on("data", (chunk: string) => {
          stdout += chunk;
          const port = /^KERN_WEB_PORT=(\d+)$/m.exec(stdout)?.[1];
          if (port !== undefined) {
            resolve(port);
          }
        });
        webChild.once("error", reject);
        webChild.once("exit", (code) => {
          reject(
            new Error(
              `Vite exited early (${code}): ${redactToken(devWebStderr, token)}`,
            ),
          );
        });
      }),
      25_000,
      "Vite listen",
    );
    const webOrigin = `http://127.0.0.1:${webPort}`;
    await waitForHttpReady(webOrigin, 10_000);

    return {
      tempRoot,
      dataDir,
      perfChatId: perfChat.id,
      webOrigin,
      stop: cleanupAll,
    };
  } catch (err) {
    await cleanupAll();
    throw err;
  }
}

function runPlaywrightCase(
  webOrigin: string,
  grepPattern: string,
): {
  status: number | null;
  output: string;
} {
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    BASE_URL: webOrigin,
  };
  delete env.VITEST;
  delete env.VITEST_WORKER_ID;
  delete env.VITEST_POOL_ID;
  delete env.JEST_WORKER_ID;
  delete env.KERND_TOKEN;

  const result = spawnSync(
    "pnpm",
    [
      "exec",
      "playwright",
      "test",
      "-c",
      "tests/playwright/playwright.config.ts",
      "tests/playwright/f13b-chat.pw.ts",
      "-g",
      grepPattern,
    ],
    {
      cwd: repoRoot,
      encoding: "utf8",
      env,
    },
  );

  return {
    status: result.status,
    output: (result.stdout ?? "") + (result.stderr ?? ""),
  };
}

describe("F-13b Composer and Chat mode UI", () => {
  let probe: ChromiumProbeResult;
  let harness: BrowserHarness | null = null;

  beforeAll(async () => {
    probe = probePlaywrightChromium();
    if (probe.available) {
      harness = await startBrowserHarness();
    }
  }, 180_000);

  afterAll(async () => {
    if (harness !== null) {
      await harness.stop();
      harness = null;
    }
  }, 30_000);

  it("streams deltas, approves permission, steers active turn, and stops turn against fake Codex @AC-1", (ctx) => {
    if (!probe.available) {
      console.warn(
        `[F-13b @AC-1 skipped] ${probe.diagnostic}. Install Chromium with: pnpm exec playwright install chromium`,
      );
      ctx.skip(probe.diagnostic);
    }
    if (harness === null) {
      throw new Error("Browser harness is unavailable");
    }
    const run = runPlaywrightCase(harness.webOrigin, "@AC-1");
    expect(run.status, run.output).toBe(0);
  }, 120_000);

  it("scrolls 2,000 varied-height messages with bounded DOM and no long tasks over 50 ms @AC-2", (ctx) => {
    if (!probe.available) {
      console.warn(
        `[F-13b @AC-2 skipped] ${probe.diagnostic}. Install Chromium with: pnpm exec playwright install chromium`,
      );
      ctx.skip(probe.diagnostic);
    }
    if (harness === null) {
      throw new Error("Browser harness is unavailable");
    }
    const run = runPlaywrightCase(harness.webOrigin, "@AC-2");
    expect(run.status, run.output).toBe(0);
  }, 120_000);

  it("passes desktop renderer unit and integration tests for composer, chat stream, sidebar, and reconciliation @AC-3 @AC-4 @AC-5 @AC-6 @AC-7 @AC-8 @AC-9 @AC-10 @AC-11", () => {
    const desktopTests = spawnSync("pnpm", ["--filter", "desktop", "test"], {
      cwd: repoRoot,
      encoding: "utf8",
      env: process.env,
    });
    const output = (desktopTests.stdout ?? "") + (desktopTests.stderr ?? "");
    expect(desktopTests.status, output).toBe(0);
    for (const ac of [
      "@AC-3",
      "@AC-4",
      "@AC-5",
      "@AC-6",
      "@AC-7",
      "@AC-8",
      "@AC-9",
      "@AC-10",
      "@AC-11",
    ]) {
      expect(output, `expected desktop tests to verify ${ac}`).toContain(ac);
    }
  }, 90_000);

  it("declares @playwright/test at the root manifest and keeps crates/ and protocol-ts untouched", () => {
    const rootPkg = JSON.parse(
      readFileSync(join(repoRoot, "package.json"), "utf8"),
    ) as { devDependencies?: Record<string, string> };
    expect(rootPkg.devDependencies?.["@playwright/test"]).toBeTruthy();

    const branchOut = spawnSync("git", ["branch", "--show-current"], {
      cwd: repoRoot,
      encoding: "utf8",
    });
    const currentBranch = (branchOut.stdout ?? "").trim();

    let changedPaths: string[] = [];
    if (currentBranch.includes("f-13b")) {
      const status = spawnSync("git", ["status", "--porcelain"], {
        cwd: repoRoot,
        encoding: "utf8",
      });
      expect(status.status).toBe(0);
      changedPaths = (status.stdout ?? "")
        .split("\n")
        .map((line) => line.slice(3).trim())
        .filter((line) => line.length > 0);
    } else {
      const commitOut = spawnSync(
        "git",
        ["log", "--format=%H", "--grep=^feat: F-13b", "-n", "1"],
        { cwd: repoRoot, encoding: "utf8" },
      );
      const commit = (commitOut.stdout ?? "").trim();
      if (commit.length > 0) {
        const diff = spawnSync(
          "git",
          ["diff", "--name-only", `${commit}^`, commit],
          { cwd: repoRoot, encoding: "utf8" },
        );
        expect(diff.status).toBe(0);
        changedPaths = (diff.stdout ?? "")
          .split("\n")
          .map((line) => line.trim())
          .filter((line) => line.length > 0);
      }
    }

    for (const filePath of changedPaths) {
      expect(
        filePath.startsWith("crates/"),
        `F-13b must not modify crates/: ${filePath}`,
      ).toBe(false);
      expect(
        filePath.startsWith("packages/protocol-ts/"),
        `F-13b must not modify generated protocol: ${filePath}`,
      ).toBe(false);
    }
  });
});
