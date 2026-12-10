import type { Backlog } from "protocol-ts";
import { useI18n } from "../i18n";
import { WorkflowFlow } from "./WorkflowFlow";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";
const BODY = "text-[length:var(--kern-font-size-sm)]";
const HEADING =
  "mt-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wider text-[var(--kern-color-text-muted)]";

/**
 * One version of the plan as text that reads on its own, in named sections so
 * each proposal shows what it adds: the features understood, the tasks with a
 * line each, the workflow with who runs each step, the route with its reason
 * and, only if there are any, the steps whose agent or model differ.
 */
export function PlanSummary({ backlog }: { backlog: Backlog }) {
  const { t } = useI18n();
  const phase = backlog.phase ?? "tasks";
  const understanding = backlog.understanding ?? null;
  const advice = backlog.advice ?? [];
  const stages = backlog.stages ?? [];
  const showRoute =
    phase !== "understanding" &&
    (backlog.route === "short" || backlog.routeReason != null);
  return (
    <div
      data-testid="plan-summary"
      data-version={backlog.version}
      className="flex flex-col gap-[var(--kern-space-2)]"
    >
      {understanding !== null ? (
        <div data-testid="plan-summary-understanding">
          <h4 className={HEADING}>{t("plan.section.features")}</h4>
          <p className={`${BODY} font-medium`}>{understanding.goal}</p>
          {(understanding.scope ?? []).length > 0 ? (
            <ul className={`list-inside list-disc ${BODY}`}>
              {(understanding.scope ?? []).map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          ) : null}
          {(understanding.assumptions ?? []).length > 0 ? (
            <p className={MUTED}>
              {t("plan.understanding.assumptions")}:{" "}
              {(understanding.assumptions ?? []).join("; ")}
            </p>
          ) : null}
        </div>
      ) : backlog.summary != null && backlog.items.length === 0 ? (
        <p className={BODY}>{backlog.summary}</p>
      ) : null}
      {stages.length > 0 ? (
        <ol className={`list-inside list-decimal ${MUTED}`}>
          {stages.map((stage) => (
            <li key={stage.name}>
              {stage.name}: {stage.summary}
            </li>
          ))}
        </ol>
      ) : null}
      {backlog.items.length > 0 ? (
        <h4 className={HEADING}>{t("plan.section.tasks")}</h4>
      ) : null}
      {backlog.items.length > 0 ? (
        <ol
          data-testid="plan-summary-tasks"
          className="flex flex-col gap-[var(--kern-space-1)]"
        >
          {backlog.items.map((item, index) => (
            <li key={item.key} className={BODY}>
              <span className="font-medium">
                {index + 1}. {item.title}
              </span>
              <span className="text-[var(--kern-color-text-muted)]">
                {" "}
                — {item.summary}
              </span>
            </li>
          ))}
        </ol>
      ) : null}
      {(backlog.workflowSteps ?? []).length > 0 ? (
        <div
          data-testid="plan-summary-steps"
          className="flex flex-col gap-[var(--kern-space-1)]"
        >
          <h4 className={HEADING}>{t("plan.workflow.title")}</h4>
          <WorkflowFlow steps={backlog.workflowSteps ?? []} />
          {(backlog.workflowSteps ?? []).some(
            (step) => (step.rules ?? []).length > 0,
          ) ? (
            <details>
              <summary className={`cursor-pointer ${MUTED}`}>
                {t("plan.steps.rules")}
              </summary>
              <ul className={`list-inside list-disc ${BODY}`}>
                {(backlog.workflowSteps ?? []).flatMap((step) =>
                  (step.rules ?? []).map((rule) => (
                    <li key={`${step.id}:${rule}`}>
                      <span className="font-medium">{step.agent}</span>: {rule}
                    </li>
                  )),
                )}
              </ul>
            </details>
          ) : null}
        </div>
      ) : null}
      {showRoute || advice.length > 0 ? (
        <div data-testid="plan-summary-workflow">
          {showRoute ? (
            <p className={BODY}>
              {backlog.route === "short"
                ? t("plan.workflow.short")
                : t("plan.workflow.full")}
              {backlog.routeReason != null ? (
                <span className="text-[var(--kern-color-text-muted)]">
                  {" "}
                  {backlog.routeReason}
                </span>
              ) : null}
            </p>
          ) : null}
          {advice.length > 0 ? (
            <ul className={`list-inside list-disc ${BODY}`}>
              {advice.map((step) => (
                <li key={step.step}>
                  <span className="font-medium">{step.agent}</span>:{" "}
                  {[step.provider, step.model].filter(Boolean).join(" · ")}
                  {step.note !== "" ? (
                    <span className="text-[var(--kern-color-text-muted)]">
                      {" "}
                      — {step.note}
                    </span>
                  ) : null}
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
