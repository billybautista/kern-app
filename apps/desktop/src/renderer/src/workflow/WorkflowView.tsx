import type { Backlog, ThreadBacklogVersionsResult } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { PlanWorkflow } from "./PlanWorkflow";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/** The newest version of the plan that already has a workflow to show. */
export function workflowVersion(
  state: ThreadBacklogVersionsResult | null,
): Backlog | undefined {
  return state?.versions.findLast(
    (version) => (version.workflowSteps ?? []).length > 0,
  );
}

/**
 * The workflow of a request, apart from its plan: who runs each step, the
 * route with its reason and any advice, and the confirmation that lets the
 * plan go on to the tasks.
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
  const backlog = workflowVersion(state);
  if (backlog === undefined) {
    return null;
  }
  const latest = state.versions.at(-1);
  const advice = backlog.advice ?? [];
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
      {advice.length > 0 ? (
        <ul className="list-inside list-disc text-[length:var(--kern-font-size-sm)]">
          {advice.map((step) => (
            <li key={step.step}>
              <span className="font-medium">{step.agent}</span>:{" "}
              {[step.provider, step.model].filter(Boolean).join(" · ")}
              {step.note !== "" ? (
                <span className={MUTED}> — {step.note}</span>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      {failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(failed)}
        </p>
      ) : null}
      {confirmable ? (
        <div className="flex flex-col items-start gap-[var(--kern-space-2)]">
          <Button
            size="md"
            data-testid="workflow-confirm"
            disabled={busy || state.running}
            onClick={() => void approve()}
          >
            {t("plan.confirm.workflow")}
          </Button>
          <p className={MUTED}>{t("plan.chat.hint")}</p>
        </div>
      ) : null}
    </div>
  );
}
