import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { type KerndClient, RpcRequestError } from "client";
import { ErrorCode } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { renderWithProviders } from "../testing/render-app";
import {
  setTerminalBackendFactoryForTests,
  TerminalSurface,
} from "./TerminalSurface";
import type { TerminalBackend } from "./terminal-backend";

afterEach(() => {
  cleanup();
  setKerndClientForTests(null);
  setTerminalBackendFactoryForTests(null);
});

function backend(): TerminalBackend {
  return {
    open() {},
    write() {},
    reset() {},
    dispose() {},
    fit: () => ({ cols: 80, rows: 24 }),
    find() {},
    getSelection: () => "",
    focus() {},
  };
}

describe("terminal tabs @AC-3", () => {
  it("opens the feature worktree, an explicit checkout, and shows an invalid worktree @AC-3", async () => {
    setTerminalBackendFactoryForTests(() => backend());
    const opens: Array<Record<string, unknown>> = [];
    let opened: unknown[] = [];
    let worktrees: unknown[] = [];
    let emitFeatureEvent: (params: unknown) => void = () => {};
    let rejectWith: ErrorCode | null = null;
    const client = {
      start() {},
      close: async () => {},
      getStatus: () => "connected" as const,
      onStatus: () => () => {},
      getServerVersion: () => null,
      subscribe: () => () => {},
      on: (method: string, handler: (params: unknown) => void) => {
        if (method === "feature.event") {
          emitFeatureEvent = handler;
        }
        return () => {};
      },
      reconnectNow() {},
      request: async (method: string, params: unknown) => {
        if (method === "terminal.list") {
          return { sessions: opened };
        }
        if (
          method === "terminal.resize" ||
          method === "terminal.write" ||
          method === "terminal.close"
        ) {
          return { ok: true };
        }
        if (method === "terminal.read") {
          return {
            session: {
              id: "term",
              workspaceId: "ws-1",
              repoId: "repo-app",
              kind: "pty",
              label: "shell",
              status: "running",
            },
            chunks: [],
            nextSeq: 0,
            truncated: false,
            hasMore: false,
          };
        }
        if (method === "workspace.get") {
          return {
            id: "ws-1",
            name: "Kern",
            repositories: [
              {
                id: "repo-app",
                workspaceId: "ws-1",
                name: "app",
                path: "/checkout/app",
              },
              {
                id: "repo-other",
                workspaceId: "ws-1",
                name: "other",
                path: "/checkout/other",
              },
            ],
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          };
        }
        if (method === "feature.get") {
          return { id: "feat-1", worktrees };
        }
        if (method === "terminal.open") {
          const body = params as Record<string, unknown>;
          if (rejectWith !== null && body.featureId === "feat-1") {
            throw new RpcRequestError(rejectWith, "feature worktree rejected");
          }
          opens.push(body);
          const session = {
            id: `term-${opens.length}`,
            workspaceId: "ws-1",
            repoId: body.repoId,
            featureId: body.featureId ?? null,
            kind: "pty",
            label: body.repoId === "repo-app" ? "app" : "other",
            status: "running",
          };
          opened = [...opened, session];
          return { session };
        }
        throw new Error(method);
      },
    };
    setKerndClientForTests(client as unknown as KerndClient);

    renderWithProviders(
      <TerminalSurface workspaceId="ws-1" featureId="feat-1" />,
    );

    await screen.findByRole("button", { name: "Checkout app" });
    expect(screen.queryByRole("button", { name: /^Worktree/ })).toBeNull();
    worktrees = [
      {
        repoId: "repo-app",
        path: "/wt/app",
        branch: "feat-019",
        state: "active",
      },
    ];
    emitFeatureEvent({ featureId: "feat-1", kind: "worktree", payload: {} });

    fireEvent.click(
      await screen.findByRole("button", { name: "Worktree app · feat-019" }),
    );
    await waitFor(() => {
      expect(opens).toHaveLength(1);
    });
    expect(opens[0]).toMatchObject({
      workspaceId: "ws-1",
      repoId: "repo-app",
      featureId: "feat-1",
    });

    fireEvent.click(screen.getByRole("button", { name: "Checkout other" }));
    await waitFor(() => {
      expect(opens).toHaveLength(2);
    });
    expect(opens[1]).toMatchObject({
      workspaceId: "ws-1",
      repoId: "repo-other",
      featureId: null,
    });
    expect(
      await screen.findByRole("button", { name: "app · worktree" }),
    ).toBeTruthy();
    expect(await screen.findByRole("button", { name: "other" })).toBeTruthy();

    const worktreeButton = screen.getByRole("button", {
      name: "Worktree app · feat-019",
    });
    rejectWith = ErrorCode.NotFound;
    fireEvent.click(worktreeButton);
    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toBe(
        "No se encontró el worktree de la feature o el repositorio.",
      );
    });

    rejectWith = ErrorCode.InvalidState;
    fireEvent.click(worktreeButton);
    await waitFor(() => {
      expect(screen.getByRole("alert").textContent).toBe(
        "El directorio de la terminal no está disponible: el worktree o el checkout ya no existe.",
      );
    });
    expect(opens).toHaveLength(2);
  });
});
