import { PROTOCOL_VERSION } from "protocol-ts";
import { describe, expect, it } from "vitest";
import { queryFeatureActivity } from "./update-activity";

type Reply =
  | { id: number; result: unknown }
  | { id: number; error: { code: number; message: string } }
  | "close"
  | "ignore";

class ScriptedSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  readyState: number = ScriptedSocket.CONNECTING;
  readonly url: string;
  private readonly listeners = new Map<
    string,
    Set<(event: { data?: string }) => void>
  >();

  constructor(url: string) {
    this.url = url;
    sockets.push(this);
    if (behavior.open) {
      queueMicrotask(() => {
        if (this.readyState === ScriptedSocket.CLOSED) {
          return;
        }
        this.readyState = ScriptedSocket.OPEN;
        this.emit("open");
      });
    }
  }

  addEventListener(
    type: string,
    listener: (event: { data?: string }) => void,
  ): void {
    const current = this.listeners.get(type) ?? new Set();
    current.add(listener);
    this.listeners.set(type, current);
  }

  removeEventListener(
    type: string,
    listener: (event: { data?: string }) => void,
  ): void {
    this.listeners.get(type)?.delete(listener);
  }

  send(data: string): void {
    const message = JSON.parse(data) as {
      id: number;
      method: string;
      params?: { workspaceId?: string };
    };
    sent.push(message);
    const reply = behavior.reply(message);
    if (reply === "ignore") {
      return;
    }
    if (reply === "close") {
      this.readyState = ScriptedSocket.CLOSED;
      this.emit("close");
      return;
    }
    this.emit("message", { data: JSON.stringify(reply) });
  }

  close(): void {
    if (this.readyState === ScriptedSocket.CLOSED) {
      return;
    }
    this.readyState = ScriptedSocket.CLOSED;
    this.emit("close");
  }

  private emit(type: string, event: { data?: string } = {}): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }
}

const sockets: ScriptedSocket[] = [];
const sent: Array<{
  id: number;
  method: string;
  params?: { workspaceId?: string };
}> = [];
let behavior: {
  open: boolean;
  reply: (message: {
    id: number;
    method: string;
    params?: { workspaceId?: string };
  }) => Reply;
} = {
  open: true,
  reply: () => "ignore",
};

function result(id: number, value: unknown): Reply {
  return { id, result: value };
}

function handshake(message: { id: number; method: string }): Reply | null {
  if (message.method !== "handshake") {
    return null;
  }
  return result(message.id, {
    protocolVersion: PROTOCOL_VERSION,
    serverVersion: "test",
  });
}

async function query() {
  return queryFeatureActivity({
    endpoint: { url: "ws://127.0.0.1:9/ws", token: "activity-token" },
    timeoutMs: 200,
    webSocket: ScriptedSocket as unknown as typeof WebSocket,
  });
}

describe("feature activity", () => {
  it("reports running when another workspace has a running feature", async () => {
    sockets.length = 0;
    sent.length = 0;
    behavior = {
      open: true,
      reply(message) {
        const greeted = handshake(message);
        if (greeted !== null) {
          return greeted;
        }
        if (message.method === "workspace.list") {
          return result(message.id, {
            workspaces: [{ id: "visible" }, { id: "other" }],
          });
        }
        if (
          message.method === "feature.list" &&
          message.params?.workspaceId === "visible"
        ) {
          return result(message.id, { features: [{ status: "completed" }] });
        }
        if (
          message.method === "feature.list" &&
          message.params?.workspaceId === "other"
        ) {
          return result(message.id, { features: [{ status: "running" }] });
        }
        return result(message.id, {});
      },
    };
    await expect(query()).resolves.toEqual({ kind: "running" });
    const listed = sent.filter((message) => message.method === "feature.list");
    expect(listed.map((message) => message.params?.workspaceId)).toEqual([
      "visible",
      "other",
    ]);
  });

  it("reports unknown when one workspace query fails", async () => {
    behavior = {
      open: true,
      reply(message) {
        const greeted = handshake(message);
        if (greeted !== null) {
          return greeted;
        }
        if (message.method === "workspace.list") {
          return result(message.id, {
            workspaces: [{ id: "one" }, { id: "two" }],
          });
        }
        if (message.params?.workspaceId === "one") {
          return result(message.id, { features: [{ status: "running" }] });
        }
        return {
          id: message.id,
          error: { code: -32000, message: "unavailable" },
        };
      },
    };
    await expect(query()).resolves.toEqual({
      kind: "unknown",
      reason: "error",
    });
  });

  it("reports unknown when the socket closes mid-query", async () => {
    behavior = {
      open: true,
      reply(message) {
        const greeted = handshake(message);
        if (greeted !== null) {
          return greeted;
        }
        if (message.method === "workspace.list") {
          return "close";
        }
        return "ignore";
      },
    };
    await expect(query()).resolves.toEqual({
      kind: "unknown",
      reason: "error",
    });
  });

  it("reports unknown when the daemon never accepts the socket", async () => {
    behavior = { open: false, reply: () => "ignore" };
    await expect(query()).resolves.toEqual({
      kind: "unknown",
      reason: "timeout",
    });
  });

  it("reports unknown when there is no daemon connection", async () => {
    await expect(
      queryFeatureActivity({ endpoint: null, timeoutMs: 50 }),
    ).resolves.toEqual({ kind: "unknown", reason: "no-endpoint" });
  });
});
