import type { KerndClient } from "client";

interface SubscriptionEntry {
  count: number;
  unsubscribe: () => void;
}

const subscriptionsByClient = new WeakMap<
  KerndClient,
  Map<string, SubscriptionEntry>
>();

const heldReleases = new Map<string, () => void>();

/**
 * Ref-counted subscription helper ensuring at most one `subscribe("chat:<id>")`
 * is active per `(client, chatId)` across concurrent observers (for instance,
 * during the handoff from `chat.create` to `ChatView` mount).
 */
export function acquireChatSubscription(
  client: KerndClient,
  chatId: string,
): () => void {
  let map = subscriptionsByClient.get(client);
  if (map === undefined) {
    map = new Map<string, SubscriptionEntry>();
    subscriptionsByClient.set(client, map);
  }

  let entry = map.get(chatId);
  if (entry === undefined) {
    entry = {
      count: 1,
      unsubscribe: client.subscribe(`chat:${chatId}`),
    };
    map.set(chatId, entry);
  } else {
    entry.count += 1;
  }

  let released = false;
  return () => {
    if (released) {
      return;
    }
    released = true;
    const currentMap = subscriptionsByClient.get(client);
    const currentEntry = currentMap?.get(chatId);
    if (currentEntry === undefined) {
      return;
    }
    currentEntry.count -= 1;
    if (currentEntry.count <= 0) {
      currentMap?.delete(chatId);
      currentEntry.unsubscribe();
    }
  };
}

/**
 * Keeps `chat:<id>` subscribed across the gap between `chat.create` and the
 * view effect that takes ownership of the same chat.
 */
export function holdChatSubscription(
  client: KerndClient,
  chatId: string,
): void {
  const release = acquireChatSubscription(client, chatId);
  const previous = heldReleases.get(chatId);
  if (previous !== undefined) {
    previous();
  }
  heldReleases.set(chatId, release);
}

export function releaseHeldChatSubscription(chatId: string): void {
  const release = heldReleases.get(chatId);
  if (release === undefined) {
    return;
  }
  heldReleases.delete(chatId);
  release();
}
