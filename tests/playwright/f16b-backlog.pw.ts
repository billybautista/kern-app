import { expect, test } from "@playwright/test";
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

test("adjusts and confirms the proposed tasks from the chat and the board opens @AC-6", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByTestId("project-start-several").click();
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-add-folder").click();
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await folder.getByRole("textbox").fill("/tmp/api");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await dialog.getByTestId("project-save").click();
  // Creating a project does not open a session: start one in it.
  await page.getByRole("button", { name: "Nueva sesión en Tienda" }).click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Quiero varias tasks de reportes (muchas)");
  await composer.press("Enter");

  // The chat proposes the tasks by itself: the double does it when it sees this request.
  // In the chat there is only a short card; the plan opens beside it.
  const summary = page.getByTestId("backlog-card");
  await expect(summary).toContainText("5 tasks");
  await expect(summary.getByTestId("backlog-item")).toHaveCount(0);
  await expect(page.getByTestId("session-panel")).toHaveCount(0);

  await summary.getByTestId("backlog-card-open").click();
  const plan = page.getByTestId("session-panel").getByTestId("plan-view");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(5);
  await expect(plan).toContainText("después de API de reportes");
  await expect(plan.getByTestId("plan-criteria").first()).toBeVisible();

  // The change is asked for in the plan's own chat box, under the plan.
  const changeInput = page
    .getByTestId("session-panel")
    .getByTestId("plan-change-input");
  await changeInput.fill("Exportar a CSV");
  await changeInput.press("Enter");
  await expect(plan).toHaveAttribute("data-version", "2");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(6);
  await expect(plan.getByTestId("backlog-item").nth(2)).toContainText(
    "Exportar a CSV",
  );

  // The panel's own button takes the same plan over the window, and back.
  await page.getByTestId("session-panel-fullscreen").click();
  await expect(plan.getByTestId("backlog-item")).toHaveCount(6);
  await page.getByTestId("session-panel-exit-fullscreen").click();

  // The card in the chat confirms the plan too.
  await summary.getByTestId("backlog-card-approve").click();
  // The approved plan lists its tasks with where each one is.
  await expect(summary.getByTestId("backlog-task")).toHaveCount(6);
  await expect(summary.getByTestId("backlog-approved")).toBeVisible();
});

test("changes the classification and the advice of a step before confirming @AC-5", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByText("Conectado")).toBeVisible({ timeout: 15_000 });
  await page.getByTestId("sidebar-new-project").click();
  const dialog = page.getByTestId("project-dialog");
  await dialog.getByTestId("project-start-several").click();
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-add-folder").click();
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await folder.getByRole("textbox").fill("/tmp/api");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await dialog.getByTestId("project-save").click();
  // Creating a project does not open a session: start one in it.
  await page.getByRole("button", { name: "Nueva sesión en Tienda" }).click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Quiero varias tasks de reportes (muchas)");
  await composer.press("Enter");

  const summary = page.getByTestId("backlog-card");
  await expect(summary).toContainText("5 tasks");
  await summary.getByTestId("backlog-card-open").click();
  const plan = page.getByTestId("session-panel").getByTestId("plan-view");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(5);

  // Turning the set into one task merges it, and the change is recorded.
  // How the request is classified stays folded until it is opened.
  await plan.getByTestId("plan-options").locator("summary").click();
  await plan
    .getByRole("combobox", { name: "Clasificación del pedido" })
    .click();
  await page.getByRole("option", { name: "Una task" }).click();
  await expect(plan).toHaveAttribute("data-version", "2");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(1);
  await expect(plan.getByTestId("plan-edit")).toContainText(
    "Cambiaste la clasificación: Un conjunto de tasks → Una task",
  );
  await expect(summary).toContainText("Una task");
});
