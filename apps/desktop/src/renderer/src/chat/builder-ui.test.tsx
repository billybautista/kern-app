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
import { workflowExecutionStarted } from "../features/feature-status";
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

function workspace(names: readonly string[]): WorkspaceDetail {
  return {
    id: "ws-1",
    name: "Proyecto Demo",
    rootPath: "/tmp/demo",
    agentIdleTimeoutSeconds: 600,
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
    summary: "El usuario crea una task desde un thread.",
    useCases: [
      {
        title: "Crear una task",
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
    suggestedTemplate: null,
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
        models: [
          { id: "gpt-fast", name: "GPT Fast", isDefault: true, efforts: [] },
        ],
      }),
    ],
    workspaces: [workspace(names)],
  });
}

async function openComposer(): Promise<HTMLTextAreaElement> {
  fireEvent.click(await screen.findByTestId("sidebar-home"));
  return (await screen.findByTestId(
    "composer-chat-textarea",
  )) as HTMLTextAreaElement;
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
        models: [
          { id: "sonnet", name: "Sonnet", isDefault: true, efforts: [] },
        ],
      }),
      makeProvider({
        id: "codex",
        name: "Codex",
        models: [
          { id: "gpt-fast", name: "GPT Fast", isDefault: true, efforts: [] },
        ],
      }),
    ],
    workspaces: [workspace(names)],
  });
  setKerndClientForTests(fake);
  fakeSetup(fake);
  renderWithProviders(<FeatureFocusView featureId="feat-1" />);
  return fake;
}

/** The button only shows when there is no chat; with one, Ctrl+Enter creates the task. */
function createTaskWithKeyboard(): void {
  fireEvent.keyDown(screen.getByTestId("composer-chat-textarea"), {
    key: "Enter",
    ctrlKey: true,
  });
}

describe("task composer", () => {
  it("creates one task with text and path attachments and opens the Setter @AC-1", async () => {
    const { fake } = renderChat();
    const description = await openComposer();

    const oversized = `${"á".repeat(PASTE_TEXT_LIMIT_BYTES / 2)}á`;
    const largeEvent = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(largeEvent, "clipboardData", {
      value: { getData: () => oversized, files: [] },
    });
    description.dispatchEvent(largeEvent);
    expect(largeEvent.defaultPrevented).toBe(true);
    expect(await screen.findByTestId("composer-attachment")).toBeTruthy();

    fireEvent.change(description, { target: { value: "/paleta" } });
    expect(
      screen.getByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeTruthy();
    fireEvent.keyDown(description, { key: "Escape" });
    expect(
      screen.queryByRole("listbox", { name: "Comandos disponibles" }),
    ).toBeNull();

    fireEvent.change(description, {
      target: { value: "Buscador\nMirá @src/lib.ts con @ana" },
    });
    fireEvent.keyDown(description, { key: "Enter", metaKey: true });

    await waitFor(() => {
      expect(requests(fake, "feature.create")).toHaveLength(1);
    });
    expect(requests(fake, "feature.create")[0]?.params).toEqual({
      workspaceId: "ws-1",
      title: "Buscador",
      description: "Buscador\nMirá @src/lib.ts con @ana",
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
    expect(
      within(screen.getByTestId("feature-focus")).getByRole("heading", {
        name: "Buscador",
      }),
    ).toBeTruthy();
  });

  it("keeps the draft when creation fails or the connection drops @AC-5", async () => {
    const { fake } = renderChat();
    const description = await openComposer();
    const listCallsBefore = requests(fake, "feature.list").length;
    fireEvent.change(description, { target: { value: "Buscador" } });
    fake.setMethodError(
      "feature.create",
      new RpcRequestError(ErrorCode.InvalidParams, "no"),
    );
    createTaskWithKeyboard();
    await waitFor(() => {
      expect(screen.getByTestId("composer-task-error").textContent).toContain(
        "no son válidos",
      );
    });
    expect(description.value).toBe("Buscador");
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore);

    fake.seedFeature(
      detail({ id: "feat-existing", readableId: "F-9", title: "Buscador" }),
    );
    fake.setMethodError("feature.create", new ConnectionLostError());
    createTaskWithKeyboard();
    const match = await within(
      await screen.findByTestId("composer-task-uncertain"),
    ).findByRole("button", { name: "Abrir Buscador" });
    expect(requests(fake, "feature.create")).toHaveLength(2);
    expect(screen.getByTestId("composer-task-uncertain")).toBeTruthy();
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
    const draft = await openComposer();
    fireEvent.change(draft, { target: { value: "Buscador" } });
    fake.holdMethod("feature.create");
    createTaskWithKeyboard();
    createTaskWithKeyboard();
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
    });

    expect(
      (await screen.findByTestId("setter-brief")).getAttribute(
        "data-brief-version",
      ),
    ).toBe("1");
    expect(screen.getByTestId("setter-brief").textContent).toContain(
      "Contiene el renderer",
    );
    expect(screen.getByText("Crear una task")).toBeTruthy();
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

describe("task recovery", () => {
  it("waits for reconnect before feature.list on uncertain create and recovers existing matches @AC-5", async () => {
    const { fake } = renderChat();
    const draft = await openComposer();
    const listCallsBefore = requests(fake, "feature.list").length;
    fireEvent.change(draft, { target: { value: "Buscador" } });
    fake.failNextWithConnectionLoss("feature.create", true);
    createTaskWithKeyboard();

    await waitFor(() => {
      expect(requests(fake, "feature.create")).toHaveLength(1);
    });
    expect(fake.getStatus()).toBe("reconnecting");
    // Must NOT call feature.list while still disconnected.
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore);

    fake.setStatus("connected");
    const match = await within(
      await screen.findByTestId("composer-task-uncertain"),
    ).findByRole("button", { name: "Abrir Buscador" });
    expect(requests(fake, "feature.list")).toHaveLength(listCallsBefore + 1);
    expect(requests(fake, "feature.create")).toHaveLength(1);
    fireEvent.click(match);
    expect(
      (await screen.findByTestId("feature-focus")).getAttribute(
        "data-feature-id",
      ),
    ).toBe("feat-1");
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
