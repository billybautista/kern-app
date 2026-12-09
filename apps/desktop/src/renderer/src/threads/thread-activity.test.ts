import type { ThreadInfo } from "protocol-ts";
import { describe, expect, it } from "vitest";
import { threadActivity } from "./thread-activity";

function idleThread(extra: Partial<ThreadInfo> = {}): ThreadInfo {
  const at = "2026-12-09T00:00:00.000Z";
  return {
    id: "thread-1",
    projectId: "project-1",
    workspaceId: "ws-1",
    title: "Reports",
    chatId: "chat-1",
    chatStatus: "idle",
    features: [],
    archived: false,
    createdAt: at,
    updatedAt: at,
    ...extra,
  };
}

describe("what a session shows in the sidebar", () => {
  it("is done when the chat is idle and no plan waits", () => {
    expect(threadActivity(idleThread(), false)).toBe("done");
  });

  it("waits for approval while the plan is not confirmed", () => {
    expect(threadActivity(idleThread({ planWaiting: "approval" }), false)).toBe(
      "approval",
    );
  });

  it("asks a question while the plan has questions", () => {
    expect(
      threadActivity(idleThread({ planWaiting: "questions" }), false),
    ).toBe("question");
  });

  it("keeps a chat question above a plan that waits", () => {
    expect(
      threadActivity(
        idleThread({ chatWaiting: "question", planWaiting: "approval" }),
        false,
      ),
    ).toBe("question");
  });
});
