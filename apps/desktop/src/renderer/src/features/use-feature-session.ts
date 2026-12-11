import { RpcRequestError } from "client";
import {
  type AgentEventInfo,
  type BriefVersion,
  ErrorCode,
  type FeatureDetail,
  type FeatureSetTaskModelResult,
  type HumanTaskItem,
  type TaskRespondResult,
} from "protocol-ts";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  applyTurnClock,
  emptyLiveTurn,
  type LiveTurn,
  reduceTurnEvent,
} from "../chat/live-turn";
import type { I18nKey } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { acquireTopic, mapKerndErrorToI18nKey } from "../kernd-data";

function deltaTextFromAgentPayload(payload: unknown): string | null {
  if (
    typeof payload === "object" &&
    payload !== null &&
    "type" in payload &&
    payload.type === "message_delta" &&
    "text" in payload &&
    typeof payload.text === "string"
  ) {
    return payload.text;
  }
  return null;
}

export interface FeatureSession {
  feature: FeatureDetail | null;
  /** When `feature.durations` was read; the clock extends it while running. */
  syncedAt: number;
  /** What the agent is doing now, from `feature.event`. */
  live: LiveTurn;
  missing: boolean;
  loading: boolean;
  /** The brief the task works on; `null` while it loads or if it has none. */
  brief: BriefVersion | null;
  tasks: HumanTaskItem[];
  streamText: string;
  errorKey: I18nKey | null;
  replaceFeature: (detail: FeatureDetail) => void;
  applyTaskResult: (result: TaskRespondResult) => void;
  applyTaskModel: (result: FeatureSetTaskModelResult) => void;
}

function agentEventFromPayload(payload: unknown): AgentEventInfo | null {
  if (
    typeof payload === "object" &&
    payload !== null &&
    "type" in payload &&
    typeof payload.type === "string"
  ) {
    // The engine sends the events with snake_case fields.
    return Object.fromEntries(
      Object.entries(payload).map(([key, value]) => [
        key.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase()),
        value,
      ]),
    ) as AgentEventInfo;
  }
  return null;
}

const DETAIL_EVENT_KINDS = new Set([
  "step_started",
  "step_finished",
  "step_failed",
  "delivery",
  "worktree",
  "escalation",
  "review_fix",
  "taskSizePromoted",
]);

export function useFeatureSession(featureId: string): FeatureSession {
  const client = getKerndClient();
  const [feature, setFeatureState] = useState<FeatureDetail | null>(null);
  const [syncedAt, setSyncedAt] = useState(() => Date.now());
  const [live, setLiveState] = useState<LiveTurn>(emptyLiveTurn);
  const liveRef = useRef(live);
  const [missing, setMissing] = useState(false);
  const [loading, setLoading] = useState(true);
  const [brief, setBrief] = useState<BriefVersion | null>(null);
  const [tasks, setTasks] = useState<HumanTaskItem[]>([]);
  const [streamText, setStreamText] = useState("");
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);

  const setFeature = useCallback(
    (
      next:
        | FeatureDetail
        | null
        | ((current: FeatureDetail | null) => FeatureDetail | null),
    ): void => {
      if (typeof next !== "function" && next !== null) {
        setSyncedAt(Date.now());
      }
      setFeatureState(next);
    },
    [],
  );
  // The ref moves at once: several events can arrive before the next render.
  const setLive = useCallback((change: (current: LiveTurn) => LiveTurn) => {
    liveRef.current = change(liveRef.current);
    setLiveState(liveRef.current);
  }, []);
  const detailSeqRef = useRef(0);
  const detailBusyRef = useRef(false);
  const detailAgainRef = useRef(false);
  const generationRef = useRef(0);
  const featureIdRef = useRef(featureId);
  const featureRef = useRef<FeatureDetail | null>(feature);
  featureIdRef.current = featureId;
  featureRef.current = feature;

  const reload = useCallback(async () => {
    const generation = generationRef.current + 1;
    generationRef.current = generation;
    const currentId = featureId;
    const isInitialLoad = featureRef.current === null;
    if (isInitialLoad) {
      setLoading(true);
      setMissing(false);
    }
    try {
      const detail = await client.request("feature.get", {
        featureId: currentId,
      });
      if (
        generation !== generationRef.current ||
        featureIdRef.current !== currentId
      ) {
        return;
      }
      const [briefResult, inboxResult] = await Promise.all([
        // A task without a brief shows none; the rest of the view still loads.
        client
          .request("feature.brief", { featureId: currentId })
          .catch(() => null),
        client.request("inbox.list", { featureId: currentId }),
      ]);
      if (
        generation !== generationRef.current ||
        featureIdRef.current !== currentId
      ) {
        return;
      }
      featureRef.current = detail;
      setFeature(detail);
      setMissing(false);
      setBrief(briefResult);
      setTasks(
        inboxResult.tasks.filter((task) => task.featureId === currentId),
      );
      setErrorKey(null);
    } catch (error: unknown) {
      if (
        generation !== generationRef.current ||
        featureIdRef.current !== currentId
      ) {
        return;
      }
      if (
        error instanceof RpcRequestError &&
        error.code === ErrorCode.NotFound
      ) {
        featureRef.current = null;
        setFeature(null);
        setMissing(true);
        return;
      }
      setErrorKey(mapKerndErrorToI18nKey(error));
    } finally {
      if (generation === generationRef.current && isInitialLoad) {
        setLoading(false);
      }
    }
  }, [client, featureId, setFeature]);

  const refreshDetail = useCallback(async () => {
    if (detailBusyRef.current) {
      detailAgainRef.current = true;
      return;
    }
    detailBusyRef.current = true;
    const currentId = featureIdRef.current;
    detailSeqRef.current += 1;
    const seq = detailSeqRef.current;
    try {
      const detail = await client.request("feature.get", {
        featureId: currentId,
      });
      if (seq === detailSeqRef.current && featureIdRef.current === currentId) {
        featureRef.current = detail;
        setFeature(detail);
      }
    } catch {
      // The next event or reconnect refreshes again.
    } finally {
      detailBusyRef.current = false;
      if (detailAgainRef.current) {
        detailAgainRef.current = false;
        void refreshDetail();
      }
    }
  }, [client, setFeature]);

  useEffect(() => {
    featureRef.current = null;
    setFeature(null);
    setLive(emptyLiveTurn);
    setMissing(false);
    setLoading(true);
    setBrief(null);
    setTasks([]);
    setStreamText("");
    setErrorKey(null);
    void reload();
  }, [reload, setFeature, setLive]);

  useEffect(() => {
    const currentId = featureId;
    const unsubscribeTopic = acquireTopic(client, `feature:${currentId}`);
    const unsubscribeEvent = client.on("feature.event", (params) => {
      if (
        params.featureId !== currentId ||
        featureIdRef.current !== currentId
      ) {
        return;
      }
      if (params.kind === "agent_event") {
        // An event of a turn that is not in view changes nothing.
        const followed = liveRef.current.turnId;
        if (
          params.turnId != null &&
          followed !== null &&
          params.turnId !== followed
        ) {
          return;
        }
        const delta = deltaTextFromAgentPayload(params.payload);
        if (delta !== null && delta.length > 0) {
          setStreamText((current) => `${current}${delta}`);
        }
        const agentEvent = agentEventFromPayload(params.payload);
        if (agentEvent !== null) {
          // Agent requests become human tasks, shown in the inbox, not here.
          setLive((current) => {
            try {
              return {
                ...reduceTurnEvent(current, agentEvent, params.turnId),
                permissions: [],
              };
            } catch {
              // An event with an unexpected shape must not take the view down.
              return current;
            }
          });
        }
        return;
      }
      if (params.kind === "step_started") {
        setLive(emptyLiveTurn);
      }
      if (DETAIL_EVENT_KINDS.has(params.kind)) {
        void refreshDetail();
      }
    });
    const unsubscribeActivity = client.on("turn.activity", (params) => {
      if (params.featureId === currentId) {
        setLive((current) => applyTurnClock(current, params));
      }
    });
    const unsubscribeIdle = client.on("turn.idle", (params) => {
      if (params.featureId === currentId) {
        setLive((current) =>
          applyTurnClock(current, { ...params, state: "idle" }),
        );
      }
    });
    const unsubscribeUpdated = client.on("feature.updated", (params) => {
      if (params.feature.id !== currentId) {
        return;
      }
      const summary = params.feature;
      setSyncedAt(Date.now());
      setFeature((current) => {
        if (current === null) {
          return current;
        }
        return {
          ...current,
          title: summary.title,
          status: summary.status,
          updatedAt: summary.updatedAt,
          readableId: summary.readableId,
          ...(summary.currentStep !== undefined
            ? { currentStep: summary.currentStep }
            : {}),
        };
      });
      void refreshDetail();
    });
    const unsubscribeCreated = client.on("task.created", (params) => {
      if (params.task.featureId !== currentId) {
        return;
      }
      setTasks((current) => {
        const without = current.filter((task) => task.id !== params.task.id);
        return [...without, params.task];
      });
    });
    const unsubscribeResolved = client.on("task.resolved", (params) => {
      if (params.task.featureId !== currentId) {
        return;
      }
      setTasks((current) =>
        current.map((task) =>
          task.id === params.task.id ? params.task : task,
        ),
      );
      setSyncedAt(Date.now());
      setFeature((current) =>
        current === null
          ? current
          : { ...current, status: params.featureStatus },
      );
      void refreshDetail();
    });
    let sawDisconnect = client.getStatus() !== "connected";
    const unsubscribeStatus = client.onStatus((status) => {
      if (
        status === "reconnecting" ||
        status === "down" ||
        status === "connecting"
      ) {
        sawDisconnect = true;
        return;
      }
      if (
        status === "connected" &&
        sawDisconnect &&
        featureIdRef.current === currentId
      ) {
        sawDisconnect = false;
        setStreamText("");
        // The end of the turn in view may have been missed.
        setLive(emptyLiveTurn);
        void reload();
      }
    });
    return () => {
      unsubscribeEvent();
      unsubscribeActivity();
      unsubscribeIdle();
      unsubscribeUpdated();
      unsubscribeCreated();
      unsubscribeResolved();
      unsubscribeStatus();
      unsubscribeTopic();
    };
  }, [client, featureId, refreshDetail, reload, setFeature, setLive]);

  const replaceFeature = useCallback(
    (detail: FeatureDetail) => {
      if (detail.id !== featureIdRef.current) {
        return;
      }
      featureRef.current = detail;
      setFeature(detail);
    },
    [setFeature],
  );

  const applyTaskResult = useCallback(
    (result: TaskRespondResult) => {
      setTasks((current) =>
        current.map((item) =>
          item.id === result.task.id ? result.task : item,
        ),
      );
      setSyncedAt(Date.now());
      setFeature((current) =>
        current === null
          ? current
          : { ...current, status: result.featureStatus },
      );
    },
    [setFeature],
  );

  const applyTaskModel = useCallback(
    (result: FeatureSetTaskModelResult) => {
      const changed = result.task;
      setFeature((current) =>
        current === null || current.tasks === undefined
          ? current
          : {
              ...current,
              tasks: current.tasks.map((item) =>
                item.id === changed.id && item.repoId === changed.repoId
                  ? changed
                  : item,
              ),
            },
      );
    },
    [setFeature],
  );

  return {
    feature,
    syncedAt,
    live,
    missing,
    loading,
    brief,
    tasks,
    streamText,
    errorKey,
    replaceFeature,
    applyTaskResult,
    applyTaskModel,
  };
}
