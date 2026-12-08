import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import {
  type Brief,
  type BriefVersion,
  ErrorCode,
  type FeatureDetail,
  type FeatureSummary,
  type HumanTaskItem,
  PROTOCOL_VERSION,
  type ProviderInfo,
  type RoleSetting,
  type WorkflowTemplateInfo,
  type WorkspaceDetail,
  type WorkspaceSummary,
} from "protocol-ts";
import { type RawData, type WebSocket, WebSocketServer } from "ws";

export type DoubleScenario = "setter" | "stream" | "editor";

export interface RecordedDoubleRequest {
  method: string;
  params: unknown;
}

export interface WsDoubleHandle {
  wsUrl: string;
  controlUrl: string;
  token: string;
  stop: () => Promise<void>;
}

const NOW = "2026-01-01T00:00:00.000Z";

const INVESTIGAR_YAML = `name: Investigar
description: "Flujo de solo lectura para analizar una pregunta."
repos: setter
agents:
  - id: setter
    name: Setter
    provider: claude
    permissions: read
    responsibility: "Delimitar la pregunta."
    rules:
      - "Operar en modo solo lectura."
    deliverable: brief
  - id: researcher
    name: Investigador
    provider: claude
    permissions: read
    responsibility: "Inspeccionar el código."
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: researcher
    agent: researcher
`;

function makeWorkspace(names: readonly string[]): WorkspaceDetail {
  return {
    id: "ws-1",
    name: "Proyecto Demo",
    rootPath: "/tmp/demo",
    repositories: names.map((name, index) => ({
      id: `repo-${index + 1}`,
      workspaceId: "ws-1",
      name,
      path: `/tmp/${name}`,
      stack: "node" as const,
      packageManager: "pnpm" as const,
      commands: {},
      port: null,
      envFiles: [],
      createdAt: NOW,
      updatedAt: NOW,
    })),
    createdAt: NOW,
    updatedAt: NOW,
  };
}

function workspaceSummary(detail: WorkspaceDetail): WorkspaceSummary {
  return {
    id: detail.id,
    name: detail.name,
    rootPath: detail.rootPath ?? null,
    repositoryCount: detail.repositories.length,
    createdAt: detail.createdAt,
    updatedAt: detail.updatedAt,
  };
}

function makeProvider(
  id: string,
  name: string,
  installed: boolean,
  models: ProviderInfo["models"],
): ProviderInfo {
  return {
    id,
    name,
    installed,
    version: installed ? "1.0.0" : null,
    authenticated: installed ? "authenticated" : "unauthenticated",
    statusNote: null,
    capabilities: {
      liveSession: true,
      resume: true,
      structuredOutput: true,
      steer: true,
      interrupt: true,
      interactivePermissions: true,
      tokenUsage: true,
      cost: false,
    },
    models,
    checkedAt: NOW,
  };
}

function makeBrief(overrides: Partial<Brief> = {}): Brief {
  return {
    affectedRepos: [
      {
        repo: "app",
        reason: "Contiene el renderer",
        changes: ["Composer.tsx"],
      },
      {
        repo: "web",
        reason: "Comparte el cliente",
        changes: ["client.ts"],
      },
    ],
    summary: "El usuario crea una feature desde Builder.",
    useCases: [
      {
        title: "Crear feature",
        description: "El usuario envía el composer.",
        edgeCase: false,
      },
      {
        title: "Conexión caída",
        description: "No se reintenta la creación.",
        edgeCase: true,
      },
    ],
    acceptanceCriteria: [
      {
        id: "AC-1",
        statement: "Enviar crea una sola feature.",
        verification: "unit",
      },
    ],
    questions: [],
    suggestedTemplate: "investigar",
    ...overrides,
  };
}

function makeVersion(version: number, brief: Brief): BriefVersion {
  return {
    version,
    brief,
    createdAt: NOW,
    approvedAt: null,
  };
}

function makeQuestionTask(featureId: string): HumanTaskItem {
  return {
    id: `task-q-${featureId}`,
    featureId,
    step: "brief_questions",
    kind: "question",
    title: "Pregunta",
    instructionsMd: "Respondé",
    options: [],
    expectedResponse: "text",
    status: "pending",
    createdAt: NOW,
  };
}

interface StoredFeature {
  detail: FeatureDetail;
  versions: BriefVersion[];
  tasks: HumanTaskItem[];
}

function featureSummary(detail: FeatureDetail): FeatureSummary {
  return {
    id: detail.id,
    workspaceId: detail.workspaceId,
    readableId: detail.readableId,
    title: detail.title,
    status: detail.status,
    ...(detail.currentStep !== undefined
      ? { currentStep: detail.currentStep }
      : {}),
    createdAt: detail.createdAt,
    updatedAt: detail.updatedAt,
  };
}

async function readJsonBody(req: IncomingMessage): Promise<unknown> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)));
  }
  const text = Buffer.concat(chunks).toString("utf8").trim();
  return text.length > 0 ? JSON.parse(text) : {};
}

function sendJson(res: ServerResponse, status: number, payload: unknown): void {
  res.writeHead(status, {
    "content-type": "application/json",
    "access-control-allow-origin": "*",
  });
  res.end(JSON.stringify(payload));
}

export async function startWsDouble(token: string): Promise<WsDoubleHandle> {
  let scenario: DoubleScenario = "setter";
  let workspace = makeWorkspace(["app", "web"]);
  let providers: ProviderInfo[] = [];
  let roleSettings: Record<string, RoleSetting> = {};
  let templates: WorkflowTemplateInfo[] = [];
  let features = new Map<string, StoredFeature>();
  let requests: RecordedDoubleRequest[] = [];
  let featureCounter = 0;
  let pendingBriefEvent: { featureId: string; version: BriefVersion } | null =
    null;
  let pendingBriefWaiters: Array<() => void> = [];
  const sockets = new Set<WebSocket>();

  function resetScenario(next: DoubleScenario): void {
    scenario = next;
    workspace = makeWorkspace(["app", "web"]);
    features = new Map();
    requests = [];
    featureCounter = 0;
    pendingBriefEvent = null;
    pendingBriefWaiters = [];
    roleSettings = {};
    templates = [
      {
        id: "investigar",
        name: "Investigar",
        description: "Flujo de solo lectura para analizar una pregunta.",
        source: "builtin",
        yaml: INVESTIGAR_YAML,
      },
    ];
    if (next === "editor") {
      // Only codex is installed; claude is unavailable so AgentPanel must not
      // silently display Codex for a claude agent in the template.
      providers = [
        makeProvider("codex", "Codex", true, [
          { id: "gpt-fast", name: "GPT Fast", isDefault: true, efforts: [] },
        ]),
        makeProvider("claude", "Claude", false, [
          { id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] },
        ]),
      ];
    } else {
      providers = [
        makeProvider("claude", "Claude", true, [
          { id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] },
        ]),
        makeProvider("codex", "Codex", true, [
          { id: "gpt-fast", name: "GPT Fast", isDefault: true, efforts: [] },
        ]),
      ];
    }
  }

  resetScenario("setter");

  function broadcast(method: string, params: unknown): void {
    const frame = JSON.stringify({ jsonrpc: "2.0", method, params });
    for (const socket of sockets) {
      if (socket.readyState === socket.OPEN) {
        socket.send(frame);
      }
    }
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
        return { providers };
      case "workspace.list":
        return { workspaces: [workspaceSummary(workspace)] };
      case "workspace.get":
        return workspace;
      case "chat.list":
        return { chats: [] };
      case "terminal.list":
        return { sessions: [] };
      case "settings.get":
        return { roles: roleSettings };
      case "workflow.templates": {
        const repoId =
          typeof params.repoId === "string" ? params.repoId : undefined;
        return {
          templates:
            repoId === undefined
              ? templates
              : templates.filter(
                  (tpl) => tpl.source === "builtin" || tpl.repoId === repoId,
                ),
        };
      }
      case "workflow.validate": {
        const yaml = String(params.yaml ?? "");
        if (yaml.includes("max_cycles: 0")) {
          return {
            valid: false,
            errors: [
              {
                code: "invalid",
                field: "steps",
                line: 1,
                column: 1,
                message: "ciclo inválido",
              },
            ],
          };
        }
        return {
          valid: true,
          errors: [],
          summary: {
            name: "Investigar",
            description: "Flujo de solo lectura",
            steps: [],
          },
        };
      }
      case "project.list":
        return {
          projects: [
            {
              id: "project-general",
              workspaceId: workspace.id,
              name: "General",
              goal: null,
              isGeneral: true,
              repoIds: workspace.repositories.map((repo) => repo.id),
              createdAt: NOW,
              updatedAt: NOW,
            },
          ],
        };
      case "thread.list":
        return {
          threads: [...features.values()].map(({ detail }) => ({
            id: `thread-${detail.id}`,
            projectId: "project-general",
            workspaceId: workspace.id,
            title: detail.title,
            chatId: null,
            features: [featureSummary(detail)],
            archived: false,
            createdAt: detail.createdAt,
            updatedAt: detail.updatedAt,
          })),
        };
      case "feature.list":
        return {
          features: [...features.values()].map((item) =>
            featureSummary(item.detail),
          ),
        };
      case "feature.create": {
        featureCounter += 1;
        const id = `feat-${featureCounter}`;
        const title = String(params.title ?? "Feature");
        const description = String(params.description ?? "");
        const baseDetail: FeatureDetail = {
          id,
          workspaceId: workspace.id,
          readableId: `F-${featureCounter}`,
          title,
          status: scenario === "editor" ? "waiting_for_user" : "running",
          currentStep: scenario === "editor" ? "workflow" : "setter",
          createdAt: NOW,
          updatedAt: NOW,
          description,
          attachments: Array.isArray(params.attachments)
            ? (params.attachments as FeatureDetail["attachments"])
            : [],
          workflow: null,
          steps: [],
          worktrees: [],
          deliveries: [],
          durations: { executionMs: 0, elapsedMs: 0, totalMs: 0 },
          briefVersion: scenario === "stream" ? null : 1,
          briefApprovedVersion: scenario === "editor" ? 1 : null,
        };
        const initialVersions: BriefVersion[] =
          scenario === "stream"
            ? []
            : scenario === "setter"
              ? [
                  makeVersion(
                    1,
                    makeBrief({
                      questions: [
                        {
                          id: "q1",
                          question: "¿Alcanza un repo?",
                          why: "Define el alcance.",
                        },
                      ],
                    }),
                  ),
                ]
              : [
                  {
                    ...makeVersion(1, makeBrief()),
                    approvedAt: NOW,
                  },
                ];
        const initialTasks =
          scenario === "setter" ? [makeQuestionTask(id)] : [];
        features.set(id, {
          detail: baseDetail,
          versions: initialVersions,
          tasks: initialTasks,
        });
        return baseDetail;
      }
      case "feature.get": {
        const featureId = String(params.featureId ?? "");
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        return entry.detail;
      }
      case "feature.brief_versions": {
        const featureId = String(params.featureId ?? "");
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        return { versions: entry.versions };
      }
      case "inbox.list": {
        const featureId =
          typeof params.featureId === "string" ? params.featureId : undefined;
        const all = [...features.values()].flatMap((entry) => entry.tasks);
        return {
          tasks:
            featureId === undefined
              ? all
              : all.filter((task) => task.featureId === featureId),
        };
      }
      case "task.respond": {
        const taskId = String(params.id ?? "");
        for (const entry of features.values()) {
          const task = entry.tasks.find((item) => item.id === taskId);
          if (task !== undefined) {
            const resolved: HumanTaskItem = {
              ...task,
              status: "resolved",
              resolvedAt: NOW,
            };
            entry.tasks = entry.tasks.map((item) =>
              item.id === taskId ? resolved : item,
            );
            const nextVersionNumber = (entry.versions.at(-1)?.version ?? 0) + 1;
            const revised = makeVersion(
              nextVersionNumber,
              makeBrief({
                summary: "El usuario revisa el brief antes de aprobar.",
                questions: [],
              }),
            );
            entry.versions = [...entry.versions, revised];
            entry.detail = {
              ...entry.detail,
              status: "waiting_for_user",
              briefVersion: nextVersionNumber,
            };
            setTimeout(() => {
              broadcast("feature.event", {
                featureId: entry.detail.id,
                kind: "brief_version",
                payload: revised,
              });
              broadcast("task.resolved", {
                task: resolved,
                featureStatus: "waiting_for_user",
                remainingPendingTasks: 0,
              });
            }, 30);
            return {
              task: resolved,
              featureStatus: "waiting_for_user",
              remainingPendingTasks: 0,
            };
          }
        }
        throw { code: ErrorCode.NotFound, message: "missing task" };
      }
      case "feature.brief_message": {
        const featureId = String(params.featureId ?? "");
        const text = String(params.text ?? "");
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        const latest = entry.versions.at(-1);
        const nextVersionNumber = (latest?.version ?? 0) + 1;
        const currentBrief = latest?.brief ?? makeBrief();
        let nextBrief: Brief;
        if (text.startsWith("Selección de repositorios afectados:")) {
          // First toggle narrows to `app`; second toggle (re-adding `web`)
          // intentionally confirms only `app` to exercise mismatch handling.
          const appOnly = currentBrief.affectedRepos.filter(
            (repo) => repo.repo === "app",
          );
          nextBrief = {
            ...currentBrief,
            affectedRepos:
              appOnly.length > 0
                ? appOnly
                : currentBrief.affectedRepos.slice(0, 1),
          };
        } else {
          nextBrief = {
            ...currentBrief,
            summary: "Resumen acotado.",
          };
        }
        const nextVersion = makeVersion(nextVersionNumber, nextBrief);
        if (text.startsWith("Selección de repositorios afectados:")) {
          pendingBriefEvent = { featureId, version: nextVersion };
          const waiters = pendingBriefWaiters;
          pendingBriefWaiters = [];
          for (const wake of waiters) {
            wake();
          }
        } else {
          entry.versions = [...entry.versions, nextVersion];
          entry.detail = {
            ...entry.detail,
            briefVersion: nextVersionNumber,
            status: "waiting_for_user",
          };
          setTimeout(() => {
            broadcast("feature.event", {
              featureId,
              kind: "brief_version",
              payload: nextVersion,
            });
          }, 20);
        }
        return { accepted: true };
      }
      case "feature.brief_approve": {
        const featureId = String(params.featureId ?? "");
        const versionNumber = Number(params.version ?? 0);
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        const latest = entry.versions.at(-1);
        if (latest === undefined || latest.version !== versionNumber) {
          throw {
            code: ErrorCode.BriefVersionStale,
            message: "brief version stale",
          };
        }
        const approved: BriefVersion = { ...latest, approvedAt: NOW };
        entry.versions = entry.versions.map((item) =>
          item.version === versionNumber ? approved : item,
        );
        entry.detail = {
          ...entry.detail,
          briefVersion: versionNumber,
          briefApprovedVersion: versionNumber,
          status: "waiting_for_user",
        };
        return approved;
      }
      case "feature.apply_workflow": {
        const featureId = String(params.featureId ?? "");
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        entry.detail = {
          ...entry.detail,
          workflow: {
            name: "Investigar",
            description: "Flujo aplicado",
            steps: [],
          },
        };
        return entry.detail;
      }
      case "feature.start": {
        const featureId = String(params.featureId ?? "");
        const entry = features.get(featureId);
        if (entry === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing feature" };
        }
        entry.detail = {
          ...entry.detail,
          status: "running",
          currentStep: "researcher",
          steps: [
            {
              id: "setter",
              kind: "agent",
              label: "Setter",
              status: "done",
              cycle: 1,
            },
            {
              id: "brief_approval",
              kind: "approval",
              label: "brief",
              status: "done",
              cycle: 1,
            },
            {
              id: "researcher",
              kind: "agent",
              label: "Investigador",
              status: "running",
              cycle: 1,
            },
          ],
        };
        return entry.detail;
      }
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
      const body = (await readJsonBody(req)) as { scenario?: DoubleScenario };
      resetScenario(body.scenario ?? "setter");
      sendJson(res, 200, { ok: true, scenario });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/emit") {
      const body = (await readJsonBody(req)) as {
        method?: string;
        params?: unknown;
      };
      if (typeof body.method === "string") {
        broadcast(body.method, body.params ?? {});
      }
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/update") {
      const body = (await readJsonBody(req)) as {
        featureId?: string;
        approveBrief?: boolean;
        publishBriefWithQuestion?: boolean;
      };
      const featureId = body.featureId ?? "feat-1";
      const entry = features.get(featureId);
      if (entry === undefined) {
        sendJson(res, 404, { error: "missing feature" });
        return;
      }
      if (body.publishBriefWithQuestion) {
        const v1 = makeVersion(
          1,
          makeBrief({
            questions: [
              {
                id: "q1",
                question: "¿Alcanza un repo?",
                why: "Define el alcance.",
              },
            ],
          }),
        );
        entry.versions = [v1];
        entry.tasks = [makeQuestionTask(featureId)];
        entry.detail = {
          ...entry.detail,
          briefVersion: 1,
          status: "waiting_for_user",
        };
      }
      if (body.approveBrief) {
        const latest = entry.versions.at(-1) ?? makeVersion(1, makeBrief());
        const approved: BriefVersion = {
          ...latest,
          brief: { ...latest.brief, questions: [] },
          approvedAt: NOW,
        };
        entry.versions = [approved];
        entry.tasks = [];
        entry.detail = {
          ...entry.detail,
          briefVersion: approved.version,
          briefApprovedVersion: approved.version,
          status: "waiting_for_user",
        };
      }
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/flush-brief") {
      if (pendingBriefEvent === null) {
        await new Promise<void>((resolve) => {
          const timer = setTimeout(resolve, 10_000);
          pendingBriefWaiters.push(() => {
            clearTimeout(timer);
            resolve();
          });
        });
      }
      if (pendingBriefEvent !== null) {
        const { featureId, version } = pendingBriefEvent;
        pendingBriefEvent = null;
        const entry = features.get(featureId);
        if (entry !== undefined) {
          entry.versions = [...entry.versions, version];
          entry.detail = {
            ...entry.detail,
            briefVersion: version.version,
            status: "waiting_for_user",
          };
          broadcast("feature.event", {
            featureId,
            kind: "brief_version",
            payload: version,
          });
        }
      }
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
  const baseHttp = `http://127.0.0.1:${address.port}`;

  return {
    wsUrl: `ws://127.0.0.1:${address.port}/ws`,
    controlUrl: baseHttp,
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
