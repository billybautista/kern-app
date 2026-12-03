import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { ErrorCode, type WorkspaceCreateParams } from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import {
  renderShellWithFakeKernd,
  resetRendererTestState,
} from "../testing/render-app";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

describe("CreateWorkspaceView @AC-3", () => {
  it("creates a workspace from a fixtures folder with edited command and port persisted in kernd @AC-3", async () => {
    const fixturesPath = "/fixtures/acme-suite";
    const { fake } = renderShellWithFakeKernd({
      detectedByPath: {
        [fixturesPath]: [
          {
            name: "api",
            path: `${fixturesPath}/api`,
            stack: "rust",
            packageManager: "cargo",
            commands: {
              test: "cargo test",
              lint: "cargo clippy",
            },
            port: 8080,
            envFiles: [".env"],
          },
          {
            name: "web",
            path: `${fixturesPath}/web`,
            stack: "node",
            packageManager: "pnpm",
            commands: {
              install: "pnpm install",
              lint: "pnpm lint",
              test: "pnpm test",
              build: "pnpm build",
            },
            port: 3000,
            envFiles: [".env.local"],
          },
        ],
      },
    });

    const createButton = await screen.findByRole("button", {
      name: "Crear workspace",
    });
    fireEvent.click(createButton);

    fireEvent.click(
      await screen.findByRole("button", { name: "Elegir carpeta" }),
    );

    const pathInput = await screen.findByLabelText("Ruta absoluta");
    fireEvent.change(pathInput, { target: { value: fixturesPath } });
    fireEvent.click(screen.getByRole("button", { name: "Usar carpeta" }));

    const webCard = await screen.findByTestId("repo-card-web");
    const testInput = within(webCard).getByLabelText("Tests (test)");
    fireEvent.change(testInput, { target: { value: "pnpm vitest run" } });

    const portInput = within(webCard).getByLabelText("Puerto");
    fireEvent.change(portInput, { target: { value: "5174" } });

    fireEvent.click(screen.getByRole("button", { name: "Guardar workspace" }));

    await waitFor(() => {
      const createCall = fake.requests.find(
        (req) => req.method === "workspace.create",
      );
      expect(createCall).toBeDefined();
      const params = createCall?.params as WorkspaceCreateParams;
      expect(params.name).toBe("acme-suite");
      expect(params.rootPath).toBe(fixturesPath);
      const webRepo = params.repositories?.find((r) => r.name === "web");
      expect(webRepo?.commands?.test).toBe("pnpm vitest run");
      expect(webRepo?.port).toBe(5174);
    });

    const createdWorkspaces = fake.getWorkspacesSnapshot();
    expect(createdWorkspaces.length).toBe(1);
    const createdId = createdWorkspaces[0]?.id ?? "";

    const fetched = await fake.request("workspace.get", { id: createdId });
    const persistedWeb = fetched.repositories.find((r) => r.name === "web");
    expect(persistedWeb?.commands.test).toBe("pnpm vitest run");
    expect(persistedWeb?.port).toBe(5174);

    const sidebar = screen.getByTestId("sidebar");
    await waitFor(() => {
      const wsButton = within(sidebar).getByRole("button", {
        name: /acme-suite/,
      });
      expect(wsButton.getAttribute("aria-current")).toBe("page");
    });
  });

  it("shows i18n error messages for InvalidPath and AlreadyExists without creating anything @AC-3", async () => {
    const { fake } = renderShellWithFakeKernd({
      detectedByPath: {
        "/fixtures/existing": [
          {
            name: "app",
            path: "/fixtures/existing/app",
            stack: "node",
            commands: { test: "pnpm test" },
            port: null,
            envFiles: [],
          },
        ],
      },
      detectErrors: {
        "/fixtures/invalid": ErrorCode.InvalidPath,
      },
      createError: ErrorCode.AlreadyExists,
    });

    fireEvent.click(
      await screen.findByRole("button", { name: "Crear workspace" }),
    );

    // 1. Invalid path
    fireEvent.click(
      await screen.findByRole("button", { name: "Elegir carpeta" }),
    );
    fireEvent.change(await screen.findByLabelText("Ruta absoluta"), {
      target: { value: "/fixtures/invalid" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Usar carpeta" }));

    const invalidAlert = await screen.findByRole("alert");
    expect(invalidAlert.textContent).toContain(
      "La carpeta elegida no existe o no es una ruta válida.",
    );

    // 2. AlreadyExists on create
    fireEvent.click(screen.getByRole("button", { name: "Elegir carpeta" }));
    fireEvent.change(await screen.findByLabelText("Ruta absoluta"), {
      target: { value: "/fixtures/existing" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Usar carpeta" }));

    await screen.findByTestId("repo-card-app");
    fireEvent.click(screen.getByRole("button", { name: "Guardar workspace" }));

    const existsAlert = await screen.findByRole("alert");
    expect(existsAlert.textContent).toContain(
      "Ya existe un workspace con esos datos o esa carpeta.",
    );
    expect(fake.getWorkspacesSnapshot().length).toBe(0);
  });
});
