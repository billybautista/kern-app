import { type ChildProcess, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import type { KerndEndpoint } from "../shared/kern-api";

/** What the endpoint file of a running kernd holds. */
export interface KerndEndpointFile {
  port: number;
  token: string;
  pid: number;
  version: string;
}

export const ENDPOINT_FILE_NAME = "kernd-endpoint.json";

export type KerndSupervisorState =
  | { state: "starting" }
  | {
      state: "running";
      pid: number;
      version: string;
      /** True when this kernd was not launched by the supervisor. */
      attached?: boolean;
    }
  | { state: "incompatible"; runningVersion: string; expectedVersion: string }
  | { state: "restarting"; attempt: number; delayMs: number }
  | { state: "failed"; reason: string }
  | { state: "stopped" };

export interface KerndSupervisorLogger {
  info(msg: string): void;
  warn(msg: string): void;
  error(msg: string): void;
}

export interface KerndSupervisorBackoff {
  initialMs?: number;
  maxMs?: number;
  stableResetMs?: number;
}

export interface KerndSupervisorOptions {
  binaryPath: string;
  args?: string[];
  env?: NodeJS.ProcessEnv;
  logger?: KerndSupervisorLogger;
  readyTimeoutMs?: number;
  backoff?: KerndSupervisorBackoff;
  stopGraceMs?: number;
  generateToken?: () => string;
  /** Data dir of kernd; where the endpoint file of a running one is read. */
  dataDir?: string;
  readEndpoint?: (dataDir: string) => KerndEndpointFile | null;
  /** True while the attached kernd still answers. */
  probeAttached?: (endpoint: KerndEndpointFile) => Promise<boolean>;
  attachPollMs?: number;
  /** How long to wait for a starting kernd to publish its endpoint file. */
  attachWaitMs?: number;
}

interface ReadyLine {
  ready: boolean;
  port: number;
  version: string;
}

interface AlreadyRunningLine {
  alreadyRunning: true;
  version: string;
}

export function parseEndpointFile(text: string): KerndEndpointFile | null {
  try {
    const value = JSON.parse(text) as Partial<KerndEndpointFile>;
    if (
      typeof value.port === "number" &&
      typeof value.token === "string" &&
      value.token.length > 0 &&
      typeof value.pid === "number" &&
      typeof value.version === "string"
    ) {
      return {
        port: value.port,
        token: value.token,
        pid: value.pid,
        version: value.version,
      };
    }
  } catch {
    // unreadable or half-written: treated as absent
  }
  return null;
}

function readEndpointFromDisk(dataDir: string): KerndEndpointFile | null {
  try {
    return parseEndpointFile(
      readFileSync(join(dataDir, ENDPOINT_FILE_NAME), "utf8"),
    );
  } catch {
    return null;
  }
}

async function probeHealth(endpoint: KerndEndpointFile): Promise<boolean> {
  try {
    const response = await fetch(`http://127.0.0.1:${endpoint.port}/health`, {
      signal: AbortSignal.timeout(1500),
    });
    return response.ok;
  } catch {
    return false;
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

const noopLogger: KerndSupervisorLogger = {
  info: () => {},
  warn: () => {},
  error: () => {},
};

function defaultToken(): string {
  return randomBytes(32).toString("base64url");
}

function computeSupervisorDelay(
  attempt: number,
  initialMs: number,
  maxMs: number,
): number {
  const base = Math.min(initialMs * 2 ** Math.max(0, attempt), maxMs);
  return base;
}

function redactToken(line: string, token: string): string {
  if (token.length === 0) {
    return line;
  }
  return line.split(token).join("<redacted>");
}

export class KerndSupervisor {
  private readonly options: Required<
    Pick<KerndSupervisorOptions, "args" | "readyTimeoutMs" | "stopGraceMs">
  > &
    KerndSupervisorOptions & {
      backoff: Required<KerndSupervisorBackoff>;
      generateToken: () => string;
      logger: KerndSupervisorLogger;
    };

  private token: string;
  private child: ChildProcess | null = null;
  private url: string | null = null;
  private version: string | null = null;
  private state: KerndSupervisorState = { state: "stopped" };
  private stateListeners = new Set<(s: KerndSupervisorState) => void>();

  private stopping = false;
  private started = false;
  private restartAttempt = 0;
  private restartTimer: ReturnType<typeof setTimeout> | undefined;
  private readyTimer: ReturnType<typeof setTimeout> | undefined;
  private attachedEndpoint: KerndEndpointFile | null = null;
  private attachTimer: ReturnType<typeof setTimeout> | undefined;
  private attachGeneration = 0;
  private runningSince: number | null = null;
  private exitCleanup: (() => void) | null = null;

  constructor(options: KerndSupervisorOptions) {
    const backoff = {
      initialMs: options.backoff?.initialMs ?? 500,
      maxMs: options.backoff?.maxMs ?? 10_000,
      stableResetMs: options.backoff?.stableResetMs ?? 30_000,
    };
    this.options = {
      ...options,
      args: options.args ?? [],
      readyTimeoutMs: options.readyTimeoutMs ?? 10_000,
      stopGraceMs: options.stopGraceMs ?? 6000,
      backoff,
      generateToken: options.generateToken ?? defaultToken,
      logger: options.logger ?? noopLogger,
    };
    this.token = this.options.generateToken();
  }

  get pid(): number | null {
    if (this.child?.pid === undefined) {
      return null;
    }
    return this.child.pid;
  }

  getState(): KerndSupervisorState {
    return this.state;
  }

  onState(listener: (state: KerndSupervisorState) => void): () => void {
    this.stateListeners.add(listener);
    return () => {
      this.stateListeners.delete(listener);
    };
  }

  getConnection(): KerndEndpoint | null {
    if (this.state.state === "running" && this.attachedEndpoint !== null) {
      return {
        url: `ws://127.0.0.1:${this.attachedEndpoint.port}/ws`,
        token: this.attachedEndpoint.token,
      };
    }
    if (
      this.state.state !== "running" ||
      this.url === null ||
      this.token.length === 0
    ) {
      return null;
    }
    return { url: this.url, token: this.token };
  }

  private emitState(next: KerndSupervisorState): void {
    this.state = next;
    for (const listener of this.stateListeners) {
      listener(next);
    }
  }

  private clearRestartTimer(): void {
    if (this.restartTimer !== undefined) {
      clearTimeout(this.restartTimer);
      this.restartTimer = undefined;
    }
  }

  private clearReadyTimer(): void {
    if (this.readyTimer !== undefined) {
      clearTimeout(this.readyTimer);
      this.readyTimer = undefined;
    }
  }

  private scheduleRestart(reason: string, delayMs: number): void {
    if (this.stopping) {
      return;
    }
    this.clearRestartTimer();
    const attempt = this.restartAttempt;
    this.emitState({ state: "restarting", attempt, delayMs });
    this.options.logger.warn(
      `Kernd supervisor: ${reason}, retry in ${delayMs}ms`,
    );
    this.restartTimer = setTimeout(() => {
      this.restartTimer = undefined;
      this.restartAttempt += 1;
      void this.spawnChild();
    }, delayMs);
  }

  private tryTerminateChild(child: ChildProcess): void {
    const pid = child.pid;
    if (pid === undefined || this.childHasExited(child)) {
      return;
    }
    try {
      process.kill(pid, "SIGTERM");
    } catch {
      // process may already be gone
    }
  }

  private onChildGone(
    reason: string,
    code: number | null,
    signal: NodeJS.Signals | null,
  ): void {
    this.clearReadyTimer();
    this.child = null;
    this.url = null;
    this.version = null;
    if (this.exitCleanup !== null) {
      this.exitCleanup();
      this.exitCleanup = null;
    }

    if (this.stopping) {
      this.emitState({ state: "stopped" });
      return;
    }

    const stableMs =
      this.runningSince === null ? 0 : Date.now() - this.runningSince;
    if (stableMs >= this.options.backoff.stableResetMs) {
      this.restartAttempt = 0;
    }
    this.runningSince = null;

    const delay = computeSupervisorDelay(
      this.restartAttempt,
      this.options.backoff.initialMs,
      this.options.backoff.maxMs,
    );
    const detail =
      signal !== null ? `signal ${signal}` : `code ${String(code)}`;
    this.scheduleRestart(`${reason} (${detail})`, delay);
  }

  private spawnChild(): void {
    if (this.stopping) {
      return;
    }

    this.emitState({ state: "starting" });

    let child: ChildProcess;
    try {
      child = spawn(this.options.binaryPath, this.options.args, {
        env: {
          ...process.env,
          ...this.options.env,
          KERND_TOKEN: this.token,
        },
        stdio: ["ignore", "pipe", "pipe"],
      });
    } catch (error) {
      const message =
        error instanceof Error ? error.message : "Failed to spawn kernd";
      this.emitState({ state: "failed", reason: message });
      const delay = this.options.backoff.maxMs;
      this.scheduleRestart("spawn failed", delay);
      return;
    }

    if (child.pid === undefined) {
      this.emitState({ state: "failed", reason: "kernd process has no pid" });
      this.scheduleRestart("missing pid", this.options.backoff.maxMs);
      return;
    }

    this.child = child;

    child.on("error", (error) => {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        this.emitState({
          state: "failed",
          reason: "kernd binary not found",
        });
        if (!this.stopping) {
          this.scheduleRestart("binary not found", this.options.backoff.maxMs);
        }
        return;
      }
      this.options.logger.error(`Kernd process error: ${error.message}`);
      this.onChildGone("process error", null, null);
    });

    const stdout = child.stdout;
    if (stdout === null) {
      this.onChildGone("missing stdout", null, null);
      return;
    }

    const rl = createInterface({ input: stdout });
    let readyHandled = false;
    let attachRequested = false;

    const finishReady = (line: ReadyLine): void => {
      if (readyHandled) {
        return;
      }
      readyHandled = true;
      this.clearReadyTimer();
      rl.close();
      if (this.stopping) {
        this.tryTerminateChild(child);
        return;
      }
      this.url = `ws://127.0.0.1:${line.port}/ws`;
      this.version = line.version;
      this.runningSince = Date.now();
      this.emitState({
        state: "running",
        pid: child.pid ?? 0,
        version: line.version,
      });
      this.options.logger.info(
        `Kernd running (pid ${child.pid}, version ${line.version})`,
      );
    };

    rl.once("line", (text) => {
      try {
        const parsed = JSON.parse(text) as ReadyLine | AlreadyRunningLine;
        if ("alreadyRunning" in parsed && parsed.alreadyRunning === true) {
          readyHandled = true;
          attachRequested = true;
          this.clearReadyTimer();
          rl.close();
          this.child = null;
          void this.attachToRunning(parsed.version);
          return;
        }
        if (
          !("ready" in parsed) ||
          parsed.ready !== true ||
          typeof parsed.port !== "number"
        ) {
          throw new Error("invalid ready line");
        }
        finishReady(parsed);
      } catch {
        this.options.logger.error("Kernd emitted an invalid ready line");
        child.kill("SIGTERM");
      }
    });

    rl.on("close", () => {
      if (!readyHandled && !this.stopping) {
        this.onChildGone("stdout closed before ready", null, null);
      }
    });

    this.readyTimer = setTimeout(() => {
      if (!readyHandled) {
        this.options.logger.warn("Kernd ready line timed out");
        child.kill("SIGTERM");
      }
    }, this.options.readyTimeoutMs);

    const stderr = child.stderr;
    if (stderr !== null) {
      const errRl = createInterface({ input: stderr });
      errRl.on("line", (line) => {
        this.options.logger.error(redactToken(line, this.token));
      });
      this.exitCleanup = () => {
        errRl.close();
      };
    }

    child.once("exit", (code, signal) => {
      rl.close();
      if (attachRequested) {
        return;
      }
      if (!readyHandled) {
        this.onChildGone("exited before ready", code, signal);
        return;
      }
      this.onChildGone("exited", code, signal);
    });

    if (this.stopping) {
      this.tryTerminateChild(child);
    }
  }

  /**
   * Another kernd holds the data dir. Work with it when it is this version;
   * never signal it, since this supervisor did not launch it.
   */
  private async attachToRunning(ownVersion: string): Promise<void> {
    const generation = ++this.attachGeneration;
    const dataDir = this.options.dataDir;
    const readEndpoint = this.options.readEndpoint ?? readEndpointFromDisk;
    const deadline = Date.now() + (this.options.attachWaitMs ?? 15_000);
    let endpoint: KerndEndpointFile | null = null;
    while (dataDir !== undefined) {
      endpoint = readEndpoint(dataDir);
      if (endpoint !== null || Date.now() >= deadline) {
        break;
      }
      await sleep(100);
      if (this.stopping || generation !== this.attachGeneration) {
        return;
      }
    }
    if (this.stopping || generation !== this.attachGeneration) {
      return;
    }
    if (endpoint === null) {
      this.emitState({
        state: "failed",
        reason:
          "another kernd runs on this data dir but its endpoint is unreadable",
      });
      this.scheduleRestart("endpoint of the running kernd unreadable", 2_000);
      return;
    }
    if (endpoint.version !== ownVersion) {
      this.options.logger.warn(
        `Kernd supervisor: kernd ${endpoint.version} is running, expected ${ownVersion}`,
      );
      this.attachedEndpoint = null;
      this.emitState({
        state: "incompatible",
        runningVersion: endpoint.version,
        expectedVersion: ownVersion,
      });
    } else {
      this.attachedEndpoint = endpoint;
      this.runningSince = Date.now();
      this.emitState({
        state: "running",
        pid: endpoint.pid,
        version: endpoint.version,
        attached: true,
      });
      this.options.logger.info(
        `Kernd supervisor: attached to kernd ${endpoint.version} (pid ${endpoint.pid})`,
      );
    }
    this.watchAttached(endpoint, generation);
  }

  private watchAttached(endpoint: KerndEndpointFile, generation: number): void {
    const probe = this.options.probeAttached ?? probeHealth;
    const poll = this.options.attachPollMs ?? 2_000;
    const check = async (): Promise<void> => {
      this.attachTimer = undefined;
      const alive = await probe(endpoint);
      if (this.stopping || generation !== this.attachGeneration) {
        return;
      }
      if (alive) {
        this.attachTimer = setTimeout(() => void check(), poll);
        return;
      }
      this.options.logger.warn(
        "Kernd supervisor: the attached kernd is gone, launching our own",
      );
      this.attachedEndpoint = null;
      this.attachGeneration += 1;
      this.restartAttempt = 0;
      void this.spawnChild();
    };
    this.attachTimer = setTimeout(() => void check(), poll);
  }

  private clearAttach(): void {
    this.attachGeneration += 1;
    this.attachedEndpoint = null;
    if (this.attachTimer !== undefined) {
      clearTimeout(this.attachTimer);
      this.attachTimer = undefined;
    }
  }

  start(): void {
    if (this.started) {
      return;
    }
    this.started = true;
    this.stopping = false;
    this.restartAttempt = 0;
    void this.spawnChild();
  }

  private childHasExited(child: ChildProcess): boolean {
    return child.exitCode !== null || child.signalCode !== null;
  }

  private waitForChildExit(child: ChildProcess): Promise<void> {
    if (this.childHasExited(child)) {
      return Promise.resolve();
    }
    return new Promise<void>((resolve) => {
      const onExit = (): void => {
        resolve();
      };
      child.once("exit", onExit);
      if (this.childHasExited(child)) {
        child.removeListener("exit", onExit);
        resolve();
      }
    });
  }

  private waitForChildExitBounded(
    child: ChildProcess,
    timeoutMs: number,
  ): Promise<void> {
    return Promise.race([
      this.waitForChildExit(child),
      new Promise<void>((resolve) => {
        setTimeout(resolve, timeoutMs);
      }),
    ]);
  }

  async stop(): Promise<void> {
    this.stopping = true;
    this.clearRestartTimer();
    this.clearReadyTimer();
    this.clearAttach();

    const pid = this.child?.pid;
    if (pid === undefined || this.child === null) {
      this.emitState({ state: "stopped" });
      return;
    }

    const child = this.child;
    const grace = this.options.stopGraceMs;

    if (this.childHasExited(child)) {
      this.child = null;
      this.url = null;
      this.emitState({ state: "stopped" });
      return;
    }

    try {
      process.kill(pid, "SIGTERM");
    } catch {
      // process may already be gone
    }

    if (this.childHasExited(child)) {
      this.child = null;
      this.url = null;
      this.emitState({ state: "stopped" });
      return;
    }

    const termDone = await Promise.race([
      this.waitForChildExit(child).then(() => true),
      new Promise<boolean>((resolve) => {
        setTimeout(() => resolve(false), grace);
      }),
    ]);

    if (!termDone) {
      try {
        process.kill(pid, "SIGKILL");
      } catch {
        // already dead
      }
      await this.waitForChildExitBounded(child, grace);
    }

    this.child = null;
    this.url = null;
    this.emitState({ state: "stopped" });
  }
}
