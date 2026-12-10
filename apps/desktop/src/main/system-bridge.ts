import { createKerndClient, type KerndClient } from "client";
import type { KerndEndpoint } from "../shared/kern-api";
import type { ActivitySnapshot, SystemPresence } from "./system-presence";

/**
 * Keeps a daemon connection for notifications and the menu bar after the
 * window closes. F-12b is not involved: this only listens.
 */
export function bindSystemPresence(
  presence: SystemPresence,
  endpoint: () => KerndEndpoint | null,
  webSocket: typeof WebSocket,
): {
  start(): void;
  close(): Promise<void>;
  activity(): Promise<ActivitySnapshot | null>;
} {
  let client: KerndClient | null = null;
  return {
    activity() {
      return client === null
        ? Promise.resolve(null)
        : querySystemActivity(client);
    },
    start() {
      if (client !== null) {
        return;
      }
      client = createKerndClient({
        endpoint: () => Promise.resolve(endpoint()),
        WebSocketImpl: webSocket,
        maxAttemptsBeforeDown: 2,
        requestTimeoutMs: 8_000,
      });
      client.subscribe("system");
      client.on("task.created", (params) => {
        const task = params.task;
        if (!task?.id || !task.featureId) {
          return;
        }
        presence.noteTaskCreated({
          id: task.id,
          featureId: task.featureId,
          workspaceId: "",
          title: task.title,
          blocked: task.kind === "technical_block",
        });
      });
      client.on("system.feature_finished", (params) => {
        const feature = params.feature;
        if (!params.eventId || !feature?.id || !feature.workspaceId) {
          return;
        }
        presence.noteFeatureFinished({
          eventId: params.eventId,
          feature: {
            id: feature.id,
            workspaceId: feature.workspaceId,
            title: feature.title ?? "",
          },
        });
      });
      client.on("system.activity_changed", () => {
        void presence.refresh();
      });
      client.start();
    },
    close() {
      const current = client;
      client = null;
      return current?.close() ?? Promise.resolve();
    },
  };
}

export async function querySystemActivity(
  client: KerndClient,
): Promise<ActivitySnapshot | null> {
  try {
    const result = await client.request("system.activity", {});
    return result;
  } catch {
    return null;
  }
}
