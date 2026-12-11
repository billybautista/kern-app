import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { KernApi } from "../../../shared/kern-api";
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

function setMacPlatform(): void {
  const api: KernApi = {
    platform: "darwin",
    versions: {
      electron: "39.0.0",
      chrome: "130.0.0",
      node: "22.0.0",
      app: "0.0.0",
    },
    kernd: {
      getConnection: async () => null,
      onStatus: () => () => {},
    },
    dialog: {
      pickFolder: async () => null,
    },
  };
  Object.defineProperty(window, "kern", {
    configurable: true,
    enumerable: true,
    value: api,
    writable: true,
  });
}

describe("CommandPalette and Shortcuts @AC-2", () => {
  it("opens with Mod+K, filters commands, executes theme switch, and closes @AC-2", async () => {
    setMacPlatform();
    renderShellWithFakeKernd();

    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");

    fireEvent.keyDown(window, { key: "k", code: "KeyK", metaKey: true });

    const search = await screen.findByRole("textbox", {
      name: "Buscar comandos",
    });
    await waitFor(() => {
      expect(document.activeElement).toBe(search);
    });

    fireEvent.change(search, { target: { value: "tema claro" } });

    const options = screen.getAllByRole("option");
    expect(options.length).toBe(1);
    expect(options[0]?.textContent).toContain("Usar tema claro");

    fireEvent.keyDown(search, { key: "Enter" });

    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
      expect(
        screen.queryByRole("textbox", { name: "Buscar comandos" }),
      ).toBeNull();
    });
  });

  it("rebinds a shortcut, persists across remounts, and rejects conflicting shortcuts @AC-2", async () => {
    setMacPlatform();
    setRightPanelOpen(true);
    const { view } = renderShellWithFakeKernd({
      workspaces: [
        {
          id: "ws-1",
          name: "Proyecto Norte",
          rootPath: "/projects/norte",
          agentIdleTimeoutSeconds: 600,
          repositories: [],
          createdAt: "2026-01-01T00:00:00Z",
          updatedAt: "2026-01-01T00:00:00Z",
        },
      ],
    });

    expect(screen.getByTestId("right-panel")).toBeTruthy();

    fireEvent.click(
      await screen.findByRole("button", { name: "Ajustes del workspace" }),
    );
    fireEvent.click(
      within(
        await screen.findByRole("navigation", { name: "Secciones de ajustes" }),
      ).getByRole("button", { name: "Apariencia" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Atajos de teclado" }),
    );
    await screen.findByRole("dialog");

    // Attempt conflicting shortcut (Mod+K is used by palette.open)
    const changeRightPanelBtn = screen.getByRole("button", {
      name: "Cambiar: Mostrar u ocultar panel derecho",
    });
    fireEvent.click(changeRightPanelBtn);
    fireEvent.keyDown(window, { key: "k", code: "KeyK", metaKey: true });

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Abrir paleta de comandos");

    // Rebind to Mod+Shift+L
    fireEvent.click(
      screen.getByRole("button", {
        name: "Cambiar: Mostrar u ocultar panel derecho",
      }),
    );
    fireEvent.keyDown(window, {
      key: "l",
      code: "KeyL",
      metaKey: true,
      shiftKey: true,
    });

    await waitFor(() => {
      expect(screen.queryByRole("alert")).toBeNull();
    });

    fireEvent.click(screen.getByRole("button", { name: "Cerrar" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    // Old shortcut no longer toggles right panel
    fireEvent.keyDown(window, {
      key: "\\",
      code: "Backslash",
      metaKey: true,
    });
    expect(screen.getByTestId("right-panel")).toBeTruthy();

    // New shortcut toggles right panel closed
    fireEvent.keyDown(window, {
      key: "l",
      code: "KeyL",
      metaKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(screen.queryByTestId("right-panel")).toBeNull();
    });

    // Unmount and remount: rebound shortcut still works (reopens right panel)
    view.unmount();
    renderWithProviders(<App />);
    expect(screen.queryByTestId("right-panel")).toBeNull();

    fireEvent.keyDown(window, {
      key: "l",
      code: "KeyL",
      metaKey: true,
      shiftKey: true,
    });
    await waitFor(() => {
      expect(screen.getByTestId("right-panel")).toBeTruthy();
    });
  });
});
