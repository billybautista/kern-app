import { Lock } from "lucide-react";
import type { PlanAgentInfo } from "protocol-ts";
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
  TEAM_ROLE_AVATARS,
  TEAM_ROLE_KEYS,
  teamAgentChanged,
  teamAgentIdOf,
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

function FixedRules({ title, rules }: { title: string; rules: string[] }) {
  if (rules.length === 0) {
    return null;
  }
  return (
    <Section title={title}>
      <ul className="flex list-inside list-disc flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
        {rules.map((rule) => (
          <li key={rule}>{rule}</li>
        ))}
      </ul>
    </Section>
  );
}

/**
 * One agent of the team in a plan: what this request changes of it, its
 * models and the rules it adds to the agent's and the project's.
 */
function TeamAgentDetails({
  agent,
  actions,
  editable,
}: {
  agent: PlanAgentInfo;
  actions: PlanWorkflowActions;
  editable: boolean;
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const [draft, setDraft] = useState<string[] | undefined>(undefined);
  const primary = agent.modelChain[0];
  const sessionChain = agent.modelsChanged ? agent.modelChain : [];

  return (
    <div
      data-testid="team-agent-panel"
      data-agent-id={agent.id}
      className="flex flex-col gap-[var(--kern-space-6)]"
    >
      <header className="flex flex-col items-center gap-[var(--kern-space-2)] pt-[var(--kern-space-4)] text-center">
        <RoleAvatar role={TEAM_ROLE_AVATARS[agent.role]} size="lg" />
        <h2 className="text-[length:var(--kern-font-size-xl)] font-semibold">
          {agent.name}
        </h2>
        <p className={MUTED}>
          {t(TEAM_ROLE_KEYS[agent.role])}
          {agent.specialty !== "" ? ` · ${agent.specialty}` : ""}
        </p>
        {teamAgentChanged(agent) ? (
          <span className="rounded-[var(--kern-radius-full)] bg-[var(--kern-color-accent-soft)] px-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-accent-text)]">
            {t("workflow.graph.changed")}
          </span>
        ) : null}
      </header>

      <Section
        title={t("plan.team.models")}
        aside={
          editable && agent.modelsChanged ? (
            <Button
              size="sm"
              variant="ghost"
              data-testid="team-agent-models-reset"
              onClick={() =>
                void actions.agent(agent.id, [], agent.sessionRules)
              }
            >
              {t("plan.team.modelsReset")}
            </Button>
          ) : null
        }
      >
        <ProviderModelPicker
          value={{
            provider: primary?.providerId ?? "",
            model: primary?.modelId ?? "",
          }}
          providers={providers}
          disabled={!editable}
          providerAriaLabel={`${agent.name} ${t("settings.team.provider")}`}
          modelAriaLabel={`${agent.name} ${t("settings.team.model")}`}
          onChange={(next) => {
            if (next === null) {
              return;
            }
            void actions.agent(
              agent.id,
              [
                {
                  providerId: next.provider,
                  ...(next.model !== "" ? { modelId: next.model } : {}),
                },
                ...agent.modelChain.slice(1),
              ],
              agent.sessionRules,
            );
          }}
        />
      </Section>

      <FixedRules title={t("plan.team.agentRules")} rules={agent.agentRules} />
      <FixedRules
        title={t("plan.team.projectRules")}
        rules={agent.projectRules}
      />

      <Section
        title={t("plan.team.sessionRules")}
        aside={
          draft !== undefined ? (
            <span className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-warning)]">
              {t("plan.rules.pending")}
            </span>
          ) : null
        }
      >
        <div data-testid="team-agent-session-rules">
          <StepRulesEditor
            stepName={agent.name}
            rules={draft ?? agent.sessionRules}
            disabled={!editable}
            onChange={setDraft}
          />
        </div>
        {editable && draft !== undefined ? (
          <div className="flex flex-wrap items-center gap-[var(--kern-space-2)]">
            <Button
              size="sm"
              data-testid="team-agent-rules-save"
              onClick={() =>
                void actions
                  .agent(agent.id, sessionChain, draft)
                  .then(() => setDraft(undefined))
              }
            >
              {t("plan.rules.apply")}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setDraft(undefined)}
            >
              {t("plan.rules.discard")}
            </Button>
          </div>
        ) : null}
      </Section>
      <p className={`${MUTED} px-[var(--kern-space-1)]`}>
        {t("plan.team.sessionHint")}
      </p>

      <p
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
  const teamId =
    open !== null && open.threadId === threadId
      ? teamAgentIdOf(open.step)
      : null;
  const teamAgent =
    teamId === null
      ? undefined
      : (latest?.team ?? []).find((entry) => entry.id === teamId);
  const agent =
    open === null || open.threadId !== threadId || latest === undefined
      ? undefined
      : planAgents(latest, providers).find(
          (entry) => entry.step.id === open.step,
        );
  if (
    latest === undefined ||
    (agent === undefined && teamAgent === undefined)
  ) {
    return <p className={MUTED}>{t("session.panel.agent.empty")}</p>;
  }
  const editable =
    latest.approvedAt == null && state?.running !== true && !planActions.busy;
  return (
    <div className="flex flex-col gap-[var(--kern-space-3)]">
      {teamAgent !== undefined ? (
        <TeamAgentDetails
          key={`${teamAgent.id}:${latest.version}`}
          agent={teamAgent}
          actions={planActions.actionsFor(latest.version)}
          editable={editable}
        />
      ) : agent !== undefined ? (
        <AgentDetails
          key={`${agent.step.id}:${latest.version}`}
          agent={agent}
          actions={planActions.actionsFor(latest.version)}
          editable={editable}
        />
      ) : null}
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
