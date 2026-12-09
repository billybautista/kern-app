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
  await page.getByTestId("project-new-thread").click();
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
  await expect(page.getByTestId("backlog-card-tasks")).toContainText(
    "API de reportes",
  );
});

test("a small feature is approved from its card @AC-2", async ({ page }) => {
  await openSession(page, "Quiero varias tasks de reportes");

  const card = page.getByTestId("backlog-card");
  await expect(card).toContainText("2 tasks");
  await expect(card.getByTestId("backlog-card-tasks")).toBeVisible();
  // One button approves tasks and workflow together; the plan is optional.
  await card.getByTestId("backlog-card-approve").click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("board-card")).toHaveCount(2);
  await expect(card).toContainText("Confirmadas");
});

test("the plan shows only what differs from the project workflow @AC-3", async ({
  page,
}) => {
  await openSession(page, "Quiero varias tasks de reportes");

  await page.getByTestId("backlog-card").getByTestId("plan-open").click();
  const plan = page.getByTestId("plan-panel").getByTestId("plan-view");
  // The classification lives in the plan, where there are tasks.
  await expect(
    plan.getByRole("combobox", { name: "Clasificación del pedido" }),
  ).toBeVisible();
  // No fixed advice section: the route, its reason and the exceptions only.
  await expect(plan.getByTestId("plan-advice")).toHaveCount(0);
  const workflow = plan.getByTestId("plan-workflow");
  await expect(workflow).toContainText("Camino corto");
  await expect(plan.getByTestId("plan-route-reason")).toHaveText(
    "Es un cambio chico",
  );
  await expect(plan.getByTestId("plan-exception")).toHaveCount(1);
  await expect(plan.getByTestId("plan-exception")).toContainText(
    "Alcanza con el modelo actual",
  );
  await expect(plan.getByTestId("backlog-confirm")).toHaveText(
    "Aprobar y empezar",
  );
});
