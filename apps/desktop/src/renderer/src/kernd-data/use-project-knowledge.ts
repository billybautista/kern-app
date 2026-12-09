import type { ProjectKnowledgeResult } from "protocol-ts";
import { useCallback, useEffect, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { subscribeChatsChanged } from "./chat-events";
import { mapKerndErrorToI18nKey } from "./error-mapping";

export interface UseProjectKnowledgeResult {
  knowledge: ProjectKnowledgeResult | null;
  error: I18nKey | null;
  /** Every change answers with the whole knowledge, which replaces the one shown. */
  run: (
    send: (
      client: ReturnType<typeof getKerndClient>,
    ) => Promise<ProjectKnowledgeResult>,
  ) => Promise<boolean>;
}

/**
 * Context, notes and memories of a project. It asks again when a chat of the
 * workspace moves, which is when an agent may have proposed a memory.
 */
export function useProjectKnowledge(
  projectId: string,
): UseProjectKnowledgeResult {
  const [knowledge, setKnowledge] = useState<ProjectKnowledgeResult | null>(
    null,
  );
  const [error, setError] = useState<I18nKey | null>(null);

  useEffect(() => {
    let stop = false;
    const load = () => {
      getKerndClient()
        .request("project.knowledge", { projectId })
        .then((result) => {
          if (!stop) {
            setKnowledge(result);
          }
        })
        .catch((reason: unknown) => {
          if (!stop) {
            setError(mapKerndErrorToI18nKey(reason));
          }
        });
    };
    load();
    const unsubscribe = subscribeChatsChanged(load);
    return () => {
      stop = true;
      unsubscribe();
    };
  }, [projectId]);

  const run = useCallback<UseProjectKnowledgeResult["run"]>(async (send) => {
    try {
      setKnowledge(await send(getKerndClient()));
      setError(null);
      return true;
    } catch (reason) {
      setError(mapKerndErrorToI18nKey(reason));
      return false;
    }
  }, []);

  return { knowledge, error, run };
}
