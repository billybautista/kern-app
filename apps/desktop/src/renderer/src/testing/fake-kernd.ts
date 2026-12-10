import {
  ConnectionLostError,
  type ConnectionStatus,
  type KerndClient,
  NotConnectedError,
  RpcRequestError,
} from "client";
import {
  type BriefVersion,
  type ChatMessage,
  type ChatMessageState,
  type ChatSteerDelivery,
  type ChatSummary,
  type DetectedRepository,
  ErrorCode,
  type FeatureDetail,
  type FeatureSetTaskModelParams,
  type FeatureTaskInfo,
  type HumanTaskItem,
  type MethodMap,
  type MethodName,
  type NotificationMap,
  type NotificationName,
  type ProjectInfo,
  type ProviderInfo,
  type QueueLimitsResult,
  type QueueLimitsSetParams,
  type RepositoryConfig,
  type RoleSetting,
  type TeamAgent,
  type TeamSaveAgentParams,
  type ThreadCreateTaskParams,
  type ThreadInfo,
  type Topic,
  type WorkflowTemplateInfo,
  type WorkflowValidateResult,
  type WorkspaceCreateParams,
  type WorkspaceDetail,
  type WorkspaceDetectParams,
  type WorkspaceGetParams,
  type WorkspaceSummary,
  type WorkspaceUpdateParams,
} from "protocol-ts";

export interface RecordedRequest {
  method: MethodName;
  params: unknown;
}

export interface FakeKerndOptions {
  initialStatus?: ConnectionStatus | undefined;
  serverVersion?: string | undefined;
  providers?: ProviderInfo[] | undefined;
  refreshProviders?: ProviderInfo[] | undefined;
  providersError?: Error | null | undefined;
  workspaces?: WorkspaceDetail[] | undefined;
  detectedByPath?: Record<string, DetectedRepository[]> | undefined;
  detectErrors?: Record<string, ErrorCode> | undefined;
  createError?: ErrorCode | null | undefined;
}

export interface FakeKerndClient extends KerndClient {
  readonly requests: RecordedRequest[];
  readonly activeTopics: Set<Topic>;
  setStatus(status: ConnectionStatus): void;
  setProviders(providers: ProviderInfo[]): void;
  setRefreshProviders(providers: ProviderInfo[]): void;
  setProvidersError(error: Error | null): void;
  setDetectedRepos(rootPath: string, repos: DetectedRepository[]): void;
  setDetectError(rootPath: string, code: ErrorCode): void;
  setCreateError(code: ErrorCode | null): void;
  emit<N extends NotificationName>(name: N, params: NotificationMap[N]): void;
  getWorkspacesSnapshot(): WorkspaceDetail[];
  seedChat(summary: ChatSummary, messages: ChatMessage[]): void;
  setMessageState(
    chatId: string,
    messageId: string,
    state: ChatMessageState,
  ): void;
  setSteerDelivery(delivery: ChatSteerDelivery): void;
  failNextWithConnectionLoss(method: MethodName, apply?: boolean): void;
  failNextRespond(): void;
  holdMethod(method: MethodName): void;
  releaseMethod(method: MethodName): void;
  releaseNext(method: MethodName): void;
  setMethodError(method: MethodName, error: Error | null): void;
  setValidateHandler(
    handler: ((yaml: string) => WorkflowValidateResult) | null,
  ): void;
  setBriefMessageAccepted(accepted: boolean): void;
  seedFeature(
    detail: FeatureDetail,
    versions?: BriefVersion[],
    tasks?: HumanTaskItem[],
  ): void;
  /** Tasks of a plan not yet approved; once the feature has `tasks`, those answer. */
  seedPlannedTasks(featureId: string, tasks: FeatureTaskInfo[]): void;
  setQueueLimits(limits: QueueLimitsResult): void;
  appendBriefVersion(featureId: string, version: BriefVersion): void;
  setTemplates(templates: WorkflowTemplateInfo[]): void;
  setRoleSettings(
    workspaceId: string,
    roles: Record<string, RoleSetting>,
  ): void;
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

export function makeProvider(
  overrides: Partial<ProviderInfo> & Pick<ProviderInfo, "id" | "name">,
): ProviderInfo {
  return {
    installed: true,
    version: "1.0.0",
    authenticated: "authenticated",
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
    models: [{ id: "default", name: "Default", isDefault: true, efforts: [] }],
    checkedAt: "2026-01-01T00:00:00Z",
    ...overrides,
  };
}

export function createFakeKerndClient(
  options: FakeKerndOptions = {},
): FakeKerndClient {
  let status: ConnectionStatus = options.initialStatus ?? "connected";
  const serverVersion = options.serverVersion ?? "0.1.0-test";
  let providers: ProviderInfo[] = clone(options.providers ?? []);
  let refreshProviders: ProviderInfo[] | null =
    options.refreshProviders !== undefined
      ? clone(options.refreshProviders)
      : null;
  let providersError: Error | null = options.providersError ?? null;
  let createError: ErrorCode | null = options.createError ?? null;

  const detectedByPath = new Map<string, DetectedRepository[]>(
    Object.entries(options.detectedByPath ?? {}).map(([path, repos]) => [
      path,
      clone(repos),
    ]),
  );
  const detectErrors = new Map<string, ErrorCode>(
    Object.entries(options.detectErrors ?? {}),
  );

  const workspaces = new Map<string, WorkspaceDetail>();
  for (const ws of options.workspaces ?? []) {
    workspaces.set(ws.id, clone(ws));
  }

  let workspaceCounter = workspaces.size;
  let repoCounter = 0;
  let chatCounter = 0;
  let clock = Date.parse("2026-01-01T00:00:00.000Z");
  let steerDelivery: ChatSteerDelivery = "steered";
  let failRespond = false;
  let scheduledDrop: { method: MethodName; apply: boolean } | null = null;
  const heldMethods = new Set<MethodName>();
  const heldWaiters = new Map<MethodName, Array<() => void>>();
  const chats = new Map<string, ChatSummary>();
  const topics = new Set<string>();
  const chatMessages = new Map<string, ChatMessage[]>();

  function nextTimestamp(): string {
    clock += 1000;
    return new Date(clock).toISOString();
  }

  function pageMessages(
    all: readonly ChatMessage[],
    beforeSeq: number | null,
    limit: number,
  ): { messages: ChatMessage[]; nextBeforeSeq: number | null } {
    const sorted = [...all].sort((a, b) => a.seq - b.seq);
    const filtered =
      beforeSeq === null
        ? sorted
        : sorted.filter((message) => message.seq < beforeSeq);
    const hasMore = filtered.length > limit;
    const start = Math.max(0, filtered.length - limit);
    const messages = filtered.slice(start);
    const oldest = messages[0];
    return {
      messages,
      nextBeforeSeq: hasMore && oldest !== undefined ? oldest.seq : null,
    };
  }

  const roleSettings = new Map<string, Record<string, RoleSetting>>();
  const teams = new Map<string, TeamAgent[]>();
  const projectAgentRules = new Map<string, Record<string, string[]>>();
  let nextAgent = 1;
  const teamOf = (workspaceId: string): TeamAgent[] => {
    const existing = teams.get(workspaceId);
    if (existing !== undefined) {
      return existing;
    }
    const seeded: TeamAgent[] = (
      [
        ["PM", "pm"],
        ["Tech Lead", "tech_lead"],
        ["Dev", "dev"],
      ] as const
    ).map(([name, role]) => ({
      id: `agent-${nextAgent++}`,
      name,
      role,
      specialty: "",
      rules: [],
      modelChain: [{ providerId: "claude" }],
    }));
    teams.set(workspaceId, seeded);
    return seeded;
  };
  const roleOrder = { pm: 0, tech_lead: 1, dev: 2 } as const;
  const sortedTeam = (workspaceId: string) => ({
    agents: clone(
      [...teamOf(workspaceId)].sort(
        (a, b) => roleOrder[a.role] - roleOrder[b.role],
      ),
    ),
  });
  const features = new Map<
    string,
    { detail: FeatureDetail; versions: BriefVersion[]; tasks: HumanTaskItem[] }
  >();
  const plannedTasks = new Map<string, FeatureTaskInfo[]>();
  let queueLimits: QueueLimitsResult = {
    current: { agents: 4, heavy: 2 },
    recommended: { agents: 4, heavy: 2 },
    customized: false,
    max: { agents: 8, heavy: 4 },
  };
  let featureCounter = 0;
  let templates: WorkflowTemplateInfo[] = [];
  let validateHandler: ((yaml: string) => WorkflowValidateResult) | null = null;
  let briefMessageAccepted = true;
  const methodErrors = new Map<MethodName, Error>();

  function requireFeature(featureId: string): {
    detail: FeatureDetail;
    versions: BriefVersion[];
    tasks: HumanTaskItem[];
  } {
    const found = features.get(featureId);
    if (found === undefined) {
      throw new RpcRequestError(ErrorCode.NotFound, "missing feature");
    }
    return found;
  }

  const requests: RecordedRequest[] = [];
  const activeTopics = new Set<Topic>();
  const statusListeners = new Set<(next: ConnectionStatus) => void>();
  const notificationHandlers = new Map<
    NotificationName,
    Set<(params: unknown) => void>
  >();

  function toSummary(detail: WorkspaceDetail): WorkspaceSummary {
    return {
      id: detail.id,
      name: detail.name,
      rootPath: detail.rootPath ?? null,
      repositoryCount: detail.repositories.length,
      createdAt: detail.createdAt,
      updatedAt: detail.updatedAt,
    };
  }

  const now = "2026-01-01T00:00:00Z";
  const chatOfFeature = new Map<string, string>();

  function addFeature(body: {
    workspaceId: string;
    title: string;
    description: string;
    attachments?: FeatureDetail["attachments"];
  }): FeatureDetail {
    featureCounter += 1;
    const detail: FeatureDetail = {
      id: `feat-${featureCounter}`,
      workspaceId: body.workspaceId,
      readableId: `F-${featureCounter}`,
      title: body.title,
      status: "running",
      currentStep: "setter",
      createdAt: now,
      updatedAt: now,
      description: body.description,
      attachments: body.attachments ?? [],
      workflow: null,
      steps: [],
      worktrees: [],
      deliveries: [],
      durations: { executionMs: 0, elapsedMs: 0, totalMs: 0 },
      briefVersion: null,
      briefApprovedVersion: null,
    };
    features.set(detail.id, { detail, versions: [], tasks: [] });
    return detail;
  }

  function generalProject(workspaceId: string): ProjectInfo {
    return {
      id: `general-${workspaceId}`,
      workspaceId,
      name: "General",
      goal: null,
      isGeneral: true,
      repoIds:
        workspaces.get(workspaceId)?.repositories.map((repo) => repo.id) ?? [],
      createdAt: now,
      updatedAt: now,
    };
  }

  /** Every chat and every feature is a thread of General, as in `kernd`. */
  function threadsOf(projectId: string): ThreadInfo[] {
    const threads: ThreadInfo[] = [];
    for (const { detail } of features.values()) {
      const chatId = chatOfFeature.get(detail.id) ?? null;
      threads.push({
        id: `thread-${chatId ?? detail.id}`,
        projectId: `general-${detail.workspaceId}`,
        workspaceId: detail.workspaceId,
        title: detail.title,
        chatId,
        features: [
          {
            id: detail.id,
            workspaceId: detail.workspaceId,
            readableId: detail.readableId,
            title: detail.title,
            status: detail.status,
            currentStep: detail.currentStep ?? null,
            createdAt: detail.createdAt,
            updatedAt: detail.updatedAt,
          },
        ],
        archived: false,
        createdAt: detail.createdAt,
        updatedAt: detail.updatedAt,
      });
    }
    const taken = new Set(chatOfFeature.values());
    for (const chat of chats.values()) {
      if (chat.workspaceId == null || taken.has(chat.id)) {
        continue;
      }
      threads.push({
        id: `thread-${chat.id}`,
        projectId: `general-${chat.workspaceId}`,
        workspaceId: chat.workspaceId,
        title: chat.title,
        chatId: chat.id,
        features: [],
        archived: chat.status === "archived",
        createdAt: chat.createdAt,
        updatedAt: chat.updatedAt,
      });
    }
    return threads.filter((thread) => thread.projectId === projectId);
  }

  const client: FakeKerndClient = {
    requests,
    activeTopics,

    start() {
      // no-op in memory fake
    },

    async close() {
      client.setStatus("down");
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
      return status === "connected" ? serverVersion : null;
    },

    reconnectNow() {
      client.setStatus("connected");
    },

    setStatus(next) {
      status = next;
      for (const listener of statusListeners) {
        listener(next);
      }
    },

    setProviders(next) {
      providers = clone(next);
    },

    setRefreshProviders(next) {
      refreshProviders = clone(next);
    },

    setProvidersError(error) {
      providersError = error;
    },

    setDetectedRepos(rootPath, repos) {
      detectErrors.delete(rootPath);
      detectedByPath.set(rootPath, clone(repos));
    },

    setDetectError(rootPath, code) {
      detectErrors.set(rootPath, code);
    },

    setCreateError(code) {
      createError = code;
    },

    emit(name, params) {
      const set = notificationHandlers.get(name);
      if (set === undefined) {
        return;
      }
      for (const handler of set) {
        handler(clone(params));
      }
    },

    getWorkspacesSnapshot() {
      return Array.from(workspaces.values()).map((ws) => clone(ws));
    },

    seedChat(summary, messages) {
      chats.set(summary.id, clone(summary));
      chatMessages.set(summary.id, clone(messages));
    },

    setMessageState(chatId, messageId, state) {
      const messages = chatMessages.get(chatId);
      if (messages === undefined) {
        return;
      }
      chatMessages.set(
        chatId,
        messages.map((message) =>
          message.id === messageId ? { ...message, state } : message,
        ),
      );
    },

    setSteerDelivery(delivery) {
      steerDelivery = delivery;
    },

    failNextWithConnectionLoss(method, apply = false) {
      scheduledDrop = { method, apply };
    },

    failNextRespond() {
      failRespond = true;
    },

    holdMethod(method) {
      heldMethods.add(method);
    },

    releaseMethod(method) {
      heldMethods.delete(method);
      const waiters = heldWaiters.get(method) ?? [];
      heldWaiters.delete(method);
      for (const resume of waiters) {
        resume();
      }
    },

    releaseNext(method) {
      const waiters = heldWaiters.get(method);
      const next = waiters?.shift();
      if (waiters !== undefined && waiters.length === 0) {
        heldWaiters.delete(method);
      }
      next?.();
    },

    setMethodError(method, error) {
      if (error === null) {
        methodErrors.delete(method);
        return;
      }
      methodErrors.set(method, error);
    },

    setValidateHandler(handler) {
      validateHandler = handler;
    },

    setBriefMessageAccepted(accepted) {
      briefMessageAccepted = accepted;
    },

    seedFeature(detail, versions = [], tasks = []) {
      features.set(detail.id, {
        detail: clone(detail),
        versions: clone(versions),
        tasks: clone(tasks),
      });
    },

    seedPlannedTasks(featureId, tasks) {
      plannedTasks.set(featureId, clone(tasks));
    },

    setQueueLimits(limits) {
      queueLimits = clone(limits);
    },

    appendBriefVersion(featureId, version) {
      const found = requireFeature(featureId);
      found.versions = found.versions.filter(
        (item) => item.version !== version.version,
      );
      found.versions.push(clone(version));
      found.versions.sort((left, right) => left.version - right.version);
      found.detail = {
        ...found.detail,
        briefVersion: version.version,
      };
    },

    setTemplates(next) {
      templates = clone(next);
    },

    setRoleSettings(workspaceId, roles) {
      roleSettings.set(workspaceId, clone(roles));
    },

    subscribe(topic) {
      activeTopics.add(topic);
      return () => {
        activeTopics.delete(topic);
      };
    },

    on(name, handler) {
      let set = notificationHandlers.get(name);
      if (set === undefined) {
        set = new Set();
        notificationHandlers.set(name, set);
      }
      const wrapped = (params: unknown): void => {
        handler(params as NotificationMap[typeof name]);
      };
      set.add(wrapped);
      return () => {
        set?.delete(wrapped);
      };
    },

    async request<M extends MethodName>(
      method: M,
      params: MethodMap[M]["params"],
    ): Promise<MethodMap[M]["result"]> {
      requests.push({ method, params: clone(params) });

      if (heldMethods.has(method)) {
        await new Promise<void>((resolve) => {
          const waiters = heldWaiters.get(method) ?? [];
          waiters.push(resolve);
          heldWaiters.set(method, waiters);
        });
      }

      if (status !== "connected") {
        throw new NotConnectedError();
      }

      const drop = scheduledDrop?.method === method ? scheduledDrop : null;
      if (drop !== null) {
        scheduledDrop = null;
      }
      if (drop !== null && !drop.apply) {
        client.setStatus("reconnecting");
        throw new ConnectionLostError();
      }

      const injected = methodErrors.get(method);
      if (injected !== undefined) {
        methodErrors.delete(method);
        throw injected;
      }

      const finish = <T>(result: T): T => {
        if (drop?.apply) {
          client.setStatus("reconnecting");
          throw new ConnectionLostError();
        }
        return result;
      };

      switch (method) {
        case "system.info":
          return {
            version: serverVersion,
            protocolVersion: 1,
            dataDir: "/fake/data",
            logsDir: "/fake/data/logs",
          } as MethodMap[M]["result"];

        case "providers.list": {
          if (providersError !== null) {
            throw providersError;
          }
          return {
            providers: clone(providers),
            cached: false,
            checkedAt: now,
            expiresAt: now,
          } as MethodMap[M]["result"];
        }

        case "providers.refresh": {
          if (providersError !== null) {
            throw providersError;
          }
          if (refreshProviders !== null) {
            providers = clone(refreshProviders);
          }
          return {
            providers: clone(providers),
            changed: true,
            checkedAt: now,
            expiresAt: now,
          } as MethodMap[M]["result"];
        }

        case "workspace.detect": {
          const detectParams = params as WorkspaceDetectParams;
          const forcedError = detectErrors.get(detectParams.rootPath);
          if (forcedError !== undefined) {
            throw new RpcRequestError(forcedError, "Forced detect error");
          }
          const repos = detectedByPath.get(detectParams.rootPath);
          if (repos === undefined) {
            throw new RpcRequestError(
              ErrorCode.InvalidPath,
              "Path does not exist",
            );
          }
          return {
            rootPath: detectParams.rootPath,
            repositories: clone(repos),
          } as MethodMap[M]["result"];
        }

        case "workspace.create": {
          if (createError !== null) {
            throw new RpcRequestError(createError, "Forced create error");
          }
          const createParams = params as WorkspaceCreateParams;
          const normalizedRoot = createParams.rootPath ?? null;
          if (normalizedRoot !== null) {
            for (const existing of workspaces.values()) {
              if (existing.rootPath === normalizedRoot) {
                throw new RpcRequestError(
                  ErrorCode.AlreadyExists,
                  "Workspace already exists for rootPath",
                );
              }
            }
          }

          workspaceCounter += 1;
          const workspaceId = `ws-${workspaceCounter}`;
          const repos: RepositoryConfig[] = (
            createParams.repositories ?? []
          ).map((repo) => {
            repoCounter += 1;
            return {
              id: `repo-${repoCounter}`,
              workspaceId,
              name: repo.name,
              path: repo.path,
              stack: repo.stack,
              packageManager: repo.packageManager ?? null,
              commands: clone(repo.commands ?? {}),
              port: repo.port ?? null,
              envFiles: clone(repo.envFiles ?? []),
              createdAt: now,
              updatedAt: now,
            };
          });

          const detail: WorkspaceDetail = {
            id: workspaceId,
            name: createParams.name,
            rootPath: normalizedRoot,
            agentIdleTimeoutSeconds: 600,
            repositories: repos,
            createdAt: now,
            updatedAt: now,
          };
          workspaces.set(workspaceId, detail);
          return clone(detail) as MethodMap[M]["result"];
        }

        case "workspace.list": {
          return {
            workspaces: Array.from(workspaces.values()).map(toSummary),
          } as MethodMap[M]["result"];
        }

        case "workspace.get": {
          const getParams = params as WorkspaceGetParams;
          const found = workspaces.get(getParams.id);
          if (found === undefined) {
            throw new RpcRequestError(
              ErrorCode.NotFound,
              "Workspace not found",
            );
          }
          return clone(found) as MethodMap[M]["result"];
        }

        case "workspace.update": {
          const updateParams = params as WorkspaceUpdateParams;
          const existing = workspaces.get(updateParams.id);
          if (existing === undefined) {
            throw new RpcRequestError(
              ErrorCode.NotFound,
              "Workspace not found",
            );
          }

          const updatedName =
            updateParams.name !== undefined && updateParams.name !== null
              ? updateParams.name
              : existing.name;
          const updatedRoot =
            updateParams.rootPath !== undefined
              ? updateParams.rootPath
              : (existing.rootPath ?? null);

          const repoUpdates = new Map(
            (updateParams.repositories ?? []).map((item) => [item.id, item]),
          );

          const updatedRepos = existing.repositories.map((repo) => {
            const patch = repoUpdates.get(repo.id);
            if (patch === undefined) {
              return repo;
            }
            return {
              ...repo,
              name:
                patch.name !== undefined && patch.name !== null
                  ? patch.name
                  : repo.name,
              stack:
                patch.stack !== undefined && patch.stack !== null
                  ? patch.stack
                  : repo.stack,
              packageManager:
                patch.packageManager !== undefined
                  ? patch.packageManager
                  : (repo.packageManager ?? null),
              commands:
                patch.commands !== undefined && patch.commands !== null
                  ? { ...repo.commands, ...patch.commands }
                  : repo.commands,
              port: patch.port !== undefined ? patch.port : (repo.port ?? null),
              envFiles:
                patch.envFiles !== undefined && patch.envFiles !== null
                  ? clone(patch.envFiles)
                  : repo.envFiles,
              updatedAt: now,
            };
          });

          const next: WorkspaceDetail = {
            ...existing,
            name: updatedName,
            rootPath: updatedRoot,
            agentIdleTimeoutSeconds:
              updateParams.agentIdleTimeoutSeconds ??
              existing.agentIdleTimeoutSeconds,
            repositories: updatedRepos,
            updatedAt: now,
          };
          workspaces.set(next.id, next);
          return clone(next) as MethodMap[M]["result"];
        }

        case "chat.list": {
          const listParams = params as {
            workspaceId?: string | null;
            includeArchived?: boolean | null;
          };
          const includeArchived = listParams.includeArchived === true;
          const workspaceFilter =
            listParams.workspaceId === undefined
              ? undefined
              : listParams.workspaceId;
          const listed = Array.from(chats.values()).filter((item) => {
            if (!includeArchived && item.status === "archived") {
              return false;
            }
            if (
              workspaceFilter !== undefined &&
              (item.workspaceId ?? null) !== workspaceFilter
            ) {
              return false;
            }
            return true;
          });
          listed.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
          return finish({ chats: clone(listed) }) as MethodMap[M]["result"];
        }

        case "chat.get": {
          const getParams = params as {
            chatId: string;
            beforeSeq?: number | null;
            limit?: number | null;
          };
          const found = chats.get(getParams.chatId);
          if (found === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "Chat not found");
          }
          const limit = Math.min(200, Math.max(1, getParams.limit ?? 50));
          const page = pageMessages(
            chatMessages.get(found.id) ?? [],
            getParams.beforeSeq ?? null,
            limit,
          );
          return finish({
            chat: clone(found),
            messages: clone(page.messages),
            nextBeforeSeq: page.nextBeforeSeq,
          }) as MethodMap[M]["result"];
        }

        case "chat.create": {
          const createParams = params as {
            workspaceId?: string | null;
            repoId?: string | null;
            provider: string;
            model?: string | null;
            permission: ChatSummary["permission"];
            title?: string | null;
          };
          const repoId = createParams.repoId ?? null;
          if (repoId === null && createParams.permission !== "read_only") {
            throw new RpcRequestError(
              ErrorCode.InvalidParams,
              "write permissions require a repository",
            );
          }
          chatCounter += 1;
          const createdAt = nextTimestamp();
          const summary: ChatSummary = {
            id: `chat-${chatCounter}`,
            workspaceId: createParams.workspaceId ?? null,
            repoId,
            provider: createParams.provider,
            model: createParams.model ?? null,
            permission: createParams.permission,
            status: "idle",
            title:
              createParams.title !== undefined &&
              createParams.title !== null &&
              createParams.title.trim().length > 0
                ? createParams.title
                : "Nuevo chat",
            workingDir: `/fake/chats/chat-${chatCounter}`,
            createdAt,
            updatedAt: createdAt,
          };
          chats.set(summary.id, summary);
          chatMessages.set(summary.id, []);
          client.emit("chat.updated", { chat: clone(summary) });
          return finish(clone(summary)) as MethodMap[M]["result"];
        }

        case "chat.send": {
          const sendParams = params as { chatId: string; text: string };
          const found = chats.get(sendParams.chatId);
          if (found === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "Chat not found");
          }
          if (found.status === "archived") {
            throw new RpcRequestError(ErrorCode.InvalidState, "Chat archived");
          }
          if (found.status === "running") {
            throw new RpcRequestError(ErrorCode.ChatBusy, "Chat busy");
          }
          const existing = chatMessages.get(found.id) ?? [];
          const seq = (existing[existing.length - 1]?.seq ?? 0) + 1;
          const message: ChatMessage = {
            id: `msg-${found.id}-${seq}`,
            seq,
            role: "user",
            text: sendParams.text,
            state: "final",
            createdAt: nextTimestamp(),
          };
          chatMessages.set(found.id, [...existing, message]);
          const updated: ChatSummary = {
            ...found,
            status: "running",
            updatedAt: nextTimestamp(),
          };
          chats.set(found.id, updated);
          client.emit("chat.updated", { chat: clone(updated) });
          return finish({
            messageId: message.id,
            turnId: `turn-${found.id}-${seq}`,
          }) as MethodMap[M]["result"];
        }

        case "chat.steer": {
          const steerParams = params as { chatId: string; text: string };
          const found = chats.get(steerParams.chatId);
          if (found === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "Chat not found");
          }
          if (found.status !== "running") {
            throw new RpcRequestError(ErrorCode.InvalidState, "Chat is idle");
          }
          const existing = chatMessages.get(found.id) ?? [];
          const seq = (existing[existing.length - 1]?.seq ?? 0) + 1;
          const message: ChatMessage = {
            id: `msg-${found.id}-${seq}`,
            seq,
            role: "user",
            text: steerParams.text,
            state: steerDelivery === "queued" ? "queued" : "sent",
            createdAt: nextTimestamp(),
          };
          chatMessages.set(found.id, [...existing, message]);
          return finish({
            messageId: message.id,
            delivery: steerDelivery,
          }) as MethodMap[M]["result"];
        }

        case "chat.respond": {
          if (failRespond) {
            failRespond = false;
            throw new RpcRequestError(ErrorCode.InvalidState, "Respond failed");
          }
          return finish({}) as MethodMap[M]["result"];
        }

        case "chat.interrupt": {
          const interruptParams = params as { chatId: string };
          const found = chats.get(interruptParams.chatId);
          if (found === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "Chat not found");
          }
          const updated: ChatSummary = {
            ...found,
            status: "idle",
            updatedAt: nextTimestamp(),
          };
          chats.set(found.id, updated);
          client.emit("chat.updated", { chat: clone(updated) });
          return finish({}) as MethodMap[M]["result"];
        }

        case "chat.changes":
          return {
            branch: "main",
            additions: 0,
            deletions: 0,
            files: [],
          };

        case "chat.archive": {
          const archiveParams = params as { chatId: string };
          const found = chats.get(archiveParams.chatId);
          if (found === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "Chat not found");
          }
          const updated: ChatSummary = {
            ...found,
            status: "archived",
            updatedAt: nextTimestamp(),
          };
          chats.set(found.id, updated);
          client.emit("chat.updated", { chat: clone(updated) });
          return finish(clone(updated)) as MethodMap[M]["result"];
        }

        case "subscribe": {
          const subscribeParams = params as { topic: string };
          topics.add(subscribeParams.topic);
          return finish({
            topics: [...topics].sort(),
          }) as MethodMap[M]["result"];
        }

        case "unsubscribe": {
          const unsubscribeParams = params as { topic: string };
          topics.delete(unsubscribeParams.topic);
          return finish({
            topics: [...topics].sort(),
          }) as MethodMap[M]["result"];
        }

        case "settings.get": {
          const workspaceId = (params as { workspaceId: string }).workspaceId;
          return {
            roles: clone(roleSettings.get(workspaceId) ?? {}),
          } as MethodMap[M]["result"];
        }

        case "settings.update": {
          const body = params as {
            workspaceId: string;
            roles: Record<
              string,
              { providerId: string; permissions?: string | null }
            >;
          };
          if (body.roles.setter?.permissions === "write") {
            throw new RpcRequestError(ErrorCode.InvalidState, "read only");
          }
          roleSettings.set(
            body.workspaceId,
            body.roles as Record<string, RoleSetting>,
          );
          return { roles: body.roles } as MethodMap[M]["result"];
        }

        case "team.list": {
          const { workspaceId } = params as { workspaceId: string };
          return sortedTeam(workspaceId) as MethodMap[M]["result"];
        }

        case "team.save_agent": {
          const body = params as TeamSaveAgentParams;
          const team = teamOf(body.workspaceId);
          const agent: TeamAgent = {
            id: body.agentId ?? `agent-${nextAgent++}`,
            name: body.name.trim(),
            role: body.role,
            specialty: (body.specialty ?? "").trim(),
            rules: body.rules ?? [],
            modelChain: body.modelChain,
          };
          const at = team.findIndex((item) => item.id === agent.id);
          if (at >= 0) {
            team[at] = agent;
          } else {
            team.push(agent);
          }
          return sortedTeam(body.workspaceId) as MethodMap[M]["result"];
        }

        case "team.delete_agent": {
          const body = params as { workspaceId: string; agentId: string };
          const team = teamOf(body.workspaceId);
          const agent = team.find((item) => item.id === body.agentId);
          if (
            agent === undefined ||
            team.filter((item) => item.role === agent.role).length === 1
          ) {
            throw new RpcRequestError(ErrorCode.InvalidParams, "last of role");
          }
          teams.set(
            body.workspaceId,
            team.filter((item) => item.id !== body.agentId),
          );
          return sortedTeam(body.workspaceId) as MethodMap[M]["result"];
        }

        case "project.agent_rules.get": {
          const { projectId } = params as { projectId: string };
          return {
            rules: clone(projectAgentRules.get(projectId) ?? {}),
          } as MethodMap[M]["result"];
        }

        case "project.agent_rules.set": {
          const body = params as {
            projectId: string;
            agentId: string;
            rules: string[];
          };
          const rules = { ...(projectAgentRules.get(body.projectId) ?? {}) };
          if (body.rules.length === 0) {
            delete rules[body.agentId];
          } else {
            rules[body.agentId] = body.rules;
          }
          projectAgentRules.set(body.projectId, rules);
          return { rules: clone(rules) } as MethodMap[M]["result"];
        }

        case "diagnostics.get": {
          const body = params as { appVersion?: string };
          return {
            ...(body.appVersion !== undefined
              ? { appVersion: body.appVersion }
              : {}),
            kerndVersion: serverVersion,
            protocolVersion: 1,
            schemaVersion: 13,
            os: "macos",
            arch: "aarch64",
            dataDir: "/fake/data",
            logsDir: "/fake/data/logs",
            worktreesDir: "/fake/worktrees",
            providers: providers.map((provider) => ({
              id: provider.id,
              name: provider.name,
              installed: provider.installed,
              authenticated: provider.authenticated,
              ...(provider.version !== undefined
                ? { version: provider.version }
                : {}),
            })),
            featureCounts: [{ status: "running", count: 2 }],
          } as MethodMap[M]["result"];
        }

        case "worktrees.list":
          return {
            worktrees: [
              {
                featureId: "feature-1",
                readableId: "FEAT-1",
                title: "Login",
                status: "completed",
                repoId: "repo-1",
                repoName: "app",
                path: "/fake/worktrees/demo/FEAT-1/app",
                branch: "kern/feat-1-login",
                state: "active",
                sizeBytes: 1_500_000_000,
              },
            ],
            totalBytes: 1_500_000_000,
            removed: 0,
          } as MethodMap[M]["result"];

        case "worktrees.cleanup":
          return {
            worktrees: [],
            totalBytes: 0,
            removed: 1,
          } as MethodMap[M]["result"];

        case "diagnostics.export":
          return {
            path: "/fake/data/diagnostics/kern-diagnostics-20260101-000000-000.txt",
            bytes: 1024,
          } as MethodMap[M]["result"];

        case "terminal.list":
          return { sessions: [] } as MethodMap[M]["result"];

        case "terminal.read":
          return {
            session: {
              id: (params as { sessionId: string }).sessionId,
              workspaceId: "ws",
              repoId: "repo",
              kind: "pty",
              label: "shell",
              status: "closed",
            },
            chunks: [],
            nextSeq: 0,
            truncated: false,
            hasMore: false,
          } as MethodMap[M]["result"];

        case "terminal.open": {
          const body = params as {
            workspaceId: string;
            repoId: string;
            featureId?: string | null;
          };
          return {
            session: {
              id: "term-1",
              workspaceId: body.workspaceId,
              repoId: body.repoId,
              featureId: body.featureId ?? null,
              kind: "pty",
              label: "shell",
              status: "running",
            },
          } as MethodMap[M]["result"];
        }

        case "terminal.write":
        case "terminal.resize":
        case "terminal.close":
          return { ok: true } as MethodMap[M]["result"];

        case "system.activity":
          return {
            runningFeatures: [],
            pendingFeatures: [],
          } as MethodMap[M]["result"];

        case "feature.get":
          return finish(
            clone(
              requireFeature((params as { featureId: string }).featureId)
                .detail,
            ),
          ) as MethodMap[M]["result"];

        case "feature.planned_tasks": {
          const featureId = (params as { featureId: string }).featureId;
          const found = requireFeature(featureId);
          return finish({
            tasks: clone(
              found.detail.tasks ?? plannedTasks.get(featureId) ?? [],
            ),
          }) as MethodMap[M]["result"];
        }

        case "feature.set_task_model": {
          const body = params as FeatureSetTaskModelParams;
          const found = requireFeature(body.featureId);
          const list = found.detail.tasks ?? plannedTasks.get(body.featureId);
          const task = list?.find(
            (item) => item.id === body.taskId && item.repoId === body.repoId,
          );
          if (list === undefined || task === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "missing task");
          }
          if (task.status === "done") {
            throw new RpcRequestError(
              ErrorCode.InvalidState,
              `la task '${task.id}' ya terminó: no se le puede cambiar el modelo`,
            );
          }
          const changed: FeatureTaskInfo =
            body.provider == null
              ? { ...task, modelChosen: false }
              : {
                  ...task,
                  provider: body.provider,
                  model: body.model ?? null,
                  modelChosen: true,
                };
          const next = list.map((item) => (item === task ? changed : item));
          if (found.detail.tasks !== undefined) {
            found.detail = { ...found.detail, tasks: next };
          } else {
            plannedTasks.set(body.featureId, next);
          }
          return finish({
            task: clone(changed),
            appliesToNextAttempt: task.status === "running",
            message: "ok",
          }) as MethodMap[M]["result"];
        }

        case "settings.queue_limits.get":
          return finish(clone(queueLimits)) as MethodMap[M]["result"];

        case "settings.queue_limits.set": {
          const body = params as QueueLimitsSetParams;
          queueLimits =
            body.reset === true
              ? {
                  ...queueLimits,
                  current: { ...queueLimits.recommended },
                  customized: false,
                }
              : {
                  ...queueLimits,
                  current: {
                    agents: body.agents ?? queueLimits.current.agents,
                    heavy: body.heavy ?? queueLimits.current.heavy,
                  },
                  customized: true,
                };
          return finish(clone(queueLimits)) as MethodMap[M]["result"];
        }

        case "feature.list": {
          const workspaceId = (params as { workspaceId: string }).workspaceId;
          return finish({
            features: [...features.values()]
              .map((item) => item.detail)
              .filter((detail) => detail.workspaceId === workspaceId)
              .map((detail) => ({
                id: detail.id,
                workspaceId: detail.workspaceId,
                readableId: detail.readableId,
                title: detail.title,
                status: detail.status,
                currentStep: detail.currentStep ?? null,
                createdAt: detail.createdAt,
                updatedAt: detail.updatedAt,
              })),
          }) as MethodMap[M]["result"];
        }

        case "project.list": {
          const { workspaceId } = params as { workspaceId: string };
          return finish({
            projects: [generalProject(workspaceId)],
          }) as MethodMap[M]["result"];
        }

        case "project.knowledge":
        case "project.context.set":
        case "project.note.save":
        case "project.note.delete":
        case "project.memory.add":
        case "project.memory.decide":
          return finish({
            context: "",
            notes: [],
            memories: [],
          }) as MethodMap[M]["result"];

        case "repo.branches":
        case "repo.switch_branch":
          return finish({
            current: "main",
            branches: ["main"],
            dirty: false,
          }) as MethodMap[M]["result"];

        case "thread.list": {
          const { projectId } = params as { projectId: string };
          return finish({
            threads: clone(threadsOf(projectId)),
          }) as MethodMap[M]["result"];
        }

        case "thread.create_task": {
          const body = params as ThreadCreateTaskParams;
          const chatId = (body.threadId ?? "").replace(/^thread-/, "");
          const chat = chats.get(chatId);
          if (chat?.workspaceId == null) {
            throw new RpcRequestError(ErrorCode.NotFound, "Thread not found");
          }
          const detail = addFeature({
            workspaceId: chat.workspaceId,
            title: body.title,
            description: body.description,
            attachments: body.attachments ?? [],
          });
          chatOfFeature.set(detail.id, chat.id);
          const thread = threadsOf(`general-${chat.workspaceId}`).find((item) =>
            item.features.some((feature) => feature.id === detail.id),
          );
          return finish({
            thread: clone(thread),
            featureId: detail.id,
          }) as MethodMap[M]["result"];
        }

        case "feature.create": {
          const body = params as {
            workspaceId: string;
            title: string;
            description: string;
            attachments?: FeatureDetail["attachments"];
          };
          const detail = addFeature(body);
          return finish(clone(detail)) as MethodMap[M]["result"];
        }

        case "feature.brief": {
          const body = params as { featureId: string; version?: number | null };
          const found = requireFeature(body.featureId);
          const version =
            body.version == null
              ? found.versions.at(-1)
              : found.versions.find((item) => item.version === body.version);
          if (version === undefined) {
            throw new RpcRequestError(ErrorCode.NotFound, "missing brief");
          }
          return finish(clone(version)) as MethodMap[M]["result"];
        }

        case "feature.brief_versions": {
          const featureId = (params as { featureId: string }).featureId;
          return finish({
            versions: clone(requireFeature(featureId).versions),
          }) as MethodMap[M]["result"];
        }

        case "feature.brief_message": {
          requireFeature((params as { featureId: string }).featureId);
          return finish({
            accepted: briefMessageAccepted,
          }) as MethodMap[M]["result"];
        }

        case "feature.brief_approve": {
          const body = params as { featureId: string; version: number };
          const found = requireFeature(body.featureId);
          const latest = found.versions.at(-1);
          if (latest === undefined || latest.version !== body.version) {
            throw new RpcRequestError(
              ErrorCode.BriefVersionStale,
              "stale brief",
            );
          }
          const approved: BriefVersion = {
            ...latest,
            approvedAt: now,
          };
          found.versions = found.versions.map((item) =>
            item.version === approved.version ? approved : item,
          );
          found.detail = {
            ...found.detail,
            briefVersion: approved.version,
            briefApprovedVersion: approved.version,
            status: "waiting_for_user",
          };
          return finish(clone(approved)) as MethodMap[M]["result"];
        }

        case "inbox.list": {
          const featureId = (params as { featureId?: string | null }).featureId;
          const tasks = [...features.values()].flatMap((item) => item.tasks);
          return finish({
            tasks: clone(
              featureId == null
                ? tasks
                : tasks.filter((task) => task.featureId === featureId),
            ),
          }) as MethodMap[M]["result"];
        }

        case "task.respond": {
          const body = params as { id: string; text?: string | null };
          for (const item of features.values()) {
            const index = item.tasks.findIndex((task) => task.id === body.id);
            const task = index >= 0 ? item.tasks[index] : undefined;
            if (task === undefined) {
              continue;
            }
            const resolved: HumanTaskItem = {
              ...task,
              status: "resolved",
              response: {
                text: body.text ?? null,
                selectedOption: null,
                data: null,
              },
              resolvedAt: now,
            };
            item.tasks[index] = resolved;
            return finish({
              task: clone(resolved),
              featureStatus: item.detail.status,
              remainingPendingTasks: item.tasks.filter(
                (pending) => pending.status === "pending",
              ).length,
            }) as MethodMap[M]["result"];
          }
          throw new RpcRequestError(ErrorCode.NotFound, "missing task");
        }

        case "workflow.templates": {
          const repoId = (params as { repoId?: string | null }).repoId;
          const visible =
            repoId == null
              ? templates
              : templates.filter(
                  (template) =>
                    template.source === "builtin" || template.repoId === repoId,
                );
          return finish({
            templates: clone(visible),
          }) as MethodMap[M]["result"];
        }

        case "workflow.validate": {
          const yaml = (params as { yaml: string }).yaml;
          const result =
            validateHandler === null
              ? {
                  valid: true,
                  errors: [],
                  summary: {
                    name: "workflow",
                    description: "workflow",
                    steps: [],
                  },
                }
              : validateHandler(yaml);
          return finish(result) as MethodMap[M]["result"];
        }

        case "workflow.save_template": {
          const body = params as {
            repoId: string;
            name: string;
            yaml: string;
            overwrite?: boolean | null;
          };
          if (
            !/^[A-Za-z0-9_-]{1,64}$/.test(body.name) ||
            body.name.startsWith("-") ||
            body.name.includes("..")
          ) {
            throw new RpcRequestError(
              ErrorCode.InvalidParams,
              "invalid template name",
            );
          }
          const slug = body.name.toLowerCase();
          if (
            templates.some(
              (template) =>
                template.source === "repo" &&
                template.repoId === body.repoId &&
                template.id === slug,
            )
          ) {
            throw new RpcRequestError(
              ErrorCode.AlreadyExists,
              "template exists",
            );
          }
          const saved: WorkflowTemplateInfo = {
            id: slug,
            name: slug,
            description: "",
            source: "repo",
            repoId: body.repoId,
            yaml: body.yaml,
          };
          templates = [...templates, saved];
          return finish(clone(saved)) as MethodMap[M]["result"];
        }

        case "feature.apply_workflow": {
          const body = params as { featureId: string; yaml?: string | null };
          const found = requireFeature(body.featureId);
          if (body.yaml == null || body.yaml.length === 0) {
            throw new RpcRequestError(ErrorCode.InvalidParams, "yaml required");
          }
          const nameMatch = /^name:\s*"?([^"\n]+)"?/m.exec(body.yaml);
          found.detail = {
            ...found.detail,
            workflow: {
              name: nameMatch?.[1]?.trim() ?? "workflow",
              description: "applied",
              steps: [],
            },
          };
          return finish(clone(found.detail)) as MethodMap[M]["result"];
        }

        case "feature.start": {
          const featureId = (params as { featureId: string }).featureId;
          const found = requireFeature(featureId);
          if (found.detail.workflow == null) {
            throw new RpcRequestError(
              ErrorCode.FeatureNotReady,
              "workflow missing",
            );
          }
          found.detail = {
            ...found.detail,
            status: "running",
            currentStep: found.detail.workflow.steps[0]?.id ?? "developer",
            steps:
              found.detail.steps.length > 0
                ? found.detail.steps
                : [
                    {
                      id: "setter",
                      kind: "agent",
                      label: "Setter",
                      status: "done",
                      cycle: 1,
                    },
                  ],
          };
          return finish(clone(found.detail)) as MethodMap[M]["result"];
        }

        default:
          throw new RpcRequestError(
            ErrorCode.MethodNotFound,
            `Method ${method} not implemented in fake kernd`,
          );
      }
    },
  };

  return client;
}
