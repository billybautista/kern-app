import { Maximize2, PanelRight } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { type ReactNode, useState } from "react";
import { createPortal } from "react-dom";
import { Badge, Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useBacklog } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { boardOpenStore } from "../state/layout-store";
import { PlanView } from "./PlanView";
import { StageDeliveryPanel } from "./StageDeliveryPanel";

/** A request this small is approved from the card: opening the plan is optional. */
const SMALL_FEATURE_TASKS = 4;
const CARD_TASKS_SHOWN = 4;

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";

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
 * The plan of a session inside the conversation: a short card. The whole plan
 * opens beside the chat or on a large screen.
 */
export function BacklogCard({
  threadId,
  chatRunning,
  panelOpen,
  panelSlot,
  onOpenPanel,
  onClosePanel,
  onOpenLarge,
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
}) {
  const { t } = useI18n();
  const { state, error, reload } = useBacklog(threadId, chatRunning);
  const [approving, setApproving] = useState(false);
  const [approveFailed, setApproveFailed] = useState<I18nKey | null>(null);

  if (state === null) {
    return error === null ? null : (
      <p role="alert" className={MUTED}>
        {t(error)}
      </p>
    );
  }
  const backlog = state.versions.at(-1);
  const approved = backlog?.approvedAt != null;

  const notices = (
    <>
      {state.running ? (
        <p data-testid="backlog-running" className={MUTED}>
          {t("backlog.running")}
        </p>
      ) : null}
      {state.error != null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {state.error}
        </p>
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
  const small =
    !earlyStep &&
    backlog.kind === "set" &&
    backlog.items.length <= SMALL_FEATURE_TASKS &&
    (backlog.stages?.length ?? 0) === 0;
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
        className="my-[var(--kern-space-2)] flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
      >
        <div className="flex items-center justify-between gap-[var(--kern-space-2)]">
          <h3 className="text-[length:var(--kern-font-size-sm)] font-medium">
            {t("backlog.title")}
          </h3>
          <span className="flex items-center gap-[var(--kern-space-2)]">
            {backlog.items.length > 0 ? (
              <Badge tone="neutral">{kindLabel(backlog, t)}</Badge>
            ) : null}
            <span className={MUTED}>
              {approved
                ? t("backlog.confirmed")
                : t("backlog.version", { version: backlog.version })}
            </span>
          </span>
        </div>
        {backlog.summary != null ? (
          <p className="line-clamp-2 text-[length:var(--kern-font-size-sm)]">
            {backlog.summary}
          </p>
        ) : null}
        {small && !approved ? (
          <ul
            data-testid="backlog-card-tasks"
            className="list-inside list-disc text-[length:var(--kern-font-size-sm)]"
          >
            {backlog.items.slice(0, CARD_TASKS_SHOWN).map((item) => (
              <li key={item.key}>{item.title}</li>
            ))}
          </ul>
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
          {small && !approved ? (
            <Button
              size="sm"
              data-testid="backlog-card-approve"
              disabled={approving || state.running}
              onClick={() => void approve()}
            >
              {t("backlog.confirm")}
            </Button>
          ) : null}
          <Button
            size="sm"
            variant={approved || small ? "ghost" : "primary"}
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
        </div>
      </section>
      {panelOpen && panelSlot !== null ? createPortal(plan, panelSlot) : null}
    </>
  );
}
