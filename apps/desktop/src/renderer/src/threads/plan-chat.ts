import type { Backlog, ChatMessage } from "protocol-ts";
import { KERN_PROCEED } from "../chat/ChatHistory";
import { withoutKernMarkers } from "../chat/kern-markers";
import { splitReplyOptions } from "../chat/reply-options";
import { isProposal } from "./plan-history";

/**
 * The session's chat as the plan sees it: what is asked from the plan goes to
 * the same conversation as anything typed under the chat, so it shows there
 * and the chat agent changes the plan the same way.
 */
export interface PlanChat {
  messages: readonly ChatMessage[];
  /** The chat agent is answering. */
  running: boolean;
  send: (text: string) => Promise<boolean>;
}

function readable(message: ChatMessage): ChatMessage {
  return message.role === "assistant"
    ? {
        ...message,
        text: splitReplyOptions(withoutKernMarkers(message.text)).text,
      }
    : message;
}

/**
 * The plan's own conversation: what was said in the session since the plan
 * was first proposed, from the plan or under the chat. What came before is
 * how the request started, not a change to the plan. It is read from the
 * stored conversation, so it is there again after the app restarts.
 */
export function planConversation(
  versions: readonly Backlog[],
  messages: readonly ChatMessage[],
): ChatMessage[] {
  const first = versions.find(isProposal);
  if (first === undefined) {
    return [];
  }
  const proposedAt = Date.parse(first.createdAt);
  return messages
    .filter(
      (message) =>
        message.role !== "system" &&
        !(message.role === "user" && message.text.startsWith(KERN_PROCEED)) &&
        Date.parse(message.createdAt) > proposedAt,
    )
    .toSorted((a, b) => a.seq - b.seq)
    .map(readable)
    .filter((message) => message.text.trim() !== "");
}

/** Most of the plan's conversation that the narrow plan shows at its end. */
const EXCHANGE_LIMIT = 3;

/** The last change asked about the plan and what came back, for the narrow plan. */
export function planExchange(
  conversation: readonly ChatMessage[],
): ChatMessage[] {
  const asked = conversation.findLastIndex(
    (message) => message.role === "user",
  );
  return asked < 0 ? [] : conversation.slice(asked, asked + EXCHANGE_LIMIT);
}

/**
 * Whether the plan on screen came after the last change the user asked for:
 * then that change is in it, and what differs from the version before is
 * marked.
 */
export function updatedAfterLastAsk(
  current: Backlog,
  conversation: readonly ChatMessage[],
): boolean {
  const asked = conversation.findLast((message) => message.role === "user");
  return (
    asked !== undefined &&
    current.version > 1 &&
    Date.parse(current.createdAt) >= Date.parse(asked.createdAt)
  );
}
