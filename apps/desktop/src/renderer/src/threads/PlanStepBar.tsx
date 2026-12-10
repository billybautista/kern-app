import { X } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged, useBacklog } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { boardOpenStore } from "../state/layout-store";
import { workflowPreparing } from "../workflow/WorkflowView";
import { CONFIRM_KEYS } from "./PlanView";
import { usePlanStepButtonInView } from "./plan-step-visibility";

/** The step of the plan that waits for the user, if one does. */
function waitingStep(backlog: Backlog | undefined): Backlog | undefined {
  if (backlog === undefined || backlog.approvedAt != null) {
    return undefined;
  }
  switch (backlog.phase ?? "tasks") {
    // The plan of features is read in its card, with its own button: the
    // bar would cover it.
    case "understanding":
      return undefined;
    case "workflow":
      return (backlog.workflowSteps ?? []).length > 0 ? backlog : undefined;
    case "tasks":
      return backlog.items.some((item) => item.featureId == null)
        ? backlog
        : undefined;
  }
}

/**
 * Over the composer: the next step of the plan in one click, so the flow goes
 * on without looking for the card in the conversation.
 */
export function PlanStepBar({
  threadId,
  chatRunning,
}: {
  threadId: string;
  chatRunning: boolean;
}) {
  const { t } = useI18n();
  const { state } = useBacklog(threadId, chatRunning);
  const [dismissed, setDismissed] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  // The plan's own button is on screen: the bar would only repeat it.
  const buttonInView = usePlanStepButtonInView();
  const step =
    state === null || state.running || workflowPreparing(state)
      ? undefined
      : waitingStep(state.versions.at(-1));
  if (
    step === undefined ||
    chatRunning ||
    buttonInView ||
    dismissed === step.version
  ) {
    return null;
  }
  const phase = step.phase ?? "tasks";
  const confirm = async () => {
    setBusy(true);
    setFailed(null);
    try {
      await getKerndClient().request("thread.backlog_approve", {
        threadId,
        version: step.version,
      });
      if (phase === "tasks") {
        boardOpenStore.set(true);
      }
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    // The plan and workflow cards keep their own copy of the plan.
    backlogChanged(threadId);
    setBusy(false);
  };
  return (
    <div className="mx-auto w-full max-w-3xl px-[var(--kern-space-6)]">
      <div
        data-testid="plan-step-bar"
        data-phase={phase}
        className="flex items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-xl)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-2)] shadow-sm"
      >
        <Button
          size="sm"
          variant="primary"
          data-testid="plan-step-confirm"
          disabled={busy}
          onClick={() => void confirm()}
        >
          {t(CONFIRM_KEYS[phase])}
        </Button>
        <Button
          size="sm"
          variant="secondary"
          data-testid="plan-step-later"
          onClick={() => setDismissed(step.version)}
        >
          {t("plan.step.later")}
        </Button>
        {failed !== null ? (
          <p
            role="alert"
            className="min-w-0 truncate text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
          >
            {t(failed)}
          </p>
        ) : null}
        <button
          type="button"
          aria-label={t("plan.step.close")}
          title={t("plan.step.close")}
          data-testid="plan-step-close"
          onClick={() => setDismissed(step.version)}
          className="kern-focus-ring ml-auto flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-[var(--kern-radius-full)] text-[var(--kern-color-text-muted)] hover:text-[var(--kern-color-text)]"
        >
          <X aria-hidden size={16} strokeWidth={1.75} />
        </button>
      </div>
    </div>
  );
}
