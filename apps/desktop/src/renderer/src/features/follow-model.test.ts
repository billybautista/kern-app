import type { FeatureStepInfo, HumanTaskItem } from "protocol-ts";
import { describe, expect, it } from "vitest";
import {
  deliveryApprovalData,
  deliveryTextsComplete,
  extractTrailingJson,
  featureActions,
  formatDuration,
  liveExecutionMs,
  manualCriterionIds,
  parseDeliveryProposal,
  parsePlanView,
  stepProgress,
  taskPresentation,
} from "./follow-model";

function step(
  id: string,
  status: FeatureStepInfo["status"],
  cycle = 1,
): FeatureStepInfo {
  return { id, kind: "agent", label: id, status, cycle };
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
        },
      ],
    });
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
      "manual",
    );
    expect(
      taskPresentation(
        task({
          options: ["confirm", "reject", "change", "waive"].map((id) => ({
            id,
            label: id,
          })),
        }),
      ),
    ).toBe("manual");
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

  it("lists criterion ids once", () => {
    expect(
      manualCriterionIds("- **AC-1**\n  - Motivo: x\n- **AC-2**\n- **AC-1**"),
    ).toEqual(["AC-1", "AC-2"]);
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
