import type { ThreadInfo } from "protocol-ts";
import { currentTask } from "./thread-state";

export type ThreadActivity =
  | "approval"
  | "question"
  | "working"
  | "failed"
  | "done";

/**
 * What a thread is doing right now, for the sidebar. What waits for the user
 * wins over what runs, and what runs wins over what ended.
 */
export function threadActivity(
  thread: ThreadInfo,
  waitsForUser: boolean,
): ThreadActivity | null {
  if (thread.chatWaiting === "question" || thread.planWaiting === "questions") {
    return "question";
  }
  if (
    thread.chatWaiting === "permission" ||
    thread.planWaiting === "approval" ||
    waitsForUser
  ) {
    return "approval";
  }
  const task = currentTask(thread);
  if (thread.chatStatus === "running" || task?.status === "running") {
    return "working";
  }
  if (task?.status === "failed" || task?.status === "blocked") {
    return "failed";
  }
  if (task !== null && task.status !== "completed") {
    return null;
  }
  if (task?.status === "completed" || thread.chatStatus === "idle") {
    return "done";
  }
  return null;
}
