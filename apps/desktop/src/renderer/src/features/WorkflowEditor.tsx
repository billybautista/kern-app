import {
  ConnectionLostError,
  NotConnectedError,
  RpcRequestError,
} from "client";
import { ChevronLeft, ChevronRight, Trash2 } from "lucide-react";
import {
  ErrorCode,
  type FeatureDetail,
  type ProviderInfo,
  type RoleSetting,
  type WorkflowIssue,
  type WorkflowTemplateInfo,
} from "protocol-ts";
import { useEffect, useRef, useState } from "react";
import { Button, Dialog, Input, Select, Textarea } from "ui";
import type { I18nKey } from "../i18n";
import { useI18n } from "../i18n";
import { getKerndClient, waitForConnected } from "../kernd-connection";
import { mapKerndErrorToI18nKey } from "../kernd-data";
import { agentRunnerLabel } from "../threads/agent-runner-label";
import { StepRulesEditor } from "../workflow/StepRulesEditor";
import { WorkflowGraph, type WorkflowNode } from "../workflow/WorkflowGraph";
import { roleOfDeliverable } from "../workflow/workflow-roles";
import { ProviderModelPicker } from "./ProviderModelPicker";
import {
  APPROVALS,
  addStep,
  agentIsReadOnly,
  type DraftAgent,
  type DraftStep,
  draftFromTemplate,
  explicitRepoConflicts,
  isProtectedStep,
  KERN_KINDS,
  type KernKindId,
  moveStep,
  parseWorkflowYaml,
  removeStep,
  serializeWorkflow,
  TASK_SIZES,
  templateKey,
  templateNameError,
  updateAgent,
  updateStep,
  type WorkflowDraft,
  workflowExecuteBlocked,
} from "./workflow-draft";

const GUARANTEE_KEYS = [
  "workflow.guarantees.worktree",
  "workflow.guarantees.secrets",
  "workflow.guarantees.setter",
  "workflow.guarantees.readOnly",
  "workflow.guarantees.checks",
  "workflow.guarantees.delivery",
  "workflow.guarantees.pullRequest",
  "workflow.guarantees.readOnlyFlow",
  "workflow.guarantees.fastForward",
  "workflow.guarantees.lockedKeys",
] as const satisfies readonly I18nKey[];

const VALIDATE_DEBOUNCE_MS = 250;

interface ValidationSnapshot {
  revision: number;
  yaml: string;
  valid: boolean;
  errors: WorkflowIssue[];
}

type RunPhase = "idle" | "applied" | "started";

function installedProviders(
  providers: readonly ProviderInfo[],
): ProviderInfo[] {
  return providers.filter((provider) => provider.installed);
}

const PRE_WORKFLOW_STEPS = new Set([
  "setter",
  "brief_approval",
  "brief_questions",
  "workflow",
]);

const UNAVAILABLE_PROVIDER = "__unavailable_provider__";

export function workflowExecutionStarted(detail: FeatureDetail): boolean {
  if (detail.workflow == null) {
    return false;
  }
  if (detail.status !== "waiting_for_user") {
    return true;
  }
  if (detail.steps.some((step) => step.status !== "pending")) {
    return true;
  }
  if (detail.worktrees.length > 0) {
    return true;
  }
  const current = detail.currentStep ?? null;
  return current !== null && !PRE_WORKFLOW_STEPS.has(current);
}

function isUncertain(error: unknown): boolean {
  return (
    error instanceof ConnectionLostError || error instanceof NotConnectedError
  );
}

/** The editor changes the workflow of one task, or the one of a project. */
type EditorTarget =
  | {
      feature: FeatureDetail;
      suggestedTemplate: string | null;
      onFeature: (detail: FeatureDetail) => void;
      project?: undefined;
    }
  | {
      feature?: undefined;
      suggestedTemplate?: undefined;
      onFeature?: undefined;
      project: {
        workspaceId: string;
        yaml: string;
        onSave: (yaml: string) => Promise<void>;
      };
    };

/**
 * Free-text rules of one step (they reach its agent, or write the PR text) and,
 * for the step that writes code, the branch template. Kern's guarantees are
 * listed apart in the editor and no rule can switch one off.
 */
function StepRulesPanel({
  step,
  writesCode,
  onChange,
}: {
  step: DraftStep;
  writesCode: boolean;
  onChange: (recipe: (step: DraftStep) => DraftStep) => void;
}) {
  const { t } = useI18n();
  return (
    <div
      data-testid="workflow-step-rules"
      className="flex flex-col gap-[var(--kern-space-2)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
    >
      <span className="text-[length:var(--kern-font-size-sm)] font-medium">
        {t("workflow.stepRules.label")}
      </span>
      <StepRulesEditor
        stepName={step.yamlId}
        rules={step.rules}
        onChange={(rules) => onChange((current) => ({ ...current, rules }))}
      />
      <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        {t("workflow.stepRules.hint")}
      </p>
      {writesCode ? (
        <div className="flex flex-col gap-[var(--kern-space-1)]">
          <label
            htmlFor="workflow-step-branch"
            className="text-[length:var(--kern-font-size-sm)] font-medium"
          >
            {t("workflow.stepRules.branch")}
          </label>
          <Input
            id="workflow-step-branch"
            value={step.branch}
            placeholder="feat/{task}"
            onChange={(event) =>
              onChange((current) => ({
                ...current,
                branch: event.target.value.trim(),
              }))
            }
          />
        </div>
      ) : null}
    </div>
  );
}

export function WorkflowEditor({
  feature,
  briefRepos,
  repositories,
  suggestedTemplate,
  providers,
  onFeature,
  project,
}: {
  briefRepos: readonly string[];
  repositories: readonly { id: string; name: string }[];
  providers: readonly ProviderInfo[];
} & EditorTarget) {
  const { t } = useI18n();
  const workspaceId = feature?.workspaceId ?? project?.workspaceId ?? "";
  const projectYaml = project?.yaml;
  const client = getKerndClient();
  const [templates, setTemplates] = useState<WorkflowTemplateInfo[]>([]);
  const [roles, setRoles] = useState<Record<string, RoleSetting>>({});
  const [selectedKey, setSelectedKey] = useState("");
  const [draft, setDraft] = useState<WorkflowDraft | null>(null);
  const [selectedStepId, setSelectedStepId] = useState<string | null>(null);
  const [validation, setValidation] = useState<ValidationSnapshot | null>(null);
  const [validationError, setValidationError] = useState<I18nKey | null>(null);
  const [runPhase, setRunPhase] = useState<RunPhase>("idle");
  const [appliedYaml, setAppliedYaml] = useState<string | null>(null);
  const [runError, setRunError] = useState<I18nKey | null>(null);
  const [running, setRunning] = useState(false);
  const [addValue, setAddValue] = useState("");
  const [saveOpen, setSaveOpen] = useState(false);
  const [saveName, setSaveName] = useState("");
  const [saveRepoId, setSaveRepoId] = useState("");
  const [saveError, setSaveError] = useState<I18nKey | null>(null);
  const [saving, setSaving] = useState(false);
  const [parseFailed, setParseFailed] = useState(false);
  const revisionRef = useRef(0);
  const autoLoadedRef = useRef(false);
  const abortRef = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    abortRef.current = controller;
    return () => {
      controller.abort();
      abortRef.current = null;
    };
  }, []);
  useEffect(() => {
    if (repositories.length === 1 && saveRepoId.length === 0) {
      const only = repositories[0];
      if (only !== undefined) {
        setSaveRepoId(only.id);
      }
    }
  }, [repositories, saveRepoId]);

  const available = installedProviders(providers);
  const yaml = draft === null ? "" : serializeWorkflow(draft);
  const conflicts =
    draft === null ? [] : explicitRepoConflicts(draft, briefRepos);
  const emptyExplicit =
    draft !== null &&
    draft.reposMode === "explicit" &&
    draft.explicitRepos.length === 0;
  const validated =
    validation !== null &&
    validation.revision === draft?.revision &&
    validation.yaml === yaml &&
    validation.valid;
  const executeBlocked =
    running ||
    runPhase === "started" ||
    workflowExecuteBlocked({
      draft,
      validationRevision:
        validation?.yaml === yaml ? (validation?.revision ?? null) : null,
      validationValid: validation?.valid === true && validation.yaml === yaml,
      briefRepos,
    });
  const canRetryStart =
    runPhase === "applied" &&
    appliedYaml !== null &&
    appliedYaml === yaml &&
    !executeBlocked;

  function commitDraft(
    recipe: (current: WorkflowDraft) => WorkflowDraft,
  ): void {
    setDraft((current) => {
      if (current === null) {
        return current;
      }
      const next = recipe(current);
      revisionRef.current = next.revision;
      return next;
    });
    setRunError(null);
  }

  useEffect(() => {
    if (
      runPhase === "applied" &&
      appliedYaml !== null &&
      appliedYaml !== yaml
    ) {
      setRunPhase("idle");
      setAppliedYaml(null);
    }
  }, [appliedYaml, runPhase, yaml]);

  useEffect(() => {
    if (feature !== undefined && workflowExecutionStarted(feature)) {
      setRunPhase("started");
    }
  }, [feature]);

  useEffect(() => {
    autoLoadedRef.current = false;
    let stop = false;
    void (async () => {
      try {
        const [templateResult, settings, providerResult] = await Promise.all([
          client.request("workflow.templates", {}),
          client.request("settings.get", { workspaceId }),
          client.request("providers.list", {}),
        ]);
        if (stop) {
          return;
        }
        setTemplates(templateResult.templates);
        setRoles(settings.roles);
        if (!autoLoadedRef.current && projectYaml !== undefined) {
          autoLoadedRef.current = true;
          const current = parseWorkflowYaml(projectYaml);
          setParseFailed(current === null);
          revisionRef.current = current?.revision ?? 0;
          setDraft(current);
          setSelectedStepId(current?.steps[0]?.clientId ?? null);
        }
        if (!autoLoadedRef.current) {
          autoLoadedRef.current = true;
          const suggested = templateResult.templates.find(
            (template) => template.id === suggestedTemplate,
          );
          if (suggested !== undefined) {
            const next = draftFromTemplate(
              suggested,
              settings.roles,
              providerResult.providers
                .filter((provider) => provider.installed)
                .map((provider) => provider.id),
            );
            setSelectedKey(templateKey(suggested));
            if (next === null) {
              setParseFailed(true);
              setDraft(null);
              revisionRef.current = 0;
            } else {
              setParseFailed(false);
              revisionRef.current = next.revision;
              setDraft(next);
              setSelectedStepId(next.steps[0]?.clientId ?? null);
              setValidation(null);
            }
          }
        }
      } catch (error) {
        if (!stop) {
          setValidationError(mapKerndErrorToI18nKey(error));
        }
      }
    })();
    return () => {
      stop = true;
    };
  }, [client, workspaceId, suggestedTemplate, projectYaml]);

  function adoptTemplate(
    template: WorkflowTemplateInfo,
    roleSettings: Record<string, RoleSetting>,
  ): void {
    const next = draftFromTemplate(
      template,
      roleSettings,
      available.map((provider) => provider.id),
    );
    setSelectedKey(templateKey(template));
    if (next === null) {
      setParseFailed(true);
      setDraft(null);
      revisionRef.current = 0;
      return;
    }
    setParseFailed(false);
    revisionRef.current = next.revision;
    setDraft(next);
    setSelectedStepId(next.steps[0]?.clientId ?? null);
    setValidation(null);
  }

  useEffect(() => {
    if (draft === null) {
      return;
    }
    const capturedRevision = draft.revision;
    const capturedYaml = serializeWorkflow(draft);
    const timer = window.setTimeout(() => {
      void client
        .request("workflow.validate", {
          workspaceId,
          yaml: capturedYaml,
        })
        .then((result) => {
          if (revisionRef.current !== capturedRevision) {
            return;
          }
          setValidation({
            revision: capturedRevision,
            yaml: capturedYaml,
            valid: result.valid,
            errors: result.errors,
          });
          setValidationError(null);
        })
        .catch((error: unknown) => {
          if (revisionRef.current !== capturedRevision) {
            return;
          }
          setValidation(null);
          setValidationError(mapKerndErrorToI18nKey(error));
        });
    }, VALIDATE_DEBOUNCE_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [client, draft, workspaceId]);

  async function refreshRepoTemplates(repoId: string): Promise<void> {
    const result = await client.request("workflow.templates", { repoId });
    setTemplates((current) => {
      const builtins = current.filter(
        (template) => template.source === "builtin",
      );
      const others = current.filter(
        (template) => template.source === "repo" && template.repoId !== repoId,
      );
      const incoming = result.templates.filter(
        (template) => template.source === "repo" && template.repoId === repoId,
      );
      return [...builtins, ...others, ...incoming];
    });
  }

  async function recoverDetail(): Promise<FeatureDetail | null> {
    if (feature === undefined) {
      return null;
    }
    const signal = abortRef.current?.signal;
    const connected = await waitForConnected(client, {
      ...(signal !== undefined ? { signal } : {}),
    });
    if (!connected || signal?.aborted) {
      return null;
    }
    try {
      return await client.request("feature.get", { featureId: feature.id });
    } catch {
      return null;
    }
  }

  async function startFeature(yamlToKeep: string): Promise<void> {
    if (feature === undefined) {
      return;
    }
    setRunPhase("applied");
    setAppliedYaml(yamlToKeep);
    try {
      const started = await client.request("feature.start", {
        featureId: feature.id,
      });
      if (abortRef.current?.signal.aborted) {
        return;
      }
      onFeature?.(started);
      setRunPhase("started");
      setRunError(null);
    } catch (error) {
      if (abortRef.current?.signal.aborted) {
        return;
      }
      if (isUncertain(error)) {
        const detail = await recoverDetail();
        if (abortRef.current?.signal.aborted) {
          return;
        }
        if (detail !== null) {
          onFeature?.(detail);
          if (workflowExecutionStarted(detail)) {
            setRunPhase("started");
            setRunError(null);
            return;
          }
        }
        setRunPhase("applied");
        setAppliedYaml(yamlToKeep);
        setRunError("workflow.retryStartHint");
        return;
      }
      setRunPhase("applied");
      setAppliedYaml(yamlToKeep);
      setRunError(mapKerndErrorToI18nKey(error));
    }
  }

  async function execute(): Promise<void> {
    if (draft === null || running || !validated || validation === null) {
      return;
    }
    const yamlToRun = validation.yaml;
    if (yamlToRun !== serializeWorkflow(draft)) {
      return;
    }
    setRunning(true);
    setRunError(null);
    try {
      if (feature === undefined) {
        await project?.onSave(yamlToRun);
        return;
      }
      if (runPhase === "applied" && appliedYaml === yamlToRun) {
        await startFeature(yamlToRun);
        return;
      }
      try {
        const applied = await client.request("feature.apply_workflow", {
          featureId: feature.id,
          yaml: yamlToRun,
        });
        if (abortRef.current?.signal.aborted) {
          return;
        }
        onFeature?.(applied);
      } catch (error) {
        if (abortRef.current?.signal.aborted) {
          return;
        }
        if (!isUncertain(error)) {
          setRunError(mapKerndErrorToI18nKey(error));
          return;
        }
        const detail = await recoverDetail();
        if (abortRef.current?.signal.aborted) {
          return;
        }
        if (detail !== null) {
          onFeature?.(detail);
          if (workflowExecutionStarted(detail)) {
            setRunPhase("started");
            setRunError(null);
            return;
          }
        }
        // WorkflowSummary does not include agent configuration, so a present
        // workflow cannot prove yamlToRun was persisted; require a clean re-apply.
        setRunPhase("idle");
        setAppliedYaml(null);
        setRunError("workflow.uncertainApply");
        return;
      }
      await startFeature(yamlToRun);
    } finally {
      if (!abortRef.current?.signal.aborted) {
        setRunning(false);
      }
    }
  }

  async function saveTemplate(): Promise<void> {
    if (!validated || validation === null || saving) {
      return;
    }
    if (templateNameError(saveName) !== null) {
      setSaveError("workflow.save.invalidName");
      return;
    }
    if (saveRepoId.length === 0) {
      setSaveError("workflow.save.repo");
      return;
    }
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await client.request("workflow.save_template", {
        repoId: saveRepoId,
        name: saveName,
        yaml: validation.yaml,
        overwrite: false,
      });
      await refreshRepoTemplates(saveRepoId);
      setSelectedKey(templateKey(saved));
      setSaveOpen(false);
      setSaveName("");
    } catch (error) {
      if (
        error instanceof RpcRequestError &&
        error.code === ErrorCode.AlreadyExists
      ) {
        setSaveError("workflow.save.collision");
      } else if (
        error instanceof RpcRequestError &&
        (error.code === ErrorCode.InvalidParams ||
          error.code === ErrorCode.WorkflowInvalid)
      ) {
        setSaveError("workflow.save.invalidName");
      } else {
        setSaveError(
          isUncertain(error)
            ? "workflow.save.failed"
            : mapKerndErrorToI18nKey(error),
        );
      }
    } finally {
      setSaving(false);
    }
  }

  const selectedStep =
    draft?.steps.find((step) => step.clientId === selectedStepId) ?? null;
  const selectedAgent =
    selectedStep?.kind === "agent"
      ? (draft?.agents.find((agent) => agent.id === selectedStep.agentId) ??
        null)
      : null;
  const repoOptions = briefRepos.map((name) => ({ id: name, name }));

  return (
    <section
      data-testid="workflow-editor"
      className="flex flex-col gap-[var(--kern-space-4)] border-t border-[var(--kern-color-border)] pt-[var(--kern-space-4)]"
    >
      <header className="flex flex-wrap items-center justify-between gap-[var(--kern-space-2)]">
        <h3 className="text-[length:var(--kern-font-size-lg)] font-medium">
          {t("workflow.title")}
        </h3>
        <div className="flex flex-wrap gap-[var(--kern-space-2)]">
          <Button
            size="sm"
            variant="secondary"
            data-testid="workflow-save"
            disabled={!validated || running || runPhase === "started"}
            onClick={() => {
              setSaveError(null);
              setSaveOpen(true);
            }}
          >
            {t("workflow.save")}
          </Button>
          <Button
            variant="primary"
            data-testid="workflow-execute"
            disabled={executeBlocked && !canRetryStart}
            onClick={() => void execute()}
          >
            {project !== undefined
              ? t("project.workflow.save")
              : running
                ? t("workflow.executing")
                : canRetryStart
                  ? t("workflow.retryStart")
                  : t("workflow.execute")}
          </Button>
        </div>
      </header>

      {runPhase === "started" && feature !== undefined ? (
        <p
          data-testid="workflow-started"
          className="text-[length:var(--kern-font-size-sm)]"
        >
          {t("workflow.started", { status: feature.status })}
        </p>
      ) : null}
      {runError !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(runError)}
        </p>
      ) : null}
      {validationError !== null ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t(validationError)}
        </p>
      ) : null}

      <Select
        aria-label={t("workflow.template.label")}
        value={selectedKey.length > 0 ? selectedKey : "__none__"}
        options={[
          {
            value: "__none__",
            label: t("workflow.template.placeholder"),
            disabled: true,
          },
          ...templates.map((template) => ({
            value: templateKey(template),
            label:
              template.source === "repo"
                ? template.name === template.id
                  ? `${template.name} · ${template.repoId ?? ""}`
                  : `${template.name} (${template.id}) · ${template.repoId ?? ""}`
                : template.name,
          })),
        ]}
        onValueChange={(value) => {
          if (value === "__none__") {
            return;
          }
          const template = templates.find(
            (item) => templateKey(item) === value,
          );
          if (template !== undefined) {
            adoptTemplate(template, roles);
          }
        }}
      />
      {parseFailed ? (
        <p
          role="alert"
          className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
        >
          {t("workflow.parseFailed")}
        </p>
      ) : null}

      <Guarantees />

      {draft === null ? null : (
        <>
          <div className="flex flex-wrap gap-[var(--kern-space-2)]">
            <Select
              aria-label={t("workflow.repos.mode")}
              value={draft.reposMode}
              options={[
                { value: "setter", label: t("workflow.repos.setter") },
                { value: "explicit", label: t("workflow.repos.explicit") },
              ]}
              onValueChange={(value) => {
                if (value === "setter" || value === "explicit") {
                  commitDraft((current) => ({
                    ...current,
                    reposMode: value,
                    revision: current.revision + 1,
                  }));
                }
              }}
            />
          </div>
          {draft.reposMode === "explicit" ? (
            <ul
              className="flex flex-col gap-[var(--kern-space-1)]"
              aria-label={t("workflow.repos.explicit")}
            >
              {repoOptions.map((repo) => (
                <li key={repo.id}>
                  <label className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]">
                    <input
                      type="checkbox"
                      checked={draft.explicitRepos.includes(repo.name)}
                      aria-label={t("workflow.repos.include", {
                        name: repo.name,
                      })}
                      onChange={() => {
                        commitDraft((current) => {
                          const has = current.explicitRepos.includes(repo.name);
                          return {
                            ...current,
                            explicitRepos: has
                              ? current.explicitRepos.filter(
                                  (name) => name !== repo.name,
                                )
                              : [...current.explicitRepos, repo.name],
                            revision: current.revision + 1,
                          };
                        });
                      }}
                    />
                    {repo.name}
                  </label>
                </li>
              ))}
            </ul>
          ) : null}
          {conflicts.length > 0 ? (
            <p
              role="alert"
              data-testid="workflow-repo-conflict"
              className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
            >
              {t("workflow.repoConflict", { names: conflicts.join(", ") })}
            </p>
          ) : null}
          {emptyExplicit ? (
            <p
              role="alert"
              className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
            >
              {t("workflow.repos.empty")}
            </p>
          ) : null}

          <WorkflowGraph
            label={t("workflow.steps")}
            root={draft.name !== "" ? draft.name : t("workflow.graph.root")}
            listTestId="workflow-steps"
            nodeTestId="workflow-step"
            nodes={draft.steps.map((step) =>
              draftNode(step, draft.agents, providers, t),
            )}
            selectedId={selectedStepId}
            onSelect={setSelectedStepId}
            canMove={(index) => {
              const step = draft.steps[index];
              return step !== undefined && !isProtectedStep(step, index);
            }}
            onReorder={(from, to) =>
              commitDraft((current) => moveStep(current, from, to))
            }
            actions={(_node, index) => {
              const step = draft.steps[index];
              return step === undefined ? null : (
                <StepActions
                  step={step}
                  index={index}
                  onMove={(to) =>
                    commitDraft((current) => moveStep(current, index, to))
                  }
                  onRemove={() =>
                    commitDraft((current) => removeStep(current, index))
                  }
                  onChange={(recipe) =>
                    commitDraft((current) =>
                      updateStep(current, step.clientId, recipe),
                    )
                  }
                />
              );
            }}
            trailing={
              <>
                <span
                  aria-hidden
                  className="flex size-8 items-center justify-center rounded-[var(--kern-radius-full)] border border-dashed border-[var(--kern-color-border-strong)] text-[var(--kern-color-text-muted)]"
                >
                  +
                </span>
                <Select
                  aria-label={t("workflow.add.label")}
                  value={addValue.length > 0 ? addValue : "__add__"}
                  options={[
                    {
                      value: "__add__",
                      label: t("workflow.graph.add"),
                      disabled: true,
                    },
                    ...draft.agents.map((agent) => ({
                      value: `agent:${agent.id}`,
                      label: t("workflow.add.agent", { name: agent.name }),
                    })),
                    ...APPROVALS.filter((approval) => approval !== "brief").map(
                      (approval) => ({
                        value: `approval:${approval}`,
                        label: t("workflow.add.approval", { kind: approval }),
                      }),
                    ),
                    ...KERN_KINDS.map((kern) => ({
                      value: `kern:${kern}`,
                      label: t("workflow.add.kern", { kind: kern }),
                    })),
                  ]}
                  onValueChange={(value) => {
                    if (value.startsWith("agent:")) {
                      commitDraft((current) =>
                        addStep(current, {
                          kind: "agent",
                          agentId: value.slice("agent:".length),
                        }),
                      );
                    } else if (value.startsWith("approval:")) {
                      const approval = value.slice("approval:".length);
                      if (
                        approval === "plan" ||
                        approval === "delivery" ||
                        approval === "custom"
                      ) {
                        commitDraft((current) =>
                          addStep(current, { kind: "approval", approval }),
                        );
                      }
                    } else if (value.startsWith("kern:")) {
                      const kern = value.slice("kern:".length);
                      if ((KERN_KINDS as readonly string[]).includes(kern)) {
                        commitDraft((current) =>
                          addStep(current, {
                            kind: "kern",
                            kern: kern as KernKindId,
                          }),
                        );
                      }
                    }
                    setAddValue("");
                  }}
                />
              </>
            }
          />

          {validation !== null && !validation.valid ? (
            <ul
              data-testid="workflow-errors"
              className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
            >
              {validation.errors.map((issue) => (
                <li
                  key={`${issue.field}:${issue.line}:${issue.column}:${issue.code}`}
                >
                  {issue.field.length > 0 ? `${issue.field}: ` : ""}
                  {issue.message}
                </li>
              ))}
            </ul>
          ) : null}
          {draft !== null && validation === null ? (
            <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
              {t("workflow.pendingValidation")}
            </p>
          ) : null}

          {selectedStep !== null ? (
            <StepFailurePanel
              step={selectedStep}
              previousIds={draft.steps
                .slice(
                  0,
                  draft.steps.findIndex(
                    (step) => step.clientId === selectedStep.clientId,
                  ),
                )
                .map((step) => step.yamlId)}
              onChange={(recipe) =>
                commitDraft((current) =>
                  updateStep(current, selectedStep.clientId, recipe),
                )
              }
            />
          ) : null}
          {selectedAgent !== null ? (
            <AgentPanel
              agent={selectedAgent}
              providers={available}
              repoNames={briefRepos}
              onChange={(recipe) =>
                commitDraft((current) =>
                  updateAgent(current, selectedAgent.id, recipe),
                )
              }
            />
          ) : null}
          {selectedStep !== null &&
          (selectedStep.kind === "agent" ||
            selectedStep.kern === "pull_request") ? (
            <StepRulesPanel
              step={selectedStep}
              writesCode={selectedAgent?.deliverable === "code"}
              onChange={(recipe) =>
                commitDraft((current) =>
                  updateStep(current, selectedStep.clientId, recipe),
                )
              }
            />
          ) : null}
          {feature !== undefined && feature.steps.length > 0 ? (
            <ul
              aria-label={t("workflow.runtimeSteps")}
              className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]"
            >
              {feature.steps.map((step) => (
                <li key={`${step.id}:${step.cycle}`}>
                  {step.label}
                  {" · "}
                  {step.status}
                </li>
              ))}
            </ul>
          ) : null}
        </>
      )}

      <Dialog.Root open={saveOpen} onOpenChange={setSaveOpen}>
        <Dialog.Content data-testid="workflow-save-dialog">
          <Dialog.Title>{t("workflow.save.title")}</Dialog.Title>
          <Dialog.Description>
            {t("workflow.save.description")}
          </Dialog.Description>
          <div className="mt-[var(--kern-space-3)] flex flex-col gap-[var(--kern-space-3)]">
            <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
              <label htmlFor="workflow-save-name">
                {t("workflow.save.name")}
              </label>
              <Input
                id="workflow-save-name"
                aria-label={t("workflow.save.name")}
                value={saveName}
                onChange={(event) => setSaveName(event.target.value)}
              />
            </div>
            <Select
              aria-label={t("workflow.save.repo")}
              value={saveRepoId.length > 0 ? saveRepoId : "__repo__"}
              options={[
                {
                  value: "__repo__",
                  label: t("workflow.save.repoPlaceholder"),
                  disabled: true,
                },
                ...repositories.map((repo) => ({
                  value: repo.id,
                  label: repo.name,
                })),
              ]}
              onValueChange={(value) => {
                if (value !== "__repo__") {
                  setSaveRepoId(value);
                }
              }}
            />
            {saveError !== null ? (
              <p
                role="alert"
                className="text-[length:var(--kern-font-size-sm)] text-[var(--kern-color-danger)]"
              >
                {t(saveError)}
              </p>
            ) : null}
            <div className="flex justify-end gap-[var(--kern-space-2)]">
              <Dialog.Close asChild>
                <Button size="sm" variant="ghost">
                  {t("workflow.save.cancel")}
                </Button>
              </Dialog.Close>
              <Button
                size="sm"
                variant="primary"
                disabled={saving}
                onClick={() => void saveTemplate()}
              >
                {t("workflow.save.confirm")}
              </Button>
            </div>
          </div>
        </Dialog.Content>
      </Dialog.Root>
    </section>
  );
}

function Guarantees() {
  const { t } = useI18n();
  return (
    <section
      aria-label={t("workflow.guarantees.title")}
      data-testid="workflow-guarantees"
      className="rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
    >
      <h4 className="mb-[var(--kern-space-2)] flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)] font-medium">
        <LockIcon />
        {t("workflow.guarantees.title")}
      </h4>
      <p className="mb-[var(--kern-space-2)] text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
        {t("workflow.guarantees.locked")}
      </p>
      <ul className="flex flex-col gap-[var(--kern-space-1)]">
        {GUARANTEE_KEYS.map((key) => (
          <li
            key={key}
            data-testid="kern-guarantee"
            className="flex items-start gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
          >
            <LockIcon />
            <span>{t(key)}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

function LockIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      width="14"
      height="14"
      aria-hidden="true"
      className="mt-0.5 shrink-0"
    >
      <rect
        x="3"
        y="7"
        width="10"
        height="7"
        rx="1.5"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
      />
      <path
        d="M5 7V5a3 3 0 0 1 6 0v2"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
      />
    </svg>
  );
}

/** One step of the draft as the graph draws it. */
function draftNode(
  step: DraftStep,
  agents: readonly DraftAgent[],
  providers: readonly ProviderInfo[],
  t: ReturnType<typeof useI18n>["t"],
): WorkflowNode {
  const base = {
    id: step.clientId,
    stepId: step.yamlId,
    rules: step.rules.length,
    off: !step.enabled,
    loop:
      step.onFailure === null
        ? null
        : { to: step.onFailure.goTo, max: step.onFailure.maxCycles },
  };
  if (step.kind === "agent") {
    const agent = agents.find((entry) => entry.id === step.agentId);
    const runner =
      agent === undefined
        ? ""
        : agentRunnerLabel(
            agent.provider,
            agent.model === "" ? null : agent.model,
            providers,
          );
    return {
      ...base,
      name: agent?.name ?? step.agentId,
      role:
        agent === undefined ? "agent" : roleOfDeliverable(agent.deliverable),
      tag:
        agent === undefined
          ? undefined
          : t(`workflow.agent.tag.${agent.permissions}`),
      detail: runner,
    };
  }
  if (step.kind === "approval") {
    return {
      ...base,
      name: t(`workflow.node.approval.${step.approval ?? "custom"}`),
      role: "approval",
      detail: t("workflow.node.byYou"),
      compact: true,
    };
  }
  return {
    ...base,
    name:
      step.kern === null ? step.yamlId : t(`workflow.node.kern.${step.kern}`),
    role: "kern",
    detail: t("workflow.node.byKern"),
    compact: true,
  };
}

/** Controls under each step of the graph: move, remove, approval on/off. */
function StepActions({
  step,
  index,
  onMove,
  onRemove,
  onChange,
}: {
  step: DraftStep;
  index: number;
  onMove: (to: number) => void;
  onRemove: () => void;
  onChange: (recipe: (step: DraftStep) => DraftStep) => void;
}) {
  const { t } = useI18n();
  const locked = isProtectedStep(step, index);
  return (
    <>
      <Button
        size="sm"
        variant="ghost"
        aria-label={t("workflow.moveUp", { step: step.yamlId })}
        title={t("workflow.moveUpShort")}
        disabled={locked || index < 3}
        onClick={() => onMove(index - 1)}
      >
        <ChevronLeft aria-hidden size={14} strokeWidth={1.75} />
      </Button>
      <Button
        size="sm"
        variant="ghost"
        aria-label={t("workflow.moveDown", { step: step.yamlId })}
        title={t("workflow.moveDownShort")}
        disabled={locked}
        onClick={() => onMove(index + 1)}
      >
        <ChevronRight aria-hidden size={14} strokeWidth={1.75} />
      </Button>
      <Button
        size="sm"
        variant="ghost"
        aria-label={t("workflow.remove", { step: step.yamlId })}
        title={t("workflow.removeShort")}
        disabled={locked}
        onClick={onRemove}
      >
        <Trash2 aria-hidden size={14} strokeWidth={1.75} />
      </Button>
      {step.kind === "approval" ? (
        <input
          type="checkbox"
          className="kern-focus-ring"
          checked={step.enabled}
          disabled={step.approval === "brief"}
          title={
            step.approval === "brief"
              ? t("workflow.approval.locked")
              : t("workflow.approval.enabled")
          }
          aria-label={t("workflow.approval.toggle", { step: step.yamlId })}
          onChange={() =>
            onChange((current) => ({ ...current, enabled: !current.enabled }))
          }
        />
      ) : null}
    </>
  );
}

/** Where the work goes back to when the chosen step fails, and how often. */
function StepFailurePanel({
  step,
  previousIds,
  onChange,
}: {
  step: DraftStep;
  previousIds: readonly string[];
  onChange: (recipe: (step: DraftStep) => DraftStep) => void;
}) {
  const { t } = useI18n();
  return (
    <div
      data-testid="workflow-step-failure"
      className="flex flex-wrap items-center gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)] text-[length:var(--kern-font-size-sm)]"
    >
      <label className="flex items-center gap-[var(--kern-space-1)]">
        <input
          type="checkbox"
          checked={step.onFailure !== null}
          aria-label={t("workflow.failure.toggle", { step: step.yamlId })}
          onChange={() =>
            onChange((current) => ({
              ...current,
              onFailure:
                current.onFailure === null
                  ? { goTo: previousIds.at(-1) ?? "", maxCycles: 1 }
                  : null,
            }))
          }
        />
        {t("workflow.failure.enable")}
      </label>
      {step.onFailure !== null ? (
        <>
          <div className="flex items-center gap-[var(--kern-space-1)]">
            <span>{t("workflow.failure.goTo")}</span>
            <Select
              aria-label={t("workflow.failure.goTo")}
              value={
                step.onFailure.goTo === "" ? "__none__" : step.onFailure.goTo
              }
              options={[
                ...(step.onFailure.goTo === "" ||
                !previousIds.includes(step.onFailure.goTo)
                  ? [
                      {
                        value:
                          step.onFailure.goTo === ""
                            ? "__none__"
                            : step.onFailure.goTo,
                        label:
                          step.onFailure.goTo === ""
                            ? "—"
                            : step.onFailure.goTo,
                        disabled: true,
                      },
                    ]
                  : []),
                ...previousIds.map((id) => ({ value: id, label: id })),
              ]}
              onValueChange={(value) =>
                onChange((current) => ({
                  ...current,
                  onFailure: {
                    goTo: value,
                    maxCycles: current.onFailure?.maxCycles ?? 1,
                  },
                }))
              }
            />
          </div>
          <div className="flex items-center gap-[var(--kern-space-1)]">
            <label htmlFor={`workflow-failure-cycles-${step.yamlId}`}>
              {t("workflow.failure.cycles")}
            </label>
            <Input
              id={`workflow-failure-cycles-${step.yamlId}`}
              aria-label={t("workflow.failure.cycles")}
              inputMode="numeric"
              className="w-16"
              value={String(step.onFailure.maxCycles)}
              onChange={(event) => {
                const parsed = Number(event.target.value);
                onChange((current) => ({
                  ...current,
                  onFailure: {
                    goTo: current.onFailure?.goTo ?? "",
                    maxCycles: Number.isFinite(parsed) ? parsed : 0,
                  },
                }));
              }}
            />
          </div>
        </>
      ) : null}
    </div>
  );
}

function SizeModelsSection({
  agent,
  providers,
  onChange,
}: {
  agent: DraftAgent;
  providers: readonly ProviderInfo[];
  onChange: (recipe: (agent: DraftAgent) => DraftAgent) => void;
}) {
  const { t } = useI18n();
  return (
    <details
      data-testid="workflow-agent-models"
      className="flex flex-col gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
    >
      <summary className="kern-focus-ring cursor-pointer">
        {t("workflow.models.summary")}
      </summary>
      <div className="mt-[var(--kern-space-2)] flex flex-col gap-[var(--kern-space-2)]">
        <p className="text-[length:var(--kern-font-size-xs)] text-[var(--kern-color-text-muted)]">
          {t("workflow.models.hint")}
        </p>
        {TASK_SIZES.map((size) => {
          const label = t(`workflow.models.${size}`);
          const entry = agent.models[size];
          return (
            <div
              key={size}
              data-testid="workflow-size-model"
              data-size={size}
              className="flex flex-wrap items-center gap-[var(--kern-space-2)]"
            >
              <span className="w-32">{label}</span>
              <ProviderModelPicker
                value={entry ?? null}
                providers={providers}
                noChoiceLabel={t("workflow.models.agentDefault")}
                providerAriaLabel={t("workflow.models.provider", {
                  size: label,
                })}
                modelAriaLabel={t("workflow.models.model", { size: label })}
                onChange={(choice) =>
                  onChange((current) => {
                    const models = { ...current.models };
                    if (choice === null) {
                      delete models[size];
                    } else {
                      models[size] = choice;
                    }
                    return { ...current, models };
                  })
                }
              />
            </div>
          );
        })}
      </div>
    </details>
  );
}

function AgentPanel({
  agent,
  providers,
  repoNames,
  onChange,
}: {
  agent: DraftAgent;
  providers: readonly ProviderInfo[];
  repoNames: readonly string[];
  onChange: (recipe: (agent: DraftAgent) => DraftAgent) => void;
}) {
  const { t } = useI18n();
  const readOnly = agentIsReadOnly(agent);
  const matchedProvider =
    providers.find((item) => item.id === agent.provider) ?? null;
  const providerValue = matchedProvider?.id ?? UNAVAILABLE_PROVIDER;
  const unavailableLabel =
    agent.provider.length > 0
      ? t("workflow.agent.providerUnavailable", { provider: agent.provider })
      : t("workflow.agent.providerEmpty");
  const providerOptions: {
    value: string;
    label: string;
    disabled?: boolean;
  }[] =
    matchedProvider === null
      ? [
          {
            value: UNAVAILABLE_PROVIDER,
            label: unavailableLabel,
            disabled: true,
          },
          ...providers.map((item) => ({
            value: item.id,
            label: item.name,
          })),
        ]
      : providers.map((item) => ({
          value: item.id,
          label: item.name,
        }));
  const modelOptions: {
    value: string;
    label: string;
    disabled?: boolean;
  }[] = [
    { value: "__model_default__", label: t("workflow.agent.modelDefault") },
    ...(matchedProvider?.models ?? []).map((model) => ({
      value: model.id,
      label: model.name,
    })),
  ];
  if (
    agent.model.length > 0 &&
    !modelOptions.some((option) => option.value === agent.model)
  ) {
    modelOptions.push({
      value: agent.model,
      label: agent.model,
      ...(matchedProvider === null ? { disabled: true } : {}),
    });
  }
  return (
    <section
      data-testid="workflow-agent-panel"
      className="flex flex-col gap-[var(--kern-space-3)] rounded-[var(--kern-radius-md)] border border-[var(--kern-color-border)] p-[var(--kern-space-3)]"
    >
      <h4 className="text-[length:var(--kern-font-size-md)] font-medium">
        {t("workflow.agent.title")}
      </h4>
      <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
        <label htmlFor={`workflow-agent-name-${agent.id}`}>
          {t("workflow.agent.name")}
        </label>
        <Input
          id={`workflow-agent-name-${agent.id}`}
          aria-label={t("workflow.agent.name")}
          value={agent.name}
          onChange={(event) =>
            onChange((current) => ({ ...current, name: event.target.value }))
          }
        />
      </div>
      <div className="flex flex-wrap gap-[var(--kern-space-2)]">
        <Select
          aria-label={t("workflow.agent.provider")}
          value={providerValue}
          options={providerOptions}
          onValueChange={(value) => {
            if (value === UNAVAILABLE_PROVIDER) {
              return;
            }
            onChange((current) => ({ ...current, provider: value, model: "" }));
          }}
        />
        <Select
          aria-label={t("workflow.agent.model")}
          value={agent.model.length > 0 ? agent.model : "__model_default__"}
          disabled={matchedProvider === null}
          options={modelOptions}
          onValueChange={(value) =>
            onChange((current) => ({
              ...current,
              model: value === "__model_default__" ? "" : value,
            }))
          }
        />
        <Select
          aria-label={t("workflow.agent.permissions")}
          value={readOnly ? "read" : agent.permissions}
          disabled={readOnly}
          options={[
            { value: "read", label: t("workflow.agent.read") },
            {
              value: "write",
              label: t("workflow.agent.write"),
              disabled: readOnly,
            },
          ]}
          onValueChange={(value) => {
            if (value === "read" || value === "write") {
              onChange((current) => ({ ...current, permissions: value }));
            }
          }}
        />
      </div>
      {!readOnly && agent.permissions === "write" ? (
        <SizeModelsSection
          key={agent.id}
          agent={agent}
          providers={providers}
          onChange={onChange}
        />
      ) : null}
      <fieldset className="flex flex-col gap-[var(--kern-space-1)]">
        <legend className="text-[length:var(--kern-font-size-sm)]">
          {t("workflow.agent.repos")}
        </legend>
        {repoNames.map((name) => (
          <label
            key={name}
            className="flex items-center gap-[var(--kern-space-2)] text-[length:var(--kern-font-size-sm)]"
          >
            <input
              type="checkbox"
              checked={agent.repos.includes(name)}
              aria-label={t("workflow.agent.repoOption", { name })}
              onChange={() =>
                onChange((current) => ({
                  ...current,
                  repos: current.repos.includes(name)
                    ? current.repos.filter((repo) => repo !== name)
                    : [...current.repos, name],
                }))
              }
            />
            {name}
          </label>
        ))}
      </fieldset>
      <div className="flex flex-col gap-[var(--kern-space-1)] text-[length:var(--kern-font-size-sm)]">
        <label htmlFor={`workflow-agent-responsibility-${agent.id}`}>
          {t("workflow.agent.responsibility")}
        </label>
        <Textarea
          id={`workflow-agent-responsibility-${agent.id}`}
          aria-label={t("workflow.agent.responsibility")}
          value={agent.responsibility}
          onChange={(event) =>
            onChange((current) => ({
              ...current,
              responsibility: event.target.value,
            }))
          }
        />
      </div>
      <div className="flex flex-col gap-[var(--kern-space-2)]">
        <span className="text-[length:var(--kern-font-size-sm)]">
          {t("workflow.agent.rules")}
        </span>
        {agent.rules.map((rule, index) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: rules are edited in place and have no id
          <div key={index} className="flex gap-[var(--kern-space-2)]">
            <Input
              aria-label={t("workflow.agent.rule", { index: index + 1 })}
              value={rule}
              onChange={(event) =>
                onChange((current) => ({
                  ...current,
                  rules: current.rules.map((item, itemIndex) =>
                    itemIndex === index ? event.target.value : item,
                  ),
                }))
              }
            />
            <Button
              size="sm"
              variant="ghost"
              aria-label={t("workflow.agent.removeRule", { index: index + 1 })}
              onClick={() =>
                onChange((current) => ({
                  ...current,
                  rules: current.rules.filter(
                    (_, itemIndex) => itemIndex !== index,
                  ),
                }))
              }
            >
              ×
            </Button>
          </div>
        ))}
        <Button
          size="sm"
          variant="secondary"
          onClick={() =>
            onChange((current) => ({
              ...current,
              rules: [...current.rules, ""],
            }))
          }
        >
          {t("workflow.agent.addRule")}
        </Button>
      </div>
    </section>
  );
}
