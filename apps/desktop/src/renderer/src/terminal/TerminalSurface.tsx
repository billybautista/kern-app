import { RpcRequestError } from "client";
import {
  ErrorCode,
  type FeatureWorktreeInfo,
  type RepositoryConfig,
  type TerminalSessionInfo,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Input } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { TerminalPane } from "./TerminalPane";
import type { TerminalBackendFactory } from "./terminal-backend";
import {
  applyTerminalRead,
  canSendTerminalInput,
  type TerminalBuffer,
} from "./terminal-model";
import { createXtermBackend } from "./xterm-backend";

const EMPTY: TerminalBuffer = { text: "", cursor: 0 };

let backendFactory: TerminalBackendFactory = createXtermBackend;

export function setTerminalBackendFactoryForTests(
  factory: TerminalBackendFactory | null,
): void {
  backendFactory = factory ?? createXtermBackend;
}

export interface TerminalSurfaceProps {
  workspaceId: string | null;
  featureId?: string | null;
}

function terminalOpenErrorKey(error: unknown): I18nKey {
  if (error instanceof RpcRequestError) {
    if (error.code === ErrorCode.NotFound) {
      return "terminal.openNotFound";
    }
    if (error.code === ErrorCode.InvalidState) {
      return "terminal.directoryUnavailable";
    }
  }
  return mapKerndErrorToI18nKey(error);
}

export function TerminalSurface({
  workspaceId,
  featureId = null,
}: TerminalSurfaceProps) {
  const { t } = useI18n();
  const [sessions, setSessions] = useState<TerminalSessionInfo[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [buffers, setBuffers] = useState<Record<string, TerminalBuffer>>({});
  const [unavailable, setUnavailable] = useState<Record<string, boolean>>({});
  const [query, setQuery] = useState("");
  const [error, setError] = useState<I18nKey | null>(null);
  const [repositories, setRepositories] = useState<RepositoryConfig[]>([]);
  const [worktrees, setWorktrees] = useState<FeatureWorktreeInfo[]>([]);
  const cursors = useState(() => new Map<string, number>())[0];
  const active = sessions.find((session) => session.id === activeId) ?? null;
  const buffer = activeId !== null ? (buffers[activeId] ?? EMPTY) : EMPTY;
  const readOnly = active === null || !canSendTerminalInput(active.kind);

  useEffect(() => {
    if (workspaceId === null) {
      return;
    }
    let stop = false;
    async function poll(): Promise<void> {
      try {
        const listed = await getKerndClient().request("terminal.list", {
          workspaceId: workspaceId ?? "",
        });
        if (stop) {
          return;
        }
        setSessions(listed.sessions);
        setActiveId((current) => current ?? listed.sessions[0]?.id ?? null);
        for (const session of listed.sessions) {
          const page = await getKerndClient().request("terminal.read", {
            sessionId: session.id,
            afterSeq: cursors.get(session.id) ?? 0,
          });
          if (stop) {
            return;
          }
          cursors.set(session.id, page.nextSeq);
          setUnavailable((current) => ({ ...current, [session.id]: false }));
          setBuffers((current) => ({
            ...current,
            [session.id]: applyTerminalRead(
              page.truncated ? EMPTY : (current[session.id] ?? EMPTY),
              page,
            ),
          }));
        }
      } catch {
        if (!stop) {
          setSessions((current) => {
            for (const session of current) {
              setUnavailable((flags) => ({ ...flags, [session.id]: true }));
            }
            return current;
          });
        }
      }
    }
    void poll();
    const timer = setInterval(() => {
      void poll();
    }, 400);
    return () => {
      stop = true;
      clearInterval(timer);
    };
  }, [workspaceId, cursors]);

  useEffect(() => {
    if (workspaceId === null) {
      setRepositories([]);
      return;
    }
    let stop = false;
    void getKerndClient()
      .request("workspace.get", { id: workspaceId })
      .then((workspace) => {
        if (!stop) {
          setRepositories(workspace.repositories);
        }
      })
      .catch(() => {
        if (!stop) {
          setRepositories([]);
        }
      });
    return () => {
      stop = true;
    };
  }, [workspaceId]);

  useEffect(() => {
    if (featureId === null) {
      setWorktrees([]);
      return;
    }
    let stop = false;
    const client = getKerndClient();
    const load = (): void => {
      void client
        .request("feature.get", { featureId })
        .then((feature) => {
          if (!stop) {
            setWorktrees(feature.worktrees);
          }
        })
        .catch(() => {
          if (!stop) {
            setWorktrees([]);
          }
        });
    };
    const unsubscribeTopic = client.subscribe(`feature:${featureId}`);
    const unsubscribeEvents = client.on("feature.event", (params) => {
      if (params.featureId === featureId && params.kind === "worktree") {
        load();
      }
    });
    load();
    return () => {
      stop = true;
      unsubscribeEvents();
      unsubscribeTopic();
    };
  }, [featureId]);

  async function openSession(
    repoId: string,
    sessionFeatureId: string | null,
  ): Promise<void> {
    if (workspaceId === null) {
      setError("terminal.unavailable");
      return;
    }
    try {
      const opened = await getKerndClient().request("terminal.open", {
        workspaceId,
        repoId,
        featureId: sessionFeatureId,
        cols: 80,
        rows: 24,
      });
      setError(null);
      setSessions((current) => [...current, opened.session]);
      setActiveId(opened.session.id);
    } catch (caught) {
      setError(terminalOpenErrorKey(caught));
    }
  }

  async function write(text: string): Promise<void> {
    if (active === null || !canSendTerminalInput(active.kind)) {
      return;
    }
    await getKerndClient().request("terminal.write", {
      sessionId: active.id,
      text,
    });
  }

  function closeTab(): void {
    if (active === null) {
      return;
    }
    if (active.kind === "verification") {
      setSessions((current) =>
        current.filter((session) => session.id !== active.id),
      );
      setActiveId(null);
      return;
    }
    void getKerndClient().request("terminal.close", { sessionId: active.id });
  }

  async function copySelection(backend: {
    getSelection(): string;
  }): Promise<void> {
    const selected = backend.getSelection();
    if (selected.length > 0 && navigator.clipboard !== undefined) {
      await navigator.clipboard.writeText(selected);
    }
  }

  async function paste(): Promise<void> {
    if (readOnly || navigator.clipboard === undefined) {
      return;
    }
    const text = await navigator.clipboard.readText();
    await write(text);
  }

  return (
    <div className="flex h-full min-h-0 flex-col gap-[var(--kern-space-2)]">
      <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
        {sessions.map((session) => (
          <Button
            key={session.id}
            size="sm"
            variant={session.id === activeId ? "primary" : "ghost"}
            onClick={() => setActiveId(session.id)}
          >
            {session.kind === "pty" && session.featureId
              ? t("terminal.worktreeTab", { name: session.label })
              : session.label}
          </Button>
        ))}
        {featureId !== null
          ? worktrees.map((worktree) => (
              <Button
                key={`worktree-${worktree.repoId}`}
                size="sm"
                variant="secondary"
                onClick={() => void openSession(worktree.repoId, featureId)}
              >
                {t("terminal.worktree", {
                  name:
                    repositories.find((repo) => repo.id === worktree.repoId)
                      ?.name ?? worktree.repoId,
                  branch: worktree.branch,
                })}
              </Button>
            ))
          : null}
        {repositories.map((repository) => (
          <Button
            key={`checkout-${repository.id}`}
            size="sm"
            variant="secondary"
            onClick={() => void openSession(repository.id, null)}
          >
            {t("terminal.checkout", { name: repository.name })}
          </Button>
        ))}
        <Button
          size="sm"
          variant="ghost"
          onClick={closeTab}
          disabled={active === null}
        >
          {t("terminal.close")}
        </Button>
      </div>
      <div className="flex items-center gap-[var(--kern-space-2)]">
        <Input
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={t("terminal.search")}
          aria-label={t("terminal.search")}
        />
        <Button
          size="sm"
          variant="ghost"
          onClick={() => void paste()}
          disabled={readOnly}
        >
          {t("terminal.paste")}
        </Button>
      </div>
      {workspaceId === null ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("terminal.empty")}
        </p>
      ) : null}
      {activeId !== null && unavailable[activeId] === true ? (
        <p className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
          {t("terminal.unavailable")}
        </p>
      ) : null}
      {error !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(error)}
        </p>
      ) : null}
      {readOnly && active?.kind === "verification" ? (
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("terminal.readonly")}
        </p>
      ) : null}
      {active !== null ? (
        <TerminalPane
          key={active.id}
          text={buffer.text}
          query={query}
          readOnly={readOnly}
          createBackend={backendFactory}
          onData={(data) => {
            void write(data);
          }}
          onResize={(size) => {
            if (canSendTerminalInput(active.kind)) {
              void getKerndClient().request("terminal.resize", {
                sessionId: active.id,
                cols: size.cols,
                rows: size.rows,
              });
            }
          }}
        />
      ) : null}
      <span className="sr-only">{query}</span>
      <Button
        size="sm"
        variant="ghost"
        className="sr-only"
        onClick={() => {
          void copySelection({ getSelection: () => buffer.text });
        }}
      >
        {t("terminal.copy")}
      </Button>
    </div>
  );
}
