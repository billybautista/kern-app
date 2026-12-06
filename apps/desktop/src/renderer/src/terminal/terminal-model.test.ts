import { describe, expect, it } from "vitest";
import { applyTerminalRead, canSendTerminalInput } from "./terminal-model";

describe("terminal scrollback @AC-1 @AC-4 @AC-8", () => {
  it("appends only newer chunks and keeps order after a reconnect @AC-1", () => {
    const first = applyTerminalRead(
      { text: "", cursor: 0 },
      {
        chunks: [
          { seq: 1, text: "echo hola\r\n" },
          { seq: 2, text: "hola\r\n" },
        ],
        nextSeq: 2,
        truncated: false,
        hasMore: false,
      },
    );
    const again = applyTerminalRead(first, {
      chunks: [{ seq: 2, text: "hola\r\n" }],
      nextSeq: 2,
      truncated: false,
      hasMore: false,
    });
    expect(again.text).toBe("echo hola\r\nhola\r\n");
    expect(again.text.match(/hola/g)).toHaveLength(2);
  });

  it("rebuilds from the retained history when the cursor was trimmed @AC-8", () => {
    const rebuilt = applyTerminalRead(
      { text: "old secret output", cursor: 1 },
      {
        chunks: [{ seq: 4, text: "xxxx" }],
        nextSeq: 4,
        truncated: true,
        hasMore: false,
      },
    );
    expect(rebuilt).toEqual({ text: "xxxx", cursor: 4 });
    expect(rebuilt.text).not.toContain("secret");
  });

  it("refuses input for a verification session @AC-4", () => {
    expect(canSendTerminalInput("pty")).toBe(true);
    expect(canSendTerminalInput("verification")).toBe(false);
  });
});
