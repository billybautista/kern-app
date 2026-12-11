import type {
  FeatureStepInfo,
  FeatureTaskInfo,
  HumanTaskItem,
} from "protocol-ts";
import { describe, expect, it } from "vitest";
import {
  canRetryWaitingStep,
  deliveryApprovalData,
  deliveryTextsComplete,
  extractTrailingJson,
  featureActions,
  formatDuration,
  groupTasksByRepo,
  liveExecutionMs,
  parseDeliveryProposal,
  parsePlanView,
  stepProgress,
  taskCount,
  taskPresentation,
} from "./follow-model";

function step(
  id: string,
  status: FeatureStepInfo["status"],
  cycle = 1,
): FeatureStepInfo {
  return { id, kind: "agent", label: id, status, cycle };
}

function featureTask(
  id: string,
  status: FeatureTaskInfo["status"],
  repoId = "r1",
  stepId = "dev",
): FeatureTaskInfo {
  return { id, repoId, stepId, title: id, size: "normal", status };
}

function task(overrides: Partial<HumanTaskItem>): HumanTaskItem {
  return {
    id: "t1",
    featureId: "f1",
    step: "s",
    kind: "question",
    title: "T",
    instructionsMd: "",
    options: [],
    expectedResponse: "",
    status: "pending",
    createdAt: "2026-01-01T00:00:00Z",
    ...overrides,
  };
}

const deliveryJson = JSON.stringify(
  {
    repos: [
      {
        repoId: "r1",
        repoName: "app",
        commitMessage: "feat: x",
        prTitle: "[F-1] x",
        prBody: "## Body\n\n```ts\nconst a = 1;\n```",
        changes: [
          { path: "a.ts", status: "modified", additions: 3, deletions: 1 },
          { nope: true },
        ],
      },
    ],
  },
  null,
  2,
);

describe("stepProgress", () => {
  it("counts done and skipped steps over unique ids", () => {
    expect(
      stepProgress([
        step("a", "done"),
        step("b", "skipped"),
        step("c", "running"),
        step("d", "pending"),
      ]),
    ).toEqual({ done: 2, total: 4, percent: 50 });
  });

  it("uses the latest cycle of a step that ran again", () => {
    expect(
      stepProgress([
        step("a", "done"),
        step("b", "done", 1),
        step("b", "running", 2),
      ]),
    ).toEqual({ done: 1, total: 2, percent: 50 });
  });

  it("is zero without steps", () => {
    expect(stepProgress([])).toEqual({ done: 0, total: 0, percent: 0 });
  });
});

describe("execution time", () => {
  it("advances only while running", () => {
    expect(liveExecutionMs(1000, "running", 0, 5000)).toBe(6000);
    expect(liveExecutionMs(1000, "paused", 0, 5000)).toBe(1000);
    expect(liveExecutionMs(1000, "waiting_for_user", 0, 5000)).toBe(1000);
  });

  it("never goes backwards when the clock is behind the sync point", () => {
    expect(liveExecutionMs(1000, "running", 9000, 5000)).toBe(1000);
  });

  it("formats minutes and hours", () => {
    expect(formatDuration(65_000)).toBe("01:05");
    expect(formatDuration(3_725_000)).toBe("1:02:05");
    expect(formatDuration(-5)).toBe("00:00");
  });
});

describe("featureActions", () => {
  it("allows each command only where the state machine does", () => {
    expect(featureActions("running")).toEqual({
      pause: true,
      resume: false,
      cancel: true,
    });
    expect(featureActions("paused")).toEqual({
      pause: false,
      resume: true,
      cancel: true,
    });
    for (const status of ["completed", "failed", "cancelled"] as const) {
      expect(featureActions(status)).toEqual({
        pause: false,
        resume: false,
        cancel: false,
      });
    }
  });
});

describe("delivery proposal", () => {
  const markdown = `Revisá los cambios.\n\n\`\`\`json\n${deliveryJson}\n\`\`\``;

  it("reads repositories, texts and changed files", () => {
    const proposal = parseDeliveryProposal(markdown);
    expect(proposal?.intro).toBe("Revisá los cambios.");
    expect(proposal?.repos).toHaveLength(1);
    const repo = proposal?.repos[0];
    expect(repo?.prBody).toContain("```ts");
    expect(repo?.changes).toEqual([
      { path: "a.ts", status: "modified", additions: 3, deletions: 1 },
    ]);
  });

  it("returns null for malformed input", () => {
    expect(parseDeliveryProposal("sin bloque")).toBeNull();
    expect(parseDeliveryProposal("```json\n{oops\n```")).toBeNull();
    expect(parseDeliveryProposal('```json\n{"repos":[]}\n```')).toBeNull();
    expect(
      parseDeliveryProposal('```json\n{"repos":[{"repoId":"r"}]}\n```'),
    ).toBeNull();
    expect(parseDeliveryProposal(`x\n\`\`\`json\n${deliveryJson}`)).toBeNull();
    expect(parseDeliveryProposal("```json\n[1,2]\n```")).toBeNull();
  });

  it("builds the data sent on approve with only the editable texts", () => {
    const proposal = parseDeliveryProposal(markdown);
    const data = deliveryApprovalData(proposal?.repos ?? []);
    expect(data).toEqual({
      repos: [
        {
          repoId: "r1",
          commitMessage: "feat: x",
          prTitle: "[F-1] x",
          prBody: "## Body\n\n```ts\nconst a = 1;\n```",
        },
      ],
    });
  });

  it("ignores a fence that is not at the end", () => {
    expect(extractTrailingJson("```json\n{}\n```\nmás texto")).toBeNull();
  });
});

describe("plan view", () => {
  const plan = JSON.stringify({
    repos: [
      {
        repo: "app",
        steps: ["Crear el hook"],
        likelyFiles: ["src/a.ts"],
        risks: ["Rompe el caché"],
        envVars: [{ name: "DB_URL", purpose: "x" }],
      },
    ],
  });

  it("reads steps, files and risks per repository", () => {
    expect(parsePlanView(`Revisá.\n\n\`\`\`json\n${plan}\n\`\`\``)).toEqual({
      intro: "Revisá.",
      repos: [
        {
          repo: "app",
          steps: ["Crear el hook"],
          likelyFiles: ["src/a.ts"],
          risks: ["Rompe el caché"],
          tasks: [],
        },
      ],
    });
  });

  it("reads tasks per repository and skips malformed ones", () => {
    const withTasks = JSON.stringify({
      repos: [
        {
          repo: "app",
          steps: [],
          tasks: [
            {
              id: "t1",
              title: "Hook",
              size: "delicate",
              files: ["a.ts", 3],
              criteria: ["AC-1"],
              context: "ignored",
            },
            { id: "t2", title: "Vista", size: "huge" },
            { id: 7, title: "sin id" },
            "nope",
          ],
        },
        { repo: "api", tasks: "nope" },
      ],
    });
    const view = parsePlanView(`\`\`\`json\n${withTasks}\n\`\`\``);
    expect(view?.repos[0]?.tasks).toEqual([
      {
        id: "t1",
        title: "Hook",
        size: "delicate",
        files: ["a.ts"],
        criteria: ["AC-1"],
      },
      { id: "t2", title: "Vista", size: "normal", files: [], criteria: [] },
    ]);
    expect(view?.repos[1]?.tasks).toEqual([]);
  });

  it("falls back on malformed or unstructured plans", () => {
    expect(parsePlanView("Sin plan estructurado.")).toBeNull();
    expect(parsePlanView('```json\n{"repos":[{"steps":[]}]}\n```')).toBeNull();
    expect(parsePlanView('```json\n{"repos":[]}\n```')).toBeNull();
    expect(parsePlanView("```json\nnope\n```")).toBeNull();
  });
});

describe("taskPresentation", () => {
  it("routes each kind to its own rendering", () => {
    expect(taskPresentation(task({ kind: "permission" }))).toBe("permission");
    expect(taskPresentation(task({ kind: "delivery_approval" }))).toBe(
      "delivery",
    );
    expect(taskPresentation(task({ kind: "technical_block" }))).toBe(
      "technical",
    );
    expect(taskPresentation(task({ kind: "manual_verification" }))).toBe(
      "generic",
    );
    expect(
      taskPresentation(
        task({
          kind: "approval",
          instructionsMd: `x\n\n\`\`\`json\n{"repos":[{"repo":"app"}]}\n\`\`\``,
        }),
      ),
    ).toBe("plan");
    expect(taskPresentation(task({ kind: "approval" }))).toBe("generic");
  });
});

describe("delivery texts", () => {
  const edit = {
    repoId: "repo-1",
    commitMessage: "feat: search",
    prTitle: "Search",
    prBody: "",
  };

  it("needs a commit message and a title in every repository @AC-4", () => {
    expect(deliveryTextsComplete([edit])).toBe(true);
    expect(deliveryTextsComplete([edit, { ...edit, prTitle: " " }])).toBe(
      false,
    );
    expect(deliveryTextsComplete([{ ...edit, commitMessage: "" }])).toBe(false);
  });
});

describe("progress with tasks", () => {
  const steps = [
    step("setter", "done"),
    step("plan", "done"),
    step("dev", "running"),
    step("review", "pending"),
  ];

  it("gives the plain numbers without tasks", () => {
    expect(stepProgress(steps)).toEqual({ done: 2, total: 4, percent: 50 });
    expect(stepProgress(steps, [])).toEqual({ done: 2, total: 4, percent: 50 });
  });

  it("adds finished tasks as a fraction of the running step", () => {
    const tasks = [
      featureTask("t1", "done"),
      featureTask("t2", "running"),
      featureTask("t3", "pending"),
      featureTask("t4", "pending"),
    ];
    expect(stepProgress(steps, tasks)).toEqual({
      done: 2,
      total: 4,
      percent: 56,
    });
  });

  it("never passes the next step and never counts the step twice", () => {
    const tasks = [featureTask("t1", "done"), featureTask("t2", "done")];
    expect(stepProgress(steps, tasks).percent).toBe(75);
    const finished = [
      step("setter", "done"),
      step("plan", "done"),
      step("dev", "done"),
      step("review", "pending"),
    ];
    expect(stepProgress(finished, tasks)).toEqual({
      done: 3,
      total: 4,
      percent: 75,
    });
    const everything = steps.map((item) => ({
      ...item,
      status: "done" as const,
    }));
    expect(stepProgress(everything, tasks).percent).toBe(100);
  });

  it("does not count a failed task", () => {
    const tasks = [featureTask("t1", "done"), featureTask("t2", "failed")];
    expect(stepProgress(steps, tasks).percent).toBe(62);
  });

  it("counts tasks of two repos together", () => {
    const tasks = [
      featureTask("t1", "done", "r1"),
      featureTask("t1", "pending", "r2"),
    ];
    expect(stepProgress(steps, tasks).percent).toBe(62);
    expect(taskCount(tasks)).toEqual({ done: 1, total: 2 });
    expect(groupTasksByRepo(tasks).map((group) => group.repoId)).toEqual([
      "r1",
      "r2",
    ]);
  });

  it("does not count the tasks in the step that runs after them", () => {
    const reviewing = [
      step("setter", "done"),
      step("plan", "done"),
      step("dev", "done"),
      step("review", "running"),
    ];
    expect(stepProgress(reviewing, [featureTask("t1", "done")]).percent).toBe(
      75,
    );
  });

  it("counts only the tasks of the running Developer", () => {
    const secondDeveloper = [
      step("plan", "done"),
      step("dev", "done"),
      step("dev-web", "running"),
      step("review", "pending"),
    ];
    const tasks = [
      featureTask("t1", "done"),
      featureTask("t1", "pending", "r2", "dev-web"),
    ];
    expect(stepProgress(secondDeveloper, tasks).percent).toBe(50);
  });

  it("does not show a repair as finished because its tasks are done", () => {
    const repairing = [
      step("setter", "done"),
      step("plan", "done"),
      step("dev", "running", 2),
      step("review", "pending"),
    ];
    expect(stepProgress(repairing, [featureTask("t1", "done")]).percent).toBe(
      50,
    );
  });
});

describe("canRetryWaitingStep", () => {
  const pending = (kind: "permission" | "question") =>
    task({ kind, status: "pending" });

  it("offers a retry only while a permission request holds the task", () => {
    expect(
      canRetryWaitingStep("waiting_for_user", [pending("permission")]),
    ).toBe(true);
    expect(canRetryWaitingStep("waiting_for_user", [pending("question")])).toBe(
      false,
    );
    expect(canRetryWaitingStep("running", [pending("permission")])).toBe(false);
    expect(canRetryWaitingStep("waiting_for_user", [])).toBe(false);
  });
});
