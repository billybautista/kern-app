import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import {
  createFakeKerndClient,
  type FakeKerndClient,
} from "../testing/fake-kernd";
import { resetRendererTestState } from "../testing/render-app";
import { useFeatureSession } from "./use-feature-session";

let fake: FakeKerndClient;

beforeEach(() => {
  fake = createFakeKerndClient();
  setKerndClientForTests(fake);
});

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

function clock(turnId: string): void {
  fake.emit("turn.activity", {
    featureId: "feat-1",
    turnId,
    startedAt: "2026-01-01T00:00:00Z",
    lastEventAt: "2026-01-01T00:00:00Z",
    elapsedSeconds: 1,
    idleSeconds: 0,
    state: "running",
  });
}

function delta(turnId: string, text: string): void {
  fake.emit("feature.event", {
    featureId: "feat-1",
    turnId,
    kind: "agent_event",
    payload: { type: "message_delta", text },
  });
}

async function openSession() {
  const view = renderHook(() => useFeatureSession("feat-1"));
  await waitFor(() => expect(view.result.current.loading).toBe(false));
  return view.result;
}

describe("live turn of a feature", () => {
  it("keeps the text of other turns out, even before the next render", async () => {
    const session = await openSession();
    act(() => {
      clock("a");
      delta("b", "INTRUSO");
      delta("a", "hola");
    });
    expect(session.current.streamText).toBe("hola");
    expect(session.current.live.draftText).toBe("hola");
  });

  it("follows the next turn when the end of the previous one was missed", async () => {
    const session = await openSession();
    act(() => clock("a"));
    act(() => fake.setStatus("reconnecting"));
    act(() => fake.setStatus("connected"));
    act(() => {
      clock("b");
      delta("b", "sigo");
    });
    expect(session.current.live.turnId).toBe("b");
    expect(session.current.streamText).toBe("sigo");
  });
});
