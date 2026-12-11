import type {
  FeatureStatus,
  FeatureStepInfo,
  FeatureTaskInfo,
  HumanTaskItem,
} from "protocol-ts";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.filter((item): item is string => typeof item === "string");
}

export interface StepProgress {
  done: number;
  total: number;
  percent: number;
}

/**
 * Counts each step id once, at its latest cycle, so a step that runs again
 * after a rewind does not make the bar go backwards.
 *
 * Finished tasks add a fraction of the step that runs them, only while it
 * runs: a finished step is already a whole one. A repair runs the same step
 * again with every task done, and there the tasks say nothing about progress.
 */
export function stepProgress(
  steps: readonly FeatureStepInfo[],
  tasks: readonly FeatureTaskInfo[] = [],
): StepProgress {
  const latest = new Map<string, FeatureStepInfo>();
  for (const step of steps) {
    const current = latest.get(step.id);
    if (current === undefined || step.cycle >= current.cycle) {
      latest.set(step.id, step);
    }
  }
  const total = latest.size;
  let done = 0;
  let fraction = 0;
  for (const step of latest.values()) {
    if (step.status === "done" || step.status === "skipped") {
      done += 1;
    } else if (step.status === "running") {
      const own = taskCount(tasks.filter((task) => task.stepId === step.id));
      if (own.total > 0 && (step.cycle === 1 || own.done < own.total)) {
        fraction += own.done / own.total;
      }
    }
  }
  if (total === 0) {
    return { done, total, percent: 0 };
  }
  const percent = Math.min(100, Math.floor(((done + fraction) * 100) / total));
  return { done, total, percent };
}

export interface TaskCount {
  done: number;
  total: number;
}

export function taskCount(tasks: readonly FeatureTaskInfo[]): TaskCount {
  return {
    done: tasks.filter((task) => task.status === "done").length,
    total: tasks.length,
  };
}

export interface RepoTaskGroup {
  repoId: string;
  tasks: FeatureTaskInfo[];
}

/** Groups by repo keeping the engine's order; the first repo appears first. */
export function groupTasksByRepo(
  tasks: readonly FeatureTaskInfo[],
): RepoTaskGroup[] {
  const groups: RepoTaskGroup[] = [];
  for (const task of tasks) {
    const group = groups.find((item) => item.repoId === task.repoId);
    if (group === undefined) {
      groups.push({ repoId: task.repoId, tasks: [task] });
    } else {
      group.tasks.push(task);
    }
  }
  return groups;
}

/** Execution time counts only while the feature runs; any other status freezes it. */
export function liveExecutionMs(
  baseMs: number,
  status: FeatureStatus,
  syncedAtMs: number,
  nowMs: number,
): number {
  if (status !== "running") {
    return baseMs;
  }
  return baseMs + Math.max(0, nowMs - syncedAtMs);
}

export function formatDuration(totalMs: number): string {
  const seconds = Math.max(0, Math.floor(totalMs / 1000));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  const two = (value: number): string => String(value).padStart(2, "0");
  return hours > 0
    ? `${hours}:${two(minutes)}:${two(rest)}`
    : `${two(minutes)}:${two(rest)}`;
}

export interface FeatureActionAvailability {
  pause: boolean;
  resume: boolean;
  cancel: boolean;
}

/**
 * Mirrors the transitions of `crates/core/src/state_machine.rs`. A blocked
 * feature resumes only when the engine blocked it at a cycle cap; any other
 * block answers with an invalid-state error that the UI shows.
 */
export function featureActions(
  status: FeatureStatus,
): FeatureActionAvailability {
  return {
    pause: status === "running" || status === "waiting_for_user",
    resume:
      status === "paused" || status === "interrupted" || status === "blocked",
    cancel:
      status === "running" ||
      status === "waiting_for_user" ||
      status === "paused" ||
      status === "blocked" ||
      status === "interrupted",
  };
}

/**
 * A task that waits on a permission request can run its step again: the engine
 * drops the request and the agent asks anew. Other waits need an answer.
 */
export function canRetryWaitingStep(
  status: FeatureStatus,
  pending: readonly HumanTaskItem[],
): boolean {
  return (
    status === "waiting_for_user" &&
    pending.some((task) => task.kind === "permission")
  );
}

/**
 * Returns the content of the closing ```json fence of a task description,
 * or null. The opener is the last one at line start; JSON strings cannot hold
 * a real newline, so a fence inside a string never matches.
 */
export function extractTrailingJson(markdown: string): {
  intro: string;
  json: string;
} | null {
  const opener = markdown.lastIndexOf("```json\n");
  if (opener < 0 || (opener > 0 && markdown[opener - 1] !== "\n")) {
    return null;
  }
  const body = markdown.slice(opener + "```json\n".length).trimEnd();
  if (!body.endsWith("```")) {
    return null;
  }
  return {
    intro: markdown.slice(0, opener).trim(),
    json: body.slice(0, -3).trimEnd(),
  };
}

export interface DeliveryFileChange {
  path: string;
  status: string;
  additions: number | null;
  deletions: number | null;
}

export interface DeliveryRepoProposal {
  repoId: string;
  repoName: string;
  commitMessage: string;
  prTitle: string;
  prBody: string;
  changes: DeliveryFileChange[];
}

export interface DeliveryProposal {
  intro: string;
  repos: DeliveryRepoProposal[];
}

function parseFileChange(value: unknown): DeliveryFileChange | null {
  if (!isRecord(value) || typeof value.path !== "string") {
    return null;
  }
  return {
    path: value.path,
    status: typeof value.status === "string" ? value.status : "",
    additions: typeof value.additions === "number" ? value.additions : null,
    deletions: typeof value.deletions === "number" ? value.deletions : null,
  };
}

/** Returns null when the block is missing or malformed: the caller falls back to the Markdown. */
export function parseDeliveryProposal(
  markdown: string,
): DeliveryProposal | null {
  const block = extractTrailingJson(markdown);
  if (block === null) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(block.json);
  } catch {
    return null;
  }
  if (!isRecord(parsed) || !Array.isArray(parsed.repos)) {
    return null;
  }
  if (parsed.repos.length === 0) {
    return null;
  }
  const repos: DeliveryRepoProposal[] = [];
  for (const item of parsed.repos) {
    if (
      !isRecord(item) ||
      typeof item.repoId !== "string" ||
      item.repoId.length === 0 ||
      typeof item.commitMessage !== "string" ||
      typeof item.prTitle !== "string" ||
      typeof item.prBody !== "string"
    ) {
      return null;
    }
    const changes = Array.isArray(item.changes)
      ? item.changes
          .map(parseFileChange)
          .filter((change): change is DeliveryFileChange => change !== null)
      : [];
    repos.push({
      repoId: item.repoId,
      repoName: typeof item.repoName === "string" ? item.repoName : item.repoId,
      commitMessage: item.commitMessage,
      prTitle: item.prTitle,
      prBody: item.prBody,
      changes,
    });
  }
  return { intro: block.intro, repos };
}

export interface DeliveryTextEdit {
  repoId: string;
  commitMessage: string;
  prTitle: string;
  prBody: string;
}

export function deliveryApprovalData(edits: readonly DeliveryTextEdit[]): {
  repos: DeliveryTextEdit[];
} {
  return {
    repos: edits.map((edit) => ({
      repoId: edit.repoId,
      commitMessage: edit.commitMessage,
      prTitle: edit.prTitle,
      prBody: edit.prBody,
    })),
  };
}

/** Git rejects an empty commit message and GitHub an empty title. */
export function deliveryTextsComplete(
  edits: readonly DeliveryTextEdit[],
): boolean {
  return edits.every(
    (edit) =>
      edit.commitMessage.trim().length > 0 && edit.prTitle.trim().length > 0,
  );
}

export interface PlanTaskView {
  id: string;
  title: string;
  size: "small" | "normal" | "delicate";
  files: string[];
  criteria: string[];
}

export interface PlanRepoView {
  repo: string;
  steps: string[];
  likelyFiles: string[];
  risks: string[];
  tasks: PlanTaskView[];
}

/** Skips malformed tasks instead of rejecting the plan: the rest still reads. */
function parsePlanTask(value: unknown): PlanTaskView | null {
  if (
    !isRecord(value) ||
    typeof value.id !== "string" ||
    typeof value.title !== "string"
  ) {
    return null;
  }
  const size =
    value.size === "small" || value.size === "delicate" ? value.size : "normal";
  return {
    id: value.id,
    title: value.title,
    size,
    files: stringList(value.files),
    criteria: stringList(value.criteria),
  };
}

export interface PlanView {
  intro: string;
  repos: PlanRepoView[];
}

export function parsePlanView(markdown: string): PlanView | null {
  const block = extractTrailingJson(markdown);
  if (block === null) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(block.json);
  } catch {
    return null;
  }
  if (!isRecord(parsed) || !Array.isArray(parsed.repos)) {
    return null;
  }
  const repos: PlanRepoView[] = [];
  for (const item of parsed.repos) {
    if (!isRecord(item) || typeof item.repo !== "string") {
      return null;
    }
    repos.push({
      repo: item.repo,
      steps: stringList(item.steps),
      likelyFiles: stringList(item.likelyFiles),
      risks: stringList(item.risks),
      tasks: Array.isArray(item.tasks)
        ? item.tasks
            .map(parsePlanTask)
            .filter((task): task is PlanTaskView => task !== null)
        : [],
    });
  }
  if (repos.length === 0) {
    return null;
  }
  return { intro: block.intro, repos };
}

export type TaskPresentation =
  | "delivery"
  | "plan"
  | "permission"
  | "technical"
  | "generic";

export function taskPresentation(task: HumanTaskItem): TaskPresentation {
  if (task.kind === "delivery_approval") {
    return "delivery";
  }
  if (task.kind === "permission") {
    return "permission";
  }
  if (task.kind === "technical_block") {
    return "technical";
  }
  if (task.kind === "approval" && parsePlanView(task.instructionsMd) !== null) {
    return "plan";
  }
  return "generic";
}

/** A task that stops its feature until the user answers it. */
export function stopsTheTask(task: HumanTaskItem): boolean {
  return task.blocking !== false;
}

/** What is pending, with what stops the task first. */
export function pendingTasks(tasks: readonly HumanTaskItem[]): HumanTaskItem[] {
  const pending = tasks.filter((task) => task.status === "pending");
  return [
    ...pending.filter(stopsTheTask),
    ...pending.filter((task) => !stopsTheTask(task)),
  ];
}

/** Only what stops the task waits for the user: the rest goes on meanwhile. */
export function featureWaitsForUser(
  featureId: string,
  tasks: readonly HumanTaskItem[],
): boolean {
  return tasks.some(
    (task) =>
      task.featureId === featureId &&
      task.status === "pending" &&
      stopsTheTask(task),
  );
}
