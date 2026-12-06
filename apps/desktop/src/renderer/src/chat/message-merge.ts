import type { ChatMessage } from "protocol-ts";

const STATE_RANK: Record<ChatMessage["state"], number> = {
  queued: 0,
  sent: 1,
  final: 2,
};

function preferMessage(
  current: ChatMessage,
  incoming: ChatMessage,
): ChatMessage {
  const currentRank = STATE_RANK[current.state];
  const incomingRank = STATE_RANK[incoming.state];
  if (incomingRank !== currentRank) {
    return incomingRank > currentRank ? incoming : current;
  }
  return incoming;
}

/** Merge pages by message id, dropping duplicates and keeping chronological order. */
export function mergeMessages(
  current: readonly ChatMessage[],
  incoming: readonly ChatMessage[],
): ChatMessage[] {
  const byId = new Map<string, ChatMessage>();
  for (const message of current) {
    byId.set(message.id, message);
  }
  for (const message of incoming) {
    const previous = byId.get(message.id);
    byId.set(
      message.id,
      previous === undefined ? message : preferMessage(previous, message),
    );
  }
  return Array.from(byId.values()).sort((a, b) => {
    if (a.seq !== b.seq) {
      return a.seq - b.seq;
    }
    return a.id.localeCompare(b.id);
  });
}

export function scrollTopAfterPrepend(
  previousHeight: number,
  previousTop: number,
  nextHeight: number,
): number {
  return previousTop + (nextHeight - previousHeight);
}
