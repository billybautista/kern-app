import type { Backlog, ThreadBacklogVersionsResult } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useReportPlanStepButton } from "../threads/plan-step-visibility";
import { PlanWorkflow } from "./PlanWorkflow";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/**
 * The newest version of the plan that already has a workflow to show. kernd
 * lists the steps on every unapproved version, but while what was understood
 * is still to be confirmed (again, if it changed) the workflow is not the step
 * the plan is in.
 */
export function workflowVersion(
  state: ThreadBacklogVersionsResult | null,
): Backlog | undefined {
  if (
    state?.versions.at(-1)?.phase === "understanding" ||
    workflowPreparing(state)
  ) {
    return undefined;
  }
  return state?.versions.findLast(
    (version) => (version.workflowSteps ?? []).length > 0,
  );
}

/**
 * The agent is writing the first workflow of the request. Confirming what was
 * understood stores a version with the project's own steps right away; it is
 * not the agent's proposal, so it is not shown as the workflow.
 */
export function workflowPreparing(
  state: ThreadBacklogVersionsResult | null,
): boolean {
  if (state === null || !state.running) {
    return false;
  }
  const latest = state.versions.at(-1);
  return (
    latest?.phase === "workflow" &&
    state.versions.find((version) => version.phase === "workflow") === latest
  );
}

/**
 * The workflow of a request, apart from its plan: the route with its reason,
 * the agents with their models (why each is set up so is in its panel), and
 * the confirmation that lets the plan go on to the tasks.
 */
export function WorkflowView({
  threadId,
  state,
  reload,
}: {
  threadId: string;
  state: ThreadBacklogVersionsResult;
  reload: () => Promise<void>;
}) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const reportStepButton = useReportPlanStepButton();
  const backlog = workflowVersion(state);
  if (backlog === undefined) {
    return null;
  }
  const latest = state.versions.at(-1);
  const confirmable =
    latest === backlog &&
    backlog.phase === "workflow" &&
    backlog.approvedAt == null;
  const approve = async () => {
    setBusy(true);
    setFailed(null);
    try {
      await getKerndClient().request("thread.backlog_approve", {
        threadId,
        version: backlog.version,
      });
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    // Other views of this plan (the bar over the composer) keep their own copy.
    backlogChanged(threadId);
    setBusy(false);
  };
  return (
    <div
      data-testid="workflow-view"
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      {backlog.route === "short" || backlog.routeReason != null ? (
        <p className="text-[length:var(--kern-font-size-sm)]">
          {backlog.route === "short"
            ? t("plan.workflow.short")
            : t("plan.workflow.full")}
          {backlog.routeReason != null ? (
            <span data-testid="plan-route-reason" className={MUTED}>
              {" "}
              {backlog.routeReason}
            </span>
          ) : null}
        </p>
      ) : null}
      <PlanWorkflow
        backlog={backlog}
        threadId={latest === backlog ? threadId : undefined}
      />
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
      {confirmable ? (
        <div className="mt-[var(--kern-space-1)] flex flex-wrap items-center gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]">
          <Button
            size="md"
            variant="primary"
            className="rounded-[var(--kern-radius-full)]! px-[var(--kern-space-4)]!"
            data-testid="workflow-confirm"
            ref={reportStepButton}
            disabled={busy || state.running}
            onClick={() => void approve()}
          >
            {t("plan.confirm.workflow")}
          </Button>
          <span className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]">
            {t("plan.chat.hint")}
          </span>
        </div>
      ) : null}
    </div>
  );
}
