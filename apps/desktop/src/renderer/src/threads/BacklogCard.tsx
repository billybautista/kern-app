import {
  ClipboardList,
  ListChecks,
  PanelRight,
  RotateCcw,
  SquareKanban,
} from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useState } from "react";
import { Badge, Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged, useBacklog, useBoard } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useLocalWork } from "../kernd-data/use-local-work";
import {
  openSessionPanel,
  sessionPanelFullscreenStore,
} from "../state/layout-store";
import { EnvironmentNotice } from "./EnvironmentNotice";
import { LocalWorkNotice } from "./LocalWorkNotice";
import { PlanLevelSection } from "./PlanLevel";
import { PlanSummary } from "./PlanSummary";
import { type PlanPart, partOf, partVersion } from "./plan-anchors";
import { planCardFrame } from "./plan-card-frame";
import { useReportPlanStepButton } from "./plan-step-visibility";
import { StageDeliveryPanel } from "./StageDeliveryPanel";
import { WorkingNotice } from "./WorkingNotice";

/** Opens one tab of the session panel over the whole window. */
function openFullView(tab: "tasks" | "technical"): void {
  openSessionPanel(tab);
  sessionPanelFullscreenStore.set(true);
}

const CONFIRM_KEYS = {
  understanding: "plan.confirm.understanding",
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

/** Confirming this version creates tasks, rather than moving the plan on. */
function confirmsTasks(version: Backlog | undefined): boolean {
  return (
    version !== undefined &&
    version.approvedAt == null &&
    (version.phase ?? "tasks") === "tasks" &&
    version.items.some((item) => item.featureId == null)
  );
}

const TITLE_KEYS = {
  features: "plan.name.features",
  technical: "plan.name.technical",
} as const;

/**
 * One plan of a session inside the conversation, as text: the Features Plan
 * (what to build) or the Technical Plan (those features with their tasks),
 * each in its own card so the chat reads in the order things happen. It is
 * changed by talking in the chat and confirmed with the button or by saying
 * so; "Ver plan" opens the whole of it beside the chat.
 */
export function BacklogCard({
  part,
  threadId,
  chatRunning,
  onOpenFeature,
  grouped = false,
}: {
  part: PlanPart;
  threadId: string;
  chatRunning: boolean;
  /** Open one task of the session. */
  onOpenFeature: (featureId: string) => void;
  /** Inside the group with the workflow, which draws the border. */
  grouped?: boolean;
}) {
  const { t } = useI18n();
  const { state, error, reload } = useBacklog(threadId, chatRunning);
  // Before the tasks start, the work only in the user's checkouts is shown:
  // the tasks would not get it.
  const localWork = useLocalWork(
    threadId,
    part === "technical" && confirmsTasks(state?.versions.at(-1)),
  );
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
  const reportStepButton = useReportPlanStepButton();

  if (state === null) {
    return error === null ? null : (
      <p role="alert" className={MUTED}>
        {t(error)}
      </p>
    );
  }
  const latest = state.versions.at(-1);
  const backlog = partVersion(state.versions, part);
  // The plan the conversation is on now: the other card only reads.
  const latestPart: PlanPart | null =
    latest === undefined ? "features" : partOf(latest);
  const current = latestPart === part;
  // A Features Plan already confirmed: the plan moved on to the workflow.
  const movedOn = part === "features" && latest !== undefined && !current;
  const stale = backlog !== latest;
  const approved = backlog?.approvedAt != null || movedOn;
  const runningKey: I18nKey =
    part === "features"
      ? "backlog.running.understanding"
      : backlog !== undefined
        ? "backlog.running.update"
        : "backlog.running";
  // While the workflow is being written or changed, its own card says so;
  // a failure there shows in the Features Plan it came from.
  const showsRunning = current;
  const showsError = current || (part === "features" && latestPart === null);

  const notices = (
    <>
      {state.running && showsRunning ? (
        <WorkingNotice data-testid="backlog-running">
          {t(runningKey)}
        </WorkingNotice>
      ) : null}
      {state.error != null && !state.running && showsError ? (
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

  const Icon = part === "features" ? ListChecks : ClipboardList;
  // A plan with a level is one plan: what is wanted, the team and the tasks.
  const level =
    part === "technical" ? (backlog?.level ?? latest?.level ?? null) : null;
  const title: I18nKey = level !== null ? "plan.name.work" : TITLE_KEYS[part];
  const heading = (
    <h3 className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-md)] font-semibold text-[var(--kern-color-text)] [&>svg]:text-[var(--kern-color-text-muted)]">
      <Icon aria-hidden size={16} strokeWidth={2} />
      {t(title)}
    </h3>
  );
  if (backlog === undefined) {
    if (
      !(showsRunning && state.running) &&
      !(showsError && state.error != null)
    ) {
      return null;
    }
    // Being written: the Technical Plan already has its place, under the
    // workflow it is written for.
    return part === "technical" ? (
      <section
        data-testid="backlog-card"
        data-part={part}
        aria-label={t(title)}
        className={planCardFrame(grouped)}
      >
        {heading}
        {notices}
      </section>
    ) : (
      <div className="flex flex-col items-start gap-[var(--kern-space-2)] py-[var(--kern-space-2)]">
        {notices}
      </div>
    );
  }

  const confirmable =
    !approved &&
    !stale &&
    (part === "features" ||
      backlog.items.some((item) => item.featureId == null));
  const waitsForLocalWork = (localWork.repos?.length ?? 0) > 0;
  const approve = async (ignoreLocalWork = false) => {
    setApproving(true);
    setApproveFailed(null);
    try {
      await getKerndClient().request("thread.backlog_approve", {
        threadId,
        version: backlog.version,
        ignoreLocalWork,
      });
    } catch (err: unknown) {
      setApproveFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    // Other views of this plan (the bar over the composer) keep their own copy.
    backlogChanged(threadId);
    setApproving(false);
  };
  // A single task that Kern started by itself has nothing to confirm: the
  // task panel already shows it, so the plan card would only be noise.
  if (part === "technical" && approved && backlog.kind === "task") {
    return (
      <>
        {notices}
        <StageDeliveryPanel threadId={threadId} />
      </>
    );
  }
  return (
    <section
      data-testid="backlog-card"
      data-part={part}
      data-version={backlog.version}
      data-kind={backlog.kind}
      aria-label={t(title)}
      className={planCardFrame(grouped)}
    >
      <div className="flex items-baseline justify-between gap-[var(--kern-space-2)]">
        <span className="flex items-baseline gap-[var(--kern-space-2)]">
          {heading}
          {part === "technical" && backlog.items.length > 0 ? (
            <span
              data-testid="backlog-kind"
              className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]"
            >
              {kindLabel(backlog, t)}
            </span>
          ) : null}
        </span>
        {approved ? (
          <Badge tone="success" data-testid="backlog-approved">
            {t("plan.approved")}
          </Badge>
        ) : null}
      </div>
      {level !== null && !approved ? (
        <PlanLevelSection
          backlog={backlog}
          level={level}
          threadId={threadId}
          editable={confirmable && !state.running}
          onChanged={reload}
        />
      ) : null}
      {approved && part === "technical" ? null : (
        <PlanSummary
          backlog={backlog}
          {...(level !== null
            ? {}
            : { only: part === "features" ? "features" : "tasks" })}
        />
      )}
      {approved && part === "technical" && board.cards.length > 0 ? (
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
      {approved && part === "technical" && board.cards.length > 0 ? (
        <p data-testid="backlog-progress" className={MUTED}>
          {t("plan.progress", {
            done: board.cards.filter((card) => card.column === "done").length,
            total: board.cards.length,
          })}
        </p>
      ) : null}
      {approved && part === "technical" ? (
        // Once approved the tasks above are what matters: what was agreed
        // stays one click away instead of repeating the whole plan.
        <details data-testid="plan-approved-details">
          <summary className={`cursor-pointer ${MUTED}`}>
            {t("plan.details")}
          </summary>
          <div className="mt-[var(--kern-space-2)]">
            <PlanSummary backlog={backlog} only="tasks" />
          </div>
        </details>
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
      {approved && part === "technical" ? (
        <StageDeliveryPanel threadId={threadId} />
      ) : null}
      <EnvironmentNotice
        threadId={threadId}
        enabled={confirmable && part === "technical"}
      />
      {confirmable && part === "technical" ? (
        <LocalWorkNotice
          work={localWork}
          disabled={approving || state.running}
          onConfirmAnyway={() => void approve(true)}
        />
      ) : null}
      <div
        className={`flex flex-wrap items-center gap-[var(--kern-space-2)] ${
          confirmable
            ? "mt-[var(--kern-space-1)]  pt-[var(--kern-space-4)]"
            : ""
        }`}
      >
        {confirmable ? (
          <Button
            size="md"
            variant="primary"
            className="rounded-[var(--kern-radius-full)]! px-[var(--kern-space-4)]!"
            data-testid="backlog-card-approve"
            ref={reportStepButton}
            disabled={
              approving ||
              state.running ||
              (part === "technical" && waitsForLocalWork)
            }
            onClick={() => void approve()}
          >
            {t(CONFIRM_KEYS[part === "features" ? "understanding" : "tasks"])}
          </Button>
        ) : null}
        {approved && part === "technical" && board.cards.length > 0 ? (
          <Button
            size="sm"
            variant="ghost"
            data-testid="plan-open-board"
            onClick={() => openFullView("tasks")}
          >
            <SquareKanban aria-hidden size={14} strokeWidth={1.75} />
            {t("plan.openBoard")}
          </Button>
        ) : null}
        {!approved ? (
          // The one way to the whole plan: beside the chat. The panel's own
          // button takes it over the window.
          <Button
            size="sm"
            variant="ghost"
            data-testid="backlog-card-open"
            onClick={() =>
              openSessionPanel(part === "features" ? "plan" : "technical")
            }
          >
            <PanelRight aria-hidden size={14} strokeWidth={1.75} />
            {t("plan.open")}
          </Button>
        ) : null}
      </div>
    </section>
  );
}
