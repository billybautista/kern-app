export interface TerminalChunk {
  seq: number;
  text: string;
}

export interface TerminalReadPage {
  chunks: TerminalChunk[];
  nextSeq: number;
  truncated: boolean;
  hasMore: boolean;
}

export interface TerminalBuffer {
  text: string;
  cursor: number;
}

export function applyTerminalRead(
  buffer: TerminalBuffer,
  page: TerminalReadPage,
): TerminalBuffer {
  if (page.truncated) {
    return {
      text: page.chunks.map((chunk) => chunk.text).join(""),
      cursor: page.nextSeq,
    };
  }
  const extra = page.chunks
    .filter((chunk) => chunk.seq > buffer.cursor)
    .map((chunk) => chunk.text)
    .join("");
  return {
    text: buffer.text + extra,
    cursor: page.chunks.length === 0 ? buffer.cursor : page.nextSeq,
  };
}

export function canSendTerminalInput(kind: "pty" | "verification"): boolean {
  return kind === "pty";
}
