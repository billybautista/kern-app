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
  await composer.fill("Quiero reportes");
  await composer.press("Enter");

  await page.getByTestId("backlog-propose").click();
  const card = page.getByTestId("backlog-card");
  await expect(card.getByTestId("backlog-item")).toHaveCount(2);
  await expect(card).toContainText("después de API de reportes");

  await card.getByTestId("backlog-change").click();
  await card.getByRole("textbox").fill("Exportar a CSV");
  await card.getByTestId("backlog-change-send").click();
  await expect(card).toHaveAttribute("data-version", "2");
  await expect(card.getByTestId("backlog-item")).toHaveCount(3);
  await expect(card.getByTestId("backlog-item").last()).toContainText("Nueva");
  await expect(page.getByTestId("session-board")).toHaveCount(0);

  await card.getByTestId("backlog-confirm").click();
  await expect(page.getByTestId("session-board")).toBeVisible();
  await expect(page.getByTestId("board-card")).toHaveCount(3);
  await expect(card).toContainText("Confirmadas");
});
