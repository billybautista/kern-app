import { ArrowRight } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { agentRunnerLabel } from "./agent-runner-label";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";
const BODY = "text-[length:var(--kern-font-size-sm)]";

/**
 * One version of the plan as text that reads on its own: what was understood,
 * the tasks with a line each, the route with its reason and, only if there are
 * any, the steps whose agent or model differ from the project workflow.
 */
export function PlanSummary({ backlog }: { backlog: Backlog }) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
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
          <p className={`${BODY} font-medium`}>{t("plan.workflow.title")}</p>
          <ol
            aria-label={t("plan.steps.title")}
            className="flex flex-wrap items-center gap-[var(--kern-space-1)]"
          >
            {(backlog.workflowSteps ?? []).map((step, index) => (
              <li
                key={step.id}
                data-testid="plan-summary-step"
                className="flex items-center gap-[var(--kern-space-1)]"
              >
                {index > 0 ? (
                  <ArrowRight
                    aria-hidden
                    size={14}
                    strokeWidth={1.75}
                    className="text-[var(--kern-color-text-muted)]"
                  />
                ) : null}
                <span
                  className={`rounded-[var(--kern-radius-full)] border border-[var(--kern-color-border)] px-[var(--kern-space-2)] py-[2px] ${BODY}`}
                >
                  {step.agent}
                  {agentRunnerLabel(
                    step.provider ?? "",
                    step.model,
                    providers,
                  ) !== "" ? (
                    <span className="text-[var(--kern-color-text-muted)]">
                      {" "}
                      ·{" "}
                      {agentRunnerLabel(
                        step.provider ?? "",
                        step.model,
                        providers,
                      )}
                    </span>
                  ) : null}
                </span>
              </li>
            ))}
          </ol>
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
