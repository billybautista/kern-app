import type { EnvironmentIssue } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import { getKerndClient } from "../kernd-connection";

export interface UseEnvironmentResult {
  /** What the machine lacks for the plan's tasks; null until checked. */
  issues: EnvironmentIssue[] | null;
  checking: boolean;
  /** Probes the providers and `gh` again. */
  recheck: () => Promise<void>;
}

/**
 * What the machine lacks for the tasks of a plan to run (providers, git, gh,
 * install tools), checked while `enabled` (a plan waiting to be confirmed).
 */
export function useEnvironment(
  threadId: string,
  enabled: boolean,
): UseEnvironmentResult {
  const [issues, setIssues] = useState<EnvironmentIssue[] | null>(null);
  const [checking, setChecking] = useState(false);

  const check = useCallback(
    async (refresh: boolean) => {
      setChecking(true);
      try {
        const result = await getKerndClient().request("thread.environment", {
          threadId,
          refresh,
        });
        setIssues(result.issues);
      } catch {
        // Not knowing must not hold the plan: a task that needs something
        // missing says so with its own reason.
        setIssues([]);
      }
      setChecking(false);
    },
    [threadId],
  );

  useEffect(() => {
    if (!enabled) {
      setIssues(null);
      return;
    }
    void check(false);
    // The user installs or logs in from a terminal: look again when they return.
    const onFocus = () => void check(true);
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [enabled, check]);

  const recheck = useCallback(() => check(true), [check]);
  return { issues, checking, recheck };
}
