import type { ProjectInfo, ThreadInfo } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { notifyChatsChanged } from "./chat-events";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { onWorkChanged } from "./live-reload";

export interface UseThreadsResult {
  /** General first. */
  projects: ProjectInfo[];
  /** Every thread of the workspace, the archived ones included. */
  threads: ThreadInfo[];
  loading: boolean;
  error: I18nKey | null;
  reload: () => Promise<void>;
  archiveThread: (thread: ThreadInfo) => Promise<void>;
}

interface Loaded {
  workspaceId: string;
  projects: ProjectInfo[];
  threads: ThreadInfo[];
}

/** The projects of a workspace with their threads, kept live. */
export function useThreads(workspaceId: string | null): UseThreadsResult {
  const client = getKerndClient();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestRef = useRef(0);

  const reload = useCallback(async () => {
    if (workspaceId === null) {
      return;
    }
    requestRef.current += 1;
    const current = requestRef.current;
    try {
      const { projects } = await client.request("project.list", {
        workspaceId,
      });
      const lists = await Promise.all(
        projects.map((project) =>
          client.request("thread.list", {
            projectId: project.id,
            includeArchived: true,
          }),
        ),
      );
      if (requestRef.current === current) {
        setLoaded({
          workspaceId,
          projects,
          threads: lists.flatMap((list) => list.threads),
        });
        setError(null);
      }
    } catch (err: unknown) {
      if (requestRef.current === current) {
        setError(mapKerndErrorToI18nKey(err));
      }
    }
  }, [client, workspaceId]);

  useEffect(() => {
    setError(null);
    if (workspaceId === null) {
      return;
    }
    const stop = onWorkChanged(client, () => void reload());
    void reload();
    return () => {
      requestRef.current += 1;
      stop();
    };
  }, [client, reload, workspaceId]);

  const archiveThread = useCallback(
    async (thread: ThreadInfo) => {
      if (thread.chatId == null) {
        return;
      }
      try {
        await client.request("chat.archive", { chatId: thread.chatId });
        notifyChatsChanged();
      } catch (err: unknown) {
        setError(mapKerndErrorToI18nKey(err));
      }
    },
    [client],
  );

  // Data of the previous workspace must not show under the new one.
  const current = loaded?.workspaceId === workspaceId ? loaded : null;
  return {
    projects: current?.projects ?? [],
    threads: current?.threads ?? [],
    loading: workspaceId !== null && current === null && error === null,
    error,
    reload,
    archiveThread,
  };
}
