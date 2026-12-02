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

export type {
  ConnectionStatus,
  KerndClient,
  KerndEndpoint,
  MethodMap,
  MethodName,
};
