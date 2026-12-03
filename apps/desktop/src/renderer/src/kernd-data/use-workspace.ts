import type { WorkspaceDetail } from "protocol-ts";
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
import { subscribeWorkspacesChanged } from "./workspace-events";

export interface UseWorkspaceResult {
  data: WorkspaceDetail | null;
  loading: boolean;
  error: I18nKey | null;
  reload: () => void;
}

export function useWorkspace(id: string | null): UseWorkspaceResult {
  const client = getKerndClient();
  const status = useSyncExternalStore(
    (listener) => client.onStatus(listener),
    () => client.getStatus(),
    () => client.getStatus(),
  );

  const [data, setData] = useState<WorkspaceDetail | null>(null);
  const [loading, setLoading] = useState(id !== null);
  const [error, setError] = useState<I18nKey | null>(null);
  const requestIdRef = useRef(0);

  const load = useCallback(() => {
    requestIdRef.current += 1;
    const currentId = requestIdRef.current;
    if (id === null) {
      setData(null);
      setLoading(false);
      setError(null);
      return;
    }

    setLoading(true);
    setError(null);

    void client
      .request("workspace.get", { id })
      .then((detail) => {
        if (requestIdRef.current === currentId) {
          setData(detail);
          setLoading(false);
        }
      })
      .catch((err: unknown) => {
        if (requestIdRef.current === currentId) {
          setData(null);
          setError(mapKerndErrorToI18nKey(err));
          setLoading(false);
        }
      });
  }, [client, id]);

  useEffect(() => {
    if (status === "connecting" || status === "reconnecting") {
      return;
    }
    load();
    const unsubscribe = subscribeWorkspacesChanged(load);
    return () => {
      unsubscribe();
      requestIdRef.current += 1;
    };
  }, [load, status]);

  return { data, loading, error, reload: load };
}
