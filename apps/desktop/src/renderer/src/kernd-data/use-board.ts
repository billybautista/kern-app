import type { BoardCard } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { onWorkChanged } from "./live-reload";
import { acquireTopic } from "./topic-subscription";

/** The activity line of a working card refreshes at most this often. */
const LIVE_ACTIVITY_MS = 4000;

export interface UseBoardResult {
  cards: BoardCard[];
  loading: boolean;
  error: I18nKey | null;
  reload: () => void;
}

/** The board of a session. `kernd` decides the column of each card. */
export function useBoard(threadId: string): UseBoardResult {
  const client = getKerndClient();
  const [loaded, setLoaded] = useState<{
    threadId: string;
    cards: BoardCard[];
  } | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    requestRef.current += 1;
    const current = requestRef.current;
    try {
      const { cards } = await client.request("thread.board", { threadId });
      if (requestRef.current === current) {
        setLoaded({ threadId, cards });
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
    const stop = onWorkChanged(client, () => void load());
    void load();
    return () => {
      requestRef.current += 1;
      stop();
    };
  }, [client, load]);

  const cards = loaded?.threadId === threadId ? loaded.cards : [];
  // Agent turns report on the topic of their task, not on `system`: the cards
  // with an agent at work listen there to keep their last action current.
  const working = cards
    .filter((card) => (card.agents ?? []).length > 0)
    .map((card) => card.feature.id)
    .join(" ");
  useEffect(() => {
    if (working === "") {
      return;
    }
    const ids = working.split(" ");
    const releases = ids.map((id) => acquireTopic(client, `feature:${id}`));
    let last = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const off = client.on("turn.activity", (params) => {
      if (params.featureId == null || !ids.includes(params.featureId)) {
        return;
      }
      if (timer !== null) {
        return;
      }
      timer = setTimeout(
        () => {
          timer = null;
          last = Date.now();
          void load();
        },
        Math.max(0, last + LIVE_ACTIVITY_MS - Date.now()),
      );
    });
    return () => {
      off();
      if (timer !== null) {
        clearTimeout(timer);
      }
      for (const release of releases) {
        release();
      }
    };
  }, [client, load, working]);

  return {
    cards,
    loading: loaded?.threadId !== threadId && error === null,
    error,
    reload: useCallback(() => void load(), [load]),
  };
}
