import type { KerndClient } from "client";
import { subscribeChatsChanged } from "./chat-events";
import { acquireTopic } from "./topic-subscription";

const RELOAD_DELAY_MS = 150;

/**
 * Calls `reload` once per burst of notices that can change the threads or the
 * board of a workspace, and after a reconnection.
 */
export function onWorkChanged(
  client: KerndClient,
  reload: () => void,
): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const schedule = (): void => {
    if (timer !== null) {
      return;
    }
    timer = setTimeout(() => {
      timer = null;
      reload();
    }, RELOAD_DELAY_MS);
  };
  const cleanups = [
    acquireTopic(client, "system"),
    subscribeChatsChanged(schedule),
    client.on("system.activity_changed", schedule),
    client.on("system.feature_finished", schedule),
    client.on("task.created", schedule),
    client.on("task.resolved", schedule),
    client.on("feature.updated", schedule),
    client.on("chat.updated", schedule),
    client.onStatus((status) => {
      if (status === "connected") {
        schedule();
      }
    }),
  ];
  return () => {
    if (timer !== null) {
      clearTimeout(timer);
    }
    for (const cleanup of cleanups) {
      cleanup();
    }
  };
}
