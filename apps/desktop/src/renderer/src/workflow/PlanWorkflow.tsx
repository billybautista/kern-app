import type { Backlog, PlanStepInfo } from "protocol-ts";
import { useState } from "react";
import { Button } from "ui";
import { ProviderModelPicker } from "../features/ProviderModelPicker";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useProviders } from "../kernd-data/use-providers";
import { agentRunnerLabel } from "../threads/agent-runner-label";
import { StepRulesEditor } from "./StepRulesEditor";
import { WorkflowGraph, type WorkflowNode } from "./WorkflowGraph";
import { roleOfStep } from "./workflow-roles";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const LABEL = "text-[length:var(--kern-font-size-sm)] font-medium";

/** What the plan can change of its workflow; each call makes a new version. */
export interface PlanWorkflowActions {
  advise: (step: string, provider: string, model: string) => Promise<void>;
  /** Empty rules go back to the project's. */
  rules: (step: string, rules: string[]) => Promise<void>;
  saveToProject: () => Promise<void>;
}

/**
 * The requests behind `PlanWorkflowActions` for a version of a plan, with the
 * error of the last one that failed. `reload` runs after each, so the plan
 * shows the version kernd stored.
 */
export function usePlanWorkflowActions(
  threadId: string,
  reload: () => Promise<void>,
): {
  actionsFor: (version: number) => PlanWorkflowActions;
  busy: boolean;
  failed: I18nKey | null;
} {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<I18nKey | null>(null);
  const act = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setFailed(null);
    try {
      await request();
    } catch (err: unknown) {
      setFailed(mapKerndErrorToI18nKey(err));
    }
    await reload();
    setBusy(false);
  };
  const client = getKerndClient();
  return {
    busy,
    failed,
    actionsFor: (version) => ({
      advise: (step, provider, model) =>
        act(() =>
          client.request("thread.plan_advise", {
            threadId,
            version,
            step,
            provider,
            model: model === "" ? null : model,
          }),
        ),
      rules: (step, rules) =>
        act(() =>
          client.request("thread.plan_rules", {
            threadId,
            version,
            step,
            rules,
          }),
        ),
      saveToProject: () =>
        act(() =>
          client.request("thread.plan_save_workflow", { threadId, version }),
        ),
    }),
  };
}

/**
 * Who runs a step in this plan. kernd already applies the plan's choice; a
 * plan stored before it did names the choice only in its advice.
 */
function runnerInPlan(
  backlog: Backlog,
  step: PlanStepInfo,
): { provider: string; model: string | null } {
  const own = (backlog.advice ?? []).find((entry) => entry.step === step.id);
  if (
    (step.provider ?? "") === "" &&
    own !== undefined &&
    own.provider !== ""
  ) {
    return { provider: own.provider, model: own.model ?? null };
  }
  return { provider: step.provider ?? "", model: step.model ?? null };
}

/** The rules a step follows in this plan: its own, or else the project's. */
function rulesInPlan(backlog: Backlog, step: PlanStepInfo): string[] {
  const own =
    (backlog.advice ?? []).find((entry) => entry.step === step.id)?.rules ?? [];
  return own.length > 0 ? own : (step.rules ?? []);
}

/**
 * The workflow a plan will run, as a tree. Choosing a step opens what this
 * plan can change of it: who runs it and its rules, for this request only,
 * and "save in the project" to keep them for the next ones. Without `actions`
 * (an older version, or once confirmed) it only shows.
 */
export function PlanWorkflow({
  backlog,
  actions,
  disabled,
}: {
  backlog: Backlog;
  actions?: PlanWorkflowActions | undefined;
  disabled?: boolean | undefined;
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const [selected, setSelected] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string[]>>({});
  const [saved, setSaved] = useState(false);
  const steps = backlog.workflowSteps ?? [];
  const advice = backlog.advice ?? [];
  if (steps.length === 0) {
    return null;
  }
  const edit = actions !== undefined && disabled !== true ? actions : undefined;
  const editable = edit !== undefined;

  const nodes: WorkflowNode[] = steps.map((step) => {
    const own = advice.find((entry) => entry.step === step.id);
    const { provider, model } = runnerInPlan(backlog, step);
    const runner = agentRunnerLabel(provider, model, providers);
    return {
      id: step.id,
      name: step.agent,
      role: roleOfStep(step.id, step.agent, provider),
      detail: runner !== "" ? runner : t("plan.workflow.byKern"),
      rules: (drafts[step.id] ?? rulesInPlan(backlog, step)).length,
      changed: own !== undefined || drafts[step.id] !== undefined,
    };
  });
  const step = steps.find((entry) => entry.id === selected) ?? null;
  const ownRules =
    step === null
      ? []
      : (advice.find((entry) => entry.step === step.id)?.rules ?? []);
  const pending = step === null ? undefined : drafts[step.id];
  const runner = step === null ? null : runnerInPlan(backlog, step);
  const forget = (id: string) =>
    setDrafts((current) => {
      const { [id]: _done, ...rest } = current;
      return rest;
    });

  return (
    <div
      data-testid="plan-workflow-graph"
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <WorkflowGraph
        nodes={nodes}
        label={t("plan.steps.title")}
        root={t("workflow.graph.root")}
        selectedId={selected}
        onSelect={(id) =>
          setSelected((current) => (current === id ? null : id))
        }
        listTestId="plan-summary-steps-list"
        nodeTestId="plan-summary-step"
      />
      {step !== null ? (
        <section
          data-testid="plan-step-rules"
          data-step-id={step.id}
          aria-label={t("workflow.inspector.title", { step: step.agent })}
          className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
        >
          <header className="flex flex-wrap items-baseline justify-between gap-[var(--kern-space-2)]">
            <h5 className="text-[length:var(--kern-font-size-md)] font-semibold">
              {step.agent}
            </h5>
            <span className={MUTED}>{t("plan.rules.onlyThis")}</span>
          </header>
          {runner !== null && runner.provider !== "" ? (
            <div className="flex flex-col gap-[var(--kern-space-1)]">
              <span className={LABEL}>{t("workflow.inspector.runner")}</span>
              <ProviderModelPicker
                compact
                value={{ provider: runner.provider, model: runner.model ?? "" }}
                providers={providers}
                disabled={!editable}
                providerAriaLabel={t("plan.advice.providerAria", {
                  step: step.id,
                })}
                modelAriaLabel={t("plan.advice.modelAria", { step: step.id })}
                onChange={(next) => {
                  if (next !== null && edit !== undefined) {
                    void edit.advise(step.id, next.provider, next.model);
                  }
                }}
              />
            </div>
          ) : null}
          <div className="flex flex-col gap-[var(--kern-space-1)]">
            <span className={LABEL}>{t("workflow.stepRules.label")}</span>
            <p className={MUTED}>{t("plan.rules.hint")}</p>
            <StepRulesEditor
              stepName={step.agent}
              rules={pending ?? rulesInPlan(backlog, step)}
              disabled={!editable}
              onChange={(rules) =>
                setDrafts((current) => ({ ...current, [step.id]: rules }))
              }
            />
            {edit !== undefined ? (
              <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
                <Button
                  size="sm"
                  data-testid="plan-step-rules-save"
                  disabled={pending === undefined}
                  onClick={() =>
                    void edit
                      .rules(step.id, pending ?? [])
                      .then(() => forget(step.id))
                  }
                >
                  {t("plan.rules.apply")}
                </Button>
                {pending !== undefined ? (
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => forget(step.id)}
                  >
                    {t("plan.rules.discard")}
                  </Button>
                ) : ownRules.length > 0 ? (
                  <Button
                    size="sm"
                    variant="ghost"
                    data-testid="plan-step-rules-reset"
                    onClick={() => void edit.rules(step.id, [])}
                  >
                    {t("plan.rules.reset")}
                  </Button>
                ) : null}
                {pending !== undefined ? (
                  <span
                    data-testid="plan-step-rules-pending"
                    className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-warning)]"
                  >
                    {t("plan.rules.pending")}
                  </span>
                ) : null}
              </div>
            ) : null}
          </div>
          <p data-testid="plan-guarantees" className={MUTED}>
            {t("plan.rules.guarantees")}
          </p>
        </section>
      ) : editable ? (
        <p className={MUTED}>{t("workflow.graph.pickHint")}</p>
      ) : null}
      {edit !== undefined ? (
        <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant="secondary"
            data-testid="plan-save-workflow"
            disabled={advice.length === 0}
            onClick={() => void edit.saveToProject().then(() => setSaved(true))}
          >
            {t("plan.rules.saveProject")}
          </Button>
          {saved ? (
            <span data-testid="plan-save-workflow-done" className={MUTED}>
              {t("plan.rules.saved")}
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
