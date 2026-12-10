import type { PlanStepInfo } from "protocol-ts";
import { useI18n } from "../i18n";
import { useProviders } from "../kernd-data";
import { agentRunnerLabel } from "./agent-runner-label";

/**
 * The steps a request goes through, in order, with who runs each one. Numbered
 * cards in a grid: the order reads on any width without arrows that wrap.
 */
export function WorkflowFlow({ steps }: { steps: readonly PlanStepInfo[] }) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  return (
    <ol
      aria-label={t("plan.steps.title")}
      className="grid grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] gap-[var(--kern-space-2)]"
    >
      {steps.map((step, index) => {
        const runner = agentRunnerLabel(
          step.provider ?? "",
          step.model,
          providers,
        );
        return (
          <li
            key={step.id}
            data-testid="plan-summary-step"
            className="flex min-w-0 items-start gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] bg-[var(--kern-color-bg)] px-[var(--kern-space-3)] py-[var(--kern-space-2)]"
          >
            <span
              aria-hidden
              className="flex size-5 shrink-0 items-center justify-center rounded-[var(--kern-radius-full)] bg-[var(--kern-color-surface)] text-[length:var(--kern-font-size-xs)] tabular-nums text-[var(--kern-color-text-muted)]"
            >
              {index + 1}
            </span>
            <span className="flex min-w-0 flex-col">
              <span className="truncate text-[length:var(--kern-font-size-sm)] font-medium">
                {step.agent}
              </span>
              <span className="truncate text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
                {runner !== "" ? runner : t("plan.workflow.byKern")}
              </span>
            </span>
          </li>
        );
      })}
    </ol>
  );
}
