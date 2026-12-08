import type {
  FeatureDetail,
  FeatureSetTaskModelResult,
  FeatureTaskInfo,
  HumanTaskItem,
  TaskRespondParams,
  TaskRespondResult,
} from "protocol-ts";
import { useCallback, useRef, useState } from "react";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";

export type TaskAnswer = Omit<TaskRespondParams, "id">;

/** `null` clears the choice: the task goes back to the model of its size. */
export interface TaskModelChoice {
  provider: string;
  /** Empty means the provider's default model. */
  model: string;
}

export interface FeatureActions {
  /** Key of the action in flight; every other action is refused meanwhile. */
  busy: string | null;
  errorKey: I18nKey | null;
  clearError: () => void;
  pause: () => Promise<boolean>;
  resume: () => Promise<boolean>;
  cancel: (reason: string) => Promise<boolean>;
  respond: (task: HumanTaskItem, answer: TaskAnswer) => Promise<boolean>;
  confirmManual: (revision: number) => Promise<boolean>;
  rejectCriterion: (
    revision: number,
    criterionId: string,
    reason: string,
  ) => Promise<boolean>;
  requestChange: (revision: number, description: string) => Promise<boolean>;
  completeAsIs: (revision: number, reason: string) => Promise<boolean>;
  /** Resolves with the result, or `null` when the request failed or was dropped. */
  setTaskModel: (
    task: FeatureTaskInfo,
    choice: TaskModelChoice | null,
  ) => Promise<FeatureSetTaskModelResult | null>;
}

export interface FeatureActionsOptions {
  featureId: string;
  onFeature?: (detail: FeatureDetail) => void;
  onTaskResult?: (result: TaskRespondResult) => void;
  onTaskModel?: (result: FeatureSetTaskModelResult) => void;
}

/**
 * Decisions are irreversible for the user, so one action runs at a time: a
 * second click while a request is in flight is dropped, not queued.
 */
export function useFeatureActions({
  featureId,
  onFeature,
  onTaskResult,
  onTaskModel,
}: FeatureActionsOptions): FeatureActions {
  const client = getKerndClient();
  const [busy, setBusy] = useState<string | null>(null);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const busyRef = useRef<string | null>(null);

  const run = useCallback(
    async (key: string, action: () => Promise<void>): Promise<boolean> => {
      if (busyRef.current !== null) {
        return false;
      }
      busyRef.current = key;
      setBusy(key);
      setErrorKey(null);
      try {
        await action();
        return true;
      } catch (error) {
        setErrorKey(mapKerndErrorToI18nKey(error));
        return false;
      } finally {
        busyRef.current = null;
        setBusy(null);
      }
    },
    [],
  );

  const detailAction = useCallback(
    (key: string, call: () => Promise<FeatureDetail>) =>
      run(key, async () => {
        onFeature?.(await call());
      }),
    [onFeature, run],
  );

  return {
    busy,
    errorKey,
    clearError: useCallback(() => setErrorKey(null), []),
    pause: () =>
      detailAction("pause", () =>
        client.request("feature.pause", { featureId }),
      ),
    resume: () =>
      detailAction("resume", () =>
        client.request("feature.resume", { featureId }),
      ),
    cancel: (reason) =>
      detailAction("cancel", () =>
        client.request("feature.cancel", {
          featureId,
          ...(reason.trim().length > 0 ? { reason: reason.trim() } : {}),
        }),
      ),
    respond: (task, answer) =>
      run(`task:${task.id}`, async () => {
        const result = await client.request("task.respond", {
          id: task.id,
          ...answer,
        });
        onTaskResult?.(result);
      }),
    setTaskModel: async (task, choice) => {
      let result: FeatureSetTaskModelResult | null = null;
      await run(`model:${task.repoId}:${task.id}`, async () => {
        result = await client.request("feature.set_task_model", {
          featureId,
          repoId: task.repoId,
          taskId: task.id,
          ...(choice === null
            ? {}
            : {
                provider: choice.provider,
                ...(choice.model.length > 0 ? { model: choice.model } : {}),
              }),
        });
        onTaskModel?.(result);
      });
      return result;
    },
    confirmManual: (revision) =>
      detailAction("manual", () =>
        client.request("feature.confirm_manual", { featureId, revision }),
      ),
    rejectCriterion: (revision, criterionId, reason) =>
      detailAction("manual", () =>
        client.request("feature.reject_criterion", {
          featureId,
          revision,
          criterionId,
          reason,
        }),
      ),
    requestChange: (revision, description) =>
      detailAction("manual", () =>
        client.request("feature.request_change", {
          featureId,
          revision,
          description,
        }),
      ),
    completeAsIs: (revision, reason) =>
      detailAction("manual", () =>
        client.request("feature.complete_as_is", {
          featureId,
          revision,
          reason,
        }),
      ),
  };
}
