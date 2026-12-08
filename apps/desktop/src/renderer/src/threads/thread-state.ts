import type {
  FeatureStatus,
  FeatureSummary,
  HumanTaskItem,
  ThreadInfo,
} from "protocol-ts";
import { featureWaitsForUser } from "../features/follow-model";

const FINISHED: ReadonlySet<FeatureStatus> = new Set([
  "completed",
  "cancelled",
]);

export function taskWaitsForUser(
  feature: FeatureSummary,
  inboxTasks: readonly HumanTaskItem[],
): boolean {
  return (
    feature.status === "waiting_for_user" ||
    featureWaitsForUser(feature.id, inboxTasks)
  );
}

export function taskIsFinished(feature: FeatureSummary): boolean {
  return FINISHED.has(feature.status);
}

export function threadWaitsForUser(
  thread: ThreadInfo,
  inboxTasks: readonly HumanTaskItem[],
): boolean {
  return thread.features.some((feature) =>
    taskWaitsForUser(feature, inboxTasks),
  );
}

export function threadIsFinished(thread: ThreadInfo): boolean {
  return thread.features.length > 0 && thread.features.every(taskIsFinished);
}

/** The task to show for a thread: the first one left to do, or the last one. */
export function currentTask(thread: ThreadInfo): FeatureSummary | null {
  return (
    thread.features.find((feature) => !taskIsFinished(feature)) ??
    thread.features.at(-1) ??
    null
  );
}

/** The thread on screen: the one of the open task, or of the open chat. */
export function findOpenThread(
  threads: readonly ThreadInfo[],
  featureId: string | null,
  chatId: string | null,
): ThreadInfo | null {
  if (featureId !== null) {
    return (
      threads.find((thread) =>
        thread.features.some((feature) => feature.id === featureId),
      ) ?? null
    );
  }
  if (chatId !== null) {
    return threads.find((thread) => thread.chatId === chatId) ?? null;
  }
  return null;
}
