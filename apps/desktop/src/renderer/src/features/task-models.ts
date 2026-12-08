import type { FeatureTaskInfo, ProviderInfo } from "protocol-ts";
import type { Locale } from "../i18n/i18n-keys";
import { groupTasksByRepo, type PlanView } from "./follow-model";

export function providerName(
  providers: readonly ProviderInfo[],
  id: string,
): string {
  return providers.find((provider) => provider.id === id)?.name ?? id;
}

/** `null` when the task uses the provider's default model. */
export function modelName(
  providers: readonly ProviderInfo[],
  providerId: string,
  model: string | null | undefined,
): string | null {
  if (model === null || model === undefined || model.length === 0) {
    return null;
  }
  const provider = providers.find((item) => item.id === providerId);
  return provider?.models.find((item) => item.id === model)?.name ?? model;
}

/** The engine refuses to change a task that finished. */
export function taskModelEditable(task: FeatureTaskInfo): boolean {
  return task.status !== "done";
}

export interface TaskRetryNote {
  attempts: number;
  escalated: boolean;
}

export function taskRetryNote(task: FeatureTaskInfo): TaskRetryNote | null {
  const attempts = task.attempts ?? 0;
  const escalated = task.escalated === true;
  return attempts > 0 || escalated ? { attempts, escalated } : null;
}

export interface LimitReset {
  time: string;
  /** Set only when the reset is not today. */
  day: string | null;
}

export function formatLimitReset(
  resetAt: string,
  now: Date,
  locale: Locale,
): LimitReset | null {
  const reset = new Date(resetAt);
  if (Number.isNaN(reset.getTime())) {
    return null;
  }
  const time = new Intl.DateTimeFormat(locale, {
    hour: "2-digit",
    minute: "2-digit",
  }).format(reset);
  const sameDay =
    reset.getFullYear() === now.getFullYear() &&
    reset.getMonth() === now.getMonth() &&
    reset.getDate() === now.getDate();
  const day = sameDay
    ? null
    : new Intl.DateTimeFormat(locale, {
        day: "numeric",
        month: "long",
      }).format(reset);
  return { time, day };
}

export function plannedTaskKey(repoName: string, taskId: string): string {
  return `${repoName}\u0000${taskId}`;
}

/**
 * The plan names repositories and `feature.planned_tasks` uses ids, each in its
 * own order, and task ids repeat between repositories. A repository is matched
 * by the ids and titles of its tasks. When two are identical neither matches:
 * it is better to show no model than to change the one of another repository.
 */
export function plannedTaskLookup(
  plan: PlanView,
  planned: readonly FeatureTaskInfo[],
): Map<string, FeatureTaskInfo> {
  const groups = groupTasksByRepo(planned);
  const lookup = new Map<string, FeatureTaskInfo>();
  for (const repo of plan.repos) {
    const matches = groups.filter((group) =>
      repo.tasks.every((task) =>
        group.tasks.some(
          (item) => item.id === task.id && item.title === task.title,
        ),
      ),
    );
    const [group] = matches;
    if (group === undefined || matches.length > 1) {
      continue;
    }
    for (const task of repo.tasks) {
      const found = group.tasks.find((item) => item.id === task.id);
      if (found !== undefined) {
        lookup.set(plannedTaskKey(repo.repo, task.id), found);
      }
    }
  }
  return lookup;
}
