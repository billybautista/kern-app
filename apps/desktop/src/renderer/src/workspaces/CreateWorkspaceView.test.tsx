import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { ErrorCode } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import {
  renderShellWithFakeKernd,
  resetRendererTestState,
} from "../testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

async function createWorkspace(name: string): Promise<void> {
  fireEvent.click(
    await screen.findByRole("button", { name: "Crear workspace" }),
  );
  fireEvent.change(await screen.findByLabelText("Nombre del workspace"), {
    target: { value: name },
  });
  fireEvent.click(screen.getByRole("button", { name: "Crear workspace" }));
}

describe("CreateWorkspaceView @AC-3", () => {
  it("creates a workspace with only a name @AC-3", async () => {
    const { fake } = renderShellWithFakeKernd();
    await createWorkspace("  Trabajo ");

    await waitFor(() => {
      const call = fake.requests.find(
        (req) => req.method === "workspace.create",
      );
      expect(call?.params).toEqual({ name: "Trabajo" });
    });
    const sidebar = screen.getByTestId("sidebar");
    await within(sidebar).findByRole("button", { name: /Trabajo/ });
    await within(sidebar).findByTestId("sidebar-first-project");
  });

  it("shows why kernd refused it without creating anything @AC-3", async () => {
    const { fake } = renderShellWithFakeKernd({
      createError: ErrorCode.AlreadyExists,
    });
    await createWorkspace("Trabajo");

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Ya existe un workspace");
    expect(fake.getWorkspacesSnapshot().length).toBe(0);
  });
});
