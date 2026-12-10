import {
  ListChecks,
  Maximize2,
  PanelRight,
  RotateCcw,
  SquareKanban,
} from "lucide-react";
import type { Backlog } from "protocol-ts";
import { type ReactNode, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { Badge, Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useBacklog, useBoard } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { boardOpenStore } from "../state/layout-store";
import { usePlanWorkflowActions } from "../workflow/PlanWorkflow";
import { PlanSummary } from "./PlanSummary";
import { PlanView } from "./PlanView";
import { planHistory } from "./plan-history";
import { StageDeliveryPanel } from "./StageDeliveryPanel";

/** Up to this many tasks the plan reads in the chat; more also opens apart. */
const BIG_PLAN_TASKS = 4;

const CONFIRM_KEYS = {
  understanding: "plan.confirm.understanding",
  workflow: "plan.confirm.workflow",
  tasks: "backlog.confirm",
} as const;

const MUTED =
  "text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]";

function kindLabel(backlog: Backlog, t: ReturnType<typeof useI18n>["t"]) {
  const count = backlog.items.length;
  if (backlog.phase === "understanding") {
    return t("plan.step.understanding");
  }
  if (backlog.phase === "workflow") {
    return t("plan.step.workflow");
  }
  switch (backlog.kind) {
    case "task":
      return t("plan.kind.task");
    case "stages":
      return t("plan.kind.stages", {
        count,
        stages: backlog.stages?.length ?? 0,
      });
    default:
      return t("plan.kind.set", { count });
  }
}

/**
 * The plan of a session inside the conversation, as text. It is changed by
 * talking in the chat and confirmed with the button or by saying so. Only a big
 * plan also opens beside the chat or on a large screen.
 */
export function BacklogCard({
  threadId,
  chatRunning,
  panelOpen,
  panelSlot,
  onOpenPanel,
  onClosePanel,
  onOpenLarge,
  onOpenBoard,
  onOpenFeature,
}: {
  threadId: string;
  chatRunning: boolean;
  panelOpen: boolean;
  /** Where the plan goes when it opens beside the chat. */
  panelSlot: HTMLElement | null;
  onOpenPanel: () => void;
  onClosePanel: () => void;
  /** Open the plan as a subpage of the session. */
  onOpenLarge: () => void;
  /** Open one task of the session. */
  onOpenFeature: (featureId: string) => void;
  /** Open the board of the session on a page of its own. */
  onOpenBoard: () => void;
}) {
  const { t } = useI18n();
  const { state, error, reload } = useBacklog(threadId, chatRunning);
  const [approving, setApproving] = useState(false);
  const [approveFailed, setApproveFailed] = useState<I18nKey | null>(null);
  const [retrying, setRetrying] = useState(false);
  // The plan is asked again with the agent the chat has now.
  const retry = async () => {
    setRetrying(true);
    try {
      await getKerndClient().request("thread.backlog_message", { threadId });
    } catch {
      // The new failure shows in place of the old one.
    }
    await reload();
    setRetrying(false);
  };
  const board = useBoard(threadId);
  const planWorkflow = usePlanWorkflowActions(threadId, reload);
  const approvedNow = state?.versions.at(-1)?.approvedAt != null;
  // Approving by saying so in the chat opens the board too, not only the button.
  useEffect(() => {
    if (approvedNow) {
      boardOpenStore.set(true);
    }
  }, [approvedNow]);

  if (state === null) {
    return error === null ? null : (
      <p role="alert" className={MUTED}>
        {t(error)}
      </p>
    );
  }
  const latest = state.versions.at(-1);
  // While a new version is being prepared (still empty), keep showing the last
  // one that has something to read instead of making the plan vanish.
  const backlog =
    latest !== undefined &&
    latest.items.length === 0 &&
    (latest.phase ?? "tasks") === "tasks"
      ? (state.versions.findLast(
          (version) =>
            version.items.length > 0 || (version.phase ?? "tasks") !== "tasks",
        ) ?? latest)
      : latest;
  const stale = backlog !== latest;
  const approved = backlog?.approvedAt != null;
  const runningKey: I18nKey =
    backlog === undefined || backlog.phase === "understanding"
      ? "backlog.running.understanding"
      : backlog.phase === "workflow" &&
          (backlog.workflowSteps ?? []).length === 0
        ? "backlog.running.workflow"
        : backlog.items.length > 0
          ? "backlog.running.update"
          : "backlog.running";

  const notices = (
    <>
      {state.running ? (
        <p data-testid="backlog-running" className={MUTED}>
          {t(runningKey)}
        </p>
      ) : null}
      {state.error != null && !state.running ? (
        <div
          role="alert"
          data-testid="backlog-error"
          className="flex flex-col items-start gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          <p>
            {t("backlog.failed")} {state.error}
          </p>
          <Button
            size="sm"
            variant="secondary"
            data-testid="backlog-retry"
            disabled={retrying}
            onClick={() => void retry()}
          >
            <RotateCcw aria-hidden size={14} strokeWidth={1.75} />
            {t("backlog.retry")}
          </Button>
          <p className={MUTED}>{t("backlog.retryHint")}</p>
        </div>
      ) : null}
    </>
  );

  // A plan has something to show once it has tasks or a step to confirm
  // (what was understood, the workflow); an empty one shows nothing.
  const earlyStep =
    backlog !== undefined && (backlog.phase ?? "tasks") !== "tasks";
  if (backlog === undefined || (backlog.items.length === 0 && !earlyStep)) {
    return (
      <div className="flex flex-col items-start gap-[var(--kern-space-2)] py-[var(--kern-space-2)]">
        {notices}
      </div>
    );
  }

  const plan: ReactNode = (
    <PlanView
      threadId={threadId}
      state={state}
      reload={reload}
      onConfirmed={() => {
        onClosePanel();
      }}
    />
  );
  // Only a big plan needs another screen: many tasks or stages.
  const big =
    backlog.kind === "stages" ||
    (backlog.stages?.length ?? 0) > 0 ||
    backlog.items.length > BIG_PLAN_TASKS;
  const confirmable =
    !approved &&
    !stale &&
    (earlyStep || backlog.items.some((item) => item.featureId == null));
  const history = planHistory(state.versions, backlog);
  const previous = history.previous;
  const before = previous[0]?.version;
  const beforeNumber = previous[0]?.number;
  const beforeTitles = new Set(before?.items.map((item) => item.title) ?? []);
  const nowTitles = new Set(backlog.items.map((item) => item.title));
  const added = backlog.items
    .filter((item) => !beforeTitles.has(item.title))
    .map((item) => item.title);
  const removed = [...beforeTitles].filter((title) => !nowTitles.has(title));
  const changed =
    before !== undefined &&
    before.items.length > 0 &&
    (added.length > 0 || removed.length > 0);
  const approve = async () => {
    setApproving(true);
    setApproveFailed(null);
    try {
      await getKerndClient().request("thread.backlog_approve", {
        threadId,
        version: backlog.version,
      });
      boardOpenStore.set(true);
      onClosePanel();
    } catch (err: unknown) {
      setApproveFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    setApproving(false);
  };
  // A single task that Kern started by itself has nothing to confirm: the
  // task panel already shows it, so the plan card would only be noise.
  if (approved && backlog.kind === "task") {
    return (
      <>
        {notices}
        <StageDeliveryPanel threadId={threadId} />
      </>
    );
  }
  return (
    <>
      <section
        data-testid="backlog-card"
        data-version={backlog.version}
        data-kind={backlog.kind}
        aria-label={t("backlog.title")}
        className="my-[var(--kern-space-3)] flex w-full flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-xl)] border border-[var(--kern-color-border-strong)] bg-[var(--kern-color-surface)] p-[var(--kern-space-6)] shadow-sm"
      >
        <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
          <h3 className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-semibold uppercase tracking-wider text-[var(--kern-color-accent-text)]">
            <ListChecks aria-hidden size={16} strokeWidth={2} />
            {t("backlog.title")}
          </h3>
          <span className="flex items-center gap-[var(--kern-space-2)]">
            {backlog.items.length > 0 ? (
              <Badge tone="neutral">{kindLabel(backlog, t)}</Badge>
            ) : null}
            <span className={MUTED}>
              {approved
                ? null
                : t("backlog.version", { version: history.number })}
            </span>
            {approved ? (
              <Badge tone="success" data-testid="backlog-approved">
                {t("plan.approved")}
              </Badge>
            ) : null}
          </span>
        </div>
        {approved && board.cards.length > 0 ? (
          <ul
            data-testid="backlog-tasks"
            className="flex flex-col gap-[var(--kern-space-1)]"
          >
            {board.cards.map((card) => (
              <li key={card.feature.id}>
                <button
                  type="button"
                  data-testid="backlog-task"
                  data-column={card.column}
                  onClick={() => onOpenFeature(card.feature.id)}
                  className="kern-focus-ring flex w-full cursor-pointer items-center justify-between gap-[var(--kern-space-2)] rounded-[var(--kern-radius-sm)] px-[var(--kern-space-2)] py-[var(--kern-space-1)] text-left text-[length:var(--kern-font-size-sm)] hover:bg-[var(--kern-color-surface)]"
                >
                  <span className="min-w-0 truncate">{card.feature.title}</span>
                  <span className="flex shrink-0 items-center gap-[var(--kern-space-2)]">
                    {card.stepLabel != null && card.column !== "done" ? (
                      <span className={MUTED}>{card.stepLabel}</span>
                    ) : null}
                    <Badge
                      tone={
                        card.waitingFor === "user"
                          ? "warning"
                          : card.column === "done"
                            ? "success"
                            : "info"
                      }
                    >
                      {card.waitingFor === "user"
                        ? t("board.wait.user")
                        : t(
                            card.column === "done"
                              ? "board.column.done"
                              : card.column === "review"
                                ? "board.column.review"
                                : card.column === "in_progress"
                                  ? "board.column.inProgress"
                                  : card.column === "backlog"
                                    ? "board.column.backlog"
                                    : "board.column.todo",
                          )}
                    </Badge>
                  </span>
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        {approved && board.cards.length > 0 ? (
          <p data-testid="backlog-progress" className={MUTED}>
            {t("plan.progress", {
              done: board.cards.filter((card) => card.column === "done").length,
              total: board.cards.length,
            })}
          </p>
        ) : null}
        {changed ? (
          <div data-testid="plan-changes" className={MUTED}>
            <p className="font-medium">
              {t("plan.changes", { version: beforeNumber ?? before.version })}
            </p>
            {added.length > 0 ? (
              <p>{t("plan.changes.added", { items: added.join("; ") })}</p>
            ) : null}
            {removed.length > 0 ? (
              <p>{t("plan.changes.removed", { items: removed.join("; ") })}</p>
            ) : null}
          </div>
        ) : null}
        {approved ? (
          // Once approved the tasks above are what matters: what was agreed
          // stays one click away instead of repeating the whole plan.
          <details data-testid="plan-approved-details">
            <summary className={`cursor-pointer ${MUTED}`}>
              {t("plan.details")}
            </summary>
            <div className="mt-[var(--kern-space-2)]">
              <PlanSummary backlog={backlog} />
            </div>
          </details>
        ) : (
          <PlanSummary
            backlog={backlog}
            workflow={
              stale ? undefined : planWorkflow.actionsFor(backlog.version)
            }
            workflowDisabled={approving || state.running || planWorkflow.busy}
          />
        )}
        {planWorkflow.failed !== null ? (
          <p
            role="alert"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(planWorkflow.failed)}
          </p>
        ) : null}
        {notices}
        {approveFailed !== null ? (
          <p
            role="alert"
            className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(approveFailed)}
          </p>
        ) : null}
        {approved ? <StageDeliveryPanel threadId={threadId} /> : null}
        <div className="flex flex-wrap gap-[var(--kern-space-2)]">
          {confirmable ? (
            <Button
              size="md"
              data-testid="backlog-card-approve"
              disabled={approving || state.running}
              onClick={() => void approve()}
            >
              {t(CONFIRM_KEYS[backlog.phase ?? "tasks"])}
            </Button>
          ) : null}
          {approved && board.cards.length > 0 ? (
            <Button
              size="sm"
              variant="ghost"
              data-testid="plan-open-board"
              onClick={onOpenBoard}
            >
              <SquareKanban aria-hidden size={14} strokeWidth={1.75} />
              {t("plan.openBoard")}
            </Button>
          ) : null}
          {big ? (
            <>
              <Button
                size="sm"
                variant="ghost"
                data-testid="plan-open"
                onClick={() => (panelOpen ? onClosePanel() : onOpenPanel())}
              >
                <PanelRight aria-hidden size={14} strokeWidth={1.75} />
                {panelOpen ? t("plan.close") : t("plan.open")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                data-testid="plan-open-large"
                onClick={onOpenLarge}
              >
                <Maximize2 aria-hidden size={14} strokeWidth={1.75} />
                {t("plan.large")}
              </Button>
            </>
          ) : null}
        </div>
        {confirmable ? <p className={MUTED}>{t("plan.chat.hint")}</p> : null}
        {previous.length > 0 ? (
          <div
            data-testid="plan-previous"
            className="flex flex-col gap-[var(--kern-space-1)]"
          >
            {previous.map(({ number, version }) => (
              <details
                key={version.version}
                data-testid="plan-previous-version"
              >
                <summary className={`cursor-pointer ${MUTED}`}>
                  {t("plan.chat.previous", { version: number })}
                </summary>
                <div className="pt-[var(--kern-space-1)]">
                  <PlanSummary backlog={version} />
                </div>
              </details>
            ))}
          </div>
        ) : null}
      </section>
      {panelOpen && panelSlot !== null ? createPortal(plan, panelSlot) : null}
    </>
  );
}
