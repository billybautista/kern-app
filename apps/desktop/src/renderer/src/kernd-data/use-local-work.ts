import type { RepoLocalWork } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseLocalWorkResult {
  /** Repositories with work the tasks would not get; null until checked. */
  repos: RepoLocalWork[] | null;
  checking: boolean;
  error: I18nKey | null;
  recheck: () => Promise<void>;
  /** Commits and pushes the checkout of a repository, then checks again. */
  publish: (repoId: string) => Promise<boolean>;
}

/**
 * The work in the project's checkouts that the tasks of a plan would not get,
 * checked while `enabled` (a plan waiting to be confirmed).
 */
export function useLocalWork(
  threadId: string,
  enabled: boolean,
): UseLocalWorkResult {
  const [repos, setRepos] = useState<RepoLocalWork[] | null>(null);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<I18nKey | null>(null);

  const recheck = useCallback(async () => {
    setChecking(true);
    try {
      const result = await getKerndClient().request("thread.local_work", {
        threadId,
      });
      setRepos(result.repos);
    } catch {
      // Not knowing must not hold the plan: kernd checks again on confirming.
      setRepos([]);
    }
    setChecking(false);
  }, [threadId]);

  useEffect(() => {
    if (!enabled) {
      setRepos(null);
      return;
    }
    void recheck();
    // The user commits and pushes in another app: look again when they return.
    const onFocus = () => void recheck();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [enabled, recheck]);

  const publish = useCallback(
    async (repoId: string) => {
      setError(null);
      try {
        await getKerndClient().request("repo.publish_local_work", { repoId });
        await recheck();
        return true;
      } catch (reason) {
        setError(mapKerndErrorToI18nKey(reason));
        return false;
      }
    },
    [recheck],
  );

  return { repos, checking, error, recheck, publish };
}
