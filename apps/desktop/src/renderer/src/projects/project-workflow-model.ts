import {
  type DeliverableId,
  type DraftAgent,
  type DraftStep,
  serializeWorkflow,
  type WorkflowDraft,
} from "../features/workflow-draft";

/** The parts of a workflow that the simple view shows. */
export type SimpleRole = "planner" | "developers" | "testing" | "qa" | "review";

export const SIMPLE_ROLES: readonly SimpleRole[] = [
  "planner",
  "developers",
  "testing",
  "qa",
  "review",
];

const DELIVERABLE: Record<Exclude<SimpleRole, "testing">, DeliverableId> = {
  planner: "plan",
  developers: "code",
  qa: "tests",
  review: "review",
};

const TEST_KINDS = new Set(["functional_tests", "browser_tests"]);

export function roleAgents(
  draft: WorkflowDraft,
  role: SimpleRole,
): DraftAgent[] {
  if (role === "testing") {
    return [];
  }
  return draft.agents.filter(
    (agent) =>
      agent.deliverable === DELIVERABLE[role] &&
      draft.steps.some((step) => step.agentId === agent.id),
  );
}

export function roleEnabled(draft: WorkflowDraft, role: SimpleRole): boolean {
  if (role === "testing") {
    return draft.steps.some(
      (step) => step.kern !== null && TEST_KINDS.has(step.kern),
    );
  }
  return roleAgents(draft, role).length > 0;
}

/** Without someone writing code there is no workflow to configure. */
export function roleLocked(role: SimpleRole): boolean {
  return role === "developers";
}

function step(patch: Partial<DraftStep> & { yamlId: string }): DraftStep {
  return {
    clientId: `step:${patch.yamlId}`,
    enabled: true,
    kind: "kern",
    agentId: "",
    approval: null,
    kern: null,
    title: "",
    instructions: "",
    onFailure: null,
    rules: [],
    branch: "",
    ...patch,
  };
}

function freeId(draft: WorkflowDraft, base: string): string {
  const taken = new Set(draft.steps.map((item) => item.yamlId));
  let id = base;
  for (let index = 2; taken.has(id); index += 1) {
    id = `${base}_${index}`;
  }
  return id;
}

function disable(draft: WorkflowDraft, role: SimpleRole): WorkflowDraft {
  const ids = new Set(roleAgents(draft, role).map((agent) => agent.id));
  const steps = draft.steps.filter((item) => {
    if (role === "testing") {
      return item.kern === null || !TEST_KINDS.has(item.kern);
    }
    // The approval of the plan has nothing to approve without a planner.
    return !(
      ids.has(item.agentId) ||
      (role === "planner" && item.approval === "plan")
    );
  });
  return {
    ...draft,
    steps,
    agents: draft.agents.filter((agent) => !ids.has(agent.id)),
  };
}

/** No shipped template has a QA, so its agent is defined here. */
const QA_AGENT: DraftAgent = {
  id: "qa",
  name: "QA",
  provider: "claude",
  model: "",
  models: {},
  permissions: "write",
  repos: [],
  responsibility:
    "Escribir y correr los tests que prueban cada criterio de aceptación.",
  rules: ["No modificar el código del producto."],
  deliverable: "tests",
};

/**
 * Puts a role back where it belongs. `donors` are the workflows Kern ships, for
 * the agent that this one does not have.
 */
function enable(
  draft: WorkflowDraft,
  role: SimpleRole,
  donors: readonly WorkflowDraft[],
): WorkflowDraft | null {
  const developer = draft.steps.find((item) =>
    roleAgents(draft, "developers").some((agent) => agent.id === item.agentId),
  );
  if (developer === undefined) {
    return null;
  }
  const retry = { goTo: developer.yamlId, maxCycles: 2 };
  const before = (match: (item: DraftStep) => boolean): number => {
    const index = draft.steps.findIndex(match);
    return index < 0 ? draft.steps.length : index;
  };
  const delivery = before((item) => item.approval === "delivery");

  if (role === "testing") {
    const steps = draft.steps.slice();
    const checks = draft.steps.findIndex((item) => item.kern === "checks");
    steps.splice(
      checks < 0 ? delivery : checks + 1,
      0,
      step({
        yamlId: freeId(draft, "functional_tests"),
        kern: "functional_tests",
        onFailure: retry,
      }),
    );
    return { ...draft, steps };
  }

  const donor =
    donors
      .flatMap((item) => item.agents)
      .find((agent) => agent.deliverable === DELIVERABLE[role]) ??
    (role === "qa" ? QA_AGENT : undefined);
  if (donor === undefined) {
    return null;
  }
  const model = roleAgents(draft, "developers")[0];
  const agent: DraftAgent = {
    ...donor,
    provider: model?.provider ?? donor.provider,
    model: model?.model ?? donor.model,
    models: {},
    repos: [],
  };
  const added = step({
    yamlId: freeId(draft, agent.id),
    kind: "agent",
    agentId: agent.id,
    onFailure: role === "planner" ? null : retry,
  });
  const steps = draft.steps.slice();
  if (role === "planner") {
    const brief = draft.steps.findIndex((item) => item.approval === "brief");
    steps.splice(
      brief + 1,
      0,
      added,
      step({
        yamlId: freeId(draft, "plan_approval"),
        kind: "approval",
        approval: "plan",
      }),
    );
  } else if (role === "qa") {
    // QA writes tests, so the checks and the review have to come after it.
    steps.splice(steps.indexOf(developer) + 1, 0, added);
  } else {
    steps.splice(delivery, 0, added);
  }
  return {
    ...draft,
    steps,
    agents: [...draft.agents.filter((item) => item.id !== agent.id), agent],
  };
}

export function toggleRole(
  draft: WorkflowDraft,
  role: SimpleRole,
  on: boolean,
  donors: readonly WorkflowDraft[],
): string | null {
  const next = on ? enable(draft, role, donors) : disable(draft, role);
  return next === null ? null : serializeWorkflow(next);
}

/** The steps nobody can remove, in the order they run. */
export function mandatorySteps(draft: WorkflowDraft): DraftStep[] {
  return draft.steps.filter(
    (item) =>
      item.agentId === "setter" ||
      item.approval === "brief" ||
      item.approval === "delivery" ||
      item.kern === "checks" ||
      item.kern === "commit" ||
      item.kern === "pull_request",
  );
}
