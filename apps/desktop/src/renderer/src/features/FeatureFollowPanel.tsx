import { Ellipsis } from "lucide-react";
import type {
  FeatureDetail,
  HumanTaskItem,
  ProviderInfo,
  TaskStatusInfo,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Badge, type BadgeTone, Button, Dialog, Menu, Textarea } from "ui";
import { ChatActivity } from "../chat/ChatActivity";
import type { LiveTurn } from "../chat/live-turn";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { featureStatusKey, featureStatusTone } from "./feature-status";
import {
  featureActions,
  formatDuration,
  groupTasksByRepo,
  liveExecutionMs,
  pendingTasks,
  stepProgress,
  taskCount,
} from "./follow-model";
import { PendingDecisions } from "./PendingDecisions";
import { TaskCard } from "./TaskCard";
import { TaskModelControl } from "./TaskModelControl";
import { formatLimitReset, providerName, taskRetryNote } from "./task-models";
import type { FeatureActions } from "./use-feature-actions";

/** A status as a tinted pill, in the colour of its tone. */
const CHIP =
  "rounded-[var(--kern-radius-full)] bg-[color-mix(in_srgb,currentColor_14%,transparent)] px-[var(--kern-space-3)] py-1";

const TASK_STATUS_KEYS: Record<TaskStatusInfo, I18nKey> = {
  pending: "feature.task.pending",
  running: "feature.task.running",
  done: "feature.task.done",
  failed: "feature.task.failed",
};

const TASK_STATUS_TONES: Record<TaskStatusInfo, BadgeTone> = {
  pending: "neutral",
  running: "info",
  done: "success",
  failed: "danger",
};

function TaskRetryNote({
  task,
}: {
  task: NonNullable<FeatureDetail["tasks"]>[number];
}) {
  const { t } = useI18n();
  const note = taskRetryNote(task);
  if (note === null) {
    return null;
  }
  return (
    <span
      data-testid="task-retry-note"
      className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      {[
        note.attempts > 0
          ? t("task.model.attempts", { count: note.attempts })
          : null,
        note.escalated ? t("task.model.escalated") : null,
      ]
        .filter((part) => part !== null)
        .join(" · ")}
    </span>
  );
}

function LimitNotice({
  limit,
  providers,
}: {
  limit: NonNullable<FeatureDetail["limitWait"]>;
  providers: readonly ProviderInfo[];
}) {
  const { t, locale } = useI18n();
  const provider = providerName(providers, limit.provider);
  const reset = formatLimitReset(limit.resetAt, new Date(), locale);
  return (
    <p
      data-testid="feature-limit-notice"
      data-provider={limit.provider}
      className="border-l-2 border-[var(--kern-color-info)] pl-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]"
    >
      {reset === null
        ? t("feature.limit.noTime", { provider })
        : t("feature.limit.notice", {
            provider,
            when:
              reset.day === null
                ? t("feature.limit.at", { time: reset.time })
                : t("feature.limit.atDay", {
                    day: reset.day,
                    time: reset.time,
                  }),
          })}
    </p>
  );
}

function FallbackNotice({
  fallback,
}: {
  fallback: NonNullable<FeatureDetail["fallback"]>;
}) {
  const { t, locale } = useI18n();
  const reset =
    fallback.until == null
      ? null
      : formatLimitReset(fallback.until, new Date(), locale);
  const values = {
    agent: fallback.agent,
    to: fallback.to,
    from: fallback.from,
  };
  return (
    <p
      data-testid="feature-fallback-notice"
      data-provider={fallback.provider}
      className="border-l-2 border-[var(--kern-color-info)] pl-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]"
    >
      {reset === null
        ? t("feature.fallback.noTime", values)
        : t("feature.fallback.notice", {
            ...values,
            when:
              reset.day === null
                ? t("feature.limit.at", { time: reset.time })
                : t("feature.limit.atDay", {
                    day: reset.day,
                    time: reset.time,
                  }),
          })}
    </p>
  );
}

function TasksSection({
  tasks,
  repoNames,
  providers,
  actions,
  waitingForLimit,
}: {
  tasks: NonNullable<FeatureDetail["tasks"]>;
  repoNames: Readonly<Record<string, string>>;
  providers: readonly ProviderInfo[];
  actions: FeatureActions;
  waitingForLimit: boolean;
}) {
  const { t } = useI18n();
  const count = taskCount(tasks);
  const groups = groupTasksByRepo(tasks);
  const named = groups.length > 1 && groups.every((g) => repoNames[g.repoId]);
  return (
    <div className="flex flex-col gap-[var(--kern-space-2)]">
      <h3 className="sr-only">{t("feature.tasks.heading")}</h3>
      <p
        data-testid="feature-tasks-count"
        className="text-[length:var(--kern-font-size-sm)] tabular-nums text-[var(--kern-color-text-muted)]"
      >
        {t("feature.tasks.count", { done: count.done, total: count.total })}
      </p>
      {groups.map((group) => (
        <div
          key={group.repoId}
          className="flex flex-col gap-[var(--kern-space-1)]"
        >
          {named ? (
            <h4 className="text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
              {repoNames[group.repoId]}
            </h4>
          ) : null}
          <ul
            data-testid="feature-tasks"
            className="flex flex-col divide-y divide-[var(--kern-color-border)] "
          >
            {group.tasks.map((task) => (
              <li
                key={`${task.repoId}:${task.id}`}
                data-testid="feature-task"
                data-task-id={task.id}
                data-status={task.status}
                className="flex flex-col gap-[var(--kern-space-1)] py-[var(--kern-space-2)]"
              >
                <span className="flex items-center gap-[var(--kern-space-3)]">
                  <span
                    className={`min-w-0 flex-1 ${
                      task.status === "running" ? "font-medium" : ""
                    }`}
                  >
                    {task.title}
                  </span>
                  {task.size === "delicate" ? (
                    <Badge tone="warning">
                      {t("feature.tasks.size.delicate")}
                    </Badge>
                  ) : null}
                  <Badge tone={TASK_STATUS_TONES[task.status]}>
                    {t(TASK_STATUS_KEYS[task.status])}
                  </Badge>
                </span>
                <span className="flex flex-col gap-[var(--kern-space-1)]">
                  <TaskModelControl
                    task={task}
                    providers={providers}
                    actions={actions}
                    waitingForLimit={waitingForLimit}
                  />
                  <TaskRetryNote task={task} />
                </span>
              </li>
            ))}
          </ul>
        </div>
      ))}
    </div>
  );
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) {
      return;
    }
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [active]);
  return now;
}

function ExecutionClock({
  feature,
  syncedAt,
}: {
  feature: FeatureDetail;
  syncedAt: number;
}) {
  const { t } = useI18n();
  const running = feature.status === "running";
  const now = useNow(running);
  const ms = liveExecutionMs(
    feature.durations.executionMs,
    feature.status,
    syncedAt,
    now,
  );
  return (
    <p className="text-[length:var(--kern-font-size-sm)]">
      <span className="text-[var(--kern-color-text-muted)]">
        {t("feature.clock.label")}{" "}
      </span>
      <span
        data-testid="execution-clock"
        data-running={running ? "true" : "false"}
        className="font-medium tabular-nums"
      >
        {formatDuration(ms)}
      </span>
    </p>
  );
}

function MoreActionsMenu({ actions }: { actions: FeatureActions }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [reason, setReason] = useState("");
  return (
    <>
      <Menu.Root>
        <Menu.Trigger asChild>
          <Button
            size="sm"
            variant="ghost"
            className="w-7 px-0!"
            data-testid="feature-more"
            aria-label={t("feature.controls.more")}
          >
            <Ellipsis aria-hidden size={16} strokeWidth={1.75} />
          </Button>
        </Menu.Trigger>
        <Menu.Content align="end">
          <Menu.Item
            data-testid="feature-cancel"
            disabled={actions.busy !== null}
            className="text-[var(--kern-color-danger)]"
            onSelect={() => setOpen(true)}
          >
            {t("feature.controls.cancel")}
          </Menu.Item>
        </Menu.Content>
      </Menu.Root>
      <Dialog.Root open={open} onOpenChange={setOpen}>
        <Dialog.Content data-testid="feature-cancel-dialog">
          <Dialog.Title>{t("feature.cancel.title")}</Dialog.Title>
          <Dialog.Description>
            {t("feature.cancel.description")}
          </Dialog.Description>
          <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-3)]">
            <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
              <label htmlFor="feature-cancel-reason">
                {t("feature.cancel.reason")}
              </label>
              <Textarea
                id="feature-cancel-reason"
                value={reason}
                onChange={(event) => setReason(event.target.value)}
              />
            </div>
            <div className="flex justify-end gap-[var(--kern-space-2)]">
              <Dialog.Close asChild>
                <Button size="sm" variant="ghost">
                  {t("feature.cancel.keep")}
                </Button>
              </Dialog.Close>
              <Button
                size="sm"
                variant="danger"
                data-testid="feature-cancel-confirm"
                disabled={actions.busy !== null}
                onClick={() => {
                  void actions.cancel(reason).then((ok) => {
                    if (ok) {
                      setOpen(false);
                      setReason("");
                    }
                  });
                }}
              >
                {t("feature.cancel.confirm")}
              </Button>
            </div>
          </div>
        </Dialog.Content>
      </Dialog.Root>
    </>
  );
}

/** "web #12" for the usual URLs, and the URL itself for the rest. */
function prLabel(url: string, repoName: string | undefined): string {
  const number = /\/pull\/(\d+)/.exec(url)?.[1];
  if (number === undefined) {
    return repoName ?? url;
  }
  return `${repoName ?? "PR"} #${number}`;
}

export interface FeatureFollowPanelProps {
  feature: FeatureDetail;
  syncedAt: number;
  compact?: boolean;
  live: LiveTurn;
  tasks: readonly HumanTaskItem[];
  actions: FeatureActions;
  /** Repository names by id, when the workspace is already loaded. */
  repoNames?: Readonly<Record<string, string>>;
  /** From `providers.list`, to name the provider and model of each task. */
  providers?: readonly ProviderInfo[];
}

/**
 * A short, plain label of what the task is doing now. The workflow is how the
 * project works, not something to follow step by step in the task: the label
 * names the kind of work, and falls back to the name of the step.
 */
export function stateLabelKey(stepId: string): I18nKey {
  const id = stepId.toLowerCase();
  if (/(review|revis)/.test(id)) return "feature.state.reviewing";
  if (/(dev|code|implement)/.test(id)) return "feature.state.developing";
  if (/(check|test|verif|qa)/.test(id)) return "feature.state.verifying";
  if (/(architect|plan|setter|brief)/.test(id)) return "feature.state.planning";
  if (/(commit|pull_request|delivery|pr)/.test(id)) {
    return "feature.state.delivering";
  }
  return "feature.state.working";
}

export function FeatureFollowPanel({
  feature,
  syncedAt,
  compact = false,
  live,
  tasks,
  actions,
  repoNames = {},
  providers = [],
}: FeatureFollowPanelProps) {
  const { t } = useI18n();
  const progress = stepProgress(feature.steps, feature.tasks ?? []);
  const allowed = featureActions(feature.status);
  const waiting = pendingTasks(tasks);
  const limit =
    feature.status === "running" && feature.limitWait != null
      ? feature.limitWait
      : null;
  // A usage limit explains the wait better than the queue does.
  const queued =
    limit === null && feature.status === "running" && feature.waitingFor != null
      ? feature.waitingFor
      : null;
  const links = feature.deliveries.filter(
    (delivery) => delivery.prUrl != null && delivery.prUrl.length > 0,
  );

  const tasksSection = (stepTasks: NonNullable<FeatureDetail["tasks"]>) => (
    <TasksSection
      tasks={stepTasks}
      repoNames={repoNames}
      providers={providers}
      actions={actions}
      waitingForLimit={limit !== null}
    />
  );
  const activeStep = feature.steps.find((step) => step.status === "running");
  const subtasks = taskCount(feature.tasks ?? []);
  const activity =
    feature.status === "running" ? (
      <ChatActivity
        live={live}
        compact
        respondingId={null}
        onRespond={() => {}}
      />
    ) : null;

  return (
    <section
      data-testid="feature-follow"
      aria-label={t("feature.follow.heading")}
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <div className="flex flex-wrap items-center gap-[var(--kern-space-3)]">
        {feature.status === "waiting_for_user" && waiting.length > 0 ? null : (
          <Badge tone={featureStatusTone(feature.status)} className={CHIP}>
            {t(featureStatusKey(feature.status))}
          </Badge>
        )}
        {limit !== null ? (
          <Badge tone="info" data-testid="feature-limit-badge" className={CHIP}>
            {t("feature.limit.badge")}
          </Badge>
        ) : null}
        {queued !== null ? (
          <Badge tone="info" data-testid="feature-queued" className={CHIP}>
            {t("feature.queue.badge")}
          </Badge>
        ) : null}
        {waiting.length > 0 ? (
          <Badge
            tone="warning"
            data-testid="feature-waits-for-you"
            className={CHIP}
          >
            {t("feature.waitsForYou")}
          </Badge>
        ) : null}
        <div className="ml-auto flex gap-[var(--kern-space-2)]">
          {allowed.pause ? (
            <Button
              size="sm"
              variant="secondary"
              data-testid="feature-pause"
              disabled={actions.busy !== null}
              onClick={() => void actions.pause()}
            >
              {t("feature.controls.pause")}
            </Button>
          ) : null}
          {allowed.resume ? (
            <Button
              size="sm"
              variant="primary"
              data-testid="feature-resume"
              disabled={actions.busy !== null}
              onClick={() => void actions.resume()}
            >
              {t("feature.controls.resume")}
            </Button>
          ) : null}
          {allowed.cancel ? <MoreActionsMenu actions={actions} /> : null}
        </div>
      </div>

      {activeStep !== undefined ? (
        <p
          data-testid="feature-state-label"
          data-step-id={activeStep.id}
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
        >
          {t(stateLabelKey(activeStep.id), { step: activeStep.label })}
        </p>
      ) : null}
      {compact ? null : (
        <div className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-surface)] p-[var(--kern-space-4)]">
          {activeStep !== undefined ? (
            <p data-testid="feature-current-step" className="font-medium">
              {activeStep.label}
              {subtasks.total > 0 ? (
                <span className="font-normal text-[var(--kern-color-text-muted)]">
                  {" · "}
                  {t("feature.tasks.count", {
                    done: subtasks.done,
                    total: subtasks.total,
                  })}
                </span>
              ) : null}
            </p>
          ) : null}
          <div className="flex flex-wrap items-baseline justify-between gap-[var(--kern-space-2)]">
            <p
              data-testid="feature-progress"
              className="text-[length:var(--kern-font-size-sm)] tabular-nums"
            >
              {t("feature.progress.label", {
                done: progress.done,
                total: progress.total,
                percent: progress.percent,
              })}
            </p>
            <ExecutionClock feature={feature} syncedAt={syncedAt} />
          </div>
          <div
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progress.percent}
            aria-label={t("feature.progress.aria")}
            className="h-1.5 w-full overflow-hidden rounded-[var(--kern-radius-full)] bg-[var(--kern-color-bg)]"
          >
            <div
              className="h-full bg-[var(--kern-color-accent-text)]"
              style={{ width: `${progress.percent}%` }}
            />
          </div>
        </div>
      )}

      {limit !== null ? (
        <LimitNotice limit={limit} providers={providers} />
      ) : null}

      {limit === null &&
      feature.status === "running" &&
      feature.fallback != null ? (
        <FallbackNotice fallback={feature.fallback} />
      ) : null}

      {queued !== null ? (
        <p
          data-testid="feature-queue-notice"
          data-waiting-for={queued}
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
        >
          {t(
            queued === "agent" ? "feature.queue.agent" : "feature.queue.heavy",
          )}
        </p>
      ) : null}

      {actions.errorKey !== null && waiting.length === 0 ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(actions.errorKey)}
        </p>
      ) : null}

      <PendingDecisions tasks={waiting}>
        {(task) => <TaskCard key={task.id} task={task} actions={actions} />}
      </PendingDecisions>

      {compact ? null : activity}

      {!compact && subtasks.total > 0 ? (
        <section className="flex flex-col gap-[var(--kern-space-2)]  pt-[var(--kern-space-4)]">
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
            {t("feature.plan.heading")}
          </h3>
          {tasksSection(feature.tasks ?? [])}
        </section>
      ) : null}

      {links.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-2)]">
          <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
            {t("feature.deliveries.heading")}
          </h3>
          <ul
            data-testid="feature-prs"
            className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
          >
            {links.map((delivery) => (
              <li key={delivery.repoId}>
                <a
                  href={delivery.prUrl ?? undefined}
                  target="_blank"
                  rel="noreferrer"
                  className="kern-focus-ring text-[var(--kern-color-accent-text)] underline"
                >
                  {prLabel(delivery.prUrl ?? "", repoNames[delivery.repoId])}
                </a>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}
