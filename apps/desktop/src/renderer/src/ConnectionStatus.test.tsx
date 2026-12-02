import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import type { KerndClient, ConnectionStatus as KerndConnStatus } from "client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConnectionStatus } from "./ConnectionStatus";
import { setKerndClientForTests } from "./kernd-connection";

afterEach(() => {
  cleanup();
  setKerndClientForTests(null);
});

function fakeClient(initial: KerndConnStatus): {
  client: KerndClient;
  setStatus: (s: KerndConnStatus) => void;
} {
  let status = initial;
  const listeners = new Set<(s: KerndConnStatus) => void>();

  const client = {
    start: vi.fn(),
    close: vi.fn(async () => {}),
    getStatus: () => status,
    onStatus: (listener: (s: KerndConnStatus) => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getServerVersion: () => null,
    request: vi.fn(async (method: string) => {
      if (method === "system.info") {
        return {
          version: "9.9.9",
          protocolVersion: 1,
          dataDir: "/tmp",
          logsDir: "/tmp/logs",
        };
      }
      throw new Error("unexpected");
    }),
    subscribe: vi.fn(() => () => {}),
    on: vi.fn(() => () => {}),
    reconnectNow: vi.fn(),
  } satisfies KerndClient;

  return {
    client,
    setStatus: (next) => {
      status = next;
      for (const listener of listeners) {
        listener(next);
      }
    },
  };
}

describe("ConnectionStatus @AC-3", () => {
  it("shows Conectado and kernd v9.9.9 when connected", async () => {
    const { client } = fakeClient("connected");
    setKerndClientForTests(client);

    render(<ConnectionStatus />);

    await waitFor(() => {
      expect(screen.getByText("Conectado")).toBeTruthy();
      expect(screen.getByText("kernd v9.9.9")).toBeTruthy();
    });
  });

  it("shows Reconectando… when reconnecting", () => {
    const { client, setStatus } = fakeClient("connected");
    setKerndClientForTests(client);
    render(<ConnectionStatus />);
    act(() => {
      setStatus("reconnecting");
    });
    expect(screen.getByText("Reconectando…")).toBeTruthy();
  });

  it("shows Caído when down", () => {
    const { client } = fakeClient("down");
    setKerndClientForTests(client);
    render(<ConnectionStatus />);
    expect(screen.getByText("Caído")).toBeTruthy();
  });
});
