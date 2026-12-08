import type { FeatureStatus, ThreadInfo } from "protocol-ts";
import { describe, expect, it } from "vitest";
import {
  currentTask,
  findOpenThread,
  threadIsFinished,
  threadWaitsForUser,
} from "./thread-state";

function thread(...statuses: FeatureStatus[]): ThreadInfo {
  const at = "2026-12-08T00:00:00.000Z";
  return {
    id: "thread-1",
    projectId: "project-1",
    workspaceId: "ws-1",
    title: "Mails",
    chatId: "chat-1",
    features: statuses.map((status, index) => ({
      id: `task-${index + 1}`,
      workspaceId: "ws-1",
      readableId: `FEAT-00${index + 1}`,
      title: `Task ${index + 1}`,
      status,
      currentStep: null,
      createdAt: at,
      updatedAt: at,
    })),
    archived: false,
    createdAt: at,
    updatedAt: at,
  };
}

describe("a thread with several tasks", () => {
  it("shows the first one left to do, or the last one when all ended", () => {
    expect(currentTask(thread())).toBeNull();
    expect(currentTask(thread("completed", "running", "running"))?.id).toBe(
      "task-2",
    );
    expect(currentTask(thread("completed", "cancelled"))?.id).toBe("task-2");
  });

  it("waits for the user if any task does, and ends when all of them end", () => {
    expect(threadWaitsForUser(thread("running", "waiting_for_user"), [])).toBe(
      true,
    );
    expect(threadWaitsForUser(thread("running", "running"), [])).toBe(false);
    expect(threadIsFinished(thread("completed", "running"))).toBe(false);
    expect(threadIsFinished(thread("completed", "cancelled"))).toBe(true);
    expect(threadIsFinished(thread())).toBe(false);
  });

  it("is found by any of its tasks", () => {
    const open = thread("completed", "running");
    expect(findOpenThread([open], "task-2", null)).toBe(open);
    expect(findOpenThread([open], "task-9", null)).toBeNull();
  });
});
