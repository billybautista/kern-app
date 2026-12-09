import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { RpcRequestError } from "client";
import { ErrorCode, type ProjectInfo } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import completo from "../../../../../../templates/completo.yaml?raw";
import { parseWorkflowYaml } from "../features/workflow-draft";
import { setKerndClientForTests } from "../kernd-connection";
import { createFakeKerndClient, makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { ProjectWorkflow } from "./ProjectWorkflow";
import {
  roleEnabled,
  SIMPLE_ROLES,
  toggleRole,
} from "./project-workflow-model";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const PROJECT: ProjectInfo = {
  id: "project-1",
  workspaceId: "ws-1",
  name: "Tienda",
  goal: null,
  isGeneral: false,
  repoIds: [],
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

function render(reject = false) {
  const fake = createFakeKerndClient({
    providers: [makeProvider({ id: "claude", name: "Claude" })],
  });
  const saved: string[] = [];
  const request = fake.request.bind(fake);
  fake.request = (async (method: string, params: unknown) => {
    if (method === "workflow.templates") {
      return {
        templates: [
          {
            id: "completo",
            name: "Completo",
            description: "",
            source: "builtin",
            yaml: completo,
          },
        ],
      };
    }
    if (method === "project.update") {
      if (reject) {
        throw new RpcRequestError(ErrorCode.WorkflowInvalid, "invalid", {
          errors: [{ message: "falta la aprobación de la entrega" }],
        });
      }
      const { workflowYaml } = params as { workflowYaml: string };
      saved.push(workflowYaml);
      return { ...PROJECT, workflowYaml };
    }
    return request(method as never, params as never);
  }) as typeof fake.request;
  setKerndClientForTests(fake);
  renderWithProviders(<ProjectWorkflow project={PROJECT} repositories={[]} />);
  return saved;
}

function checkbox(role: string): HTMLInputElement {
  return within(screen.getByTestId(`project-role-${role}`)).getByRole(
    "checkbox",
  ) as HTMLInputElement;
}

describe("project workflow", () => {
  it("shows the five roles, locks the mandatory steps and saves a toggle @AC-5", async () => {
    const saved = render();
    await screen.findByTestId("project-role-review");
    expect(checkbox("developers").disabled).toBe(true);
    expect(checkbox("planner").checked).toBe(true);
    expect(checkbox("qa").checked).toBe(false);
    expect(screen.getByTestId("project-mandatory").textContent).toContain(
      "delivery_approval",
    );
    // Testing runs no agent, so it has no model to choose.
    expect(
      within(screen.getByTestId("project-role-testing")).queryByRole(
        "combobox",
      ),
    ).toBeNull();

    fireEvent.click(checkbox("review"));
    await waitFor(() => expect(saved).toHaveLength(1));
    expect(saved[0]).not.toContain("deliverable: review");
    await waitFor(() => expect(checkbox("review").checked).toBe(false));
  });

  it("keeps the previous workflow and shows why kernd refused @AC-5", async () => {
    render(true);
    await screen.findByTestId("project-role-review");
    fireEvent.click(checkbox("review"));
    expect(
      await screen.findByText("falta la aprobación de la entrega"),
    ).toBeTruthy();
    expect(checkbox("review").checked).toBe(true);
  });

  it("turns each configurable role off and on again @AC-5", () => {
    const base = parseWorkflowYaml(completo);
    expect(base).not.toBeNull();
    if (base === null) {
      return;
    }
    for (const role of SIMPLE_ROLES.filter((item) => item !== "developers")) {
      const flipped = toggleRole(base, role, !roleEnabled(base, role), [base]);
      const next = parseWorkflowYaml(flipped ?? "");
      expect(next !== null && roleEnabled(next, role), role).toBe(
        !roleEnabled(base, role),
      );
    }
  });
});
