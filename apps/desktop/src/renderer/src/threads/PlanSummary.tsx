import { Check } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useI18n } from "../i18n";

const MUTED =
  "text-[length:var(--kern-font-size-md)] text-[var(--kern-color-text-muted)]";
const BODY = "text-[length:var(--kern-font-size-chat)] leading-relaxed";

/**
 * One version of the plan as text that reads on its own: what was understood,
 * the tasks with a line each, the route with its reason and, only if there are
 * any, the steps whose agent or model differ from the project workflow.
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
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      {understanding !== null ? (
        <div
          data-testid="plan-summary-understanding"
          className="flex flex-col gap-[var(--kern-space-4)]"
        >
          <p className="text-[length:var(--kern-font-size-xl)] font-semibold leading-snug tracking-tight">
            {understanding.goal}
          </p>
          {(understanding.scope ?? []).length > 0 ? (
            <ul className="flex flex-col gap-[var(--kern-space-2)]">
              {(understanding.scope ?? []).map((line) => (
                <li
                  key={line}
                  className={`flex items-start gap-[var(--kern-space-3)] ${BODY}`}
                >
                  <span
                    aria-hidden
                    className="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-soft)] text-[var(--kern-color-accent-text)]"
                  >
                    <Check size={12} strokeWidth={3} />
                  </span>
                  {line}
                </li>
              ))}
            </ul>
          ) : null}
          {(understanding.assumptions ?? []).length > 0 ? (
            <div className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] bg-[var(--kern-color-bg-sunken)] p-[var(--kern-space-4)]">
              <p className="text-[length:var(--kern-font-size-xs)] font-semibold uppercase tracking-wider text-[var(--kern-color-text-muted)]">
                {t("plan.understanding.assumptions")}
              </p>
              <ul className="flex flex-col gap-[var(--kern-space-1)]">
                {(understanding.assumptions ?? []).map((line) => (
                  <li
                    key={line}
                    className={`flex gap-[var(--kern-space-2)] ${MUTED}`}
                  >
                    <span aria-hidden>·</span>
                    {line}
                  </li>
                ))}
              </ul>
            </div>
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
        <div data-testid="plan-summary-steps">
          <p className={`${BODY} font-medium`}>{t("plan.steps.title")}</p>
          <ol className={`list-inside list-decimal ${BODY}`}>
            {(backlog.workflowSteps ?? []).map((step) => (
              <li key={step.id} data-testid="plan-summary-step">
                <span className="font-medium">{step.agent}</span>
                {(step.rules ?? []).length > 0 ? (
                  <ul className="ml-[var(--kern-space-4)] list-disc text-[var(--kern-color-text-muted)]">
                    {(step.rules ?? []).map((rule) => (
                      <li key={rule}>{rule}</li>
                    ))}
                  </ul>
                ) : (
                  <span className="text-[var(--kern-color-text-muted)]">
                    {" "}
                    — {t("plan.steps.noRules")}
                  </span>
                )}
              </li>
            ))}
          </ol>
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
