import {
  type ConnectionStatus,
  type KerndClient,
  NotConnectedError,
  RpcRequestError,
} from "client";
import {
  type DetectedRepository,
  ErrorCode,
  type MethodMap,
  type MethodName,
  type NotificationMap,
  type NotificationName,
  type ProviderInfo,
  type RepositoryConfig,
  type Topic,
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
    models: [{ id: "default", name: "Default", isDefault: true }],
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

  const roleSettings = new Map<string, Record<string, unknown>>();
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

      if (status !== "connected") {
        throw new NotConnectedError();
      }

      const now = "2026-01-01T00:00:00Z";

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
            repositories: updatedRepos,
            updatedAt: now,
          };
          workspaces.set(next.id, next);
          return clone(next) as MethodMap[M]["result"];
        }

        case "settings.get": {
          const workspaceId = (params as { workspaceId: string }).workspaceId;
          return {
            roles: roleSettings.get(workspaceId) ?? {},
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
          roleSettings.set(body.workspaceId, body.roles);
          return { roles: body.roles } as MethodMap[M]["result"];
        }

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
          throw new RpcRequestError(ErrorCode.NotFound, "missing feature");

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
