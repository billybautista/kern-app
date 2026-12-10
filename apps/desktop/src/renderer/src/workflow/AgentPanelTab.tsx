import { Lock } from "lucide-react";
import type { ReactNode } from "react";
import { useState } from "react";
import { Button } from "ui";
import { ProviderModelPicker } from "../features/ProviderModelPicker";
import { useI18n } from "../i18n";
import { useBacklog } from "../kernd-data";
import { useProviders } from "../kernd-data/use-providers";
import { sessionPanelAgentStore } from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import {
  type PlanAgent,
  type PlanWorkflowActions,
  planAgents,
  usePlanWorkflowActions,
} from "./PlanWorkflow";
import { StepRulesEditor } from "./StepRulesEditor";
import { RoleAvatar } from "./WorkflowGraph";
import { ROLE_CAPTION_KEYS } from "./workflow-roles";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

function Section({
  title,
  aside,
  children,
}: {
  title: string;
  aside?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-[var(--kern-space-2)]">
      <header className="flex items-baseline justify-between gap-[var(--kern-space-2)] px-[var(--kern-space-1)]">
        <h3 className={MUTED}>{title}</h3>
        {aside}
      </header>
      <div className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-3)]">
        {children}
      </div>
    </section>
  );
}

/**
 * One agent of a plan, as the side panel shows it: who it is and what it runs
 * on, and what this request changes of it (its AI and model, its rules), with
 * "save in the project" to keep that for the next requests.
 */
function AgentDetails({
  agent,
  actions,
  editable,
}: {
  agent: PlanAgent;
  actions: PlanWorkflowActions;
  editable: boolean;
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const [draft, setDraft] = useState<string[] | undefined>(undefined);
  const [saved, setSaved] = useState(false);
  const step = agent.step;
  const ownRules = agent.changed && agent.rules.length > 0;

  return (
    <div
      data-testid="agent-panel"
      data-step-id={step.id}
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <header className="flex flex-col items-center gap-[var(--kern-space-2)] pt-[var(--kern-space-4)] text-center">
        <RoleAvatar role={agent.role} size="lg" />
        <h2 className="text-[length:var(--kern-font-size-xl)] font-semibold">
          {step.agent}
        </h2>
        <p className={MUTED}>
          {t(ROLE_CAPTION_KEYS[agent.role])} · {agent.runner}
        </p>
        {agent.changed ? (
          <span className="rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-soft)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-accent-text)]">
            {t("workflow.graph.changed")}
          </span>
        ) : null}
        {agent.note !== "" ? (
          <p data-testid="agent-panel-note" className={MUTED}>
            {agent.note}
          </p>
        ) : null}
      </header>

      {(step.responsibility ?? "") !== "" ? (
        <Section title={t("workflow.agent.does")}>
          <p
            data-testid="agent-panel-responsibility"
            className="text-[length:var(--kern-font-size-sm)]"
          >
            {step.responsibility}
          </p>
        </Section>
      ) : null}

      <Section title={t("workflow.inspector.runner")}>
        <ProviderModelPicker
          value={{ provider: agent.provider, model: agent.model ?? "" }}
          providers={providers}
          disabled={!editable}
          providerAriaLabel={t("plan.advice.providerAria", { step: step.id })}
          modelAriaLabel={t("plan.advice.modelAria", { step: step.id })}
          onChange={(next) => {
            if (next !== null) {
              void actions.advise(step.id, next.provider, next.model);
            }
          }}
        />
      </Section>

      <Section
        title={t("workflow.agent.rulesThis")}
        aside={
          draft !== undefined ? (
            <span
              data-testid="plan-step-rules-pending"
              className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-warning)]"
            >
              {t("plan.rules.pending")}
            </span>
          ) : null
        }
      >
        <div data-testid="plan-step-rules" data-step-id={step.id}>
          <StepRulesEditor
            stepName={step.agent}
            rules={draft ?? agent.rules}
            disabled={!editable}
            onChange={setDraft}
          />
        </div>
        {editable ? (
          <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
            <Button
              size="sm"
              data-testid="plan-step-rules-save"
              disabled={draft === undefined}
              onClick={() =>
                void actions
                  .rules(step.id, draft ?? [])
                  .then(() => setDraft(undefined))
              }
            >
              {t("plan.rules.apply")}
            </Button>
            {draft !== undefined ? (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setDraft(undefined)}
              >
                {t("plan.rules.discard")}
              </Button>
            ) : ownRules ? (
              <Button
                size="sm"
                variant="ghost"
                data-testid="plan-step-rules-reset"
                onClick={() => void actions.rules(step.id, [])}
              >
                {t("plan.rules.reset")}
              </Button>
            ) : null}
          </div>
        ) : null}
      </Section>
      <p className={`${MUTED} px-[var(--kern-space-1)]`}>
        {t("plan.rules.hint")}
      </p>

      <p
        data-testid="plan-guarantees"
        className={`${MUTED} flex gap-[var(--kern-space-2)] px-[var(--kern-space-1)]`}
      >
        <Lock
          aria-hidden
          size={14}
          strokeWidth={1.75}
          className="mt-0.5 shrink-0"
        />
        {t("plan.rules.guarantees")}
      </p>

      {editable ? (
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <Button
            variant="secondary"
            data-testid="plan-save-workflow"
            disabled={!agent.changed}
            onClick={() =>
              void actions.saveToProject().then(() => setSaved(true))
            }
          >
            {t("plan.rules.saveProject")}
          </Button>
          {saved ? (
            <span data-testid="plan-save-workflow-done" className={MUTED}>
              {t("plan.rules.saved")}
            </span>
          ) : (
            <span className={MUTED}>{t("plan.rules.onlyThis")}</span>
          )}
        </div>
      ) : null}
    </div>
  );
}

/** The agent tab of the session panel: the plan's agent the user opened. */
export function AgentPanelTab({
  threadId,
  chatRunning,
}: {
  threadId: string;
  chatRunning: boolean;
}) {
  const { t } = useI18n();
  const open = usePersistedStore(sessionPanelAgentStore);
  const providers = useProviders().data ?? [];
  const { state, reload } = useBacklog(threadId, chatRunning);
  const planActions = usePlanWorkflowActions(threadId, reload);
  const latest = state?.versions.at(-1);
  const agent =
    open === null || open.threadId !== threadId || latest === undefined
      ? undefined
      : planAgents(latest, providers).find(
          (entry) => entry.step.id === open.step,
        );
  if (latest === undefined || agent === undefined) {
    return <p className={MUTED}>{t("session.panel.agent.empty")}</p>;
  }
  const editable =
    latest.approvedAt == null && state?.running !== true && !planActions.busy;
  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      <AgentDetails
        key={`${agent.step.id}:${latest.version}`}
        agent={agent}
        actions={planActions.actionsFor(latest.version)}
        editable={editable}
      />
      {latest.approvedAt != null ? (
        <p className={MUTED}>{t("session.panel.agent.approved")}</p>
      ) : null}
      {planActions.failed !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(planActions.failed)}
        </p>
      ) : null}
    </div>
  );
}
