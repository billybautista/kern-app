import type { HumanTaskItem } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { acquireTopic } from "./topic-subscription";

export interface UseInboxResult {
  /** Pending tasks of the workspace, oldest first. */
  tasks: HumanTaskItem[];
  loading: boolean;
  error: I18nKey | null;
  reload: () => void;
}

function byCreation(left: HumanTaskItem, right: HumanTaskItem): number {
  return left.createdAt.localeCompare(right.createdAt);
}

/** Everything that waits for the user in a workspace, live from `task.*`. */
export function useInbox(workspaceId: string | null): UseInboxResult {
  const client = getKerndClient();
  const [tasks, setTasks] = useState<HumanTaskItem[]>([]);
  const [loading, setLoading] = useState(workspaceId !== null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    if (workspaceId === null) {
      return;
    }
    requestRef.current += 1;
    const current = requestRef.current;
    try {
      const result = await client.request("inbox.list", { workspaceId });
      if (requestRef.current === current) {
        setTasks(
          result.tasks
            .filter((task) => task.status === "pending")
            .sort(byCreation),
        );
        setError(null);
      }
    } catch (err: unknown) {
      if (requestRef.current === current) {
        setError(mapKerndErrorToI18nKey(err));
      }
    } finally {
      if (requestRef.current === current) {
        setLoading(false);
      }
    }
  }, [client, workspaceId]);

  useEffect(() => {
    setTasks([]);
    setError(null);
    setLoading(workspaceId !== null);
    if (workspaceId === null) {
      return;
    }
    const unsubscribeTopic = acquireTopic(client, "system");
    const unsubscribers = [
      client.on("task.created", () => {
        // The notification has no workspace id: reload to stay scoped.
        void load();
      }),
      client.on("task.resolved", (params) => {
        setTasks((list) => list.filter((task) => task.id !== params.task.id));
      }),
      client.onStatus((status) => {
        if (status === "connected") {
          void load();
        }
      }),
    ];
    void load();
    return () => {
      requestRef.current += 1;
      for (const unsubscribe of unsubscribers) {
        unsubscribe();
      }
      unsubscribeTopic();
    };
  }, [client, load, workspaceId]);

  const reload = useCallback(() => {
    void load();
  }, [load]);

  return { tasks, loading, error, reload };
}
