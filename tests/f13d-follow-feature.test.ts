import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  type FollowDoubleHandle,
  startFollowDouble,
} from "./f13d-ws-double.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const WEB_PORT = 5176;
const WEB_ORIGIN = `http://127.0.0.1:${WEB_PORT}`;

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

async function stopProcessGroup(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) {
    return;
  }
  const exited = new Promise<void>((resolve) => {
    child.once("exit", () => resolve());
  });
  const pid = child.pid;
  if (pid !== undefined) {
    try {
      process.kill(-pid, "SIGTERM");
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
      process.kill(-pid, "SIGKILL");
    } catch {
      child.kill("SIGKILL");
    }
  }
}

function probeChromium(): { available: boolean; diagnostic: string } {
  const script = `
const { chromium } = require("@playwright/test");
chromium.launch({ headless: true }).then(async (browser) => {
  await browser.close();
}).catch((err) => {
  process.stderr.write(err && err.message ? err.message : String(err));
  process.exit(1);
});
`;
  const result = spawnSync(process.execPath, ["-e", script], {
    cwd: repoRoot,
    encoding: "utf8",
    timeout: 15_000,
  });
  return result.status === 0
    ? { available: true, diagnostic: "" }
    : {
        available: false,
        diagnostic: (
          result.stderr ||
          result.stdout ||
          "Chromium unavailable"
        ).trim(),
      };
}

function cleanEnv(extra: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env, ...extra };
  for (const key of [
    "VITEST",
    "VITEST_WORKER_ID",
    "VITEST_POOL_ID",
    "JEST_WORKER_ID",
  ]) {
    delete env[key];
  }
  return env;
}

describe("F-13d Follow a running feature", () => {
  let double: FollowDoubleHandle | null = null;
  let web: ChildProcess | null = null;

  beforeAll(async () => {
    double = await startFollowDouble(randomBytes(16).toString("hex"));
    web = spawn(
      "pnpm",
      [
        "--dir",
        "apps/desktop",
        "exec",
        "vite",
        "--config",
        "vite.web.config.ts",
        "--port",
        String(WEB_PORT),
        "--strictPort",
        "--host",
        "127.0.0.1",
      ],
      {
        cwd: repoRoot,
        detached: true,
        env: cleanEnv({ KERND_URL: double.wsUrl, KERND_TOKEN: double.token }),
        stdio: "ignore",
      },
    );
    await waitForHttp(WEB_ORIGIN, 25_000);
  }, 60_000);

  afterAll(async () => {
    if (web !== null) {
      await stopProcessGroup(web);
    }
    if (double !== null) {
      await double.stop();
    }
  }, 30_000);

  // Async on purpose: the double lives in this process and must keep answering.
  async function runPlaywright(grep: string): Promise<void> {
    if (double === null) {
      throw new Error("double did not start");
    }
    const child = spawn(
      "pnpm",
      [
        "exec",
        "playwright",
        "test",
        "-c",
        "tests/playwright/playwright.config.ts",
        "tests/playwright/f13d-follow.pw.ts",
        "-g",
        grep,
      ],
      {
        cwd: repoRoot,
        env: cleanEnv({
          BASE_URL: WEB_ORIGIN,
          CONTROL_URL: double.controlUrl,
        }),
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    let output = "";
    child.stdout?.setEncoding("utf8");
    child.stderr?.setEncoding("utf8");
    child.stdout?.on("data", (chunk: string) => {
      output += chunk;
    });
    child.stderr?.on("data", (chunk: string) => {
      output += chunk;
    });
    const status = await new Promise<number | null>((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", resolve);
    });
    expect(status, output).toBe(0);
  }

  const acceptance: Array<[string, string]> = [
    [
      "the timeline advances live and answering from the inbox unblocks the feature @AC-1",
      "@AC-1",
    ],
    [
      "pausing freezes the clock, resuming continues it and cancelling asks first @AC-2",
      "@AC-2",
    ],
    [
      "editing a PR text and approving the delivery reaches kernd with the edited text @AC-4",
      "@AC-4",
    ],
    ["the permission dialog shows names and never values @AC-5", "@AC-5"],
  ];

  for (const [title, grep] of acceptance) {
    it(title, async (ctx) => {
      const probe = probeChromium();
      if (!probe.available) {
        console.warn(`[F-13d browser skipped] ${probe.diagnostic}`);
        ctx.skip(probe.diagnostic);
      }
      await runPlaywright(grep);
    }, 170_000);
  }
});
