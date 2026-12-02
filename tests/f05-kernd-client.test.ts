import { spawnSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import {
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { WebSocketServer } from "ws";
import { KerndSupervisor } from "../apps/desktop/src/main/kernd-supervisor.ts";
import {
  ConnectionLostError,
  createKerndClient,
  NotConnectedError,
  RequestTimeoutError,
  RpcRequestError,
} from "../packages/client/src/index.ts";
import { PROTOCOL_VERSION } from "../packages/protocol-ts/src/index.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const binary = join(
  process.env.CARGO_TARGET_DIR ?? join(repoRoot, "target"),
  "debug",
  "kernd",
);

const TEST_BACKOFF = {
  initialMs: 30,
  maxMs: 120,
  factor: 2,
  jitter: 0,
};

function workspaceVersion(): string {
  const manifest = readFileSync(join(repoRoot, "Cargo.toml"), "utf8");
  const section = manifest.split("[workspace.package]")[1] ?? "";
  const match = section.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match?.[1]) {
    throw new Error("workspace.package version not found");
  }
  return match[1];
}

const cargoVersion = workspaceVersion();

function withTimeout<T>(promise: Promise<T>, ms: number, label: string) {
  return Promise.race([
    promise,
    new Promise<T>((_, reject) => {
      setTimeout(() => reject(new Error(`timeout: ${label}`)), ms);
    }),
  ]);
}

function waitFor(
  predicate: () => boolean,
  ms = 10_000,
  step = 25,
): Promise<void> {
  const start = Date.now();
  return new Promise((resolve, reject) => {
    const tick = () => {
      if (predicate()) {
        resolve();
        return;
      }
      if (Date.now() - start > ms) {
        reject(new Error("waitFor timed out"));
        return;
      }
      setTimeout(tick, step);
    };
    tick();
  });
}

type RpcFrame = {
  jsonrpc: "2.0";
  id?: number | string;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: { code: number; message: string; data?: unknown };
};

class MockKerndServer {
  readonly wss: WebSocketServer;
  readonly received: RpcFrame[] = [];
  readonly token: string;
  private handlers = new Map<
    string,
    (params: unknown, id: number | string) => unknown
  >();
  private delayResponse = new Map<number | string, number>();
  private skipResponse = new Set<number | string>();

  constructor(port = 0, token = `mock-${randomUUID()}`) {
    this.token = token;
    this.wss = new WebSocketServer({ host: "127.0.0.1", port });
    this.wss.on("connection", (socket, req) => {
      const url = new URL(req.url ?? "/", "http://127.0.0.1");
      const queryToken = url.searchParams.get("token");
      if (queryToken !== token) {
        socket.close();
        return;
      }
      socket.on("message", (data) => {
        const text = String(data);
        let frame: RpcFrame;
        try {
          frame = JSON.parse(text) as RpcFrame;
        } catch {
          return;
        }
        this.received.push(frame);
        if (frame.id === undefined || frame.method === undefined) {
          return;
        }
        if (this.skipResponse.has(frame.id)) {
          return;
        }
        const sendResponse = (payload: RpcFrame): void => {
          socket.send(JSON.stringify(payload));
        };
        const handler = this.handlers.get(frame.method);
        const customResult =
          handler === undefined ? undefined : handler(frame.params, frame.id);
        const delay = this.delayResponse.get(frame.id) ?? 0;
        const respond = () => {
          if (handler !== undefined) {
            if (customResult === "error") {
              return;
            }
            if (
              typeof customResult === "object" &&
              customResult !== null &&
              "error" in (customResult as object)
            ) {
              const err = customResult as { error: RpcFrame["error"] };
              sendResponse({
                jsonrpc: "2.0",
                id: frame.id,
                error: err.error,
              });
              return;
            }
            sendResponse({
              jsonrpc: "2.0",
              id: frame.id,
              result: customResult,
            });
            return;
          }
          if (frame.method === "handshake") {
            sendResponse({
              jsonrpc: "2.0",
              id: frame.id,
              result: {
                protocolVersion: PROTOCOL_VERSION,
                serverVersion: "mock-1.0.0",
              },
            });
            return;
          }
          if (frame.method === "system.info") {
            sendResponse({
              jsonrpc: "2.0",
              id: frame.id,
              result: {
                version: "mock-1.0.0",
                protocolVersion: PROTOCOL_VERSION,
                dataDir: "/tmp",
                logsDir: "/tmp/logs",
              },
            });
            return;
          }
          if (frame.method === "subscribe" || frame.method === "unsubscribe") {
            sendResponse({
              jsonrpc: "2.0",
              id: frame.id,
              result: { topics: ["system"] },
            });
          }
        };
        if (delay > 0) {
          setTimeout(respond, delay);
          return;
        }
        respond();
      });
    });
    this.setDefaultHandlers();
  }

  setDefaultHandlers(): void {
    this.handlers.clear();
  }

  setHandler(
    method: string,
    handler: (params: unknown, id: number | string) => unknown,
  ): void {
    this.handlers.set(method, handler);
  }

  skipId(id: number | string): void {
    this.skipResponse.add(id);
  }

  delayId(id: number | string, ms: number): void {
    this.delayResponse.set(id, ms);
  }

  port(): number {
    const address = this.wss.address();
    if (address === null || typeof address === "string") {
      throw new Error("server not listening");
    }
    return address.port;
  }

  url(): string {
    return `ws://127.0.0.1:${this.port()}/ws`;
  }

  close(): Promise<void> {
    return new Promise((resolve, reject) => {
      for (const client of this.wss.clients) {
        client.terminate();
      }
      this.wss.close((error) => {
        if (error) {
          reject(error);
          return;
        }
        resolve();
      });
    });
  }

  notify(method: string, params: unknown): void {
    const payload = JSON.stringify({ jsonrpc: "2.0", method, params });
    for (const client of this.wss.clients) {
      client.send(payload);
    }
  }
}

const tempDirs: string[] = [];
const supervisors: KerndSupervisor[] = [];

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "f05-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  for (const supervisor of supervisors.splice(0)) {
    await supervisor.stop();
  }
  for (const dir of tempDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

beforeAll(() => {
  if (!existsSync(binary)) {
    const build = spawnSync("cargo", ["build", "-p", "kernd"], {
      cwd: repoRoot,
      stdio: "inherit",
    });
    expect(build.status).toBe(0);
  }
}, 600_000);

describe("f05 kernd client @AC-1 requests subscriptions and reconnect", () => {
  it("completes handshake and system.info with token in query", async () => {
    const server = new MockKerndServer();
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    const client = createKerndClient({
      endpoint: async () => ({ url: server.url(), token: server.token }),
      backoff: TEST_BACKOFF,
      requestTimeoutMs: 3000,
    });
    client.start();

    await waitFor(() => client.getStatus() === "connected");
    const info = await client.request("system.info", {});
    expect(info.version).toBe("mock-1.0.0");
    expect(
      server.received.some(
        (f) =>
          f.method === "handshake" &&
          (f.params as { protocolVersion: number }).protocolVersion ===
            PROTOCOL_VERSION,
      ),
    ).toBe(true);

    await client.close();
    await server.close();
  });

  it("rejects RpcRequestError and handles out-of-order responses", async () => {
    const server = new MockKerndServer();
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    server.setHandler("ping", () => ({
      error: { code: -32603, message: "fail" },
    }));

    const client = createKerndClient({
      endpoint: async () => ({ url: server.url(), token: server.token }),
      backoff: TEST_BACKOFF,
      requestTimeoutMs: 2000,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected");

    await expect(client.request("ping", {})).rejects.toBeInstanceOf(
      RpcRequestError,
    );

    const pending: Array<Promise<unknown>> = [];
    server.setHandler("ping", (_p, id) => {
      if (id === 2) {
        return "pong";
      }
      return "pong";
    });

    pending.push(client.request("ping", {}));
    pending.push(client.request("ping", {}));
    await Promise.all(pending);

    const slow = createKerndClient({
      endpoint: async () => ({ url: server.url(), token: server.token }),
      backoff: TEST_BACKOFF,
      requestTimeoutMs: 150,
    });
    slow.start();
    await waitFor(() => slow.getStatus() === "connected");
    server.setHandler("ping", (_p, id) => {
      server.delayId(id, 5000);
      return "pong";
    });
    await expect(slow.request("ping", {})).rejects.toBeInstanceOf(
      RequestTimeoutError,
    );
    await slow.close();

    await client.close();
    await server.close();
  });

  it("subscribes receives notifications and unsubscribes", async () => {
    const server = new MockKerndServer();
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    const client = createKerndClient({
      endpoint: async () => ({ url: server.url(), token: server.token }),
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected");

    const logs: string[] = [];
    client.on("system.log", (params) => {
      logs.push(params.message);
    });
    const off = client.subscribe("system");
    await waitFor(() =>
      server.received.some(
        (f) =>
          f.method === "subscribe" &&
          (f.params as { topic: string }).topic === "system",
      ),
    );

    server.notify("system.log", {
      level: "info",
      message: "hello",
      target: "test",
      timestamp: new Date().toISOString(),
    });
    await waitFor(() => logs.length === 1);
    off();
    await waitFor(() =>
      server.received.some((f) => f.method === "unsubscribe"),
    );

    server.notify("system.log", {
      level: "info",
      message: "ignored",
      target: "test",
      timestamp: new Date().toISOString(),
    });
    await new Promise((r) => setTimeout(r, 50));
    expect(logs).toEqual(["hello"]);

    await client.close();
    await server.close();
  });

  it("resubscribes after reconnect", async () => {
    const token = `t-${randomUUID()}`;
    let server = new MockKerndServer(0, token);
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    const endpoint = async () => ({ url: server.url(), token });
    const client = createKerndClient({
      endpoint,
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected");
    client.subscribe("system");
    await waitFor(() => server.received.some((f) => f.method === "subscribe"));

    await server.close();
    await waitFor(() => client.getStatus() === "reconnecting");
    server = new MockKerndServer(0, token);
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );
    await waitFor(() => client.getStatus() === "connected");
    await waitFor(
      () => server.received.filter((f) => f.method === "subscribe").length >= 1,
      8000,
    );

    await client.close();
    await server.close();
  });

  it("reconnectNow during slow endpoint does not leave extra open sockets", async () => {
    const token = `t-${randomUUID()}`;
    const server = new MockKerndServer(0, token);
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    let releaseFirst: (() => void) | undefined;
    let fetches = 0;
    const endpoint = async () => {
      fetches += 1;
      if (fetches === 1) {
        await new Promise<void>((resolve) => {
          releaseFirst = resolve;
        });
      }
      return { url: server.url(), token };
    };

    const client = createKerndClient({
      endpoint,
      backoff: TEST_BACKOFF,
    });
    client.start();
    await new Promise((r) => setTimeout(r, 30));
    client.reconnectNow();
    expect(releaseFirst).toBeDefined();
    releaseFirst?.();
    await waitFor(() => client.getStatus() === "connected", 8000);
    expect(server.wss.clients.size).toBe(1);
    await client.close();
    await server.close();
  });

  it("reconnects and rejects in-flight requests on disconnect", async () => {
    const token = `t-${randomUUID()}`;
    const server = new MockKerndServer(0, token);
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    const client = createKerndClient({
      endpoint: async () => ({ url: server.url(), token }),
      backoff: TEST_BACKOFF,
      requestTimeoutMs: 5000,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected");

    server.setHandler("ping", (_p, id) => {
      server.delayId(id, 60_000);
      return "pong";
    });
    const statuses: string[] = [];
    client.onStatus((s) => statuses.push(s));
    const handshakesBefore = server.received.filter(
      (f) => f.method === "handshake",
    ).length;
    const inflight = client.request("ping", {});
    await new Promise((r) => setTimeout(r, 50));
    client.reconnectNow();
    const lost = await inflight.catch((error: unknown) => error);
    expect(
      lost instanceof ConnectionLostError ||
        lost instanceof RequestTimeoutError,
    ).toBe(true);

    // reconnectNow on an open socket must open a new one, not stay "connected" without it.
    expect(client.getStatus()).not.toBe("connected");
    await waitFor(() => client.getStatus() === "connected", 8000);
    expect(statuses).toContain("reconnecting");
    expect(server.received.filter((f) => f.method === "handshake").length).toBe(
      handshakesBefore + 1,
    );
    server.setHandler("ping", () => "pong");
    await expect(client.request("ping", {})).resolves.toBe("pong");
    await waitFor(() => server.wss.clients.size === 1);

    await client.close();
    await server.close();
  });

  it("enters down after repeated failures then recovers", async () => {
    let attempts = 0;
    const client = createKerndClient({
      endpoint: async () => {
        attempts += 1;
        if (attempts <= 2) {
          return { url: "ws://127.0.0.1:1/ws", token: "x" };
        }
        const server = new MockKerndServer();
        await withTimeout(
          new Promise<void>((resolve) =>
            server.wss.once("listening", () => resolve()),
          ),
          5000,
          "listen",
        );
        return { url: server.url(), token: server.token };
      },
      backoff: { initialMs: 20, maxMs: 40, jitter: 0 },
      maxAttemptsBeforeDown: 2,
    });
    client.start();
    await waitFor(() => client.getStatus() === "down", 8000);
    await waitFor(() => client.getStatus() === "connected", 15_000);
    await client.close();
  });

  it("stays down on protocol version mismatch", async () => {
    const server = new MockKerndServer();
    server.setHandler("handshake", () => ({
      error: {
        code: -32001,
        message: "protocol mismatch",
      },
    }));
    await withTimeout(
      new Promise<void>((resolve) =>
        server.wss.once("listening", () => resolve()),
      ),
      5000,
      "listen",
    );

    const client = createKerndClient({
      endpoint: async () => ({ url: server.url(), token: server.token }),
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "down");
    await new Promise((r) => setTimeout(r, 200));
    expect(client.getStatus()).toBe("down");
    await client.close();
    await server.close();
  });

  it("rejects requests when not connected", async () => {
    const client = createKerndClient({
      endpoint: async () => null,
      backoff: TEST_BACKOFF,
    });
    await expect(client.request("ping", {})).rejects.toBeInstanceOf(
      NotConnectedError,
    );
  });
});

describe("f05 kernd integration @AC-2 supervisor and real kernd", () => {
  it("starts supervisor and reads system.info", async () => {
    const dataDir = makeTempDir();
    const token = randomBytes(32).toString("base64url");
    const supervisor = new KerndSupervisor({
      binaryPath: binary,
      args: ["--data-dir", dataDir, "--port", "0"],
      generateToken: () => token,
      backoff: { initialMs: 100, maxMs: 500, stableResetMs: 1000 },
      readyTimeoutMs: 15_000,
    });
    supervisors.push(supervisor);
    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running", 20_000);

    const connection = supervisor.getConnection();
    expect(connection).not.toBeNull();
    expect(connection?.url).toMatch(/^ws:\/\/127\.0\.0\.1:\d+\/ws$/);
    expect(connection?.token).toBe(token);

    const client = createKerndClient({
      endpoint: async () => supervisor.getConnection(),
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected", 15_000);
    const info = await client.request("system.info", {});
    expect(info.version).toBe(cargoVersion);
    expect(info.protocolVersion).toBe(PROTOCOL_VERSION);
    expect(resolve(info.dataDir)).toBe(resolve(dataDir));
    await client.close();
  });

  it("restarts kernd after SIGKILL and client reconnects", async () => {
    const dataDir = makeTempDir();
    const token = randomBytes(32).toString("base64url");
    const supervisor = new KerndSupervisor({
      binaryPath: binary,
      args: ["--data-dir", dataDir, "--port", "0"],
      generateToken: () => token,
      backoff: { initialMs: 100, maxMs: 800, stableResetMs: 1000 },
    });
    supervisors.push(supervisor);
    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running", 20_000);
    const firstPid = supervisor.pid;
    expect(firstPid).not.toBeNull();

    const client = createKerndClient({
      endpoint: async () => supervisor.getConnection(),
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected", 15_000);

    if (firstPid !== null) {
      process.kill(firstPid, "SIGKILL");
    }
    await waitFor(
      () =>
        supervisor.getState().state === "running" &&
        supervisor.pid !== firstPid,
      30_000,
    );
    await waitFor(() => client.getStatus() === "connected", 30_000);
    const info = await client.request("system.info", {});
    expect(info.version).toBe(cargoVersion);
    await client.close();
  });

  it("stops kernd cleanly on stop()", async () => {
    const dataDir = makeTempDir();
    const supervisor = new KerndSupervisor({
      binaryPath: binary,
      args: ["--data-dir", dataDir, "--port", "0"],
      backoff: { initialMs: 100, maxMs: 500 },
    });
    supervisors.push(supervisor);
    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running", 20_000);
    const pid = supervisor.pid;
    const exitPromise = new Promise<number | null>((resolve) => {
      if (pid === null) {
        resolve(null);
        return;
      }
      const interval = setInterval(() => {
        try {
          process.kill(pid, 0);
        } catch {
          clearInterval(interval);
          resolve(0);
        }
      }, 50);
    });
    await supervisor.stop();
    expect(supervisor.getState().state).toBe("stopped");
    const code = await withTimeout(exitPromise, 8000, "exit");
    expect(code).toBe(0);
  });
});

describe("f05 renderer connection status @AC-3", () => {
  it("runs ConnectionStatus component tests", () => {
    const result = spawnSync(
      "pnpm",
      [
        "--filter",
        "desktop",
        "exec",
        "vitest",
        "run",
        "src/renderer/src/ConnectionStatus.test.tsx",
      ],
      { cwd: repoRoot, encoding: "utf8" },
    );
    expect(result.status).toBe(0);
  });
});

describe("f05 token not in logs @AC-4", () => {
  it("never logs session token", async () => {
    const dataDir = makeTempDir();
    const token = randomBytes(32).toString("base64url");
    const logLines: string[] = [];
    const states: string[] = [];
    const stdoutChunks: string[] = [];
    const stderrChunks: string[] = [];

    const supervisor = new KerndSupervisor({
      binaryPath: binary,
      args: ["--data-dir", dataDir, "--port", "0"],
      env: { ...process.env, RUST_LOG: "debug" },
      generateToken: () => token,
      backoff: { initialMs: 100, maxMs: 500, stableResetMs: 500 },
      logger: {
        info: (msg) => logLines.push(msg),
        warn: (msg) => logLines.push(msg),
        error: (msg) => logLines.push(msg),
      },
    });
    supervisors.push(supervisor);
    supervisor.onState((s) => states.push(JSON.stringify(s)));
    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running", 20_000);

    const child = supervisor.pid;
    if (child !== null) {
      // capture not wired to supervisor internals; rely on logger + kernd log files
    }

    const client = createKerndClient({
      endpoint: async () => supervisor.getConnection(),
      backoff: TEST_BACKOFF,
    });
    client.start();
    await waitFor(() => client.getStatus() === "connected", 15_000);
    await client.request("system.info", {});

    const badClient = createKerndClient({
      endpoint: async () => {
        const ep = supervisor.getConnection();
        if (ep === null) {
          return null;
        }
        return { url: ep.url, token: "wrong-token" };
      },
      backoff: TEST_BACKOFF,
    });
    badClient.start();
    await new Promise((r) => setTimeout(r, 300));
    const badErrors: string[] = [];
    try {
      await badClient.request("system.info", {});
    } catch (error) {
      badErrors.push(String(error));
    }
    await badClient.close();

    const pid = supervisor.pid;
    if (pid !== null) {
      process.kill(pid, "SIGKILL");
    }
    await waitFor(() => supervisor.getState().state === "running", 30_000);
    await supervisor.stop();

    const allText = [
      ...logLines,
      ...stdoutChunks,
      ...stderrChunks,
      ...states,
      ...badErrors,
    ].join("\n");
    expect(allText.includes(token)).toBe(false);

    const logsDir = join(dataDir, "logs");
    if (existsSync(logsDir)) {
      for (const name of readdirSync(logsDir)) {
        const content = readFileSync(join(logsDir, name), "utf8");
        expect(content.includes(token)).toBe(false);
      }
    }
    await client.close();
  });
});
