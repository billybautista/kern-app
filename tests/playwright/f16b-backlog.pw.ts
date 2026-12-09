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
  await dialog.getByRole("textbox", { name: "Nombre" }).fill("Tienda");
  await dialog.getByTestId("project-add-folder").click();
  const folder = page.getByRole("dialog", { name: "Elegir una carpeta" });
  await folder.getByRole("textbox").fill("/tmp/api");
  await folder.getByRole("button", { name: "Usar carpeta" }).click();
  await dialog.getByTestId("project-save").click();
  await page.getByTestId("project-new-thread").click();
  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Quiero varias tasks de reportes (muchas)");
  await composer.press("Enter");

  // The chat proposes the tasks by itself: the double does it when it sees this request.
  // In the chat there is only a short card; the plan opens beside it.
  const summary = page.getByTestId("backlog-card");
  await expect(summary).toContainText("5 tasks");
  await expect(summary.getByTestId("backlog-item")).toHaveCount(0);
  await expect(page.getByTestId("plan-panel")).toHaveCount(0);

  await summary.getByTestId("plan-open").click();
  const plan = page.getByTestId("plan-panel").getByTestId("plan-view");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(5);
  await expect(plan).toContainText("después de API de reportes");
  await expect(plan.getByTestId("plan-criteria").first()).toBeVisible();

  await plan.getByTestId("backlog-change").click();
  await plan.getByRole("textbox").fill("Exportar a CSV");
  await plan.getByTestId("backlog-change-send").click();
  await expect(plan).toHaveAttribute("data-version", "2");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(6);
  await expect(plan.getByTestId("backlog-item").nth(2)).toContainText("Nueva");
  await expect(page.getByTestId("session-board")).toHaveCount(0);

  // The same plan opens as a subpage of the session, and the session crumb
  // goes back to the chat.
  await summary.getByTestId("plan-open-large").click();
  const large = page.getByTestId("session-subpage").getByTestId("plan-view");
  await expect(large.getByTestId("backlog-item")).toHaveCount(6);
  await page.getByTestId("subpage-back").click();
  await expect(page.getByTestId("session-subpage")).toHaveCount(0);

  await plan.getByTestId("backlog-confirm").click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("board-card")).toHaveCount(6);
  await expect(summary).toContainText("Confirmadas");
});

test("changes the classification and the advice of a step before confirming @AC-5", async ({
  page,
}) => {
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
  await composer.fill("Quiero varias tasks de reportes (muchas)");
  await composer.press("Enter");

  const summary = page.getByTestId("backlog-card");
  await expect(summary).toContainText("5 tasks");
  await summary.getByTestId("plan-open").click();
  const plan = page.getByTestId("plan-panel").getByTestId("plan-view");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(5);

  // The agent and the model of a step change, and the change is recorded.
  await plan
    .getByRole("combobox", { name: "Modelo del paso developer" })
    .click();
  await page.getByRole("option", { name: "GPT" }).click();
  await expect(plan).toHaveAttribute("data-version", "2");
  await expect(plan.getByTestId("plan-edit")).toContainText(
    "Cambiaste el agente del paso developer: codex · gpt",
  );

  // Turning the set into one task merges it, and that is recorded too.
  await plan
    .getByRole("combobox", { name: "Clasificación del pedido" })
    .click();
  await page.getByRole("option", { name: "Una task" }).click();
  await expect(plan).toHaveAttribute("data-version", "3");
  await expect(plan.getByTestId("backlog-item")).toHaveCount(1);
  await expect(plan.getByTestId("plan-edit")).toContainText(
    "Cambiaste la clasificación: Un conjunto de tasks → Una task",
  );
  await expect(summary).toContainText("Una task");
});
