import type {
  Backlog,
  ModelRef,
  PlanAgentInfo,
  PlanStepInfo,
  ProviderInfo,
  TeamRole,
} from "protocol-ts";
import { useState } from "react";
import { ProviderIcon } from "../chat/ProviderIcon";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { backlogChanged } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { useProviders } from "../kernd-data/use-providers";
import {
  openAgentPanel,
  sessionPanelAgentStore,
  sessionPanelOpenStore,
  sessionPanelTabStore,
} from "../state/layout-store";
import { usePersistedStore } from "../state/persisted-store";
import {
  agentModelName,
  agentRunnerLabel,
} from "../threads/agent-runner-label";
import { RoleAvatar } from "./WorkflowGraph";
import { roleOfStep, type WorkflowRole } from "./workflow-roles";

/** What the plan can change of its workflow; each call makes a new version. */
export interface PlanWorkflowActions {
  advise: (step: string, provider: string, model: string) => Promise<void>;
  /** Empty rules go back to the project's. */
  rules: (step: string, rules: string[]) => Promise<void>;
  /** Models and rules of one agent of the team in this session. */
  agent: (
    agentId: string,
    modelChain: ModelRef[],
    rules: string[],
  ) => Promise<void>;
  /** Gives a task to another dev. */
  assign: (key: string, assignee: string) => Promise<void>;
}

/** The side panel opens an agent of the team under this key. */
const TEAM_KEY = "team:";

export function teamAgentKey(agentId: string): string {
  return `${TEAM_KEY}${agentId}`;
}

export function teamAgentIdOf(key: string): string | null {
  return key.startsWith(TEAM_KEY) ? key.slice(TEAM_KEY.length) : null;
}

export const TEAM_ROLE_AVATARS: Record<TeamRole, WorkflowRole> = {
  pm: "analyst",
  tech_lead: "architect",
  dev: "developer",
};

export const TEAM_ROLE_KEYS: Record<TeamRole, I18nKey> = {
  pm: "plan.team.role.pm",
  tech_lead: "plan.team.role.techLead",
  dev: "plan.team.role.dev",
};

/** The agent changed for this session: other models or rules of its own. */
export function teamAgentChanged(agent: PlanAgentInfo): boolean {
  return agent.modelsChanged || agent.sessionRules.length > 0;
}

/**
 * The requests behind `PlanWorkflowActions` for a version of a plan, with the
 * error of the last one that failed. After each, `reload` runs and every
 * other view of the plan reloads too.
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
    backlogChanged(threadId);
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
      agent: (agentId, modelChain, rules) =>
        act(() =>
          client.request("thread.plan_agent", {
            threadId,
            version,
            agentId,
            modelChain,
            rules,
          }),
        ),
      assign: (key, assignee) =>
        act(() =>
          client.request("thread.plan_assign", {
            threadId,
            version,
            key,
            assignee,
          }),
        ),
    }),
  };
}

/**
 * Who runs a step in this plan. kernd already applies the plan's choice; a
 * plan stored before it did names the choice only in its advice.
 */
export function runnerInPlan(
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
export function rulesInPlan(backlog: Backlog, step: PlanStepInfo): string[] {
  const own =
    (backlog.advice ?? []).find((entry) => entry.step === step.id)?.rules ?? [];
  return own.length > 0 ? own : (step.rules ?? []);
}

/** The provider as its icon, then the model: the name is in the tooltip. */
function RunnerLine({
  provider,
  model,
  providers,
}: {
  provider: string;
  model: string | null | undefined;
  providers: readonly ProviderInfo[];
}) {
  return (
    <span
      title={agentRunnerLabel(provider, model, providers)}
      className="flex min-w-0 items-center gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]"
    >
      <ProviderIcon provider={provider} size={14} />
      <span className="truncate">
        {agentModelName(provider, model, providers)}
      </span>
    </span>
  );
}

export interface PlanAgent {
  step: PlanStepInfo;
  role: WorkflowRole;
  /** "Claude Code · Opus 5.5". */
  runner: string;
  provider: string;
  model: string | null;
  rules: string[];
  /** The plan changed who runs it or its rules, for this request only. */
  changed: boolean;
  /** Why the planner set the agent up this way, when it said. */
  note: string;
}

/**
 * The agents of a plan, in the order they work. Steps Kern runs itself (the
 * pull request, checks) are not agents and are left out.
 */
export function planAgents(
  backlog: Backlog,
  providers: readonly ProviderInfo[],
): PlanAgent[] {
  return (backlog.workflowSteps ?? []).flatMap((step) => {
    const { provider, model } = runnerInPlan(backlog, step);
    if (provider === "") {
      return [];
    }
    return [
      {
        step,
        role: roleOfStep(step.id, step.agent, provider),
        runner: agentRunnerLabel(provider, model, providers),
        provider,
        model,
        rules: rulesInPlan(backlog, step),
        changed: (backlog.advice ?? []).some((entry) => entry.step === step.id),
        note:
          (backlog.advice ?? []).find((entry) => entry.step === step.id)
            ?.note ?? "",
      },
    ];
  });
}

/**
 * The agents a plan will put to work, each with the model it runs on. Choosing
 * one opens it in the side panel, where this request's setup is edited. With
 * no `threadId` (an older version) it only shows.
 */
export function PlanWorkflow({
  backlog,
  threadId,
}: {
  backlog: Backlog;
  threadId?: string | undefined;
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const open = usePersistedStore(sessionPanelAgentStore);
  const panelOpen = usePersistedStore(sessionPanelOpenStore);
  const panelTab = usePersistedStore(sessionPanelTabStore);
  const agents = planAgents(backlog, providers);
  // A medium request is planned by the Tech Lead alone.
  const team = (backlog.team ?? []).filter(
    (agent) => backlog.level !== "medium" || agent.role !== "pm",
  );
  if (agents.length === 0 && team.length === 0) {
    return null;
  }
  const openStep =
    panelOpen &&
    panelTab === "agent" &&
    open !== null &&
    open.threadId === threadId
      ? open.step
      : null;

  if (team.length > 0) {
    return (
      <ol
        aria-label={t("plan.team.title")}
        data-testid="plan-team-agents"
        className="flex flex-wrap items-stretch gap-[var(--kern-space-2)]"
      >
        {team.map((agent) => {
          const key = teamAgentKey(agent.id);
          const selected = key === openStep;
          const primary = agent.modelChain[0];
          const changed = teamAgentChanged(agent);
          const frame = `flex min-w-0 items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border py-[var(--kern-space-2)] pr-[var(--kern-space-3)] pl-[var(--kern-space-2)] ${
            selected
              ? "border-[var(--kern-color-accent-text)] bg-[var(--kern-color-surface)]"
              : "border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
          }`;
          const body = (
            <>
              <span className="relative">
                <RoleAvatar
                  role={TEAM_ROLE_AVATARS[agent.role]}
                  size="md"
                  solid
                />
                {changed ? (
                  <span
                    aria-hidden
                    className="absolute -top-0.5 -right-0.5 size-2 rounded-[var(--kern-radius-full)] border border-[var(--kern-color-bg)] bg-[var(--kern-color-accent-text)]"
                  />
                ) : null}
              </span>
              <span className="flex min-w-0 flex-col text-left">
                <span className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                  {agent.name}
                </span>
                <RunnerLine
                  provider={primary?.providerId ?? ""}
                  model={primary?.modelId}
                  providers={providers}
                />
              </span>
            </>
          );
          return (
            <li
              key={agent.id}
              data-testid="plan-team-agent"
              data-agent-id={agent.id}
              className="min-w-0"
            >
              {threadId !== undefined ? (
                <button
                  type="button"
                  aria-pressed={selected}
                  title={t("workflow.agent.open", { name: agent.name })}
                  onClick={() => openAgentPanel(threadId, key)}
                  className={`kern-focus-ring cursor-pointer hover:bg-[var(--kern-color-surface)] ${frame}`}
                >
                  {body}
                </button>
              ) : (
                <div className={frame}>{body}</div>
              )}
            </li>
          );
        })}
      </ol>
    );
  }

  return (
    <ol
      aria-label={t("plan.steps.title")}
      data-testid="plan-workflow-agents"
      className="flex flex-wrap items-stretch gap-[var(--kern-space-2)]"
    >
      {agents.map((agent) => {
        const selected = agent.step.id === openStep;
        const body = (
          <>
            <span className="relative">
              <RoleAvatar role={agent.role} size="md" solid />
              {agent.changed ? (
                <span
                  aria-hidden
                  className="absolute -top-0.5 -right-0.5 size-2 rounded-[var(--kern-radius-full)] border border-[var(--kern-color-bg)] bg-[var(--kern-color-accent-text)]"
                />
              ) : null}
            </span>
            <span className="flex min-w-0 flex-col text-left">
              <span className="truncate text-[length:var(--kern-font-size-md)] font-medium">
                {agent.step.agent}
              </span>
              <RunnerLine
                provider={agent.provider}
                model={agent.model}
                providers={providers}
              />
            </span>
          </>
        );
        const frame = `flex min-w-0 items-center gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border py-[var(--kern-space-2)] pr-[var(--kern-space-3)] pl-[var(--kern-space-2)] ${
          selected
            ? "border-[var(--kern-color-accent-text)] bg-[var(--kern-color-surface)]"
            : "border-[var(--kern-color-border)] bg-[var(--kern-color-bg)]"
        }`;
        return (
          <li
            key={agent.step.id}
            data-testid="plan-summary-step"
            data-step-id={agent.step.id}
            className="min-w-0"
          >
            {threadId !== undefined ? (
              <button
                type="button"
                aria-pressed={selected}
                title={t("workflow.agent.open", { name: agent.step.agent })}
                onClick={() => openAgentPanel(threadId, agent.step.id)}
                className={`kern-focus-ring cursor-pointer hover:bg-[var(--kern-color-surface)] ${frame}`}
              >
                {body}
              </button>
            ) : (
              <div className={frame}>{body}</div>
            )}
          </li>
        );
      })}
    </ol>
  );
}
