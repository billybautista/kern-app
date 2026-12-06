import type {
  AgentEventInfo,
  AgentFileChangeKindInfo,
  AgentRequestKindInfo,
} from "protocol-ts";

export interface ToolEntry {
  callId: string;
  name: string;
  status: "running" | "done" | "error";
  inputText: string | null;
  outputText: string | null;
}

export interface FileEntry {
  path: string;
  kind: AgentFileChangeKindInfo;
}

export interface PermissionEntry {
  requestId: string;
  kind: AgentRequestKindInfo;
  title: string;
  details: string | null;
  decision: "allow" | "deny" | null;
  error: boolean;
}

export interface MetricsState {
  inputTokens: number | null;
  outputTokens: number | null;
  cacheReadTokens: number | null;
  cacheWriteTokens: number | null;
  costUsd: number | null;
}

export interface LiveTurn {
  draftText: string;
  tools: ToolEntry[];
  files: FileEntry[];
  permissions: PermissionEntry[];
  metrics: MetricsState;
  failedMessage: string | null;
}

export function emptyMetrics(): MetricsState {
  return {
    inputTokens: null,
    outputTokens: null,
    cacheReadTokens: null,
    cacheWriteTokens: null,
    costUsd: null,
  };
}

export function emptyLiveTurn(): LiveTurn {
  return {
    draftText: "",
    tools: [],
    files: [],
    permissions: [],
    metrics: emptyMetrics(),
    failedMessage: null,
  };
}

export function liveTurnHasDetail(live: LiveTurn): boolean {
  return (
    live.draftText.length > 0 ||
    live.tools.length > 0 ||
    live.files.length > 0 ||
    live.permissions.length > 0 ||
    live.failedMessage !== null ||
    live.metrics.inputTokens !== null ||
    live.metrics.outputTokens !== null ||
    live.metrics.cacheReadTokens !== null ||
    live.metrics.cacheWriteTokens !== null ||
    live.metrics.costUsd !== null
  );
}

export function formatUnknown(value: unknown): string | null {
  if (value === undefined || value === null) {
    return null;
  }
  if (typeof value === "string") {
    return value;
  }
  try {
    const encoded = JSON.stringify(value, null, 2);
    return encoded ?? null;
  } catch {
    return null;
  }
}

function mergeMetric(
  current: number | null,
  incoming: number | null | undefined,
): number | null {
  return typeof incoming === "number" ? incoming : current;
}

export function reduceLiveTurn(
  state: LiveTurn,
  event: AgentEventInfo,
): LiveTurn {
  switch (event.type) {
    case "message_delta":
      return { ...state, draftText: state.draftText + event.text };
    case "message":
      if (event.role !== "assistant") {
        return state;
      }
      return { ...state, draftText: event.text };
    case "tool_started": {
      const next = state.tools.filter((tool) => tool.callId !== event.callId);
      next.push({
        callId: event.callId,
        name: event.name,
        status: "running",
        inputText: formatUnknown(event.input),
        outputText: null,
      });
      return { ...state, tools: next };
    }
    case "tool_finished": {
      const existing = state.tools.find((tool) => tool.callId === event.callId);
      const finished: ToolEntry = {
        callId: event.callId,
        name: event.name || existing?.name || event.callId,
        status: event.isError === true ? "error" : "done",
        inputText: existing?.inputText ?? null,
        outputText: formatUnknown(event.output),
      };
      const next = state.tools.filter((tool) => tool.callId !== event.callId);
      next.push(finished);
      return { ...state, tools: next };
    }
    case "file_changed": {
      const next = state.files.filter((file) => file.path !== event.path);
      next.push({ path: event.path, kind: event.kind });
      return { ...state, files: next };
    }
    case "request": {
      if (
        state.permissions.some((item) => item.requestId === event.requestId)
      ) {
        return state;
      }
      return {
        ...state,
        permissions: [
          ...state.permissions,
          {
            requestId: event.requestId,
            kind: event.kind,
            title: event.title,
            details: event.details ?? null,
            decision: null,
            error: false,
          },
        ],
      };
    }
    case "usage":
      return {
        ...state,
        metrics: {
          inputTokens: mergeMetric(
            state.metrics.inputTokens,
            event.inputTokens,
          ),
          outputTokens: mergeMetric(
            state.metrics.outputTokens,
            event.outputTokens,
          ),
          cacheReadTokens: mergeMetric(
            state.metrics.cacheReadTokens,
            event.cacheReadTokens,
          ),
          cacheWriteTokens: mergeMetric(
            state.metrics.cacheWriteTokens,
            event.cacheWriteTokens,
          ),
          costUsd: mergeMetric(state.metrics.costUsd, event.costUsd),
        },
      };
    case "turn_completed":
      if (event.finalText.length === 0) {
        return state;
      }
      return { ...state, draftText: event.finalText };
    case "turn_failed":
      return { ...state, failedMessage: event.message };
    case "session_started":
      return state;
    default:
      return state;
  }
}

export function markPermissionDecision(
  state: LiveTurn,
  requestId: string,
  decision: "allow" | "deny",
): LiveTurn {
  return {
    ...state,
    permissions: state.permissions.map((permission) =>
      permission.requestId === requestId
        ? { ...permission, decision, error: false }
        : permission,
    ),
  };
}

export function markPermissionError(
  state: LiveTurn,
  requestId: string,
): LiveTurn {
  return {
    ...state,
    permissions: state.permissions.map((permission) =>
      permission.requestId === requestId
        ? { ...permission, error: true, decision: null }
        : permission,
    ),
  };
}
