import type { Backlog, ChatMessage } from "protocol-ts";
import { isProposal } from "./plan-history";

/**
 * The version the chat shows as the plan. While a new one is being prepared
 * (still empty), the last one with something to read stays instead of making
 * the plan vanish.
 */
export function shownVersion(
  versions: readonly Backlog[],
): Backlog | undefined {
  const latest = versions.at(-1);
  if (
    latest !== undefined &&
    latest.items.length === 0 &&
    (latest.phase ?? "tasks") === "tasks"
  ) {
    return (
      versions.findLast(
        (version) =>
          version.items.length > 0 || (version.phase ?? "tasks") !== "tasks",
      ) ?? latest
    );
  }
  return latest;
}

/**
 * The two plans the chat shows, each in its own card: what to build (the
 * Features Plan) and, once the workflow is confirmed, how (the Technical Plan,
 * those features with their tasks).
 */
export type PlanPart = "features" | "technical";

/** The plan a version belongs to; the workflow step has its own card. */
export function partOf(version: Backlog): PlanPart | null {
  switch (version.phase ?? "tasks") {
    case "understanding":
      return "features";
    case "workflow":
      return null;
    default:
      return "technical";
  }
}

/** The version a plan's card shows: its last one with something to read. */
export function partVersion(
  versions: readonly Backlog[],
  part: PlanPart,
): Backlog | undefined {
  return versions.findLast((version) =>
    part === "features"
      ? partOf(version) === "features" && version.understanding != null
      : partOf(version) === "technical" && version.items.length > 0,
  );
}

/** Where each version of the plan sits in the conversation. */
export interface PlanAnchors {
  /**
   * The message each plan on screen follows. Null when nothing was said after
   * it, or it has nothing yet: it closes the conversation.
   */
  current: Readonly<Record<PlanPart, string | null>>;
  /**
   * The earlier proposals of each plan, each after the message it came after.
   */
  earlier: ReadonlyMap<string, readonly Backlog[]>;
}

/**
 * Places each plan where it was proposed: after the last message older than
 * it, so what was said about it afterwards reads below it and a new version
 * shows up as a new plan further down.
 */
export function planAnchors(
  versions: readonly Backlog[],
  messages: readonly ChatMessage[],
): PlanAnchors {
  const ordered = messages.toSorted((a, b) => a.seq - b.seq);
  const times = ordered.map((message) => Date.parse(message.createdAt));
  const last = ordered.length - 1;
  // Undefined when the version is older than every message loaded: its place
  // is in history not on screen yet.
  const anchorOf = (version: Backlog): number | undefined => {
    const created = Date.parse(version.createdAt);
    const index = times.findLastIndex((time) => time <= created);
    return index < 0 ? undefined : index;
  };

  // A plan sits where its last proposal came: confirming a step stores a copy
  // for the next one, which is the same plan and does not move it.
  const shownOf = (part: PlanPart) =>
    versions.findLast(
      (version) => partOf(version) === part && isProposal(version),
    ) ?? partVersion(versions, part);
  const placeOf = (part: PlanPart): string | null => {
    const shown = shownOf(part);
    const at = shown === undefined ? undefined : anchorOf(shown);
    return at === undefined || at === last ? null : (ordered[at]?.id ?? null);
  };
  const shown = {
    features: shownOf("features"),
    technical: shownOf("technical"),
  };

  const earlier = new Map<string, Backlog[]>();
  for (const version of versions) {
    const part = partOf(version);
    const current = part === null ? undefined : shown[part];
    if (
      current === undefined ||
      version.version >= current.version ||
      !isProposal(version)
    ) {
      continue;
    }
    const at = anchorOf(version);
    const id = at === undefined ? undefined : ordered[at]?.id;
    if (id !== undefined) {
      earlier.set(id, [...(earlier.get(id) ?? []), version]);
    }
  }
  return {
    current: { features: placeOf("features"), technical: placeOf("technical") },
    earlier,
  };
}
