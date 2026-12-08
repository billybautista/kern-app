import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { setKerndClientForTests } from "../kernd-connection";
import { setLocale } from "../state/locale-store";
import { createFakeKerndClient } from "../testing/fake-kernd";
import {
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { QueueLimitsSection } from "./QueueLimitsSection";

afterEach(() => {
  cleanup();
  setLocale("es");
  resetRendererTestState();
});

describe("queue limits settings", () => {
  it("shows the current and recommended values, applies a change and goes back to the recommendation", async () => {
    const fake = createFakeKerndClient();
    setKerndClientForTests(fake);
    renderWithProviders(<QueueLimitsSection />);

    expect(
      (await screen.findByTestId("queue-limits-recommended")).textContent,
    ).toBe("Recomendado para este equipo: 4 agentes y 2 trabajos pesados.");
    expect(screen.getByText(/usa más RAM/)).toBeTruthy();
    expect(screen.getByText(/todos los workspaces/)).toBeTruthy();
    expect(screen.queryByTestId("queue-limits-reset")).toBeNull();
    expect(
      screen.getByRole("combobox", { name: "Agentes a la vez" }).textContent,
    ).toContain("4");

    fireEvent.click(screen.getByRole("combobox", { name: "Agentes a la vez" }));
    fireEvent.click(await screen.findByRole("option", { name: "6" }));
    await waitFor(() => {
      expect(
        screen.getByRole("combobox", { name: "Agentes a la vez" }).textContent,
      ).toContain("6");
    });
    const set = fake.requests.find(
      (request) => request.method === "settings.queue_limits.set",
    );
    expect(set?.params).toEqual({ agents: 6 });

    fireEvent.click(await screen.findByTestId("queue-limits-reset"));
    await waitFor(() => {
      expect(
        screen.getByRole("combobox", { name: "Agentes a la vez" }).textContent,
      ).toContain("4");
    });
    expect(
      fake.requests.filter(
        (request) => request.method === "settings.queue_limits.set",
      )[1]?.params,
    ).toEqual({ reset: true });
    expect(screen.queryByTestId("queue-limits-reset")).toBeNull();
  });

  it("limits the choices to the maximum of the machine", async () => {
    const fake = createFakeKerndClient();
    setKerndClientForTests(fake);
    renderWithProviders(<QueueLimitsSection />);
    fireEvent.click(
      await screen.findByRole("combobox", {
        name: "Trabajos pesados a la vez",
      }),
    );
    expect(await screen.findAllByRole("option")).toHaveLength(4);
  });

  it("says so when the limits cannot be read", async () => {
    const fake = createFakeKerndClient();
    fake.setMethodError("settings.queue_limits.get", new Error("down"));
    setKerndClientForTests(fake);
    renderWithProviders(<QueueLimitsSection />);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "No se pudieron leer o guardar",
    );
  });
});
