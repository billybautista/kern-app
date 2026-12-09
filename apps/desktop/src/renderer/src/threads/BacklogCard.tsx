import { Maximize2, PanelRight } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { type ReactNode, useState } from "react";
import { createPortal } from "react-dom";
import { Badge, Button, Dialog } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useBacklog } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { PlanView } from "./PlanView";
import { StageDeliveryPanel } from "./StageDeliveryPanel";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";

function kindLabel(backlog: Backlog, t: ReturnType<typeof useI18n>["t"]) {
  const count = backlog.items.length;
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
  canPropose,
  panelOpen,
  panelSlot,
  onOpenPanel,
  onClosePanel,
}: {
  threadId: string;
  chatRunning: boolean;
  /** There is something to build tasks from. */
  canPropose: boolean;
  panelOpen: boolean;
  /** Where the plan goes when it opens beside the chat. */
  panelSlot: HTMLElement | null;
  onOpenPanel: () => void;
  onClosePanel: () => void;
}) {
  const { t } = useI18n();
  const { state, error, reload } = useBacklog(threadId, chatRunning);
  const [large, setLarge] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);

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
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
    </>
  );

  if (backlog === undefined) {
    return (
      <div className="flex flex-col items-start gap-[var(--kern-space-2)] py-[var(--kern-space-2)]">
        {notices}
        {canPropose && !state.running && !chatRunning ? (
          <Button
            size="sm"
            variant="ghost"
            data-testid="backlog-propose"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              setFailed(null);
              getKerndClient()
                .request("thread.backlog_message", { threadId })
                .catch((err: unknown) => setFailed(mapKerndErrorToI18nKey(err)))
                .finally(() => {
                  setBusy(false);
                  void reload();
                });
            }}
          >
            {t("backlog.propose")}
          </Button>
        ) : null}
      </div>
    );
  }

  const plan: ReactNode = (
    <PlanView
      threadId={threadId}
      state={state}
      reload={reload}
      onConfirmed={() => {
        setLarge(false);
        onClosePanel();
      }}
    />
  );
  const waiting = backlog.questions?.length ?? 0;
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
            <Badge tone="neutral">{kindLabel(backlog, t)}</Badge>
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
        {!approved && waiting > 0 ? (
          <p className={MUTED}>{t("plan.waitsAnswer")}</p>
        ) : null}
        {notices}
        {approved ? <StageDeliveryPanel threadId={threadId} /> : null}
        <div className="flex flex-wrap gap-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant={approved ? "ghost" : "primary"}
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
            onClick={() => setLarge(true)}
          >
            <Maximize2 aria-hidden size={14} strokeWidth={1.75} />
            {t("plan.large")}
          </Button>
        </div>
      </section>
      {panelOpen && panelSlot !== null ? createPortal(plan, panelSlot) : null}
      <Dialog.Root open={large} onOpenChange={setLarge}>
        <Dialog.Content className="max-h-[85vh] max-w-3xl overflow-y-auto">
          <Dialog.Title>{t("backlog.title")}</Dialog.Title>
          <Dialog.Description>{kindLabel(backlog, t)}</Dialog.Description>
          <div className="mt-[var(--kern-space-4)]">{plan}</div>
        </Dialog.Content>
      </Dialog.Root>
    </>
  );
}
