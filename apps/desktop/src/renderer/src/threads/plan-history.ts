import type { Backlog } from "protocol-ts";

/**
 * Whether a version is something the user was shown to read: Kern also stores
 * versions that only move the plan to its next step, a workflow it chooses on
 * its way to the tasks (which the tasks version shows with them), and one for
 * each change to an agent's model or rules, which changes the workflow, not
 * the plan.
 */
export function isProposal(version: Backlog): boolean {
  if (version.edit?.type === "advised" || version.edit?.type === "ruled") {
    return false;
  }
  switch (version.phase ?? "tasks") {
    case "understanding":
      return version.understanding != null;
    case "workflow":
      return false;
    default:
      return version.items.length > 0;
  }
}

/**
 * The earlier versions of the step the plan is in, newest first, each with the
 * number the user knows it by: the first proposal of the tasks is version 1
 * even when Kern stored steps before it.
 */
export function planHistory(
  versions: readonly Backlog[],
  current: Backlog,
): { number: number; previous: { number: number; version: Backlog }[] } {
  const phase = current.phase ?? "tasks";
  const same = versions.filter(
    (version) =>
      version.version <= current.version &&
      (version.phase ?? "tasks") === phase &&
      (isProposal(version) || version.version === current.version),
  );
  const numbered = same.map((version, index) => ({
    number: index + 1,
    version,
  }));
  return {
    number: numbered.length,
    previous: numbered
      .filter((entry) => entry.version.version < current.version)
      .reverse(),
  };
}
