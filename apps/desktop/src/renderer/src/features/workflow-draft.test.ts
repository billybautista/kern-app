import { describe, expect, it } from "vitest";
import { diffBriefs, toggleRepoSelection } from "./brief-model";
import {
  draftFromTemplate,
  moveStep,
  parseWorkflowYaml,
  removeStep,
  serializeWorkflow,
  templateNameError,
  workflowExecuteBlocked,
} from "./workflow-draft";

const INVESTIGAR = `name: Investigar
description: Flujo de solo lectura para analizar una pregunta.
repos: setter
agents:
  - id: setter
    name: Setter
    provider: claude
    permissions: read
    responsibility: Delimitar la pregunta.
    rules:
      - Operar en modo solo lectura.
    deliverable: brief
  - id: researcher
    name: Investigador
    provider: claude
    permissions: read
    responsibility: Inspeccionar el código.
    deliverable: answer
steps:
  - id: setter
    agent: setter
  - id: brief_approval
    approval: brief
  - id: researcher
    agent: researcher
`;

describe("workflow draft", () => {
  it("round-trips the YAML subset kernd accepts and overlays builtin role settings", () => {
    const parsed = parseWorkflowYaml(INVESTIGAR);
    expect(parsed).not.toBeNull();
    if (parsed === null) {
      return;
    }
    const again = parseWorkflowYaml(serializeWorkflow(parsed));
    expect(again?.agents.map((agent) => agent.id)).toEqual([
      "setter",
      "researcher",
    ]);
    expect(again?.steps.map((step) => step.yamlId)).toEqual([
      "setter",
      "brief_approval",
      "researcher",
    ]);
    expect(again?.reposMode).toBe("setter");

    const overlaid = draftFromTemplate(
      {
        id: "investigar",
        name: "Investigar",
        description: "",
        source: "builtin",
        yaml: INVESTIGAR,
      },
      {
        researcher: {
          providerId: "codex",
          modelId: "gpt-fast",
          permissions: "write",
        },
      },
      ["codex", "claude"],
    );
    const researcher = overlaid?.agents.find(
      (agent) => agent.id === "researcher",
    );
    expect(researcher?.provider).toBe("codex");
    expect(researcher?.model).toBe("gpt-fast");
    expect(researcher?.permissions).toBe("read");
    const setter = overlaid?.agents.find((agent) => agent.id === "setter");
    expect(setter?.permissions).toBe("read");
  });

  it("refuses to move or remove the setter and the brief approval", () => {
    const draft = parseWorkflowYaml(INVESTIGAR);
    expect(draft).not.toBeNull();
    if (draft === null) {
      return;
    }
    expect(moveStep(draft, 0, 2).steps.map((step) => step.yamlId)).toEqual(
      draft.steps.map((step) => step.yamlId),
    );
    expect(removeStep(draft, 1).steps).toHaveLength(3);
    const moved = moveStep(draft, 2, 2);
    expect(moved.revision).toBe(draft.revision);
  });

  it("rejects template names kernd would reject", () => {
    expect(templateNameError("mi-plantilla")).toBeNull();
    expect(templateNameError("bad name")).toBe("invalid");
    expect(templateNameError("-hidden")).toBe("invalid");
    expect(templateNameError("a..b")).toBe("invalid");
  });

  it("blocks execute when the validated revision is not the current draft", () => {
    const draft = parseWorkflowYaml(INVESTIGAR);
    expect(draft).not.toBeNull();
    if (draft === null) {
      return;
    }
    expect(
      workflowExecuteBlocked({
        draft,
        validationRevision: draft.revision - 1,
        validationValid: true,
        briefRepos: ["sample-repo"],
      }),
    ).toBe(true);
    expect(
      workflowExecuteBlocked({
        draft,
        validationRevision: draft.revision,
        validationValid: true,
        briefRepos: ["sample-repo"],
      }),
    ).toBe(false);
  });
});

describe("brief selection", () => {
  it("keeps the last workspace repo selected and diffs fields", () => {
    expect(
      toggleRepoSelection(["app", "web"], ["app"], "app", true),
    ).toBeNull();
    expect(
      toggleRepoSelection(["app", "web"], ["app", "web"], "web", true),
    ).toEqual(["app"]);
    const changes = diffBriefs(
      {
        affectedRepos: [{ repo: "app", reason: "uno", changes: ["a.ts"] }],
        summary: "antes",
        useCases: [],
        acceptanceCriteria: [],
        questions: [],
      },
      {
        affectedRepos: [{ repo: "app", reason: "uno", changes: ["a.ts"] }],
        summary: "después",
        useCases: [
          { title: "Buscar", description: "El usuario busca", edgeCase: false },
        ],
        acceptanceCriteria: [
          { id: "AC-1", statement: "Hay resultados", verification: "unit" },
        ],
        questions: [],
      },
    );
    expect(changes.map((change) => change.field)).toEqual([
      "summary",
      "useCases",
      "acceptanceCriteria",
    ]);
  });
});
