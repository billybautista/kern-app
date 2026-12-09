import { load as parseYaml } from "js-yaml";
import type { RoleSetting, WorkflowTemplateInfo } from "protocol-ts";

export const READ_ONLY_DELIVERABLES = new Set([
  "brief",
  "plan",
  "review",
  "answer",
]);

export const DELIVERABLES = [
  "brief",
  "plan",
  "code",
  "tests",
  "review",
  "answer",
] as const;

export const APPROVALS = ["brief", "plan", "delivery", "custom"] as const;

export const KERN_KINDS = [
  "checks",
  "functional_tests",
  "browser_tests",
  "commit",
  "pull_request",
  "manual_verification",
] as const;

export type DeliverableId = (typeof DELIVERABLES)[number];
export type ApprovalId = (typeof APPROVALS)[number];
export type KernKindId = (typeof KERN_KINDS)[number];
export type AgentPermissionId = "read" | "write";

export const TASK_SIZES = ["small", "normal", "delicate"] as const;

export type TaskSizeId = (typeof TASK_SIZES)[number];

/** Provider and model chosen for tasks of one size; an empty model is the provider's default. */
export interface DraftSizeModel {
  provider: string;
  model: string;
}

export type DraftAgentModels = Partial<Record<TaskSizeId, DraftSizeModel>>;

export interface DraftAgent {
  id: string;
  name: string;
  provider: string;
  model: string;
  models: DraftAgentModels;
  permissions: AgentPermissionId;
  repos: string[];
  responsibility: string;
  rules: string[];
  deliverable: DeliverableId;
}

export interface DraftFailure {
  goTo: string;
  maxCycles: number;
}

export interface DraftStep {
  clientId: string;
  yamlId: string;
  enabled: boolean;
  kind: "agent" | "approval" | "kern";
  agentId: string;
  approval: ApprovalId | null;
  kern: KernKindId | null;
  title: string;
  instructions: string;
  onFailure: DraftFailure | null;
  /** Free-text rules for the agent of this step (or the PR text). */
  rules: string[];
  /** Branch template of a step that writes code; empty is `feat/{task}`. */
  branch: string;
}

export interface WorkflowDraft {
  revision: number;
  name: string;
  description: string;
  reposMode: "setter" | "explicit";
  explicitRepos: string[];
  agents: DraftAgent[];
  steps: DraftStep[];
}

export interface NewStepRequest {
  kind: "agent" | "approval" | "kern";
  agentId?: string;
  approval?: ApprovalId;
  kern?: KernKindId;
}

const TEMPLATE_NAME_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asString(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function asStringList(value: unknown): string[] | null {
  if (!Array.isArray(value)) {
    return null;
  }
  const items: string[] = [];
  for (const item of value) {
    if (typeof item !== "string") {
      return null;
    }
    items.push(item);
  }
  return items;
}

function isDeliverable(value: string): value is DeliverableId {
  return (DELIVERABLES as readonly string[]).includes(value);
}

function isApproval(value: string): value is ApprovalId {
  return (APPROVALS as readonly string[]).includes(value);
}

function isKernKind(value: string): value is KernKindId {
  return (KERN_KINDS as readonly string[]).includes(value);
}

function yamlQuote(value: string): string {
  const escaped = value
    .replaceAll("\\", "\\\\")
    .replaceAll('"', '\\"')
    .replaceAll("\n", "\\n")
    .replaceAll("\r", "\\r")
    .replaceAll("\t", "\\t");
  return `"${escaped}"`;
}

/** Quotes free text so the subset parsed by kernd keeps the original string. */
export function yamlScalar(value: string): string {
  if (
    value.length > 0 &&
    /^[A-Za-z0-9][A-Za-z0-9._/-]*$/.test(value) &&
    !/^(true|false|null|yes|no|setter)$/i.test(value)
  ) {
    return value;
  }
  return yamlQuote(value);
}

function bump(
  draft: WorkflowDraft,
  patch: Partial<WorkflowDraft>,
): WorkflowDraft {
  return { ...draft, ...patch, revision: draft.revision + 1 };
}

function uniqueYamlId(steps: readonly DraftStep[], base: string): string {
  const ids = new Set(steps.map((step) => step.yamlId));
  if (!ids.has(base)) {
    return base;
  }
  let index = 2;
  while (ids.has(`${base}_${index}`)) {
    index += 1;
  }
  return `${base}_${index}`;
}

export function isProtectedStep(step: DraftStep, index: number): boolean {
  if (index === 0 && step.kind === "agent" && step.agentId === "setter") {
    return true;
  }
  return index === 1 && step.kind === "approval" && step.approval === "brief";
}

export function agentIsReadOnly(agent: DraftAgent): boolean {
  return agent.id === "setter" || READ_ONLY_DELIVERABLES.has(agent.deliverable);
}

export function templateKey(template: WorkflowTemplateInfo): string {
  return `${template.source}:${template.repoId ?? ""}:${template.id}`;
}

export function templateNameError(name: string): "invalid" | null {
  if (
    !TEMPLATE_NAME_PATTERN.test(name) ||
    name.startsWith("-") ||
    name.includes("..")
  ) {
    return "invalid";
  }
  return null;
}

function parseFailure(value: unknown): DraftFailure | null {
  if (!isRecord(value)) {
    return null;
  }
  const goTo = asString(value.go_to);
  const maxCycles = value.max_cycles;
  if (
    goTo === null ||
    typeof maxCycles !== "number" ||
    !Number.isFinite(maxCycles)
  ) {
    return null;
  }
  return { goTo, maxCycles };
}

function isTaskSize(value: string): value is TaskSizeId {
  return (TASK_SIZES as readonly string[]).includes(value);
}

function parseAgentModels(value: unknown): DraftAgentModels | null {
  if (value === undefined || value === null) {
    return {};
  }
  if (!isRecord(value)) {
    return null;
  }
  const models: DraftAgentModels = {};
  for (const [size, entry] of Object.entries(value)) {
    if (!isTaskSize(size)) {
      return null;
    }
    if (entry === null || entry === undefined) {
      continue;
    }
    if (!isRecord(entry)) {
      return null;
    }
    const provider = asString(entry.provider);
    const model =
      entry.model === undefined || entry.model === null
        ? ""
        : asString(entry.model);
    if (provider === null || model === null) {
      return null;
    }
    for (const key of Object.keys(entry)) {
      if (key !== "provider" && key !== "model") {
        return null;
      }
    }
    models[size] = { provider, model };
  }
  return models;
}

function parseAgent(value: unknown): DraftAgent | null {
  if (!isRecord(value)) {
    return null;
  }
  const id = asString(value.id);
  const name = asString(value.name);
  const provider = asString(value.provider);
  const responsibility = asString(value.responsibility);
  const deliverableRaw = asString(value.deliverable);
  const permissionsRaw = asString(value.permissions);
  if (
    id === null ||
    name === null ||
    provider === null ||
    responsibility === null ||
    deliverableRaw === null ||
    !isDeliverable(deliverableRaw) ||
    (permissionsRaw !== "read" && permissionsRaw !== "write")
  ) {
    return null;
  }
  const repos = value.repos === undefined ? [] : asStringList(value.repos);
  const rules = value.rules === undefined ? [] : asStringList(value.rules);
  if (repos === null || rules === null) {
    return null;
  }
  const model = asString(value.model) ?? "";
  const models = parseAgentModels(value.models);
  if (models === null) {
    return null;
  }
  return {
    id,
    name,
    provider,
    model,
    models,
    permissions: permissionsRaw,
    repos,
    responsibility,
    rules,
    deliverable: deliverableRaw,
  };
}

function parseStep(value: unknown, index: number): DraftStep | null {
  if (!isRecord(value)) {
    return null;
  }
  const agentId = asString(value.agent);
  const approvalRaw = asString(value.approval);
  const kernRaw = asString(value.kern);
  const kinds = [agentId, approvalRaw, kernRaw].filter((item) => item !== null);
  if (kinds.length !== 1) {
    return null;
  }
  const yamlId = asString(value.id) ?? `step_${index + 1}`;
  const rules = value.rules === undefined ? [] : asStringList(value.rules);
  if (rules === null) {
    return null;
  }
  const branch = asString(value.branch) ?? "";
  const title = asString(value.title) ?? "";
  const instructions = asString(value.instructions) ?? "";
  const onFailure =
    value.on_failure === undefined ? null : parseFailure(value.on_failure);
  if (value.on_failure !== undefined && onFailure === null) {
    return null;
  }
  if (agentId !== null) {
    return {
      clientId: `step:${yamlId}`,
      yamlId,
      enabled: true,
      kind: "agent",
      agentId,
      approval: null,
      kern: null,
      title,
      instructions,
      onFailure,
      rules,
      branch,
    };
  }
  if (approvalRaw !== null && isApproval(approvalRaw)) {
    return {
      clientId: `step:${yamlId}`,
      yamlId,
      enabled: true,
      kind: "approval",
      agentId: "",
      approval: approvalRaw,
      kern: null,
      title,
      instructions,
      onFailure,
      rules,
      branch,
    };
  }
  if (kernRaw !== null && isKernKind(kernRaw)) {
    return {
      clientId: `step:${yamlId}`,
      yamlId,
      enabled: true,
      kind: "kern",
      agentId: "",
      approval: null,
      kern: kernRaw,
      title,
      instructions,
      onFailure,
      rules,
      branch,
    };
  }
  return null;
}

export function parseWorkflowYaml(yaml: string): WorkflowDraft | null {
  let loaded: unknown;
  try {
    loaded = parseYaml(yaml);
  } catch {
    return null;
  }
  if (!isRecord(loaded)) {
    return null;
  }
  const name = asString(loaded.name);
  const description = asString(loaded.description);
  if (name === null || description === null) {
    return null;
  }
  let reposMode: WorkflowDraft["reposMode"] = "setter";
  let explicitRepos: string[] = [];
  if (loaded.repos !== undefined && loaded.repos !== "setter") {
    const repos = asStringList(loaded.repos);
    if (repos === null) {
      return null;
    }
    reposMode = "explicit";
    explicitRepos = repos;
  }
  if (!Array.isArray(loaded.agents) || !Array.isArray(loaded.steps)) {
    return null;
  }
  const agents: DraftAgent[] = [];
  for (const item of loaded.agents) {
    const agent = parseAgent(item);
    if (agent === null) {
      return null;
    }
    agents.push(agent);
  }
  const steps: DraftStep[] = [];
  for (const [index, item] of loaded.steps.entries()) {
    const step = parseStep(item, index);
    if (step === null) {
      return null;
    }
    steps.push(step);
  }
  return {
    revision: 1,
    name,
    description,
    reposMode,
    explicitRepos,
    agents,
    steps,
  };
}

function writeAgent(agent: DraftAgent, lines: string[]): void {
  lines.push(`  - id: ${yamlScalar(agent.id)}`);
  lines.push(`    name: ${yamlScalar(agent.name)}`);
  lines.push(`    provider: ${yamlScalar(agent.provider)}`);
  if (agent.model.length > 0) {
    lines.push(`    model: ${yamlScalar(agent.model)}`);
  }
  const sizes = TASK_SIZES.flatMap((size) => {
    const entry = agent.models[size];
    return entry === undefined ? [] : [[size, entry] as const];
  });
  if (sizes.length > 0) {
    lines.push("    models:");
    for (const [size, entry] of sizes) {
      lines.push(`      ${size}:`);
      lines.push(`        provider: ${yamlScalar(entry.provider)}`);
      if (entry.model.length > 0) {
        lines.push(`        model: ${yamlScalar(entry.model)}`);
      }
    }
  }
  lines.push(`    permissions: ${agent.permissions}`);
  if (agent.repos.length > 0) {
    lines.push("    repos:");
    for (const repo of agent.repos) {
      lines.push(`      - ${yamlScalar(repo)}`);
    }
  }
  lines.push(`    responsibility: ${yamlScalar(agent.responsibility)}`);
  if (agent.rules.length > 0) {
    lines.push("    rules:");
    for (const rule of agent.rules) {
      lines.push(`      - ${yamlScalar(rule)}`);
    }
  }
  lines.push(`    deliverable: ${agent.deliverable}`);
}

function writeFailure(failure: DraftFailure, lines: string[]): void {
  lines.push("    on_failure:");
  lines.push(`      go_to: ${yamlScalar(failure.goTo)}`);
  lines.push(`      max_cycles: ${Math.trunc(failure.maxCycles)}`);
}

function writeStep(step: DraftStep, lines: string[]): void {
  lines.push(`  - id: ${yamlScalar(step.yamlId)}`);
  if (step.kind === "agent") {
    lines.push(`    agent: ${yamlScalar(step.agentId)}`);
  } else if (step.kind === "approval" && step.approval !== null) {
    lines.push(`    approval: ${step.approval}`);
    if (step.approval === "custom" || step.title.length > 0) {
      lines.push(`    title: ${yamlScalar(step.title)}`);
    }
    if (step.instructions.length > 0) {
      lines.push(`    instructions: ${yamlScalar(step.instructions)}`);
    }
  } else if (step.kind === "kern" && step.kern !== null) {
    lines.push(`    kern: ${step.kern}`);
  }
  if (step.branch.length > 0 && step.kind === "agent") {
    lines.push(`    branch: ${yamlScalar(step.branch)}`);
  }
  if (step.rules.length > 0) {
    lines.push("    rules:");
    for (const rule of step.rules) {
      lines.push(`      - ${yamlScalar(rule)}`);
    }
  }
  if (step.onFailure !== null) {
    writeFailure(step.onFailure, lines);
  }
}

export function serializeWorkflow(draft: WorkflowDraft): string {
  const lines = [
    `name: ${yamlScalar(draft.name)}`,
    `description: ${yamlScalar(draft.description)}`,
  ];
  if (draft.reposMode === "setter") {
    lines.push("repos: setter");
  } else if (draft.explicitRepos.length === 0) {
    lines.push("repos: []");
  } else {
    lines.push("repos:");
    for (const repo of draft.explicitRepos) {
      lines.push(`  - ${yamlScalar(repo)}`);
    }
  }
  lines.push("agents:");
  for (const agent of draft.agents) {
    writeAgent(agent, lines);
  }
  lines.push("steps:");
  for (const step of draft.steps) {
    if (!step.enabled) {
      continue;
    }
    writeStep(step, lines);
  }
  return `${lines.join("\n")}\n`;
}

export function overlayRoleSettings(
  draft: WorkflowDraft,
  roles: Readonly<Record<string, RoleSetting>>,
  installedProviderIds: readonly string[],
): WorkflowDraft {
  const installed = new Set(installedProviderIds);
  const agents = draft.agents.map((agent) => {
    const setting = roles[agent.id];
    if (setting === undefined) {
      return agent;
    }
    const provider = installed.has(setting.providerId)
      ? setting.providerId
      : agent.provider;
    const protectedRead = agentIsReadOnly(agent);
    let permissions = agent.permissions;
    if (setting.permissions === "read") {
      permissions = "read";
    } else if (setting.permissions === "write" && !protectedRead) {
      permissions = "write";
    }
    return {
      ...agent,
      provider,
      model: setting.modelId ?? agent.model,
      permissions,
    };
  });
  return bump(draft, { agents });
}

export function draftFromTemplate(
  template: WorkflowTemplateInfo,
  roles: Readonly<Record<string, RoleSetting>>,
  installedProviderIds: readonly string[],
): WorkflowDraft | null {
  const parsed = parseWorkflowYaml(template.yaml);
  if (parsed === null) {
    return null;
  }
  if (template.source !== "builtin") {
    return parsed;
  }
  return overlayRoleSettings(parsed, roles, installedProviderIds);
}

export function moveStep(
  draft: WorkflowDraft,
  from: number,
  to: number,
): WorkflowDraft {
  if (
    from === to ||
    from < 2 ||
    to < 2 ||
    from >= draft.steps.length ||
    to >= draft.steps.length
  ) {
    return draft;
  }
  const steps = draft.steps.slice();
  const [moved] = steps.splice(from, 1);
  if (moved === undefined) {
    return draft;
  }
  steps.splice(to, 0, moved);
  return bump(draft, { steps });
}

export function removeStep(draft: WorkflowDraft, index: number): WorkflowDraft {
  const step = draft.steps[index];
  if (step === undefined || isProtectedStep(step, index)) {
    return draft;
  }
  return bump(draft, {
    steps: draft.steps.filter((_, stepIndex) => stepIndex !== index),
  });
}

export function addStep(
  draft: WorkflowDraft,
  request: NewStepRequest,
): WorkflowDraft {
  const base =
    request.kind === "agent"
      ? (request.agentId ?? "agent")
      : request.kind === "approval"
        ? `approval_${request.approval ?? "custom"}`
        : (request.kern ?? "checks");
  const yamlId = uniqueYamlId(draft.steps, base);
  const step: DraftStep = {
    clientId: `step:${yamlId}`,
    yamlId,
    enabled: true,
    kind: request.kind,
    agentId: request.kind === "agent" ? (request.agentId ?? "") : "",
    approval:
      request.kind === "approval" ? (request.approval ?? "custom") : null,
    kern: request.kind === "kern" ? (request.kern ?? "checks") : null,
    title: "",
    instructions: "",
    onFailure: null,
    rules: [],
    branch: "",
  };
  return bump(draft, { steps: [...draft.steps, step] });
}

export function updateStep(
  draft: WorkflowDraft,
  clientId: string,
  recipe: (step: DraftStep) => DraftStep,
): WorkflowDraft {
  let changed = false;
  const steps = draft.steps.map((step, index) => {
    if (step.clientId !== clientId) {
      return step;
    }
    const next = recipe(step);
    if (isProtectedStep(step, index)) {
      return {
        ...step,
        onFailure: next.onFailure,
        title: step.approval === "brief" ? step.title : next.title,
        instructions:
          step.approval === "brief" ? step.instructions : next.instructions,
      };
    }
    changed = true;
    return next;
  });
  if (!changed && steps.every((step, index) => step === draft.steps[index])) {
    const protectedChanged = steps.some(
      (step, index) => step !== draft.steps[index],
    );
    if (!protectedChanged) {
      return draft;
    }
  }
  return bump(draft, { steps });
}

export function updateAgent(
  draft: WorkflowDraft,
  agentId: string,
  recipe: (agent: DraftAgent) => DraftAgent,
): WorkflowDraft {
  const agents = draft.agents.map((agent) => {
    if (agent.id !== agentId) {
      return agent;
    }
    const next = recipe(agent);
    if (agentIsReadOnly(agent)) {
      return {
        ...next,
        id: agent.id,
        permissions: "read" as const,
        deliverable: agent.deliverable,
        models: {},
      };
    }
    // A model per task size is for agents that write; the engine rejects it otherwise.
    const readOnlyNow =
      next.permissions === "read" ||
      READ_ONLY_DELIVERABLES.has(next.deliverable);
    return {
      ...next,
      id: agent.id,
      models: readOnlyNow ? {} : next.models,
    };
  });
  return bump(draft, { agents });
}

export function explicitRepoConflicts(
  draft: WorkflowDraft,
  briefRepos: readonly string[],
): string[] {
  if (draft.reposMode !== "explicit") {
    return [];
  }
  return draft.explicitRepos.filter((name) => !briefRepos.includes(name));
}

export function workflowExecuteBlocked(input: {
  draft: WorkflowDraft | null;
  validationRevision: number | null;
  validationValid: boolean;
  briefRepos: readonly string[];
}): boolean {
  const { draft } = input;
  if (
    draft === null ||
    input.validationRevision !== draft.revision ||
    !input.validationValid
  ) {
    return true;
  }
  if (draft.reposMode === "explicit" && draft.explicitRepos.length === 0) {
    return true;
  }
  return explicitRepoConflicts(draft, input.briefRepos).length > 0;
}
