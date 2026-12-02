import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
} from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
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
const LONG_TIMEOUT = 600_000;
const PROTOCOL_VERSION = 1;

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
  exited: Promise<Exit>;
  url: () => string;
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

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "kernd-f04-"));
  tempDirs.push(dir);
  return dir;
}

async function startKernd(
  options: { dataDirName?: string } = {},
): Promise<Kernd> {
  const token = `f04-token-${randomUUID()}`;
  const root = makeTempDir();
  const dataDir = options.dataDirName ? join(root, options.dataDirName) : root;
  const env: NodeJS.ProcessEnv = { ...process.env };
  delete env.KERND_TOKEN;
  const child = spawn(
    binary,
    ["--data-dir", dataDir, "--port", "0", "--token", token],
    { env, stdio: ["ignore", "pipe", "pipe"] },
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
    exited,
    url: () => `ws://127.0.0.1:${ready.port}/ws?token=${token}`,
  };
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
      const onMessage = (event: MessageEvent) => {
        socket.removeEventListener("close", onClose);
        resolve(JSON.parse(String(event.data)));
      };
      const onClose = () => {
        socket.removeEventListener("message", onMessage);
        reject(new Error("socket closed while waiting for a message"));
      };
      socket.addEventListener("message", onMessage, { once: true });
      socket.addEventListener("close", onClose, { once: true });
    }),
    10_000,
    "websocket message",
  );
}

async function exchange(
  socket: WebSocket,
  message: string | Uint8Array,
): Promise<unknown> {
  const reply = nextMessage(socket);
  socket.send(message);
  return reply;
}

function request(id: unknown, method: string, params?: unknown): string {
  return JSON.stringify({
    jsonrpc: "2.0",
    id,
    method,
    ...(params === undefined ? {} : { params }),
  });
}

function handshakeMessage(protocolVersion: unknown = PROTOCOL_VERSION) {
  return request(0, "handshake", { protocolVersion });
}

async function connected(kernd: Kernd): Promise<WebSocket> {
  const socket = await openSocket(kernd.url());
  const reply = await exchange(socket, handshakeMessage());
  expect(reply).toEqual({
    jsonrpc: "2.0",
    id: 0,
    result: { protocolVersion: PROTOCOL_VERSION, serverVersion: version },
  });
  return socket;
}

function closeEvent(socket: WebSocket) {
  return withTimeout(
    new Promise<{ code: number; reason: string }>((resolve) =>
      socket.addEventListener(
        "close",
        (event) => resolve({ code: event.code, reason: event.reason }),
        { once: true },
      ),
    ),
    10_000,
    "websocket close",
  );
}

function expectSilence(socket: WebSocket, ms: number): Promise<void> {
  return new Promise((resolve, reject) => {
    const onMessage = (event: MessageEvent) =>
      reject(new Error(`unexpected message: ${String(event.data)}`));
    socket.addEventListener("message", onMessage);
    setTimeout(() => {
      socket.removeEventListener("message", onMessage);
      resolve();
    }, ms);
  });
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
      const req = http.request({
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
      req.on("upgrade", (response, socket) => {
        socket.destroy();
        resolve({ kind: "upgrade", status: response.statusCode ?? 0 });
      });
      req.on("response", (response) => {
        response.resume();
        resolve({ kind: "response", status: response.statusCode ?? 0 });
      });
      req.on("error", reject);
      req.end();
    }),
    10_000,
    "raw upgrade request",
  );
}

function runCommand(command: string, args: string[]) {
  return spawnSync(command, args, { cwd: repoRoot, encoding: "utf8" });
}

beforeAll(() => {
  const build = runCommand("cargo", ["build", "-p", "kernd"]);
  expect(build.status, build.stdout + build.stderr).toBe(0);
  expect(existsSync(binary), `missing binary at ${binary}`).toBe(true);
}, LONG_TIMEOUT);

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

describe("F-04 protocol and generated types", () => {
  it(
    "passes the protocol round-trip tests @AC-1",
    () => {
      const result = runCommand("cargo", ["test", "-p", "protocol"]);
      const output = result.stdout + result.stderr;
      expect(result.status, output).toBe(0);
      expect(output).toMatch(/test result: ok\. [1-9]\d* passed; 0 failed/);
    },
    LONG_TIMEOUT,
  );

  it(
    "generates deterministic TypeScript that matches the committed file @AC-2",
    () => {
      const tmp = makeTempDir();
      mkdirSync(join(tmp, "a"));
      mkdirSync(join(tmp, "b"));
      const first = join(tmp, "a", "generated.ts");
      const second = join(tmp, "b", "generated.ts");
      for (const out of [first, second]) {
        const result = runCommand("cargo", [
          "run",
          "--quiet",
          "-p",
          "protocol-gen",
          "--",
          out,
        ]);
        expect(result.status, result.stdout + result.stderr).toBe(0);
      }
      const a = readFileSync(first);
      const b = readFileSync(second);
      const committed = readFileSync(
        join(repoRoot, "packages", "protocol-ts", "src", "generated.ts"),
      );
      expect(a.equals(b), "two generator runs differ").toBe(true);
      expect(
        a.equals(committed),
        "packages/protocol-ts/src/generated.ts is stale: run `pnpm gen:protocol`",
      ).toBe(true);
    },
    LONG_TIMEOUT,
  );

  it(
    "type-checks packages/protocol-ts @AC-3",
    () => {
      const result = runCommand("pnpm", [
        "--filter",
        "protocol-ts",
        "typecheck",
      ]);
      expect(result.status, result.stdout + result.stderr).toBe(0);
    },
    LONG_TIMEOUT,
  );

  it(
    "kernd answers ping and system.info using the protocol types @AC-4",
    async () => {
      const kernd = await startKernd({ dataDirName: "Application Support" });
      const socket = await connected(kernd);

      expect(await exchange(socket, request(1, "ping"))).toEqual({
        jsonrpc: "2.0",
        id: 1,
        result: "pong",
      });
      expect(await exchange(socket, request("info", "system.info"))).toEqual({
        jsonrpc: "2.0",
        id: "info",
        result: {
          version,
          protocolVersion: PROTOCOL_VERSION,
          dataDir: kernd.dataDir,
          logsDir: join(kernd.dataDir, "logs"),
        },
      });
      socket.close();

      const manifest = readFileSync(
        join(repoRoot, "crates", "kernd", "Cargo.toml"),
        "utf8",
      );
      expect(manifest).toMatch(/^protocol\s*=/m);
      expect(
        existsSync(join(repoRoot, "crates", "kernd", "src", "messages.rs")),
      ).toBe(false);
    },
    TEST_TIMEOUT,
  );

  it("documents the protocol and how to add a message @AC-5", () => {
    const path = join(repoRoot, "docs", "protocol.md");
    expect(existsSync(path)).toBe(true);
    const doc = readFileSync(path, "utf8");
    expect(doc).toContain("pnpm gen:protocol");
    expect(doc).toContain("crates/protocol");
    expect(doc).toContain("handshake");
    expect(doc).toContain("PROTOCOL_VERSION");
    expect(doc).toMatch(/^## Agregar un mensaje nuevo/m);
    expect(doc).toMatch(/^## Códigos de error/m);
    for (const code of [
      "-32700",
      "-32600",
      "-32601",
      "-32602",
      "-32603",
      "-32000",
      "-32001",
      "-32002",
    ]) {
      expect(doc, code).toContain(code);
    }
  });

  it(
    "enforces the handshake: required, version mismatch and repeated @AC-6",
    async () => {
      const kernd = await startKernd();

      // Request before the handshake: error, connection stays open.
      const early = await openSocket(kernd.url());
      expect(await exchange(early, request(1, "ping"))).toMatchObject({
        jsonrpc: "2.0",
        id: 1,
        error: { code: -32000 },
      });
      expect(await exchange(early, handshakeMessage())).toHaveProperty(
        "result.protocolVersion",
        PROTOCOL_VERSION,
      );
      expect(await exchange(early, request(2, "ping"))).toHaveProperty(
        "result",
        "pong",
      );
      early.close();

      // Wrong version: error with the supported version, then the socket closes.
      const wrong = await openSocket(kernd.url());
      const closed = closeEvent(wrong);
      const reply = await exchange(wrong, handshakeMessage(999));
      expect(reply).toMatchObject({
        jsonrpc: "2.0",
        id: 0,
        error: {
          code: -32001,
          data: { supportedVersion: PROTOCOL_VERSION, receivedVersion: 999 },
        },
      });
      expect((await closed).code).toBe(1008);

      // Second handshake: error, connection stays open.
      const socket = await connected(kernd);
      expect(await exchange(socket, handshakeMessage())).toMatchObject({
        id: 0,
        error: { code: -32002 },
      });
      expect(await exchange(socket, request(3, "ping"))).toHaveProperty(
        "result",
        "pong",
      );
      socket.close();
    },
    TEST_TIMEOUT,
  );

  it(
    "answers malformed input with JSON-RPC errors and keeps the connection @AC-7",
    async () => {
      const kernd = await startKernd();
      const socket = await connected(kernd);

      expect(await exchange(socket, "{not json")).toMatchObject({
        jsonrpc: "2.0",
        id: null,
        error: { code: -32700 },
      });
      expect(
        await exchange(socket, new Uint8Array([0x7b, 0x7d, 0xff])),
      ).toMatchObject({ id: null, error: { code: -32700 } });
      expect(await exchange(socket, request(5, "nope"))).toMatchObject({
        id: 5,
        error: { code: -32601 },
      });
      expect(await exchange(socket, '{"id":6,"method":"ping"}')).toMatchObject({
        id: 6,
        error: { code: -32600 },
      });
      expect(
        await exchange(socket, '{"jsonrpc":"2.0","id":7,"method":5}'),
      ).toMatchObject({ id: 7, error: { code: -32600 } });
      expect(await exchange(socket, "[]")).toMatchObject({
        id: null,
        error: { code: -32600 },
      });
      expect(
        await exchange(socket, '{"jsonrpc":"2.0","id":1.5,"method":"ping"}'),
      ).toMatchObject({ id: null, error: { code: -32600 } });

      // A message without id is a notification: no reply at all.
      const silence = expectSilence(socket, 300);
      socket.send('{"jsonrpc":"2.0","method":"nope"}');
      socket.send('{"jsonrpc":"2.0","method":"ping"}');
      await silence;

      expect(await exchange(socket, request(8, "ping"))).toEqual({
        jsonrpc: "2.0",
        id: 8,
        result: "pong",
      });
      socket.close();
    },
    TEST_TIMEOUT,
  );

  it(
    "keeps the F-03 guarantees: 401, health, ready line and graceful SIGTERM @AC-8",
    async () => {
      const kernd = await startKernd();
      expect(Object.keys(kernd.ready)).toEqual(["ready", "port", "version"]);
      expect(kernd.ready.version).toBe(version);
      expect(kernd.stdout().split("\n").filter(Boolean)).toHaveLength(1);

      expect(await rawUpgrade(kernd.port, "/ws")).toEqual({
        kind: "response",
        status: 401,
      });
      expect(await rawUpgrade(kernd.port, "/ws?token=wrong")).toEqual({
        kind: "response",
        status: 401,
      });
      expect(
        await rawUpgrade(kernd.port, "/ws", {
          Authorization: "Bearer wrong",
        }),
      ).toEqual({ kind: "response", status: 401 });

      const health = await fetch(`http://127.0.0.1:${kernd.port}/health`);
      expect(health.status).toBe(200);
      expect(await health.json()).toEqual({ status: "ok", version });

      // One connection with a handshake and one without.
      const shaken = await connected(kernd);
      const bare = await openSocket(kernd.url());
      const closes = [closeEvent(shaken), closeEvent(bare)];

      kernd.child.kill("SIGTERM");

      for (const closed of closes) {
        expect((await closed).code).toBe(1001);
      }
      const exit = await withTimeout(kernd.exited, 10_000, "kernd exit");
      expect(exit).toEqual({ code: 0, signal: null });
    },
    TEST_TIMEOUT,
  );

  it(
    "subscribes and unsubscribes idempotently and rejects invalid topics @AC-9",
    async () => {
      const kernd = await startKernd();
      const socket = await connected(kernd);

      for (const topic of ["system", "system", "feature:abc"]) {
        const reply = await exchange(
          socket,
          request(1, "subscribe", { topic }),
        );
        expect(reply).toHaveProperty("result.topics");
      }
      expect(
        await exchange(socket, request(2, "subscribe", { topic: "system" })),
      ).toHaveProperty("result", { topics: ["system", "feature:abc"] });
      for (const topic of ["system", "system", "feature:never"]) {
        expect(
          await exchange(socket, request(3, "unsubscribe", { topic })),
        ).toHaveProperty("result", { topics: ["feature:abc"] });
      }

      for (const method of ["subscribe", "unsubscribe"]) {
        for (const topic of ["", "feature:", "otro"]) {
          expect(
            await exchange(socket, request(4, method, { topic })),
            `${method} ${JSON.stringify(topic)}`,
          ).toMatchObject({ id: 4, error: { code: -32602 } });
        }
      }
      expect(await exchange(socket, request(5, "ping"))).toHaveProperty(
        "result",
        "pong",
      );
      socket.close();
    },
    TEST_TIMEOUT,
  );

  describe("CI workflow @AC-10", () => {
    const workflow = readFileSync(
      join(repoRoot, ".github", "workflows", "ci.yml"),
      "utf8",
    );

    // Split the YAML into its "- name:" steps without a YAML dependency.
    const steps = workflow.split(/^\s*- name: /m).slice(1);

    it("has no dtolnay/rust-toolchain step without a toolchain input @AC-10", () => {
      for (const step of steps) {
        if (/uses:\s*dtolnay\/rust-toolchain@/.test(step)) {
          expect(step).toMatch(/^\s*toolchain:/m);
        }
      }
      expect(workflow).not.toMatch(/dtolnay\/rust-toolchain@master/);
    });

    it("installs the toolchain from rust-toolchain.toml with rustup @AC-10", () => {
      const install = steps.find((step) =>
        /rustup (toolchain install|show)\b/.test(step),
      );
      expect(install, "no rustup install step").toBeDefined();
      // The version lives only in rust-toolchain.toml.
      expect(workflow).not.toMatch(/1\.100\.0/);
      const order = (needle: RegExp) => workflow.search(needle);
      expect(order(/rustup toolchain install|rustup show/)).toBeLessThan(
        order(/Swatinem\/rust-cache/),
      );
      expect(order(/rustup toolchain install|rustup show/)).toBeLessThan(
        order(/scripts\/check\.sh/),
      );
    });

    it("checks that the generated types are up to date @AC-10", () => {
      const fresh = steps.find((step) => step.includes("pnpm gen:protocol"));
      expect(fresh, "no type freshness step").toBeDefined();
      expect(fresh).toContain("git diff --exit-code");
      expect(fresh).toContain("git status --porcelain");
      expect(fresh).toContain("packages/protocol-ts");
    });
  });
});
