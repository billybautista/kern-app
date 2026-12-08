import {
  type ConnectionStatus,
  createKerndClient,
  type KerndClient,
  type KerndEndpoint,
} from "client";
import type { MethodMap, MethodName } from "protocol-ts";
import type { KerndStatusEvent } from "../../shared/kern-api";

let client: KerndClient | null = null;
let testClient: KerndClient | null = null;

async function resolveEndpoint(): Promise<KerndEndpoint | null> {
  const kern = window.kern;
  if (kern !== undefined) {
    return kern.kernd.getConnection();
  }
  return __KERND_WEB_ENDPOINT__;
}

function createDefaultClient(): KerndClient {
  const instance = createKerndClient({
    clientInfo: {
      name: "kern-app",
      version: __KERN_APP_VERSION__,
    },
    endpoint: resolveEndpoint,
  });

  const kern = window.kern;
  if (kern !== undefined) {
    kern.kernd.onStatus((event: KerndStatusEvent) => {
      if (event.state === "running") {
        instance.reconnectNow();
      }
    });
  }

  return instance;
}

export function getKerndClient(): KerndClient {
  if (testClient !== null) {
    return testClient;
  }
  if (client === null) {
    client = createDefaultClient();
  }
  return client;
}

export function setKerndClientForTests(fake: KerndClient | null): void {
  testClient = fake;
}

export function startKerndConnection(): void {
  getKerndClient().start();
}

export function waitForConnected(
  target: KerndClient,
  options: { timeoutMs?: number; signal?: AbortSignal } = {},
): Promise<boolean> {
  if (target.getStatus() === "connected") {
    return Promise.resolve(true);
  }
  if (options.signal?.aborted) {
    return Promise.resolve(false);
  }
  const timeoutMs = options.timeoutMs ?? 10_000;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (connected: boolean) => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      off();
      options.signal?.removeEventListener("abort", onAbort);
      resolve(connected);
    };
    const onAbort = () => finish(false);
    const timer = setTimeout(() => finish(false), timeoutMs);
    const off = target.onStatus((status) => {
      if (status === "connected") {
        finish(true);
      }
    });
    options.signal?.addEventListener("abort", onAbort, { once: true });
    if (target.getStatus() === "connected") {
      finish(true);
    }
  });
}

export type {
  ConnectionStatus,
  KerndClient,
  KerndEndpoint,
  MethodMap,
  MethodName,
};
