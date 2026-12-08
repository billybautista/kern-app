import {
  cleanup,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { ConnectionLostError, RpcRequestError } from "client";
import {
  type Brief,
  type BriefVersion,
  ErrorCode,
  type FeatureDetail,
  type HumanTaskItem,
  type WorkspaceDetail,
} from "protocol-ts";
import { afterEach, describe, expect, it } from "vitest";
import { FeatureFocusView } from "../features/FeatureFocusView";
import { workflowExecutionStarted } from "../features/WorkflowEditor";
import { setKerndClientForTests } from "../kernd-connection";
import {
  createFakeKerndClient,
  type FakeKerndClient,
  makeProvider,
} from "../testing/fake-kernd";
import {
  renderShellWithFakeKernd,
  renderWithProviders,
  resetRendererTestState,
} from "../testing/render-app";
import { PASTE_TEXT_LIMIT_BYTES } from "./attachments";

afterEach(() => {
  cleanup();
  resetRendererTestState();
});

const NOW = "2026-01-01T00:00:00.000Z";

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

function workspace(names: readonly string[]): WorkspaceDetail {
  return {
    id: "ws-1",
    name: "Proyecto Demo",
    rootPath: "/tmp/demo",
    repositories: names.map((name, index) => ({
      id: `repo-${index + 1}`,
      workspaceId: "ws-1",
      name,
      path: `/tmp/${name}`,
      stack: "node" as const,
      packageManager: "pnpm" as const,
      commands: {},
      port: null,
      envFiles: [],
      createdAt: NOW,
      updatedAt: NOW,
    })),
    createdAt: NOW,
    updatedAt: NOW,
  };
}

function brief(overrides: Partial<Brief> = {}): Brief {
  return {
    affectedRepos: [
      {
        repo: "app",
        reason: "Contiene el renderer",
        changes: ["Composer.tsx"],
      },
      { repo: "web", reason: "Comparte el cliente", changes: ["client.ts"] },
    ],
    summary: "El usuario crea una feature desde Builder.",
    useCases: [
      {
        title: "Crear feature",
        description: "El usuario envía el composer.",
        edgeCase: false,
      },
      {
        title: "Conexión caída",
        description: "No se reintenta la creación.",
        edgeCase: true,
      },
    ],
    acceptanceCriteria: [
      {
        id: "AC-1",
        statement: "Enviar crea una sola feature.",
        verification: "unit",
      },
    ],
    questions: [],
    suggestedTemplate: "investigar",
    ...overrides,
  };
}

function version(number: number, body: Brief = brief()): BriefVersion {
  return {
    version: number,
    brief: body,
    createdAt: NOW,
    approvedAt: null,
  };
}

function detail(overrides: Partial<FeatureDetail> = {}): FeatureDetail {
  return {
    id: "feat-1",
    workspaceId: "ws-1",
    readableId: "F-1",
    title: "Buscador",
    status: "running",
    currentStep: "setter",
    createdAt: NOW,
    updatedAt: NOW,
    description: "Detalle",
    attachments: [],
    workflow: null,
    steps: [],
    worktrees: [],
    deliveries: [],
    durations: { executionMs: 0, elapsedMs: 0, totalMs: 0 },
    briefVersion: 1,
    briefApprovedVersion: null,
    ...overrides,
  };
}

function questionTask(): HumanTaskItem {
  return {
    id: "task-q",
    featureId: "feat-1",
    step: "brief_questions",
    kind: "question",
    title: "Pregunta",
    instructionsMd: "Respondé",
    options: [],
    expectedResponse: "text",
    status: "pending",
    createdAt: NOW,
  };
}

function requests(fake: FakeKerndClient, method: string) {
  return fake.requests.filter((request) => request.method === method);
}

function expectDisabled(element: HTMLElement, disabled: boolean): void {
  expect((element as HTMLButtonElement).disabled).toBe(disabled);
}

function renderChat(names: readonly string[] = ["sample-repo"]) {
  return renderShellWithFakeKernd({
    providers: [
      makeProvider({
        id: "codex",
        name: "Codex",
        models: [{ id: "gpt-fast", name: "GPT Fast", isDefault: true }],
      }),
    ],
    workspaces: [workspace(names)],
  });
}

async function openBuilder(): Promise<HTMLElement> {
  fireEvent.click(await screen.findByTestId("sidebar-new-chat"));
  const chat = await screen.findByTestId("composer-chat-textarea");
  const chatTab = screen.getByRole("tab", { name: "Chat" });
  chatTab.focus();
  fireEvent.keyDown(chatTab, { key: "ArrowRight" });
  await screen.findByRole("textbox", { name: "Nombre de la feature" });
  return chat;
}

function renderFeature(
  fakeSetup: (fake: FakeKerndClient) => void,
  names: readonly string[] = ["app", "web"],
) {
  const fake = createFakeKerndClient({
    providers: [
      makeProvider({
        id: "claude",
        name: "Claude",
        models: [{ id: "sonnet", name: "Sonnet", isDefault: true }],
      }),
      makeProvider({
        id: "codex",
        name: "Codex",
        models: [{ id: "gpt-fast", name: "GPT Fast", isDefault: true }],
      }),
    ],
    workspaces: [workspace(names)],
  });
  setKerndClientForTests(fake);
  fakeSetup(fake);
  renderWithProviders(<FeatureFocusView featureId="feat-1" />);
  return fake;
}

describe("builder composer", () => {
  it("creates one feature with text and path attachments and opens the Setter @AC-1", async () => {
    const { fake } = renderChat();
    fireEvent.click(await screen.findByTestId("sidebar-new-chat"));
    const chat = (await screen.findByTestId(
      "composer-chat-textarea",
    )) as HTMLTextAreaElement;
    fireEvent.change(chat, { target: { value: "Borrador de chat" } });
    const chatTab = screen.getByRole("tab", { name: "Chat" });
    chatTab.focus();
    fireEvent.keyDown(chatTab, { key: "ArrowRight" });
    await screen.findByRole("textbox", { name: "Nombre de la feature" });
    screen.getByRole("tab", { name: "Builder" }).focus();
    fireEvent.keyDown(screen.getByRole("tab", { name: "Builder" }), {
      key: "ArrowLeft",
    });
    expect(
      (
        (await screen.findByTestId(
          "composer-chat-textarea",
        )) as HTMLTextAreaElement
      ).value,
    ).toBe("Borrador de chat");
    screen.getByRole("tab", { name: "Chat" }).focus();
    fireEvent.keyDown(screen.getByRole("tab", { name: "Chat" }), {
      key: "ArrowRight",
    });

    const title = await screen.findByRole("textbox", {
      name: "Nombre de la feature",
    });
    const description = screen.getByTestId(
      "composer-builder-description",
    ) as HTMLTextAreaElement;
    fireEvent.change(title, { target: { value: "Buscador" } });

    const oversized = `${"á".repeat(PASTE_TEXT_LIMIT_BYTES / 2)}á`;
    const largeEvent = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(largeEvent, "clipboardData", {
      value: { getData: () => oversized, files: [] },
    });
    description.dispatchEvent(largeEvent);
    expect(largeEvent.defaultPrevented).toBe(true);
    expect(await screen.findByTestId("composer-attachment")).toBeTruthy();

    fireEvent.change(description, { target: { value: "@src/lib.ts" } });
    fireEvent.keyDown(description, { key: "Enter" });
    expect(screen.getAllByTestId("composer-attachment")).toHaveLength(2);

    fireEvent.change(description, { target: { value: "/paleta" } });
    expect(
      screen.getByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeTruthy();
    fireEvent.keyDown(description, { key: "Escape" });
    expect(
      screen.queryByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeNull();

    fireEvent.change(description, {
      target: { value: "Detalle de la feature" },
    });
    fireEvent.click(screen.getByTestId("composer-builder-submit"));

    await waitFor(() => {
      expect(requests(fake, "feature.create")).toHaveLength(1);
    });
    expect(requests(fake, "feature.create")[0]?.params).toEqual({
      workspaceId: "ws-1",
      title: "Buscador",
      description: "Detalle de la feature",
      attachments: [
        {
          kind: "file",
          name: "pegado-1.txt",
          location: oversized,
        },
        {
          kind: "file",
          name: "src/lib.ts",
          location: "src/lib.ts",
        },
      ],
    });
    expect(requests(fake, "chat.create")).toHaveLength(0);
    expect(
      (await screen.findByTestId("feature-focus")).getAttribute(
        "data-feature-id",
      ),
    ).toBe("feat-1");
    expect(screen.getByRole("heading", { name: "Buscador" })).toBeTruthy();
  });

  it("keeps the builder draft when creation fails or the connection drops @AC-5", async () => {
    const { fake } = renderChat();
    await openBuilder();
    // The workspace home lists features on mount; only later calls matter here.
    const listCallsBefore = requests(fake, "feature.list").length;
    fireEvent.click(screen.getByTestId("composer-builder-submit"));
    expect(requests(fake, "feature.create")).toHaveLength(0);
    expect(screen.getByTestId("composer-builder-error").textContent).toContain(
      "nombre",
    );

    const title = screen.getByRole("textbox", { name: "Nombre de la feature" });
    const description = screen.getByTestId("composer-builder-description");
    fireEvent.change(title, { target: { value: "Buscador" } });
    fireEvent.change(description, { target: { value: "Detalle" } });
    fake.setMethodError(
      "feature.create",
      new RpcRequestError(ErrorCode.InvalidParams, "no"),
    );
    fireEvent.click(screen.getByTestId("composer-builder-submit"));
    await waitFor(() => {
      expect(
        screen.getByTestId("composer-builder-error").textContent,
      ).toContain("no son válidos");
    });
    expect((title as HTMLInputElement).value).toBe("Buscador");
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore);

    fake.seedFeature(
      detail({ id: "feat-existing", readableId: "F-9", title: "Buscador" }),
    );
    fake.setMethodError("feature.create", new ConnectionLostError());
    fireEvent.click(screen.getByTestId("composer-builder-submit"));
    const match = await screen.findByRole("button", {
      name: "Abrir F-9: Buscador",
    });
    expect(requests(fake, "feature.create")).toHaveLength(2);
    expect(screen.getByTestId("composer-builder-uncertain")).toBeTruthy();
    fireEvent.click(match);
    expect(
      (await screen.findByTestId("feature-focus")).getAttribute(
        "data-feature-id",
      ),
    ).toBe("feat-existing");
    expect(requests(fake, "feature.create")).toHaveLength(2);
  });

  it("does not send a second create while the first is in flight @AC-5", async () => {
    const { fake } = renderChat();
    await openBuilder();
    fireEvent.change(
      screen.getByRole("textbox", { name: "Nombre de la feature" }),
      {
        target: { value: "Buscador" },
      },
    );
    fireEvent.change(screen.getByTestId("composer-builder-description"), {
      target: { value: "Detalle" },
    });
    fake.holdMethod("feature.create");
    fireEvent.click(screen.getByTestId("composer-builder-submit"));
    fireEvent.click(screen.getByTestId("composer-builder-submit"));
    await waitFor(() => {
      expect(requests(fake, "feature.create")).toHaveLength(1);
    });
    fake.releaseMethod("feature.create");
    await screen.findByTestId("feature-focus");
    expect(requests(fake, "feature.create")).toHaveLength(1);
  });
});

describe("setter review", () => {
  it("shows the brief, answers, adjusts, diffs and approves the confirmed repos @AC-2 @AC-7", async () => {
    const withQuestion = brief({
      questions: [
        { id: "q1", question: "¿Alcanza un repo?", why: "Define el alcance." },
      ],
    });
    const fake = renderFeature((client) => {
      client.seedFeature(
        detail(),
        [version(1, withQuestion)],
        [questionTask()],
      );
      client.setTemplates([
        {
          id: "investigar",
          name: "Investigar",
          description: "Solo lectura",
          source: "builtin",
          yaml: INVESTIGAR,
        },
      ]);
      client.setRoleSettings("ws-1", {
        researcher: {
          providerId: "codex",
          modelId: "gpt-fast",
          permissions: "read",
        },
      });
    });

    expect(
      (await screen.findByTestId("setter-brief")).getAttribute(
        "data-brief-version",
      ),
    ).toBe("1");
    expect(screen.getByTestId("setter-brief").textContent).toContain(
      "Contiene el renderer",
    );
    expect(screen.getByText("Crear feature")).toBeTruthy();
    expect(screen.getByText("Conexión caída")).toBeTruthy();
    expect(screen.getByText("AC-1")).toBeTruthy();
    expectDisabled(screen.getByTestId("setter-ready"), true);

    fireEvent.change(
      screen.getByRole("textbox", { name: "¿Alcanza un repo?" }),
      {
        target: { value: "Sí, app y web" },
      },
    );
    fireEvent.click(screen.getByRole("button", { name: "Responder" }));
    await waitFor(() => {
      expect(requests(fake, "task.respond")[0]?.params).toMatchObject({
        id: "task-q",
        text: "q1: Sí, app y web",
      });
    });

    const revised = brief({
      summary: "El usuario revisa el brief antes de aprobar.",
      questions: [],
    });
    fake.appendBriefVersion("feat-1", version(2, revised));
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "brief_version",
      payload: version(2, revised),
    });
    fake.emit("task.resolved", {
      task: { ...questionTask(), status: "resolved", resolvedAt: NOW },
      featureStatus: "waiting_for_user",
      remainingPendingTasks: 0,
    });
    await waitFor(() => {
      expect(screen.getByTestId("setter-diff").textContent).toContain(
        "El usuario revisa el brief antes de aprobar.",
      );
    });

    fireEvent.click(screen.getByTestId("setter-version-1"));
    expectDisabled(screen.getByTestId("setter-ready"), true);
    fireEvent.click(screen.getByRole("button", { name: "Versión vigente" }));

    fireEvent.click(await screen.findByRole("checkbox", { name: "web" }));
    await waitFor(() => {
      expect(
        requests(fake, "feature.brief_message").at(-1)?.params,
      ).toMatchObject({
        featureId: "feat-1",
        text: "Selección de repositorios afectados: app",
      });
    });
    expect(screen.getByTestId("setter-brief").textContent).toContain(
      "pendiente de confirmar",
    );
    const narrowed = brief({
      summary: revised.summary,
      affectedRepos: [
        {
          repo: "app",
          reason: "Contiene el renderer",
          changes: ["Composer.tsx"],
        },
      ],
      questions: [],
    });
    fake.appendBriefVersion("feat-1", version(3, narrowed));
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "brief_version",
      payload: version(3, narrowed),
    });
    await waitFor(() => {
      expect(screen.queryByText("pendiente de confirmar")).toBeNull();
    });

    fireEvent.click(screen.getByRole("checkbox", { name: "app" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "al menos un repositorio",
    );
    expect(
      requests(fake, "feature.brief_message").filter((request) =>
        String((request.params as { text?: string }).text ?? "").endsWith(": "),
      ),
    ).toHaveLength(0);

    fireEvent.change(screen.getByTestId("setter-adjust-input"), {
      target: { value: "Acotá el resumen" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Ajustar" }));
    await waitFor(() => {
      expect(
        requests(fake, "feature.brief_message").at(-1)?.params,
      ).toMatchObject({
        text: "Acotá el resumen",
      });
    });
    const adjusted = {
      ...narrowed,
      summary: "Resumen acotado.",
    };
    fake.appendBriefVersion("feat-1", version(4, adjusted));
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "brief_version",
      payload: version(4, adjusted),
    });
    await waitFor(() => {
      expectDisabled(screen.getByTestId("setter-ready"), false);
    });
    fireEvent.click(screen.getByTestId("setter-ready"));
    expect(await screen.findByTestId("setter-approved")).toBeTruthy();
    expect(await screen.findByTestId("workflow-editor")).toBeTruthy();
    expect(requests(fake, "feature.brief_approve")[0]?.params).toEqual({
      featureId: "feat-1",
      version: 4,
    });
  });

  it("shows live deltas for this feature and reloads the persisted brief after reconnect @AC-6", async () => {
    const fake = renderFeature((client) => {
      client.seedFeature(detail({ briefVersion: null }), [], []);
    });
    expect((await screen.findByTestId("setter-stream")).textContent).toContain(
      "preparando el brief",
    );
    fake.emit("feature.event", {
      featureId: "feat-other",
      kind: "agent_event",
      payload: { type: "message_delta", text: "AJENO" },
    });
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "agent_event",
      payload: { type: "message_delta", text: "Hola " },
    });
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "agent_event",
      payload: { type: "message_delta", text: "brief" },
    });
    expect((await screen.findByTestId("setter-stream")).textContent).toContain(
      "Hola brief",
    );
    expect(screen.getByTestId("setter-stream").textContent).not.toContain(
      "AJENO",
    );

    const published = version(
      1,
      brief({
        questions: [
          {
            id: "q1",
            question: "¿Alcanza un repo?",
            why: "Define el alcance.",
          },
        ],
      }),
    );
    fake.seedFeature(detail(), [published], [questionTask()]);
    fake.setStatus("reconnecting");
    fake.setStatus("connected");
    expect(
      (await screen.findByTestId("setter-brief")).getAttribute(
        "data-brief-version",
      ),
    ).toBe("1");
    expect(screen.getByTestId("setter-stream").textContent).not.toContain(
      "Hola brief",
    );
    expect(
      screen.getByRole("textbox", { name: "¿Alcanza un repo?" }),
    ).toBeTruthy();
  });

  it("shows a repo mismatch and reloads when approval is stale @AC-7", async () => {
    const fake = renderFeature((client) => {
      client.seedFeature(
        detail(),
        [
          version(
            1,
            brief({
              questions: [],
              affectedRepos: brief().affectedRepos.slice(0, 1),
            }),
          ),
        ],
        [],
      );
    });
    await screen.findByTestId("setter-brief");
    fireEvent.click(await screen.findByRole("checkbox", { name: "web" }));
    await waitFor(() => {
      expect(requests(fake, "feature.brief_message")).toHaveLength(1);
    });
    const drifted = version(
      2,
      brief({
        questions: [],
        affectedRepos: [
          {
            repo: "app",
            reason: "Contiene el renderer",
            changes: ["Composer.tsx"],
          },
        ],
      }),
    );
    fake.appendBriefVersion("feat-1", drifted);
    fake.emit("feature.event", {
      featureId: "feat-1",
      kind: "brief_version",
      payload: drifted,
    });
    const mismatch = await screen.findByTestId("setter-repo-mismatch");
    expect(mismatch.textContent).toContain("app");
    expect(mismatch.textContent).toContain("web");
    expectDisabled(screen.getByTestId("setter-ready"), true);
    fireEvent.click(
      screen.getByRole("button", { name: "Revisé la diferencia" }),
    );
    await waitFor(() => {
      expectDisabled(screen.getByTestId("setter-ready"), false);
    });

    fake.holdMethod("feature.brief_approve");
    fireEvent.click(screen.getByTestId("setter-ready"));
    await waitFor(() => {
      expect(requests(fake, "feature.brief_approve")).toHaveLength(1);
    });
    const newer = version(
      3,
      brief({ questions: [], summary: "Versión vigente." }),
    );
    fake.appendBriefVersion("feat-1", newer);
    fake.releaseMethod("feature.brief_approve");
    expect((await screen.findByRole("alert")).textContent).toContain(
      "versión vigente",
    );
    expect(
      (await screen.findByTestId("setter-brief")).getAttribute(
        "data-brief-version",
      ),
    ).toBe("3");
  });
});

describe("workflow editor", () => {
  function editorFake(client: FakeKerndClient) {
    client.seedFeature(
      detail({
        status: "waiting_for_user",
        briefApprovedVersion: 1,
      }),
      [version(1, brief({ questions: [], suggestedTemplate: "investigar" }))],
      [],
    );
    client.setTemplates([
      {
        id: "investigar",
        name: "Investigar",
        description: "Solo lectura",
        source: "builtin",
        yaml: INVESTIGAR,
      },
    ]);
    client.setRoleSettings("ws-1", {
      researcher: {
        providerId: "codex",
        modelId: "gpt-fast",
        permissions: "write",
      },
    });
    client.setValidateHandler((yaml) => {
      if (yaml.includes("max_cycles: 0") || yaml.includes("Setter editado")) {
        return {
          valid: false,
          errors: [
            {
              code: "invalid",
              field: "steps",
              line: 1,
              column: 1,
              message: "ciclo inválido",
            },
          ],
        };
      }
      return {
        valid: true,
        errors: [],
        summary: { name: "Investigar", description: "Solo lectura", steps: [] },
      };
    });
  }

  async function openEditor(): Promise<FakeKerndClient> {
    const fake = renderFeature(editorFake, ["sample-repo"]);
    expect(await screen.findByTestId("workflow-steps")).toBeTruthy();
    return fake;
  }

  it("reorders steps, edits an agent and keeps guarantees locked @AC-3 @AC-8", async () => {
    await openEditor();
    const guarantees = screen.getByTestId("workflow-guarantees");
    expect(within(guarantees).queryByRole("textbox")).toBeNull();
    expect(within(guarantees).queryByRole("button")).toBeNull();
    expect(within(guarantees).queryByRole("checkbox")).toBeNull();
    expect(guarantees.textContent).toContain("Aislamiento en worktree");
    expectDisabled(screen.getByRole("button", { name: "Quitar setter" }), true);
    expectDisabled(
      screen.getByRole("checkbox", {
        name: "Aprobación activa brief_approval",
      }),
      true,
    );

    fireEvent.click(screen.getByRole("combobox", { name: "Agregar paso" }));
    fireEvent.click(await screen.findByRole("option", { name: "Kern checks" }));
    await waitFor(() => {
      const ids = screen
        .getAllByTestId("workflow-step")
        .map((step) => step.getAttribute("data-step-id"));
      expect(ids).toEqual(["setter", "brief_approval", "researcher", "checks"]);
    });
    fireEvent.click(screen.getByRole("button", { name: "Subir checks" }));
    await waitFor(() => {
      const ids = screen
        .getAllByTestId("workflow-step")
        .map((step) => step.getAttribute("data-step-id"));
      expect(ids).toEqual(["setter", "brief_approval", "checks", "researcher"]);
    });
    const checks = screen
      .getAllByTestId("workflow-step")
      .find((step) => step.getAttribute("data-step-id") === "checks");
    if (checks === undefined) {
      throw new Error("missing checks step");
    }
    checks.focus();
    fireEvent.keyDown(checks, { key: "ArrowDown" });
    await waitFor(() => {
      const ids = screen
        .getAllByTestId("workflow-step")
        .map((step) => step.getAttribute("data-step-id"));
      expect(ids).toEqual(["setter", "brief_approval", "researcher", "checks"]);
    });
    fireEvent.click(screen.getByRole("button", { name: "Quitar checks" }));

    const researcher = screen
      .getAllByTestId("workflow-step")
      .find((step) => step.getAttribute("data-step-id") === "researcher");
    if (researcher === undefined) {
      throw new Error("missing researcher step");
    }
    fireEvent.click(researcher);
    const panel = await screen.findByTestId("workflow-agent-panel");
    expect(
      within(panel).getByRole("combobox", { name: "IA" }).textContent,
    ).toContain("Codex");
    fireEvent.click(within(panel).getByRole("combobox", { name: "Modelo" }));
    expect(
      await screen.findByRole("option", { name: "GPT Fast" }),
    ).toBeTruthy();
    expect(screen.queryByRole("option", { name: "Sonnet" })).toBeNull();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expectDisabled(
      within(panel).getByRole("combobox", { name: "Permisos" }),
      true,
    );
    fireEvent.change(
      within(panel).getByRole("textbox", { name: "Responsabilidad" }),
      {
        target: { value: "Revisar el alcance." },
      },
    );
    fireEvent.click(
      within(panel).getByRole("button", { name: "Agregar regla" }),
    );
    expect(
      within(panel).getByRole("textbox", { name: "Regla 1" }),
    ).toBeTruthy();

    fireEvent.click(
      screen.getByRole("checkbox", { name: "Regla de fallo de researcher" }),
    );
    fireEvent.change(screen.getByRole("textbox", { name: "Ciclos máximos" }), {
      target: { value: "0" },
    });
    expect(
      (await screen.findByTestId("workflow-errors")).textContent,
    ).toContain("ciclo inválido");
    expectDisabled(screen.getByTestId("workflow-execute"), true);
  });

  it("ignores an older validation and keeps Ejecutar disabled @AC-8", async () => {
    const fake = renderFeature(
      (client) => {
        editorFake(client);
        client.holdMethod("workflow.validate");
      },
      ["sample-repo"],
    );
    await screen.findByTestId("workflow-steps");
    await waitFor(() => {
      expect(requests(fake, "workflow.validate")).toHaveLength(1);
    });
    fireEvent.change(screen.getByRole("textbox", { name: "Nombre" }), {
      target: { value: "Setter editado" },
    });
    await waitFor(() => {
      expect(requests(fake, "workflow.validate")).toHaveLength(2);
    });
    fake.releaseNext("workflow.validate");
    await new Promise((resolve) => setTimeout(resolve, 50));
    expectDisabled(screen.getByTestId("workflow-execute"), true);
    expect(screen.queryByTestId("workflow-errors")).toBeNull();
    fake.releaseMethod("workflow.validate");
    expect(
      (await screen.findByTestId("workflow-errors")).textContent,
    ).toContain("ciclo inválido");
    expectDisabled(screen.getByTestId("workflow-execute"), true);
  });

  it("applies then starts, and retries only the start until the draft changes @AC-3 @AC-8", async () => {
    const fake = renderFeature(
      (client) => {
        editorFake(client);
        client.setValidateHandler(() => ({
          valid: true,
          errors: [],
          summary: {
            name: "Investigar",
            description: "Solo lectura",
            steps: [],
          },
        }));
      },
      ["sample-repo"],
    );
    await screen.findByTestId("workflow-steps");
    await waitFor(() => {
      expectDisabled(screen.getByTestId("workflow-execute"), false);
    });
    fake.setMethodError(
      "feature.start",
      new RpcRequestError(ErrorCode.FeatureNotReady, "not yet"),
    );
    fireEvent.click(screen.getByTestId("workflow-execute"));
    expect(
      await screen.findByRole("button", { name: "Reintentar inicio" }),
    ).toBeTruthy();
    expect(requests(fake, "feature.apply_workflow")).toHaveLength(1);
    expect(screen.getByRole("alert").textContent).toContain("no está lista");
    const applied = requests(fake, "feature.apply_workflow")[0];
    if (applied === undefined) {
      throw new Error("missing apply_workflow request");
    }
    const appliedYaml = (applied.params as { yaml: string }).yaml;
    fireEvent.click(screen.getByRole("button", { name: "Reintentar inicio" }));
    expect(
      (await screen.findByTestId("workflow-started")).textContent,
    ).toContain("running");
    expect(requests(fake, "feature.apply_workflow")).toHaveLength(1);
    expect(requests(fake, "feature.start")).toHaveLength(2);
    expect(requests(fake, "feature.apply_workflow")[0]?.params).toMatchObject({
      featureId: "feat-1",
      yaml: appliedYaml,
    });
  });

  it("saves a template, rejects a bad name and keeps the previous file on collision @AC-4 @AC-9", async () => {
    const fake = renderFeature(
      (client) => {
        editorFake(client);
        client.setValidateHandler(() => ({
          valid: true,
          errors: [],
          summary: {
            name: "Investigar",
            description: "Solo lectura",
            steps: [],
          },
        }));
      },
      ["sample-repo"],
    );
    await screen.findByTestId("workflow-steps");
    await waitFor(() => {
      expectDisabled(screen.getByTestId("workflow-save"), false);
    });
    const validated = requests(fake, "workflow.validate").at(-1);
    if (validated === undefined) {
      throw new Error("missing workflow.validate request");
    }
    const yaml = (validated.params as { yaml: string }).yaml;
    fireEvent.click(screen.getByTestId("workflow-save"));
    const dialog = await screen.findByTestId("workflow-save-dialog");
    const name = within(dialog).getByRole("textbox", {
      name: "Nombre del archivo",
    });
    fireEvent.change(name, { target: { value: "bad name" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Guardar" }));
    expect(within(dialog).getByRole("alert").textContent).toContain("letras");
    expect(requests(fake, "workflow.save_template")).toHaveLength(0);
    expect(screen.getByTestId("workflow-steps")).toBeTruthy();

    fireEvent.change(name, { target: { value: "mi-plantilla" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Guardar" }));
    await waitFor(() => {
      expect(requests(fake, "workflow.save_template")).toHaveLength(1);
    });
    expect(requests(fake, "workflow.save_template")[0]?.params).toMatchObject({
      repoId: "repo-1",
      name: "mi-plantilla",
      yaml,
      overwrite: false,
    });
    fireEvent.click(screen.getByRole("combobox", { name: "Plantilla" }));
    expect(
      await screen.findByRole("option", { name: "mi-plantilla · repo-1" }),
    ).toBeTruthy();
    fireEvent.keyDown(document.body, { key: "Escape" });

    fireEvent.click(screen.getByTestId("workflow-save"));
    const again = await screen.findByTestId("workflow-save-dialog");
    fireEvent.change(
      within(again).getByRole("textbox", { name: "Nombre del archivo" }),
      {
        target: { value: "mi-plantilla" },
      },
    );
    fireEvent.click(within(again).getByRole("button", { name: "Guardar" }));
    expect((await within(again).findByRole("alert")).textContent).toContain(
      "Ya existe una plantilla",
    );
    expect(screen.getByTestId("workflow-steps")).toBeTruthy();
    const saved = requests(fake, "workflow.save_template");
    expect(saved).toHaveLength(2);
    const firstSave = saved[0];
    if (firstSave === undefined) {
      throw new Error("missing save_template request");
    }
    expect((firstSave.params as { yaml: string }).yaml).toBe(yaml);
  });

  it("shows unavailable provider as disabled and lets the user switch to an installed provider @AC-3 @AC-8", async () => {
    const fake = createFakeKerndClient({
      providers: [
        makeProvider({
          id: "codex",
          name: "Codex",
          installed: true,
          models: [{ id: "gpt-fast", name: "GPT Fast", isDefault: true }],
        }),
        makeProvider({
          id: "claude",
          name: "Claude",
          installed: false,
          models: [{ id: "sonnet", name: "Sonnet", isDefault: true }],
        }),
      ],
      workspaces: [workspace(["sample-repo"])],
    });
    setKerndClientForTests(fake);
    fake.seedFeature(
      detail({ status: "waiting_for_user", briefApprovedVersion: 1 }),
      [version(1, brief({ questions: [], suggestedTemplate: "investigar" }))],
      [],
    );
    fake.setTemplates([
      {
        id: "investigar",
        name: "Investigar",
        description: "Solo lectura",
        source: "builtin",
        yaml: INVESTIGAR,
      },
    ]);
    fake.setValidateHandler(() => ({
      valid: true,
      errors: [],
      summary: { name: "Investigar", description: "Solo lectura", steps: [] },
    }));

    renderWithProviders(<FeatureFocusView featureId="feat-1" />);
    await screen.findByTestId("workflow-steps");

    const panel = await screen.findByTestId("workflow-agent-panel");
    const providerCombo = within(panel).getByRole("combobox", { name: "IA" });
    expect(providerCombo.textContent).toContain("claude (no disponible)");
    expect(providerCombo.textContent).not.toContain("Codex");

    const modelCombo = within(panel).getByRole("combobox", { name: "Modelo" });
    expectDisabled(modelCombo, true);

    fireEvent.click(providerCombo);
    const unavailableOption = await screen.findByRole("option", {
      name: "claude (no disponible)",
    });
    expect(unavailableOption.getAttribute("aria-disabled")).toBe("true");
    const codexOption = screen.getByRole("option", { name: "Codex" });
    fireEvent.click(codexOption);

    await waitFor(() => {
      expect(providerCombo.textContent).toContain("Codex");
    });
    expectDisabled(modelCombo, false);
    fireEvent.click(modelCombo);
    expect(
      await screen.findByRole("option", { name: "GPT Fast" }),
    ).toBeTruthy();
    fireEvent.keyDown(document.body, { key: "Escape" });

    await waitFor(() => {
      const latestYaml = String(
        (
          requests(fake, "workflow.validate").at(-1)?.params as {
            yaml?: string;
          }
        )?.yaml ?? "",
      );
      expect(latestYaml).toContain(
        'id: "setter"\n    name: "Setter"\n    provider: codex',
      );
    });
  });

  it("keeps SetterReview and WorkflowEditor mounted on reconnect and transient errors, and marks missing only on NotFound @AC-6 @AC-8", async () => {
    const fake = renderFeature(editorFake, ["sample-repo"]);
    await screen.findByTestId("workflow-steps");
    await waitFor(() => {
      expectDisabled(screen.getByTestId("workflow-save"), false);
    });

    const panel = screen.getByTestId("workflow-agent-panel");
    const nameInput = within(panel).getByRole("textbox", {
      name: "Nombre",
    }) as HTMLInputElement;
    fireEvent.change(nameInput, { target: { value: "Setter borrador" } });
    await waitFor(() => {
      expectDisabled(screen.getByTestId("workflow-save"), false);
    });
    fireEvent.click(screen.getByTestId("workflow-save"));
    expect(await screen.findByTestId("workflow-save-dialog")).toBeTruthy();

    // Hold feature.get so we can observe the UI while background reload is in flight.
    fake.holdMethod("feature.get");
    fake.setStatus("reconnecting");
    fake.setStatus("connected");
    await waitFor(() => {
      expect(requests(fake, "feature.get").length).toBeGreaterThanOrEqual(2);
    });
    // Must not flash full-screen loading or unmount WorkflowEditor/dialog.
    expect(screen.queryByText("Abriendo la feature…")).toBeNull();
    expect(screen.getByTestId("workflow-save-dialog")).toBeTruthy();
    expect(nameInput.value).toBe("Setter borrador");
    fake.releaseMethod("feature.get");

    // Transient error on reconnect reload must preserve state and not show missing.
    fake.setMethodError("feature.get", new ConnectionLostError());
    fake.setStatus("reconnecting");
    fake.setStatus("connected");
    await waitFor(() => {
      expect(screen.getByTestId("setter-review").textContent).toContain(
        "conexión",
      );
    });
    expect(screen.queryByText("No se encontró la feature.")).toBeNull();
    expect(screen.getByTestId("workflow-editor")).toBeTruthy();
    expect(nameInput.value).toBe("Setter borrador");

    // Explicit NotFound marks the feature missing.
    fake.setMethodError(
      "feature.get",
      new RpcRequestError(ErrorCode.NotFound, "gone"),
    );
    fake.setStatus("reconnecting");
    fake.setStatus("connected");
    expect(await screen.findByText("No se encontró la feature.")).toBeTruthy();
  });

  it("waits for reconnect before feature.list on uncertain create and recovers existing matches @AC-5", async () => {
    const { fake } = renderChat();
    await openBuilder();
    // The workspace home lists features on mount; only later calls matter here.
    const listCallsBefore = requests(fake, "feature.list").length;
    fireEvent.change(
      screen.getByRole("textbox", { name: "Nombre de la feature" }),
      { target: { value: "Buscador" } },
    );
    fireEvent.change(screen.getByTestId("composer-builder-description"), {
      target: { value: "Detalle" },
    });
    fake.failNextWithConnectionLoss("feature.create", true);
    fireEvent.click(screen.getByTestId("composer-builder-submit"));

    await waitFor(() => {
      expect(requests(fake, "feature.create")).toHaveLength(1);
    });
    expect(fake.getStatus()).toBe("reconnecting");
    // Must NOT call feature.list while still disconnected.
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore);

    fake.setStatus("connected");
    const match = await screen.findByRole("button", {
      name: "Abrir F-1: Buscador",
    });
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore + 1);
    expect(requests(fake, "feature.create")).toHaveLength(1);
    fireEvent.click(match);
    expect(
      (await screen.findByTestId("feature-focus")).getAttribute(
        "data-feature-id",
      ),
    ).toBe("feat-1");
  });

  it("waits for reconnect on uncertain apply_workflow without starting an older workflow, and detects non-running started states @AC-8", async () => {
    const fake = renderFeature(
      (client) => {
        editorFake(client);
        client.seedFeature(
          detail({
            status: "waiting_for_user",
            briefApprovedVersion: 1,
            workflow: {
              name: "Workflow anterior",
              description: "previo",
              steps: [],
            },
          }),
          [
            version(
              1,
              brief({ questions: [], suggestedTemplate: "investigar" }),
            ),
          ],
          [],
        );
        client.setValidateHandler(() => ({
          valid: true,
          errors: [],
          summary: {
            name: "Investigar",
            description: "Solo lectura",
            steps: [],
          },
        }));
      },
      ["sample-repo"],
    );
    await screen.findByTestId("workflow-steps");
    await waitFor(() => {
      expectDisabled(screen.getByTestId("workflow-execute"), false);
    });

    const getCountBefore = requests(fake, "feature.get").length;
    fake.failNextWithConnectionLoss("feature.apply_workflow", false);
    fireEvent.click(screen.getByTestId("workflow-execute"));
    await waitFor(() => {
      expect(requests(fake, "feature.apply_workflow")).toHaveLength(1);
    });
    expect(fake.getStatus()).toBe("reconnecting");
    expect(requests(fake, "feature.get").length).toBe(getCountBefore);
    expect(requests(fake, "feature.start")).toHaveLength(0);

    fake.setStatus("connected");
    await waitFor(() => {
      expect(screen.getByTestId("workflow-editor").textContent).toContain(
        "No se pudo confirmar si el workflow se aplicó",
      );
    });
    expect(requests(fake, "feature.start")).toHaveLength(0);

    // Retry cleanly applies current draft, then drops on feature.start while completing on server.
    fake.failNextWithConnectionLoss("feature.start", true);
    fireEvent.click(screen.getByTestId("workflow-execute"));
    await waitFor(() => {
      expect(requests(fake, "feature.start")).toHaveLength(1);
    });
    expect(fake.getStatus()).toBe("reconnecting");
    // Simulate workflow having already moved to completed before reconnect.
    fake.seedFeature(
      detail({
        status: "completed",
        briefApprovedVersion: 1,
        workflow: {
          name: "Investigar",
          description: "Solo lectura",
          steps: [],
        },
      }),
      [version(1, brief({ questions: [], suggestedTemplate: "investigar" }))],
      [],
    );
    fake.setStatus("connected");
    expect(
      (await screen.findByTestId("workflow-started")).textContent,
    ).toContain("completed");
    expect(requests(fake, "feature.apply_workflow")).toHaveLength(2);
    expect(requests(fake, "feature.start")).toHaveLength(1);
  });

  it("recognizes workflow execution started across post-start statuses and steps @AC-8", () => {
    const appliedOnly = detail({
      status: "waiting_for_user",
      currentStep: "workflow",
      workflow: { name: "Investigar", description: "", steps: [] },
      steps: [
        {
          id: "setter",
          kind: "agent",
          label: "Setter",
          status: "pending",
          cycle: 1,
        },
      ],
      worktrees: [],
    });
    expect(workflowExecutionStarted(detail({ workflow: null }))).toBe(false);
    expect(workflowExecutionStarted(appliedOnly)).toBe(false);
    expect(
      workflowExecutionStarted({ ...appliedOnly, status: "running" }),
    ).toBe(true);
    expect(
      workflowExecutionStarted({ ...appliedOnly, status: "completed" }),
    ).toBe(true);
    expect(workflowExecutionStarted({ ...appliedOnly, status: "failed" })).toBe(
      true,
    );
    expect(workflowExecutionStarted({ ...appliedOnly, status: "paused" })).toBe(
      true,
    );
    expect(
      workflowExecutionStarted({ ...appliedOnly, status: "blocked" }),
    ).toBe(true);
    expect(
      workflowExecutionStarted({
        ...appliedOnly,
        status: "waiting_for_user",
        currentStep: "plan_approval",
      }),
    ).toBe(true);
    expect(
      workflowExecutionStarted({
        ...appliedOnly,
        status: "waiting_for_user",
        steps: [
          {
            id: "setter",
            kind: "agent",
            label: "Setter",
            status: "done",
            cycle: 1,
          },
        ],
      }),
    ).toBe(true);
  });
});
