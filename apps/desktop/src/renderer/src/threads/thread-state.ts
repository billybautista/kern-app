import type { FeatureStatus, HumanTaskItem, ThreadInfo } from "protocol-ts";
import { featureWaitsForUser } from "../features/follow-model";

const FINISHED: ReadonlySet<FeatureStatus> = new Set([
  "completed",
  "cancelled",
]);

export function threadWaitsForUser(
  thread: ThreadInfo,
  inboxTasks: readonly HumanTaskItem[],
): boolean {
  const feature = thread.feature ?? null;
  return (
    feature !== null &&
    (feature.status === "waiting_for_user" ||
      featureWaitsForUser(feature.id, inboxTasks))
  );
}

export function threadIsFinished(thread: ThreadInfo): boolean {
  return thread.feature != null && FINISHED.has(thread.feature.status);
}

/** The thread on screen: the one of the open task, or of the open chat. */
export function findOpenThread(
  threads: readonly ThreadInfo[],
  featureId: string | null,
  chatId: string | null,
): ThreadInfo | null {
  if (featureId !== null) {
    return threads.find((thread) => thread.feature?.id === featureId) ?? null;
  }
  if (chatId !== null) {
    return threads.find((thread) => thread.chatId === chatId) ?? null;
  }
  return null;
}
