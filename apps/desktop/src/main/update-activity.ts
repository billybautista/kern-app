import { createKerndClient, type KerndClient } from "client";
import type { KerndEndpoint } from "../shared/kern-api";

export const DEFAULT_ACTIVITY_TIMEOUT_MS = 8_000;

export type FeatureActivity =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "unknown"; reason: "no-endpoint" | "timeout" | "error" };

async function waitUntilConnected(client: KerndClient): Promise<void> {
  if (client.getStatus() === "connected") {
    return;
  }
  await new Promise<void>((resolve, reject) => {
    const stop = client.onStatus((status) => {
      if (status === "connected") {
        stop();
        resolve();
      } else if (status === "down") {
        stop();
        reject(new Error("down"));
      }
    });
  });
}

async function listActivity(client: KerndClient): Promise<FeatureActivity> {
  try {
    await waitUntilConnected(client);
    const workspaces = await client.request("workspace.list", {});
    let running = false;
    for (const workspace of workspaces.workspaces) {
      const features = await client.request("feature.list", {
        workspaceId: workspace.id,
      });
      if (features.features.some((feature) => feature.status === "running")) {
        running = true;
      }
    }
    return running ? { kind: "running" } : { kind: "idle" };
  } catch {
    return { kind: "unknown", reason: "error" };
  }
}

/**
 * Asks the local daemon about every workspace. One failure, a timeout, or a
 * missing connection is incomplete: the caller must not install.
 */
export async function queryFeatureActivity(options: {
  endpoint: KerndEndpoint | null;
  timeoutMs?: number;
  webSocket?: typeof WebSocket;
}): Promise<FeatureActivity> {
  if (options.endpoint === null) {
    return { kind: "unknown", reason: "no-endpoint" };
  }
  const timeoutMs = options.timeoutMs ?? DEFAULT_ACTIVITY_TIMEOUT_MS;
  const endpoint = options.endpoint;
  const client = createKerndClient({
    endpoint: () => Promise.resolve(endpoint),
    requestTimeoutMs: timeoutMs,
    maxAttemptsBeforeDown: 1,
    backoff: { initialMs: 20, maxMs: 20, factor: 1, jitter: 0 },
    ...(options.webSocket === undefined
      ? {}
      : { WebSocketImpl: options.webSocket }),
  });
  client.start();
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      listActivity(client),
      new Promise<FeatureActivity>((resolve) => {
        timer = setTimeout(() => {
          resolve({ kind: "unknown", reason: "timeout" });
        }, timeoutMs);
      }),
    ]);
  } finally {
    if (timer !== undefined) {
      clearTimeout(timer);
    }
    await client.close();
  }
}
