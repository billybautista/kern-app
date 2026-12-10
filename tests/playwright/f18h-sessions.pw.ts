import { expect, type Page, test } from "@playwright/test";
import {
  controlPost,
  controlRequests,
  createTaskFromComposer,
} from "./double-control.ts";

const PROVIDER = {
  id: "codex",
  name: "Codex",
  installed: true,
  version: "1.0.0",
  authenticated: "authenticated",
  statusNote: null,
  capabilities: {
    liveSession: true,
    resume: true,
    structuredOutput: true,
    steer: true,
    interrupt: true,
    interactivePermissions: true,
    tokenUsage: true,
    cost: false,
  },
  models: [{ id: "gpt", name: "GPT", isDefault: true, efforts: [] }],
  checkedAt: "2026-01-01T00:00:00Z",
};

function column(page: Page, id: string) {
  return page.locator(`[data-testid="board-column"][data-column="${id}"]`);
}

async function openApp(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
}

async function createProject(page: Page, name: string): Promise<void> {
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill(name);
  await dialog.getByTestId("project-save").click();
  await expect(page.getByTestId("project-view")).toBeVisible();
}

/** Opens a session in a new project, with its first message sent. */
async function startSession(page: Page, message: string): Promise<void> {
  await openApp(page);
  await createProject(page, "Tienda");
  await page.getByTestId("project-new-thread").click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill(message);
  await composer.press("Enter");
  await expect(page.getByTestId("chat-message-row")).toContainText(message);
  await expect(composer).toHaveValue("");
}

async function createTask(page: Page, text: string): Promise<void> {
  await page.getByTestId("composer-chat-textarea").fill(text);
  await createTaskFromComposer(page);
  await expect(page.getByTestId("composer-chat-textarea")).toHaveValue("");
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: [PROVIDER] });
});

test("creates a workspace, a project with two repos and a session that only offers those @AC-1", async ({
  page,
}) => {
  await openApp(page);
  await page.getByTestId("sidebar-workspace-menu").click();
  await page.getByRole("menuitem", { name: "Nuevo workspace" }).click();
  await page
    .getByRole("textbox", { name: "Nombre del workspace" })
    .fill("Trabajo");
  await page.getByRole("button", { name: "Crear workspace" }).click();
  await expect(page.getByTestId("workspace-home-heading")).toHaveText(
    "Trabajo",
  );
  // Nothing was started without a project, so General stays out of the way.
  await expect(page.getByTestId("sidebar-project")).toHaveCount(0);

  await page.getByTestId("sidebar-first-project").click();
  const dialog = page.getByTestId("project-dialog");
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await expect(dialog.getByTestId("project-repo")).toHaveCount(0);
  for (const path of ["/tmp/api+web+docs", "/tmp/otra/mobile"]) {
    await dialog.getByTestId("project-add-folder").click();
    await folder.getByRole("textbox").fill(path);
    await folder.getByRole("button", { name: "Usar carpeta" }).click();
    await expect(folder).toHaveCount(0);
  }
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await expect(dialog.getByTestId("project-repo")).toHaveCount(4);
  await expect(dialog.getByRole("checkbox", { name: "mobile" })).toBeChecked();
  await dialog.getByRole("checkbox", { name: "web" }).uncheck();
  await dialog.getByRole("checkbox", { name: "docs" }).uncheck();
  await dialog.getByTestId("project-save").click();

  const repos = page.getByTestId("project-repos").getByRole("listitem");
  await expect(repos).toHaveCount(2);
  await expect(repos.first()).toContainText("api");
  await expect(repos.last()).toContainText("mobile");

  await page.getByTestId("project-new-thread").click();
  await expect(
    page.getByRole("combobox", { name: "Proyecto de la sesión" }),
  ).toContainText("Tienda");
  await page.getByRole("combobox", { name: "Repositorio" }).click();
  await expect(page.getByRole("option")).toHaveText([
    /sin repo/i,
    "api",
    "mobile",
  ]);
  await page.getByRole("option", { name: "mobile" }).click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("¿Cómo funciona el login?");
  await composer.press("Enter");
  await expect(page.getByTestId("sidebar-thread")).toContainText(
    "¿Cómo funciona el login?",
  );
  const sent = (await controlRequests()).filter(
    (request) => request.method === "thread.create",
  );
  expect(sent.map((request) => request.params)).toMatchObject([
    { repoId: "repo-ws-2-mobile" },
  ]);

  // The repositories can be changed later from the project.
  await page.getByTestId("sidebar-project-open").click();
  await page.getByTestId("project-change-repos").click();
  await dialog.getByTestId("project-add-folder").click();
  await folder.getByRole("textbox").fill("/tmp/web");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await expect(dialog.getByRole("checkbox", { name: "web" })).toBeChecked();
  await dialog.getByRole("checkbox", { name: "api" }).uncheck();
  await dialog.getByTestId("project-save").click();
  await expect(repos).toHaveCount(2);
  await expect(page.getByTestId("project-repos")).toContainText("web");
  await expect(repos.getByText("api", { exact: true })).toHaveCount(0);
});

test("starts a session, edits and deletes a project from the sidebar @AC-1", async ({
  page,
}) => {
  await openApp(page);
  await createProject(page, "Tienda");
  const menu = page
    .getByTestId("sidebar")
    .getByRole("button", { name: "Acciones de Tienda" });
  await menu.click();
  await page.getByRole("menuitem", { name: "Nueva sesión" }).click();
  await expect(
    page.getByRole("combobox", { name: "Proyecto de la sesión" }),
  ).toContainText("Tienda");

  await menu.click();
  await page.getByRole("menuitem", { name: "Editar proyecto" }).click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Local");
  await dialog.getByTestId("project-save").click();
  const project = page
    .getByTestId("sidebar-project-open")
    .filter({ hasText: "Local" });
  await expect(project).toBeVisible();

  await project.click();
  await expect(page.getByTestId("project-view")).toBeVisible();
  await page.getByRole("button", { name: "Acciones de Local" }).click();
  await page.getByRole("menuitem", { name: "Borrar proyecto" }).click();
  await page.getByTestId("project-delete-confirm").click();
  await expect(project).toHaveCount(0);
  await expect(page.getByTestId("composer-chat-textarea")).toBeVisible();
});

test("a session with tasks can be deleted for good @AC-2", async ({ page }) => {
  await startSession(page, "Borrar documentos");
  await createTask(page, "Quitar la página");
  const row = page
    .getByTestId("sidebar-thread")
    .filter({ hasText: "Borrar documentos" });
  await expect(row).toBeVisible();
  await row.hover();
  await row.locator("xpath=..").getByTestId("sidebar-thread-delete").click();
  await expect(page.getByTestId("thread-delete-dialog")).toBeVisible();
  // A session with work says the work is lost before it asks to go on.
  await expect(page.getByTestId("thread-delete-dialog")).toContainText(
    "se va a perder",
  );
  await expect(page.getByTestId("thread-delete-confirm")).toHaveText(
    "Borrar todo",
  );
  await page.getByTestId("thread-delete-confirm").click();
  await expect(page.getByTestId("thread-delete-dialog")).toHaveCount(0);
  await expect(row).toHaveCount(0);
  // The open session was the only one of the project: the user lands on a new
  // session of that project, not on the deleted conversation.
  await expect(
    page.getByRole("combobox", { name: "Proyecto de la sesión" }),
  ).toContainText("Tienda");
  await expect(page.getByTestId("chat-message-row")).toHaveCount(0);
});

test("the board is there from the first task, also with only one @AC-2", async ({
  page,
}) => {
  await startSession(page, "Borrar documentos");
  await createTask(page, "Quitar la página");
  await expect(page.getByTestId("session-board")).toHaveCount(0);
  await page.getByRole("button", { name: "Cerrar detalle" }).click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("board-card")).toHaveCount(1);
  await expect(column(page, "backlog").getByTestId("board-card")).toContainText(
    "Quitar la página",
  );
});

test("the board shows up beside the chat with the second task and follows kernd @AC-2", async ({
  page,
}) => {
  await startSession(page, "Agregar mails");
  await createTask(page, "Servicio de envío");
  await expect(page.getByTestId("feature-focus")).toContainText(
    "Servicio de envío",
  );
  await expect(page.getByTestId("session-board")).toHaveCount(0);

  await createTask(page, "Plantillas de mail");
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("chat-message-row")).toContainText(
    "Agregar mails",
  );
  await expect(column(page, "backlog").getByTestId("board-card")).toHaveCount(
    2,
  );
  await page.evaluate(() => {
    document.body.dataset.sameDocument = "yes";
  });

  await controlPost("/__control/created", {
    id: "feat-thread-2-1",
    currentStep: "dev",
  });
  const inProgress = column(page, "in_progress").getByTestId("board-card");
  await expect(inProgress).toContainText("Servicio de envío");
  await expect(inProgress).toContainText("Developer");
  await inProgress.dragTo(column(page, "done"));
  await expect(column(page, "done").getByTestId("board-card")).toHaveCount(0);
  await controlPost("/__control/created", {
    id: "feat-thread-2-1",
    status: "completed",
  });
  await expect(column(page, "done").getByTestId("board-card")).toContainText(
    "Servicio de envío",
  );
  await expect(inProgress).toHaveCount(0);
  await expect(page.locator("body")).toHaveAttribute(
    "data-same-document",
    "yes",
  );

  await page.getByTestId("session-board-close").click();
  await expect(page.getByTestId("session-board")).toHaveCount(0);
  await page.getByTestId("session-menu").click();
  await page.getByTestId("session-board-open").click();
  await expect(page.getByTestId("session-board")).toBeVisible();

  // The board belongs to the session: another one does not have it.
  await page.getByTestId("sidebar-home").click();
  await expect(page.getByTestId("session-board")).toHaveCount(0);
  const project = page.getByRole("combobox", { name: "Proyecto de la sesión" });
  await expect(project).toContainText("Tienda");
  await project.click();
  await page.getByRole("option", { name: "General" }).click();
  await expect(project).toContainText("General");
});

test("answers a decision of a task opened from the board and goes back to the same draft @AC-3", async ({
  page,
}) => {
  await startSession(page, "Agregar mails");
  await createTask(page, "Servicio de envío");
  await expect(page.getByTestId("feature-focus")).toBeVisible();
  await createTask(page, "Plantillas de mail");
  await expect(page.getByTestId("session-board")).toBeVisible();
  await controlPost("/__control/created", {
    id: "feat-thread-2-1",
    currentStep: "dev",
  });
  await controlPost("/__control/task", {
    id: "q1",
    featureId: "feat-thread-2-1",
    kind: "question",
    title: "¿Qué proveedor usamos?",
    instructionsMd: "Elegí uno.",
  });
  const waits = page.getByTestId("board-card-wait");
  await expect(waits).toHaveText("Te espera");
  await expect(page.locator('[data-waits="true"]')).toHaveCount(1);

  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Y también un mail de bienvenida");
  await column(page, "in_progress").getByTestId("board-card").click();
  await expect(page.getByTestId("task-thread")).toBeVisible();
  await expect(page.getByTestId("session-board")).toHaveCount(0);
  await expect(composer).toBeVisible();
  await expect(composer).toHaveValue("Y también un mail de bienvenida");
  await expect(page.getByTestId("chat-message-row")).toBeVisible();
  const card = page.getByTestId("task-thread").getByTestId("task-card");
  await expect(card).toContainText("¿Qué proveedor usamos?");
  await card.getByTestId("task-answer").fill("El de siempre");
  await card.getByTestId("task-send-answer").click();
  await expect(card).toHaveCount(0);

  await page.getByTestId("session-back-to-chat").click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(waits).toHaveCount(0);
  await expect(composer).toBeVisible();
  await expect(composer).toHaveValue("Y también un mail de bienvenida");
  await expect(page.getByTestId("chat-message-row")).toBeVisible();
});

test("one task opens beside the existing chat @AC-2", async ({ page }) => {
  await startSession(page, "Cambiar el color del mail");
  // The draft is empty: the task comes from the conversation.
  await createTaskFromComposer(page, () =>
    expect(page.getByTestId("feature-focus")).toBeVisible({ timeout: 800 }),
  );
  const panel = page.getByRole("complementary", { name: "Detalle de la task" });
  await expect(panel.getByTestId("feature-focus")).toBeVisible();
  await expect(page.getByTestId("chat-message-row")).toHaveCount(1);

  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Que sea verde");
  await composer.press("Enter");
  await expect(page.getByTestId("chat-message-row")).toHaveCount(2);
  await expect(page.getByTestId("feature-focus")).toBeVisible();
});
