import {
  type ChildProcess,
  type SpawnSyncReturns,
  spawn,
  spawnSync,
} from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import {
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
} from "node:fs";
import http from "node:http";
import net from "node:net";
import { networkInterfaces, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const binary = join(
  process.env.CARGO_TARGET_DIR ?? join(repoRoot, "target"),
  "debug",
  "kernd",
);
const TEST_TIMEOUT = 30_000;

function workspaceVersion(): string {
  const manifest = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const section = manifest.split("[workspace.package]")[1] ?? "";
  const match = section.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match?.[1]) {
    throw new Error("workspace.package version not found in Cargo.toml");
  }
  return match[1];
}

const version = workspaceVersion();

interface Ready {
  ready: boolean;
  port: number;
  version: string;
}

interface Exit {
  code: number | null;
  signal: NodeJS.Signals | null;
}

interface Kernd {
  child: ChildProcess;
  dataDir: string;
  ready: Ready;
  port: number;
  token: string;
  stdout: () => string;
  stderr: () => string;
  exited: Promise<Exit>;
}

const children: ChildProcess[] = [];
const tempDirs: string[] = [];

function withTimeout<T>(promise: Promise<T>, ms: number, what: string) {
  let timer: NodeJS.Timeout | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new Error(`timed out after ${ms}ms: ${what}`)),
      ms,
    );
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

function makeDataDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "kernd-f03-"));
  tempDirs.push(dir);
  return dir;
}

function baseEnv(extra: Record<string, string> = {}): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env, ...extra };
  if (!("KERND_TOKEN" in extra)) {
    delete env.KERND_TOKEN;
  }
  return env;
}

async function startKernd(
  options: { token?: string; env?: Record<string, string> } = {},
): Promise<Kernd> {
  const token = options.token ?? `f03-token-${randomUUID()}`;
  const dataDir = makeDataDir();
  const child = spawn(
    binary,
    ["--data-dir", dataDir, "--port", "0", "--token", token],
    { env: baseEnv(options.env), stdio: ["ignore", "pipe", "pipe"] },
  );
  children.push(child);

  let stdout = "";
  let stderr = "";
  child.stdout?.setEncoding("utf8");
  child.stderr?.setEncoding("utf8");

  const exited = new Promise<Exit>((resolve) => {
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });

  const firstLine = new Promise<string>((resolve, reject) => {
    child.stdout?.on("data", (chunk: string) => {
      stdout += chunk;
      const newline = stdout.indexOf("\n");
      if (newline >= 0) {
        resolve(stdout.slice(0, newline));
      }
    });
    child.stderr?.on("data", (chunk: string) => {
      stderr += chunk;
    });
    child.once("error", reject);
    void exited.then(() =>
      reject(new Error(`kernd exited before ready. stderr: ${stderr}`)),
    );
  });

  const line = await withTimeout(firstLine, 15_000, "kernd ready line");
  const ready = JSON.parse(line) as Ready;
  return {
    child,
    dataDir,
    ready,
    port: ready.port,
    token,
    stdout: () => stdout,
    stderr: () => stderr,
    exited,
  };
}

function runKerndOnce(
  args: string[],
  env: Record<string, string> = {},
): SpawnSyncReturns<string> {
  return spawnSync(binary, ["--data-dir", makeDataDir(), ...args], {
    encoding: "utf8",
    env: baseEnv(env),
    timeout: 15_000,
  });
}

function openSocket(url: string): Promise<WebSocket> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url);
    socket.addEventListener("open", () => resolve(socket), { once: true });
    socket.addEventListener(
      "error",
      () => reject(new Error(`WebSocket failed to open: ${url}`)),
      { once: true },
    );
  });
}

function nextMessage(socket: WebSocket): Promise<unknown> {
  return withTimeout(
    new Promise<unknown>((resolve, reject) => {
      socket.addEventListener(
        "message",
        (event) => resolve(JSON.parse(String(event.data))),
        { once: true },
      );
      socket.addEventListener(
        "close",
        () => reject(new Error("socket closed while waiting for a message")),
        { once: true },
      );
    }),
    10_000,
    "websocket message",
  );
}

async function exchange(socket: WebSocket, text: string): Promise<unknown> {
  const reply = nextMessage(socket);
  socket.send(text);
  return reply;
}

const PING = '{"jsonrpc":"2.0","id":1,"method":"ping"}';

// F-04: every connection must complete the protocol handshake first.
async function handshake(socket: WebSocket): Promise<void> {
  const reply = await exchange(
    socket,
    '{"jsonrpc":"2.0","id":0,"method":"handshake","params":{"protocolVersion":1}}',
  );
  expect(reply).toMatchObject({ jsonrpc: "2.0", id: 0 });
  expect(reply).toHaveProperty("result.protocolVersion", 1);
}

type UpgradeOutcome =
  | { kind: "upgrade"; status: number }
  | { kind: "response"; status: number };

function rawUpgrade(
  port: number,
  path: string,
  headers: Record<string, string> = {},
): Promise<UpgradeOutcome> {
  return withTimeout(
    new Promise<UpgradeOutcome>((resolve, reject) => {
      const request = http.request({
        host: "127.0.0.1",
        port,
        path,
        headers: {
          Connection: "Upgrade",
          Upgrade: "websocket",
          "Sec-WebSocket-Version": "13",
          "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
          ...headers,
        },
      });
      request.on("upgrade", (response, socket) => {
        socket.destroy();
        resolve({ kind: "upgrade", status: response.statusCode ?? 0 });
      });
      request.on("response", (response) => {
        response.resume();
        resolve({ kind: "response", status: response.statusCode ?? 0 });
      });
      request.on("error", reject);
      request.end();
    }),
    10_000,
    "raw upgrade request",
  );
}

function logFileContents(dataDir: string): string[] {
  const logsDir = join(dataDir, "logs");
  if (!existsSync(logsDir)) {
    return [];
  }
  return readdirSync(logsDir)
    .filter((name) => name.startsWith("kernd.log"))
    .map((name) => readFileSync(join(logsDir, name), "utf8"));
}

beforeAll(() => {
  const build = spawnSync("cargo", ["build", "-p", "kernd"], {
    cwd: repoRoot,
    encoding: "utf8",
  });
  expect(build.status, build.stdout + build.stderr).toBe(0);
  expect(existsSync(binary), `missing binary at ${binary}`).toBe(true);
}, 600_000);

afterEach(() => {
  for (const child of children.splice(0)) {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill();
    }
  }
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

describe("F-03 kernd skeleton", () => {
  it("compiles and passes its Rust unit and integration tests @AC-1", () => {
    const result = spawnSync("cargo", ["test", "-p", "kernd"], {
      cwd: repoRoot,
      encoding: "utf8",
    });
    const output = result.stdout + result.stderr;
    expect(result.status, output).toBe(0);
    expect(output).toMatch(/test result: ok\. [1-9]\d* passed; 0 failed/);
    expect(output).not.toMatch(/test result: FAILED/);
  }, 600_000);

  it(
    "prints `kernd <version>` for --version and exits 0 without a token @AC-2",
    () => {
      const result = runKerndOnce(["--version"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toBe(`kernd ${version}\n`);
    },
    TEST_TIMEOUT,
  );

  it(
    "prints a single ready JSON line and listens on loopback only @AC-3",
    async () => {
      const kernd = await startKernd();
      expect(kernd.ready.ready).toBe(true);
      expect(kernd.ready.port).toBeGreaterThan(0);
      expect(kernd.ready.version).toBe(version);
      expect(Object.keys(kernd.ready)).toEqual(["ready", "port", "version"]);

      const socket = await openSocket(
        `ws://127.0.0.1:${kernd.port}/ws?token=${kernd.token}`,
      );
      await handshake(socket);
      const reply = await exchange(socket, PING);
      expect(reply).toEqual({ jsonrpc: "2.0", id: 1, result: "pong" });
      socket.close();

      const health = await fetch(`http://127.0.0.1:${kernd.port}/health`);
      expect(health.status).toBe(200);

      expect(kernd.stdout().split("\n").filter(Boolean)).toHaveLength(1);

      const external = Object.values(networkInterfaces())
        .flat()
        .find((entry) => entry?.family === "IPv4" && !entry.internal);
      if (external) {
        const outcome = await new Promise<string>((resolve) => {
          const connection = net.connect(kernd.port, external.address);
          connection.once("connect", () => {
            connection.destroy();
            resolve("connected");
          });
          connection.once("error", (error: NodeJS.ErrnoException) =>
            resolve(error.code ?? "error"),
          );
        });
        expect(outcome).not.toBe("connected");
      }
    },
    TEST_TIMEOUT,
  );

  it(
    "answers ping with pong using a query token or a Bearer header @AC-4",
    async () => {
      const kernd = await startKernd();

      const socket = await openSocket(
        `ws://127.0.0.1:${kernd.port}/ws?token=${kernd.token}`,
      );
      await handshake(socket);
      const reply = await exchange(socket, PING);
      expect(reply).toEqual({ jsonrpc: "2.0", id: 1, result: "pong" });
      socket.close();

      const bearer = await rawUpgrade(kernd.port, "/ws", {
        Authorization: `Bearer ${kernd.token}`,
      });
      expect(bearer).toEqual({ kind: "upgrade", status: 101 });
    },
    TEST_TIMEOUT,
  );

  it(
    "rejects missing or wrong tokens with 401 and no WebSocket @AC-5",
    async () => {
      const kernd = await startKernd();
      const wrong = "definitely-wrong";

      const cases: Array<[string, string, Record<string, string>]> = [
        ["no token", "/ws", {}],
        ["wrong bearer", "/ws", { Authorization: `Bearer ${wrong}` }],
        ["wrong query", `/ws?token=${wrong}`, {}],
        [
          "good bearer with wrong query",
          `/ws?token=${wrong}`,
          { Authorization: `Bearer ${kernd.token}` },
        ],
      ];
      for (const [label, path, headers] of cases) {
        const outcome = await rawUpgrade(kernd.port, path, headers);
        expect(outcome, label).toEqual({ kind: "response", status: 401 });
      }

      await expect(
        openSocket(`ws://127.0.0.1:${kernd.port}/ws?token=${wrong}`),
      ).rejects.toThrow();
    },
    TEST_TIMEOUT,
  );

  it(
    "returns method_not_found and parse_error without closing the connection @AC-6",
    async () => {
      const kernd = await startKernd();
      const socket = await openSocket(
        `ws://127.0.0.1:${kernd.port}/ws?token=${kernd.token}`,
      );
      await handshake(socket);

      const unknown = await exchange(
        socket,
        '{"jsonrpc":"2.0","id":2,"method":"nope"}',
      );
      expect(unknown).toMatchObject({
        jsonrpc: "2.0",
        id: 2,
        error: { code: -32601 },
      });

      const invalid = await exchange(socket, "{not json");
      expect(invalid).toMatchObject({
        jsonrpc: "2.0",
        id: null,
        error: { code: -32700 },
      });

      const pong = await exchange(
        socket,
        '{"jsonrpc":"2.0","id":3,"method":"ping"}',
      );
      expect(pong).toEqual({ jsonrpc: "2.0", id: 3, result: "pong" });
      socket.close();
    },
    TEST_TIMEOUT,
  );

  it(
    "serves GET /health without authentication @AC-7",
    async () => {
      const kernd = await startKernd();
      const response = await fetch(`http://127.0.0.1:${kernd.port}/health`);
      expect(response.status).toBe(200);
      expect(await response.json()).toEqual({ status: "ok", version });
    },
    TEST_TIMEOUT,
  );

  for (const signal of ["SIGTERM", "SIGINT"] as const) {
    it(
      `closes open connections and exits 0 on ${signal} @AC-8`,
      async () => {
        const kernd = await startKernd();
        const socket = await openSocket(
          `ws://127.0.0.1:${kernd.port}/ws?token=${kernd.token}`,
        );
        const closed = withTimeout(
          new Promise<void>((resolve) =>
            socket.addEventListener("close", () => resolve(), { once: true }),
          ),
          10_000,
          "websocket close",
        );

        kernd.child.kill(signal);

        await closed;
        const exit = await withTimeout(kernd.exited, 10_000, "kernd exit");
        expect(exit).toEqual({ code: 0, signal: null });
      },
      TEST_TIMEOUT,
    );
  }

  it(
    "fails with a clear error and non-zero exit without a token @AC-9",
    () => {
      for (const env of [{}, { KERND_TOKEN: "" }]) {
        const result = runKerndOnce([], env);
        expect(result.status).not.toBe(0);
        expect(result.status).not.toBeNull();
        expect(result.stdout).toBe("");
        expect(result.stderr).toContain("KERND_TOKEN");
      }
    },
    TEST_TIMEOUT,
  );

  it(
    "never writes the token to stdout or log files @AC-10",
    async () => {
      const token = `f03-secret-${randomUUID()}`;
      const kernd = await startKernd({ token, env: { RUST_LOG: "debug" } });

      const socket = await openSocket(
        `ws://127.0.0.1:${kernd.port}/ws?token=${token}`,
      );
      await handshake(socket);
      const reply = await exchange(socket, PING);
      expect(reply).toEqual({ jsonrpc: "2.0", id: 1, result: "pong" });
      socket.close();

      const rejected = await rawUpgrade(
        kernd.port,
        `/ws?token=${token}-wrong`,
        { Authorization: "Bearer another-wrong-token" },
      );
      expect(rejected).toEqual({ kind: "response", status: 401 });

      kernd.child.kill("SIGTERM");
      const exit = await withTimeout(kernd.exited, 10_000, "kernd exit");
      expect(exit.code).toBe(0);

      expect(kernd.stdout()).not.toContain(token);
      const logs = logFileContents(kernd.dataDir);
      expect(logs.length).toBeGreaterThan(0);
      for (const content of logs) {
        expect(content).not.toContain(token);
      }
      // stderr is a log sink as well.
      expect(kernd.stderr()).not.toContain(token);
    },
    TEST_TIMEOUT,
  );
});
