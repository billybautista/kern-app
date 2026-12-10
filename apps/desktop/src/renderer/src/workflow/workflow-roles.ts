import type { I18nKey } from "../i18n";

/**
 * What a step of a workflow does, as the graph draws it: each role has its own
 * glyph and tone so the order of the work reads at a glance.
 */
export type WorkflowRole =
  | "analyst"
  | "architect"
  | "developer"
  | "tester"
  | "reviewer"
  | "approval"
  | "kern"
  | "agent";

export const ROLE_CAPTION_KEYS: Record<WorkflowRole, I18nKey> = {
  analyst: "workflow.role.analyst",
  architect: "workflow.role.architect",
  developer: "workflow.role.developer",
  tester: "workflow.role.tester",
  reviewer: "workflow.role.reviewer",
  approval: "workflow.role.approval",
  kern: "workflow.role.kern",
  agent: "workflow.role.agent",
};

/** Design-system colour of each role; never a colour of its own. */
export const ROLE_TONES: Record<WorkflowRole, string> = {
  analyst: "var(--kern-color-info)",
  architect: "var(--kern-color-accent-text)",
  developer: "var(--kern-color-success)",
  tester: "var(--kern-color-danger)",
  reviewer: "var(--kern-color-warning)",
  approval: "var(--kern-color-text)",
  kern: "var(--kern-color-text-muted)",
  agent: "var(--kern-color-text-muted)",
};

const DELIVERABLE_ROLES: Record<string, WorkflowRole> = {
  brief: "analyst",
  answer: "analyst",
  plan: "architect",
  code: "developer",
  tests: "tester",
  review: "reviewer",
};

/** The role of an agent by what it delivers, when the workflow says so. */
export function roleOfDeliverable(deliverable: string): WorkflowRole {
  return DELIVERABLE_ROLES[deliverable] ?? "agent";
}

// Ordered, first match wins: "brief_approval" is an approval before it is
// about a brief, and "review_fix" writes code before it is about a review.
const ID_HINTS: readonly [RegExp, WorkflowRole][] = [
  [/approval|approve/, "approval"],
  [/pull_request|commit|checks|verification/, "kern"],
  [/fix|develop|desarroll|\bdev\b|^dev[-_]|implement/, "developer"],
  [/setter|intake|analy|analis|brief|research|investig/, "analyst"],
  [/architect|arquitect|design|plan/, "architect"],
  [/\bqa\b|^qa|test/, "tester"],
  [/review|revis/, "reviewer"],
];

/**
 * The role of a step known only by its id and agent name, as plans send them.
 * A step nothing hints at and without a provider is run by Kern itself.
 */
export function roleOfStep(
  id: string,
  agent: string,
  provider: string,
): WorkflowRole {
  const text = `${id} ${agent}`.toLowerCase();
  for (const [pattern, role] of ID_HINTS) {
    if (pattern.test(text)) {
      return role;
    }
  }
  return provider === "" ? "kern" : "agent";
}
