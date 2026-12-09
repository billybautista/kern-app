import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { setRightPanelOpen } from "../state/layout-store";
import {
  renderShellWithFakeKernd,
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const WORKSPACE = {
  id: "ws-1",
  name: "Proyecto Norte",
  rootPath: "/projects/norte",
  agentIdleTimeoutSeconds: 600,
  repositories: [],
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

describe("Shell layout, theme, and right panel @AC-2", () => {
  it("persists right panel width across remounts and sanitizes invalid stored values @AC-2", async () => {
    setRightPanelOpen(true);
    const { view } = renderShellWithFakeKernd();

    const separator = screen.getByRole("separator", {
      name: "Redimensionar panel derecho",
    });
    expect(separator.getAttribute("aria-valuenow")).toBe("360");

    fireEvent.pointerDown(separator, {
      button: 0,
      clientX: 600,
      pointerId: 1,
    });
    fireEvent.pointerMove(separator, { clientX: 520, pointerId: 1 });
    fireEvent.pointerUp(separator, { clientX: 520, pointerId: 1 });

    expect(separator.getAttribute("aria-valuenow")).toBe("440");

    view.unmount();

    const remounted = renderWithProviders(<App />);
    const remountedSeparator = screen.getByRole("separator", {
      name: "Redimensionar panel derecho",
    });
    expect(remountedSeparator.getAttribute("aria-valuenow")).toBe("440");
    remounted.unmount();

    // Invalid value falls back to default (360)
    window.localStorage.setItem("kern.rightPanel.width", JSON.stringify("bad"));
    const invalidMount = renderWithProviders(<App />);
    expect(
      screen
        .getByRole("separator", { name: "Redimensionar panel derecho" })
        .getAttribute("aria-valuenow"),
    ).toBe("360");
    invalidMount.unmount();

    // Out-of-range value clamps to max (1100)
    window.localStorage.setItem("kern.rightPanel.width", JSON.stringify(9999));
    renderWithProviders(<App />);
    expect(
      screen
        .getByRole("separator", { name: "Redimensionar panel derecho" })
        .getAttribute("aria-valuenow"),
    ).toBe("1100");
  });

  it("changes theme without reload and persists preference across remounts @AC-2", async () => {
    const { view } = renderShellWithFakeKernd({ workspaces: [WORKSPACE] });

    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");

    fireEvent.click(
      await screen.findByRole("button", { name: "Ajustes del workspace" }),
    );
    const themeSelect = await screen.findByRole("combobox", { name: "Tema" });
    themeSelect.focus();
    fireEvent.keyDown(themeSelect, { key: "ArrowDown" });

    await screen.findByRole("listbox");
    const darkOption = screen.getByRole("option", { name: "Oscuro" });
    const lightOption = screen.getByRole("option", { name: "Claro" });
    await waitFor(() => {
      expect(document.activeElement).toBe(darkOption);
    });
    fireEvent.keyDown(darkOption, { key: "ArrowDown" });
    await waitFor(() => {
      expect(document.activeElement).toBe(lightOption);
    });
    fireEvent.keyDown(lightOption, { key: "Enter" });

    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });

    view.unmount();
    document.documentElement.removeAttribute("data-theme");

    renderWithProviders(<App />);
    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });
  });

  it("updates breadcrumb for active workspace and settings view", async () => {
    renderShellWithFakeKernd({
      workspaces: [WORKSPACE],
    });

    const nav = screen.getByRole("navigation", {
      name: "Ruta de navegación",
    });

    await waitFor(() => {
      expect(nav.textContent).toContain("Proyecto Norte");
      expect(nav.textContent).toContain("Inicio");
    });

    const sidebar = screen.getByTestId("sidebar");
    fireEvent.click(
      within(sidebar).getByRole("button", { name: "Ajustes del workspace" }),
    );

    await waitFor(() => {
      expect(nav.textContent).toContain("Proyecto Norte");
      expect(nav.textContent).toContain("Ajustes");
    });
  });
});
