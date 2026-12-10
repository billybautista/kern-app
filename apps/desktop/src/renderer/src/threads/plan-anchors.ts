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

/** Where each version of the plan sits in the conversation. */
export interface PlanAnchors {
  /**
   * The message the plan on screen follows. Null when nothing was said after
   * it: it closes the conversation, as before.
   */
  current: string | null;
  /**
   * The earlier proposals of the step the plan is in, each after the message
   * it came after.
   */
  earlier: ReadonlyMap<string, readonly Backlog[]>;
}

/**
 * Places the plan where it was proposed: after the last message older than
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

  // The plan sits where its last proposal came: confirming a step stores a
  // copy for the next one, which is the same plan and does not move it.
  const shown = versions.findLast(isProposal) ?? shownVersion(versions);
  const shownAt = shown === undefined ? undefined : anchorOf(shown);
  const current =
    shownAt === undefined || shownAt === last
      ? null
      : (ordered[shownAt]?.id ?? null);

  const earlier = new Map<string, Backlog[]>();
  for (const version of versions) {
    if (
      shown === undefined ||
      version.version >= shown.version ||
      !isProposal(version) ||
      // An earlier step was confirmed, not replaced: the plan still shows it.
      (version.phase ?? "tasks") !== (shown.phase ?? "tasks")
    ) {
      continue;
    }
    const at = anchorOf(version);
    const id = at === undefined ? undefined : ordered[at]?.id;
    if (id !== undefined) {
      earlier.set(id, [...(earlier.get(id) ?? []), version]);
    }
  }
  return { current, earlier };
}
