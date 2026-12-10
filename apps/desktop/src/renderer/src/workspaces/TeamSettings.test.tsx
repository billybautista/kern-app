import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { setLocale } from "../state/locale-store";
import { createFakeKerndClient, makeProvider } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { TeamSettings } from "./TeamSettings";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

describe("team settings", () => {
  it("shows one agent per role and adds a dev with a specialty", async () => {
    const fake = createFakeKerndClient({
      providers: [makeProvider({ id: "claude", name: "Claude Code" })],
    });
    setKerndClientForTests(fake);
    renderWithProviders(<TeamSettings workspaceId="ws-1" />);

    const devs = await screen.findByTestId("team-role-dev");
    expect(within(devs).getAllByTestId("team-agent")).toHaveLength(1);
    expect(within(devs).getByText(/él mismo revisa sus tasks/)).toBeTruthy();
    // The last agent of a role cannot be removed.
    const remove = within(devs).getByRole("button", { name: /Quitar Dev/ });
    expect((remove as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(within(devs).getByRole("button", { name: "Agregar dev" }));
    const added = within(devs).getAllByTestId("team-agent")[1];
    if (added === undefined) {
      throw new Error("no new agent");
    }
    fireEvent.change(within(added).getByLabelText("Nombre"), {
      target: { value: "Ana" },
    });
    fireEvent.change(within(added).getByLabelText("Especialidad"), {
      target: { value: "frontend" },
    });
    fireEvent.click(within(added).getByRole("button", { name: "Guardar" }));

    await waitFor(() => {
      expect(within(devs).getAllByTestId("team-agent")).toHaveLength(2);
    });
    const saved = fake.requests.find(
      (request) => request.method === "team.save_agent",
    );
    expect(saved?.params).toMatchObject({
      workspaceId: "ws-1",
      name: "Ana",
      role: "dev",
      specialty: "frontend",
      modelChain: [{ providerId: "claude" }],
    });
    expect(within(devs).queryByText(/él mismo revisa sus tasks/)).toBeNull();
  });
});
