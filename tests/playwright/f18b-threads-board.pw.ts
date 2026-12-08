import { expect, type Page, test } from "@playwright/test";
import { controlPost, controlRequests } from "./double-control.ts";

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

async function openBoard(page: Page, name: string): Promise<void> {
  await page
    .getByTestId("sidebar-project-open")
    .filter({ hasText: name })
    .click();
  await expect(page.getByTestId("project-view")).toBeVisible();
}

async function ask(id: string, title: string): Promise<void> {
  await controlPost("/__control/task", {
    id,
    kind: "question",
    title,
    instructionsMd: "Elegí una.",
  });
}

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: [PROVIDER] });
});

test("creates a project, writes in a thread, creates the task and sees it on the board @AC-1", async ({
  page,
}) => {
  await openApp(page);
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog
    .getByRole("textbox", { name: "Objetivo (opcional)" })
    .fill("Vender en línea");
  await dialog.getByTestId("project-save").click();
  await expect(page.getByTestId("project-view")).toContainText(
    "Vender en línea",
  );

  await page.getByTestId("project-new-thread").click();
  await expect(
    page.getByRole("heading", { name: "¿Qué querés hacer?" }),
  ).toBeVisible();
  await expect(
    page.getByRole("combobox", { name: "Proyecto del thread" }),
  ).toContainText("Tienda");
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Agregar un carrito");
  await composer.press("Enter");
  await expect(page.getByTestId("chat-message-row")).toContainText(
    "Agregar un carrito",
  );
  await expect(composer).toHaveValue("");

  const create = page.getByTestId("composer-create-task");
  await expect(create).toBeEnabled();
  await create.click();
  await expect(page.getByTestId("feature-focus")).toContainText(
    "Agregar un carrito",
  );
  // The conversation stays with the task, closed.
  await expect(page.getByTestId("chat-message-row")).toHaveCount(0);
  await page.getByTestId("thread-conversation").click();
  await expect(page.getByTestId("chat-message-row")).toHaveCount(1);

  const sent = (await controlRequests()).filter((request) =>
    ["thread.create", "thread.create_task"].includes(request.method),
  );
  expect(sent.map((request) => request.params)).toMatchObject([
    { projectId: "project-1", title: "Agregar un carrito" },
    { threadId: "thread-2", title: "Agregar un carrito" },
  ]);

  await openBoard(page, "Tienda");
  const card = column(page, "todo").getByTestId("board-card");
  await expect(card).toContainText("Agregar un carrito");
  await page.getByRole("tab", { name: "Lista" }).click();
  await expect(page.getByTestId("board-card")).toHaveCount(1);
  await page.getByTestId("board-card").click();
  await expect(page.getByTestId("feature-focus")).toBeVisible();
});

test("a card changes column with kernd notices, without reloading, and cannot be dragged @AC-2", async ({
  page,
}) => {
  await openApp(page);
  await openBoard(page, "General");
  const inProgress = column(page, "in_progress").getByTestId("board-card");
  await expect(inProgress).toContainText("Developer");
  await expect(inProgress).toContainText("app");
  await expect(inProgress).not.toContainText("F-1");
  await page.evaluate(() => {
    document.body.dataset.sameDocument = "yes";
  });

  await controlPost("/__control/tasks", {
    tasks: [{ id: "t1", status: "done" }, { id: "t2" }],
  });
  await expect(inProgress).toContainText("1 de 2 subtasks");
  await controlPost("/__control/waiting", { waitingFor: "agent" });
  await expect(inProgress.getByTestId("board-card-wait")).toHaveText(
    "Espera un agente libre",
  );

  await expect(inProgress).toHaveAttribute("draggable", "false");
  await inProgress.dragTo(column(page, "done"));
  await expect(inProgress).toHaveCount(1);
  await expect(column(page, "done").getByTestId("board-card")).toHaveCount(0);

  await controlPost("/__control/advance");
  const review = column(page, "review").getByTestId("board-card");
  await expect(review).toContainText("Reviewer");
  await expect(inProgress).toHaveCount(0);

  await controlPost("/__control/status", { status: "completed" });
  await expect(column(page, "done").getByTestId("board-card")).toHaveCount(1);
  await expect(review).toHaveCount(0);
  await expect(page.locator("body")).toHaveAttribute(
    "data-same-document",
    "yes",
  );
});

test("a decision is answered from the board and from the thread, and leaves both @AC-3", async ({
  page,
}) => {
  await openApp(page);
  await openBoard(page, "General");
  await ask("q1", "¿Qué ruta usamos?");
  await ask("q2", "¿Qué color usamos?");

  // One at a time.
  const card = page.getByTestId("task-card");
  await expect(page.getByTestId("pending-decisions-count")).toHaveText(
    "1 de 2",
  );
  await expect(card).toHaveCount(1);
  await expect(card).toContainText("¿Qué ruta usamos?");
  await expect(page.getByTestId("sidebar-thread")).toHaveAttribute(
    "data-waits",
    "true",
  );
  await card.getByTestId("task-answer").fill("/v2");
  await card.getByTestId("task-send-answer").click();
  await expect(card).toContainText("¿Qué color usamos?");

  // The thread only has the one left; answering there clears the board.
  await page.getByTestId("board-card").click();
  await expect(page.getByTestId("feature-follow")).toBeVisible();
  await expect(card).toHaveCount(1);
  await expect(card).toContainText("¿Qué color usamos?");
  await card.getByTestId("task-answer").fill("Verde");
  await card.getByTestId("task-send-answer").click();
  await expect(card).toHaveCount(0);

  await openBoard(page, "General");
  await expect(page.getByTestId("board-card")).toBeVisible();
  await expect(card).toHaveCount(0);
  await expect(page.getByTestId("board-card-wait")).toHaveCount(0);
  await expect(page.getByTestId("sidebar-thread")).toHaveAttribute(
    "data-waits",
    "false",
  );
});
