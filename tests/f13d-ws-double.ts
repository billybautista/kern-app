import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import {
  type Backlog,
  type BacklogItem,
  type BoardCard,
  type BriefVersion,
  type ChatMessage,
  type ChatSummary,
  ErrorCode,
  type FeatureDetail,
  type FeatureSizeInfo,
  type FeatureStatus,
  type FeatureSummary,
  type FeatureTaskInfo,
  type HumanTaskItem,
  type LimitWaitInfo,
  PROTOCOL_VERSION,
  type ProjectInfo,
  type ProviderInfo,
  type QueueLimitsResult,
  type RepositoryConfig,
  type ThreadInfo,
  type WorkflowIssue,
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
  agentIdleTimeoutSeconds: 600,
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

const GENERAL: ProjectInfo = {
  id: "project-general",
  workspaceId: WORKSPACE.id,
  name: "General",
  goal: null,
  isGeneral: true,
  repoIds: WORKSPACE.repositories.map((repo) => repo.id),
  createdAt: NOW,
  updatedAt: NOW,
};

const STEP_IDS = ["setter", "plan", "dev", "review"] as const;
const STEP_LABELS: Record<string, string> = {
  setter: "Setter",
  plan: "Planner",
  dev: "Developer",
  review: "Reviewer",
};

function defaultQueueLimits(): QueueLimitsResult {
  return {
    current: { agents: 4, heavy: 2 },
    recommended: { agents: 4, heavy: 2 },
    customized: false,
    max: { agents: 8, heavy: 4 },
  };
}

function taskFromControl(
  item: Partial<FeatureTaskInfo>,
  index: number,
): FeatureTaskInfo {
  return {
    id: item.id ?? `t${index + 1}`,
    stepId: item.stepId ?? "dev",
    repoId: item.repoId ?? "repo-1",
    title: item.title ?? `Task ${index + 1}`,
    size: item.size ?? "normal",
    status: item.status ?? "pending",
    ...(item.provider === undefined ? {} : { provider: item.provider }),
    ...(item.model === undefined ? {} : { model: item.model }),
    ...(item.modelChosen === undefined
      ? {}
      : { modelChosen: item.modelChosen }),
    ...(item.attempts === undefined ? {} : { attempts: item.attempts }),
    ...(item.escalated === undefined ? {} : { escalated: item.escalated }),
  };
}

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
  // F-12e: all opt-in; the answers stay as before until a test sets them.
  let limitWait: LimitWaitInfo | null | undefined;
  let providers: ProviderInfo[] = [];
  let plannedTasks: FeatureTaskInfo[] = [];
  // What each task uses when the user has not chosen: the model of its size.
  const sizeModels = new Map<
    string,
    Pick<FeatureTaskInfo, "provider" | "model">
  >();
  let queueLimits: QueueLimitsResult = defaultQueueLimits();
  // F-18b: projects and the threads the app creates.
  let workspaces: WorkspaceDetail[] = [WORKSPACE];
  let projects: ProjectInfo[] = [GENERAL];
  let created: ThreadInfo[] = [];
  const chats = new Map<string, ChatSummary>();
  const messages = new Map<string, ChatMessage[]>();
  const backlogs = new Map<string, Backlog[]>();
  const sockets = new Set<WebSocket>();
  let templates: unknown[] = [];
  // F-18c: once set, the tasks the app creates have a sized brief to start.
  let taskSize: FeatureSizeInfo | undefined;
  // F-14d: opt-in worktrees with a diff per repo and the files they hold.
  let repoView:
    | {
        diffs: Record<string, unknown[]>;
        files: Record<string, string>;
      }
    | undefined;

  /** The guarantee kernd keeps: nothing is committed without the approval. */
  function workflowIssues(yaml: string): WorkflowIssue[] {
    return yaml.includes("kern: commit") && !yaml.includes("approval: delivery")
      ? [
          {
            field: "steps",
            line: 1,
            column: 1,
            code: "missing_delivery_approval",
            message: "Falta la aprobación de la entrega",
          },
        ]
      : [];
  }

  function announceSize(featureId: string): void {
    const feature = created
      .flatMap((item) => item.features)
      .find((item) => item.id === featureId);
    broadcast("feature.updated", { feature });
  }

  function reset(): void {
    templates = [];
    taskSize = undefined;
    repoView = undefined;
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
    limitWait = undefined;
    providers = [];
    plannedTasks = [];
    sizeModels.clear();
    queueLimits = defaultQueueLimits();
    workspaces = [WORKSPACE];
    projects = [GENERAL];
    created = [];
    chats.clear();
    messages.clear();
    backlogs.clear();
  }

  function remember(list: FeatureTaskInfo[]): FeatureTaskInfo[] {
    for (const item of list) {
      sizeModels.set(`${item.repoId}:${item.id}`, {
        ...(item.provider === undefined ? {} : { provider: item.provider }),
        model: item.model ?? null,
      });
    }
    return list;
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
        label: STEP_LABELS[id] ?? id,
        status: stepStatus[id] ?? "pending",
        cycle: 1,
      })),
      worktrees:
        repoView === undefined
          ? []
          : Object.keys(repoView.diffs).map((repoId) => ({
              repoId,
              path: `/worktrees/${repoId}`,
              branch: "kern/f-1",
              state: "active" as const,
            })),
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
      ...(limitWait === undefined ? {} : { limitWait }),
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

  function threads(): ThreadInfo[] {
    return [
      {
        id: "thread-1",
        projectId: GENERAL.id,
        workspaceId: WORKSPACE.id,
        title: "Buscador",
        chatId: null,
        features: [summary()],
        archived: false,
        createdAt: NOW,
        updatedAt,
      },
      ...created,
    ];
  }

  function addBacklog(
    threadId: string,
    items: BacklogItem[],
    extra: Partial<Backlog> = {},
  ): Backlog {
    const versions = backlogs.get(threadId) ?? [];
    const backlog: Backlog = {
      threadId,
      version: versions.length + 1,
      items,
      createdAt: NOW,
      questions: [],
      stages: [],
      kind: items.length === 1 ? "task" : "set",
      advice: versions.at(-1)?.advice ?? [],
      ...extra,
    };
    backlogs.set(threadId, [...versions, backlog]);
    return backlog;
  }

  /** The latest version, when it is the one the user saw and is not confirmed. */
  function editablePlan(params: Record<string, unknown>): Backlog {
    const latest = backlogs.get(String(params.threadId))?.at(-1);
    if (latest === undefined) {
      throw { code: ErrorCode.NotFound, message: "missing backlog" };
    }
    if (latest.version !== params.version || latest.approvedAt != null) {
      throw { code: ErrorCode.InvalidParams, message: "stale or confirmed" };
    }
    return latest;
  }

  function boardCard(thread: ThreadInfo, feature: FeatureSummary): BoardCard {
    const base = {
      threadId: thread.id,
      feature,
      repoIds: [] as string[],
      subtasksDone: 0,
      subtasksTotal: 0,
    };
    if (feature.id !== FEATURE_ID) {
      return {
        ...base,
        column:
          feature.status === "completed"
            ? "done"
            : feature.currentStep === "setter"
              ? "backlog"
              : feature.currentStep === "review"
                ? "review"
                : "in_progress",
        waitingFor: feature.status === "waiting_for_user" ? "user" : null,
        stepLabel: STEP_LABELS[feature.currentStep ?? ""] ?? null,
      };
    }
    const wait =
      status === "waiting_for_user"
        ? "user"
        : status === "paused"
          ? "paused"
          : waitingFor === "agent"
            ? "agent_slot"
            : null;
    return {
      ...base,
      column:
        status === "completed" || status === "cancelled"
          ? "done"
          : currentStep === "review"
            ? "review"
            : "in_progress",
      waitingFor: wait,
      stepLabel: STEP_LABELS[currentStep] ?? null,
      repoIds: ["repo-1"],
      subtasksDone: (featureTasks ?? []).filter(
        (task) => task.status === "done",
      ).length,
      subtasksTotal: featureTasks?.length ?? 0,
    };
  }

  function requireWorkspace(id: unknown): WorkspaceDetail {
    const workspace = workspaces.find((item) => item.id === id);
    if (workspace === undefined) {
      throw { code: ErrorCode.NotFound, message: "missing workspace" };
    }
    return workspace;
  }

  function addRepo(workspaceId: string, path: string): RepositoryConfig {
    const name = path.split("/").at(-1) ?? path;
    return {
      id: `repo-${workspaceId}-${name}`,
      workspaceId,
      name,
      path,
      stack: "node",
      packageManager: "pnpm",
      commands: {},
      port: null,
      envFiles: [],
      createdAt: NOW,
      updatedAt: NOW,
    };
  }

  function setCreated(id: string, change: Partial<FeatureSummary>): void {
    created = created.map((thread) => ({
      ...thread,
      features: thread.features.map((feature) =>
        feature.id === id ? { ...feature, ...change } : feature,
      ),
    }));
  }

  /** A task the app created. Its brief is not ready until it leaves the Setter. */
  /** Adds a task to a thread, as confirming a plan in its chat does. */
  function addThreadTask(threadId: string | undefined, title: string): void {
    const source =
      threadId === undefined
        ? created.at(-1)
        : created.find((thread) => thread.id === threadId);
    if (source === undefined) {
      throw new Error("missing thread");
    }
    const thread: ThreadInfo = {
      ...source,
      features: [
        ...source.features,
        {
          ...summary(),
          id: `feat-${source.id}-${source.features.length + 1}`,
          readableId: "F-2",
          title,
          status: "running",
          currentStep: "setter",
        },
      ],
    };
    created = created.map((item) => (item === source ? thread : item));
    announceFeature();
  }

  function createdDetail(id: string): FeatureDetail {
    const feature = created
      .flatMap((item) => item.features)
      .find((item) => item.id === id);
    if (feature == null) {
      throw { code: ErrorCode.NotFound, message: "missing feature" };
    }
    if (taskSize !== undefined) {
      // Asking for brief and plan together means the task already started.
      const planning = tasks.some(
        (task) => task.featureId === id && task.step === "brief_plan",
      );
      return {
        ...detail(),
        ...feature,
        steps: planning ? detail().steps : [],
        workflow: planning ? detail().workflow : null,
        tasks: [],
        briefVersion: 1,
        briefApprovedVersion: null,
        size: taskSize,
      };
    }
    if (feature.currentStep !== "setter") {
      return { ...detail(), ...feature };
    }
    return {
      ...detail(),
      ...feature,
      steps: [],
      workflow: null,
      tasks: [],
      briefVersion: null,
      briefApprovedVersion: null,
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
    if (task.featureId !== FEATURE_ID) {
      setCreated(task.featureId, { status: "running" });
    }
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

  /** What the orchestrator proposes for a session; `params.message` is a change the user asked for. */
  function proposeBacklog(params: Record<string, unknown>): void {
    const threadId = String(params.threadId);
    const item = (key: string, title: string, dependsOn: string[]) => ({
      key,
      title,
      summary: `Resumen de ${title}`,
      criteria: ["Funciona"],
      zones: [{ repo: "api", paths: [key] }],
      dependsOn,
      size: "normal" as const,
    });
    const items = [
      item("api", "API de reportes", []),
      item("web", "Pantalla de reportes", ["api"]),
      // The change the user asks for adds a task.
      ...(typeof params.message === "string"
        ? [item("csv", params.message, ["web"])]
        : []),
      // A big plan has more tasks than the chat shows comfortably.
      ...(params.many === true ||
      (backlogs.get(threadId)?.at(-1)?.items.length ?? 0) > 4
        ? [
            item("x1", "Filtros", []),
            item("x2", "Exportar", []),
            item("x3", "Permisos", []),
          ]
        : []),
    ];
    addBacklog(threadId, items, {
      route: "short",
      routeReason: "Es un cambio chico",
      advice: [
        {
          step: "developer",
          agent: "Desarrollador",
          provider: "codex",
          model: null,
          note: "Alcanza con el modelo actual",
        },
      ],
      workflowSteps: [
        { id: "developer", agent: "Desarrollador", rules: [] },
        { id: "pull_request", agent: "Pull request", rules: [] },
      ],
    });
    if (typeof params.splitFeatureId === "string" && taskSize !== undefined) {
      taskSize = { ...taskSize, splitRequested: true };
      announceSize(params.splitFeatureId);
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
      case "feature.planned_tasks":
        return { tasks: featureTasks ?? plannedTasks };
      case "feature.set_task_model": {
        const list = featureTasks ?? plannedTasks;
        const task = list.find(
          (item) => item.id === params.taskId && item.repoId === params.repoId,
        );
        if (task === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing task" };
        }
        if (task.status === "done") {
          throw {
            code: ErrorCode.InvalidState,
            message: `la task '${task.id}' ya terminó: no se le puede cambiar el modelo`,
          };
        }
        const provider =
          typeof params.provider === "string" ? params.provider : null;
        if (provider !== null && !providers.some((p) => p.id === provider)) {
          throw { code: ErrorCode.InvalidParams, message: "unknown provider" };
        }
        const changed: FeatureTaskInfo =
          provider === null
            ? {
                ...task,
                ...sizeModels.get(`${task.repoId}:${task.id}`),
                modelChosen: false,
              }
            : {
                ...task,
                provider,
                model: typeof params.model === "string" ? params.model : null,
                modelChosen: true,
              };
        const next = list.map((item) => (item === task ? changed : item));
        if (featureTasks !== undefined) {
          featureTasks = next;
        } else {
          plannedTasks = next;
        }
        updatedAt = new Date().toISOString();
        announceFeature();
        return {
          task: changed,
          appliesToNextAttempt: task.status === "running",
          message: "ok",
        };
      }
      case "settings.queue_limits.get":
        return queueLimits;
      case "settings.queue_limits.set":
        queueLimits =
          params.reset === true
            ? {
                ...queueLimits,
                current: { ...queueLimits.recommended },
                customized: false,
              }
            : {
                ...queueLimits,
                current: {
                  agents:
                    typeof params.agents === "number"
                      ? params.agents
                      : queueLimits.current.agents,
                  heavy:
                    typeof params.heavy === "number"
                      ? params.heavy
                      : queueLimits.current.heavy,
                },
                customized: true,
              };
        return queueLimits;
      case "workspace.list":
        return {
          workspaces: workspaces.map((item) => ({
            id: item.id,
            name: item.name,
            rootPath: item.rootPath ?? null,
            repositoryCount: item.repositories.length,
            createdAt: NOW,
            updatedAt: NOW,
          })),
        };
      case "workspace.get":
        return requireWorkspace(params.id);
      case "workspace.detect": {
        // A folder named after its repositories: `/tmp/api+web`.
        const root = String(params.rootPath);
        const names = (root.split("/").at(-1) ?? "").split("+");
        return {
          rootPath: root,
          repositories: names.map((name) => {
            const { path, stack, packageManager, commands, port, envFiles } =
              addRepo("", names.length > 1 ? `${root}/${name}` : root);
            return {
              name,
              path,
              stack,
              packageManager,
              commands,
              port,
              envFiles,
            };
          }),
        };
      }
      case "workspace.create": {
        const id = `ws-${workspaces.length + 1}`;
        const repositories = (
          (params.repositories ?? []) as Array<{ path: string }>
        ).map((repo) => addRepo(id, repo.path));
        const workspace: WorkspaceDetail = {
          ...WORKSPACE,
          id,
          name: String(params.name),
          rootPath: (params.rootPath as string | undefined) ?? null,
          repositories,
        };
        workspaces = [...workspaces, workspace];
        projects = [
          ...projects,
          {
            ...GENERAL,
            id: `project-general-${id}`,
            workspaceId: id,
            repoIds: repositories.map((repo) => repo.id),
          },
        ];
        return workspace;
      }
      case "repo.add": {
        const workspace = requireWorkspace(params.workspaceId);
        const repo = addRepo(workspace.id, String(params.path));
        workspaces = workspaces.map((item) =>
          item === workspace
            ? { ...item, repositories: [...item.repositories, repo] }
            : item,
        );
        projects = projects.map((project) =>
          project.id === params.projectId
            ? { ...project, repoIds: [...project.repoIds, repo.id] }
            : project,
        );
        return repo;
      }
      case "chat.list":
        return { chats: [...chats.values()] };
      case "project.list":
        return {
          projects: projects.filter(
            (project) => project.workspaceId === params.workspaceId,
          ),
        };
      case "project.create": {
        const project: ProjectInfo = {
          ...GENERAL,
          id: `project-${projects.length}`,
          workspaceId: String(params.workspaceId),
          repoIds: params.repoIds as string[],
          name: String(params.name),
          goal: typeof params.goal === "string" ? params.goal : null,
          isGeneral: false,
        };
        projects = [...projects, project];
        return project;
      }
      case "project.update": {
        if (
          typeof params.workflowYaml === "string" &&
          workflowIssues(params.workflowYaml).length > 0
        ) {
          throw {
            code: ErrorCode.WorkflowInvalid,
            message: "workflow inválido",
            data: { errors: workflowIssues(params.workflowYaml) },
          };
        }
        projects = projects.map((project) =>
          project.id === params.projectId
            ? {
                ...project,
                // A partial update keeps what it does not send.
                ...(typeof params.name === "string"
                  ? {
                      name: params.name,
                      goal:
                        typeof params.goal === "string" ? params.goal : null,
                      repoIds: params.repoIds as string[],
                    }
                  : {}),
                ...(typeof params.workflowYaml === "string"
                  ? { workflowYaml: params.workflowYaml || null }
                  : {}),
              }
            : project,
        );
        return projects.find((project) => project.id === params.projectId);
      }
      case "project.delete":
        projects = projects.filter(
          (project) => project.id !== params.projectId,
        );
        return { movedThreads: 0 };
      case "thread.waves":
        return { waves: [], criticalPath: [], held: [], queued: [] };
      case "thread.delivery_get":
        return {
          ready: false,
          tasks: [],
          waveSeconds: [],
          heads: [],
          prs: [],
        };
      case "thread.backlog_versions":
        return {
          versions: backlogs.get(String(params.threadId)) ?? [],
          running: false,
        };
      case "thread.backlog_message": {
        proposeBacklog(params);
        return { started: true };
      }
      case "thread.backlog_save":
        return addBacklog(
          String(params.threadId),
          params.items as BacklogItem[],
        );
      case "thread.plan_classify": {
        const latest = editablePlan(params);
        const kind = params.kind as Backlog["kind"];
        const first = latest.items[0];
        if (first === undefined || kind === "stages") {
          throw { code: ErrorCode.InvalidParams, message: "invalid kind" };
        }
        // One task merges the set into its first task, as kernd does.
        const items =
          kind === "task"
            ? [
                {
                  ...first,
                  summary: latest.items.map((item) => item.summary).join(" "),
                  dependsOn: [],
                },
              ]
            : latest.items;
        return addBacklog(String(params.threadId), items, {
          kind,
          edit: { type: "classified", from: latest.kind ?? "set", to: kind },
        });
      }
      case "thread.plan_advise": {
        const latest = editablePlan(params);
        const model = typeof params.model === "string" ? params.model : null;
        const advice = (latest.advice ?? []).map((step) =>
          step.step === params.step
            ? { ...step, provider: String(params.provider), model }
            : step,
        );
        return addBacklog(String(params.threadId), latest.items, {
          advice,
          kind: latest.kind,
          edit: {
            type: "advised",
            step: String(params.step),
            provider: String(params.provider),
            model,
          },
        });
      }
      case "thread.plan_rules": {
        const latest = editablePlan(params);
        const step = String(params.step);
        const rules = Array.isArray(params.rules)
          ? params.rules.map(String)
          : [];
        const known = latest.workflowSteps?.find((entry) => entry.id === step);
        const advice = (latest.advice ?? []).some(
          (entry) => entry.step === step,
        )
          ? (latest.advice ?? []).map((entry) =>
              entry.step === step ? { ...entry, rules } : entry,
            )
          : [
              ...(latest.advice ?? []),
              {
                step,
                agent: known?.agent ?? step,
                provider: "",
                model: null,
                note: "",
                rules,
              },
            ];
        return addBacklog(String(params.threadId), latest.items, {
          advice,
          kind: latest.kind,
          workflowSteps: latest.workflowSteps ?? [],
          edit: { type: "ruled", step },
        });
      }
      case "thread.backlog_approve": {
        const threadId = String(params.threadId);
        const versions = backlogs.get(threadId) ?? [];
        const latest = versions.at(-1);
        const source = created.find((thread) => thread.id === threadId);
        if (latest === undefined || source === undefined) {
          throw { code: ErrorCode.NotFound, message: "missing backlog" };
        }
        const features: FeatureSummary[] = latest.items.map((item, index) => ({
          ...summary(),
          id: `feat-${threadId}-${index + 1}`,
          readableId: `F-${index + 2}`,
          title: item.title,
          status: "waiting_for_user",
          currentStep: "setter",
        }));
        created = created.map((thread) =>
          thread === source ? { ...thread, features } : thread,
        );
        const approved: Backlog = {
          ...latest,
          approvedAt: NOW,
          items: latest.items.map((item, index) => ({
            ...item,
            featureId: features[index]?.id ?? null,
          })),
        };
        backlogs.set(threadId, [...versions.slice(0, -1), approved]);
        announceFeature();
        return approved;
      }
      case "thread.board":
        return {
          cards: threads()
            .filter((thread) => thread.id === params.threadId)
            .flatMap((thread) =>
              thread.features.map((feature) => boardCard(thread, feature)),
            ),
        };
      case "thread.delete": {
        const gone = created.find((thread) => thread.id === params.threadId);
        created = created.filter((thread) => thread.id !== params.threadId);
        return { deletedTasks: gone?.features.length ?? 0 };
      }
      case "thread.list":
        return {
          threads: threads().filter(
            (thread) => thread.projectId === params.projectId,
          ),
        };
      case "thread.create": {
        const number = created.length + 2;
        const workspaceId =
          projects.find((project) => project.id === params.projectId)
            ?.workspaceId ?? WORKSPACE.id;
        const chat: ChatSummary = {
          id: `chat-${number}`,
          workspaceId,
          repoId: typeof params.repoId === "string" ? params.repoId : null,
          provider: String(params.provider),
          model: null,
          permission: "read_only",
          status: "idle",
          title: String(params.title),
          workingDir: "/tmp/demo",
          createdAt: NOW,
          updatedAt: NOW,
        };
        chats.set(chat.id, chat);
        messages.set(chat.id, []);
        const thread: ThreadInfo = {
          id: `thread-${number}`,
          projectId: String(params.projectId),
          workspaceId,
          title: chat.title,
          chatId: chat.id,
          features: [],
          archived: false,
          createdAt: NOW,
          updatedAt: NOW,
        };
        created = [...created, thread];
        return thread;
      }
      case "chat.get":
        return {
          chat: chats.get(String(params.chatId)),
          messages: messages.get(String(params.chatId)) ?? [],
          nextBeforeSeq: null,
        };
      case "chat.send": {
        const id = String(params.chatId);
        const list = messages.get(id) ?? [];
        const message: ChatMessage = {
          id: `${id}-m${list.length + 1}`,
          seq: list.length + 1,
          role: "user",
          text: String(params.text),
          state: "final",
          createdAt: NOW,
        };
        messages.set(id, [...list, message]);
        // The chat asks for tasks by itself when the request is about several things.
        const thread = created.find((item) => item.chatId === id);
        const say = (text: string) => {
          const current = messages.get(id) ?? [];
          messages.set(id, [
            ...current,
            {
              id: `${id}-m${current.length + 1}`,
              seq: current.length + 1,
              role: "assistant",
              text,
              state: "final",
              createdAt: NOW,
            },
          ]);
          broadcast("chat.updated", { chat: chats.get(id) });
        };
        if (thread !== undefined && message.text.includes("reporte de horas")) {
          // A question first, in the chat, with options: no plan exists yet.
          say(
            "¿Cómo agrupo las horas?\n[[kern:options: Por proyecto | Por persona | Por semana]]",
          );
        } else if (
          thread !== undefined &&
          message.text.startsWith("Por proyecto")
        ) {
          say("Entendido: horas por proyecto.");
          proposeBacklog({ threadId: thread.id });
          broadcast("chat.updated", { chat: chats.get(id) });
        } else if (
          thread !== undefined &&
          message.text.includes("varias tasks")
        ) {
          proposeBacklog({
            threadId: thread.id,
            many: message.text.includes("(muchas)"),
          });
          broadcast("chat.updated", { chat: chats.get(id) });
        } else if (thread !== undefined) {
          // With a plan on the table, saying yes confirms it and anything
          // else is a change to it.
          const plan = backlogs.get(thread.id)?.at(-1);
          if (plan !== undefined && plan.approvedAt == null) {
            if (message.text.trim().toLowerCase() === "dale") {
              handleRpc("thread.backlog_approve", {
                threadId: thread.id,
                version: plan.version,
              });
            } else {
              proposeBacklog({ threadId: thread.id, message: message.text });
            }
            broadcast("chat.updated", { chat: chats.get(id) });
          }
        }
        return { messageId: message.id };
      }
      case "git.diff": {
        const files = repoView?.diffs[String(params.repoId)] ?? [];
        return {
          source: params.source,
          version: `${String(params.repoId)}:${String(params.source)}`,
          unchanged:
            params.knownVersion ===
            `${String(params.repoId)}:${String(params.source)}`,
          files:
            params.knownVersion ===
            `${String(params.repoId)}:${String(params.source)}`
              ? []
              : files,
        };
      }
      case "files.tree": {
        const paths = Object.keys(repoView?.files ?? {}).sort();
        return {
          version: "tree-1",
          unchanged: params.knownVersion === "tree-1",
          truncated: false,
          paths: params.knownVersion === "tree-1" ? [] : paths,
        };
      }
      case "files.read": {
        const content = repoView?.files[String(params.path)];
        if (content === undefined) {
          throw new Error("file not found");
        }
        return {
          path: params.path,
          kind: "text",
          size: content.length,
          content,
        };
      }
      case "terminal.list":
        return { sessions: [] };
      case "feature.list":
        return { features: [summary()] };
      case "feature.get":
        return params.featureId === FEATURE_ID
          ? detail()
          : createdDetail(String(params.featureId));
      case "feature.brief":
        if (
          params.featureId !== FEATURE_ID &&
          createdDetail(String(params.featureId)).briefVersion === null
        ) {
          throw { code: ErrorCode.NotFound, message: "missing brief" };
        }
        return BRIEF_VERSION;
      case "workflow.templates":
        return { templates };
      case "workflow.validate": {
        const errors = workflowIssues(String(params.yaml));
        return { valid: errors.length === 0, errors };
      }
      case "feature.set_size": {
        if (taskSize === undefined) {
          throw { code: ErrorCode.InvalidState, message: "no size" };
        }
        const chosen = params.size as FeatureSizeInfo["effective"];
        taskSize = { ...taskSize, chosen, effective: chosen };
        announceSize(String(params.featureId));
        return createdDetail(String(params.featureId));
      }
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
      case "feature.reopen":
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
    if (req.method === "POST" && url.pathname === "/__control/status") {
      const body = (await readJsonBody(req)) as { status: FeatureStatus };
      setStatus(body.status);
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/thread-task") {
      const body = (await readJsonBody(req)) as {
        threadId?: string;
        title: string;
      };
      addThreadTask(body.threadId, body.title);
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/created") {
      const { id, ...change } = (await readJsonBody(
        req,
      )) as Partial<FeatureSummary> & { id: string };
      setCreated(id, change);
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/task") {
      const body = (await readJsonBody(req)) as Partial<HumanTaskItem>;
      const task: HumanTaskItem = {
        id: body.id ?? "task-1",
        featureId: body.featureId ?? FEATURE_ID,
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
      if (task.featureId === FEATURE_ID) {
        setStatus("waiting_for_user");
      } else {
        setCreated(task.featureId, { status: "waiting_for_user" });
      }
      broadcast("task.created", { task });
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/tasks") {
      const body = (await readJsonBody(req)) as {
        tasks?: Array<Partial<FeatureTaskInfo>>;
      };
      featureTasks = remember((body.tasks ?? []).map(taskFromControl));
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
    if (req.method === "POST" && url.pathname === "/__control/limit-wait") {
      const body = (await readJsonBody(req)) as {
        limitWait?: LimitWaitInfo | null;
      };
      limitWait = body.limitWait ?? null;
      updatedAt = new Date().toISOString();
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/providers") {
      const body = (await readJsonBody(req)) as {
        providers?: ProviderInfo[];
      };
      providers = body.providers ?? [];
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/templates") {
      const body = (await readJsonBody(req)) as { templates?: unknown[] };
      templates = body.templates ?? [];
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/repo-view") {
      repoView = (await readJsonBody(req)) as NonNullable<typeof repoView>;
      updatedAt = new Date().toISOString();
      announceFeature();
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/size") {
      taskSize = (await readJsonBody(req)) as FeatureSizeInfo;
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/planned-tasks") {
      const body = (await readJsonBody(req)) as {
        tasks?: Array<Partial<FeatureTaskInfo>>;
      };
      plannedTasks = remember((body.tasks ?? []).map(taskFromControl));
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === "POST" && url.pathname === "/__control/notify") {
      const body = (await readJsonBody(req)) as {
        method: string;
        params: unknown;
      };
      broadcast(body.method, body.params);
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
