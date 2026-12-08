import {
  ConnectionLostError,
  type KerndClient,
  NotConnectedError,
} from "client";
import type { FeatureSummary } from "protocol-ts";
import type { I18nKey } from "../i18n";
import { waitForConnected } from "../kernd-connection";
import { mapKerndErrorToI18nKey, notifyChatsChanged } from "../kernd-data";
import type { FeatureAttachmentDraft } from "./attachments";

export interface TaskCreateInput {
  title: string;
  description: string;
  attachments: readonly FeatureAttachmentDraft[];
}

export interface UncertainTaskMatch {
  id: string;
  title: string;
  readableId: string;
}

/** Where the task goes. Without a thread or a project, to General. */
export interface TaskPlace {
  workspaceId: string;
  threadId: string | null;
  projectId: string | null;
}

export type TaskCreateOutcome =
  | { status: "created"; featureId: string }
  | { status: "failed"; messageKey: I18nKey }
  | {
      status: "uncertain";
      matches: UncertainTaskMatch[];
      pendingReconnect?: boolean;
    };

export function isUncertainTransportError(error: unknown): boolean {
  return (
    error instanceof ConnectionLostError || error instanceof NotConnectedError
  );
}

function toMatch(feature: FeatureSummary): UncertainTaskMatch {
  return {
    id: feature.id,
    title: feature.title,
    readableId: feature.readableId,
  };
}

export async function lookupUncertainTasks(
  client: KerndClient,
  workspaceId: string,
  title: string,
): Promise<UncertainTaskMatch[] | null> {
  if (client.getStatus() !== "connected") {
    return null;
  }
  try {
    const listed = await client.request("feature.list", { workspaceId });
    return listed.features
      .filter((feature) => feature.title === title)
      .map(toMatch);
  } catch (error) {
    if (isUncertainTransportError(error)) {
      return null;
    }
    return [];
  }
}

async function requestTask(
  client: KerndClient,
  place: TaskPlace,
  input: TaskCreateInput,
): Promise<string> {
  const body = {
    title: input.title,
    description: input.description,
    ...(input.attachments.length > 0
      ? { attachments: [...input.attachments] }
      : {}),
  };
  if (place.threadId === null && place.projectId === null) {
    const detail = await client.request("feature.create", {
      workspaceId: place.workspaceId,
      ...body,
    });
    return detail.id;
  }
  const thread = await client.request("thread.create_task", {
    ...(place.threadId !== null
      ? { threadId: place.threadId }
      : { projectId: place.projectId }),
    ...body,
  });
  return thread.feature?.id ?? "";
}

/**
 * Creates one task. A lost connection is not retried: the request has no
 * idempotency key, so the caller waits for reconnection, lists the workspace,
 * and lets the user open a task that may already exist.
 */
export async function createTask(
  client: KerndClient,
  place: TaskPlace,
  input: TaskCreateInput,
  options: { reconnectTimeoutMs?: number; signal?: AbortSignal } = {},
): Promise<TaskCreateOutcome> {
  try {
    const featureId = await requestTask(client, place, input);
    notifyChatsChanged();
    return { status: "created", featureId };
  } catch (error) {
    if (!isUncertainTransportError(error)) {
      return { status: "failed", messageKey: mapKerndErrorToI18nKey(error) };
    }
    const connected = await waitForConnected(client, {
      ...(options.reconnectTimeoutMs !== undefined
        ? { timeoutMs: options.reconnectTimeoutMs }
        : {}),
      ...(options.signal !== undefined ? { signal: options.signal } : {}),
    });
    if (!connected) {
      return { status: "uncertain", matches: [], pendingReconnect: true };
    }
    const matches = await lookupUncertainTasks(
      client,
      place.workspaceId,
      input.title,
    );
    if (matches === null) {
      return { status: "uncertain", matches: [], pendingReconnect: true };
    }
    return { status: "uncertain", matches };
  }
}
