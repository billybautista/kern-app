import type { ProviderInfo } from "protocol-ts";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseProvidersResult {
  data: ProviderInfo[] | null;
  loading: boolean;
  refreshing: boolean;
  error: I18nKey | null;
  reload: () => void;
  refresh: () => Promise<void>;
}

export function useProviders(): UseProvidersResult {
  const client = getKerndClient();
  const status = useSyncExternalStore(
    (listener) => client.onStatus(listener),
    () => client.getStatus(),
    () => client.getStatus(),
  );

  const [data, setData] = useState<ProviderInfo[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestIdRef = useRef(0);

  const load = useCallback(() => {
    requestIdRef.current += 1;
    const currentId = requestIdRef.current;
    setLoading(true);
    setError(null);

    void client
      .request("providers.list", {})
      .then((result) => {
        if (requestIdRef.current === currentId) {
          setData(result.providers);
          setLoading(false);
        }
      })
      .catch((err: unknown) => {
        if (requestIdRef.current === currentId) {
          setError(mapKerndErrorToI18nKey(err));
          setLoading(false);
        }
      });
  }, [client]);

  useEffect(() => {
    if (status === "connecting" || status === "reconnecting") {
      return;
    }
    load();
    return () => {
      requestIdRef.current += 1;
    };
  }, [load, status]);

  useEffect(() => {
    const unsubscribeTopic = client.subscribe("system");
    const unsubscribeNotification = client.on("providers.changed", (params) => {
      setData(params.providers);
      setError(null);
    });
    return () => {
      unsubscribeNotification();
      unsubscribeTopic();
    };
  }, [client]);

  const refresh = useCallback(async () => {
    setRefreshing(true);
    setError(null);
    try {
      const result = await client.request("providers.refresh", {});
      setData(result.providers);
    } catch (err: unknown) {
      setError(mapKerndErrorToI18nKey(err));
    } finally {
      setRefreshing(false);
    }
  }, [client]);

  return { data, loading, refreshing, error, reload: load, refresh };
}
