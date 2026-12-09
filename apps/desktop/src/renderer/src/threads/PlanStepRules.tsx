import type { Backlog } from "protocol-ts";
import { useState } from "react";
import { Button, Textarea } from "ui";
import { useI18n } from "../i18n";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

function rulesOf(text: string): string[] {
  return text
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
}

/**
 * The rules each step of the workflow follows in this plan, one per line. What
 * is written here applies to this feature only; "save in the project" writes
 * the plan's steps into the workflow every next feature starts from. Kern's
 * guarantees are not rules: they are listed apart and cannot be edited.
 */
export function PlanStepRules({
  backlog,
  disabled,
  onRules,
  onSaveToProject,
}: {
  backlog: Backlog;
  disabled: boolean;
  onRules: (step: string, rules: string[]) => Promise<void>;
  onSaveToProject: () => Promise<void>;
}) {
  const { t } = useI18n();
  const steps = backlog.workflowSteps ?? [];
  const advice = backlog.advice ?? [];
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [saved, setSaved] = useState(false);
  if (steps.length === 0) {
    return null;
  }
  const textOf = (id: string, projectRules: readonly string[]): string => {
    const draft = drafts[id];
    if (draft !== undefined) {
      return draft;
    }
    const own = advice.find((entry) => entry.step === id)?.rules ?? [];
    return (own.length > 0 ? own : projectRules).join("\n");
  };
  return (
    <details
      data-testid="plan-step-rules"
      className="flex flex-col gap-[var(--kern-space-2)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-2)]"
    >
      <summary className="kern-focus-ring cursor-pointer text-[length:var(--kern-font-size-sm)] font-medium">
        {t("plan.rules.title")}
      </summary>
      <p className={MUTED}>{t("plan.rules.hint")}</p>
      <ul className="flex flex-col gap-[var(--kern-space-3)]">
        {steps.map((step) => {
          const text = textOf(step.id, step.rules ?? []);
          return (
            <li
              key={step.id}
              data-testid="plan-step-rule"
              data-step-id={step.id}
              className="flex flex-col gap-[var(--kern-space-1)]"
            >
              <label
                className="text-[length:var(--kern-font-size-sm)] font-medium"
                htmlFor={`plan-rules-${step.id}`}
              >
                {step.agent}
              </label>
              <Textarea
                id={`plan-rules-${step.id}`}
                rows={2}
                value={text}
                disabled={disabled}
                placeholder={t("plan.rules.placeholder")}
                onChange={(event) =>
                  setDrafts((current) => ({
                    ...current,
                    [step.id]: event.target.value,
                  }))
                }
              />
              <div>
                <Button
                  size="sm"
                  variant="secondary"
                  data-testid="plan-step-rules-save"
                  disabled={disabled || drafts[step.id] === undefined}
                  onClick={() =>
                    void onRules(step.id, rulesOf(text)).then(() =>
                      setDrafts((current) => {
                        const { [step.id]: _done, ...rest } = current;
                        return rest;
                      }),
                    )
                  }
                >
                  {t("plan.rules.apply")}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
      <p data-testid="plan-guarantees" className={MUTED}>
        {t("plan.rules.guarantees")}
      </p>
      <div className="flex items-center gap-[var(--kern-space-2)]">
        <Button
          size="sm"
          variant="secondary"
          data-testid="plan-save-workflow"
          disabled={disabled || advice.length === 0}
          onClick={() => void onSaveToProject().then(() => setSaved(true))}
        >
          {t("plan.rules.saveProject")}
        </Button>
        {saved ? (
          <span data-testid="plan-save-workflow-done" className={MUTED}>
            {t("plan.rules.saved")}
          </span>
        ) : null}
      </div>
    </details>
  );
}
