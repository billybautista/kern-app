import {
  ConnectionLostError,
  type KerndClient,
  NotConnectedError,
} from "client";
import type { FeatureSummary } from "protocol-ts";
import type { I18nKey } from "../i18n";
import { waitForConnected } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";
import type { FeatureAttachmentDraft } from "./attachments";

export interface BuilderCreateInput {
  title: string;
  description: string;
  attachments: readonly FeatureAttachmentDraft[];
}

export interface UncertainFeatureMatch {
  id: string;
  title: string;
  readableId: string;
}

export type BuilderCreateOutcome =
  | { status: "created"; featureId: string }
  | { status: "failed"; messageKey: I18nKey }
  | {
      status: "uncertain";
      matches: UncertainFeatureMatch[];
      pendingReconnect?: boolean;
    };

export function isUncertainTransportError(error: unknown): boolean {
  return (
    error instanceof ConnectionLostError || error instanceof NotConnectedError
  );
}

function toMatch(feature: FeatureSummary): UncertainFeatureMatch {
  return {
    id: feature.id,
    title: feature.title,
    readableId: feature.readableId,
  };
}

export async function lookupUncertainFeatures(
  client: KerndClient,
  workspaceId: string,
  title: string,
): Promise<UncertainFeatureMatch[] | null> {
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

/**
 * Creates one feature. A lost connection is not retried: `feature.create` has
 * no idempotency key, so the caller waits for reconnection, lists the
 * workspace, and lets the user open a feature that may already exist.
 */
export async function createFeatureFromBuilder(
  client: KerndClient,
  workspaceId: string,
  input: BuilderCreateInput,
  options: { reconnectTimeoutMs?: number; signal?: AbortSignal } = {},
): Promise<BuilderCreateOutcome> {
  try {
    const detail = await client.request("feature.create", {
      workspaceId,
      title: input.title,
      description: input.description,
      ...(input.attachments.length > 0
        ? { attachments: [...input.attachments] }
        : {}),
    });
    return { status: "created", featureId: detail.id };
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
    const matches = await lookupUncertainFeatures(
      client,
      workspaceId,
      input.title,
    );
    if (matches === null) {
      return { status: "uncertain", matches: [], pendingReconnect: true };
    }
    return { status: "uncertain", matches };
  }
}
