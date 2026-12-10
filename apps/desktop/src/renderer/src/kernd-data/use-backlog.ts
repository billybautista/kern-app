import type { ThreadBacklogVersionsResult } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { onWorkChanged } from "./live-reload";

const POLL_MS = 1500;

// The plan shows in the chat and in the side panel at once: a change made in
// one reloads the other without waiting for kernd to say so.
const changeListeners = new Set<(threadId: string) => void>();

/** Tells every view of a session's plan that it changed. */
export function backlogChanged(threadId: string): void {
  for (const listener of changeListeners) {
    listener(threadId);
  }
}

export interface UseBacklogResult {
  state: ThreadBacklogVersionsResult | null;
  error: I18nKey | null;
  reload: () => Promise<void>;
}

/**
 * The versions of the backlog of a session. `kernd` prepares them in the
 * background, so this asks again while it does.
 */
export function useBacklog(
  /** Null while there is no session to read a plan from: nothing is asked. */
  threadId: string | null,
  chatRunning: boolean,
): UseBacklogResult {
  const client = getKerndClient();
  const [loaded, setLoaded] = useState<{
    threadId: string;
    state: ThreadBacklogVersionsResult;
  } | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestRef = useRef(0);

  const reload = useCallback(async () => {
    if (threadId === null) {
      return;
    }
    requestRef.current += 1;
    const current = requestRef.current;
    try {
      const state = await client.request("thread.backlog_versions", {
        threadId,
      });
      if (requestRef.current === current) {
        setLoaded({ threadId, state });
        setError(null);
      }
    } catch (err: unknown) {
      if (requestRef.current === current) {
        setError(mapKerndErrorToI18nKey(err));
      }
    }
  }, [client, threadId]);

  useEffect(() => {
    setError(null);
    if (threadId === null) {
      return;
    }
    const stop = onWorkChanged(client, () => void reload());
    const listener = (changed: string) => {
      if (changed === threadId) {
        void reload();
      }
    };
    changeListeners.add(listener);
    return () => {
      requestRef.current += 1;
      stop();
      changeListeners.delete(listener);
    };
  }, [client, reload, threadId]);

  // The end of a turn is when a reply may have asked for tasks.
  useEffect(() => {
    if (!chatRunning) {
      void reload();
    }
  }, [chatRunning, reload]);

  const state =
    threadId !== null && loaded?.threadId === threadId ? loaded.state : null;
  useEffect(() => {
    if (state?.running !== true) {
      return;
    }
    const timer = setTimeout(() => void reload(), POLL_MS);
    return () => clearTimeout(timer);
  }, [reload, state]);

  return { state, error, reload };
}
