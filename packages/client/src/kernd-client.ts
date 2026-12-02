import {
  ErrorCode,
  type MethodMap,
  type MethodName,
  type NotificationMap,
  type NotificationName,
  PROTOCOL_VERSION,
  type RequestId,
  type Topic,
} from "protocol-ts";
import {
  ConnectionLostError,
  NotConnectedError,
  ProtocolMismatchError,
  RequestTimeoutError,
  RpcRequestError,
} from "./client-errors";
import {
  computeReconnectDelayMs,
  type ReconnectBackoffConfig,
  resolveBackoffConfig,
} from "./reconnect-backoff";

export type KerndEndpoint = { url: string; token: string };

export type EndpointProvider = () => Promise<KerndEndpoint | null>;

export type ConnectionStatus =
  | "connecting"
  | "connected"
  | "reconnecting"
  | "down";

export interface KerndClientOptions {
  endpoint: EndpointProvider;
  clientInfo?: { name: string; version: string };
  requestTimeoutMs?: number;
  backoff?: Partial<ReconnectBackoffConfig>;
  maxAttemptsBeforeDown?: number;
  WebSocketImpl?: typeof WebSocket;
}

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

type NotificationHandler = (params: unknown) => void;

function buildWsUrl(endpoint: KerndEndpoint): string {
  const separator = endpoint.url.includes("?") ? "&" : "?";
  return `${endpoint.url}${separator}token=${encodeURIComponent(endpoint.token)}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

export interface KerndClient {
  start(): void;
  close(): Promise<void>;
  getStatus(): ConnectionStatus;
  onStatus(listener: (status: ConnectionStatus) => void): () => void;
  getServerVersion(): string | null;
  request<M extends MethodName>(
    method: M,
    params: MethodMap[M]["params"],
  ): Promise<MethodMap[M]["result"]>;
  subscribe(topic: Topic): () => void;
  on<N extends NotificationName>(
    name: N,
    handler: (params: NotificationMap[N]) => void,
  ): () => void;
  reconnectNow(): void;
}

export function createKerndClient(options: KerndClientOptions): KerndClient {
  const requestTimeoutMs = options.requestTimeoutMs ?? 30_000;
  const backoff = resolveBackoffConfig(options.backoff);
  const maxAttemptsBeforeDown = options.maxAttemptsBeforeDown ?? 5;
  const WebSocketImpl = options.WebSocketImpl ?? WebSocket;

  let status: ConnectionStatus = "down";
  const statusListeners = new Set<(s: ConnectionStatus) => void>();
  let serverVersion: string | null = null;

  let started = false;
  let closing = false;
  let protocolBlocked = false;
  let connectAttempt = 0;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let ws: WebSocket | null = null;
  let connectInFlight = false;
  let connectGeneration = 0;

  const pending = new Map<RequestId, PendingRequest>();
  let nextId = 1;

  const activeTopics = new Set<Topic>();
  const notificationHandlers = new Map<
    NotificationName,
    Set<NotificationHandler>
  >();

  function setStatus(next: ConnectionStatus): void {
    if (status === next) {
      return;
    }
    status = next;
    for (const listener of statusListeners) {
      listener(next);
    }
  }

  function clearReconnectTimer(): void {
    if (reconnectTimer !== undefined) {
      clearTimeout(reconnectTimer);
      reconnectTimer = undefined;
    }
  }

  function rejectAllPending(error: Error): void {
    for (const [id, entry] of pending) {
      clearTimeout(entry.timer);
      entry.reject(error);
      pending.delete(id);
    }
  }

  function scheduleReconnect(delayMs: number): void {
    if (closing || protocolBlocked) {
      return;
    }
    clearReconnectTimer();
    reconnectTimer = setTimeout(() => {
      reconnectTimer = undefined;
      void attemptConnect();
    }, delayMs);
  }

  function handleDisconnect(): void {
    ws = null;
    connectInFlight = false;
    rejectAllPending(new ConnectionLostError());
    if (closing || protocolBlocked) {
      return;
    }
    connectAttempt += 1;
    if (connectAttempt >= maxAttemptsBeforeDown) {
      setStatus("down");
    } else {
      setStatus("reconnecting");
    }
    const delay = computeReconnectDelayMs(connectAttempt, backoff);
    scheduleReconnect(delay);
  }

  function topicForNotification(method: string): Topic | null {
    if (method === "system.log") {
      return "system";
    }
    return null;
  }

  function dispatchNotification(method: string, params: unknown): void {
    const topic = topicForNotification(method);
    if (topic !== null && !activeTopics.has(topic)) {
      return;
    }
    const handlers = notificationHandlers.get(method as NotificationName);
    if (handlers === undefined || handlers.size === 0) {
      return;
    }
    for (const handler of handlers) {
      handler(params);
    }
  }

  function handleMessage(raw: string): void {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    if (!isRecord(parsed)) {
      return;
    }

    if ("method" in parsed && typeof parsed.method === "string") {
      if (!("id" in parsed) || parsed.id === undefined) {
        dispatchNotification(parsed.method, parsed.params);
      }
      return;
    }

    const id = parsed.id;
    if (id === undefined || id === null) {
      return;
    }

    const entry = pending.get(id as RequestId);
    if (entry === undefined) {
      return;
    }

    clearTimeout(entry.timer);
    pending.delete(id as RequestId);

    if ("error" in parsed && isRecord(parsed.error)) {
      const code = Number(parsed.error.code);
      const message =
        typeof parsed.error.message === "string"
          ? parsed.error.message
          : "RPC error";
      entry.reject(new RpcRequestError(code, message, parsed.error.data));
      return;
    }

    if ("result" in parsed) {
      entry.resolve(parsed.result);
    }
  }

  async function resubscribeTopics(): Promise<void> {
    for (const topic of activeTopics) {
      try {
        await requestInternal("subscribe", { topic });
      } catch {
        // ignore; connection may drop again
      }
    }
  }

  function sendFrame(method: string, params: unknown, id: RequestId): void {
    if (ws === null || ws.readyState !== WebSocketImpl.OPEN) {
      return;
    }
    ws.send(
      JSON.stringify({
        jsonrpc: "2.0",
        id,
        method,
        params,
      }),
    );
  }

  function requestInternal(method: string, params: unknown): Promise<unknown> {
    if (ws === null || ws.readyState !== WebSocketImpl.OPEN) {
      return Promise.reject(new NotConnectedError());
    }
    if (status !== "connected" && method !== "handshake") {
      return Promise.reject(new NotConnectedError());
    }

    const id = nextId;
    nextId += 1;

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new RequestTimeoutError());
      }, requestTimeoutMs);

      pending.set(id, { resolve, reject, timer });
      sendFrame(method, params, id);
    });
  }

  async function performHandshake(): Promise<void> {
    const params = {
      protocolVersion: PROTOCOL_VERSION,
      client: options.clientInfo ?? null,
    };
    try {
      const result = (await requestInternal("handshake", params)) as {
        serverVersion?: string;
      };
      if (typeof result.serverVersion === "string") {
        serverVersion = result.serverVersion;
      }
    } catch (error) {
      if (error instanceof RpcRequestError) {
        if (error.code === ErrorCode.ProtocolVersionMismatch) {
          protocolBlocked = true;
          setStatus("down");
          rejectAllPending(new ProtocolMismatchError());
          ws?.close();
          ws = null;
          throw new ProtocolMismatchError();
        }
      }
      throw error;
    }
  }

  // A stale attempt only bails out. Whoever invalidated it (reconnectNow)
  // already started the replacement attempt and owns connectInFlight.
  function abortStaleConnectAttempt(generation: number): boolean {
    return generation !== connectGeneration;
  }

  function replaceActiveSocket(socket: WebSocket): void {
    const previous = ws;
    ws = socket;
    if (previous !== null && previous !== socket) {
      previous.close();
    }
  }

  async function attemptConnect(): Promise<void> {
    if (closing || protocolBlocked || connectInFlight) {
      return;
    }
    connectInFlight = true;
    const generation = ++connectGeneration;

    const isFirst =
      connectAttempt === 0 && (status === "down" || status === "connecting");
    setStatus(isFirst ? "connecting" : "reconnecting");

    let endpoint: KerndEndpoint | null;
    try {
      endpoint = await options.endpoint();
    } catch {
      endpoint = null;
    }

    if (abortStaleConnectAttempt(generation)) {
      return;
    }

    if (endpoint === null) {
      connectInFlight = false;
      connectAttempt += 1;
      if (connectAttempt >= maxAttemptsBeforeDown) {
        setStatus("down");
      } else {
        setStatus("reconnecting");
      }
      scheduleReconnect(backoff.maxMs);
      return;
    }

    const url = buildWsUrl(endpoint);
    const socket = new WebSocketImpl(url);

    if (abortStaleConnectAttempt(generation)) {
      socket.close();
      return;
    }

    replaceActiveSocket(socket);

    socket.addEventListener("open", () => {
      if (abortStaleConnectAttempt(generation)) {
        socket.close();
        return;
      }
      if (ws !== socket) {
        socket.close();
        return;
      }
      void (async () => {
        try {
          await performHandshake();
          if (abortStaleConnectAttempt(generation)) {
            socket.close();
            return;
          }
          if (ws !== socket) {
            socket.close();
            return;
          }
          setStatus("connected");
          connectAttempt = 0;
          connectInFlight = false;
          void resubscribeTopics();
        } catch {
          if (generation !== connectGeneration) {
            socket.close();
            return;
          }
          connectInFlight = false;
          if (!protocolBlocked) {
            socket.close();
          }
        }
      })();
    });

    socket.addEventListener("message", (event) => {
      if (generation !== connectGeneration || ws !== socket) {
        return;
      }
      if (typeof event.data === "string") {
        handleMessage(event.data);
      }
    });

    socket.addEventListener("close", () => {
      if (generation !== connectGeneration) {
        return;
      }
      if (ws !== socket && ws !== null) {
        return;
      }
      ws = null;
      handleDisconnect();
    });

    socket.addEventListener("error", () => {
      // close event drives reconnect
    });
  }

  return {
    start() {
      if (started) {
        return;
      }
      started = true;
      closing = false;
      protocolBlocked = false;
      connectAttempt = 0;
      void attemptConnect();
    },

    async close() {
      closing = true;
      clearReconnectTimer();
      protocolBlocked = false;
      rejectAllPending(new ConnectionLostError());
      if (ws !== null) {
        const socket = ws;
        ws = null;
        socket.close();
      }
      setStatus("down");
    },

    getStatus() {
      return status;
    },

    onStatus(listener) {
      statusListeners.add(listener);
      return () => {
        statusListeners.delete(listener);
      };
    },

    getServerVersion() {
      return serverVersion;
    },

    async request<M extends MethodName>(
      method: M,
      params: MethodMap[M]["params"],
    ): Promise<MethodMap[M]["result"]> {
      if (status !== "connected") {
        throw new NotConnectedError();
      }
      if (method === "handshake") {
        throw new RpcRequestError(
          ErrorCode.InvalidRequest,
          "handshake is internal",
        );
      }
      const result = await requestInternal(method, params);
      return result as MethodMap[M]["result"];
    },

    subscribe(topic) {
      activeTopics.add(topic);
      if (status === "connected") {
        void requestInternal("subscribe", { topic }).catch(() => {
          // connection may be flaky
        });
      }
      return () => {
        activeTopics.delete(topic);
        if (status === "connected") {
          void requestInternal("unsubscribe", { topic }).catch(() => {});
        }
      };
    },

    on(name, handler) {
      let set = notificationHandlers.get(name);
      if (set === undefined) {
        set = new Set();
        notificationHandlers.set(name, set);
      }
      const wrapped: NotificationHandler = (params) => {
        handler(params as NotificationMap[typeof name]);
      };
      set.add(wrapped);
      return () => {
        set?.delete(wrapped);
      };
    },

    reconnectNow() {
      if (closing || protocolBlocked) {
        return;
      }
      clearReconnectTimer();
      // Invalidate the current socket and any in-flight attempt: their late
      // open/message/close events are ignored by the generation check, so
      // this call is the one that starts the replacement attempt.
      connectGeneration += 1;
      connectInFlight = false;
      if (ws !== null) {
        const socket = ws;
        ws = null;
        socket.close();
      }
      rejectAllPending(new ConnectionLostError());
      connectAttempt = 0;
      void attemptConnect();
    },
  };
}
