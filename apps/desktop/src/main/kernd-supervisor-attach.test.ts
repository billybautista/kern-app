import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ENDPOINT_FILE_NAME,
  type KerndEndpointFile,
  KerndSupervisor,
  type KerndSupervisorState,
  parseEndpointFile,
} from "./kernd-supervisor";

const ATTACHED: KerndEndpointFile = {
  port: 4321,
  token: "attached-token",
  pid: 777_001,
  version: "1.0.0",
};

let dir: string;
let supervisors: KerndSupervisor[] = [];

/** A kernd that answers "already running" while the `taken` marker exists. */
function fakeKerndScript(): string {
  const path = join(dir, "fake-kernd.sh");
  writeFileSync(
    path,
    `#!/bin/sh
COUNT="${dir}/count"
n=$(cat "$COUNT" 2>/dev/null || echo 0)
echo $((n + 1)) > "$COUNT"
if [ -f "${dir}/taken" ]; then
  printf '{"alreadyRunning":true,"version":"1.0.0","endpointFile":"x"}\\n'
  exit 75
fi
printf '{"ready":true,"port":4000,"version":"1.0.0"}\\n'
exec sleep 30
`,
  );
  chmodSync(path, 0o755);
  return path;
}

function launches(): number {
  return Number(readFileSync(join(dir, "count"), "utf8"));
}

function writeEndpoint(endpoint: KerndEndpointFile): void {
  writeFileSync(join(dir, ENDPOINT_FILE_NAME), JSON.stringify(endpoint));
}

function makeSupervisor(
  probeAttached: (endpoint: KerndEndpointFile) => Promise<boolean>,
): { supervisor: KerndSupervisor; states: KerndSupervisorState[] } {
  const supervisor = new KerndSupervisor({
    binaryPath: fakeKerndScript(),
    dataDir: dir,
    probeAttached,
    attachPollMs: 25,
    attachWaitMs: 2_000,
    backoff: { initialMs: 20, maxMs: 40, stableResetMs: 1000 },
    readyTimeoutMs: 5_000,
    stopGraceMs: 2_000,
  });
  supervisors.push(supervisor);
  const states: KerndSupervisorState[] = [];
  supervisor.onState((state) => states.push(state));
  return { supervisor, states };
}

async function waitFor(predicate: () => boolean, ms = 5_000): Promise<void> {
  const start = Date.now();
  while (!predicate()) {
    if (Date.now() - start > ms) {
      throw new Error("waitFor timed out");
    }
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "kern-supervisor-attach-"));
});

afterEach(async () => {
  vi.restoreAllMocks();
  for (const supervisor of supervisors) {
    await supervisor.stop();
  }
  supervisors = [];
  rmSync(dir, { recursive: true, force: true });
});

describe("KerndSupervisor attaching to a running kernd", () => {
  it("attaches when the data dir is taken by the same version, and never signals it on stop", async () => {
    writeFileSync(join(dir, "taken"), "");
    writeEndpoint(ATTACHED);
    const kill = vi.spyOn(process, "kill");
    const { supervisor } = makeSupervisor(async () => true);

    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running");

    expect(supervisor.getState()).toEqual({
      state: "running",
      pid: ATTACHED.pid,
      version: "1.0.0",
      attached: true,
    });
    expect(supervisor.getConnection()).toEqual({
      url: "ws://127.0.0.1:4321/ws",
      token: "attached-token",
    });
    expect(supervisor.pid).toBeNull();

    await new Promise((resolve) => setTimeout(resolve, 120));
    await supervisor.stop();

    expect(supervisor.getState().state).toBe("stopped");
    expect(supervisor.getConnection()).toBeNull();
    expect(launches()).toBe(1);
    expect(kill.mock.calls.some(([pid]) => pid === ATTACHED.pid)).toBe(false);
  });

  it("launches its own kernd when the attached one goes away", async () => {
    writeFileSync(join(dir, "taken"), "");
    writeEndpoint(ATTACHED);
    let alive = true;
    const { supervisor, states } = makeSupervisor(async () => alive);

    supervisor.start();
    await waitFor(() => supervisor.getState().state === "running");
    expect(launches()).toBe(1);

    rmSync(join(dir, "taken"));
    alive = false;
    await waitFor(() => {
      const state = supervisor.getState();
      return state.state === "running" && state.attached !== true;
    });

    expect(launches()).toBe(2);
    expect(supervisor.pid).not.toBeNull();
    expect(supervisor.getConnection()?.url).toBe("ws://127.0.0.1:4000/ws");
    expect(states.some((state) => state.state === "starting")).toBe(true);
  });

  it("shows a version mismatch instead of working with that kernd", async () => {
    writeFileSync(join(dir, "taken"), "");
    writeEndpoint({ ...ATTACHED, version: "0.9.0" });
    const { supervisor } = makeSupervisor(async () => true);

    supervisor.start();
    await waitFor(() => supervisor.getState().state === "incompatible");

    expect(supervisor.getState()).toEqual({
      state: "incompatible",
      runningVersion: "0.9.0",
      expectedVersion: "1.0.0",
    });
    expect(supervisor.getConnection()).toBeNull();

    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(launches()).toBe(1);
    expect(supervisor.getState().state).toBe("incompatible");
  });

  it("waits for a starting kernd to publish its endpoint file", async () => {
    writeFileSync(join(dir, "taken"), "");
    const { supervisor } = makeSupervisor(async () => true);

    supervisor.start();
    await new Promise((resolve) => setTimeout(resolve, 250));
    expect(supervisor.getConnection()).toBeNull();
    writeEndpoint(ATTACHED);
    await waitFor(() => supervisor.getState().state === "running");

    expect(supervisor.getConnection()?.token).toBe("attached-token");
    expect(existsSync(join(dir, ENDPOINT_FILE_NAME))).toBe(true);
  });
});

describe("parseEndpointFile", () => {
  it("accepts a complete file and rejects partial or foreign content", () => {
    expect(parseEndpointFile(JSON.stringify(ATTACHED))).toEqual(ATTACHED);
    expect(parseEndpointFile('{"port":1')).toBeNull();
    expect(
      parseEndpointFile('{"port":1,"token":"","pid":2,"version":"1"}'),
    ).toBeNull();
    expect(parseEndpointFile("[]")).toBeNull();
  });
});
