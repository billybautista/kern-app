import { RpcRequestError } from "client";
import { Lock } from "lucide-react";
import {
  ErrorCode,
  type ProjectInfo,
  type WorkflowTemplateInfo,
} from "protocol-ts";
import { useEffect, useState } from "react";
import { Button, Select } from "ui";
import { ProviderModelPicker } from "../features/ProviderModelPicker";
import { WorkflowEditor } from "../features/WorkflowEditor";
import {
  parseWorkflowYaml,
  serializeWorkflow,
  templateKey,
  updateAgent,
  type WorkflowDraft,
} from "../features/workflow-draft";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { getKerndClient } from "../kernd-connection";
import { mapKerndErrorToI18nKey, useProviders } from "../kernd-data";
import { notifyChatsChanged } from "../kernd-data/chat-events";
import {
  mandatorySteps,
  roleAgents,
  roleEnabled,
  roleLocked,
  SIMPLE_ROLES,
  type SimpleRole,
  toggleRole,
} from "./project-workflow-model";

const ROLE_KEYS: Record<SimpleRole, I18nKey> = {
  planner: "project.workflow.planner",
  developers: "project.workflow.developers",
  testing: "project.workflow.testing",
  qa: "project.workflow.qa",
  review: "project.workflow.review",
};

const MUTED =
  "text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-text-muted)]";
const ROW =
  "flex flex-wrap items-center justify-between gap-[var(--kern-space-3)] px-[var(--kern-space-2)] py-[var(--kern-space-2)]";

/** What kernd said is wrong with a workflow, if it said so. */
function diagnostics(error: unknown): string[] {
  if (
    !(error instanceof RpcRequestError) ||
    error.code !== ErrorCode.WorkflowInvalid
  ) {
    return [];
  }
  const data = error.data as { errors?: { message?: unknown }[] } | undefined;
  return (data?.errors ?? []).flatMap((item) =>
    typeof item.message === "string" ? [item.message] : [],
  );
}

/** The workflow every task of the project starts with. */
export function ProjectWorkflow({
  project,
  repositories,
}: {
  project: ProjectInfo;
  repositories: readonly { id: string; name: string }[];
}) {
  const { t } = useI18n();
  const providers = useProviders().data ?? [];
  const [templates, setTemplates] = useState<WorkflowTemplateInfo[]>([]);
  const [saved, setSaved] = useState(project.workflowYaml ?? null);
  const [customizing, setCustomizing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorKey, setErrorKey] = useState<I18nKey | null>(null);
  const [problems, setProblems] = useState<string[]>([]);

  useEffect(() => setSaved(project.workflowYaml ?? null), [project]);

  useEffect(() => {
    let stop = false;
    getKerndClient()
      .request("workflow.templates", {})
      .then((result) => {
        if (!stop) {
          setTemplates(result.templates);
        }
      })
      .catch((error: unknown) => {
        if (!stop) {
          setErrorKey(mapKerndErrorToI18nKey(error));
        }
      });
    return () => {
      stop = true;
    };
  }, []);

  const builtins = templates.filter((item) => item.source === "builtin");
  const fallback = builtins.find((item) => item.id === "completo");
  const yaml = saved ?? fallback?.yaml ?? null;
  const draft = yaml === null ? null : parseWorkflowYaml(yaml);
  const donors = builtins.flatMap((item): WorkflowDraft[] => {
    const parsed = parseWorkflowYaml(item.yaml);
    return parsed === null ? [] : [parsed];
  });

  /** An empty text goes back to the default template. */
  async function save(next: string): Promise<boolean> {
    setBusy(true);
    setErrorKey(null);
    setProblems([]);
    try {
      const updated = await getKerndClient().request("project.update", {
        projectId: project.id,
        workflowYaml: next,
      });
      setSaved(updated.workflowYaml ?? null);
      notifyChatsChanged();
      return true;
    } catch (error) {
      setErrorKey(mapKerndErrorToI18nKey(error));
      setProblems(diagnostics(error));
      return false;
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      aria-labelledby="project-workflow"
      data-testid="project-workflow"
      data-configured={saved !== null}
      className="flex flex-col gap-[var(--kern-space-3)]"
    >
      <div className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
        <h3
          id="project-workflow"
          className="text-[length:var(--kern-font-size-md)] font-medium"
        >
          {t("project.workflow.title")}
        </h3>
        <div className="flex flex-wrap gap-[var(--kern-space-2)]">
          <Select
            aria-label={t("project.workflow.fromTemplate")}
            value="__none__"
            disabled={busy}
            options={[
              {
                value: "__none__",
                label: t("project.workflow.fromTemplate"),
                disabled: true,
              },
              ...templates.map((item) => ({
                value: templateKey(item),
                label: item.name,
              })),
            ]}
            onValueChange={(value) => {
              const chosen = templates.find(
                (item) => templateKey(item) === value,
              );
              if (chosen !== undefined) {
                void save(chosen.yaml);
              }
            }}
          />
          <Button
            size="sm"
            variant="secondary"
            data-testid="project-workflow-customize"
            aria-expanded={customizing}
            disabled={yaml === null}
            onClick={() => setCustomizing((open) => !open)}
          >
            {t("project.workflow.customize")}
          </Button>
        </div>
      </div>
      <p className={MUTED}>
        {saved === null
          ? t("project.workflow.default")
          : t("project.workflow.own", { name: draft?.name ?? "" })}
      </p>
      {errorKey !== null ? (
        <div
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          <p>{t(errorKey)}</p>
          {problems.map((problem) => (
            <p key={problem}>{problem}</p>
          ))}
        </div>
      ) : null}

      {customizing && yaml !== null ? (
        <WorkflowEditor
          key={yaml}
          project={{
            workspaceId: project.workspaceId,
            yaml,
            onSave: async (next) => {
              if (await save(next)) {
                setCustomizing(false);
              }
            },
          }}
          briefRepos={repositories.map((repo) => repo.name)}
          repositories={repositories}
          providers={providers}
        />
      ) : draft !== null ? (
        <ul className="flex flex-col divide-y divide-[var(--kern-color-border)] border-y border-[var(--kern-color-border)]">
          {SIMPLE_ROLES.map((role) => (
            <li key={role} data-testid={`project-role-${role}`} className={ROW}>
              <label className="flex items-center gap-[var(--kern-space-2)]">
                <input
                  type="checkbox"
                  checked={roleEnabled(draft, role)}
                  disabled={busy || roleLocked(role)}
                  onChange={(event) => {
                    const next = toggleRole(
                      draft,
                      role,
                      event.target.checked,
                      donors,
                    );
                    if (next !== null) {
                      void save(next);
                    }
                  }}
                />
                <span>{t(ROLE_KEYS[role])}</span>
              </label>
              <div className="flex flex-col items-end gap-[var(--kern-space-1)]">
                {roleAgents(draft, role).map((agent) => (
                  <ProviderModelPicker
                    key={agent.id}
                    compact
                    value={{ provider: agent.provider, model: agent.model }}
                    providers={providers}
                    disabled={busy}
                    providerAriaLabel={t("project.workflow.provider", {
                      agent: agent.name,
                    })}
                    modelAriaLabel={t("project.workflow.model", {
                      agent: agent.name,
                    })}
                    onChange={(choice) => {
                      if (choice !== null) {
                        void save(
                          serializeWorkflow(
                            updateAgent(draft, agent.id, (current) => ({
                              ...current,
                              provider: choice.provider,
                              model: choice.model,
                            })),
                          ),
                        );
                      }
                    }}
                  />
                ))}
              </div>
            </li>
          ))}
          <li data-testid="project-mandatory" className={ROW}>
            <span
              className={`flex items-center gap-[var(--kern-space-2)] ${MUTED}`}
            >
              <Lock aria-hidden size={14} strokeWidth={1.75} />
              {t("project.workflow.mandatory", {
                steps: mandatorySteps(draft)
                  .map((item) => item.yamlId)
                  .join(", "),
              })}
            </span>
          </li>
        </ul>
      ) : null}
    </section>
  );
}
