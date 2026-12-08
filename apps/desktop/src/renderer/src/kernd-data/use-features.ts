import type { FeatureSummary } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";
import { acquireTopic } from "./topic-subscription";

const RELOAD_DELAY_MS = 150;

export interface UseFeaturesResult {
  features: FeatureSummary[];
  loading: boolean;
  error: I18nKey | null;
}

/**
 * Lists the features of a workspace and keeps the list live. `kernd` only
 * publishes `feature.updated` on `feature:<id>`, so besides it the list reloads
 * on the workspace-wide signals (`system.activity_changed`, task events).
 */
export function useFeatures(workspaceId: string | null): UseFeaturesResult {
  const client = getKerndClient();
  const [features, setFeatures] = useState<FeatureSummary[]>([]);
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
      const result = await client.request("feature.list", { workspaceId });
      if (requestRef.current === current) {
        setFeatures(result.features);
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
    setFeatures([]);
    setError(null);
    setLoading(workspaceId !== null);
    if (workspaceId === null) {
      return;
    }
    let timer: ReturnType<typeof setTimeout> | null = null;
    const scheduleReload = (): void => {
      if (timer !== null) {
        return;
      }
      timer = setTimeout(() => {
        timer = null;
        void load();
      }, RELOAD_DELAY_MS);
    };
    const unsubscribeTopic = acquireTopic(client, "system");
    const unsubscribers = [
      client.on("system.activity_changed", scheduleReload),
      client.on("system.feature_finished", scheduleReload),
      client.on("task.created", scheduleReload),
      client.on("task.resolved", scheduleReload),
      client.on("feature.updated", (params) => {
        setFeatures((list) =>
          list.some((item) => item.id === params.feature.id)
            ? list.map((item) =>
                item.id === params.feature.id ? params.feature : item,
              )
            : list,
        );
        scheduleReload();
      }),
      client.onStatus((status) => {
        if (status === "connected") {
          scheduleReload();
        }
      }),
    ];
    void load();
    return () => {
      requestRef.current += 1;
      if (timer !== null) {
        clearTimeout(timer);
      }
      for (const unsubscribe of unsubscribers) {
        unsubscribe();
      }
      unsubscribeTopic();
    };
  }, [client, load, workspaceId]);

  return { features, loading, error };
}
