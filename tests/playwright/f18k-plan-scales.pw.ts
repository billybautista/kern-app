import { expect, type Page, test } from "@playwright/test";
import { controlPost } from "./double-control.ts";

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

test.beforeEach(async () => {
  await controlPost("/__control/reset");
  await controlPost("/__control/providers", { providers: [PROVIDER] });
});

async function openSession(page: Page, request: string): Promise<void> {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-add-folder").click();
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await folder.getByRole("textbox").fill("/tmp/api");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await dialog.getByTestId("project-save").click();
  // Creating a project does not open a session: start one in it.
  await page.getByRole("button", { name: "Nueva sesión en Tienda" }).click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill(request);
  await composer.press("Enter");
}

test("asks in the chat with options and shows no plan until there are tasks @AC-1", async ({
  page,
}) => {
  await openSession(page, "Quiero un reporte de horas");

  // The question is a chat message; its options are buttons, not text.
  const options = page.getByTestId("chat-reply-options");
  await expect(options).toBeVisible();
  await expect(page.getByTestId("chat-message-row").last()).not.toContainText(
    "kern:options",
  );
  await expect(page.getByTestId("backlog-card")).toHaveCount(0);
  await expect(page.getByTestId("plan-open")).toHaveCount(0);

  // Answering with one tap is a normal chat message and brings the tasks.
  await options.getByRole("button", { name: "Por proyecto" }).click();
  await expect(page.getByTestId("backlog-card")).toBeVisible();
  await expect(page.getByTestId("plan-summary-tasks")).toContainText(
    "API de reportes",
  );
});

test("a small feature is approved from its card @AC-2", async ({ page }) => {
  await openSession(page, "Quiero varias tasks de reportes");

  const card = page.locator(
    '[data-testid="backlog-card"][data-part="technical"]',
  );
  await expect(card).toContainText("2 tasks");
  await expect(card.getByTestId("plan-summary-tasks")).toBeVisible();
  // One button approves tasks and workflow together; the plan is optional.
  await card.getByTestId("backlog-card-approve").click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("board-card")).toHaveCount(2);
  await expect(card.getByTestId("backlog-approved")).toBeVisible();
});

test("the plan reads in the chat: tasks, route and only the exceptions @AC-3", async ({
  page,
}) => {
  await openSession(page, "Quiero varias tasks de reportes");

  // No other screen is needed to read it, and a small plan offers none.
  const card = page.getByTestId("backlog-card");
  const tasks = card.getByTestId("plan-summary-tasks");
  await expect(tasks.getByRole("listitem")).toHaveCount(2);
  await expect(tasks).toContainText("Resumen de API de reportes");
  const workflow = page.getByTestId("workflow-card");
  await expect(workflow).toContainText("Camino corto");
  await expect(workflow).toContainText("Es un cambio chico");
  // Each agent shows its model once, on its card; why it was set up so is in
  // its panel, not repeated as a list under the workflow.
  await expect(workflow).not.toContainText("Alcanza con el modelo actual");
  await workflow
    .getByTestId("plan-summary-step")
    .first()
    .getByRole("button")
    .click();
  await expect(page.getByTestId("agent-panel-note")).toContainText(
    "Alcanza con el modelo actual",
  );
  await expect(card.getByTestId("plan-open")).toHaveCount(0);
  await expect(card.getByTestId("plan-open-large")).toHaveCount(0);
});
