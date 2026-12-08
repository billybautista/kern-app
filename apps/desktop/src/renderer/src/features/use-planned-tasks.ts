import type { FeatureTaskInfo } from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import { getKerndClient } from "../kernd-connection";

export interface PlannedTasks {
  tasks: FeatureTaskInfo[];
  /** Puts the answer of `feature.set_task_model` in place without a refetch. */
  replace: (task: FeatureTaskInfo) => void;
}

/** The tasks of the latest plan with the model each one will use, also before approval. */
export function usePlannedTasks(featureId: string): PlannedTasks {
  const client = getKerndClient();
  const [tasks, setTasks] = useState<FeatureTaskInfo[]>([]);
  const seqRef = useRef(0);

  const load = useCallback(async () => {
    seqRef.current += 1;
    const seq = seqRef.current;
    try {
      const result = await client.request("feature.planned_tasks", {
        featureId,
      });
      if (seqRef.current === seq) {
        setTasks(result.tasks);
      }
    } catch {
      // Without the list the plan still reads; it only lacks the models.
    }
  }, [client, featureId]);

  useEffect(() => {
    void load();
    return client.on("feature.updated", (params) => {
      if (params.feature.id === featureId) {
        void load();
      }
    });
  }, [client, featureId, load]);

  const replace = useCallback((task: FeatureTaskInfo) => {
    seqRef.current += 1;
    setTasks((current) =>
      current.map((item) =>
        item.id === task.id && item.repoId === task.repoId ? task : item,
      ),
    );
  }, []);

  return { tasks, replace };
}
