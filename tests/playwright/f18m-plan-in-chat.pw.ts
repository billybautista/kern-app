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
  await composer.fill(request);
  await composer.press("Enter");
}

test("a small plan reads whole in the chat @AC-2", async ({ page }) => {
  await openSession(page, "Quiero varias tasks de reportes");
  const card = page.getByTestId("backlog-card");
  await expect(
    card.getByTestId("plan-summary-tasks").getByRole("listitem"),
  ).toHaveCount(2);
  // One way to the whole plan, whatever its size.
  await expect(card.getByTestId("backlog-card-open")).toHaveCount(1);
});

test("a change asked in the chat brings a new version and the old one collapses @AC-3", async ({
  page,
}) => {
  await openSession(page, "Quiero varias tasks de reportes");
  const card = page.getByTestId("backlog-card");
  await expect(card).toHaveAttribute("data-version", "1");

  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("Agregá exportar a CSV");
  await composer.press("Enter");

  await expect(card).toHaveAttribute("data-version", "2");
  await expect(
    card.getByTestId("plan-summary-tasks").getByRole("listitem"),
  ).toHaveCount(3);
  // The chat shows the plan as it is; how it changed is in the full plan.
  await expect(card.getByTestId("plan-history")).toHaveCount(0);
  // The tasks are in the Technical Plan, which opens from its card.
  await card.getByTestId("backlog-card-open").click();
  await expect(page.getByTestId("session-panel-tab-technical")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await page
    .getByTestId("session-panel")
    .getByTestId("plan-history-open")
    .click();
  const history = page.getByTestId("plan-history");
  await expect(history.getByTestId("plan-history-version")).toHaveCount(2);
  await expect(history).toContainText("Nuevas:");
});

test("saying so in the chat confirms the plan like the button @AC-4", async ({
  page,
}) => {
  await openSession(page, "Quiero varias tasks de reportes");
  const card = page.getByTestId("backlog-card");
  await expect(card.getByTestId("backlog-card-approve")).toHaveText(
    "Aprobar y empezar",
  );

  const composer = page.getByTestId("composer-chat-textarea");
  await composer.fill("dale");
  await composer.press("Enter");

  await expect(card.getByTestId("backlog-approved")).toBeVisible();
  await expect(card.getByTestId("backlog-card-approve")).toHaveCount(0);
});

test("the whole plan opens beside the chat @AC-5", async ({ page }) => {
  await openSession(page, "Quiero varias tasks de reportes (muchas)");

  const card = page.getByTestId("backlog-card");
  await expect(
    card.getByTestId("plan-summary-tasks").getByRole("listitem"),
  ).toHaveCount(5);
  await card.getByTestId("backlog-card-open").click();
  const plan = page.getByTestId("session-panel").getByTestId("plan-view");
  // The classification editor stays in the plan screen, folded.
  await plan.getByTestId("plan-options").locator("summary").click();
  await expect(
    plan.getByRole("combobox", { name: "Clasificación del pedido" }),
  ).toBeVisible();
  // Its confirmation stays at the foot of the panel, under the plan.
  await expect(
    page.getByTestId("session-panel").getByTestId("backlog-confirm"),
  ).toHaveText("Aprobar y empezar");
});
