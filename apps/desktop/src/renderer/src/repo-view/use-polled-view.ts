import { useEffect, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { mapKerndErrorToI18nKey } from "../kernd-data";

export interface PolledView<T> {
  data: T | null;
  errorKey: I18nKey | null;
  loading: boolean;
}

/**
 * Asks kernd for a view of the worktree and keeps asking while it is on screen.
 * Each answer carries a version; when it has not changed kernd sends no data,
 * so asking often costs almost nothing. This is how the app notices edits.
 */
export function usePolledView<
  T extends { version: string; unchanged: boolean },
>(
  fetchView: (knownVersion: string | null) => Promise<T>,
  deps: readonly unknown[],
  intervalMs = 1500,
): PolledView<T> {
  const [data, setData] = useState<T | null>(null);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const [loading, setLoading] = useState(true);
  const fetchRef = useRef(fetchView);
  fetchRef.current = fetchView;

  useEffect(() => {
    let stop = false;
    let version: string | null = null;
    let busy = false;
    setData(null);
    setErrorKey(null);
    setLoading(true);
    async function tick(): Promise<void> {
      if (busy) {
        return;
      }
      busy = true;
      try {
        const next = await fetchRef.current(version);
        if (stop) {
          return;
        }
        version = next.version;
        if (!next.unchanged) {
          setData(next);
        }
        setErrorKey(null);
      } catch (error) {
        if (!stop) {
          setErrorKey(mapKerndErrorToI18nKey(error));
        }
      } finally {
        busy = false;
        if (!stop) {
          setLoading(false);
        }
      }
    }
    void tick();
    const timer = setInterval(() => {
      void tick();
    }, intervalMs);
    return () => {
      stop = true;
      clearInterval(timer);
    };
  }, [...deps, intervalMs]);

  return { data, errorKey, loading };
}
