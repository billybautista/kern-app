import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  REVEAL_DIAGNOSTICS_CHANNEL,
  registerDiagnosticsIpc,
  resolveRevealablePath,
} from "./diagnostics-reveal";
import type { IpcRegistryLike } from "./ipc-registry";

let dataDir: string;
let exported: string;

beforeEach(() => {
  dataDir = mkdtempSync(join(tmpdir(), "kern-reveal-"));
  mkdirSync(join(dataDir, "diagnostics"));
  exported = join(
    dataDir,
    "diagnostics",
    "kern-diagnostics-20260101-000000-000.txt",
  );
  writeFileSync(exported, "report");
});

afterEach(() => {
  rmSync(dataDir, { recursive: true, force: true });
});

describe("resolveRevealablePath", () => {
  it("accepts an export inside the diagnostics folder", () => {
    expect(resolveRevealablePath(exported, dataDir)).not.toBeNull();
  });

  it("rejects everything else", () => {
    writeFileSync(join(dataDir, "kern.db"), "db");
    writeFileSync(join(dataDir, "diagnostics", "notes.txt"), "x");
    mkdirSync(join(dataDir, "diagnostics", "kern-diagnostics-dir.txt"));
    const outside = mkdtempSync(join(tmpdir(), "kern-outside-"));
    const secret = join(outside, "kern-diagnostics-secret.txt");
    writeFileSync(secret, "x");
    symlinkSync(
      secret,
      join(dataDir, "diagnostics", "kern-diagnostics-link.txt"),
    );
    try {
      for (const candidate of [
        join(dataDir, "kern.db"),
        join(dataDir, "diagnostics", "notes.txt"),
        join(dataDir, "diagnostics", "kern-diagnostics-dir.txt"),
        join(dataDir, "diagnostics", "kern-diagnostics-missing.txt"),
        join(dataDir, "diagnostics", "kern-diagnostics-link.txt"),
        join(dataDir, "diagnostics", "..", "kern.db"),
        secret,
        "diagnostics/kern-diagnostics-x.txt",
        42,
        null,
      ]) {
        expect(resolveRevealablePath(candidate, dataDir)).toBeNull();
      }
    } finally {
      rmSync(outside, { recursive: true, force: true });
    }
  });
});

describe("registerDiagnosticsIpc", () => {
  it("reveals only exports, and only for the app", () => {
    const handlers = new Map<
      string,
      (event: never, ...args: unknown[]) => unknown
    >();
    const ipc: IpcRegistryLike = {
      handle: (channel, listener) => {
        handlers.set(channel, listener as never);
      },
      removeHandler: (channel) => {
        handlers.delete(channel);
      },
    };
    const show = vi.fn();
    let allowed = true;
    registerDiagnosticsIpc({
      ipc,
      dataDir: () => dataDir,
      showItemInFolder: show,
      isAllowed: () => allowed,
    });
    const handler = handlers.get(REVEAL_DIAGNOSTICS_CHANNEL);

    expect(handler?.({} as never, join(dataDir, "kern.db"))).toBe(false);
    expect(show).not.toHaveBeenCalled();

    expect(handler?.({} as never, exported)).toBe(true);
    expect(show).toHaveBeenCalledTimes(1);

    allowed = false;
    expect(handler?.({} as never, exported)).toBe(false);
    expect(show).toHaveBeenCalledTimes(1);
  });
});
