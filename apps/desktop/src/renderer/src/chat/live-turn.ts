import type {
  AgentEventInfo,
  AgentFileChangeKindInfo,
  AgentRequestKindInfo,
  PlanEntryInfo,
  TurnLiveState,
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

/** The clock of the turn, as the daemon reports it. */
export interface TurnClock {
  turnId: string;
  elapsedSeconds: number;
  idleSeconds: number;
  state: TurnLiveState;
}

export interface LiveTurn {
  /** The turn this view follows. Events of other turns are ignored. */
  turnId: string | null;
  clock: TurnClock | null;
  /** Summary blocks that are complete. */
  reasoningText: string;
  /** The block being written. */
  reasoningDraft: string;
  plan: PlanEntryInfo[];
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
    turnId: null,
    clock: null,
    reasoningText: "",
    reasoningDraft: "",
    plan: [],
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
    live.clock !== null ||
    reasoningOf(live).length > 0 ||
    live.plan.length > 0 ||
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

export function reasoningOf(live: LiveTurn): string {
  return joinBlocks(live.reasoningText, live.reasoningDraft);
}

function joinBlocks(done: string, next: string): string {
  if (done.length === 0 || next.length === 0) {
    return done + next;
  }
  return `${done.trimEnd()}\n\n${next}`;
}

/** Applies an event of `turnId`, unless the view follows another turn. */
export function reduceTurnEvent(
  state: LiveTurn,
  event: AgentEventInfo,
  turnId?: string | null,
): LiveTurn {
  if (turnId == null) {
    return reduceLiveTurn(state, event);
  }
  if (state.turnId !== null && state.turnId !== turnId) {
    return state;
  }
  return { ...reduceLiveTurn(state, event), turnId };
}

/**
 * Applies a clock of the daemon. Another turn takes over only when the one in
 * view is over.
 */
export function applyTurnClock(state: LiveTurn, clock: TurnClock): LiveTurn {
  if (state.turnId !== null && state.turnId !== clock.turnId) {
    const busy = state.clock !== null && state.clock.state !== "finished";
    if (busy || clock.state === "finished") {
      return state;
    }
    return { ...emptyLiveTurn(), turnId: clock.turnId, clock };
  }
  if (state.clock?.state === "finished") {
    return state;
  }
  return { ...state, turnId: clock.turnId, clock };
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
    case "reasoning_delta":
      return { ...state, reasoningDraft: state.reasoningDraft + event.text };
    case "reasoning":
      return {
        ...state,
        reasoningText: joinBlocks(state.reasoningText, event.text),
        reasoningDraft: "",
      };
    case "plan_updated":
      return { ...state, plan: event.entries };
    case "command_output_delta": {
      const running = state.tools.some((tool) => tool.callId === event.callId);
      const tools: ToolEntry[] = running
        ? state.tools.map((tool) =>
            tool.callId === event.callId
              ? { ...tool, outputText: (tool.outputText ?? "") + event.text }
              : tool,
          )
        : [
            ...state.tools,
            {
              callId: event.callId,
              name: event.callId,
              status: "running",
              inputText: null,
              outputText: event.text,
            },
          ];
      return { ...state, tools };
    }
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
