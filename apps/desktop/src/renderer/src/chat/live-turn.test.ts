import { describe, expect, it } from "vitest";
import {
  applyTurnClock,
  emptyLiveTurn,
  reasoningOf,
  reduceTurnEvent,
  type TurnClock,
} from "./live-turn";

const clock = (turnId: string, state: TurnClock["state"]): TurnClock => ({
  turnId,
  state,
  elapsedSeconds: 3,
  idleSeconds: 0,
});

describe("live turn", () => {
  it("ignores clocks and events of another turn while one is running", () => {
    const running = applyTurnClock(emptyLiveTurn(), clock("a", "running"));
    expect(applyTurnClock(running, clock("b", "running"))).toBe(running);
    expect(
      reduceTurnEvent(running, { type: "message_delta", text: "x" }, "b"),
    ).toBe(running);

    const done = applyTurnClock(running, clock("a", "finished"));
    expect(applyTurnClock(done, clock("a", "running"))).toBe(done);
    expect(applyTurnClock(done, clock("b", "running")).turnId).toBe("b");
  });

  it("keeps each block of reasoning and the output of a running command", () => {
    let live = emptyLiveTurn();
    for (const event of [
      { type: "reasoning_delta", text: "Uno" },
      { type: "reasoning", text: "Uno." },
      { type: "reasoning_delta", text: "Dos" },
      { type: "tool_started", callId: "c", name: "shell", input: null },
      { type: "command_output_delta", callId: "c", text: "ok " },
      { type: "command_output_delta", callId: "c", text: "fin" },
    ] as const) {
      live = reduceTurnEvent(live, event, "a");
    }
    expect(reasoningOf(live)).toBe("Uno.\n\nDos");
    expect(live.tools[0]?.outputText).toBe("ok fin");
  });
});
