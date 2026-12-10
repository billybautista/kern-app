import type { ProjectAgentRulesResult, TeamAgent } from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, useToast } from "ui";
import { type I18nKey, useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { useTeam } from "../kernd-data";
import { mapKerndErrorToI18nKey } from "../kernd-data/error-mapping";
import { TEAM_ROLE_KEYS } from "../workflow/PlanWorkflow";
import { StepRulesEditor } from "../workflow/StepRulesEditor";

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";

/**
 * The rules this project adds to each agent of the team. They go after the
 * agent's own rules; a session can add more on top.
 */
export function ProjectTeamRules({
  workspaceId,
  projectId,
}: {
  workspaceId: string;
  projectId: string;
}) {
  const { t } = useI18n();
  const team = useTeam(workspaceId);
  const [rules, setRules] = useState<ProjectAgentRulesResult["rules"] | null>(
    null,
  );
  const [error, setError] = useState<I18nKey | null>(null);

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("project.agent_rules.get", { projectId })
      .then((result) => {
        if (!stop) {
          setRules(result.rules);
        }
      })
      .catch((reason: unknown) => {
        if (!stop) {
          setError(mapKerndErrorToI18nKey(reason));
        }
      });
    return () => {
      stop = true;
    };
  }, [projectId]);

  async function save(agentId: string, next: string[]): Promise<boolean> {
    try {
      const result = await getKerndClient().request("project.agent_rules.set", {
        projectId,
        agentId,
        rules: next,
      });
      setRules(result.rules);
      setError(null);
      return true;
    } catch (reason) {
      setError(mapKerndErrorToI18nKey(reason));
      return false;
    }
  }

  return (
    <section
      data-testid="project-team-rules"
      aria-label={t("project.team.title")}
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <div className="flex flex-col gap-[var(--kern-space-1)]">
        <h3 className="text-[length:var(--kern-font-size-md)] font-medium">
          {t("project.team.title")}
        </h3>
        <p className={MUTED}>{t("project.team.intro")}</p>
      </div>
      {error !== null || team.error !== null ? (
        <p role="alert" className="text-[var(--kern-color-danger)]">
          {t(error ?? team.error ?? "errors.generic")}
        </p>
      ) : null}
      {rules !== null
        ? (team.agents ?? []).map((agent) => (
            <AgentRules
              key={agent.id}
              agent={agent}
              rules={rules[agent.id] ?? []}
              onSave={(next) => save(agent.id, next)}
            />
          ))
        : null}
    </section>
  );
}

function AgentRules({
  agent,
  rules,
  onSave,
}: {
  agent: TeamAgent;
  rules: string[];
  onSave: (rules: string[]) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [draft, setDraft] = useState<string[] | undefined>(undefined);
  return (
    <div
      data-testid="project-team-agent"
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-lg)] border border-[var(--kern-color-border)] bg-[var(--kern-color-surface)] p-[var(--kern-space-3)]"
    >
      <span className="text-[length:var(--kern-font-size-sm)] font-medium">
        {agent.name}{" "}
        <span className={MUTED}>· {t(TEAM_ROLE_KEYS[agent.role])}</span>
      </span>
      <StepRulesEditor
        stepName={agent.name}
        rules={draft ?? rules}
        onChange={setDraft}
      />
      {draft !== undefined ? (
        <div className="flex gap-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant="primary"
            onClick={() =>
              void onSave(draft).then((saved) => {
                if (saved) {
                  setDraft(undefined);
                  toast.show({
                    title: t("project.team.saved"),
                    tone: "success",
                  });
                }
              })
            }
          >
            {t("settings.team.save")}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => setDraft(undefined)}>
            {t("plan.rules.discard")}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
