import type { FeatureTaskInfo, ProviderInfo } from "protocol-ts";
import { describe, expect, it } from "vitest";
import { makeProvider } from "../testing/fake-kernd";
import { parsePlanView } from "./follow-model";
import {
  formatLimitReset,
  modelName,
  plannedTaskKey,
  plannedTaskLookup,
  providerName,
  taskModelEditable,
  taskRetryNote,
} from "./task-models";

function task(overrides: Partial<FeatureTaskInfo>): FeatureTaskInfo {
  return {
    id: "t1",
    stepId: "dev",
    repoId: "repo-1",
    title: "Task",
    size: "normal",
    status: "pending",
    ...overrides,
  };
}

const PROVIDERS: ProviderInfo[] = [
  makeProvider({
    id: "claude",
    name: "Claude",
    models: [{ id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] }],
  }),
];

describe("task models", () => {
  it("names providers and models, falling back to the id", () => {
    expect(providerName(PROVIDERS, "claude")).toBe("Claude");
    expect(providerName(PROVIDERS, "gone")).toBe("gone");
    expect(modelName(PROVIDERS, "claude", "sonnet")).toBe("Sonnet");
    expect(modelName(PROVIDERS, "claude", "opus-x")).toBe("opus-x");
    expect(modelName(PROVIDERS, "claude", null)).toBeNull();
    expect(modelName(PROVIDERS, "claude", "")).toBeNull();
  });

  it("only lets the user change a task that has not finished", () => {
    expect(taskModelEditable(task({ status: "pending" }))).toBe(true);
    expect(taskModelEditable(task({ status: "running" }))).toBe(true);
    expect(taskModelEditable(task({ status: "failed" }))).toBe(true);
    expect(taskModelEditable(task({ status: "done" }))).toBe(false);
  });

  it("notes a retry or a size increase and nothing otherwise", () => {
    expect(taskRetryNote(task({}))).toBeNull();
    expect(taskRetryNote(task({ attempts: 0, escalated: false }))).toBeNull();
    expect(taskRetryNote(task({ attempts: 2 }))).toEqual({
      attempts: 2,
      escalated: false,
    });
    expect(taskRetryNote(task({ attempts: 2, escalated: true }))).toEqual({
      attempts: 2,
      escalated: true,
    });
  });

  it("adds the day to the reset time only when it is not today", () => {
    const now = new Date(2026, 5, 10, 9, 0, 0);
    const today = formatLimitReset(
      new Date(2026, 5, 10, 14, 30, 0).toISOString(),
      now,
      "es",
    );
    expect(today?.time).toBe("14:30");
    expect(today?.day).toBeNull();
    const later = formatLimitReset(
      new Date(2026, 5, 11, 2, 15, 0).toISOString(),
      now,
      "es",
    );
    expect(later?.time).toBe("02:15");
    expect(later?.day).toContain("11");
    expect(formatLimitReset("not a date", now, "es")).toBeNull();
  });

  it("matches each repository of the plan by its tasks, whatever the order", () => {
    const plan = parsePlanView(
      `Plan\n\n\`\`\`json\n${JSON.stringify({
        repos: [
          { repo: "api", tasks: [{ id: "t1", title: "A" }] },
          { repo: "app", tasks: [{ id: "t1", title: "B" }] },
        ],
      })}\n\`\`\``,
    );
    expect(plan).not.toBeNull();
    if (plan === null) {
      return;
    }
    const planned = [
      task({ id: "t1", repoId: "r-app", title: "B" }),
      task({ id: "t1", repoId: "r-api", title: "A" }),
    ];
    const lookup = plannedTaskLookup(plan, planned);
    expect(lookup.get(plannedTaskKey("api", "t1"))?.repoId).toBe("r-api");
    expect(lookup.get(plannedTaskKey("app", "t1"))?.repoId).toBe("r-app");
    expect(plannedTaskLookup(plan, []).size).toBe(0);

    const identical = planned.map((item) => ({ ...item, title: "A" }));
    expect(
      plannedTaskLookup(plan, identical).size,
      "two repositories it cannot tell apart",
    ).toBe(0);
  });
});
