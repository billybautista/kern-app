import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import {
  type BriefVersion,
  ErrorCode,
  type FeatureDetail,
  type FeatureStatus,
  type FeatureSummary,
  type FeatureTaskInfo,
  type HumanTaskItem,
  PROTOCOL_VERSION,
  type WorkSlotInfo,
  type WorkspaceDetail,
} from "protocol-ts";
import { type RawData, type WebSocket, WebSocketServer } from "ws";

export interface RecordedDoubleRequest {
  method: string;
  params: unknown;
}

export interface FollowDoubleHandle {
  wsUrl: string;
  controlUrl: string;
  token: string;
  stop: () => Promise<void>;
}

const NOW = "2026-01-01T00:00:00.000Z";
const FEATURE_ID = "feat-1";

const WORKSPACE: WorkspaceDetail = {
  id: "ws-1",
  name: "Proyecto Demo",
  rootPath: "/tmp/demo",
  repositories: [
    {
      id: "repo-1",
      workspaceId: "ws-1",
      name: "app",
      path: "/tmp/app",
      stack: "node",
      packageManager: "pnpm",
      commands: {},
      port: null,
      envFiles: [],
      createdAt: NOW,
      updatedAt: NOW,
    },
  ],
  createdAt: NOW,
  updatedAt: NOW,
};

const BRIEF_VERSION: BriefVersion = {
  version: 1,
  createdAt: NOW,
  approvedAt: NOW,
  brief: {
    affectedRepos: [
      { repo: "app", reason: "Contiene la UI", changes: ["a.ts"] },
    ],
    summary: "Agrega la búsqueda.",
    useCases: [],
    acceptanceCriteria: [],
    questions: [],
    suggestedTemplate: "investigar",
  },
};

const STEP_IDS = ["setter", "plan", "dev", "review"] as const;

function sendJson(res: ServerResponse, status: number, payload: unknown): void {
  res.writeHead(status, {
    "content-type": "application/json",
    "access-control-allow-origin": "*",
  });
  res.end(JSON.stringify(payload));
}

async function readJsonBody(req: IncomingMessage): Promise<unknown> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)));
  }
  const text = Buffer.concat(chunks).toString("utf8").trim();
  return text.length > 0 ? JSON.parse(text) : {};
}

/**
 * A kernd stand-in with one running feature. Tests drive it over HTTP
 * (`/__control/*`) and read what the app sent from `/__control/requests`.
 */
export async function startFollowDouble(
  token: string,
): Promise<FollowDoubleHandle> {
  let requests: RecordedDoubleRequest[] = [];
  let tasks: HumanTaskItem[] = [];
  let status: FeatureStatus = "running";
  let stepStatus: Record<string, "pending" | "running" | "done"> = {};
  let currentStep = "dev";
  let baseExecutionMs = 0;
  let runningSince: number | null = null;
  let updatedAt = NOW;
  // F-12d: optional, absent from the detail until a test sets them.
  let featureTasks: FeatureTaskInfo[] | undefined;
  let waitingFor: WorkSlotInfo | null | undefined;
  const sockets = new Set<WebSocket>();

  function reset(): void {
    requests = [];
    tasks = [];
    status = "running";
    stepStatus = {
      setter: "done",
      plan: "done",
      dev: "running",
      review: "pending",
    };
    currentStep = "dev";
    baseExecutionMs = 10_000;
    runningSince = Date.now();
    updatedAt = NOW;
    featureTasks = undefined;
    waitingFor = undefined;
  }
  reset();

  function executionMs(): number {
    return (
      baseExecutionMs + (runningSince === null ? 0 : Date.now() - runningSince)
    );
  }

  /** Mirrors the engine clock: only `running` counts. */
  function setStatus(next: FeatureStatus): void {
    if (runningSince !== null) {
      baseExecutionMs += Date.now() - runningSince;
      runningSince = null;
    }
    if (next === "running") {
      runningSince = Date.now();
    }
    status = next;
    updatedAt = new Date().toISOString();
  }

  function detail(): FeatureDetail {
    return {
      id: FEATURE_ID,
      workspaceId: WORKSPACE.id,
      readableId: "F-1",
      title: "Buscador",
      status,
      currentStep,
      createdAt: NOW,
      updatedAt,
      description: "Agregar búsqueda",
      attachments: [],
      workflow: { name: "Investigar", description: "Flujo", steps: [] },
      steps: STEP_IDS.map((id) => ({
        id,
        kind: "agent" as const,
        label: id,
        status: stepStatus[id] ?? "pending",
        cycle: 1,
      })),
      worktrees: [],
      deliveries: [],
      durations: {
        executionMs: executionMs(),
        elapsedMs: executionMs(),
        totalMs: executionMs(),
      },
      briefVersion: 1,
      briefApprovedVersion: 1,
      deliveryRevision: 1,
      ...(featureTasks === undefined ? {} : { tasks: featureTasks }),
      ...(waitingFor === undefined ? {} : { waitingFor }),
    };
  }

  function summary(): FeatureSummary {
    const { id, workspaceId, readableId, title, createdAt } = detail();
    return {
      id,
      workspaceId,
      readableId,
      title,
      status,
      currentStep,
      createdAt,
      updatedAt,
    };
  }

  function broadcast(method: string, params: unknown): void {
    const frame = JSON.stringify({ jsonrpc: "2.0", method, params });
    for (const socket of sockets) {
      if (socket.readyState === socket.OPEN) {
        socket.send(frame);
      }
    }
  }

  function announceFeature(): void {
    broadcast("feature.updated", { feature: summary() });
    broadcast("system.activity_changed", {});
  }

  function requireTask(id: string): HumanTaskItem {
    const task = tasks.find((item) => item.id === id);
    if (task === undefined) {
      throw { code: ErrorCode.NotFound, message: "missing task" };
    }
    return task;
  }

  function resolveTask(
    id: string,
    response: HumanTaskItem["response"],
  ): HumanTaskItem {
    const task = requireTask(id);
    const resolved: HumanTaskItem = {
      ...task,
      status: "resolved",
      response,
      resolvedAt: new Date().toISOString(),
    };
    tasks = tasks.map((item) => (item.id === id ? resolved : item));
    if (
      !tasks.some((item) => item.status === "pending") &&
      status === "waiting_for_user"
    ) {
      setStatus("running");
    }
    broadcast("task.resolved", {
      task: resolved,
      featureStatus: status,
      remainingPendingTasks: tasks.filter((item) => item.status === "pending")
        .length,
    });
    announceFeature();
    return resolved;
  }

  function handleRpc(method: string, params: Record<string, unknown>): unknown {
    requests.push({ method, params });
    switch (method) {
      case "handshake":
        return {
          protocolVersion: PROTOCOL_VERSION,
          serverVersion: "0.1.0-double",
        };
      case "system.info":
        return {
          version: "0.1.0-double",
          protocolVersion: PROTOCOL_VERSION,
          dataDir: "/tmp/kern-double",
          logsDir: "/tmp/kern-double/logs",
        };
      case "subscribe":
      case "unsubscribe":
        return { ok: true };
      case "providers.list":
      case "providers.refresh":
        return { providers: [] };
      case "workspace.list":
        return {
          workspaces: [
            {
              id: WORKSPACE.id,
              name: WORKSPACE.name,
              rootPath: WORKSPACE.rootPath ?? null,
              repositoryCount: 1,
              createdAt: NOW,
              updatedAt: NOW,
            },
          ],
        };
      case "workspace.get":
        return WORKSPACE;
      case "chat.list":
        return { chats: [] };
      case "terminal.list":
        return { sessions: [] };
      case "settings.get":
        return { roles: {} };
      case "feature.list":
        return { features: [summary()] };
      case "feature.get":
        return detail();
      case "feature.brief_versions":
        return { versions: [BRIEF_VERSION] };
      case "workflow.templates":
        return { templates: [] };
      case "inbox.list":
        return { tasks: tasks.filter((task) => task.status === "pending") };
      case "task.respond": {
        const resolved = resolveTask(String(params.id ?? ""), {
          selectedOption:
            typeof params.selectedOption === "string"
              ? params.selectedOption
              : null,
          text: typeof params.text === "string" ? params.text : null,
          data: params.data ?? null,
        });
        return {
          task: resolved,
          featureStatus: status,
          remainingPendingTasks: tasks.filter(
            (item) => item.status === "pending",
          ).length,
        };
      }
      case "feature.pause":
        setStatus("paused");
        announceFeature();
        return detail();
      case "feature.resume":
        setStatus(
          tasks.some((task) => task.status === "pending")
            ? "waiting_for_user"
            : "running",
        );
        announceFeature();
        return detail();
      case "feature.cancel":
        setStatus("cancelled");
        announceFeature();
        return detail();
      default:
        throw {
          code: ErrorCode.MethodNotFound,
          message: `Unhandled method ${method}`,
        };
    }
  }

  const server: Server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    if (req.method === "GET" && url.pathname === "/health") {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "GET" && url.pathname === "/__control/requests") {
      sendJson(res, 200, { requests });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/reset") {
      reset();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/advance") {
      const running = STEP_IDS.find((id) => stepStatus[id] === "running");
      if (running !== undefined) {
        stepStatus[running] = "done";
        broadcast("feature.event", {
          featureId: FEATURE_ID,
          kind: "step_finished",
          payload: { stepId: running },
        });
        const next = STEP_IDS[STEP_IDS.indexOf(running) + 1];
        if (next !== undefined) {
          stepStatus[next] = "running";
          currentStep = next;
          broadcast("feature.event", {
            featureId: FEATURE_ID,
            kind: "step_started",
            payload: { stepId: next },
          });
        }
        updatedAt = new Date().toISOString();
        announceFeature();
      }
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/task") {
      const body = (await readJsonBody(req)) as Partial<HumanTaskItem>;
      const task: HumanTaskItem = {
        id: body.id ?? "task-1",
        featureId: FEATURE_ID,
        step: body.step ?? "dev",
        kind: body.kind ?? "question",
        title: body.title ?? "Pregunta",
        instructionsMd: body.instructionsMd ?? "",
        options: body.options ?? [],
        expectedResponse: body.expectedResponse ?? "",
        status: "pending",
        createdAt: new Date().toISOString(),
      };
      tasks = [...tasks, task];
      setStatus("waiting_for_user");
      broadcast("task.created", { task });
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/tasks") {
      const body = (await readJsonBody(req)) as {
        tasks?: Array<Partial<FeatureTaskInfo>>;
      };
      featureTasks = (body.tasks ?? []).map((item, index) => ({
        id: item.id ?? `t${index + 1}`,
        stepId: item.stepId ?? "dev",
        repoId: item.repoId ?? "repo-1",
        title: item.title ?? `Task ${index + 1}`,
        size: item.size ?? "normal",
        status: item.status ?? "pending",
      }));
      updatedAt = new Date().toISOString();
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/task-status") {
      const body = (await readJsonBody(req)) as {
        id?: string;
        repoId?: string;
        status?: FeatureTaskInfo["status"];
      };
      featureTasks = (featureTasks ?? []).map((item) =>
        item.id === body.id && item.repoId === (body.repoId ?? item.repoId)
          ? { ...item, status: body.status ?? item.status }
          : item,
      );
      updatedAt = new Date().toISOString();
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/waiting") {
      const body = (await readJsonBody(req)) as {
        waitingFor?: WorkSlotInfo | null;
      };
      waitingFor = body.waitingFor ?? null;
      updatedAt = new Date().toISOString();
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/drop-ws") {
      for (const socket of sockets) {
        socket.close(1011, "simulated drop");
      }
      sendJson(res, 200, { ok: true });
      return;
    }
    sendJson(res, 404, { error: "not found" });
  });

  const wss = new WebSocketServer({ server, path: "/ws" });
  wss.on("connection", (socket: WebSocket) => {
    sockets.add(socket);
    socket.on("close", () => {
      sockets.delete(socket);
    });
    socket.on("message", (raw: RawData) => {
      let frame: { id?: number | string; method?: string; params?: unknown };
      try {
        frame = JSON.parse(raw.toString("utf8")) as typeof frame;
      } catch {
        return;
      }
      if (frame.id === undefined || typeof frame.method !== "string") {
        return;
      }
      try {
        const result = handleRpc(
          frame.method,
          (frame.params ?? {}) as Record<string, unknown>,
        );
        socket.send(JSON.stringify({ jsonrpc: "2.0", id: frame.id, result }));
      } catch (err) {
        const rpcErr = err as { code?: number; message?: string };
        socket.send(
          JSON.stringify({
            jsonrpc: "2.0",
            id: frame.id,
            error: {
              code: rpcErr.code ?? ErrorCode.InternalError,
              message: rpcErr.message ?? "Internal error",
            },
          }),
        );
      }
    });
  });

  await new Promise<void>((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address() as AddressInfo;
  return {
    wsUrl: `ws://127.0.0.1:${address.port}/ws`,
    controlUrl: `http://127.0.0.1:${address.port}`,
    token,
    stop: async () => {
      for (const socket of sockets) {
        socket.terminate();
      }
      await new Promise<void>((resolve) => wss.close(() => resolve()));
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}
