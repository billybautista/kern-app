import type { RepoBranchesResult } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseRepoBranchesResult {
  branches: RepoBranchesResult | null;
  error: I18nKey | null;
  /** Moves the checkout to the branch, or creates it first. */
  switchTo: (branch: string, create: boolean) => Promise<boolean>;
}

/** The branches of a repository and which one its checkout is on. */
export function useRepoBranches(repoId: string | null): UseRepoBranchesResult {
  const [branches, setBranches] = useState<RepoBranchesResult | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);

  useEffect(() => {
    setBranches(null);
    setError(null);
    if (repoId === null) {
      return;
    }
    let stop = false;
    getKerndClient()
      .request("repo.branches", { repoId })
      .then((result) => {
        if (!stop) {
          setBranches(result);
        }
      })
      .catch((reason: unknown) => {
        if (!stop) {
          setError(mapKerndErrorToI18nKey(reason));
        }
      });
    return () => {
      stop = true;
    };
  }, [repoId]);

  const switchTo = useCallback(
    async (branch: string, create: boolean) => {
      if (repoId === null) {
        return false;
      }
      try {
        setBranches(
          await getKerndClient().request("repo.switch_branch", {
            repoId,
            branch,
            create,
          }),
        );
        setError(null);
        return true;
      } catch (reason) {
        setError(mapKerndErrorToI18nKey(reason));
        return false;
      }
    },
    [repoId],
  );

  return { branches, error, switchTo };
}
