import type { BoardCard } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { onWorkChanged } from "./live-reload";

export interface UseBoardResult {
  cards: BoardCard[];
  loading: boolean;
  error: I18nKey | null;
  reload: () => void;
}

/** The board of a project. `kernd` decides the column of each card. */
export function useBoard(projectId: string): UseBoardResult {
  const client = getKerndClient();
  const [loaded, setLoaded] = useState<{
    projectId: string;
    cards: BoardCard[];
  } | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    requestRef.current += 1;
    const current = requestRef.current;
    try {
      const { cards } = await client.request("project.board", { projectId });
      if (requestRef.current === current) {
        setLoaded({ projectId, cards });
        setError(null);
      }
    } catch (err: unknown) {
      if (requestRef.current === current) {
        setError(mapKerndErrorToI18nKey(err));
      }
    }
  }, [client, projectId]);

  useEffect(() => {
    setError(null);
    const stop = onWorkChanged(client, () => void load());
    void load();
    return () => {
      requestRef.current += 1;
      stop();
    };
  }, [client, load]);

  return {
    cards: loaded?.projectId === projectId ? loaded.cards : [],
    loading: loaded?.projectId !== projectId && error === null,
    error,
    reload: useCallback(() => void load(), [load]),
  };
}
