import { Check } from "lucide-react";
import type { Backlog } from "protocol-ts";
import { useI18n } from "../i18n";

const MUTED =
  "text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]";
const BODY = "text-[length:var(--kern-font-size-md)] leading-relaxed";
const HEADING =
  "text-[length:var(--kern-font-size-sm)] font-semibold uppercase tracking-wider text-[var(--kern-color-text-muted)]";

/**
 * One version of the plan as text that reads on its own, in named sections so
 * each proposal shows what it adds: the features understood, and the tasks with a
 * line each. The workflow has its own view.
 */
export function PlanSummary({
  backlog,
  only,
}: {
  backlog: Backlog;
  /** One plan of the two, when each has its own card. */
  only?: "features" | "tasks";
}) {
  const { t } = useI18n();
  const understanding =
    only === "tasks" ? null : (backlog.understanding ?? null);
  const stages = only === "features" ? [] : (backlog.stages ?? []);
  const items = only === "features" ? [] : backlog.items;
  return (
    <div
      data-testid="plan-summary"
      data-version={backlog.version}
      className="flex flex-col gap-[var(--kern-space-4)]"
    >
      {understanding !== null ? (
        <div
          data-testid="plan-summary-understanding"
          className="flex flex-col gap-[var(--kern-space-3)]"
        >
          <p className="text-[length:var(--kern-font-size-lg)] leading-relaxed text-[var(--kern-color-text)]">
            {understanding.goal}
          </p>
          {(understanding.scope ?? []).length > 0 ? (
            <div className="flex flex-col gap-[var(--kern-space-2)]">
              <h4 className={HEADING}>{t("plan.understanding.scope")}</h4>
              <ul className="flex flex-col gap-[var(--kern-space-2)]">
                {(understanding.scope ?? []).map((line) => (
                  <li
                    key={line}
                    className={`flex items-start gap-[var(--kern-space-2)] ${BODY}`}
                  >
                    <Check
                      aria-hidden
                      size={16}
                      strokeWidth={2.25}
                      className="mt-[0.3em] shrink-0 text-[var(--kern-color-accent-text)]"
                    />
                    <span>{line}</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          {(understanding.assumptions ?? []).length > 0 ? (
            <div className="flex flex-col gap-[var(--kern-space-1)] rounded-[var(--kern-radius-lg)] bg-[var(--kern-color-bg-sunken)] p-[var(--kern-space-3)]">
              <h4 className={HEADING}>{t("plan.understanding.assumptions")}</h4>
              <ul className="flex list-outside list-disc flex-col gap-[var(--kern-space-1)] pl-[var(--kern-space-4)] text-[length:var(--kern-font-size-sm)] leading-relaxed text-[var(--kern-color-text-muted)]">
                {(understanding.assumptions ?? []).map((line) => (
                  <li key={line}>{line.replace(/[.;]+$/, "")}</li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : only !== "tasks" &&
        backlog.summary != null &&
        backlog.items.length === 0 ? (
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
      {items.length > 0 ? (
        <div className="flex flex-col gap-[var(--kern-space-2)]">
          <h4 className={HEADING}>{t("plan.section.tasks")}</h4>
          <ol
            data-testid="plan-summary-tasks"
            className="flex flex-col gap-[var(--kern-space-2)]"
          >
            {items.map((item, index) => (
              <li
                key={item.key}
                className={`flex items-start gap-[var(--kern-space-3)] ${BODY}`}
              >
                <span className="mt-[0.15em] flex size-5 shrink-0 items-center justify-center rounded-[var(--kern-radius-full)] bg-[var(--kern-color-bg-sunken)] text-[length:var(--kern-font-size-xs)] font-medium text-[var(--kern-color-text-muted)]">
                  {index + 1}
                </span>
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium">{item.title}</span>
                  {item.summary !== "" ? (
                    <span className="text-[var(--kern-color-text-muted)]">
                      {item.summary}
                    </span>
                  ) : null}
                </span>
              </li>
            ))}
          </ol>
        </div>
      ) : null}
    </div>
  );
}
