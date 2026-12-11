import type { TeamAgent, TeamResult } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseTeamResult {
  agents: TeamAgent[] | null;
  error: I18nKey | null;
  /** Every change answers with the whole team, which replaces the one shown. */
  run: (
    send: (client: ReturnType<typeof getKerndClient>) => Promise<TeamResult>,
  ) => Promise<boolean>;
}

/** The agents of a workspace: Coordinator, Tech Leads and devs. */
export function useTeam(workspaceId: string): UseTeamResult {
  const [agents, setAgents] = useState<TeamAgent[] | null>(null);
  const [error, setError] = useState<I18nKey | null>(null);

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("team.list", { workspaceId })
      .then((result) => {
        if (!stop) {
          setAgents(result.agents);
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
  }, [workspaceId]);

  const run = useCallback<UseTeamResult["run"]>(async (send) => {
    try {
      setAgents((await send(getKerndClient())).agents);
      setError(null);
      return true;
    } catch (reason) {
      setError(mapKerndErrorToI18nKey(reason));
      return false;
    }
  }, []);

  return { agents, error, run };
}
