import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { WorkspaceDetail, WorkspaceUpdateParams } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { setKerndClientForTests } from "../kernd-connection";
import { createFakeKerndClient } from "../testing/fake-kernd";
import {
  renderShellWithFakeKernd,
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const WORKSPACE_ALPHA: WorkspaceDetail = {
  id: "ws-alpha",
  name: "Alpha",
  rootPath: "/projects/alpha",
  agentIdleTimeoutSeconds: 600,
  repositories: [
    {
      id: "repo-api",
      workspaceId: "ws-alpha",
      name: "api",
      path: "/projects/alpha/api",
      stack: "rust",
      packageManager: "cargo",
      commands: { lint: "cargo clippy", test: "cargo test" },
      port: 8080,
      envFiles: [".env"],
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: "2026-01-01T00:00:00Z",
    },
    {
      id: "repo-web",
      workspaceId: "ws-alpha",
      name: "web",
      path: "/projects/alpha/web",
      stack: "node",
      packageManager: "pnpm",
      commands: { lint: "pnpm lint", test: "pnpm test" },
      port: 3000,
      envFiles: [],
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: "2026-01-01T00:00:00Z",
    },
  ],
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

const WORKSPACE_BETA: WorkspaceDetail = {
  id: "ws-beta",
  name: "Beta",
  rootPath: "/projects/beta",
  agentIdleTimeoutSeconds: 600,
  repositories: [],
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

describe("WorkspaceSettingsView and workspace switching @AC-3", () => {
  it("saves a silence limit above 120 s and keeps the previous one otherwise", async () => {
    const { fake } = renderShellWithFakeKernd({
      workspaces: [WORKSPACE_ALPHA],
    });
    fireEvent.click(
      await within(screen.getByTestId("sidebar")).findByRole("button", {
        name: "Ajustes del workspace",
      }),
    );
    const input = (await screen.findByLabelText(
      "Tiempo máximo sin actividad del agente (segundos)",
    )) as HTMLInputElement;
    // The form fills from the loaded workspace right after it first renders.
    await waitFor(() => {
      expect(input.value).toBe("600");
    });
    const updates = () =>
      fake.requests.filter((req) => req.method === "workspace.update");

    fireEvent.change(input, { target: { value: "120" } });
    const save = await screen.findByRole("button", {
      name: "Guardar cambios",
    });
    fireEvent.click(save);
    expect((await screen.findByRole("alert")).textContent).toContain(
      "mayor que 120",
    );
    expect(updates()).toHaveLength(0);

    fireEvent.change(input, { target: { value: "900" } });
    fireEvent.click(save);
    await waitFor(() => {
      expect(updates()[0]?.params).toEqual({
        id: "ws-alpha",
        agentIdleTimeoutSeconds: 900,
      });
    });
  });

  it("persists edited repo command via workspace.update, shows toast, and reloads updated value @AC-3", async () => {
    const { fake, view } = renderShellWithFakeKernd({
      workspaces: [WORKSPACE_ALPHA],
    });

    const sidebar = screen.getByTestId("sidebar");
    const settingsBtn = await within(sidebar).findByRole("button", {
      name: "Ajustes del workspace",
    });
    fireEvent.click(settingsBtn);

    fireEvent.click(
      within(
        await screen.findByRole("navigation", { name: "Secciones de ajustes" }),
      ).getByRole("button", { name: "Repositorios" }),
    );
    const webCard = await screen.findByTestId("repo-card-web");
    const lintInput = within(webCard).getByLabelText("Lint (lint)");
    fireEvent.change(lintInput, { target: { value: "pnpm biome check ." } });

    fireEvent.click(screen.getByRole("button", { name: "Guardar cambios" }));

    await waitFor(() => {
      const updateCall = fake.requests.find(
        (req) => req.method === "workspace.update",
      );
      expect(updateCall).toBeDefined();
      const params = updateCall?.params as WorkspaceUpdateParams;
      expect(params.id).toBe("ws-alpha");
      expect(params.repositories).toHaveLength(1);
      expect(params.repositories?.[0]?.id).toBe("repo-web");
      expect(params.repositories?.[0]?.commands?.lint).toBe(
        "pnpm biome check .",
      );
    });

    await waitFor(() => {
      const toast = screen.getByRole("status");
      expect(toast.textContent).toContain("Cambios del workspace guardados.");
    });

    // Remount and reopen settings -> fresh workspace.get returns saved value
    view.unmount();
    renderWithProviders(<App />);

    const remountedSidebar = screen.getByTestId("sidebar");
    fireEvent.click(
      await within(remountedSidebar).findByRole("button", {
        name: "Ajustes del workspace",
      }),
    );

    fireEvent.click(
      within(
        await screen.findByRole("navigation", { name: "Secciones de ajustes" }),
      ).getByRole("button", { name: "Repositorios" }),
    );
    const reloadedWebCard = await screen.findByTestId("repo-card-web");
    const reloadedLint = within(reloadedWebCard).getByLabelText(
      "Lint (lint)",
    ) as HTMLInputElement;
    expect(reloadedLint.value).toBe("pnpm biome check .");
  });

  it("switches active workspace, persists selection, and falls back to first if removed", async () => {
    const { view } = renderShellWithFakeKernd({
      workspaces: [WORKSPACE_ALPHA, WORKSPACE_BETA],
    });

    const sidebar = screen.getByTestId("sidebar");
    const switcher = await within(sidebar).findByRole("button", {
      name: "Cambiar de workspace: Alpha",
    });
    fireEvent.keyDown(switcher, { key: "Enter" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Beta" }));

    await waitFor(() => {
      expect(
        within(sidebar).getByRole("button", {
          name: "Cambiar de workspace: Beta",
        }),
      ).toBeTruthy();
    });

    // Remount with both workspaces -> Beta remains active
    view.unmount();
    const secondMount = renderWithProviders(<App />);
    expect(
      await screen.findByRole("button", {
        name: "Cambiar de workspace: Beta",
      }),
    ).toBeTruthy();
    secondMount.unmount();

    // Remount when Beta no longer exists -> falls back to Alpha
    const withoutBeta = createFakeKerndClient({
      workspaces: [WORKSPACE_ALPHA],
    });
    setKerndClientForTests(withoutBeta);
    renderWithProviders(<App />);

    expect(
      await screen.findByRole("button", {
        name: "Cambiar de workspace: Alpha",
      }),
    ).toBeTruthy();
  });
});
