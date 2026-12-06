import { describe, expect, it } from "vitest";
import {
  composeChatText,
  isOversizedTextPaste,
  PASTE_TEXT_LIMIT_BYTES,
  utf8ByteLength,
} from "./attachments";
import { emptyLiveTurn, reduceLiveTurn } from "./live-turn";
import { mergeMessages, scrollTopAfterPrepend } from "./message-merge";

describe("chat draft attachments", () => {
  it("treats UTF-8 size strictly above 32 KiB as an oversized paste", () => {
    const exact = "á".repeat(PASTE_TEXT_LIMIT_BYTES / 2);
    expect(utf8ByteLength(exact)).toBe(PASTE_TEXT_LIMIT_BYTES);
    expect(isOversizedTextPaste(exact)).toBe(false);
    expect(isOversizedTextPaste(`${exact}á`)).toBe(true);
    expect(isOversizedTextPaste("a".repeat(PASTE_TEXT_LIMIT_BYTES))).toBe(
      false,
    );
    expect(isOversizedTextPaste("a".repeat(PASTE_TEXT_LIMIT_BYTES + 1))).toBe(
      true,
    );
  });

  it("inlines textual attachments and skips binary ones", () => {
    const text = composeChatText("Hola", [
      {
        id: "1",
        name: "nota.txt",
        kind: "text",
        byteSize: 4,
        binaryBlocked: false,
        text: "cuerpo",
      },
      {
        id: "2",
        name: "foto.png",
        kind: "image",
        byteSize: 3,
        binaryBlocked: true,
      },
    ]);
    expect(text).toContain("Hola");
    expect(text).toContain("--- nota.txt ---");
    expect(text).toContain("cuerpo");
    expect(text).not.toContain("foto.png");
  });
});

describe("chat message merge and scroll anchor", () => {
  it("keeps chronological order without duplicate ids and prefers a later state", () => {
    const merged = mergeMessages(
      [
        {
          id: "b",
          seq: 2,
          role: "assistant",
          text: "viejo",
          state: "sent",
          createdAt: "2026-01-01T00:00:01.000Z",
        },
        {
          id: "a",
          seq: 1,
          role: "user",
          text: "hola",
          state: "final",
          createdAt: "2026-01-01T00:00:00.000Z",
        },
      ],
      [
        {
          id: "b",
          seq: 2,
          role: "assistant",
          text: "nuevo",
          state: "final",
          createdAt: "2026-01-01T00:00:02.000Z",
        },
        {
          id: "a",
          seq: 1,
          role: "user",
          text: "hola",
          state: "queued",
          createdAt: "2026-01-01T00:00:00.000Z",
        },
      ],
    );
    expect(merged.map((message) => message.id)).toEqual(["a", "b"]);
    expect(merged[1]?.text).toBe("nuevo");
    expect(merged[0]?.state).toBe("final");
  });

  it("shifts scrollTop by the height added above the anchor", () => {
    expect(scrollTopAfterPrepend(400, 80, 900)).toBe(580);
  });
});

describe("live turn reduction", () => {
  it("keeps the last reported metric and preserves zero", () => {
    const started = reduceLiveTurn(emptyLiveTurn(), {
      type: "usage",
      inputTokens: 12,
      outputTokens: null,
      costUsd: null,
    });
    const next = reduceLiveTurn(started, {
      type: "usage",
      inputTokens: 0,
      costUsd: 0,
    });
    expect(next.metrics.inputTokens).toBe(0);
    expect(next.metrics.outputTokens).toBeNull();
    expect(next.metrics.costUsd).toBe(0);
    expect(next.metrics.cacheReadTokens).toBeNull();
  });

  it("groups tool calls by callId", () => {
    const started = reduceLiveTurn(emptyLiveTurn(), {
      type: "tool_started",
      callId: "call-1",
      name: "cargo test",
      input: { cmd: "test" },
    });
    const finished = reduceLiveTurn(started, {
      type: "tool_finished",
      callId: "call-1",
      name: "cargo test",
      output: "ok",
      isError: false,
    });
    expect(finished.tools).toHaveLength(1);
    expect(finished.tools[0]?.status).toBe("done");
    expect(finished.tools[0]?.outputText).toBe("ok");
  });
});
